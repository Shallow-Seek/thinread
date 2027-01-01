//! The right-click menu. Its items come from `menu.config` (the user's
//! `menu_user.config` replaces the bundled one); only the items that act on
//! what was clicked (a link, a reference, a highlight) are built in.

use anyhow::{Result, bail};

/// One line of `menu.config`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Command { name: String, label: Option<String> },
    Separator,
    Colors,
    Layouts,
}

/// Read a menu file: one command per line with an optional label, `-` for a
/// separator, `colors` and `layouts` for those rows. `#` starts a comment.
pub fn parse(text: &str) -> Result<Vec<Entry>> {
    let mut entries = vec![];
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, label) = match line.split_once(char::is_whitespace) {
            Some((name, label)) => (name, Some(label.trim().to_string())),
            None => (line, None),
        };
        entries.push(match name {
            "-" => Entry::Separator,
            "colors" => Entry::Colors,
            "layouts" => Entry::Layouts,
            _ if crate::commands::COMMANDS.contains(&name) => Entry::Command {
                name: name.into(),
                label,
            },
            _ => bail!("Line {}: unknown command {name}", index + 1),
        });
    }
    Ok(entries)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Run a reader command, as the command palette does.
    Command(String),
    OpenLink,
    CopyLink,
    JumpReference,
    PreviewReference,
    DeleteHighlight,
    EditHighlightNote,
}
#[derive(Clone, Debug)]
pub struct MenuState {
    pub x: f32,
    pub y: f32,
    pub page: usize,
    pub word: Option<usize>,
    pub link: Option<String>,
    pub reference: Option<(usize, usize)>,
    pub highlight: Option<usize>,
    /// A colour swatch recolours `highlight` instead of adding a new one.
    pub recolor: bool,
    pub active: usize,
}
#[derive(Clone)]
pub enum Item {
    Action {
        action: Action,
        label: String,
        icon: &'static str,
        hint: String,
        enabled: bool,
    },
    Separator,
    Colors,
    Layouts,
}
/// What the reader looks like when the menu opens.
#[derive(Clone, Copy, Debug, Default)]
pub struct Situation {
    /// Some text is selected.
    pub selected: bool,
    /// An image area is selected.
    pub region: bool,
    pub previous: bool,
    pub next: bool,
    pub dark: bool,
}
impl MenuState {
    /// The menu's rows: the built-in items for what was clicked, then
    /// `entries` with what does not apply now left out or greyed. `hint`
    /// gives a command's key.
    pub fn items(
        &self,
        entries: &[Entry],
        situation: Situation,
        hint: impl Fn(&str) -> String,
    ) -> Vec<Item> {
        let mut items = vec![];
        let mut builtin = |action, label: &str, icon| {
            items.push(Item::Action {
                action,
                label: label.into(),
                icon,
                hint: String::new(),
                enabled: true,
            })
        };
        if self.link.is_some() {
            builtin(Action::OpenLink, "Open link", "external-link");
            builtin(Action::CopyLink, "Copy link address", "link");
        }
        if self.reference.is_some() {
            builtin(
                Action::JumpReference,
                "Jump to reference",
                "corner-down-right",
            );
            builtin(Action::PreviewReference, "Preview reference", "panel-left");
        }
        if self.highlight.is_some() {
            builtin(Action::EditHighlightNote, "Edit highlight note", "bookmark");
            builtin(Action::DeleteHighlight, "Remove highlight", "trash-2");
        }
        if !items.is_empty() {
            items.push(Item::Separator);
        }
        for entry in entries {
            match entry {
                Entry::Separator => items.push(Item::Separator),
                Entry::Colors if situation.selected => items.push(Item::Colors),
                Entry::Colors => {}
                Entry::Layouts => items.push(Item::Layouts),
                Entry::Command { name, label } => {
                    let Some(enabled) = availability(name, situation) else {
                        continue;
                    };
                    // A clicked highlight already offers its own note.
                    if self.recolor && NOTE_COMMANDS.contains(&name.as_str()) {
                        continue;
                    }
                    let (default, icon) = look(name, situation);
                    items.push(Item::Action {
                        action: Action::Command(name.clone()),
                        label: label.clone().unwrap_or(default),
                        icon,
                        hint: hint(name),
                        enabled,
                    });
                }
            }
        }
        // Items left out can leave separators side by side or at an end.
        let mut tidy: Vec<Item> = vec![];
        for item in items {
            if matches!(item, Item::Separator)
                && tidy
                    .last()
                    .is_none_or(|last| matches!(last, Item::Separator))
            {
                continue;
            }
            tidy.push(item);
        }
        if matches!(tidy.last(), Some(Item::Separator)) {
            tidy.pop();
        }
        tidy
    }
    pub fn position(&self, viewport: [f32; 2], height: f32) -> [f32; 2] {
        [
            self.x.clamp(4., (viewport[0] - 260. - 4.).max(4.)),
            self.y.clamp(
                4.,
                (viewport[1] - height.min(viewport[1] - 8.) - 4.).max(4.),
            ),
        ]
    }
    pub fn advance(&mut self, items: &[Item], forward: bool) {
        for _ in 0..items.len() {
            self.active = if forward {
                (self.active + 1) % items.len()
            } else {
                (self.active + items.len() - 1) % items.len()
            };
            if matches!(items[self.active], Item::Action { enabled: true, .. }) {
                break;
            }
        }
    }
}

