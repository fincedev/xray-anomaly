//! Engine Game Loop & Subsystem Coordinator
//!
//! Ties together Win32 window event polling, high-precision timing, camera updates,
//! fixed-timestep simulation ticks (capsule physics/ALife/network), and the 7-stage
//! DirectX 12 render graph frame pipeline.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::alife_manager::{AlifeManager, EntityRole};
use crate::camera::FirstPersonCamera;
use crate::hud_weapon::{HudWeaponController, WeaponState};
use crate::input::{Action, EngineInput};
use crate::level_transition::{canonical_level_name, resolve_level_vfs_dir, LevelTransitionManager};
use crate::physics::StalkerController;
use crate::render_bridge::{HudOverlayState, RenderBridge, RenderBridgeConfig};
use crate::timer::EngineTimer;
use crate::ui_inventory::{InventoryManager, ItemGridIndex};
use crate::ui_pda::PdaManager;
use crate::ui_pause::{Extras, LiveOptions, MenuOutcome, MenuSettings, PauseMenu};
use crate::window::{CursorMode, EngineWindow, WindowConfig};
use crate::world_loader::{LevelLoadConfig, LoadedWorld, WorldLoader};
use xray_audio::{AudioListener, AudioManager, AudioManagerConfig};
use xray_formats::scoc::ScocFile;
use xray_net::{ClientSession, ClientState, EntityDelta, HostSession, LevelChangeNotice};
use xray_render_dx12::Dx12Renderer;
use xray_vfs::VirtualFileSystem;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub window: WindowConfig,
    pub fixed_dt: f32,
    pub vsync: bool,
    pub move_speed: f32,
    pub sprint_speed: f32,
    pub crouch_speed: f32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            window: WindowConfig::default(),
            fixed_dt: 1.0 / 60.0,
            vsync: true,
            move_speed: 5.0,
            sprint_speed: 9.0,
            crouch_speed: 2.5,
        }
    }
}

pub enum NetworkSession {
    Host(HostSession),
    Client(ClientSession),
}

impl NetworkSession {
    pub fn update(&mut self) -> std::io::Result<Vec<EntityDelta>> {
        match self {
            Self::Host(h) => h.update(),
            Self::Client(c) => c.update(),
        }
    }

    pub fn send_entity_delta(&mut self, delta: &EntityDelta) -> std::io::Result<()> {
        match self {
            Self::Host(h) => h.send_entity_delta(delta),
            Self::Client(c) => c.send_entity_delta(delta),
        }
    }

    pub fn send_level_change_notice(&mut self, notice: &LevelChangeNotice) -> std::io::Result<()> {
        match self {
            Self::Host(h) => h.send_level_change_notice(notice),
            Self::Client(c) => c.send_level_change_notice(notice),
        }
    }

    pub fn drain_level_change_notices(&mut self) -> Vec<LevelChangeNotice> {
        match self {
            Self::Host(h) => h.drain_level_change_notices(),
            Self::Client(c) => c.drain_level_change_notices(),
        }
    }

    pub fn is_host(&self) -> bool {
        matches!(self, Self::Host(_))
    }

    pub fn is_connected_to_peer(&self) -> bool {
        match self {
            Self::Host(h) => h.has_peer(),
            Self::Client(c) => c.state() == ClientState::Connected,
        }
    }

    pub fn local_slot(&self) -> u8 {
        match self {
            Self::Host(_) => 0,
            Self::Client(c) => c.assigned_slot().unwrap_or(1),
        }
    }
}

pub struct EngineRuntime {
    pub config: EngineConfig,
    pub window: EngineWindow,
    pub timer: EngineTimer,
    pub input: EngineInput,
    pub camera: FirstPersonCamera,
    pub physics: StalkerController,
    pub renderer: Option<Dx12Renderer>,
    pub render_bridge: Option<RenderBridge>,
    pub audio: AudioManager,
    pub hud: HudOverlayState,
    pub hud_weapon: HudWeaponController,
    pub inventory: InventoryManager,
    pub pda: PdaManager,
    pub level_transition: LevelTransitionManager,
    pub network: Option<NetworkSession>,
    pub world: Option<LoadedWorld>,
    pub alife: Option<AlifeManager>,
    pub vfs: Option<Arc<VirtualFileSystem>>,
    pub item_grid_index: Option<Arc<ItemGridIndex>>,
    pub elapsed_sec: f32,
    pub running: bool,
    pause_menu: PauseMenu,
    backpack_animations: bool,
    live_options: LiveOptions,
    profile_options: LiveOptions,
    display_selection: (u32, [u32; 2]),
    visibility_scale: f32,
    camera_eye_height: f32,
}

impl EngineRuntime {
    /// Initialize full runtime, optionally creating and binding the DirectX 12 renderer
    /// and render graph pipeline bridge.
    pub fn new(
        config: EngineConfig,
        init_renderer: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::new_with_preferences(config, init_renderer, None)
    }

    /// Create the window in the saved screen mode before displaying it.
    pub fn new_with_preferences(
        config: EngineConfig,
        init_renderer: bool,
        preferences: Option<&std::path::Path>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let startup = preferences
            .and_then(|path| MenuSettings::load(path, MenuSettings::default()).ok())
            .unwrap_or_default();
        let mut window_config = config.window.clone();
        if startup.resolution != [0, 0] {
            [window_config.width, window_config.height] = startup.resolution;
        }
        let window = EngineWindow::new_with_screen_mode(&window_config, startup.borderless, startup.monitor)?;
        let timer = EngineTimer::new();
        let input = EngineInput::new();
        let camera = FirstPersonCamera::new(window.width(), window.height());
        let mut physics = StalkerController::default();
        physics.sync_from_eye(camera.position);
        let camera_eye_height = physics.active_eye_height();

        let (renderer, render_bridge) = if init_renderer {
            let mut r = Dx12Renderer::new(1)?;
            r.attach_window_with_frame_latency(window.hwnd(), window.width(), window.height(), config.window.visible)?;
            let rb = RenderBridge::new(&mut r, RenderBridgeConfig::default())?;
            (Some(r), Some(rb))
        } else {
            (None, None)
        };

        let audio = AudioManager::new(AudioManagerConfig {
            prefer_hardware_output: init_renderer && config.window.visible,
            ..Default::default()
        });

        Ok(Self {
            config,
            window,
            timer,
            input,
            camera,
            physics,
            renderer,
            render_bridge,
            audio,
            hud: HudOverlayState::default(),
            hud_weapon: HudWeaponController::default(),
            inventory: InventoryManager::new_starter(),
            pda: PdaManager::new(),
            level_transition: LevelTransitionManager::default(),
            network: None,
            world: None,
            alife: None,
            vfs: None,
            item_grid_index: None,
            elapsed_sec: 0.0,
            running: true,
            pause_menu: PauseMenu::default(),
            backpack_animations: true,
            live_options: LiveOptions::default(),
            profile_options: LiveOptions::default(),
            display_selection: (startup.monitor, startup.resolution),
            visibility_scale: 1.0,
            camera_eye_height,
        })
    }

