use xray_formats::fonts::FontAlignment;

use super::catalog::{RowKind, title};
use super::layout::{MenuArt, OptionsLayout, Rect, draw_text_in};
use super::{MenuSettings, PauseMenu, UiFontResource};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsTab {
    #[default]
    Basic,
    Advanced,
    Sound,
    Extras,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Group {
        id: usize,
        column: usize,
        row: usize,
    },
    CatalogRow(usize),
    Visual,
    Sound,
    Extras,
    Basic,
    Advanced,
    Renderer,
    Monitor,
    Resolution,
    Fov,
    HudFov,
    ScreenMode,
    Vsync,
    FrameLimit,
    TextureLod,
    OptimizeStatic,
    OptimizeDynamic,
    OptimizeShadows,
    Visibility,
    Geometry,
    GrassDistance,
    GrassDensity,
    GrassHeight,
    Sunlight,
    SunShafts,
    Volume,
    HeadBob,
    Crosshair,
    DrawHud,
    DrawWeapon,
    MouseSensitivity,
    AimSensitivity,
    InvertMouse,
    AmbientVolume,
    WindSound,
    Backpack,
    Picker,
    MenuMouseAcceleration,
    MenuMouseSmoothing,
    Apply,
    Reset,
    Default,
    Cancel,
}

pub(super) const EXTRA_CONTROLS: &[Control] = &[
    Control::Backpack,
    Control::Picker,
    Control::MenuMouseAcceleration,
    Control::MenuMouseSmoothing,
];

impl SettingsTab {
    pub fn controls(self) -> impl Iterator<Item = Control> {
        use Control::*;
        let page: &[Control] = match self {
            Self::Basic => &[
                Basic, Advanced, Renderer, Monitor, Resolution, Fov, HudFov, ScreenMode,
            ],
            Self::Advanced => &[
                Basic,
                Advanced,
                Vsync,
                Visibility,
                Geometry,
                GrassDistance,
                GrassDensity,
                GrassHeight,
                Sunlight,
                SunShafts,
            ],
            Self::Sound => &[Volume],
            Self::Extras => EXTRA_CONTROLS,
        };
        [Visual, Sound, Extras]
            .into_iter()
            .chain(page.iter().copied())
            .chain([Apply, Reset, Default, Cancel])
    }

    fn is_visual(self) -> bool {
        matches!(self, Self::Basic | Self::Advanced)
    }

    fn header(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Basic => (
                "ui_options_slider_video",
                "ui_mm_title_video_basic",
                "Video settings",
            ),
            Self::Advanced => (
                "ui_options_slider_video_advanced",
                "ui_mm_title_video_advanced",
                "Advanced video settings",
            ),
            Self::Sound => (
                "ui_options_slider_sound",
                "ui_mm_title_sound",
                "Sound settings",
            ),
            Self::Extras => ("ui_options_slider_other", "", "Extras"),
        }
    }

    pub fn reset_fields(self, settings: &mut MenuSettings, source: MenuSettings) {
        match self {
            Self::Basic => {
                settings.fov = source.fov;
                settings.hud_fov = source.hud_fov;
                settings.borderless = source.borderless;
                settings.monitor = source.monitor;
                settings.resolution = source.resolution;
            }
            Self::Advanced => {
                settings.vsync = source.vsync;
                settings.visibility_scale = source.visibility_scale;
                settings.scene = source.scene;
            }
            Self::Sound => settings.master_volume = source.master_volume,
            Self::Extras => settings.extras = source.extras,
        }
    }
}

impl Control {
    pub fn category(self) -> Option<(usize, usize)> {
        match self {
            Self::Group { column, row, .. } => Some((column, row)),
            Self::Visual => Some((0, 0)),
            Self::Sound => Some((0, 1)),
            Self::Extras => Some((0, 2)),
            Self::Basic => Some((1, 0)),
            Self::Advanced => Some((1, 1)),
            _ => None,
        }
    }

