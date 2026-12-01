use super::TravelPrompt;
use crate::ui_inventory::UiFontResource;
use crate::ui_pause::layout::{MenuArt, draw_text_in, node_rect, valid_rect};
use xray_formats::fonts::FontAlignment;
use xray_formats::vfs_bridge::{
    load_localization_table_from_vfs, load_ui_xml_for_viewport_from_vfs,
};
use xray_formats::xml_ui::{UiViewport, XmlNode};
use xray_vfs::VirtualFileSystem;

#[derive(Debug, Clone)]
struct DialogButton {
    rect: [f32; 4],
    art: String,
    label: String,
}

#[derive(Debug, Clone)]
pub(super) struct TravelDialog {
    pub size: [u32; 2],
    panel: [f32; 4],
    panel_art: String,
    message: [f32; 4],
    text: String,
    accept: Option<DialogButton>,
    cancel: DialogButton,
}

fn texture(node: &XmlNode) -> Option<&str> {
    Some(node.navigate("texture", 0)?.text.trim())
}

impl TravelDialog {
    pub fn load(
        vfs: Option<&VirtualFileSystem>,
        prompt: &TravelPrompt,
        size: [u32; 2],
        language: &str,
    ) -> Option<Self> {
        let vfs = vfs?;
        let vp = UiViewport::new(size[0] as f32, size[1] as f32);
        let xml = load_ui_xml_for_viewport_from_vfs(vfs, "message_box.xml", &vp).ok()?;
        let table = load_localization_table_from_vfs(vfs, language).ok();
        let text = |key: &str, fallback: &str| {
            table
                .as_ref()
                .map(|table| table.translate(key))
                .filter(|value| *value != key && !value.is_empty())
                .unwrap_or(fallback)
                .to_owned()
        };
        let name = match (prompt.invitation.enabled, prompt.invitation.scripted) {
            (false, _) => "message_box_change_level_disabled",
            (true, true) => "message_box_yes_no",
            (true, false) => "message_box_change_level",
        };
        let node = xml.navigate(name, 0)?;
        let panel = node_rect(node, [0.0; 2]);
        let origin = [panel[0], panel[1]];
        let message = node_rect(node.navigate("message_text", 0)?, origin);
        let button = |node_name: &str, fallback: &str| {
            let widget = node.navigate(node_name, 0)?;
            let rect = node_rect(widget, origin);
            let key = widget.navigate("text", 0)?.text.trim();
            valid_rect(rect).then(|| DialogButton {
                rect,
                art: texture(widget).unwrap_or("ui_button_ordinary").to_owned(),
                label: text(key, fallback),
            })
        };
        let accept = if prompt.invitation.enabled {
            Some(button("button_yes", "Yes")?)
        } else {
            None
        };
        let cancel = if prompt.invitation.enabled {
            button("button_no", "No")?
        } else {
            button("button_ok", "OK")?
        };
        let message_text = if prompt.invitation.scripted && prompt.invitation.enabled {
            let target = text(
                &prompt.invitation.hint,
                &format!("to {}", prompt.target_title),
            );
            text("st_level_changer_descr", "Move %s?").replace("%s", &target)
        } else {
            let fallback = if prompt.invitation.enabled {
                "Move to the next area?"
            } else {
                "This route is closed."
            };
            text(&prompt.invitation.hint, fallback)
        };
        (valid_rect(panel) && valid_rect(message)).then(|| Self {
            size,
            panel,
            panel_art: texture(node).unwrap_or("ui_inGame2_message_box").to_owned(),
            message,
            text: message_text,
            accept,
            cancel,
        })
    }

    pub fn fallback(prompt: &TravelPrompt, size: [u32; 2]) -> Self {
        let [x, y, w, h] = [173.0, 256.0, 677.0, 255.0];
        let enabled = prompt.invitation.enabled;
        let button = |offset, label: &str| DialogButton {
            rect: [x + offset, y + 212.0, 127.0, 28.0],
            art: "ui_button_ordinary".to_owned(),
            label: label.to_owned(),
        };
        Self {
            size,
            panel: [x, y, w, h],
            panel_art: "ui_inGame2_message_box".to_owned(),
            message: [x + 62.0, y + 28.0, 577.0, 150.0],
            text: if enabled {
                format!("Move to {}?", prompt.target_title)
            } else {
                "This route is closed.".to_owned()
            },
            accept: enabled.then(|| button(209.0, "Yes")),
            cancel: if enabled {
                button(341.0, "No")
            } else {
                button(275.0, "OK")
            },
        }
    }

    pub fn choice_at(&self, mouse: (f32, f32)) -> Option<bool> {
        let vp = UiViewport::new(self.size[0] as f32, self.size[1] as f32);
        let contains = |button: &DialogButton| {
            let [x, y, width, height] = vp.virtual_to_screen_rect(button.rect);
            (x..x + width).contains(&mouse.0) && (y..y + height).contains(&mouse.1)
        };
        if self.accept.as_ref().is_some_and(contains) {
            Some(true)
        } else if contains(&self.cancel) {
            Some(false)
        } else {
            None
        }
    }

    pub fn draw(&self, art: &mut MenuArt<'_>, font: Option<&UiFontResource>) -> u32 {
        if !art.draw(&self.panel_art, self.panel, None, [1.0; 4]) {
            art.renderer.ui_fill_rect(
                art.vp.virtual_to_screen_rect(self.panel),
                [0.10, 0.12, 0.13, 0.96],
            );
        }
        if let Some(font) = font {
            let rect = art.vp.virtual_to_screen_rect(self.message);
            draw_text_in(
                art.renderer,
                font,
                &self.text,
                rect,
                FontAlignment::Center,
                [0.94, 0.94, 0.94, 1.0],
            );
        }
        let mut drawn = 1;
        for button in self.accept.iter().chain(std::iter::once(&self.cancel)) {
            let rect = art.vp.virtual_to_screen_rect(button.rect);
            if !art.draw(&format!("{}_e", button.art), button.rect, None, [1.0; 4]) {
                art.renderer.ui_fill_rect(rect, [0.22, 0.23, 0.22, 0.96]);
            }
            if let Some(font) = font {
                draw_text_in(
                    art.renderer,
                    font,
                    &button.label,
                    rect,
                    FontAlignment::Center,
                    [1.0; 4],
                );
            }
            drawn += 1;
        }
        drawn
    }
}