    /// Attach a shared [`VirtualFileSystem`] for on-demand dynamic model/texture/audio streaming.
    pub fn attach_vfs(&mut self, vfs: Arc<VirtualFileSystem>) {
        self.attach_title_vfs(Arc::clone(&vfs));
        self.load_gameplay_assets(&vfs);
    }

    /// Attach the assets and preferences needed before showing the title menu.
    pub fn attach_title_vfs(&mut self, vfs: Arc<VirtualFileSystem>) {
        if self.vfs.as_ref().is_none_or(|mounted| !Arc::ptr_eq(mounted, &vfs)) {
            self.hud_weapon.reset_backpack_assets();
        }
        if let Ok(profile) = vfs.read_to_string_lossy("user.ltx") {
            if let Some(bridge) = &mut self.render_bridge {
                bridge.load_render_profile(&profile);
            }
            self.profile_options = LiveOptions::default();
            for line in profile.lines() {
                let mut args = line.split_whitespace();
                let (Some(command), Some(value)) = (args.next(), args.next())
                else {
                    continue;
                };
                self.profile_options.read(command, value);
                let Ok(value) = value.parse::<f32>() else { continue };
                match command {
                    "fov" if (5.0..180.0).contains(&value) => {
                        self.camera.fov_deg = value;
                        self.hud_weapon.base_world_fov_deg = value;
                    }
                    "hud_fov" if (0.1..=1.0).contains(&value) => {
                        self.hud_weapon.base_hud_fov_factor = value;
                    }
                    "rs_vis_distance" if (0.4..=1.5).contains(&value) => {
                        self.visibility_scale = value;
                    }
                    "head_bob_factor" if (0.0..=2.0).contains(&value) => {
                        self.hud_weapon.set_head_bob_factor(value);
                    }
                    _ => {}
                }
            }
        }
        self.pause_menu.reset_layouts();
        if let Some(bridge) = &mut self.render_bridge {
            bridge.reset_pause_fonts();
            bridge.load_ui_cursor(&vfs);
        }
        self.inventory.load_item_picker_default(&vfs);
        self.item_grid_index = None;
        self.audio.attach_vfs(Arc::clone(&vfs));
        self.pda.invalidate_map_cache();
        self.level_transition.invalidate_vfs_cache();
        self.vfs = Some(vfs);
    }

    fn load_gameplay_assets(&mut self, vfs: &VirtualFileSystem) {
        self.inventory.load_ui_layouts(vfs);
        let mut grid_index = ItemGridIndex::load_from_vfs(vfs);
        self.inventory.resolve_inventory_icons(&mut grid_index);
        let grid_index = Arc::new(grid_index);
        self.inventory.set_grid_index(Arc::clone(&grid_index));
        self.inventory.fit_bag_to_viewport(self.window.width(), self.window.height());
        self.item_grid_index = Some(grid_index);
        self.pda.ensure_world_maps_loaded(vfs);
        self.level_transition.ensure_game_levels_loaded(vfs);
    }

    /// Load rewrite-owned preferences after establishing the installed Anomaly defaults.
    pub fn load_extras_preferences(&mut self, path: std::path::PathBuf) {
        let defaults = MenuSettings {
            extras: Extras {
                backpack_animations: true,
                item_picker: self.inventory.item_picker_enabled(),
                menu_mouse_acceleration: false,
                menu_mouse_smoothing: false,
            },
            fov: self.hud_weapon.base_world_fov_deg,
            hud_fov: self.hud_weapon.base_hud_fov_factor,
            visibility_scale: self.visibility_scale,
            vsync: self.config.vsync,
            scene: self.render_bridge.as_ref().map(RenderBridge::scene_settings).unwrap_or_default(),
            live: self.profile_options,
            ..Default::default()
        };
        let settings = self.pause_menu.configure(defaults, Some(path));
        if self.world.is_none() && let Some(bridge) = &mut self.render_bridge {
            bridge.configure_texture_lod(settings.live.texture_lod);
        }
        if let Err(error) = self.apply_menu_settings(settings) {
            eprintln!("[options] Could not apply saved settings: {error}");
            let _ = self.apply_menu_settings(defaults);
            self.pause_menu.sync_screen_mode(self.window.is_borderless());
        }
    }

    fn apply_menu_settings(&mut self, settings: MenuSettings) -> windows::core::Result<()> {
        if self.config.window.visible {
            let selection = (settings.monitor, settings.resolution);
            if self.display_selection != selection {
                let size = if settings.resolution == [0, 0] {
                    [self.config.window.width, self.config.window.height]
                } else {
                    settings.resolution
                };
                self.window.apply_display(settings.borderless, settings.monitor, size)?;
                self.display_selection = selection;
                self.inventory.fit_bag_to_viewport(self.window.width(), self.window.height());
            } else if self.window.is_borderless() != settings.borderless {
                self.window.toggle_fullscreen()?;
                self.inventory.fit_bag_to_viewport(self.window.width(), self.window.height());
            }
        }
        self.backpack_animations = settings.extras.backpack_animations;
        self.inventory.set_item_picker_enabled(settings.extras.item_picker);
        self.camera.fov_deg = settings.fov;
        self.hud_weapon.base_world_fov_deg = settings.fov;
        self.hud_weapon.base_hud_fov_factor = settings.hud_fov;
        self.visibility_scale = settings.visibility_scale;
        self.config.vsync = settings.vsync;
        self.live_options = settings.live;
        self.input.set_sensitivity(settings.live.mouse_sensitivity / 50.0);
        self.inventory.set_hud_visible(settings.live.draw_hud);
        self.hud_weapon.set_head_bob_factor(settings.live.head_bob.unwrap_or(1.0));
        if let Some(bridge) = &mut self.render_bridge {
            bridge.set_scene_settings(settings.scene);
            bridge.set_hud_visibility(settings.live.draw_hud, settings.live.draw_weapon);
            bridge.set_geometry_optimization(settings.live.static_optimization, settings.live.dynamic_optimization, settings.live.optimize_shadows);
        }
        self.audio.set_category_volume(xray_audio::AudioCategory::Ambient, settings.live.ambient_volume);
        self.audio.set_wind_enabled(settings.live.wind_sound);
        self.audio.set_master_volume(settings.master_volume);
        Ok(())
    }

    fn sync_cursor(&mut self) {
        let drawn = self.render_bridge.as_ref().is_some_and(|bridge| bridge.ui_cursor_drawn);
        let mode = if self.level_transition.is_loading() {
            CursorMode::Hidden
        } else if self.pause_menu.is_open() {
            CursorMode::Menu {
                drawn,
                acceleration: self.pause_menu.settings().extras.menu_mouse_acceleration,
            }
        } else if !self.hud_weapon.backpack_blocks_input()
            && (self.inventory.is_modal_open() || self.pda.open || self.level_transition.is_modal_open())
        {
            if drawn { CursorMode::Drawn } else { CursorMode::System }
        } else {
            CursorMode::Captured
        };
        self.window.set_cursor_mode(mode, &mut self.input);
    }

