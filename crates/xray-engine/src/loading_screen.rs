use std::time::{SystemTime, UNIX_EPOCH};

use crate::level_transition::canonical_level_name;
use crate::render_bridge::{load_ui_font, load_vfs_texture};
use crate::ui_inventory::UiFontResource;
use xray_formats::fonts::{FontAlignment, FontDrawParams, parse_colored_text_lines};
use xray_formats::vfs_bridge::{load_ltx_tree_from_vfs, load_xml_from_vfs};
use xray_formats::xml_ui::LocalizationTable;
use xray_render_dx12::Dx12Renderer;
use xray_vfs::VirtualFileSystem;

const FRAME_TEXTURE: &str = "textures/ui/ui_actor_loadgame_screen.dds";
const SIDE_TEXTURE: &str = "textures/ui/ui_actor_widescreen_sidepanels.dds";
const PROGRESS_SEGMENTS: u32 = 40;

#[derive(Clone, Copy)]
pub(crate) enum LoadStage {
    ReadSave,
    ResolveLevel,
    LevelHeader,
    Geometry,
    LevelData,
    Visuals,
    RestoreActor,
    Upload,
    Ready,
}

#[derive(Default)]
pub(crate) struct LoadingScreen {
    logo: Option<String>,
    tip: Option<LoadingTip>,
    font: Option<(u32, Option<UiFontResource>)>,
}

struct LoadingTip {
    header: String,
    number: String,
    text: String,
}

struct Layout {
    width: f32,
    height: f32,
    center_scale: f32,
    side_width: f32,
}

impl Layout {
    fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as f32, height as f32);
        let aspect = width / height;
        let (center_scale, side_width) = if aspect > 1.77 {
            (0.75, 171.0 * 0.75)
        } else if aspect > 1.34 {
            (0.8333, 102.6 * 0.8333)
        } else {
            (1.0, 0.0)
        };
        Self {
            width,
            height,
            center_scale,
            side_width,
        }
    }

    fn rect(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let (sx, sy) = (self.width / 1024.0, self.height / 768.0);
        [x * sx, y * sy, w * sx, h * sy]
    }

    fn center(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        self.rect([
            self.side_width + x * self.center_scale,
            y,
            w * self.center_scale,
            h,
        ])
    }
}