    fn footer(self) -> Option<usize> {
        match self {
            Self::Apply => Some(0),
            Self::Reset => Some(1),
            Self::Default => Some(2),
            Self::Cancel => Some(3),
            _ => None,
        }
    }

    fn is_selected(self, menu: &PauseMenu) -> bool {
        let tab = menu.settings_tab;
        match self {
            Self::Group { id, column, .. } => menu.family[column] == Some(id),
            Self::Visual => tab.is_visual(),
            Self::Basic => tab == SettingsTab::Basic,
            Self::Advanced => tab == SettingsTab::Advanced,
            Self::Sound => tab == SettingsTab::Sound,
            Self::Extras => tab == SettingsTab::Extras,
            _ => false,
        }
    }

    pub fn rect(self, layout: &OptionsLayout, row: usize) -> Rect {
        if let Some((column, index)) = self.category() {
            let [x, y, w, h] = layout.trees[column];
            [x, y + layout.tree_pitch * index as f32, w, h]
        } else if let Some(index) = self.footer() {
            layout.buttons[index].rect
        } else {
            let [x, _, w, _] = layout.area;
            [
                x,
                layout.rows_top() + row as f32 * layout.row_height,
                w,
                layout.row_height,
            ]
        }
    }

    pub fn caption(self) -> (&'static str, &'static str) {
        match self {
            Self::Group { .. } | Self::CatalogRow(_) => ("", ""),
            Self::Visual => ("ui_mm_video", "Visual"),
            Self::Sound => ("ui_mm_sound", "Sound"),
            Self::Extras => ("", "Extras"),
            Self::Basic => ("ui_mm_video_basic", "Basic"),
            Self::Advanced => ("ui_mm_video_advanced", "Advanced"),
            Self::Renderer => ("ui_mm_video_basic_renderer", "Render type"),
            Self::Monitor => ("", "Monitor"),
            Self::Resolution => ("ui_mm_video_basic_resolution", "Resolution"),
            Self::Fov => ("ui_mm_video_basic_fov", "FOV"),
            Self::HudFov => ("ui_mm_video_basic_hud_fov", "HUD FOV"),
            Self::ScreenMode => ("ui_mm_video_basic_screen_mode", "Screen mode"),
            Self::Vsync => ("ui_mm_video_advanced_v_sync", "VSync"),
            Self::FrameLimit => ("ui_mm_video_advanced_framelimit", "Frame rate limit"),
            Self::TextureLod => ("ui_mm_video_advanced_texture_lod", "Texture quality"),
            Self::OptimizeStatic => (
                "ui_mm_video_advanced_optimize_static_geom",
                "Static geometry optimization",
            ),
            Self::OptimizeDynamic => (
                "ui_mm_video_advanced_optimize_dynamic_geom",
                "Dynamic geometry optimization",
            ),
            Self::OptimizeShadows => (
                "ui_mm_video_advanced_optimize_shadow_geom",
                "Shadow geometry optimization",
            ),
            Self::Visibility => ("ui_mm_video_advanced_vis_distance", "View distance"),
            Self::Geometry => ("ui_mm_video_advanced_geometry_lod", "Object detail"),
            Self::GrassDistance => ("ui_mm_video_advanced_detail_radius", "Grass distance"),
            Self::GrassDensity => ("ui_mm_video_advanced_detail_density", "Grass density"),
            Self::GrassHeight => ("ui_mm_video_advanced_detail_height", "Grass height"),
            Self::Sunlight => ("ui_mm_video_advanced_sun", "Sunlight"),
            Self::SunShafts => ("", "Volumetric sun shafts"),
            Self::Volume => ("ui_mm_sound_general_master_volume", "Master volume"),
            Self::HeadBob => ("ui_mm_video_hud_head_bob_factor", "Head bob factor"),
            Self::Crosshair => ("ui_mm_video_hud_show_crosshair", "Show crosshair"),
            Self::DrawHud => ("ui_mm_video_hud_show_hud", "Show HUD"),
            Self::DrawWeapon => ("ui_mm_video_hud_show_wpn", "Show first-person model"),
            Self::MouseSensitivity => ("ui_mm_control_general_mouse_sens", "Mouse sensitivity"),
            Self::AimSensitivity => ("ui_mm_control_general_mouse_sens_aim", "Aim sensitivity"),
            Self::InvertMouse => ("ui_mm_control_general_mouse_invert", "Invert mouse"),
            Self::AmbientVolume => ("ui_mm_sound_environment_ambient_volume", "Ambient volume"),
            Self::WindSound => ("ui_mm_sound_environment_wind_sound", "Wind sound"),
            Self::Backpack => ("", "Backpack animations"),
            Self::Picker => ("", "Inventory item picker"),
            Self::MenuMouseAcceleration => ("", "Menu mouse acceleration"),
            Self::MenuMouseSmoothing => ("", "Menu mouse smoothing"),
            Self::Apply => ("", "Apply"),
            Self::Reset => ("", "Reset"),
            Self::Default => ("", "Default"),
            Self::Cancel => ("", "Cancel"),
        }
    }

