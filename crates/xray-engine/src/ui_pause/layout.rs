use crate::ui_inventory::UiFontResource;
use xray_formats::fonts::FontAlignment;
use xray_formats::vfs_bridge::{load_ui_xml_for_viewport_from_vfs, load_xml_from_vfs};
use xray_formats::xml_ui::{
    LocalizationTable, UiTextureAtlasMap, UiViewport, XmlDocument, XmlNode,
};
use xray_render_dx12::Dx12Renderer;
use xray_vfs::VirtualFileSystem;

pub(super) type Rect = [f32; 4];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MainAction {
    Resume,
    New,
    Load,
    LastSave,
    Options,
    Title,
    Quit,
    Unavailable,
}

impl MainAction {
    pub fn from_xml(node: &XmlNode) -> Option<Self> {
        match node.attr("name")? {
            "btn_ret" => Some(Self::Resume),
            "btn_newgame" => Some(Self::New),
            "btn_load" => Some(Self::Load),
            "btn_lastsave" => Some(Self::LastSave),
            "btn_options" => Some(Self::Options),
            "btn_quit_to_mm" => Some(Self::Title),
            "btn_quit" => Some(Self::Quit),
            _ => Some(Self::Unavailable),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Resume => "Return to game",
            Self::New => "New game",
            Self::Load => "Load game",
            Self::LastSave => "Last save",
            Self::Options => "Settings",
            Self::Title => "Quit game",
            Self::Quit => "Exit to Windows",
            Self::Unavailable => "",
        }
    }
}

pub(super) struct MainLayout {
    pub buttons: Vec<(MainAction, String)>,
    first: Rect,
    pitch: f32,
    focus_inset: [f32; 2],
    focus_size: [f32; 2],
    initial_y: f32,
    slider_track_height: f32,
    pub font_section: &'static str,
    pub text_color: [f32; 4],
    pub background: Vec<TextureWidget>,
    pub selector_art: Option<TextureWidget>,
    pub selector_child_y: f32,
    pub version: Rect,
    pub disclaimer: Option<Rect>,
}

impl MainLayout {
    pub fn read(
        xml: &XmlDocument,
        table: Option<&LocalizationTable>,
        menu_path: &str,
    ) -> Option<Self> {
        let widget = xml.navigate("shniaga_wnd", 0)?;
        let region = widget.navigate("buttons_region", 0)?;
        let button_height = xml.navigate("button", 0)?.attr_f32("h", 0.0);
        let list = xml
            .navigate(menu_path, 0)
            .or_else(|| xml.navigate("menu_main", 0))?;
        let mut buttons = Vec::new();
        for node in list.children_named("btn") {
            if let Some(action) = MainAction::from_xml(node) {
                let fallback = match node.attr("name") {
                    Some("btn_save") => "Save game",
                    Some("btn_mcm") => "Mod Configuration Menu",
                    Some("btn_originals") => "Original Games",
                    Some("btn_multiplayer") => "Connect to Session",
                    _ => action.label(),
                };
                let label = localized(table, node.attr("caption"), fallback);
                if !label.is_empty() {
                    buttons.push((action, label));
                }
            }
        }
        let interval = region.attr_f32("vert_interval", 0.0);
        let left = region.attr_f32("left_ident", 0.0);
        let right = region.attr_f32("right_ident", 0.0);
        let first = [
            widget.attr_f32("x", 0.0) + region.attr_f32("x", 0.0) + right,
            widget.attr_f32("y", 0.0)
                + region.attr_f32("y", 0.0)
                + region.attr_f32("top_indent", 0.0)
                + interval,
            region.attr_f32("width", 0.0) - left - right,
            button_height,
        ];
        if buttons.is_empty() || !valid_rect(first) || !(interval.is_finite() && interval >= 0.0) {
            return None;
        }
        let slider = widget.navigate("shniaga", 0)?;
        let focus = slider.navigate("magnifire", 0)?;
        let focus_box = node_rect(focus, [slider.attr_f32("x", 0.0), 0.0]);
        let y_offset = focus
            .navigate("y_offset", 0)
            .and_then(|node| node.text.trim().parse::<f32>().ok())
            .filter(|value| value.is_finite())
            .unwrap_or(0.0);
        let focus_inset = [
            focus_box[0] + widget.attr_f32("x", 0.0) - first[0],
            y_offset,
        ];
        let initial_y = widget.attr_f32("y", 0.0) + slider.attr_f32("y", 0.0) + focus_box[1];
        let slider_track_height = widget.attr_f32("height", 0.0);
        if !valid_rect(focus_box) || !initial_y.is_finite() || slider_track_height <= 1.0 {
            return None;
        }
        let font_section = font_section(list.attr_or("font", "graffiti19"))
            .unwrap_or("ui_font_graffiti19_russian");
        let text_color = ["r", "g", "b", "a"]
            .map(|channel| list.attr_i32(channel, 255).clamp(0, 255) as f32 / 255.0);
        Some(Self {
            buttons,
            first,
            pitch: button_height + interval,
            focus_inset,
            focus_size: [focus_box[2], focus_box[3]],
            initial_y,
            slider_track_height,
            font_section,
            text_color,
            background: background(xml)
                .into_iter()
                .filter(|widget| {
                    !matches!(widget.name.as_str(), r"ui\moty2018" | r"ui\moty2019" | r"ui\moty2022")
                })
                .collect(),
            selector_art: TextureWidget::read(
                slider,
                [widget.attr_f32("x", 0.0), widget.attr_f32("y", 0.0)],
            ),
            selector_child_y: focus_box[1],
            version: xml
                .navigate("static_version", 0)
                .map_or([14.0, 740.0, 600.0, 18.0], |node| {
                    let [x, y, _, _] = node_rect(node, [0.0; 2]);
                    [x, y, 600.0, 18.0]
                }),
            disclaimer: xml
                .navigate("static_disclaimer", 0)
                .map(|node| node_rect(node, [0.0; 2]))
                .filter(|rect| valid_rect(*rect)),
        })
    }

