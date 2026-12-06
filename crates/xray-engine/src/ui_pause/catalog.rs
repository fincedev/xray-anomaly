use xray_formats::vfs_bridge::load_xml_from_vfs;
use xray_vfs::VirtualFileSystem;

use super::settings::{Control, EXTRA_CONTROLS};

pub(super) const OPTION_SCRIPT: &str = "scripts/ui_options.script";

#[derive(Default)]
pub(super) struct Catalog {
    pub groups: Vec<Group>,
    pub rows: Vec<Row>,
}

pub(super) struct Group {
    pub id: String,
    pub parent: Option<usize>,
    pub header: Option<(String, String)>,
    pub rows: Vec<Control>,
}

pub(super) struct Row {
    pub label: String,
    pub fallback: String,
    pub kind: RowKind,
}

pub(super) enum RowKind {
    Line,
    Heading,
    Unavailable,
}

impl Catalog {
    pub fn load(vfs: &VirtualFileSystem) -> Option<Self> {
        let script = vfs.read_to_string_lossy(OPTION_SCRIPT).ok()?;
        let mut catalog = Self::parse(&script)?;
        if let Some(radio) = catalog.find("sound/radio") {
            let playlists = vfs
                .read_to_string_lossy("configs/plugins/radio_zone_fm.ltx")
                .ok();
            let count = playlists
                .as_deref()
                .and_then(|text| {
                    text.lines().find_map(|line| {
                        let (key, value) = line.split(';').next()?.split_once('=')?;
                        (key.trim() == "number_of_playlists")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                })
                .unwrap_or(2)
                .min(128);
            for number in 1..=count {
                catalog.add_row(
                    radio,
                    Row {
                        label: format!("ui_mm_sound_radio_playlist_name_{number}"),
                        fallback: format!("Playlist name {number}"),
                        kind: RowKind::Unavailable,
                    },
                );
            }
        }
        if let Some(keys) = catalog.find("control/keybind")
            && let Ok(doc) = load_xml_from_vfs(vfs, "configs/ui/ui_keybinding.xml")
            && let Some(root) = doc.root()
        {
            for group in root.children.iter().filter(|node| node.name == "group") {
                if let Some(name) = group.attr("name") {
                    catalog.add_row(
                        keys,
                        Row {
                            label: name.to_owned(),
                            fallback: title(name),
                            kind: RowKind::Heading,
                        },
                    );
                }
                for command in group.children.iter().filter(|node| node.name == "command") {
                    if let (Some(label), Some(action)) = (command.attr("id"), command.attr("exe")) {
                        catalog.add_row(
                            keys,
                            Row {
                                label: label.to_owned(),
                                fallback: title(action),
                                kind: RowKind::Unavailable,
                            },
                        );
                    }
                }
            }
        }
        Some(catalog)
    }

    fn parse(script: &str) -> Option<Self> {
        let tokens = tokenize(script)?;
        // The script declares an empty table first, then assigns the menu inside init_opt_base.
        let source = tokens
            .windows(4)
            .position(|tokens| tokens == ["options", "=", "{", "{"])?;
        let mut remaining = &tokens[source + 2..];
        let options = table(&mut remaining, 0)?;
        let mut catalog = Self::default();
        for group in options.entries() {
            catalog.add_group(None, "", group);
        }

        // init_opt_coder reuses the stalker faction options for each additional faction.
        if let (Some(warfare), Some(stalker)) = (
            catalog.find("alife/warfare"),
            catalog.find("alife/warfare/stalker"),
        ) {
            for candidate in remaining.iter().enumerate().filter_map(|(index, token)| {
                (*token == "{"
                    && remaining.get(index + 1) == Some(&"id")
                    && remaining.get(index.wrapping_sub(1)) == Some(&"="))
                .then_some(index)
            }) {
                let Some(faction) = table(&mut &remaining[candidate..], 0) else {
                    continue;
                };
                if faction.field("id_gr").and_then(Value::atom) == Some("warfare_faction")
                    && faction.field("gr").and_then(Value::atom) == Some("t")
                    && let Some(id) = faction.field("id").and_then(Value::atom)
                {
                    let template = &catalog.groups[stalker];
                    catalog.groups.push(Group {
                        id: id.to_owned(),
                        parent: Some(warfare),
                        header: template.header.clone(),
                        rows: template.rows.clone(),
                    });
                }
            }
        }
        if catalog.groups.is_empty() {
            return None;
        }
        catalog.groups.push(Group {
            id: "extras".to_owned(),
            parent: None,
            header: None,
            rows: EXTRA_CONTROLS.to_vec(),
        });
        Some(catalog)
    }

    pub fn children(&self, parent: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        self.groups
            .iter()
            .enumerate()
            .filter_map(move |(index, group)| (group.parent == parent).then_some(index))
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        let mut parent = None;
        for part in path.split('/') {
            parent = Some(
                self.children(parent)
                    .find(|&index| self.groups[index].id == part)?,
            );
        }
        parent
    }

    fn add_group(&mut self, parent: Option<usize>, parent_path: &str, source: &Value<'_>) {
        let Some(id) = source.field("id").and_then(Value::atom) else {
            return;
        };
        let Some(children) = source.field("gr") else {
            return;
        };
        let path = if parent_path.is_empty() {
            id.to_owned()
        } else {
            format!("{parent_path}/{id}")
        };
        let index = self.groups.len();
        self.groups.push(Group {
            id: id.to_owned(),
            parent,
            header: None,
            rows: Vec::new(),
        });
        if source.field("presets").is_some()
            && source.field("sh").and_then(Value::atom) == Some("true")
        {
            self.add_row(
                index,
                Row {
                    label: "ui_mm_video_basic_preset".to_owned(),
                    fallback: "Preset".to_owned(),
                    kind: RowKind::Unavailable,
                },
            );
        }
        for child in children.entries() {
            if child.field("gr").is_some() {
                self.add_group(Some(index), &path, child);
                continue;
            }
            let Some(kind) = child.field("type").and_then(Value::atom) else {
                continue;
            };
            let Some(key) = child.field("id").and_then(Value::atom) else {
                continue;
            };
            let caption = child.field("text").and_then(Value::atom);
            if kind == "slide"
                && self.groups[index].header.is_none()
                && let Some(text) = caption
            {
                let link = child
                    .field("link")
                    .and_then(Value::atom)
                    .unwrap_or_default();
                self.groups[index].header = Some((link.to_owned(), text.to_owned()));
                continue;
            }
            if let Some(control) = stock_control(&path, key) {
                self.groups[index].rows.push(control);
                continue;
            }
            let kind = match kind {
                "line" => RowKind::Line,
                "title" | "slide" => RowKind::Heading,
                "check" | "track" | "list" | "button" | "input" | "radio_h" | "radio_v"
                | "btn_all" => RowKind::Unavailable,
                _ => continue,
            };
            let caption = caption.map(str::to_owned).unwrap_or_else(|| {
                let label_path = if path == "alife/warfare/stalker" {
                    "alife/warfare/faction"
                } else {
                    &path
                };
                format!("ui_mm_{}_{key}", label_path.replace('/', "_"))
            });
            self.add_row(
                index,
                Row {
                    label: caption,
                    fallback: title(key),
                    kind,
                },
            );
        }
        if path == "video/basic" && !self.groups[index].rows.contains(&Control::Monitor) {
            let position = self.groups[index]
                .rows
                .iter()
                .position(|control| *control == Control::Resolution)
                .unwrap_or(0);
            self.groups[index].rows.insert(position, Control::Monitor);
        }
    }

    fn add_row(&mut self, group: usize, row: Row) {
        self.groups[group]
            .rows
            .push(Control::CatalogRow(self.rows.len()));
        self.rows.push(row);
    }
}

fn stock_control(page: &str, id: &str) -> Option<Control> {
    use Control::*;
    Some(match (page, id) {
        ("video/basic", "renderer") => Renderer,
        ("video/basic", "monitor") => Monitor,
        ("video/basic", "resolution") => Resolution,
        ("video/basic", "fov") => Fov,
        ("video/basic", "hud_fov") => HudFov,
        ("video/basic", "screen_mode") => ScreenMode,
        ("video/advanced", "v_sync") => Vsync,
        ("video/advanced", "framelimit") => FrameLimit,
        ("video/advanced", "texture_lod") => TextureLod,
        ("video/advanced", "optimize_static_geom") => OptimizeStatic,
        ("video/advanced", "optimize_dynamic_geom") => OptimizeDynamic,
        ("video/advanced", "optimize_shadow_geom") => OptimizeShadows,
        ("video/advanced", "vis_distance") => Visibility,
        ("video/advanced", "geometry_lod") => Geometry,
        ("video/advanced", "detail_radius") => GrassDistance,
        ("video/advanced", "detail_density") => GrassDensity,
        ("video/advanced", "detail_height") => GrassHeight,
        ("video/advanced", "sun") => Sunlight,
        ("video/advanced", "sunshafts_mode") => SunShafts,
        ("video/hud", "show_crosshair") => Crosshair,
        ("video/hud", "show_hud") => DrawHud,
        ("video/hud", "show_wpn") => DrawWeapon,
        ("video/hud", "head_bob_factor") => HeadBob,
        ("sound/general", "master_volume") => Volume,
        ("sound/environment", "ambient_volume") => AmbientVolume,
        ("sound/environment", "wind_sound") => WindSound,
        ("control/general", "mouse_sens") => MouseSensitivity,
        ("control/general", "mouse_sens_aim") => AimSensitivity,
        ("control/general", "mouse_invert") => InvertMouse,
        _ => return None,
    })
}

pub(super) fn title(id: &str) -> String {
    let label = id.replace('_', " ");
    let mut chars = label.chars();
    chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(chars)
        .collect()
}

// Read the table literals without executing the game's Lua. Dynamic expressions are
// kept opaque so a Lua callback can never run while opening the options menu.
enum Value<'a> {
    Atom(&'a str),
    Table(Vec<(Option<&'a str>, Value<'a>)>),
}

impl<'a> Value<'a> {
    fn field(&self, name: &str) -> Option<&Self> {
        let Self::Table(fields) = self else {
            return None;
        };
        fields
            .iter()
            .rev()
            .find_map(|(key, value)| (*key == Some(name)).then_some(value))
    }

    fn entries(&self) -> impl Iterator<Item = &Self> {
        let fields = match self {
            Self::Table(fields) => fields.as_slice(),
            _ => &[],
        };
        fields
            .iter()
            .filter_map(|(key, value)| key.is_none().then_some(value))
    }

    fn atom(&self) -> Option<&'a str> {
        match self {
            Self::Atom(atom) => Some(atom.trim_matches(['"', '\''])),
            _ => None,
        }
    }
}

fn table<'a>(tokens: &mut &[&'a str], depth: usize) -> Option<Value<'a>> {
    if depth >= 32 || tokens.first() != Some(&"{") {
        return None;
    }
    *tokens = &tokens[1..];
    let mut fields = Vec::new();
    loop {
        let first = *tokens.first()?;
        if first == "}" {
            *tokens = &tokens[1..];
            return Some(Value::Table(fields));
        }
        if matches!(first, "," | ";") {
            *tokens = &tokens[1..];
            continue;
        }
        let key = (tokens.get(1) == Some(&"=")).then_some(first);
        if key.is_some() {
            *tokens = &tokens[2..];
        }
        let value = if tokens.first() == Some(&"{") {
            table(tokens, depth + 1)?
        } else {
            let first = *tokens.first()?;
            let mut delimiters = 0_usize;
            let mut size = 0;
            for &token in tokens.iter() {
                if delimiters == 0 && matches!(token, "," | ";" | "}") {
                    break;
                }
                match token {
                    "(" | "[" | "{" => delimiters += 1,
                    ")" | "]" | "}" => delimiters = delimiters.checked_sub(1)?,
                    _ => {}
                }
                size += 1;
            }
            if size == 0 {
                return None;
            }
            *tokens = &tokens[size..];
            Value::Atom(if size == 1 { first } else { "" })
        };
        fields.push((key, value));
    }
}