    fn slider(self) -> Option<[f32; 3]> {
        match self {
            Self::Fov => Some([5.0, 140.0, 1.0]),
            Self::HudFov => Some([0.1, 1.0, 0.01]),
            Self::FrameLimit => Some([0.0, 500.0, 2.0]),
            Self::TextureLod | Self::OptimizeStatic | Self::OptimizeDynamic => {
                Some([0.0, 4.0, 1.0])
            }
            Self::Visibility => Some([0.4, 1.5, 0.1]),
            Self::Geometry => Some([0.1, 1.5, 0.1]),
            Self::GrassDistance => Some([50.0, 250.0, 20.0]),
            Self::GrassDensity => Some([0.04, 1.0, 0.02]),
            Self::GrassHeight => Some([0.5, 2.0, 0.1]),
            Self::Volume | Self::AmbientVolume => Some([0.0, 1.0, 0.1]),
            Self::HeadBob => Some([0.0, 2.0, 0.1]),
            Self::MouseSensitivity => Some([0.001, 0.6, 0.01]),
            Self::AimSensitivity => Some([0.5, 2.0, 0.05]),
            _ => None,
        }
    }

    fn slider_value(self, settings: MenuSettings) -> f32 {
        match self {
            Self::Fov => settings.fov,
            Self::HudFov => settings.hud_fov,
            Self::FrameLimit => settings.live.frame_limit as f32,
            Self::TextureLod => settings.live.texture_lod as f32,
            Self::OptimizeStatic => settings.live.static_optimization as f32,
            Self::OptimizeDynamic => settings.live.dynamic_optimization as f32,
            Self::Visibility => settings.visibility_scale,
            Self::Geometry => settings.scene.geometry_lod,
            Self::GrassDistance => settings.scene.grass_radius as f32,
            Self::GrassDensity => settings.scene.grass_density,
            Self::GrassHeight => settings.scene.grass_height,
            Self::Volume => settings.master_volume,
            Self::AmbientVolume => settings.live.ambient_volume,
            Self::HeadBob => settings.live.head_bob.unwrap_or(1.0),
            Self::MouseSensitivity => settings.live.mouse_sensitivity,
            Self::AimSensitivity => settings.live.aim_sensitivity,
            _ => 0.0,
        }
    }