    pub fn row(&self, row: usize) -> Rect {
        let mut rect = self.first;
        rect[1] += self.pitch * row as f32;
        rect
    }

    pub fn selector(&self, row: usize) -> Rect {
        let [x, y, _, _] = self.row(row);
        [
            x + self.focus_inset[0],
            y + self.focus_inset[1],
            self.focus_size[0],
            self.focus_size[1],
        ]
    }

    pub fn selector_start(&self) -> f32 {
        self.initial_y
    }

    pub fn selector_duration(&self, from: f32, to: f32) -> f32 {
        ((1.0 + (from - to).abs()).ln() / self.slider_track_height.ln() * 0.3).max(0.1)
    }
}

pub(super) struct TextureWidget {
    pub rect: Rect,
    pub name: String,
    source: Option<Rect>,
    tint: [f32; 4],
}

impl TextureWidget {
    pub fn read(node: &XmlNode, origin: [f32; 2]) -> Option<Self> {
        let texture = node.navigate("texture", 0)?;
        let name = texture.text.trim();
        (!name.is_empty()).then(|| Self {
            rect: node_rect(node, origin),
            name: name.to_owned(),
            source: Some(node_rect(texture, [0.0; 2])).filter(|rect| valid_rect(*rect)),
            tint: ["r", "g", "b", "a"]
                .map(|key| texture.attr_i32(key, 255).clamp(0, 255) as f32 / 255.0),
        })
    }

    pub fn draw(&self, art: &mut MenuArt<'_>, rect: Rect) -> bool {
        art.draw(&self.name, rect, self.source, self.tint)
    }
}

fn background(xml: &XmlDocument) -> Vec<TextureWidget> {
    let Some(node) = xml.navigate("background", 0) else {
        return Vec::new();
    };
    let [x, y, _, _] = node_rect(node, [0.0; 2]);
    node.children_named("auto_static")
        .filter_map(|child| TextureWidget::read(child, [x, y]))
        .collect()
}

pub(crate) struct MenuArt<'a> {
    pub renderer: &'a mut Dx12Renderer,
    pub vfs: Option<&'a VirtualFileSystem>,
    pub atlas: Option<&'a UiTextureAtlasMap>,
    pub vp: UiViewport,
}

impl MenuArt<'_> {
    pub fn draw(&mut self, name: &str, rect: Rect, source: Option<Rect>, tint: [f32; 4]) -> bool {
        let region = self.atlas.and_then(|atlas| atlas.get(name));
        let path = region.map_or_else(
            || xray_formats::thm::texture_stem_to_dds_vpath(name),
            |region| region.dds_vpath(),
        );
        let Ok(index) = crate::render_bridge::load_vfs_texture(self.renderer, self.vfs, &path)
        else {
            return false;
        };
        let Some(texture) = self.renderer.get_texture_by_index(index) else {
            return false;
        };
        let desc = unsafe { texture.resource.GetDesc() };
        let (w, h) = (desc.Width as f32, desc.Height as f32);
        let uv = source.map_or_else(
            || {
                region.map_or(
                    [
                        0.0,
                        0.0,
                        texture.width as f32 / w,
                        texture.height as f32 / h,
                    ],
                    |region| region.uv_rect(w, h),
                )
            },
            |[x, y, width, height]| [x / w, y / h, (x + width) / w, (y + height) / h],
        );
        self.renderer
            .ui_draw_textured_rect(self.vp.virtual_to_screen_rect(rect), uv, index, tint);
        true
    }
}