impl LoadingScreen {
    pub(crate) fn set_level(&mut self, vfs: &VirtualFileSystem, level_dir: &str, language: &str) {
        // The original picks a cosmetic variant without tying it to gameplay state.
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as usize;
        let level = canonical_level_name(level_dir);
        let level_dir = level_dir.trim_end_matches(['/', '\\']);
        let logos: Vec<_> = (1..)
            .map_while(|i| {
                let stem = format!("intro/intro_{level}_{i}.dds");
                let global = format!("textures/{stem}");
                let local = format!("{level_dir}/{stem}");
                [global, local].into_iter().find(|path| vfs.exists(path))
            })
            .collect();
        self.logo = seed
            .checked_rem(logos.len())
            .map(|index| logos[index].clone());

        // Stock loadscreen.script selects uniformly from the authored tip count.
        let tip_count = vfs
            .read_to_string_lossy("scripts/loadscreen.script")
            .ok()
            .and_then(|script| {
                script.lines().find_map(|line| {
                    let line = line.split("--").next()?.trim();
                    line.strip_prefix("local tip_count")?
                        .trim_start()
                        .strip_prefix('=')?
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
            });
        let Some(number) = tip_count
            .and_then(|count| seed.checked_rem(count))
            .map(|index| index + 1)
        else {
            return;
        };
        let localization = load_ltx_tree_from_vfs(vfs, "configs/localization.ltx", &[]).ok();
        let language = localization
            .as_ref()
            .and_then(|settings| settings.read_str("string_table", "language"))
            .unwrap_or(language);
        let mut strings = LocalizationTable::new(language);
        let languages = ["eng"]
            .into_iter()
            .chain((language != "eng").then_some(language));
        for lang in languages {
            if let Ok(doc) =
                load_xml_from_vfs(vfs, &format!("configs/text/{lang}/ui_st_loadscreen.xml"))
            {
                strings.merge_doc(&doc);
            }
        }
        let id = format!("ls_tip_{number}");
        let text = strings.translate(&id);
        if !text.is_empty() && text != id {
            self.tip = Some(LoadingTip {
                header: strings.translate("ls_header").to_owned(),
                number: format!("{}{number}:", strings.translate("ls_tip_number")),
                text: text.to_owned(),
            });
        }
    }

    pub(crate) fn draw(
        &mut self,
        renderer: &mut Dx12Renderer,
        vfs: &VirtualFileSystem,
        stage: LoadStage,
    ) -> windows::core::Result<()> {
        let (width, height) = (renderer.width.max(1), renderer.height.max(1));
        let layout = Layout::new(width, height);
        let end = (stage as u32 + 1) as f32 / (LoadStage::Ready as u32 + 1) as f32;
        renderer.clear_backbuffer([0.0, 0.0, 0.0, 1.0]);

        if let Ok(frame) = load_vfs_texture(renderer, Some(vfs), FRAME_TEXTURE) {
            // Match dxApplicationRender: draw the alpha-weighted progress strip
            // first so the loading frame can mask it.
            let step = 506.0 / PROGRESS_SEGMENTS as f32;
            for segment in 0..PROGRESS_SEGMENTS {
                let x = segment as f32 * step;
                let alpha = 1.0
                    / (1.0 + ((segment as f32 + 0.5 - end * PROGRESS_SEGMENTS as f32) * 0.5).exp());
                renderer.ui_draw_textured_rect(
                    layout.center([260.0 + x, 599.0, step, 4.0]),
                    [
                        x / 1024.0,
                        772.0 / 1024.0,
                        (x + step) / 1024.0,
                        776.0 / 1024.0,
                    ],
                    frame,
                    [1.0, 1.0, 1.0, alpha],
                );
            }
            renderer.ui_draw_textured_rect(
                layout.center([0.0, 0.0, 1024.0, 768.0]),
                [0.0, 0.0, 1.0, 0.75],
                frame,
                [1.0; 4],
            );
        } else {
            renderer.ui_draw_meter_bar(
                layout.center([260.0, 599.0, 506.0, 4.0]),
                end,
                [0.12, 0.12, 0.12, 1.0],
                [0.65, 0.65, 0.65, 1.0],
            );
        }

        if layout.side_width > 0.0
            && let Ok(sides) = load_vfs_texture(renderer, Some(vfs), SIDE_TEXTURE)
        {
            for (x, uv_x) in [(0.0, 0.0), (1024.0 - layout.side_width, 0.125)] {
                renderer.ui_draw_textured_rect(
                    layout.rect([x, 0.0, layout.side_width, 768.0]),
                    [uv_x, 0.0, uv_x + 0.125, 0.75],
                    sides,
                    [1.0; 4],
                );
            }
        }
        if let Some(logo) = &self.logo
            && let Ok(texture) = load_vfs_texture(renderer, Some(vfs), logo)
        {
            renderer.ui_draw_textured_rect(
                layout.center([0.0, 173.0, 1024.0, 399.0]),
                [0.0, 0.0, 1.0, 0.77926],
                texture,
                [1.0; 4],
            );
        }
        if let Some(tip) = &self.tip {
            if self
                .font
                .as_ref()
                .is_none_or(|(old_height, _)| *old_height != height)
            {
                let font = load_ltx_tree_from_vfs(vfs, "$game_configs$/fonts.ltx", &[])
                    .ok()
                    .and_then(|fonts| {
                        load_ui_font(renderer, vfs, &fonts, "ui_font_letterica18_russian", height)
                    });
                self.font = Some((height, font));
            }
            if let Some((_, Some(font))) = &self.font {
                let size = font.atlas.line_height;
                let mut y = layout.rect([0.0, 622.0, 0.0, 0.0])[1];
                let line = |renderer: &mut Dx12Renderer, text: &str, y: f32| {
                    font.draw_aligned(
                        renderer,
                        text,
                        [layout.width * 0.5, y],
                        size,
                        FontAlignment::Center,
                        [103.0 / 255.0, 103.0 / 255.0, 103.0 / 255.0, 1.0],
                    );
                };
                line(renderer, &tip.header, y);
                y += size * 2.0;
                line(renderer, &tip.number, y);
                y += size;
                let max_width =
                    600.0 * layout.width / 1024.0 * if layout.side_width > 0.0 { 0.8 } else { 1.0 };
                let params = FontDrawParams {
                    current_height: size,
                    ..Default::default()
                };
                let lines = parse_colored_text_lines(&tip.text, 0xff676767, None, false, true);
                for wrapped in font
                    .atlas
                    .wrap_colored_lines(&lines, max_width, &params, true)
                {
                    let wrapped: String = wrapped.into_iter().map(|part| part.text).collect();
                    line(renderer, &wrapped, y);
                    y += size;
                }
            }
        }
        renderer.ui_flush(width, height)
    }
}