    pub fn adjust(
        self,
        settings: &mut MenuSettings,
        fraction: Option<f32>,
        direction: f32,
    ) -> bool {
        let Some([min, max, step]) = self.slider() else {
            return false;
        };
        let direction = if self.inverted_track() {
            -direction
        } else {
            direction
        };
        let value = fraction.map_or_else(
            || self.slider_value(*settings) + step * direction,
            |t| min + (max - min) * self.track_fraction(t.clamp(0.0, 1.0)),
        );
        let value = (min + ((value - min) / step).round() * step).clamp(min, max);
        match self {
            Self::Fov => settings.fov = value,
            Self::HudFov => settings.hud_fov = value,
            Self::FrameLimit => settings.live.frame_limit = value as u32,
            Self::TextureLod => settings.live.texture_lod = value as u32,
            Self::OptimizeStatic => settings.live.static_optimization = value as u32,
            Self::OptimizeDynamic => settings.live.dynamic_optimization = value as u32,
            Self::Visibility => settings.visibility_scale = value,
            Self::Geometry => settings.scene.geometry_lod = value,
            Self::GrassDistance => settings.scene.grass_radius = value as u32,
            Self::GrassDensity => settings.scene.grass_density = value,
            Self::GrassHeight => settings.scene.grass_height = value,
            Self::Volume => settings.master_volume = value,
            Self::AmbientVolume => settings.live.ambient_volume = value,
            Self::HeadBob => settings.live.head_bob = Some(value),
            Self::MouseSensitivity => settings.live.mouse_sensitivity = value,
            Self::AimSensitivity => settings.live.aim_sensitivity = value,
            _ => unreachable!(),
        }
        true
    }

    fn track_fraction(self, fraction: f32) -> f32 {
        if self.inverted_track() {
            1.0 - fraction
        } else {
            fraction
        }
    }

    fn inverted_track(self) -> bool {
        matches!(
            self,
            Self::GrassDensity | Self::TextureLod | Self::OptimizeStatic | Self::OptimizeDynamic
        )
    }

    pub fn slider_rect(self, layout: &OptionsLayout, row: Rect) -> Option<Rect> {
        self.slider().map(|_| inset(row, layout.track))
    }

    pub fn radio_rects(layout: &OptionsLayout, row: Rect) -> [Rect; 2] {
        let [x, y, width, height] = inset(row, layout.radio);
        let pitch = width / 3.0;
        [
            [x + 17.5 + pitch * 0.5, y, pitch, height],
            [x + 17.5 + pitch * 1.5, y, pitch, height],
        ]
    }

    fn checked(self, settings: MenuSettings) -> Option<bool> {
        match self {
            Self::Vsync => Some(settings.vsync),
            Self::OptimizeShadows => Some(settings.live.optimize_shadows),
            Self::Sunlight => Some(settings.scene.sunlight),
            Self::SunShafts => Some(settings.scene.volumetric_shafts),
            Self::Backpack => Some(settings.extras.backpack_animations),
            Self::Picker => Some(settings.extras.item_picker),
            Self::MenuMouseAcceleration => Some(settings.extras.menu_mouse_acceleration),
            Self::MenuMouseSmoothing => Some(settings.extras.menu_mouse_smoothing),
            Self::Crosshair => Some(settings.live.draw_crosshair),
            Self::DrawHud => Some(settings.live.draw_hud),
            Self::DrawWeapon => Some(settings.live.draw_weapon),
            Self::InvertMouse => Some(settings.live.invert_mouse),
            Self::WindSound => Some(settings.live.wind_sound),
            _ => None,
        }
    }