    fn render_pause_menu(&mut self) -> windows::core::Result<()> {
        if let (Some(renderer), Some(bridge)) = (&mut self.renderer, &mut self.render_bridge) {
            renderer.begin_frame()?;
            let cursor = self.pause_menu.pointer_position(self.input.mouse_position());
            bridge.render_pause_menu(
                renderer, &self.pause_menu, self.vfs.as_deref(), self.network.is_none(), cursor,
            )?;
            renderer.end_frame(self.config.vsync)?;
        }
        self.sync_cursor();
        Ok(())
    }

    /// Open the title menu before any level has been started.
    pub fn show_main_menu(&mut self) {
        self.pause_menu.open_title();
        self.pause_menu.refresh_saves(self.vfs.as_deref());
        self.audio.set_gameplay_paused(true);
        self.sync_cursor();
    }

    /// Shared level and save entry point for the launcher and title menu.
    pub fn start_game_from_vfs(
        &mut self,
        vfs: &VirtualFileSystem,
        level: Option<String>,
        save: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.window.set_cursor_mode(CursorMode::Hidden, &mut self.input);
        let result = self.start_game_with_loading_screen(vfs, level, save);
        self.sync_cursor();
        self.timer.skip_frame();
        if self.running { result } else { Ok(()) }
    }

    fn start_game_with_loading_screen(
        &mut self,
        vfs: &VirtualFileSystem,
        level: Option<String>,
        save: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::loading_screen::{LoadingScreen, LoadStage};

        let mut loading = self.renderer.is_some().then(LoadingScreen::default);
        self.present_loading(vfs, loading.as_mut(), LoadStage::ReadSave)?;
        let mut alife = save.map(|path| AlifeManager::load_from_vfs(vfs, path)).transpose()?.unwrap_or_default();
        self.present_loading(vfs, loading.as_mut(), LoadStage::ResolveLevel)?;
        if save.is_some() {
            alife.restore_game_graph(vfs);
        }
        let level_dir = level.unwrap_or_else(|| {
            let level = alife.level_name.as_str();
            let level = if level.is_empty() {
                alife.graph_and_quests.graph_mappings.iter()
                    .find(|mapping| !mapping.level_name.is_empty())
                    .map_or("l01_escape", |mapping| mapping.level_name.as_str())
            } else {
                level
            };
            resolve_level_vfs_dir(Some(vfs), level)
        });
        if let Some(screen) = &mut loading {
            screen.set_level(vfs, &level_dir, self.inventory.ui_language());
        }
        let config = LevelLoadConfig { level_dir, ..Default::default() };
        eprintln!("[engine] Loading level from VFS: {}", config.level_dir);
        self.load_world(vfs, &config, save, alife, loading.as_mut())?;
        self.present_loading(vfs, loading.as_mut(), LoadStage::Ready)?;
        eprintln!("[engine] Level loaded and synced to GPU successfully");
        self.pause_menu.close();
        self.audio.set_gameplay_paused(false);
        Ok(())
    }

    fn present_loading(
        &mut self,
        vfs: &VirtualFileSystem,
        screen: Option<&mut crate::loading_screen::LoadingScreen>,
        stage: crate::loading_screen::LoadStage,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (Some(screen), Some(renderer)) = (screen, &mut self.renderer) else {
            return Ok(());
        };
        if !self.window.poll_events(&mut self.input) {
            self.running = false;
            return Err(std::io::Error::from(std::io::ErrorKind::Interrupted).into());
        }
        let (width, height) = (self.window.width(), self.window.height());
        if (renderer.width, renderer.height) != (width, height) {
            renderer.resize(width, height)?;
            self.camera.resize(width, height);
            self.inventory.fit_bag_to_viewport(width, height);
        }
        renderer.begin_frame()?;
        screen.draw(renderer, vfs, stage)?;
        renderer.end_frame(self.config.vsync)?;
        Ok(())
    }

    /// Hydrate player inventory & `item_remaining_uses` from a host/player `.scoc` file.
    pub fn attach_host_scoc(&mut self, scoc: &ScocFile) {
        self.inventory.load_from_scoc(scoc);
        self.inventory.sync_hud_weapon(&mut self.hud_weapon);
    }

    /// Attach a peer-to-peer co-op multiplayer session.
    pub fn attach_network(&mut self, session: NetworkSession) {
        self.network = Some(session);
    }

    /// Attach a streamed level world bundle.
    pub fn attach_world(&mut self, world: LoadedWorld) {
        let lvl = canonical_level_name(&world.level_dir);
        self.set_world(world);
        self.level_transition.discover_changers_with_vfs(
            &lvl,
            self.world.as_ref(),
            self.alife.as_ref(),
            self.vfs.as_deref(),
        );
    }

    fn set_world(&mut self, mut world: LoadedWorld) {
        self.hud_weapon.reset_locomotion();
        if let Some(alife) = &self.alife {
            world.weather.apply_scop_weather(&alife.weather_snapshot);
        }
        if let Some(rb) = &mut self.render_bridge {
            rb.invalidate_world();
        }
        self.audio
            .set_occlusion_mesh(world.sound_occlusion.clone().map(Arc::new));
        self.world = Some(world);
    }

    fn update_actor_camera(&mut self, dt: f32) {
        // CActor::cam_Update interpolates eye height separately from the active collision box.
        let target = self.physics.active_eye_height();
        self.camera_eye_height += (target - self.camera_eye_height) * (4.0 * dt).min(1.0);
        let [x, y, z] = self.physics.feet_position;
        self.camera.position = [x, y + self.camera_eye_height, z];
    }

    fn apply_travel_rejection(&mut self) {
        if let Some((feet, angles)) = self.level_transition.take_reject_position() {
            self.physics.feet_position = feet;
            self.physics.velocity = [0.0; 3];
            self.update_actor_camera(0.0);
            if let Some([pitch, yaw]) = angles {
                self.camera.pitch = pitch;
                self.camera.yaw = yaw;
            }
            if let Some(alife) = self.alife.as_mut() {
                alife.set_host_camera_transform(
                    self.physics.eye_position(), self.camera.yaw, self.camera.pitch, [0.0; 3],
                );
            }
        }
    }

    fn render_world_frame(&mut self, dt: f32) -> Result<(), Box<dyn std::error::Error>> {
        if let (Some(r), Some(rb)) = (&mut self.renderer, &mut self.render_bridge) {
            let animated_camera = self.hud_weapon.backpack_camera_offset()
                .map(|offset| self.camera.with_render_offset(&offset))
                .or_else(|| self.hud_weapon.movement_camera(&self.camera));
            rb.queue_ui_cursor((!self.input.is_cursor_locked() && !self.level_transition.is_loading())
                .then(|| self.input.mouse_position()));
            r.begin_frame()?;
            rb.render_frame_with_transition(
                r,
                animated_camera.as_ref().unwrap_or(&self.camera),
                self.world.as_ref(),
                self.alife.as_ref(),
                self.vfs.as_deref(),
                &self.hud,
                Some(&mut self.hud_weapon),
                Some(&self.inventory),
                Some(&mut self.pda),
                Some(&self.level_transition),
                dt,
                self.elapsed_sec,
            )?;
            r.end_frame(self.config.vsync)?;
        }
        self.sync_cursor();
        Ok(())
    }