/// The commands that note the selected text.
const NOTE_COMMANDS: [&str; 3] = [
    "add_annot_to_highlight",
    "add_annot_to_selected_highlight",
    "edit_selected_highlight",
];

/// `None` hides a command; otherwise whether it can be clicked now.
fn availability(name: &str, situation: Situation) -> Option<bool> {
    match name {
        "search_selected_text" | "add_highlight_with_current_type" | "add_highlight" => {
            situation.selected.then_some(true)
        }
        _ if NOTE_COMMANDS.contains(&name) => situation.selected.then_some(true),
        "copy" => (situation.selected || situation.region).then_some(true),
        "copy_image" | "export_image" => situation.region.then_some(true),
        "previous_page" => Some(situation.previous),
        "next_page" => Some(situation.next),
        _ => Some(true),
    }
}

/// A command's label when the menu file gives none, and its icon.
fn look(name: &str, situation: Situation) -> (String, &'static str) {
    let (label, icon) = match name {
        "copy" => ("Copy selection", "copy"),
        "search_selected_text" => ("Find selected text", "search"),
        "add_highlight_with_current_type" | "add_highlight" => {
            ("Highlight selection", "highlighter")
        }
        _ if NOTE_COMMANDS.contains(&name) => ("Note on selection…", "bookmark"),
        "ask_ai" => ("Ask AI…", "message-circle"),
        "ask_ai_new" => ("Ask AI in a new chat…", "message-square-plus"),
        "ai_chats" => ("Choose AI chat…", "list-tree"),
        "add_bookmark" if situation.selected => ("Bookmark selection", "bookmark"),
        "add_bookmark" => ("Bookmark this page", "bookmark"),
        "previous_page" => ("Previous page", "chevron-left"),
        "next_page" => ("Next page", "chevron-right"),
        "fit_to_page_width" | "fit_to_page_width_smart" => ("Fit to width", "scan"),
        "fit_to_page" => ("Fit page", "file"),
        "toggle_dark_mode" if situation.dark => ("Light pages", "sun"),
        "toggle_dark_mode" => ("Dark pages", "moon"),
        "reveal_in_file_manager" => ("Reveal in file manager", "folder-open"),
        "copy_file_path" | "copy_image" | "select_rect" => ("", "copy"),
        "export_image" => ("Save selected image…", "copy"),
        "settings" => ("Settings", "settings"),
        "goto_toc" => ("Contents", "list-tree"),
        "search" => ("Search…", "search"),
        _ => ("", "command"),
    };
    let label = if label.is_empty() {
        let mut words = name.replace('_', " ");
        if let Some(first) = words.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        words
    } else {
        label.into()
    };
    (label, icon)
}