    pub fn reset(self, settings: &mut MenuSettings, source: MenuSettings) {
        match self {
            Self::Fov => settings.fov = source.fov,
            Self::HudFov => settings.hud_fov = source.hud_fov,
            Self::ScreenMode => settings.borderless = source.borderless,
            Self::Monitor => settings.monitor = source.monitor,
            Self::Resolution => settings.resolution = source.resolution,
            Self::Vsync => settings.vsync = source.vsync,
            Self::FrameLimit => settings.live.frame_limit = source.live.frame_limit,
            Self::TextureLod => settings.live.texture_lod = source.live.texture_lod,
            Self::OptimizeStatic => {
                settings.live.static_optimization = source.live.static_optimization
            }
            Self::OptimizeDynamic => {
                settings.live.dynamic_optimization = source.live.dynamic_optimization
            }
            Self::OptimizeShadows => settings.live.optimize_shadows = source.live.optimize_shadows,
            Self::Visibility => settings.visibility_scale = source.visibility_scale,
            Self::Geometry => settings.scene.geometry_lod = source.scene.geometry_lod,
            Self::GrassDistance => settings.scene.grass_radius = source.scene.grass_radius,
            Self::GrassDensity => settings.scene.grass_density = source.scene.grass_density,
            Self::GrassHeight => settings.scene.grass_height = source.scene.grass_height,
            Self::Sunlight => settings.scene.sunlight = source.scene.sunlight,
            Self::SunShafts => settings.scene.volumetric_shafts = source.scene.volumetric_shafts,
            Self::Volume => settings.master_volume = source.master_volume,
            Self::HeadBob => settings.live.head_bob = source.live.head_bob,
            Self::Crosshair => settings.live.draw_crosshair = source.live.draw_crosshair,
            Self::DrawHud => settings.live.draw_hud = source.live.draw_hud,
            Self::DrawWeapon => settings.live.draw_weapon = source.live.draw_weapon,
            Self::InvertMouse => settings.live.invert_mouse = source.live.invert_mouse,
            Self::MouseSensitivity => {
                settings.live.mouse_sensitivity = source.live.mouse_sensitivity
            }
            Self::AimSensitivity => settings.live.aim_sensitivity = source.live.aim_sensitivity,
            Self::AmbientVolume => settings.live.ambient_volume = source.live.ambient_volume,
            Self::WindSound => settings.live.wind_sound = source.live.wind_sound,
            Self::Backpack => {
                settings.extras.backpack_animations = source.extras.backpack_animations
            }
            Self::Picker => settings.extras.item_picker = source.extras.item_picker,
            Self::MenuMouseAcceleration => {
                settings.extras.menu_mouse_acceleration = source.extras.menu_mouse_acceleration;
            }
            Self::MenuMouseSmoothing => {
                settings.extras.menu_mouse_smoothing = source.extras.menu_mouse_smoothing;
            }
            _ => {}
        }
    }
}

fn inset(rect: Rect, [x, y, w, h]: Rect) -> Rect {
    [rect[0] + x, rect[1] + y, w, h]
}

const TEXT: [f32; 4] = [0.79, 0.79, 0.79, 1.0];

fn text(
    art: &mut MenuArt<'_>,
    font: Option<&UiFontResource>,
    label: &str,
    rect: Rect,
    align: FontAlignment,
    color: [f32; 4],
) {
    if let Some(font) = font {
        draw_text_in(
            art.renderer,
            font,
            label,
            art.vp.virtual_to_screen_rect(rect),
            align,
            color,
        );
    }
}

fn panel(art: &mut MenuArt<'_>, rect: Rect, color: [f32; 4]) {
    art.renderer
        .ui_fill_rect(art.vp.virtual_to_screen_rect(rect), color);
}