pub(super) struct OptionsLayout {
    pub panel: Rect,
    pub area: Rect,
    pub header: Rect,
    pub header_text: Rect,
    pub header_lines: [Option<TextureWidget>; 2],
    pub header_spacing: f32,
    pub trees: [Rect; 3],
    pub tree_label: Rect,
    pub tree_pitch: f32,
    pub row_height: f32,
    pub caption: Rect,
    pub list: Rect,
    pub track: Rect,
    pub track_value: Rect,
    pub radio: Rect,
    pub check: Rect,
    pub buttons: [TextureWidget; 4],
    pub labels: [String; 4],
    pub notification: Rect,
    pub label_font: &'static str,
    pub button_font: &'static str,
    pub background: Vec<TextureWidget>,
    pub frame: TextureWidget,
    pub tab_art: String,
}

impl OptionsLayout {
    pub fn rows_top(&self) -> f32 {
        self.header[1] + self.header[3] + self.header_spacing - 20.0
    }

    pub fn visible_rows(&self) -> usize {
        ((self.area[1] + self.area[3] - self.rows_top()) / self.row_height).floor().max(1.0) as usize
    }

    pub fn read(xml: &XmlDocument, table: Option<&LocalizationTable>) -> Option<Self> {
        let main = xml.navigate("main", 0)?;
        let origin = [main.attr_f32("x", 0.0), main.attr_f32("y", 0.0)];
        let rect = |name| Some(node_rect(main.navigate(name, 0)?, origin));
        let area = rect("scroll")?;
        let elements = xml.navigate("elements", 0)?;
        let element_rect = |name| Some(node_rect(elements.navigate(name, 0)?, [0.0; 2]));
        let slide = elements.navigate("slide", 0)?;
        // UIOptions:Register_Slide offsets the picture by 20 virtual pixels,
        // then Reset_opt adds another 10 pixels of space after each row.
        let header = node_rect(slide, [area[0], area[1] + 20.0]);
        let header_text = node_rect(slide.navigate("txt", 0)?, [header[0], header[1]]);
        let row_height = main.navigate("st", 0)?.attr_f32("height", 0.0);
        let tree_pitch = main.navigate("st_tree", 0)?.attr_f32("height", 0.0);
        let tab = TextureWidget::read(elements.navigate("btn_list", 0)?, [0.0; 2])?;
        let first = rect("tree_1")?;
        let second = rect("tree_2")?;
        let third = rect("tree_3").unwrap_or([second[0] * 2.0 - first[0], second[1], 0.0, 0.0]);
        let trees = [first, second, third].map(|[x, y, _, _]| [x, y, tab.rect[2], tab.rect[3]]);
        let mut labels = ["Apply", "Reset", "Default", "Cancel"].map(str::to_owned);
        let mut buttons = Vec::new();
        for (i, name) in ["btn_accept", "btn_reset", "btn_default", "btn_cancel"]
            .into_iter()
            .enumerate()
        {
            let node = main.navigate(name, 0)?;
            buttons.push(TextureWidget::read(node, origin)?);
            let caption = node.navigate("text", 0)?;
            labels[i] = localized(table, Some(caption.text.trim()), &labels[i]);
        }
        let panel = node_rect(main, [0.0, 0.0]);
        let notification = rect("notify")?;
        if ![panel, header, header_text, area, notification]
            .into_iter()
            .chain(trees)
            .chain(buttons.iter().map(|button| button.rect))
            .all(valid_rect)
            || !row_height.is_finite()
            || row_height <= 0.0
            || !tree_pitch.is_finite()
            || tree_pitch <= 0.0
        {
            return None;
        }
        let caption = xml.navigate("elements:cap", 0)?;
        Some(Self {
            panel,
            area,
            header,
            header_text,
            header_lines: ["line_1", "line_2"]
                .map(|name| TextureWidget::read(slide.navigate(name, 0)?, [header[0], header[1]])),
            header_spacing: 30.0,
            trees,
            tree_label: element_rect("txt_list")?,
            tree_pitch,
            row_height,
            caption: element_rect("cap")?,
            list: element_rect("list")?,
            track: element_rect("track")?,
            track_value: element_rect("track_value")?,
            radio: element_rect("radio_horz")?,
            check: element_rect("check")?,
            buttons: buttons.try_into().ok()?,
            labels,
            notification,
            label_font: font_section(caption.navigate("text", 0)?.attr_or("font", "letterica16"))
                .unwrap_or("ui_font_letterica16_russian"),
            button_font: font_section(
                main.navigate("btn_accept:text", 0)?
                    .attr_or("font", "letterica18"),
            )
            .unwrap_or("ui_font_letterica18_russian"),
            background: background(xml),
            frame: TextureWidget::read(main.navigate("frame", 0)?, origin)?,
            tab_art: tab.name,
        })
    }
}

