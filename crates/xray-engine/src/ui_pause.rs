use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP};
use xray_formats::{
    fonts::{FontAlignment, FontDrawParams, parse_colored_text_lines},
    xml_ui::{UiTextureAtlasMap, UiViewport},
};
use xray_render_dx12::Dx12Renderer;
use xray_vfs::{VfsSource, VirtualFileSystem};

use crate::input::{Action, EngineInput, MouseButton};
use crate::render_bridge::SceneSettings;
use crate::ui_inventory::UiFontResource;
use crate::window::Monitor;

pub(crate) mod layout;
mod catalog;
mod settings;
mod live;
mod pointer;
pub(crate) use live::LiveOptions;
use layout::{MainAction, MenuArt, MenuLayouts, Rect, contains, draw_text_in};
use settings::{Control, SettingsTab};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_menu_can_start_a_save_and_stays_open_on_escape() {
        let mut menu = PauseMenu::default();
        menu.open_title();
        assert_eq!(menu.back(), MenuOutcome::Stay);
        assert!(menu.is_open());
        let path = "savedgames\\player - autosave.scop".to_owned();
        menu.saves
            .push(("player - autosave".to_owned(), path.clone()));
        assert_eq!(menu.activate(2), MenuOutcome::Start(Some(path.clone())));
        assert_eq!(menu.activate(1), MenuOutcome::Stay);
        assert_eq!(menu.activate(0), MenuOutcome::Start(Some(path)));
    }

    #[test]
    fn resetting_one_settings_page_preserves_edits_on_other_pages() {
        let mut menu = PauseMenu::default();
        menu.pending.fov = 90.0;
        menu.pending.master_volume = 0.5;
        menu.settings_tab = SettingsTab::Sound;
        assert_eq!(menu.activate_setting(Control::Reset), MenuOutcome::Stay);
        assert_eq!(menu.pending.fov, 90.0);
        assert_eq!(menu.pending.master_volume, menu.current.master_volume);
    }

    #[test]
    fn menu_mouse_options_are_opt_in_and_persist() {
        let path = std::env::temp_dir().join(format!("xray-menu-acceleration-{}.ltx", std::process::id()));
        fs::write(&path, "[extras]\ninventory_item_picker = true\n").unwrap();
        let mut menu = PauseMenu::default();
        menu.configure(MenuSettings::default(), Some(path.clone()));
        assert!(!menu.settings().extras.menu_mouse_acceleration);
        assert!(!menu.settings().extras.menu_mouse_smoothing);

        menu.settings_tab = SettingsTab::Extras;
        menu.activate_setting(Control::MenuMouseAcceleration);
        menu.activate_setting(Control::MenuMouseSmoothing);
        menu.save_settings().unwrap();
        let saved = MenuSettings::load(&path, MenuSettings::default()).unwrap();
        assert!(saved.extras.menu_mouse_acceleration);
        assert!(saved.extras.menu_mouse_smoothing);
        assert!(saved.extras.item_picker);

        menu.activate_setting(Control::Default);
        assert!(!menu.pending.extras.menu_mouse_acceleration);
        assert!(!menu.pending.extras.menu_mouse_smoothing);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn advanced_graphics_preserve_profile_defaults_and_persist_edits() {
        let path =
            std::env::temp_dir().join(format!("xray-graphics-settings-{}.ltx", std::process::id()));
        fs::write(&path, "[display]\nvsync = false\n").unwrap();
        let mut defaults = MenuSettings::default();
        defaults.scene.sunlight = false;
        defaults.scene.grass_radius = 50;

        let mut menu = PauseMenu::default();
        let initial = menu.configure(defaults, Some(path.clone()));
        assert_eq!(initial.scene, defaults.scene);
        assert!(!initial.vsync);

        menu.settings_tab = SettingsTab::Advanced;
        Control::GrassDistance.adjust(&mut menu.pending, Some(0.0), 0.0);
        assert_eq!(menu.pending.scene.grass_radius, 50);
        Control::GrassDistance.adjust(&mut menu.pending, None, 1.0);
        assert_eq!(menu.pending.scene.grass_radius, 70);
        Control::GrassDensity.adjust(&mut menu.pending, Some(1.0), 0.0);
        assert_eq!(menu.pending.scene.grass_density, 0.04);
        menu.activate_setting(Control::Sunlight);
        menu.activate_setting(Control::SunShafts);

        let edited = menu.pending;
        assert!(edited.scene.sunlight && edited.scene.volumetric_shafts);
        edited.save(&path).unwrap();
        assert_eq!(
            MenuSettings::load(&path, MenuSettings::default()).unwrap(),
            edited
        );

        menu.pending.master_volume = 0.5;
        menu.activate_setting(Control::Reset);
        assert_eq!(menu.pending.scene, initial.scene);
        assert_eq!(menu.pending.master_volume, 0.5);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn saving_screen_mode_preserves_pending_and_saved_settings() {
        let path =
            std::env::temp_dir().join(format!("xray-screen-mode-{}.ltx", std::process::id()));
        let defaults = MenuSettings::default();
        let saved = MenuSettings {
            fov: 85.0,
            monitor: 1,
            resolution: [1024, 768],
            live: LiveOptions { frame_limit: 60, invert_mouse: true, ..defaults.live },
            ..defaults
        };
        saved.save(&path).unwrap();

        let mut menu = PauseMenu::default();
        menu.configure(defaults, Some(path.clone()));
        menu.pending.fov = 90.0;
        for borderless in [true, false] {
            menu.save_screen_mode(borderless).unwrap();
            let saved = MenuSettings::load(&path, defaults).unwrap();
            assert_eq!(saved.borderless, borderless);
            assert_eq!(saved.fov, 85.0);
            assert_eq!((saved.monitor, saved.resolution), (1, [1024, 768]));
            assert_eq!(saved.live.frame_limit, 60);
            assert!(saved.live.invert_mouse);
            assert_eq!(menu.settings().borderless, borderless);
            assert_eq!(menu.pending.borderless, borderless);
            assert_eq!(menu.pending.fov, 90.0);
        }
        fs::remove_file(path).unwrap();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Extras {
    pub backpack_animations: bool,
    pub item_picker: bool,
    pub menu_mouse_acceleration: bool,
    pub menu_mouse_smoothing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MenuSettings {
    pub extras: Extras,
    pub scene: SceneSettings,
    pub live: LiveOptions,
    pub fov: f32,
    pub hud_fov: f32,
    pub visibility_scale: f32,
    pub master_volume: f32,
    pub vsync: bool,
    pub borderless: bool,
    pub monitor: u32,
    pub resolution: [u32; 2],
}

impl Default for MenuSettings {
    fn default() -> Self {
        Self {
            extras: Extras {
                backpack_animations: true,
                item_picker: false,
                menu_mouse_acceleration: false,
                menu_mouse_smoothing: false,
            },
            scene: SceneSettings::default(),
            live: LiveOptions::default(),
            fov: crate::camera::DEFAULT_FOV_DEG,
            hud_fov: xray_formats::camera::DEFAULT_HUD_FOV_FACTOR,
            visibility_scale: 1.0,
            master_volume: 1.0,
            vsync: true,
            borderless: false,
            monitor: 0,
            resolution: [0, 0],
        }
    }
}

impl MenuSettings {
    pub fn load(path: &Path, defaults: Self) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(defaults),
            Err(error) => return Err(error),
        };
        let mut settings = defaults;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let boolean = || value.trim().parse::<bool>().ok();
            let number = |min, max| {
                value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|n| (min..=max).contains(n))
            };
            match key.trim() {
                "backpack_animations" => {
                    settings.extras.backpack_animations =
                        boolean().unwrap_or(settings.extras.backpack_animations)
                }
                "inventory_item_picker" => {
                    settings.extras.item_picker = boolean().unwrap_or(settings.extras.item_picker)
                }
                "menu_mouse_acceleration" => {
                    settings.extras.menu_mouse_acceleration =
                        boolean().unwrap_or(settings.extras.menu_mouse_acceleration);
                }
                "menu_mouse_smoothing" => {
                    settings.extras.menu_mouse_smoothing =
                        boolean().unwrap_or(settings.extras.menu_mouse_smoothing);
                }
                "fov" => settings.fov = number(5.0, 140.0).unwrap_or(settings.fov),
                "hud_fov" => settings.hud_fov = number(0.1, 1.0).unwrap_or(settings.hud_fov),
                "visibility_scale" => {
                    settings.visibility_scale =
                        number(0.4, 1.5).unwrap_or(settings.visibility_scale)
                }
                "master_volume" => {
                    settings.master_volume = number(0.0, 1.0).unwrap_or(settings.master_volume)
                }
                "vsync" => settings.vsync = boolean().unwrap_or(settings.vsync),
                "borderless" => settings.borderless = boolean().unwrap_or(settings.borderless),
                "monitor" => settings.monitor = value.trim().parse().unwrap_or(settings.monitor),
                "resolution" => {
                    if let Some((width, height)) = value.trim().split_once('x')
                        && let (Ok(width), Ok(height)) = (width.parse(), height.parse())
                        && ((width, height) == (0, 0) || ((640..=16384).contains(&width) && (480..=16384).contains(&height)))
                    {
                        settings.resolution = [width, height];
                    }
                }
                "geometry_lod" => {
                    settings.scene.geometry_lod =
                        number(0.1, 1.5).unwrap_or(settings.scene.geometry_lod);
                }
                "detail_radius" => {
                    if let Ok(radius @ 0..=250) = value.trim().parse() {
                        settings.scene.grass_radius = radius;
                    }
                }
                "detail_density" => {
                    settings.scene.grass_density =
                        number(0.04, 1.0).unwrap_or(settings.scene.grass_density);
                }
                "detail_height" => {
                    settings.scene.grass_height =
                        number(0.5, 2.0).unwrap_or(settings.scene.grass_height);
                }
                "sunlight" => {
                    settings.scene.sunlight = boolean().unwrap_or(settings.scene.sunlight)
                }
                "volumetric_shafts" => {
                    settings.scene.volumetric_shafts =
                        boolean().unwrap_or(settings.scene.volumetric_shafts);
                }
                key => settings.live.read(key, value),
            }
        }
        Ok(settings)
    }

    fn save(self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut text = format!(
            concat!(
                "[extras]\nbackpack_animations = {}\ninventory_item_picker = {}\nmenu_mouse_acceleration = {}\nmenu_mouse_smoothing = {}\n\n",
                "[display]\nfov = {}\nhud_fov = {}\nvisibility_scale = {}\nvsync = {}\nborderless = {}\nmonitor = {}\nresolution = {}x{}\n\n",
                "[graphics]\ngeometry_lod = {}\ndetail_radius = {}\ndetail_density = {}\ndetail_height = {}\n",
                "sunlight = {}\nvolumetric_shafts = {}\n\n",
                "[sound]\nmaster_volume = {}\n",
            ),
            self.extras.backpack_animations,
            self.extras.item_picker,
            self.extras.menu_mouse_acceleration,
            self.extras.menu_mouse_smoothing,
            self.fov,
            self.hud_fov,
            self.visibility_scale,
            self.vsync,
            self.borderless,
            self.monitor,
            self.resolution[0],
            self.resolution[1],
            self.scene.geometry_lod,
            self.scene.grass_radius,
            self.scene.grass_density,
            self.scene.grass_height,
            self.scene.sunlight,
            self.scene.volumetric_shafts,
            self.master_volume,
        );
        self.live.write(&mut text);
        let result = fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Closed,
    Main,
    Load,
    Settings,
    Discard,
    Quit,
}

impl Page {
    fn heading(self, single_player: bool) -> &'static str {
        match self {
            Self::Closed => "",
            Self::Main if single_player => "Game paused",
            Self::Main => "Game menu",
            Self::Load => "Load game",
            Self::Settings => "Settings",
            Self::Discard => "Discard changes?",
            Self::Quit => "Quit to Windows?",
        }
    }

    fn rows(self) -> &'static [&'static str] {
        match self {
            Self::Closed => &[],
            Self::Main => &["Return to game", "Options", "Quit to Windows"],
            Self::Load => &[],
            Self::Settings => &[],
            Self::Discard => &["No", "Discard changes"],
            Self::Quit => &["No", "Quit to Windows"],
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum MenuOutcome {
    Stay,
    Resume,
    Quit,
    Title,
    Start(Option<String>),
    Apply(MenuSettings),
}

pub(crate) struct PauseMenu {
    page: Page,
    focused: usize,
    defaults: MenuSettings,
    current: MenuSettings,
    pending: MenuSettings,
    settings_tab: SettingsTab,
    catalog: Option<catalog::Catalog>,
    catalog_checked: bool,
    family: [Option<usize>; 3],
    catalog_controls: Vec<Control>,
    settings_offset: usize,
    monitors: Vec<Monitor>,
    resolutions: Vec<[u32; 2]>,
    path: Option<PathBuf>,
    save_failed: bool,
    layouts: MenuLayouts,
    selector: Option<SelectorMotion>,
    at_title: bool,
    saves: Vec<(String, String)>,
    save_offset: usize,
    load_error: Option<String>,
    quit_pressed: Option<bool>,
    pointer: pointer::MenuPointer,
}

impl Default for PauseMenu {
    fn default() -> Self {
        let defaults = MenuSettings::default();
        Self {
            page: Page::Closed,
            focused: 0,
            defaults,
            current: defaults,
            pending: defaults,
            settings_tab: SettingsTab::Basic,
            catalog: None,
            catalog_checked: false,
            family: [None; 3],
            catalog_controls: Vec::new(),
            settings_offset: 0,
            monitors: Vec::new(),
            resolutions: Vec::new(),
            path: None,
            save_failed: false,
            layouts: MenuLayouts::default(),
            selector: None,
            at_title: false,
            saves: Vec::new(),
            save_offset: 0,
            load_error: None,
            quit_pressed: None,
            pointer: pointer::MenuPointer::default(),
        }
    }
}

impl PauseMenu {
    pub fn configure(&mut self, defaults: MenuSettings, path: Option<PathBuf>) -> MenuSettings {
        self.defaults = defaults;
        self.current =
            path.as_deref()
                .map_or(defaults, |path| match MenuSettings::load(path, defaults) {
                    Ok(extras) => extras,
                    Err(error) => {
                        eprintln!("[options] Could not read {}: {error}", path.display());
                        defaults
                    }
                });
        self.path = path;
        self.current.vsync &= defaults.vsync;
        self.pending = self.current;
        self.current
    }

    pub fn is_open(&self) -> bool {
        self.page != Page::Closed
    }


    pub fn open(&mut self) {
        self.at_title = false;
        self.show(Page::Main);
    }

    pub fn open_title(&mut self) {
        self.at_title = true;
        self.show(Page::Main);
    }

    pub fn close(&mut self) {
        self.at_title = false;
        self.show(Page::Closed);
    }

    pub fn load_failed(&mut self, error: String) {
        self.load_error = Some(error);
    }

    pub fn refresh_saves(&mut self, vfs: Option<&VirtualFileSystem>) {
        let Some(vfs) = vfs else { return };
        let mut saves = vfs
            .list_files("savedgames")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| {
                let name = path.strip_prefix("savedgames\\")?.strip_suffix(".scop")?;
                if name.contains('\\') {
                    return None;
                }
                let name = name.to_owned();
                let modified = match vfs.resolve(&path).ok()? {
                    VfsSource::LooseFile(file) => {
                        file.metadata().ok().and_then(|meta| meta.modified().ok())
                    }
                    VfsSource::Archive { .. } => None,
                };
                Some((modified, name, path))
            })
            .collect::<Vec<_>>();
        saves.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.saves = saves
            .into_iter()
            .map(|(_, name, path)| (name, path))
            .collect();
    }

    pub fn reset_layouts(&mut self) {
        self.layouts = MenuLayouts::default();
        self.catalog = None;
        self.catalog_checked = false;
        self.catalog_controls.clear();
        self.selector = None;
    }

    pub fn sync_layouts(
        &mut self,
        vfs: Option<&VirtualFileSystem>,
        size: [u32; 2],
        single_player: bool,
        language: &str,
    ) {
        if self.page == Page::Settings && !self.catalog_checked && let Some(vfs) = vfs {
            self.catalog_checked = true;
            self.catalog = catalog::Catalog::load(vfs);
            if self.catalog.is_some() {
                self.select_group(0);
                self.focused = 0;
            }
        }
        if let Some(vfs) = vfs
            && self.layouts.sync(
                vfs,
                viewport(size),
                if self.at_title {
                    "menu_main"
                } else if single_player {
                    "menu_main_single"
                } else {
                    "menu_main_mm"
                },
                language,
            )
            && self.page == Page::Main
        {
            self.show(Page::Main);
        }
    }

    pub fn font_sections(&self) -> [&'static str; 4] {
        [
            self.layouts
                .main
                .as_ref()
                .map_or("ui_font_graffiti19_russian", |main| main.font_section),
            self.layouts
                .options
                .as_ref()
                .map_or("ui_font_letterica16_russian", |options| options.label_font),
            if self.page == Page::Quit && self.layouts.quit.is_some() {
                "ui_font_letterica18_russian"
            } else {
                self.layouts
                    .options
                    .as_ref()
                    .map_or("ui_font_letterica18_russian", |options| options.button_font)
            },
            "ui_font_graffiti22_russian",
        ]
    }

    fn show(&mut self, page: Page) {
        if self.page == Page::Closed || page == Page::Closed {
            self.reset_pointer();
        }
        self.page = page;
        self.quit_pressed = None;
        self.focused = 0;
        self.save_failed = false;
        self.load_error = None;
        self.save_offset = 0;
        self.settings_offset = 0;
        self.selector = if page == Page::Main {
            self.layouts.main.as_ref().map(|layout| {
                let target = layout.selector(0)[1];
                let from = layout.selector_start();
                SelectorMotion::new(from, target, layout.selector_duration(from, target))
            })
        } else {
            None
        };
    }

    fn back(&mut self) -> MenuOutcome {
        match self.page {
            Page::Main if self.at_title => MenuOutcome::Stay,
            Page::Main => {
                self.show(Page::Closed);
                MenuOutcome::Resume
            }
            Page::Settings if self.pending != self.current => {
                self.show(Page::Discard);
                MenuOutcome::Stay
            }
            Page::Settings | Page::Quit | Page::Load => {
                self.show(Page::Main);
                MenuOutcome::Stay
            }
            Page::Discard => {
                self.show(Page::Settings);
                MenuOutcome::Stay
            }
            Page::Closed => MenuOutcome::Stay,
        }
    }

    fn activate(&mut self, row: usize) -> MenuOutcome {
        self.load_error = None;
        if self.page == Page::Load {
            if let Some((_, path)) = self.saves.get(row) {
                return MenuOutcome::Start(Some(path.clone()));
            }
            return self.back();
        }
        if self.page == Page::Main {
            let action = self.main_button(row).0;
            return match action {
                MainAction::Resume => self.back(),
                MainAction::New => MenuOutcome::Start(None),
                MainAction::Load => {
                    self.show(Page::Load);
                    MenuOutcome::Stay
                }
                MainAction::LastSave => {
                    self.saves.first().map_or(MenuOutcome::Stay, |(_, path)| {
                        MenuOutcome::Start(Some(path.clone()))
                    })
                }
                MainAction::Title => MenuOutcome::Title,
                MainAction::Options => {
                    self.pending = self.current;
                    self.monitors = Monitor::available();
                    self.refresh_resolutions();
                    self.settings_tab = SettingsTab::Basic;
                    if self.catalog.is_some() {
                        self.select_group(0);
                    }
                    self.show(Page::Settings);
                    MenuOutcome::Stay
                }
                MainAction::Quit => {
                    self.show(Page::Quit);
                    MenuOutcome::Stay
                }
                MainAction::Unavailable => MenuOutcome::Stay,
            };
        }
        if self.page == Page::Settings {
            let control = self.settings_controls().nth(row);
            return control.map_or(MenuOutcome::Stay, |control| self.activate_setting(control));
        }
        match (self.page, row) {
            (Page::Quit | Page::Discard, 0) => self.back(),
            (Page::Discard, 1) => {
                self.pending = self.current;
                self.show(Page::Main);
                MenuOutcome::Stay
            }
            (Page::Quit, 1) => MenuOutcome::Quit,
            _ => MenuOutcome::Stay,
        }
    }

    pub fn settings(&self) -> MenuSettings {
        self.current
    }

    pub fn sync_screen_mode(&mut self, borderless: bool) {
        if self.pending.borderless == self.current.borderless {
            self.pending.borderless = borderless;
        }
        self.current.borderless = borderless;
    }

    pub fn save_screen_mode(&mut self, borderless: bool) -> io::Result<()> {
        self.sync_screen_mode(borderless);
        if let Some(path) = &self.path {
            let mut saved = MenuSettings::load(path, self.current)?;
            saved.borderless = borderless;
            saved.save(path)?;
        }
        Ok(())
    }

    pub fn save_settings(&mut self) -> io::Result<()> {
        if let Some(path) = &self.path {
            self.pending.save(path)?;
        }
        if self.current.extras.menu_mouse_smoothing != self.pending.extras.menu_mouse_smoothing {
            self.reset_pointer();
        }
        self.current = self.pending;
        self.show(Page::Main);
        Ok(())
    }

    pub fn settings_failed(&mut self) {
        self.save_failed = true;
    }

    fn activate_setting(&mut self, control: Control) -> MenuOutcome {
        match control {
            Control::Apply if self.pending != self.current => {
                return MenuOutcome::Apply(self.pending);
            }
            Control::Apply => self.show(Page::Main),
            Control::Cancel => return self.back(),
            Control::Reset => {
                self.reset_settings_page(self.current);
                self.save_failed = false;
            }
            Control::Default => self.reset_settings_page(self.defaults),
            Control::Group { id, .. } => self.select_group(id),
            Control::Visual | Control::Basic => self.settings_tab = SettingsTab::Basic,
            Control::Advanced => self.settings_tab = SettingsTab::Advanced,
            Control::Sound => self.settings_tab = SettingsTab::Sound,
            Control::Extras => self.settings_tab = SettingsTab::Extras,
            Control::Backpack => self.pending.extras.backpack_animations ^= true,
            Control::Picker => self.pending.extras.item_picker ^= true,
            Control::MenuMouseAcceleration => self.pending.extras.menu_mouse_acceleration ^= true,
            Control::MenuMouseSmoothing => self.pending.extras.menu_mouse_smoothing ^= true,
            Control::ScreenMode => self.pending.borderless ^= true,
            Control::Monitor | Control::Resolution => { self.adjust_choice(control, 1); }
            Control::Vsync => self.pending.vsync ^= true,
            Control::OptimizeShadows => self.pending.live.optimize_shadows ^= true,
            Control::Sunlight => self.pending.scene.sunlight ^= true,
            Control::SunShafts => self.pending.scene.volumetric_shafts ^= true,
            Control::InvertMouse => self.pending.live.invert_mouse ^= true,
            Control::Crosshair => self.pending.live.draw_crosshair ^= true,
            Control::DrawHud => self.pending.live.draw_hud ^= true,
            Control::DrawWeapon => self.pending.live.draw_weapon ^= true,
            Control::WindSound => self.pending.live.wind_sound ^= true,
            _ => {
                control.adjust(&mut self.pending, None, 1.0);
            }
        }
        MenuOutcome::Stay
    }

    fn settings_controls(&self) -> impl Iterator<Item = Control> + '_ {
        self.catalog_controls.iter().copied().chain(
            self.settings_tab.controls().take(if self.catalog.is_none() { usize::MAX } else { 0 }),
        )
    }

    fn active_group(&self) -> Option<&catalog::Group> {
        let id = self.family.iter().rev().find_map(|id| *id)?;
        self.catalog.as_ref()?.groups.get(id)
    }

    fn select_group(&mut self, id: usize) {
        let Some(catalog) = &self.catalog else { return };
        let mut path = vec![id];
        while let Some(parent) = catalog.groups[*path.last().unwrap()].parent {
            path.push(parent);
        }
        path.reverse();
        while path.len() < self.family.len() {
            let Some(child) = catalog.children(path.last().copied()).next() else { break };
            path.push(child);
        }
        self.family = std::array::from_fn(|index| path.get(index).copied());
        self.settings_offset = 0;
        self.catalog_controls.clear();
        for (column, selected) in self.family.into_iter().enumerate() {
            if selected.is_none() { break; }
            let parent = column.checked_sub(1).and_then(|index| self.family[index]);
            self.catalog_controls.extend(catalog.children(parent).enumerate().map(|(row, id)| {
                Control::Group { id, column, row }
            }));
        }
        self.catalog_controls.extend_from_slice(&catalog.groups[*path.last().unwrap()].rows);
        self.catalog_controls.extend([Control::Apply, Control::Reset, Control::Default, Control::Cancel]);
        self.focused = self.catalog_controls.iter().position(|control| {
            matches!(control, Control::Group { id: index, .. } if *index == id)
        }).unwrap_or(0);
    }

    fn reset_settings_page(&mut self, source: MenuSettings) {
        if let Some(group) = self.active_group() {
            let mut pending = self.pending;
            for &control in &group.rows {
                control.reset(&mut pending, source);
            }
            self.pending = pending;
        } else {
            self.settings_tab.reset_fields(&mut self.pending, source);
        }
        self.refresh_resolutions();
    }

    fn refresh_resolutions(&mut self) {
        self.resolutions = self.monitors.iter().find(|monitor| monitor.id == self.pending.monitor)
            .or_else(|| self.monitors.iter().find(|monitor| monitor.primary))
            .map_or_else(Vec::new, Monitor::resolutions);
    }

    fn adjust_choice(&mut self, control: Control, direction: isize) -> bool {
        match control {
            Control::Monitor => {
                let count = self.monitors.len() + 1;
                let index = self.monitors.iter().position(|monitor| monitor.id == self.pending.monitor)
                    .map_or(0, |index| index + 1);
                let next = (index as isize + direction).rem_euclid(count as isize) as usize;
                self.pending.monitor = next.checked_sub(1).map_or(0, |next| self.monitors[next].id);
                self.refresh_resolutions();
                if !self.resolutions.contains(&self.pending.resolution) {
                    self.pending.resolution = [0, 0];
                }
            }
            Control::Resolution if !self.pending.borderless => {
                let count = self.resolutions.len() + 1;
                let index = self.resolutions.iter().position(|size| *size == self.pending.resolution)
                    .map_or(0, |index| index + 1);
                let next = (index as isize + direction).rem_euclid(count as isize) as usize;
                self.pending.resolution = next.checked_sub(1).map_or([0, 0], |next| self.resolutions[next]);
            }
            _ => return false,
        }
        true
    }

    fn settings_lists(&self) -> (usize, usize) {
        let first = self.settings_controls().take_while(|control| control.category().is_some()).count();
        (first, self.settings_controls().count().saturating_sub(first + 4))
    }

    fn settings_row_space(&self) -> usize {
        self.layouts.options.as_ref().map_or(0, layout::OptionsLayout::visible_rows)
    }

    fn fallback_main(&self) -> &'static [MainAction] {
        if self.at_title {
            &[
                MainAction::New,
                MainAction::Load,
                MainAction::LastSave,
                MainAction::Options,
                MainAction::Quit,
            ]
        } else {
            &[MainAction::Resume, MainAction::Options, MainAction::Quit]
        }
    }

    fn main_button(&self, row: usize) -> (MainAction, &str) {
        if let Some(layout) = &self.layouts.main {
            let (action, label) = &layout.buttons[row];
            (*action, label)
        } else {
            let action = self.fallback_main()[row];
            (action, action.label())
        }
    }

    fn row_count(&self) -> usize {
        match self.page {
            Page::Main => self
                .layouts
                .main
                .as_ref()
                .map_or_else(|| self.fallback_main().len(), |layout| layout.buttons.len()),
            Page::Load => self.saves.len() + 1,
            Page::Settings => self.settings_controls().count(),
            _ => self.page.rows().len(),
        }
    }

    fn shown_rows(&self) -> std::ops::Range<usize> {
        if self.page == Page::Load {
            self.save_offset..(self.save_offset + 9).min(self.row_count())
        } else {
            0..self.row_count()
        }
    }

    fn button_rect(&self, row: usize, size: [u32; 2]) -> Rect {
        let rect = match self.page {
            Page::Main => self.layouts.main.as_ref().map(|layout| layout.row(row)),
            Page::Settings => self.layouts.options.as_ref().and_then(|layout| {
                let (start, rows) = self.settings_lists();
                if (start..start + rows).contains(&row)
                    && !(start + self.settings_offset..start + self.settings_offset + layout.visible_rows()).contains(&row)
                {
                    return Some([0.0; 4]);
                }
                self.settings_controls().nth(row)
                    .map(|control| control.rect(layout, row.saturating_sub(start + self.settings_offset)))
            }),
            _ => None,
        };
        rect.map_or_else(
            || {
                FallbackLayout::new(size[0], size[1]).row(if self.page == Page::Load {
                    row - self.save_offset
                } else {
                    row
                })
            },
            |rect| viewport(size).virtual_to_screen_rect(rect),
        )
    }

    fn focus(&mut self, row: usize) {
        if row != self.focused
            && self.page == Page::Main
            && let Some(layout) = &self.layouts.main
        {
            let from = self
                .selector
                .as_ref()
                .map_or(layout.selector(self.focused)[1], SelectorMotion::y);
            let to = layout.selector(row)[1];
            self.selector = Some(SelectorMotion::new(
                from,
                to,
                layout.selector_duration(from, to),
            ));
        }
        if self.page == Page::Load {
            self.save_offset = self.save_offset.min(row).max(row.saturating_sub(8));
        }
        if self.page == Page::Settings {
            let (start, rows) = self.settings_lists();
            if (start..start + rows).contains(&row) {
                let row = row - start;
                self.settings_offset = self.settings_offset.min(row)
                    .max(row.saturating_sub(self.settings_row_space().saturating_sub(1)));
            }
        }
        self.focused = row;
    }

    pub fn handle_input(
        &mut self,
        input: &EngineInput,
        width: u32,
        height: u32,
        drawn_cursor: bool,
    ) -> MenuOutcome {
        if input.is_action_just_pressed(Action::Menu) {
            return self.back();
        }
        let previous = self.pointer.position();
        let position = self.pointer.update(
            input.mouse_position(), [width, height], Instant::now(), drawn_cursor && self.current.extras.menu_mouse_smoothing,
        );
        let native_quit = self.page == Page::Quit && self.layouts.quit.is_some();
        if let Some(dialog) = self.layouts.quit.as_ref().filter(|_| native_quit) {
            let choice = dialog.choice_at(viewport([width, height]), position);
            if input.is_mouse_just_pressed(MouseButton::Left) {
                self.quit_pressed = choice;
            }
            if input.is_mouse_just_released(MouseButton::Left)
                && self.quit_pressed.take() == choice
                && let Some(accept) = choice
            {
                return self.activate(usize::from(accept));
            }
        }
        let count = self.row_count();
        if count == 0 {
            return MenuOutcome::Stay;
        }
        if self.page == Page::Load && input.wheel_delta() != 0.0 {
            let next = if input.wheel_delta() > 0.0 {
                self.focused.saturating_sub(1)
            } else {
                (self.focused + 1).min(count - 1)
            };
            self.focus(next);
        }
        if self.page == Page::Settings && input.wheel_delta() != 0.0 {
            let (start, rows) = self.settings_lists();
            let space = self.settings_row_space();
            self.settings_offset = if input.wheel_delta() > 0.0 {
                self.settings_offset.saturating_sub(3)
            } else {
                (self.settings_offset + 3).min(rows.saturating_sub(space))
            };
            if (start..start + rows).contains(&self.focused) {
                let first = start + self.settings_offset;
                self.focused = self.focused.clamp(first, first + space.max(1) - 1);
            }
        }
        if !native_quit && let Some(row) = self.shown_rows().find(|row| {
            let rect = self.button_rect(*row, [width, height]);
            contains(rect, position) && rect[2] > 0.0 && rect[3] > 0.0
        }) {
            if input.is_mouse_just_pressed(MouseButton::Left) {
                self.focus(row);
                if self.adjust_setting_at(row, [width, height], position) {
                    return MenuOutcome::Stay;
                }
                return self.activate(row);
            }
            if self.page == Page::Settings
                && input.is_mouse_down(MouseButton::Left)
                && self
                    .settings_controls()
                    .nth(row)
                    .is_some_and(|control| control != Control::ScreenMode)
                && self.adjust_setting_at(row, [width, height], position)
            {
                self.focus(row);
                return MenuOutcome::Stay;
            }
            if previous.is_some_and(|previous| previous != position) || input.mouse_delta() != (0.0, 0.0) {
                self.focus(row);
            }
        }
        if input.is_key_just_pressed(usize::from(VK_UP.0)) {
            self.focus(self.focused.saturating_sub(1));
        }
        if input.is_key_just_pressed(usize::from(VK_DOWN.0)) {
            self.focus((self.focused + 1).min(count - 1));
        }
        if input.is_key_just_pressed(EngineInput::VK_TAB) {
            self.focus((self.focused + 1) % count);
        }
        let selected = (self.page == Page::Settings).then(|| self.settings_controls().nth(self.focused)).flatten();
        if let Some(control) = selected
        {
            if input.is_key_just_pressed(usize::from(VK_LEFT.0)) && !self.adjust_choice(control, -1) {
                control.adjust(&mut self.pending, None, -1.0);
            }
            if input.is_key_just_pressed(usize::from(VK_RIGHT.0)) && !self.adjust_choice(control, 1) {
                control.adjust(&mut self.pending, None, 1.0);
            }
        }
        if input.is_key_just_pressed(usize::from(VK_RETURN.0))
            || input.is_key_just_pressed(EngineInput::VK_SPACE)
        {
            return self.activate(self.focused);
        }
        MenuOutcome::Stay
    }

    pub fn reset_pointer(&mut self) {
        self.pointer = pointer::MenuPointer::default();
    }

    pub fn pointer_position(&self, direct: (f32, f32)) -> (f32, f32) {
        self.pointer.position().unwrap_or(direct)
    }

    fn adjust_setting_at(&mut self, row: usize, size: [u32; 2], pos: (f32, f32)) -> bool {
        if self.page != Page::Settings {
            return false;
        }
        let Some((control, layout)) = self.settings_controls().nth(row).zip(self.layouts.options.as_ref())
        else {
            return false;
        };
        let rect = control.rect(layout, row.saturating_sub(self.settings_lists().0 + self.settings_offset));
        let vp = viewport(size);
        if let Some(track) = control.slider_rect(layout, rect) {
            let [x, _, width, _] = vp.virtual_to_screen_rect(track);
            if (x..=x + width).contains(&pos.0) {
                return control.adjust(&mut self.pending, Some((pos.0 - x) / width), 0.0);
            }
        } else if control == Control::ScreenMode {
            if let Some(index) = Control::radio_rects(layout, rect)
                .iter()
                .position(|rect| contains(vp.virtual_to_screen_rect(*rect), pos))
            {
                self.pending.borderless = index == 0;
            }
            return true;
        }
        false
    }

    pub fn render(
        &self,
        renderer: &mut Dx12Renderer,
        fonts: [Option<&UiFontResource>; 4],
        size: [u32; 2],
        single_player: bool,
        vfs: Option<&VirtualFileSystem>,
        atlas: Option<&UiTextureAtlasMap>,
        cursor: (f32, f32),
    ) {
        let vp = viewport(size);
        let mut art = MenuArt {
            renderer,
            vfs,
            atlas,
            vp,
        };
        let options = self
            .layouts
            .options
            .as_ref()
            .filter(|_| self.page == Page::Settings);
        let backdrop = options
            .map(|layout| layout.background.as_slice())
            .or_else(|| {
                self.layouts
                    .main
                    .as_ref()
                    .map(|layout| layout.background.as_slice())
            });
        for widget in backdrop.into_iter().flatten() {
            widget.draw(&mut art, widget.rect);
        }
        if self.page == Page::Quit && let Some(dialog) = &self.layouts.quit {
            if let Some(layout) = &self.layouts.main {
                self.render_main(&mut art, fonts[0], fonts[1], layout);
            }
            dialog.draw(
                &mut art,
                fonts[2].or(fonts[1]),
                dialog.choice_at(vp, cursor),
                self.quit_pressed,
            );
        } else if self.page == Page::Main
            && let Some(layout) = &self.layouts.main
        {
            self.render_main(&mut art, fonts[0], fonts[1], layout);
        } else if let Some(layout) = options {
            settings::render(self, &mut art, [fonts[3], fonts[1], fonts[2]], layout);
        } else {
            self.render_fallback(art.renderer, fonts[1], size, single_player);
        }
        if let (Some(error), Some(font)) = (&self.load_error, fonts[1]) {
            let rect = vp.virtual_to_screen_rect([110.0, 704.0, 804.0, 26.0]);
            art.renderer.ui_fill_rect(rect, [0.1, 0.04, 0.03, 0.95]);
            draw_text_in(
                art.renderer,
                font,
                error,
                rect,
                FontAlignment::Center,
                [1.0, 0.77, 0.65, 1.0],
            );
        }
    }

    fn render_main(
        &self,
        art: &mut MenuArt<'_>,
        font: Option<&UiFontResource>,
        footer_font: Option<&UiFontResource>,
        layout: &layout::MainLayout,
    ) {
        let row = if self.page == Page::Quit {
            layout.buttons.iter().position(|(action, _)| *action == MainAction::Quit).unwrap_or(0)
        } else {
            self.focused
        };
        let mut selector = layout.selector(row);
        if let Some(motion) = &self.selector {
            selector[1] = motion.y();
        }
        let vp = art.vp;
        if !layout.selector_art.as_ref().is_some_and(|sprite| {
            let mut strip = sprite.rect;
            strip[1] = selector[1] - layout.selector_child_y;
            sprite.draw(art, strip)
        }) {
            art.renderer
                .ui_fill_rect(vp.virtual_to_screen_rect(selector), [0.17, 0.20, 0.20, 1.0]);
        }
        let renderer = &mut *art.renderer;
        if let Some(font) = font {
            for (row, (action, label)) in layout.buttons.iter().enumerate() {
                let enabled = *action != MainAction::Unavailable
                    && (*action != MainAction::LastSave || !self.saves.is_empty());
                draw_text_in(
                    renderer,
                    font,
                    label,
                    vp.virtual_to_screen_rect(layout.row(row)),
                    FontAlignment::Center,
                    if enabled {
                        layout.text_color
                    } else {
                        [0.53, 0.53, 0.50, 1.0]
                    },
                );
            }
        }
        if let Some(font) = footer_font {
            draw_text_in(
                renderer,
                font,
                "Running on X-Ray Anomaly Engine 1.0.0",
                vp.virtual_to_screen_rect(layout.version),
                FontAlignment::Left,
                [0.64, 0.64, 0.64, 1.0],
            );
            if let Some(rect) = layout.disclaimer {
                let [x, y, width, height] = vp.virtual_to_screen_rect(rect);
                let size = font.atlas.line_height;
                let text = self.layouts.text("ui_mm_disclaimer", "");
                let lines = parse_colored_text_lines(&text, 0xffdfdfdf, None, false, true);
                let params = FontDrawParams {
                    current_height: size,
                    ..Default::default()
                };
                for (i, line) in font
                    .atlas
                    .wrap_colored_lines(&lines, width, &params, true)
                    .into_iter()
                    .take((height / size.max(1.0)) as usize)
                    .enumerate()
                {
                    let line = line.into_iter().map(|part| part.text).collect::<String>();
                    font.draw_aligned(
                        renderer,
                        &line,
                        [x + width * 0.5, y + i as f32 * size],
                        size,
                        FontAlignment::Center,
                        [0.87, 0.87, 0.87, 0.87],
                    );
                }
            }
        }
    }

    fn render_fallback(
        &self,
        renderer: &mut Dx12Renderer,
        font: Option<&UiFontResource>,
        size: [u32; 2],
        single_player: bool,
    ) {
        let layout = FallbackLayout::new(size[0], size[1]);
        let s = layout.scale;
        let [x, y] = layout.origin;
        let rows = self.shown_rows();
        let panel_height = 105.0 + rows.len() as f32 * 49.0;
        let label_color = [0.9, 0.91, 0.89, 1.0];
        let accent = [0.83, 0.67, 0.34, 1.0];
        renderer.ui_fill_rect(
            [x, y, 420.0 * s, panel_height * s],
            [0.09, 0.115, 0.12, 1.0],
        );
        renderer.ui_fill_rect([x, y, 4.0 * s, panel_height * s], accent);
        if let Some(font) = font {
            font.draw_text(
                renderer,
                if self.page == Page::Main && self.at_title {
                    "X-Ray Anomaly"
                } else {
                    self.page.heading(single_player)
                },
                [x + 24.0 * s, y + 22.0 * s],
                29.0 * s,
                label_color,
            );
        }
        for row in rows {
            let label = match self.page {
                Page::Main => self.main_button(row).1,
                Page::Load => self.saves.get(row).map_or("Back", |(name, _)| name),
                Page::Settings => self.settings_tab.controls().nth(row).unwrap().caption().1,
                _ => self.page.rows()[row],
            };
            let [left, top, w, h] = self.button_rect(row, size);
            let active = self.focused == row;
            let fill = if active {
                [0.23, 0.26, 0.23, 1.0]
            } else {
                [0.13, 0.16, 0.16, 1.0]
            };
            renderer.ui_fill_rect([left, top, w, h], fill);
            if let Some(font) = font {
                font.draw_text(
                    renderer,
                    label,
                    [left + 12.0 * s, top + 9.0 * s],
                    18.0 * s,
                    label_color,
                );
            }
        }
        if self.save_failed
            && let Some(font) = font
        {
            font.draw_text(
                renderer,
                "Could not save options",
                [x + 24.0 * s, y + (panel_height - 29.0) * s],
                18.0 * s,
                accent,
            );
        }
    }
}

