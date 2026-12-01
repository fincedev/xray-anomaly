use crate::ui_inventory::UiFontResource;
use crate::ui_pause::layout::{MenuArt, draw_text_in, node_rect, valid_rect};
use xray_formats::fonts::FontAlignment;
use xray_formats::xml_ui::{UiViewport, XmlNode};

#[derive(Debug, Clone)]
struct DialogButton {
    rect: [f32; 4],
    art: String,
    label: String,
}

#[derive(Debug, Clone)]
pub(crate) struct MessageBox {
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

impl MessageBox {
    pub fn read(
        node: &XmlNode,
        text: impl Fn(&str, &str) -> String,
        message_override: Option<String>,
        fallback_message: &str,
    ) -> Option<Self> {
        let panel = node_rect(node, [0.0; 2]);
        let origin = [panel[0], panel[1]];
        let message_node = node.navigate("message_text", 0)?;
        let message = node_rect(message_node, origin);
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
        let accept = if node.navigate("button_yes", 0).is_some() {
            Some(button("button_yes", "Yes")?)
        } else {
            None
        };
        let cancel = if accept.is_some() {
            button("button_no", "No")?
        } else {
            button("button_ok", "OK")?
        };
        let message_text = message_override.unwrap_or_else(|| {
            let key = message_node
                .navigate("text", 0)
                .map_or("", |text| text.text.trim());
            text(key, fallback_message)
        });
        (valid_rect(panel) && valid_rect(message)).then(|| Self {
            panel,
            panel_art: texture(node).unwrap_or("ui_inGame2_message_box").to_owned(),
            message,
            text: message_text,
            accept,
            cancel,
        })
    }

    pub fn fallback(enabled: bool, text: String) -> Self {
        let [x, y, w, h] = [173.0, 256.0, 677.0, 255.0];
        let button = |offset, label: &str| DialogButton {
            rect: [x + offset, y + 212.0, 127.0, 28.0],
            art: "ui_button_ordinary".to_owned(),
            label: label.to_owned(),
        };
        Self {
            panel: [x, y, w, h],
            panel_art: "ui_inGame2_message_box".to_owned(),
            message: [x + 62.0, y + 28.0, 577.0, 150.0],
            text,
            accept: enabled.then(|| button(209.0, "Yes")),
            cancel: if enabled {
                button(341.0, "No")
            } else {
                button(275.0, "OK")
            },
        }
    }

    pub fn choice_at(&self, vp: UiViewport, mouse: (f32, f32)) -> Option<bool> {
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

    pub fn draw(
        &self,
        art: &mut MenuArt<'_>,
        font: Option<&UiFontResource>,
        hovered: Option<bool>,
        pressed: Option<bool>,
    ) -> u32 {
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
        for (is_accept, button) in self
            .accept
            .iter()
            .map(|button| (true, button))
            .chain(std::iter::once((false, &self.cancel)))
        {
            let rect = art.vp.virtual_to_screen_rect(button.rect);
            let suffix = match (hovered == Some(is_accept), pressed == Some(is_accept)) {
                (true, true) => "t",
                (true, false) => "h",
                _ => "e",
            };
            if !art.draw(
                &format!("{}_{suffix}", button.art),
                button.rect,
                None,
                [1.0; 4],
            ) {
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