#[derive(Default)]
pub(super) struct MenuLayouts {
    pub main: Option<MainLayout>,
    pub options: Option<OptionsLayout>,
    pub quit: Option<crate::ui_message_box::MessageBox>,
    loaded_for: Option<(u8, &'static str)>,
    localization: Option<LocalizationTable>,
}

impl MenuLayouts {
    pub fn text(&self, id: &str, fallback: &str) -> String {
        localized(self.localization.as_ref(), Some(id), fallback)
    }
    pub fn sync(
        &mut self,
        vfs: &VirtualFileSystem,
        viewport: UiViewport,
        menu_path: &'static str,
        language: &str,
    ) -> bool {
        let mode = (viewport.screen_mode(), menu_path);
        if self.loaded_for == Some(mode) {
            return false;
        }
        if self.loaded_for.is_none() {
            let mut table = LocalizationTable::new(language);
            let languages = ["eng", language];
            let count = if language.eq_ignore_ascii_case("eng") {
                1
            } else {
                2
            };
            for lang in &languages[..count] {
                for name in ["ui_st_mm.xml", "ui_st_options.xml", "ui_st_keybinding.xml"] {
                    if let Ok(doc) = load_xml_from_vfs(vfs, &format!("configs/text/{lang}/{name}"))
                    {
                        table.merge_doc(&doc);
                    }
                }
            }
            self.localization = Some(table);
        }
        let table = self.localization.as_ref();
        self.main = load_ui_xml_for_viewport_from_vfs(vfs, "ui_mm_main.xml", &viewport)
            .ok()
            .and_then(|doc| MainLayout::read(&doc, table, menu_path));
        self.options = load_ui_xml_for_viewport_from_vfs(vfs, "ui_options.xml", &viewport)
            .ok()
            .and_then(|doc| OptionsLayout::read(&doc, table));
        self.quit = load_ui_xml_for_viewport_from_vfs(vfs, "message_box.xml", &viewport)
            .ok()
            .and_then(|doc| {
                crate::ui_message_box::MessageBox::read(
                    doc.navigate("message_box_quit_windows", 0)?,
                    |id, fallback| localized(table, Some(id), fallback),
                    None,
                    "Quit to Windows?",
                )
            });
        self.loaded_for = Some(mode);
        true
    }
}

pub(crate) struct CursorSequence {
    frames: Vec<String>,
    fps: u32,
    ping_pong: bool,
    start: std::time::Instant,
}

impl CursorSequence {
    pub(crate) fn read(vfs: &VirtualFileSystem) -> Option<Self> {
        let text = vfs
            .read_to_string_lossy("textures/ui/ui_ani_cursor.seq")
            .ok()?;
        let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let first = lines.next()?;
        let ping_pong = first.eq_ignore_ascii_case("cycled");
        let fps = if ping_pong { lines.next()? } else { first }
            .parse()
            .ok()
            .filter(|fps| (1..=1000).contains(fps))?;
        let frames = lines
            .filter(|name| vfs.exists(&xray_formats::thm::texture_stem_to_dds_vpath(name)))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        (!frames.is_empty()).then(|| Self {
            frames,
            fps,
            ping_pong,
            start: std::time::Instant::now(),
        })
    }

    fn frame(&self) -> &str {
        let n = self.frames.len();
        let frame = (self.start.elapsed().as_millis() / u128::from(1000 / self.fps)) as usize;
        let index = frame % if self.ping_pong { 2 * n } else { n };
        &self.frames[if index < n { index } else { 2 * n - index - 1 }]
    }