    /// Attach an ALife simulation manager and synchronize camera, physics, inventory & weather initial state.
    pub fn attach_alife(&mut self, alife: AlifeManager) {
        // Hydrate inventory from ALife entities
        self.inventory
            .hydrate_from_alife(&alife, self.item_grid_index.as_deref());
        self.inventory.sync_hud_weapon(&mut self.hud_weapon);
        if let Some(native) = &self.inventory.native_inventory {
            self.hud_weapon.active_slot = native.active_slot;
        }

        self.inventory.actor_stats = alife.actor_stats.clone();
        if self.backpack_animations && let Some(vfs) = &self.vfs {
            self.hud_weapon.preload_backpack_sounds(
                vfs, self.inventory.actor_stats.community_index, &mut self.audio,
            );
        }
        if let (Some(vfs), Some(renderer), Some(bridge)) = (&self.vfs, &mut self.renderer, &mut self.render_bridge)
            && let Err(error) = bridge.preload_inventory_art(renderer, &self.inventory, vfs)
        {
            eprintln!("[inventory] Could not preload panel textures: {error}");
        }
        let (mut pos, mut angles, hp) = if let Some(actor) = alife.host_actor()
            && actor.position != [0.0, 0.0, 0.0]
        {
            (actor.position, [actor.angle[0], actor.angle[1]], actor.health)
        } else {
            (
                alife.actor_stats.position,
                [alife.actor_stats.angles[0], alife.actor_stats.angles[1]],
                alife.actor_stats.health,
            )
        };

        if let Some(world) = &self.world {
            let current_level = canonical_level_name(&world.level_dir);
            let save_level = canonical_level_name(&alife.level_name);
            let level_mismatch = !save_level.is_empty() && current_level != save_level;
            if level_mismatch {
                eprintln!(
                    "[engine] Savegame level mismatch (save on '{}', running '{}'); relocating actor to level spawn",
                    save_level, current_level
                );
                if let Some((spawn_pos, spawn_ang)) = world.default_actor_spawn() {
                    pos = spawn_pos;
                    angles = [spawn_ang[0], spawn_ang[1]];
                }
            }

            if let Some(cform) = &world.cform {
                let bvh = cform.build_bvh();
                let aabb = bvh.aabb();
                let in_bounds = pos[0] >= aabb.min[0] && pos[0] <= aabb.max[0] && pos[2] >= aabb.min[2] && pos[2] <= aabb.max[2];
                if !in_bounds {
                    eprintln!("[engine] Actor position {:?} outside level bounds; relocating to level spawn", pos);
                    if let Some((spawn_pos, spawn_ang)) = world.default_actor_spawn() {
                        pos = spawn_pos;
                        angles = [spawn_ang[0], spawn_ang[1]];
                    }
                }
                let sky_y = (pos[1] + 50.0).max(aabb.max[1] + 5.0).min(aabb.max[1] + 200.0);
                let ray_origin = [pos[0], sky_y, pos[2]];
                let ray_dist = (sky_y - aabb.min[1] + 10.0).max(50.0);
                if let Some(hit) = bvh.raycast_nearest(ray_origin, [0.0, -1.0, 0.0], ray_dist, false) {
                    let ground_y = hit.point[1];
                    if pos[1] < ground_y || pos[1] > ground_y + 30.0 {
                        pos[1] = ground_y + 1.8;
                    }
                }
            }
        }

        self.camera.position = pos;
        self.camera.pitch = angles[0];
        self.camera.yaw = angles[1];
        self.physics.sync_from_eye(self.camera.position);
        self.camera_eye_height = self.physics.active_eye_height();

        if let Some(world) = &self.world
            && let Some(cform) = &world.cform
        {
            let bvh = cform.build_bvh();
            if self.physics.snap_to_ground(&bvh, 80.0, 80.0) {
                self.camera.position = self.physics.eye_position();
            }
        }

        self.inventory.actor_stats.health = hp.clamp(0.0, 1.0);
        self.hud.health = self.inventory.actor_stats.health.clamp(0.0, 1.0);
        self.hud.stamina = self.inventory.actor_stats.stamina.clamp(0.0, 1.0);
        if let Some(world) = &mut self.world {
            world.weather.apply_scop_weather(&alife.weather_snapshot);
            world.weather.time_factor = alife.time_factor;
        }
        let lvl = self.world.as_ref().map_or(alife.level_name.as_str(), |world| &world.level_dir);
        let lvl = canonical_level_name(lvl);
        self.alife = Some(alife);
        self.level_transition.discover_changers_with_vfs(
            &lvl,
            self.world.as_ref(),
            self.alife.as_ref(),
            self.vfs.as_deref(),
        );
    }

    /// Programmatically start a dynamic level transition and broadcast `PrepareTransition` if networked.
    pub fn initiate_level_transition(
        &mut self,
        target_level: &str,
        spawn_pos: [f32; 3],
        spawn_angles: [f32; 3],
    ) -> bool {
        let local_slot = self.network.as_ref().map_or(0, NetworkSession::local_slot);
        let networked = self
            .network
            .as_ref()
            .is_some_and(NetworkSession::is_connected_to_peer);
        let maybe_notice = self.level_transition.begin_transition(
            target_level,
            spawn_pos,
            spawn_angles,
            local_slot,
            networked,
        );
        let started = self.level_transition.is_loading();
        if let Some(notice) = maybe_notice
            && let Some(session) = self.network.as_mut()
        {
            let _ = session.send_level_change_notice(&notice);
        }
        started
    }

    /// Synchronize currently attached world geometry, textures, lights, and grass details onto GPU.
    pub fn sync_world_to_gpu(
        &mut self,
        vfs: Option<&VirtualFileSystem>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let (Some(r), Some(rb), Some(w)) =
            (&mut self.renderer, &mut self.render_bridge, &mut self.world)
        {
            rb.sync_world(r, w, vfs)?;
            w.drop_cpu_geometry_after_gpu_upload();
        }
        Ok(())
    }

    /// Stream level world assets and optional `.scop` savegame from `VirtualFileSystem`.
    pub fn load_world_and_save_from_vfs(
        &mut self,
        vfs: &VirtualFileSystem,
        level_config: &LevelLoadConfig,
        scop_vpath: Option<&str>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let alife = match scop_vpath {
            Some(path) => {
                let mut alife = AlifeManager::load_from_vfs(vfs, path)?;
                alife.restore_game_graph(vfs);
                alife
            }
            None => AlifeManager::default(),
        };
        self.load_world_with_alife(vfs, level_config, scop_vpath, alife)
    }

    /// Load a level using the save state already parsed during launch.
    pub fn load_world_with_alife(
        &mut self,
        vfs: &VirtualFileSystem,
        level_config: &LevelLoadConfig,
        scop_vpath: Option<&str>,
        alife: AlifeManager,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.load_world(vfs, level_config, scop_vpath, alife, None)
    }