/// How a key sequence reads in the menu: `ctrl-c` as Ctrl+C, `g f` as gf.
pub fn key_hint(sequence: &[String]) -> String {
    sequence
        .iter()
        .map(|key| {
            let mut parts: Vec<&str> = key.split('-').collect();
            // A lone "-" key splits into two empty parts.
            if key.ends_with('-') {
                parts.truncate(parts.len().saturating_sub(2));
                parts.push("-");
            }
            let key = parts.pop().unwrap_or_default();
            let key = match key {
                " " => "Space".to_string(),
                _ if key.chars().count() == 1 && !parts.is_empty() => key.to_uppercase(),
                _ if key.chars().count() == 1 => key.to_string(),
                _ => {
                    let mut name = key.to_string();
                    if let Some(first) = name.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    name
                }
            };
            parts
                .iter()
                .map(|modifier| match *modifier {
                    // On macOS Cmd also sends `<C-…>` bindings (config::ctrl_held).
                    "ctrl" if cfg!(target_os = "macos") => "⌘",
                    "ctrl" => "Ctrl+",
                    "alt" => "Alt+",
                    "shift" => "Shift+",
                    _ => "",
                })
                .collect::<String>()
                + &key
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn menu() -> MenuState {
        MenuState {
            x: 900.,
            y: 700.,
            page: 0,
            word: None,
            link: None,
            reference: None,
            highlight: None,
            recolor: false,
            active: 0,
        }
    }
    fn bundled() -> Vec<Entry> {
        parse(include_str!("../assets/menu.config")).unwrap()
    }
    fn commands(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Action {
                    action: Action::Command(name),
                    ..
                } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }
    fn has(items: &[Item], wanted: &Action) -> bool {
        items.iter().any(
            |item| matches!(item, Item::Action { action, enabled: true, .. } if action == wanted),
        )
    }
    #[test]
    fn clamps_to_window_and_skips_disabled_rows() {
        let mut menu = menu();
        assert_eq!(menu.position([1000., 800.], 500.), [736., 296.]);
        let situation = Situation {
            next: true,
            ..Situation::default()
        };
        let items = menu.items(&bundled(), situation, |_| String::new());
        menu.advance(&items, true);
        assert!(matches!(
            items[menu.active],
            Item::Action { enabled: true, .. }
        ));
        assert!(!items.iter().any(|item| matches!(item, Item::Colors)));
    }
    #[test]
    fn link_reference_and_selection_actions_are_contextual() {
        let mut menu = menu();
        menu.link = Some("https://example.test".into());
        menu.reference = Some((2, 4));
        let situation = Situation {
            selected: true,
            previous: true,
            next: true,
            dark: true,
            region: false,
        };
        let items = menu.items(&bundled(), situation, |_| String::new());
        assert!(has(&items, &Action::OpenLink));
        assert!(has(&items, &Action::JumpReference));
        for wanted in [
            "copy",
            "search_selected_text",
            "ask_ai",
            "ai_chats",
            "reveal_in_file_manager",
            "copy_file_path",
        ] {
            assert!(has(&items, &Action::Command(wanted.into())), "{wanted}");
        }
        assert!(items.iter().any(|item| matches!(item, Item::Colors)));

        let plain = super::MenuState {
            link: None,
            reference: None,
            ..menu
        };
        let items = plain.items(&bundled(), Situation::default(), |_| String::new());
        let names = commands(&items);
        assert!(!names.contains(&"search_selected_text".into()));
        assert!(!names.contains(&"add_highlight_with_current_type".into()));
        assert!(!names.contains(&"add_annot_to_highlight".into()));
        assert!(!names.contains(&"copy".into()));
        assert!(!names.contains(&"copy_image".into()));
        assert!(names.contains(&"select_rect".into()));
        assert!(!has(&items, &Action::OpenLink));
    }
    #[test]
    fn a_selection_can_be_noted_but_a_clicked_highlight_offers_its_own_note() {
        let situation = Situation {
            selected: true,
            ..Situation::default()
        };
        let note = Action::Command("add_annot_to_highlight".into());
        let mut menu = menu();
        let items = menu.items(&bundled(), situation, |_| String::new());
        assert!(has(&items, &note));
        menu.highlight = Some(0);
        menu.recolor = true;
        let items = menu.items(&bundled(), situation, |_| String::new());
        assert!(!has(&items, &note));
        assert!(has(&items, &Action::EditHighlightNote));
    }
    #[test]
    fn user_menu_sets_order_labels_and_drops_stray_separators() {
        let entries = parse(
            "# mine\n-\nsearch_selected_text\n-\n-\ncopy_file_path  Copy path\ntoggle_dark_mode\n-\n",
        )
        .unwrap();
        let items = menu().items(&entries, Situation::default(), |name| {
            if name == "copy_file_path" {
                "yp".into()
            } else {
                String::new()
            }
        });
        assert_eq!(items.len(), 2);
        let Item::Action { label, hint, .. } = &items[0] else {
            panic!("expected an action");
        };
        assert_eq!((label.as_str(), hint.as_str()), ("Copy path", "yp"));
        let Item::Action { label, icon, .. } = &items[1] else {
            panic!("expected an action");
        };
        assert_eq!((label.as_str(), *icon), ("Dark pages", "moon"));
        assert!(parse("no_such_command").is_err());
    }
    #[test]
    fn key_hints_read_like_keys() {
        let hint =
            |keys: &[&str]| key_hint(&keys.iter().map(|k| k.to_string()).collect::<Vec<_>>());
        let ctrl = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        assert_eq!(hint(&["ctrl-c"]), format!("{ctrl}C"));
        assert_eq!(hint(&["ctrl-,"]), format!("{ctrl},"));
        assert_eq!(hint(&["f8"]), "F8");
        assert_eq!(hint(&["g", "f"]), "gf");
        assert_eq!(hint(&["-"]), "-");
        assert_eq!(hint(&["ctrl--"]), format!("{ctrl}-"));
        assert_eq!(hint(&[" "]), "Space");
    }
}