    pub(crate) fn draw(&self, art: &mut MenuArt<'_>, (x, y): (f32, f32), [width, height]: [u32; 2]) -> bool {
        if !(0.0..width as f32).contains(&x) || !(0.0..height as f32).contains(&y) {
            return false;
        }
        art.draw(
            self.frame(),
            [art.vp.screen_to_virtual_width(x), art.vp.screen_to_virtual_height(y), 40.0 * art.vp.kx(), 40.0],
            Some([0.0, 0.0, 40.0, 40.0]),
            [1.0; 4],
        )
    }
}

pub(super) fn font_section(alias: &str) -> Option<&'static str> {
    Some(match alias {
        "graffiti19" => "ui_font_graffiti19_russian",
        "graffiti22" => "ui_font_graffiti22_russian",
        "letterica16" => "ui_font_letterica16_russian",
        "letterica18" => "ui_font_letterica18_russian",
        "arial_14" => "ui_font_arial_14",
        "medium" => "hud_font_medium",
        _ => return None,
    })
}

fn localized(table: Option<&LocalizationTable>, id: Option<&str>, fallback: &str) -> String {
    id.zip(table)
        .map(|(id, table)| table.translate(id))
        .filter(|text| Some(*text) != id && !text.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

pub(crate) fn node_rect(node: &XmlNode, origin: [f32; 2]) -> Rect {
    [
        origin[0] + node.attr_f32("x", 0.0),
        origin[1] + node.attr_f32("y", 0.0),
        node.attr_f32("width", 0.0),
        node.attr_f32("height", 0.0),
    ]
}

pub(crate) fn valid_rect(rect: Rect) -> bool {
    rect.into_iter().all(f32::is_finite) && rect[2] > 0.0 && rect[3] > 0.0
}

pub(super) fn contains([x, y, w, h]: Rect, (mx, my): (f32, f32)) -> bool {
    (x..x + w).contains(&mx) && (y..y + h).contains(&my)
}

pub(crate) fn draw_text_in(
    renderer: &mut Dx12Renderer,
    font: &UiFontResource,
    text: &str,
    [x, y, w, h]: Rect,
    align: FontAlignment,
    color: [f32; 4],
) {
    let size = font.atlas.line_height.min(h);
    let x = match align {
        FontAlignment::Left => x,
        FontAlignment::Center => x + w * 0.5,
        FontAlignment::Right => x + w,
    };
    font.draw_aligned(
        renderer,
        text,
        [x, y + (h - size) * 0.5],
        size,
        align,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_menu_uses_widget_insets_button_height_and_xml_order() {
        let xml = XmlDocument::parse(
            r#"<w>
                <shniaga_wnd x="300" y="380" height="200">
                    <buttons_region x="12" y="14" width="180" vert_interval="4" top_indent="2" left_ident="3" right_ident="5"/>
                    <shniaga x="7" y="-20">
                        <magnifire x="25" y="18" width="118" height="19"><y_offset>1</y_offset></magnifire>
                    </shniaga>
                </shniaga_wnd>
                <button h="20"/>
                <menu_main_single font="graffiti19" btn_height="99">
                    <btn name="btn_ret" caption="continue"/>
                    <btn name="btn_save" caption="save"/>
                    <btn name="btn_quit" caption="quit"/>
                    <btn name="btn_options" caption="options"/>
                </menu_main_single>
            </w>"#,
        ).unwrap();
        let layout = MainLayout::read(&xml, None, "menu_main_single").unwrap();
        let names = layout
            .buttons
            .iter()
            .map(|(_, label)| label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["Return to game", "Save game", "Exit to Windows", "Settings"]
        );
        assert_eq!(layout.row(0), [317.0, 400.0, 172.0, 20.0]);
        assert_eq!(layout.row(2), [317.0, 448.0, 172.0, 20.0]);
        assert_eq!(layout.selector(2), [332.0, 449.0, 118.0, 19.0]);
        assert_eq!(layout.selector_start(), 378.0);

        let viewport = UiViewport::new(1366.0, 768.0);
        let [x, y, w, h] = viewport.virtual_to_screen_rect(layout.row(2));
        let hit = (x + w * 0.5, y + h * 0.5);
        assert!(contains(
            viewport.virtual_to_screen_rect(layout.row(2)),
            hit
        ));
        assert!(!contains(
            viewport.virtual_to_screen_rect(layout.row(1)),
            hit
        ));
    }
}