    fn load_world(
        &mut self,
        vfs: &VirtualFileSystem,
        level_config: &LevelLoadConfig,
        scop_vpath: Option<&str>,
        mut alife: AlifeManager,
        mut loading: Option<&mut crate::loading_screen::LoadingScreen>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::loading_screen::LoadStage;

        let mut world = WorldLoader::load_with_stages(vfs, level_config, |stage| {
            self.present_loading(vfs, loading.as_deref_mut(), stage)
        })?;
        self.present_loading(vfs, loading.as_deref_mut(), LoadStage::RestoreActor)?;
        if self.item_grid_index.is_none()
            && let Some(mounted_vfs) = self.vfs.clone()
        {
            self.load_gameplay_assets(&mounted_vfs);
        }
        if self.renderer.is_some() && level_config.resolve_visual_meshes {
            world.drop_source_geometry();
        }

        if alife.entities.is_empty()
            && let Some(spawn) = &world.level_spawn
        {
            alife.seed_from_level_spawn(&world.level_dir, spawn);
        }
        let companion = scop_vpath.and_then(|path| {
            let path = format!("{}.scoc", path.trim_end_matches(".scop"));
            xray_formats::vfs_bridge::load_scoc_from_vfs(vfs, &path).ok()
        });
        if alife.weather_snapshot.current_weather.is_empty()
            && let Some(weather) = companion.as_ref().and_then(|save| save.root.get_str("weather_manager"))
                .and_then(|value| value.as_table())
        {
            let cycle = |key| {
                weather.get_str(key)?.as_xray_string().filter(|name| {
                    !name.is_empty() && world.weather.weather_lib.as_ref().is_none_or(|lib| lib.cycles.contains_key(name))
                })
            };
            // Anomaly's WeatherManager keeps the active preset in script-side m_data.
            if let Some(current) = ["curr_weather", "weather_file", "preset"].into_iter().find_map(cycle) {
                alife.weather_snapshot.next_weather = cycle("next_weather").unwrap_or_else(|| current.clone());
                alife.weather_snapshot.current_weather = current;
                eprintln!("[engine] Restored weather cycle from companion save: {}", alife.weather_snapshot.current_weather);
            }
        }
        self.set_world(world);
        self.attach_alife(alife);

        if let Some(scoc) = companion {
            let peer = scoc.extract_peer_state();
            if !peer.inventory.is_empty() {
                eprintln!(
                    "[engine] Loaded {} inventory items from companion .scoc state",
                    peer.inventory.len()
                );
                self.attach_host_scoc(&scoc);
            } else {
                self.inventory.restore_saved_item_uses(&peer);
            }
        }

        self.present_loading(vfs, loading, LoadStage::Upload)?;
        self.sync_world_to_gpu(Some(vfs))?;
        if self.renderer.is_some() {
            self.hud_weapon.ensure_active_ogfs_loaded(vfs);
        }
        Ok(())
    }

    /// Advance one frame of the game loop. Returns `false` when window closes or user quits.
    pub fn step_frame(&mut self) -> Result<bool, Box<dyn std::error::Error>> {
        let start = std::time::Instant::now();
        let running = self.step_frame_inner()?;
        let limit = self.live_options.frame_limit;
        if running && self.renderer.is_some() && limit > 0 {
            let interval = std::time::Duration::from_secs_f64(1.0 / f64::from(limit));
            if let Some(remaining) = interval.checked_sub(start.elapsed()) {
                std::thread::sleep(remaining);
            }
        }
        Ok(running)
    }