fn viewport([width, height]: [u32; 2]) -> UiViewport {
    UiViewport::new(width as f32, height as f32)
}

struct SelectorMotion {
    start: Instant,
    from: f32,
    to: f32,
    duration: f32,
}

impl SelectorMotion {
    fn new(from: f32, to: f32, duration: f32) -> Self {
        Self {
            start: Instant::now(),
            from,
            to,
            duration,
        }
    }

    fn y(&self) -> f32 {
        // The menu selector runs on real time while the simulation is frozen.
        let t = (self.start.elapsed().as_secs_f32() / self.duration).min(1.0);
        let eased = (1.0 + 10.0 * t).ln() / 11.0_f32.ln();
        self.from + (self.to - self.from) * eased
    }
}

struct FallbackLayout {
    origin: [f32; 2],
    scale: f32,
}

impl FallbackLayout {
    fn new(width: u32, height: u32) -> Self {
        let scale = (height as f32 / 720.0).min(width as f32 / 560.0);
        Self {
            origin: [width as f32 * 0.5 - 210.0 * scale, height as f32 * 0.18],
            scale,
        }
    }

    fn row(&self, row: usize) -> [f32; 4] {
        let [x, y] = self.origin;
        let s = self.scale;
        [
            x + 24.0 * s,
            y + (72.0 + row as f32 * 49.0) * s,
            372.0 * s,
            42.0 * s,
        ]
    }
}

