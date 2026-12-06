use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LiveOptions {
    pub frame_limit: u32,
    pub texture_lod: u32,
    pub static_optimization: u32,
    pub dynamic_optimization: u32,
    pub optimize_shadows: bool,
    pub mouse_sensitivity: f32,
    pub aim_sensitivity: f32,
    pub invert_mouse: bool,
    pub head_bob: Option<f32>,
    pub draw_crosshair: bool,
    pub draw_hud: bool,
    pub draw_weapon: bool,
    pub ambient_volume: f32,
    pub wind_sound: bool,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            frame_limit: 0,
            texture_lod: 0,
            static_optimization: 0,
            dynamic_optimization: 0,
            optimize_shadows: true,
            // Preserve the current movement scale when there is no legacy profile.
            mouse_sensitivity: 0.1,
            aim_sensitivity: 1.0,
            invert_mouse: false,
            head_bob: None,
            draw_crosshair: true,
            draw_hud: true,
            draw_weapon: true,
            ambient_volume: 1.0,
            wind_sound: true,
        }
    }
}

impl LiveOptions {
    pub fn read(&mut self, key: &str, value: &str) {
        let flag = |previous| match value.trim() {
            "on" | "true" | "1" => true,
            "off" | "false" | "0" => false,
            _ => previous,
        };
        let number = |range: std::ops::RangeInclusive<f32>| {
            value
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|n| range.contains(n))
        };
        match key {
            "r__framelimit" => {
                if let Ok(limit @ 0..=500) = value.trim().parse() {
                    self.frame_limit = limit;
                }
            }
            "texture_lod" | "r__optimize_static_geom" | "r__optimize_dynamic_geom" => {
                if let Ok(level @ 0..=4) = value.trim().parse() {
                    match key {
                        "texture_lod" => self.texture_lod = level,
                        "r__optimize_static_geom" => self.static_optimization = level,
                        _ => self.dynamic_optimization = level,
                    }
                }
            }
            "r__optimize_shadow_geom" => self.optimize_shadows = flag(self.optimize_shadows),
            "mouse_sens" => {
                self.mouse_sensitivity = number(0.001..=0.6).unwrap_or(self.mouse_sensitivity)
            }
            "mouse_sens_aim" => {
                self.aim_sensitivity = number(0.5..=2.0).unwrap_or(self.aim_sensitivity)
            }
            "mouse_invert" => self.invert_mouse = flag(self.invert_mouse),
            "head_bob_factor" => self.head_bob = number(0.0..=2.0).or(self.head_bob),
            "hud_crosshair" => self.draw_crosshair = flag(self.draw_crosshair),
            "hud_draw" => self.draw_hud = flag(self.draw_hud),
            "hud_weapon" => self.draw_weapon = flag(self.draw_weapon),
            "ambient_volume" => {
                self.ambient_volume = number(0.0..=1.0).unwrap_or(self.ambient_volume)
            }
            "wind_sound" => self.wind_sound = flag(self.wind_sound),
            _ => {}
        }
    }

    pub fn write(self, output: &mut String) {
        let _ = write!(
            output,
            concat!(
                "\n[live_options]\nr__framelimit = {}\ntexture_lod = {}\n",
                "r__optimize_static_geom = {}\nr__optimize_dynamic_geom = {}\nr__optimize_shadow_geom = {}\n",
                "mouse_sens = {}\nmouse_sens_aim = {}\n",
                "mouse_invert = {}\nhud_crosshair = {}\nhud_draw = {}\nhud_weapon = {}\n",
                "ambient_volume = {}\nwind_sound = {}\n",
            ),
            self.frame_limit,
            self.texture_lod,
            self.static_optimization,
            self.dynamic_optimization,
            self.optimize_shadows,
            self.mouse_sensitivity,
            self.aim_sensitivity,
            self.invert_mouse,
            self.draw_crosshair,
            self.draw_hud,
            self.draw_weapon,
            self.ambient_volume,
            self.wind_sound
        );
        if let Some(value) = self.head_bob {
            let _ = writeln!(output, "head_bob_factor = {value}");
        }
    }
}