fn tokenize(mut source: &str) -> Option<Vec<&str>> {
    let punctuation = |c| matches!(c, '{' | '}' | '(' | ')' | '[' | ']' | ',' | '=' | ';');
    let mut tokens = Vec::new();
    while let Some(first) = source.trim_start().chars().next() {
        source = source.trim_start();
        if let Some(comment) = source.strip_prefix("--[[") {
            source = comment.split_once("]]")?.1;
            continue;
        }
        if source.starts_with("--") {
            source = source.split_once('\n').map_or("", |(_, rest)| rest);
            continue;
        }
        let length = if matches!(first, '\'' | '"') {
            let mut escaped = false;
            source.char_indices().skip(1).find_map(|(index, c)| {
                let end = !escaped && c == first;
                escaped = !escaped && c == '\\';
                end.then_some(index + 1)
            })?
        } else if punctuation(first) {
            1
        } else {
            source
                .char_indices()
                .skip(1)
                .find_map(|(index, c)| {
                    (c.is_whitespace() || punctuation(c) || source[index..].starts_with("--"))
                        .then_some(index)
                })
                .unwrap_or(source.len())
        };
        let (token, rest) = source.split_at(length);
        tokens.push(token);
        source = rest;
    }
    Some(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_comments_and_preserves_nested_options_and_function_values() {
        let catalog = Catalog::parse(r#"
            options = {}
            --[[ options = {{id='hidden', gr={}}} ]]
            function init_opt_base()
                options = {
                    { id="video", gr={
                        { id="advanced", sh=true, gr={
                            {id="banner", type="slide", link="art", text="headline"},
                            -- {id="removed", type="check"},
                            {id="framelimit", type="track", max=500},
                            {id="quality", type="list", def= pick(1, 2), content={{"q", "{quoted}"}}},
                        }},
                    }},
                    {id="alife", gr={{id="warfare", gr={{id="stalker", gr={{id="cap", type="track"}}}}}}},
                }
            end
            function init_opt_coder()
                options[2].gr[1].gr[2] = { id="bandit", sh=true, id_gr="warfare_faction", gr=t }
            end
        "#).unwrap();
        let advanced = &catalog.groups[catalog.find("video/advanced").unwrap()];
        assert_eq!(advanced.header.as_ref().unwrap().1, "headline");
        assert!(advanced.rows == [Control::FrameLimit, Control::CatalogRow(0)]);
        let bandit = catalog.find("alife/warfare/bandit").unwrap();
        assert_eq!(catalog.groups[bandit].rows.len(), 1);
        assert!(catalog.find("hidden").is_none());
    }

    #[test]
    #[ignore = "requires a local stock Anomaly installation in XRAY_SETTINGS_STOCK_ROOT"]
    fn stock_catalog_covers_visual_pages_keybindings_radio_and_warfare() {
        let root = std::env::var_os("XRAY_SETTINGS_STOCK_ROOT").expect("stock install path");
        let vfs = VirtualFileSystem::mount_game_root(root).unwrap();
        let catalog = Catalog::load(&vfs).expect("stock options catalogue");
        for page in [
            "video/basic",
            "video/advanced",
            "video/hud",
            "video/player",
            "video/weather",
            "video/night",
            "sound/general",
            "sound/radio",
            "alife/warfare/monolith",
            "control/keybind",
            "gameplay/disguise",
            "other",
            "extras",
        ] {
            let group = &catalog.groups[catalog
                .find(page)
                .unwrap_or_else(|| panic!("Missing {page}"))];
            assert!(!group.rows.is_empty(), "Empty {page}");
        }
        let count: usize = catalog.groups.iter().map(|group| group.rows.len()).sum();
        let unavailable: usize = catalog.groups.iter().flat_map(|group| &group.rows).filter(|control| {
            matches!(control, Control::CatalogRow(id) if matches!(catalog.rows[*id].kind, RowKind::Unavailable))
        }).count();
        println!(
            "{} groups, {count} rows, {unavailable} unavailable controls",
            catalog.groups.len()
        );
        assert!(count > 500);

        // Exercise navigation and row bounds against the original widescreen XML.
        use super::super::{MainAction, PauseMenu};
        use crate::input::EngineInput;

        let mut menu = PauseMenu::default();
        menu.open_title();
        menu.sync_layouts(Some(&vfs), [1024, 576], true, "eng");
        let settings = (0..menu.row_count())
            .find(|&row| menu.main_button(row).0 == MainAction::Options)
            .unwrap();
        menu.activate(settings);
        menu.sync_layouts(Some(&vfs), [1024, 576], true, "eng");

        let advanced = catalog.find("video/advanced").unwrap();
        let tab = menu.settings_controls().position(|control| {
            matches!(control, Control::Group { id, .. } if id == advanced)
        }).unwrap();
        menu.activate(tab);
        assert_eq!(menu.active_group().unwrap().id, "advanced");
        let (first, total) = menu.settings_lists();
        assert!(total > menu.settings_row_space());
        let last = first + total - 1;
        assert_eq!(menu.button_rect(last, [1024, 576]), [0.0; 4]);
        let mut input = EngineInput::new();
        input.on_mouse_wheel(-1.0);
        menu.handle_input(&input, 1024, 576, true);
        assert!(menu.settings_offset > 0);
        menu.focus(last);
        assert!(menu.button_rect(last, [1024, 576])[3] > 0.0);
    }
}