#[cfg(test)]
mod quit_dialog_tests {
    use super::*;
    use crate::ui_message_box::MessageBox;
    use xray_formats::xml_ui::XmlDocument;

    #[test]
    fn quit_dialog_uses_template_button_bounds_and_releases_on_the_same_button() {
        let xml = XmlDocument::parse(r#"<w>
            <message_box_quit_windows x="240" y="256" width="541" height="255">
                <message_text x="49" y="28" width="461" height="150"><text>quit</text></message_text>
                <button_yes x="167" y="212" width="101" height="28"><text>yes</text></button_yes>
                <button_no x="272" y="212" width="101" height="28"><text>no</text></button_no>
            </message_box_quit_windows>
        </w>"#).unwrap();
        let mut menu = PauseMenu::default();
        menu.layouts.quit = MessageBox::read(
            xml.navigate("message_box_quit_windows", 0).unwrap(),
            |id, _| id.to_owned(),
            None,
            "Quit?",
        );
        assert!(menu.layouts.quit.is_some());
        menu.show(Page::Quit);
        let size = [1366, 768];
        let button = |x| viewport(size).virtual_to_screen_rect([x, 475.0, 1.0, 1.0]);
        let yes = button(440.0);
        let no = button(550.0);
        let mut input = EngineInput::default();
        input.on_mouse_move(yes[0], yes[1]);
        input.on_mouse_down(MouseButton::Left);
        assert!(matches!(menu.handle_input(&input, size[0], size[1], true), MenuOutcome::Stay));
        input.begin_frame();
        input.on_mouse_move(no[0], no[1]);
        input.on_mouse_up(MouseButton::Left);
        assert!(matches!(menu.handle_input(&input, size[0], size[1], true), MenuOutcome::Stay));
        assert!(menu.page == Page::Quit);

        input.begin_frame();
        input.on_mouse_move(yes[0], yes[1]);
        input.on_mouse_down(MouseButton::Left);
        menu.handle_input(&input, size[0], size[1], true);
        input.begin_frame();
        input.on_mouse_up(MouseButton::Left);
        assert!(matches!(menu.handle_input(&input, size[0], size[1], true), MenuOutcome::Quit));
    }
}