pub(super) fn render(
    menu: &PauseMenu,
    art: &mut MenuArt<'_>,
    fonts: [Option<&UiFontResource>; 3],
    layout: &OptionsLayout,
) {
    let [heading_font, label_font, button_font] = fonts;
    if !layout.frame.draw(art, layout.frame.rect) {
        panel(art, layout.panel, [0.09, 0.10, 0.10, 0.97]);
    }
    let (banner, key, fallback) = menu.settings_tab.header();
    let catalog_title;
    let (banner, key, fallback) = if let Some(group) = menu.active_group() {
        catalog_title = title(&group.id);
        group
            .header
            .as_ref()
            .map_or(("", "", catalog_title.as_str()), |(banner, key)| {
                (banner.as_str(), key.as_str(), catalog_title.as_str())
            })
    } else {
        (banner, key, fallback)
    };
    art.draw(banner, layout.header, None, [1.0; 4]);
    for line in layout.header_lines.iter().flatten() {
        line.draw(art, line.rect);
    }
    text(
        art,
        heading_font,
        &menu.layouts.text(key, fallback),
        layout.header_text,
        FontAlignment::Center,
        TEXT,
    );
    let (list_start, row_count) = menu.settings_lists();
    let visible = layout.visible_rows();
    let first = list_start + menu.settings_offset;
    for (index, control) in menu.settings_controls().enumerate() {
        if (list_start..list_start + row_count).contains(&index)
            && !(first..first + visible).contains(&index)
        {
            continue;
        }
        let rect = control.rect(layout, index.saturating_sub(first));
        let (key, fallback) = control.caption();
        let suffix = if index == menu.focused { "h" } else { "e" };
        if let Control::CatalogRow(row) = control {
            let row = &menu.catalog.as_ref().unwrap().rows[row];
            let label = menu.layouts.text(&row.label, &row.fallback);
            match row.kind {
                RowKind::Line => panel(
                    art,
                    [rect[0], rect[1] + rect[3] * 0.5, rect[2] - 10.0, 1.0],
                    [0.32, 0.31, 0.29, 0.75],
                ),
                RowKind::Heading => text(
                    art,
                    label_font,
                    &label,
                    inset(rect, layout.caption),
                    FontAlignment::Left,
                    TEXT,
                ),
                RowKind::Unavailable => {
                    let muted = [0.57, 0.57, 0.55, 1.0];
                    text(
                        art,
                        label_font,
                        &label,
                        inset(rect, layout.caption),
                        FontAlignment::Left,
                        muted,
                    );
                    text(
                        art,
                        label_font,
                        "Unavailable",
                        inset(rect, [layout.list[0], layout.list[1], layout.list[2], 18.0]),
                        FontAlignment::Left,
                        muted,
                    );
                }
            }
            continue;
        }
        let label = if let Control::Group { id, .. } = control {
            let group = &menu.catalog.as_ref().unwrap().groups[id];
            menu.layouts
                .text(&format!("ui_mm_menu_{}", group.id), &title(&group.id))
        } else {
            let label = menu.layouts.text(key, fallback);
            if control == Control::TextureLod {
                format!("{label} (restart)")
            } else {
                label
            }
        };
        if control.category().is_some() {
            let suffix = if control.is_selected(menu) {
                "t"
            } else {
                suffix
            };
            art.draw(
                &format!("{}_{suffix}", layout.tab_art),
                rect,
                None,
                [1.0; 4],
            );
            text(
                art,
                label_font,
                &label,
                inset(rect, layout.tree_label),
                FontAlignment::Left,
                TEXT,
            );
        } else if let Some(button) = control.footer() {
            art.draw(
                &format!("{}_{suffix}", layout.buttons[button].name),
                rect,
                None,
                [1.0; 4],
            );
            text(
                art,
                button_font,
                &layout.labels[button],
                rect,
                FontAlignment::Center,
                [1.0; 4],
            );
        } else {
            text(
                art,
                label_font,
                &label,
                inset(rect, layout.caption),
                FontAlignment::Left,
                TEXT,
            );
            if let Some([min, max, _]) = control.slider() {
                let value = control.slider_value(menu.pending);
                let [x, y, w, h] = inset(rect, layout.track);
                art.draw("ui_inGame2_opt_slider_bar_e", [x, y, w, h], None, [1.0; 4]);
                let thumb = art.vp.screen_to_virtual_width(21.0 * art.vp.height / 768.0);
                let fraction =
                    control.track_fraction(((value - min) / (max - min)).clamp(0.0, 1.0));
                let x = x + (w - thumb) * fraction;
                art.draw(
                    "ui_inGame2_opt_slider_box_e",
                    [x, y, thumb, h],
                    None,
                    [1.0; 4],
                );
                let value = if control == Control::GrassDensity {
                    format!("{:.0}%", fraction * 100.0)
                } else if matches!(
                    control,
                    Control::TextureLod | Control::OptimizeStatic | Control::OptimizeDynamic
                ) {
                    format!("{} / 4", 4 - value as u32)
                } else if matches!(
                    control,
                    Control::Fov | Control::GrassDistance | Control::FrameLimit
                ) {
                    format!("{value:.0}")
                } else if control == Control::MouseSensitivity {
                    format!("{value:.3}")
                } else {
                    format!("{value:.2}")
                };
                text(
                    art,
                    label_font,
                    &value,
                    inset(rect, layout.track_value),
                    FontAlignment::Center,
                    [0.78, 0.78, 0.98, 1.0],
                );
            } else if let Some(checked) = control.checked(menu.pending) {
                let sprite = if checked {
                    "ui_inGame2_checkbox_t"
                } else {
                    "ui_inGame2_checkbox_e"
                };
                if !art.draw(sprite, inset(rect, layout.check), None, [1.0; 4]) {
                    text(
                        art,
                        label_font,
                        if checked { "On" } else { "Off" },
                        inset(rect, layout.check),
                        FontAlignment::Center,
                        TEXT,
                    );
                }
            } else if control == Control::ScreenMode {
                let [radio_x, radio_y, radio_width, _] = inset(rect, layout.radio);
                art.draw("ui_radio_d", [radio_x, radio_y, 35.0, 30.0], None, [1.0; 4]);
                let pitch = radio_width / 3.0;
                text(
                    art,
                    label_font,
                    "Fullscreen",
                    [radio_x + 17.5 - pitch * 0.5, radio_y + 30.0, pitch, 16.0],
                    FontAlignment::Center,
                    [0.43, 0.43, 0.43, 1.0],
                );
                for (i, [x, y, w, h]) in Control::radio_rects(layout, rect).into_iter().enumerate()
                {
                    let selected = menu.pending.borderless == (i == 0);
                    art.draw(
                        if selected { "ui_radio_t" } else { "ui_radio_e" },
                        [x + w * 0.5 - 17.5, y, 35.0, 30.0],
                        None,
                        [1.0; 4],
                    );
                    text(
                        art,
                        label_font,
                        if i == 0 { "Borderless" } else { "Windowed" },
                        [x, y + h - 10.0, w, 16.0],
                        FontAlignment::Center,
                        TEXT,
                    );
                }
            } else {
                let value = match control {
                    Control::Renderer => "DirectX 12".to_owned(),
                    Control::Monitor if menu.pending.monitor == 0 => "Auto".to_owned(),
                    Control::Monitor => format!("Display {}", menu.pending.monitor),
                    Control::Resolution if menu.pending.borderless => {
                        "Desktop resolution".to_owned()
                    }
                    Control::Resolution if menu.pending.resolution == [0, 0] => "Auto".to_owned(),
                    Control::Resolution => format!(
                        "{} x {}",
                        menu.pending.resolution[0], menu.pending.resolution[1]
                    ),
                    _ => String::new(),
                };
                let [x, y, w, _] = inset(rect, layout.list);
                panel(art, [x, y + 1.0, w, 18.0], [0.075, 0.075, 0.07, 0.78]);
                text(
                    art,
                    label_font,
                    &value,
                    [x + 4.0, y + 1.0, w - 4.0, 18.0],
                    FontAlignment::Left,
                    TEXT,
                );
                if control == Control::Monitor
                    || control == Control::Resolution && !menu.pending.borderless
                {
                    text(
                        art,
                        label_font,
                        ">",
                        [x + w - 18.0, y, 16.0, 18.0],
                        FontAlignment::Center,
                        TEXT,
                    );
                }
            }
        }
    }
    if row_count > visible {
        let [x, y, width, height] = layout.area;
        let top = layout.rows_top();
        let track = (y + height - top).max(1.0);
        let thumb = track * visible as f32 / row_count as f32;
        let offset = (track - thumb) * menu.settings_offset as f32 / (row_count - visible) as f32;
        panel(
            art,
            [x + width - 5.0, top, 3.0, track],
            [0.20, 0.19, 0.18, 0.8],
        );
        panel(
            art,
            [x + width - 5.0, top + offset, 3.0, thumb],
            [0.54, 0.51, 0.43, 1.0],
        );
    }
    if menu.save_failed {
        text(
            art,
            label_font,
            "Could not save settings",
            layout.notification,
            FontAlignment::Center,
            [0.95, 0.63, 0.32, 1.0],
        );
    } else if menu.current != menu.pending {
        text(
            art,
            label_font,
            "Pending changes",
            layout.notification,
            FontAlignment::Center,
            [0.95, 0.63, 0.32, 1.0],
        );
    }
}