    fn step_frame_inner(&mut self) -> Result<bool, Box<dyn std::error::Error>> {
        if !self.running {
            return Ok(false);
        }

        if let Some(renderer) = &mut self.renderer {
            renderer.prepare_menu_frame(self.pause_menu.is_open() && self.window.is_foreground())?;
        }

        // 1. Process OS window messages
        let previous_size = (self.window.width(), self.window.height());
        let active = self.window.poll_events(&mut self.input);
        if !active {
            self.running = false;
            return Ok(false);
        }

        if self.config.window.visible && self.level_transition.active_prompt.is_none()
            && self.input.is_key_just_pressed(EngineInput::VK_F11)
        {
            match self.window.toggle_fullscreen() {
                Ok(()) => {
                    if let Err(err) = self.pause_menu.save_screen_mode(self.window.is_borderless()) {
                        eprintln!("[options] Could not save screen mode: {err}");
                    }
                }
                Err(err) => eprintln!("[window] Could not toggle fullscreen: {err}"),
            }
        }

        // Monolith continues simulation while inactive and skips submitting frames.
        let render_active = !self.config.window.visible || self.window.is_foreground();
        if !render_active {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        // 2. Handle window resize
        let (width, height) = (self.window.width(), self.window.height());
        if (width, height) != previous_size {
            self.inventory.fit_bag_to_viewport(width, height);
        }
        self.camera.resize(width, height);
        if let Some(r) = &mut self.renderer && (r.stats().width, r.stats().height) != (width, height) {
            r.resize(width, height)?;
        }

        // Escape belongs to the topmost dialog. The level only receives it when
        // the pause menu is closed, just as CLevel::IR_OnKeyboardPress does.
        let open_pause_menu = !self.pause_menu.is_open()
            && self.input.is_action_just_pressed(Action::Menu)
            && !self.level_transition.is_loading()
            && !self.level_transition.is_modal_open()
            && !self.inventory.is_modal_open()
            && !self.pda.open
            && !self.hud_weapon.backpack_blocks_input();
        if open_pause_menu || self.pause_menu.is_open() {
            self.pause_menu.sync_layouts(
                self.vfs.as_deref(), [width, height], self.network.is_none(), self.inventory.ui_language(),
            );
        }
        if self.pause_menu.is_open() {
            let drawn_cursor = render_active && self.render_bridge.as_ref().is_some_and(|bridge| bridge.ui_cursor_drawn);
            match self.pause_menu.handle_input(&self.input, width, height, drawn_cursor) {
                MenuOutcome::Quit => {
                    self.window.set_cursor_mode(CursorMode::System, &mut self.input);
                    self.running = false;
                    return Ok(false);
                }
                MenuOutcome::Resume => {
                    self.audio.set_gameplay_paused(false);
                    self.sync_cursor();
                    self.timer.skip_frame();
                    return Ok(true);
                }
                MenuOutcome::Apply(settings) => {
                    let previous = self.pause_menu.settings();
                    let result = self.apply_menu_settings(settings)
                        .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
                        .and_then(|()| Ok(self.pause_menu.save_settings()?));
                    if let Err(error) = result {
                        eprintln!("[options] Could not apply settings: {error}");
                        if let Err(error) = self.apply_menu_settings(previous) {
                            eprintln!("[options] Could not restore settings: {error}");
                        }
                        self.pause_menu.settings_failed();
                    }
                    self.sync_cursor();
                    return Ok(true);
                }
                MenuOutcome::Start(save) => {
                    if let Some(vfs) = self.vfs.clone()
                        && let Err(error) = self.start_game_from_vfs(&vfs, None, save.as_deref())
                    {
                        eprintln!("[engine] Could not start game: {error}");
                        self.pause_menu.load_failed("Could not load the game. See the engine log.".to_owned());
                    }
                    return Ok(true);
                }
                MenuOutcome::Title => {
                    self.world = None;
                    self.alife = None;
                    self.network = None;
                    self.show_main_menu();
                    return Ok(true);
                }
                MenuOutcome::Stay => {}
            }
        } else if open_pause_menu {
            self.pause_menu.open();
            self.pause_menu.refresh_saves(self.vfs.as_deref());
            self.audio.set_gameplay_paused(true);
        }
        let menu_open = self.pause_menu.is_open();
        if menu_open && self.network.is_none() {
            self.sync_cursor();
            self.timer.skip_frame();
            if render_active {
                self.render_pause_menu()?;
            }
            return Ok(true);
        }

        if self.network.is_none() && self.level_transition.active_prompt.is_some() {
            self.sync_cursor();
            self.level_transition.prepare_travel_dialog(
                self.vfs.as_deref(), [width, height], self.inventory.ui_language(),
            );
            self.level_transition.handle_input(&self.input, width, height, 0, false, Some(&mut self.audio));
            self.apply_travel_rejection();
            self.timer.skip_frame();
            if self.level_transition.active_prompt.is_none() {
                self.audio.set_gameplay_paused(false);
            }
            self.sync_cursor();
            if render_active {
                self.render_world_frame(0.0)?;
            }
            return Ok(true);
        }

        // 3. Update timer
        let dt = self.timer.tick();
        self.elapsed_sec += dt;
        self.level_transition.advance_invitation_clock(self.timer.raw_delta_time());

        // If a multi-stage level transition is active, pump network sync + advance loader + render loading screen
        if self.level_transition.is_loading() {
            self.sync_cursor();
            let local_slot = self.network.as_ref().map_or(0, NetworkSession::local_slot);
            if let Some(session) = self.network.as_mut() {
                if let Ok(deltas) = session.update()
                    && let Some(mgr) = self.alife.as_mut()
                {
                    for delta in &deltas {
                        mgr.apply_network_delta(delta);
                    }
                }
                for notice in session.drain_level_change_notices() {
                    self.level_transition.handle_network_notice(&notice, local_slot);
                }
            }

            let is_host = self
                .network
                .as_ref()
                .is_none_or(NetworkSession::is_host);
            let has_connected_peer = self
                .network
                .as_ref()
                .is_some_and(NetworkSession::is_connected_to_peer);
            let step_out = self.level_transition.step_transition(
                dt,
                self.vfs.as_deref(),
                &mut self.world,
                &mut self.alife,
                &mut self.renderer,
                &mut self.render_bridge,
                &mut self.inventory,
                &mut self.hud_weapon,
                &mut self.camera,
                &mut self.physics,
                &mut self.audio,
                is_host,
                has_connected_peer,
                local_slot,
            );
            if let Some(session) = self.network.as_mut() {
                for notice in &step_out.outgoing_notices {
                    let _ = session.send_level_change_notice(notice);
                }
            }
            if step_out.completed {
                self.camera_eye_height = self.physics.active_eye_height();
                if let Some(mgr) = self.alife.as_ref() {
                    self.hud.health = mgr.actor_stats.health.clamp(0.0, 1.0);
                    self.hud.stamina = mgr.actor_stats.stamina.clamp(0.0, 1.0);
                }
                self.sync_cursor();
            }

            if render_active && let (Some(r), Some(rb)) = (&mut self.renderer, &mut self.render_bridge) {
                r.begin_frame()?;
                rb.render_frame_with_transition(
                    r,
                    &self.camera,
                    self.world.as_ref(),
                    self.alife.as_ref(),
                    self.vfs.as_deref(),
                    &self.hud,
                    Some(&mut self.hud_weapon),
                    Some(&self.inventory),
                    Some(&mut self.pda),
                    Some(&self.level_transition),
                    dt,
                    self.elapsed_sec,
                )?;
                r.end_frame(self.config.vsync)?;
            }
            return Ok(true);
        }

        // Ignore modal and gameplay bindings until the backpack transition is complete.
        let inventory_was_transitioning = self.hud_weapon.backpack_blocks_input();
        if self.hud_weapon.advance_backpack(self.timer.raw_delta_time(), &mut self.audio) {
            self.inventory.set_open(true, None);
        }
        let travel_prompt_open = self.level_transition.active_prompt.is_some();
        if !menu_open && !travel_prompt_open && !inventory_was_transitioning && self.input.is_action_just_pressed(Action::Menu) {
            if self.inventory.dialogue.is_some() {
                self.inventory.dialogue = None;
                self.audio.play_ui_close();
            } else if self.inventory.open {
                let animated = self.backpack_animations && self.hud_weapon.close_backpack(&mut self.audio);
                self.inventory.set_open(false, (!animated).then_some(&mut self.audio));
            } else if self.pda.open {
                self.pda.set_open(false, Some(&mut self.audio));
            }
        } else if !menu_open && !travel_prompt_open && !inventory_was_transitioning && self.input.is_action_just_pressed(Action::Inventory) {
            if self.inventory.dialogue.is_some() {
                self.inventory.dialogue = None;
            }
            if !self.inventory.open && self.pda.open {
                self.pda.open = false;
            }
            if self.inventory.open {
                let animated = self.backpack_animations && self.hud_weapon.close_backpack(&mut self.audio);
                self.inventory.set_open(false, (!animated).then_some(&mut self.audio));
            } else if !self.backpack_animations || !self.vfs.as_deref().is_some_and(|vfs| {
                self.hud_weapon.start_backpack(
                    vfs,
                    self.inventory.actor_stats.community_index,
                    self.physics.crouching || self.input.is_action_down(Action::Crouch),
                    &mut self.audio,
                )
            }) {
                self.inventory.set_open(true, Some(&mut self.audio));
            }
        } else if !menu_open && !travel_prompt_open && !inventory_was_transitioning && self.input.is_action_just_pressed(Action::Pda) {
            if !self.pda.open && (self.inventory.open || self.inventory.dialogue.is_some()) {
                if self.backpack_animations && self.inventory.open && self.hud_weapon.close_backpack(&mut self.audio) {
                    self.inventory.set_open(false, None);
                } else {
                    self.inventory.set_open(false, None);
                    self.pda.toggle(Some(&mut self.audio));
                }
                self.inventory.dialogue = None;
            } else {
                self.pda.toggle(Some(&mut self.audio));
            }
        }

        let inventory_input_locked = inventory_was_transitioning || self.hud_weapon.backpack_blocks_input();
        let modal_open = self.inventory.is_modal_open()
            || self.pda.open
            || self.level_transition.is_modal_open()
            || inventory_input_locked || menu_open;
        self.sync_cursor();
        if !modal_open {
            for slot in 0..crate::ui_inventory::QUICK_SLOT_COUNT {
                if self.input.is_key_just_pressed(EngineInput::VK_F1 + slot) {
                    self.inventory.use_quick_slot(slot, None, self.alife.as_mut(), Some(&mut self.audio));
                }
            }
        }

        // 4. Update camera orientation from mouse delta & compute world-space XZ wish vector
        if !modal_open && self.input.is_cursor_locked() {
            let (dx, dy) = self.input.mouse_delta();
            if dx != 0.0 || dy != 0.0 {
                let aiming = self.hud_weapon.state == WeaponState::Aiming;
                let fov_scale = self.camera.fov_deg / self.hud_weapon.base_world_fov_deg;
                let aim_scale = if aiming { self.live_options.aim_sensitivity } else { 1.0 };
                let vertical = if self.live_options.invert_mouse { -0.75 } else { 0.75 };
                self.camera.rotate(dx, dy * vertical, self.input.sensitivity() * fov_scale * aim_scale);
            }
        }

        let intent = if modal_open {
            [0.0, 0.0]
        } else {
            self.input.movement_intent()
        };
        let crouch_held = self.hud_weapon.backpack_crouch()
            .unwrap_or((!modal_open || inventory_was_transitioning) && self.input.is_action_down(Action::Crouch));
        let moving_intent = intent[0].abs() > 0.01 || intent[1].abs() > 0.01;
        let sprinting = !modal_open
            && self.input.is_action_down(Action::Sprint)
            && !crouch_held
            && moving_intent
            && self.inventory.actor_stats.stamina > 0.05;
        if sprinting {
            self.inventory.actor_stats.stamina =
                (self.inventory.actor_stats.stamina - 0.18 * dt).clamp(0.0, 1.0);
        } else {
            self.inventory.actor_stats.stamina =
                (self.inventory.actor_stats.stamina + 0.14 * dt).clamp(0.0, 1.0);
        }
        if self.inventory.actor_stats.bleeding > 0.001 {
            self.inventory.actor_stats.health = (self.inventory.actor_stats.health
                - self.inventory.actor_stats.bleeding * 0.02 * dt)
                .clamp(0.0, 1.0);
        }

        let mut speed = self.config.move_speed;
        if sprinting {
            speed = self.config.sprint_speed;
        } else if crouch_held {
            speed = self.config.crouch_speed;
        }

        let forward_horiz = [self.camera.yaw.sin(), self.camera.yaw.cos()];
        let right_full = self.camera.right();
        let wish_xz = [
            right_full[0] * intent[0] + forward_horiz[0] * intent[1],
            right_full[2] * intent[0] + forward_horiz[1] * intent[1],
        ];
        let mut jump_pending = !modal_open && self.input.is_action_just_pressed(Action::Jump);

        // Use pre-built BVH acceleration structure from `LoadedWorld`
        let cform_bvh = self
            .world
            .as_ref()
            .and_then(|w| w.cform.as_ref())
            .map(|c| c.build_bvh());
        let gamemtl_ref = self.world.as_ref().and_then(|w| w.gamemtl.as_ref());

        // 5. Fixed-timestep simulation steps (capsule physics, footsteps, ALife, network sync)
        let fixed_dt = self.config.fixed_dt;
        let physics = &mut self.physics;
        let camera = &self.camera;
        let net = &mut self.network;
        let alife = &mut self.alife;
        let hud = &mut self.hud;
        let audio = &mut self.audio;
        let level_transition = &mut self.level_transition;
        self.timer.step_fixed(fixed_dt, |f_dt| {
            let jump_req = std::mem::take(&mut jump_pending);
            physics.step(
                wish_xz,
                speed,
                jump_req,
                crouch_held,
                f_dt,
                cform_bvh.as_ref(),
            );
            let horiz_speed = physics.velocity[0].hypot(physics.velocity[2]);
            audio.step_footsteps(
                f_dt,
                physics.feet_position,
                horiz_speed,
                physics.grounded,
                physics.crouching,
                physics.ground_material,
                gamemtl_ref,
            );

            if let Some(session) = net.as_mut() {
                let local_slot = session.local_slot();
                if let Ok(deltas) = session.update()
                    && let Some(mgr) = alife.as_mut()
                {
                    for delta in &deltas {
                        mgr.apply_network_delta(delta);
                    }
                }
                for notice in session.drain_level_change_notices() {
                    level_transition.handle_network_notice(&notice, local_slot);
                }
            }
            if let Some(mgr) = alife.as_mut() {
                mgr.set_host_camera_transform(
                    physics.eye_position(),
                    camera.yaw,
                    camera.pitch,
                    physics.velocity,
                );
                if let Some(actor) = mgr.host_actor() {
                    hud.health = actor.health.clamp(0.0, 1.0);
                }
                mgr.step(f_dt);
                if let Some(session) = net.as_mut() {
                    for delta in mgr.collect_outgoing_deltas() {
                        let _ = session.send_entity_delta(&delta);
                    }
                }
            }
        });
        self.update_actor_camera(dt);

        // Sync any pending weapon loadout edits from Inventory into HudWeaponController
        if self.inventory.hud_sync_dirty {
            self.inventory.sync_hud_weapon(&mut self.hud_weapon);
        }

        // Attach VFS asset cache to HUD viewmodels if already mounted
        if let Some(vfs) = &self.vfs {
            self.hud_weapon.ensure_active_ogfs_loaded(vfs);
            self.hud_weapon.prepare_backpack_weapon_draw(vfs);
        }

        // Step first-person weapon state machine (suppress firing/ADS/swaps when a modal UI is open)
        let weapon_input = if modal_open {
            self.input.without_combat_inputs()
        } else {
            self.input.clone()
        };
        let _shot = self.hud_weapon.step(
            dt,
            &weapon_input,
            &mut self.camera,
            self.physics.velocity,
            self.elapsed_sec,
            self.world.as_ref(),
            self.alife.as_mut(),
            Some(&mut self.audio),
        );
        let moving_on_ground = moving_intent && self.physics.grounded
            && self.physics.velocity[0].hypot(self.physics.velocity[2]) > 0.01;
        self.hud_weapon.step_locomotion(
            dt, moving_on_ground, self.physics.crouching, sprinting,
            [self.inventory.actor_stats.health, self.inventory.actor_stats.stamina],
        );

        let vw = self.window.width();
        let vh = self.window.height();

        // Check level changer trigger volumes & travel confirmation prompt when no Inventory/PDA is open
        if !menu_open && !inventory_input_locked && !self.inventory.is_modal_open() && !self.pda.open && !self.level_transition.is_loading()
        {
            let local_slot = self.network.as_ref().map_or(0, NetworkSession::local_slot);
            let networked = self
                .network
                .as_ref()
                .is_some_and(NetworkSession::is_connected_to_peer);
            let actor_center = [
                self.physics.feet_position[0],
                self.physics.feet_position[1] + 0.9,
                self.physics.feet_position[2],
            ];
            let prompt_was_open = self.level_transition.active_prompt.is_some();
            if self.inventory.actor_stats.health > 0.0
                && let Some(notice) =
                self.level_transition
                    .scan_player_triggers(actor_center, local_slot, networked)
                && let Some(session) = self.network.as_mut()
            {
                let _ = session.send_level_change_notice(&notice);
            }
            if self.level_transition.active_prompt.is_some() {
                self.level_transition.prepare_travel_dialog(
                    self.vfs.as_deref(), [vw, vh], self.inventory.ui_language(),
                );
                self.sync_cursor();
                if self.network.is_none() {
                    self.audio.set_gameplay_paused(true);
                }
            }
            if prompt_was_open
                && let Some(notice) = self.level_transition.handle_input(
                    &self.input,
                    vw,
                    vh,
                    local_slot,
                    networked,
                    Some(&mut self.audio),
                )
                && let Some(session) = self.network.as_mut()
            {
                let _ = session.send_level_change_notice(&notice);
            }
            self.apply_travel_rejection();
        }

        // Proximity `'E'` (`Action::Use`) NPC/Trader dialogue & ground item pickup, plus modal UI input
        if !menu_open && !inventory_input_locked && !self.inventory.is_modal_open()
            && !self.pda.open
            && !self.level_transition.is_modal_open()
        {
            self.inventory.scan_use_target(
                self.camera.position,
                self.camera.forward(),
                self.alife.as_ref(),
            );
        }
        if !menu_open && !inventory_input_locked && self.input.is_action_just_pressed(Action::Use)
            && !self.inventory.open
            && !self.pda.open
            && !self.level_transition.is_modal_open()
        {
            let _ = self
                .inventory
                .interact_with_target(self.alife.as_mut(), Some(&mut self.audio));
        }

        if !inventory_input_locked && self.inventory.is_modal_open() {
            self.inventory.handle_input(
                &self.input,
                vw,
                vh,
                Some(&mut self.hud_weapon),
                self.alife.as_mut(),
                Some(&mut self.audio),
            );
        }

        // Keep PDA minimap blips & quest tracker synced while open (and pre-warm VFS maps if attached)
        if let Some(vfs) = &self.vfs {
            self.pda.ensure_world_maps_loaded(vfs);
        }
        if self.pda.open {
            let level_name = self
                .alife
                .as_ref()
                .map(|a| a.level_name.as_str())
                .or_else(|| self.world.as_ref().map(|w| w.level_dir.as_str()))
                .unwrap_or("l01_escape");
            self.pda.sync_from_world_state(
                level_name,
                self.camera.position,
                self.camera.yaw,
                self.alife.as_ref(),
            );
            self.pda.handle_input(
                &self.input,
                vw,
                vh,
                self.alife.as_mut(),
                Some(&mut self.audio),
            );
        }

        // Keep HUD health/stamina synced cleanly with inventory vital stats & ALife actor
        if let Some(mgr) = self.alife.as_mut() {
            mgr.actor_stats.health = self.inventory.actor_stats.health;
            mgr.actor_stats.stamina = self.inventory.actor_stats.stamina;
            mgr.actor_stats.bleeding = self.inventory.actor_stats.bleeding;
            mgr.actor_stats.radiation = self.inventory.actor_stats.radiation;
            if let Some(actor_id) = mgr.host_actor_id
                && let Some(actor_ent) = mgr.entities.get_mut(&actor_id)
            {
                actor_ent.health = self.inventory.actor_stats.health;
            }
        }
        self.hud.health = self.inventory.actor_stats.health.clamp(0.0, 1.0);
        self.hud.stamina = self.inventory.actor_stats.stamina.clamp(0.0, 1.0);
        let ui_open_after = self.inventory.is_modal_open()
            || self.pda.open
            || self.level_transition.is_modal_open()
            || menu_open;
        let backpack_transition = self.hud_weapon.backpack_blocks_input();
        self.sync_cursor();
        self.hud.show_crosshair =
            self.live_options.draw_crosshair && !ui_open_after && !backpack_transition
                && self.hud_weapon.state != WeaponState::Aiming;

        // Keep actor state and the 3D listener synced to their respective positions.
        if let Some(mgr) = &mut self.alife {
            mgr.set_host_camera_transform(
                self.physics.eye_position(),
                self.camera.yaw,
                self.camera.pitch,
                self.physics.velocity,
            );
        }
        self.audio.update_listener(AudioListener::from_basis(
            self.camera.position,
            self.camera.forward(),
            self.camera.up(),
            self.camera.right(),
            self.physics.velocity,
        ));

        if let Some(world) = &mut self.world {
            if let Some(env) = world.step_weather(
                dt,
                self.camera.position,
                self.camera.forward(),
                self.visibility_scale,
            ) && env.far_plane.is_finite() && env.far_plane > self.camera.near_z {
                self.camera.far_z = env.far_plane;
            }

            let (wind_vel, rain_dens) = world
                .weather
                .current_env
                .as_ref()
                .map(|e| (e.wind_velocity, e.rain_density))
                .unwrap_or((1.5, 0.0));
            let thunder_trigger = world.weather.last_thunderbolt.as_ref().and_then(|tb| {
                tb.triggered_sound
                    .as_deref()
                    .map(|snd| (snd, tb.triggered_sound_pos, tb.triggered_distance.max(450.0)))
            });
            self.audio.update_weather(
                wind_vel,
                rain_dens,
                world.weather.wetness.factor,
                self.camera.position,
                thunder_trigger,
            );

            if let Some(static_sounds) = &world.static_sounds {
                let hour_24 = world.weather.cycle_time_sec / 3600.0;
                self.audio.sync_static_sounds(static_sounds, hour_24);
            }
        }

        if let Some(mgr) = &self.alife {
            let mut active_keys = BTreeSet::new();
            for entity in mgr.entities.values() {
                if !entity.online || entity.role == EntityRole::LocalHostActor {
                    continue;
                }
                let tracked = matches!(
                    entity.role,
                    EntityRole::Stalker
                        | EntityRole::Mutant
                        | EntityRole::Trader
                        | EntityRole::RemotePeerActor { .. }
                );
                if tracked {
                    let key = u64::from(entity.id);
                    active_keys.insert(key);
                    let speed_sq = entity.velocity[0] * entity.velocity[0]
                        + entity.velocity[2] * entity.velocity[2];
                    let moving = speed_sq > 0.05 || entity.anim_state != 0;
                    self.audio.update_alife_emitter(
                        key,
                        entity.position,
                        entity.velocity,
                        moving,
                        dt,
                    );
                }
            }
            self.audio.retain_alife_emitters(&active_keys);
        }

        // 6. Direct3D 12 7-stage render graph presentation + first-person HUD weapon + UI Canvas pass
        if render_active && menu_open {
            self.render_pause_menu()?;
        } else if render_active {
            self.render_world_frame(dt)?;
        }

        Ok(true)
    }

    /// Run engine main loop until window close
    pub fn run(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        while self.running {
            if !self.step_frame()? {
                break;
            }
        }

        if let Some(r) = &mut self.renderer {
            let _ = r.wait_for_gpu();
        }

        Ok(())
    }
}
