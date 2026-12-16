//! The interface palette and font. The font is the bundled Noto Sans
//! (`assets/fonts/ReaderSans-*.ttf`, loaded at startup), so the interface
//! looks the same everywhere; characters it lacks come from fontconfig's
//! fallback in GPUI's text system.
use gpui::{AssetSource, SharedString};

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    pub background: u32,
    pub panel: u32,
    pub surface: u32,
    pub foreground: u32,
    pub muted: u32,
    pub accent: u32,
    pub selection: u32,
    pub border: u32,
    pub font: String,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            background: 0x1a1b26,
            panel: 0x1a1b26,
            surface: 0x24283b,
            foreground: 0xa9b1d6,
            muted: 0x737aa2,
            accent: 0x7aa2f7,
            selection: 0x292e42,
            border: 0x292e42,
            font: "Noto Sans".into(),
        }
    }
}
impl Appearance {
    pub fn load() -> Self {
        Self::default()
    }
}

pub struct Icons;
impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let bytes: Option<&'static [u8]> = match path {
            "icons/logo.png" => Some(include_bytes!("../assets/icons/logo.png")),
            "icons/logo.svg" => Some(include_bytes!("../assets/icons/logo.svg")),
            "icons/bookmark.svg" => Some(include_bytes!("../assets/icons/bookmark.svg")),
            "icons/check.svg" => Some(include_bytes!("../assets/icons/check.svg")),
            "icons/message-circle.svg" => {
                Some(include_bytes!("../assets/icons/message-circle.svg"))
            }
            "icons/message-square-plus.svg" => {
                Some(include_bytes!("../assets/icons/message-square-plus.svg"))
            }
            "icons/chevron-left.svg" => Some(include_bytes!("../assets/icons/chevron-left.svg")),
            "icons/chevron-right.svg" => Some(include_bytes!("../assets/icons/chevron-right.svg")),
            "icons/command.svg" => Some(include_bytes!("../assets/icons/command.svg")),
            "icons/external-link.svg" => Some(include_bytes!("../assets/icons/external-link.svg")),
            "icons/folder-open.svg" => Some(include_bytes!("../assets/icons/folder-open.svg")),
            "icons/keyboard.svg" => Some(include_bytes!("../assets/icons/keyboard.svg")),
            "icons/minus.svg" => Some(include_bytes!("../assets/icons/minus.svg")),
            "icons/moon.svg" => Some(include_bytes!("../assets/icons/moon.svg")),
            "icons/panel-left.svg" => Some(include_bytes!("../assets/icons/panel-left.svg")),
            "icons/plus.svg" => Some(include_bytes!("../assets/icons/plus.svg")),
            "icons/refresh-cw.svg" => Some(include_bytes!("../assets/icons/refresh-cw.svg")),
            "icons/rotate-ccw.svg" => Some(include_bytes!("../assets/icons/rotate-ccw.svg")),
            "icons/scan.svg" => Some(include_bytes!("../assets/icons/scan.svg")),
            "icons/chevron-down.svg" => Some(include_bytes!("../assets/icons/chevron-down.svg")),
            "icons/case-sensitive.svg" => {
                Some(include_bytes!("../assets/icons/case-sensitive.svg"))
            }
            "icons/whole-word.svg" => Some(include_bytes!("../assets/icons/whole-word.svg")),
            "icons/regex.svg" => Some(include_bytes!("../assets/icons/regex.svg")),
            "icons/book-open.svg" => Some(include_bytes!("../assets/icons/book-open.svg")),
            "icons/chevrons-up.svg" => Some(include_bytes!("../assets/icons/chevrons-up.svg")),
            "icons/chevrons-down.svg" => Some(include_bytes!("../assets/icons/chevrons-down.svg")),
            "icons/list-tree.svg" => Some(include_bytes!("../assets/icons/list-tree.svg")),
            "icons/info.svg" => Some(include_bytes!("../assets/icons/info.svg")),
            "icons/search.svg" => Some(include_bytes!("../assets/icons/search.svg")),
            "icons/settings.svg" => Some(include_bytes!("../assets/icons/settings.svg")),
            "icons/sun.svg" => Some(include_bytes!("../assets/icons/sun.svg")),
            "icons/x.svg" => Some(include_bytes!("../assets/icons/x.svg")),
            "icons/file.svg" => Some(include_bytes!("../assets/icons/file.svg")),
            "icons/columns-2.svg" => Some(include_bytes!("../assets/icons/columns-2.svg")),
            "icons/gallery-horizontal.svg" => {
                Some(include_bytes!("../assets/icons/gallery-horizontal.svg"))
            }
            "icons/gallery-vertical.svg" => {
                Some(include_bytes!("../assets/icons/gallery-vertical.svg"))
            }
            "icons/copy.svg" => Some(include_bytes!("../assets/icons/copy.svg")),
            "icons/highlighter.svg" => Some(include_bytes!("../assets/icons/highlighter.svg")),
            "icons/link.svg" => Some(include_bytes!("../assets/icons/link.svg")),
            "icons/corner-down-right.svg" => {
                Some(include_bytes!("../assets/icons/corner-down-right.svg"))
            }
            "icons/trash-2.svg" => Some(include_bytes!("../assets/icons/trash-2.svg")),
            _ => None,
        };
        Ok(bytes.map(std::borrow::Cow::Borrowed))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}
