use gpui::{prelude::*, *};
use omapdf::{
    appearance::Appearance,
    context_menu::{Action as MenuAction, Item as MenuItem, MenuState},
    document_theme::DocumentTheme,
    layout::{LayoutMode, PageLayout},
    raster::{self, Rasterizer},
    scroll::ScrollMotion,
    settings::{COLORS, Kind, SETTINGS},
    text::TextBuffer,
    transition::Transition,
};
use omapdf::{
    config::{Binding, Config, ctrl_held, keys},
    document::Document,
    state::{Bookmark, History, Library, Location, Portal},
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, PartialEq)]
enum Prompt {
    Command,
    Search,
    Page,
    Open,
    Bookmark,
    SetMark,
    JumpMark,
    Highlight,
    Filter,
    Preference,
    EmbedAnnotations,
    HighlightNote,
    ImportLibrary,
    ExportLibrary,
    Password,
    ExportImage,
    Ask,
    AskNew,
}
/// What a saved note is attached to.
enum NoteTarget {
    Highlight(omapdf::state::AnnotationMeta),
    /// Selected text, highlighted only once its note is saved.
    Selection(Vec<omapdf::selection::Fragment>),
}
/// What to do with the selected text once it is loaded.
enum SelectionUse {
    Copy,
    Highlight(char),
    Note(Option<String>),
}
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Recent,
    Bookmarks,
    Highlights,
    Search,
    Toc,
    Help,
    Commands,
    Settings,
    ImportReport,
    AiChats,
}

struct PageJump {
    timeout: Option<Task<()>>,
    image: Arc<RenderImage>,
    bounds: Bounds<Pixels>,
    fade: Transition,
    created: std::time::Instant,
}

/// What an `ask_ai` question is about, taken when the prompt opens so that
/// typing the question cannot change it.
#[derive(Clone)]
enum AskSubject {
    Text(omapdf::selection::Span),
    Area(omapdf::region::Region),
    Page(usize),
}

#[derive(Clone)]
struct AskDraft {
    document: String,
    subject: AskSubject,
    new_chat: bool,
}

/// A prompt's text as drawn: `prefix`, then the text. The cursor is painted
/// over it, so it takes no room between letters.
struct InputLayout {
    layout: TextLayout,
    prefix: usize,
}

/// How a chat is listed by `ai_chats`: an arrow marks the book's current
/// chat, a dot other chats that had questions about this book.
fn ai_chat_label(chat: &omapdf::ask::Chat) -> String {
    let mark = if chat.current {
        "→"
    } else if chat.book {
        "·"
    } else {
        " "
    };
    format!("{mark} {} · {}", chat.ago, chat.title)
}

/// A highlight's row in the Highlights list: the pages and highlighted text
/// on the first line, then the note, if any, with its own line breaks.
fn highlight_label(pages: &str, text: &str, note: Option<&str>) -> String {
    let mut label = format!("{pages} · {}", text.replace('\n', " "));
    if let Some(note) = note.map(str::trim).filter(|note| !note.is_empty()) {
        label.push('\n');
        label.push_str(note);
    }
    label
}

/// Whether the filter's characters all appear in `value`, in order.
fn filter_matches(value: &str, filter: &str) -> bool {
    let mut chars = value.chars().flat_map(char::to_lowercase);
    filter
        .chars()
        .flat_map(char::to_lowercase)
        .all(|term| chars.any(|ch| ch == term))
}

#[derive(Clone, Default)]
enum RegionAction {
    #[default]
    Select,
    Copy,
    Export(PathBuf),
}

struct UnlockRequest {
    path: PathBuf,
    page: Option<usize>,
    restore: Option<Location>,
    record: bool,
}

fn menu_keystroke(
    original: &Keystroke,
    popup: bool,
    prompt: Option<Prompt>,
    panel: Option<Panel>,
) -> Keystroke {
    let mut key = original.clone();
    if original.modifiers.alt || original.modifiers.platform {
        return key;
    }
    let list = original.modifiers.control
        && matches!(
            prompt,
            Some(Prompt::Command | Prompt::Filter | Prompt::Search)
        );
    let outline = list && prompt == Some(Prompt::Filter) && panel == Some(Panel::Toc);
    key.key = match original.key.as_str() {
        "j" if popup || list => "down",
        "k" if popup || list => "up",
        "h" if outline && !popup => "left",
        "l" if outline && !popup => "right",
        _ => return key,
    }
    .into();
    key.modifiers.control = false;
    key.key_char = None;
    key
}

pub struct Reader {
    focus: FocusHandle,
    window: AnyWindowHandle,
    pub(crate) config: Config,
    appearance: Appearance,
    prepared: Option<PreparedOpen>,
    editing_setting: Option<String>,
    /// What the note prompt is for, with its document's id.
    note_target: Option<(String, NoteTarget)>,
    settings_message: String,
    import_issues: Vec<String>,
    pending_file_prompt: bool,
    /// A restored background tab's document, opened when first shown.
    deferred_open: Option<(PathBuf, Option<usize>)>,
    pending_unlock: Option<UnlockRequest>,
    cancelled_unlock: Option<(PathBuf, Option<omapdf::reload::Revision>)>,
    sequence: Vec<String>,
    startup_commands: Vec<String>,
    restore_target: Option<Location>,
    suppress_open_history: bool,
    pub opens: Option<omapdf::ipc::SignalSender<omapdf::ipc::Request>>,
    loading: bool,
    loading_path: Option<PathBuf>,
    fit_height: bool,
    dark: bool,
    library: crate::persistence::LibraryHandle,
    library_path: PathBuf,
    document: Option<Arc<Document>>,
    page: usize,
    zoom: f32,
    fit: bool,
    /// Fit mode crops the page's empty margins (`fit_to_page_width_smart`).
    smart_fit: bool,
    /// The document file the margin crop was measured on, and the inked share
    /// of the page width.
    text_span: Option<(PathBuf, [f32; 2])>,
    /// The loaded document last measured, so a reload measures again.
    span_measured: std::sync::Weak<Document>,
    span_owner: Arc<()>,
    span_task: Option<Task<()>>,
    image: Option<Arc<RenderImage>>,
    rasters_dirty: bool,
    rasterizer: Arc<Rasterizer>,
    motion: ScrollMotion,
    animation_time: Option<std::time::Instant>,
    menu_motions: [ScrollMotion; 5],
    menu_offsets: [Option<f32>; 5],
    menu_time: Option<std::time::Instant>,
    settings_scroll: ScrollHandle,
    completion_scroll: UniformListScrollHandle,
    completion_seed: Option<String>,
    completion_index: usize,
    completion_selected: bool,
    command_history: Vec<String>,
    status_since: Option<std::time::Instant>,
    toast_transition: Transition,
    animation_frame_pending: bool,
    ui_animating: bool,
    panel_transition: Transition,
    collapsed_headings: BTreeSet<usize>,
    /// The headings expanded in the outline bars.
    outline_open: BTreeSet<usize>,
    /// The pointer's height in the page area while it is on the outline bars.
    outline_pointer: Option<f32>,
    /// The heading last gone to: it counts as the one being read until the
    /// view moves.
    heading_shown: Option<HeadingShown>,
    panel_scroll: UniformListScrollHandle,
    menu_transition: Transition,
    layout_transition: Transition,
    preview_transition: Transition,
    presented_panel: Option<Panel>,
    presented_menu: Option<MenuState>,
    presented_preview: Option<(usize, Arc<RenderImage>)>,
    menu_opacity: f32,
    raster_images: BTreeMap<usize, (u32, Arc<RenderImage>)>,
    raster_tasks: BTreeMap<usize, (u32, Task<()>)>,
    prefetched: Option<(usize, u32, Range<usize>)>,
    text_tasks: BTreeMap<usize, Task<()>>,
    index_task: Option<Task<()>>,
    index_cancel: Arc<std::sync::atomic::AtomicBool>,
    search_jump_pending: bool,
    overlays: std::cell::RefCell<omapdf::highlight::OverlayCache>,
    geometry: Option<Arc<PageLayout>>,
    layout_cache: Option<(String, LayoutMode, usize, u32, u32, Arc<PageLayout>)>,
    last_window_title: String,
    saved_viewport_hint: Option<(u32, u32)>,
    layout_menu: bool,
    layout_index: usize,
    tracking_scroll: bool,
    scrollbar_grab: Option<f32>,
    scroll_save_pending: bool,
    visual_mark: Option<omapdf::visual::Mark>,
    visual_scroll: bool,
    visual_task: Option<Task<()>>,
    visual_generation: u64,
    visual_cancel: Arc<std::sync::atomic::AtomicBool>,
    visual_pending: i64,
    selection_page: Option<usize>,
    selection_end_page: Option<usize>,
    region_mode: bool,
    region_drag: Option<([f32; 2], [f32; 2])>,
    region_selection: Option<(String, omapdf::region::Region)>,
    ask_draft: Option<AskDraft>,
    /// How the open prompt's text was last laid out, so a click can find the
    /// offset under the pointer.
    input_layout: std::cell::RefCell<Option<InputLayout>>,
    /// The mouse is selecting text in the prompt.
    input_dragging: bool,
    /// A question typed and then cancelled with Escape: the next Ask AI
    /// prompt starts with it.
    ask_unsent: String,
    ai_chats: Vec<omapdf::ask::Chat>,
    region_action: RegionAction,
    context_menu: Option<MenuState>,
    context_scroll: ScrollHandle,
    page_bounds: BTreeMap<usize, Bounds<Pixels>>,
    generation: u64,
    open_generation: u64,
    status: String,
    prompt: Option<Prompt>,
    input: TextBuffer,
    panel: Option<Panel>,
    panel_index: usize,
    panel_filter: String,
    panel_global: bool,
    query: String,
    regex_search: bool,
    search_case: bool,
    search_words: bool,
    search_busy: bool,
    annotation_busy: usize,
    search_committed: bool,
    search_error: Option<String>,
    search_generation: u64,
    search_cancel: Arc<std::sync::atomic::AtomicBool>,
    search_task: Option<Task<()>>,
    search_scroll: UniformListScrollHandle,
    highlight_type: char,
    show_highlights: bool,
    show_statusbar: bool,
    show_toolbar: bool,
    sidebar_open: bool,
    /// Width of the workspace's tab marks over the left edge, which the
    /// toolbar keeps clear of and the sidebar cannot be moved over.
    mark_inset: f32,
    /// How far up from the window's bottom the tab marks reach.
    mark_height: f32,
    thumbnail_scroll: UniformListScrollHandle,
    /// What the sidebar last scrolled to, so it follows reading without
    /// fighting the user's own scrolling.
    sidebar_followed: Option<usize>,
    /// The last click went to the sidebar, so Escape closes it.
    sidebar_focused: bool,
    /// Where the sidebar was last painted, so the wheel scrolls it there and
    /// the document everywhere else.
    sidebar_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Where the thumbnail scrollbar's track was last painted.
    thumbnail_track: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// The item the arrow keys have chosen in the sidebar (a page, or an
    /// outline entry), with the page being read when it was chosen: reading
    /// on to another page starts the choice again from there.
    sidebar_cursor: Option<(usize, usize)>,
    /// When the thumbnail scrollbar last had a reason to show, the list's
    /// offset then, and the timer that starts its fade.
    thumbnail_bar_seen: Option<std::time::Instant>,
    thumbnail_bar_offset: f32,
    thumbnail_bar_wake: Option<(std::time::Instant, Task<()>)>,
    thumbnails: BTreeMap<usize, (u32, Arc<RenderImage>)>,
    thumbnail_tasks: BTreeMap<usize, (u32, Task<()>)>,
    thumbnail_look: Option<omapdf::raster::Look>,
    /// A drag of the search box's top edge, or of the sidebar's edges, corner
    /// or top strip.
    edge_drag: Option<EdgeDrag>,
    /// Where the search box was last painted, so the wheel scrolls the
    /// document everywhere else.
    search_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// The page and zoom labels last shown, and when they changed, for the
    /// corner label that replaces the hidden toolbar.
    /// When the scrollbar last had a reason to show: a scroll, or the pointer
    /// at the window's edge. It fades out afterwards.
    scrollbar_seen: Option<std::time::Instant>,
    /// Where a Ctrl+click on this tab's PDF goes, as the editor that showed it
    /// asked (`--inverse-search`); unset, the `inverse_search_command`
    /// preference or VimTeX.
    inverse_editor: Option<String>,
    /// The scroll offset at the last frame, to notice scrolling.
    scrollbar_offset: [f32; 2],
    /// A wake-up for when the scrollbar should start fading.
    scrollbar_wake: Option<(std::time::Instant, Task<()>)>,
    matches: Vec<(usize, usize, usize)>,
    match_index: usize,
    selection: Option<(usize, usize)>,
    /// Glyphs a forward search found inside a formula, painted in place of
    /// the selection while the selection is still the one it set.
    sync_glyphs: Option<SyncGlyphs>,
    selecting: bool,
    count: String,
    display_width: f32,
    pending_offset: Option<[f32; 2]>,
    zoom_anchor: Option<omapdf::zoom::Anchor>,
    zoom_transition: Option<Transition>,
    pinch_zoom: Option<omapdf::zoom::PinchZoom>,
    page_jump: Option<PageJump>,
    viewport_origin: [f32; 2],
    viewport_size: [f32; 2],
    canvas_inset: [f32; 2],
    history: History,
    portal_source: Option<Location>,
    preview_target: Option<Location>,
    preview_generation: u64,
    helper: Option<WindowHandle<crate::helper::Helper>>,
    preview: Option<(usize, Arc<RenderImage>)>,
    scroll: ScrollHandle,
}

pub struct Startup {
    pub library: crate::persistence::LibraryHandle,
    pub library_path: PathBuf,
    pub config: Config,
    pub rasterizer: Arc<Rasterizer>,
    pub file: Option<PathBuf>,
    pub page: Option<usize>,
    pub commands: Vec<String>,
    pub requests: omapdf::ipc::SignalReceiver<omapdf::ipc::Request>,
    pub prepared: Option<PreparedOpen>,
    /// Open `file` only when the tab is first shown: tabs restored behind
    /// the active one would otherwise parse, index and compete with it.
    pub defer: bool,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct ViewportHint {
    width: f32,
    height: f32,
    scale: f32,
}

fn viewport_hint_path() -> Option<PathBuf> {
    dirs::cache_dir().map(|dir| dir.join("thinread/viewport-v1.json"))
}

fn load_viewport_hint() -> ViewportHint {
    viewport_hint_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<ViewportHint>(&bytes).ok())
        .filter(|hint| {
            hint.width.is_finite()
                && hint.height.is_finite()
                && hint.scale.is_finite()
                && hint.width >= 300.
                && hint.height >= 200.
                && (0.5..=4.0).contains(&hint.scale)
        })
        .unwrap_or(ViewportHint {
            width: 1200.,
            height: 900.,
            scale: 1.0,
        })
}

/// Open the window at the size it had last time. A compositor that tiles
/// (niri) gives it that size again, so the first frame already has the
/// final layout: the page drawn ahead of time is the one shown, and the
/// saved scroll position is not applied to a different width.
pub fn initial_window_size() -> (f32, f32) {
    let hint = load_viewport_hint();
    (hint.width, hint.height)
}

fn save_viewport_hint(hint: ViewportHint) {
    let Some(path) = viewport_hint_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(&hint) {
        let _ = std::fs::write(path, bytes);
    }
}

const TOOLBAR_HEIGHT: f32 = 36.;

/// The width of the outline bars' strip.
const OUTLINE_STRIP: f32 = 22.;
/// Bar lengths by level: chapters, sections, and anything deeper.
const OUTLINE_BARS: [f32; 3] = [15., 10., 6.];
const OUTLINE_LABEL: f32 = 24.;
/// Headings with others under them, on light and dark pages.
const OUTLINE_EXPANDABLE: u32 = 0xe5a04d;

const SIDEBAR_MIN: f32 = 160.;
const SIDEBAR_MAX: f32 = 600.;
const SIDEBAR_DEFAULT: f32 = 260.;
/// The floating sidebar's gap to the window's edges and its least height.
const SIDEBAR_GAP: f32 = 8.;
const SIDEBAR_MIN_HEIGHT: f32 = 120.;
/// The strip along the sidebar's top that moves it.
const SIDEBAR_STRIP: f32 = 6.;
/// Room beside a sidebar thumbnail, both sides together, including its
/// 2 px highlight frame on each side.
const THUMBNAIL_SIDES: f32 = 16.;
/// A thumbnail row's room besides the page: the space above it, the 2 px
/// highlight frame above and below, the space down to the page number and
/// the number's line.
const THUMBNAIL_TOP: f32 = 3.;
const THUMBNAIL_LABEL_GAP: f32 = 1.;
const THUMBNAIL_LABEL: f32 = 14.;
const THUMBNAIL_EXTRA: f32 = THUMBNAIL_TOP + 4. + THUMBNAIL_LABEL_GAP + THUMBNAIL_LABEL;
/// Space between thumbnail columns.
const THUMBNAIL_COLUMN_GAP: f32 = 8.;
/// The thumbnail scrollbar's width. It is drawn over the thumbnails, inside
/// the sidebar's resize edge, and only shows while it has a reason to.
const THUMBNAIL_SCROLLBAR: f32 = 8.;

/// How sidebar thumbnails are laid out: as many columns of at least the
/// least width as fit, each row as tall as the tallest page's shape needs.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ThumbnailGrid {
    columns: usize,
    rows: usize,
    /// Width of each page image.
    inner: f32,
    row_height: f32,
}

fn thumbnail_grid(pages: usize, tallest: f32, width: f32, least: f32) -> ThumbnailGrid {
    // The frames' span: the list less the room at its left and right edges.
    let span = (width - 2. - (THUMBNAIL_SIDES - 4.)).max(64.);
    let columns = (((span + THUMBNAIL_COLUMN_GAP) / (least + 4. + THUMBNAIL_COLUMN_GAP)).floor()
        as usize)
        .max(1);
    let frame = (span - THUMBNAIL_COLUMN_GAP * (columns - 1) as f32) / columns as f32;
    let inner = (frame - 4.).max(56.);
    ThumbnailGrid {
        columns,
        rows: pages.div_ceil(columns),
        inner,
        row_height: inner * tallest + THUMBNAIL_EXTRA,
    }
}

/// Scroll a list just enough to show a row: rows above the view come in at
/// the top, rows below it at the bottom.
fn keep_row_visible(
    handle: &UniformListScrollHandle,
    row: usize,
    row_height: f32,
    padding: f32,
    view: f32,
) {
    let offset = -f32::from(handle.0.borrow().base_handle.offset().y);
    let top = padding + row as f32 * row_height;
    if top < offset {
        handle.scroll_to_item(row, ScrollStrategy::Top);
    } else if top + row_height > offset + view.max(row_height) {
        handle.scroll_to_item(row, ScrollStrategy::Bottom);
    }
}

/// The scrollbar thumb's length for a track and the list's scroll range.
fn scrollbar_thumb(track: f32, range: f32) -> f32 {
    (track * track / (track + range).max(1.))
        .max(24.)
        .min(track)
}

/// A heading gone to, and the page and scroll offset it was first drawn at.
struct HeadingShown {
    index: usize,
    place: Option<(usize, Point<Pixels>)>,
}

/// A drag of a resizable edge, with where the pointer and the size were when
/// it began.
#[derive(Clone, Copy, PartialEq)]
enum EdgeDrag {
    /// The search box's top edge: pointer y and box height.
    Search { pointer: f32, start: f32 },
    /// The sidebar's right edge, bottom edge or bottom-right corner: the
    /// pointer, the sidebar's width and height, and which of them change.
    Sidebar {
        pointer: [f32; 2],
        start: [f32; 2],
        width: bool,
        height: bool,
    },
    /// The strip along the sidebar's top, which moves it: the pointer and the
    /// sidebar's left and top edges.
    SidebarMove { pointer: [f32; 2], start: [f32; 2] },
    /// The thumbnail scrollbar's thumb: where in it the pointer holds it.
    ThumbnailScroll { grab: f32 },
}

const SEARCH_FIELD_HEIGHT: f32 = 34.;
const SEARCH_PADDING: f32 = 8.;
const SEARCH_ROW_HEIGHT: f32 = 30.;
/// Only the input line: padding around the field plus the 1 px border.
const SEARCH_COLLAPSED_HEIGHT: f32 = SEARCH_FIELD_HEIGHT + 2. * SEARCH_PADDING + 2.;
/// The input line plus two result rows.
const SEARCH_MIN_EXPANDED: f32 = SEARCH_COLLAPSED_HEIGHT + SEARCH_PADDING + 2. * SEARCH_ROW_HEIGHT;
const SEARCH_DEFAULT_HEIGHT: f32 = 400.;

/// A saved search height below the midpoint between one line and two result
/// rows shows only the input line.
/// A search result with some context: the text, where the match starts in
/// it and how long the match is, in bytes. Context is counted in characters,
/// not words, so Chinese, one word per character, gets as much as English;
/// the row clips what does not fit.
fn search_snippet(
    words: &[omapdf::document::Word],
    start: usize,
    end: usize,
) -> (String, usize, usize) {
    use omapdf::document::{glued, join_words};
    let text = |range: Range<usize>| join_words(words[range].iter().map(|w| w.text.as_str()));
    let mut first = start;
    let mut length = 0;
    while first > 0 && length < 24 {
        first -= 1;
        length += words[first].text.chars().count();
    }
    let mut last = end;
    length = 0;
    while last < words.len() && length < 240 {
        length += words[last].text.chars().count();
        last += 1;
    }
    let (before, matched, after) = (text(first..start), text(start..end), text(end..last));
    let space =
        |a: Option<&omapdf::document::Word>, b: Option<&omapdf::document::Word>| match (a, b) {
            (Some(a), Some(b)) if !glued(&a.text, &b.text) => " ",
            _ => "",
        };
    let lead = format!(
        "{before}{}",
        space(
            start
                .checked_sub(1)
                .and_then(|i| words.get(i))
                .filter(|_| first < start),
            words.get(start)
        )
    );
    let tail = space(
        words.get(end.saturating_sub(1)).filter(|_| end > start),
        words.get(end).filter(|_| last > end),
    );
    (
        format!("{lead}{matched}{tail}{after}"),
        lead.len(),
        matched.len(),
    )
}

fn search_collapsed(height: f32) -> bool {
    height < (SEARCH_COLLAPSED_HEIGHT + SEARCH_MIN_EXPANDED) / 2.
}

/// The search box's height for a saved height and the room above its bottom.
fn search_box_height(height: f32, available: f32) -> f32 {
    if search_collapsed(height) {
        SEARCH_COLLAPSED_HEIGHT
    } else {
        height.min(available).max(SEARCH_MIN_EXPANDED)
    }
}

/// Gap between the search box and the window's bottom edge, the same as the
/// page number's. The box sits there like Vim's command line: its input stays
/// on the last line and resizing moves only the top edge, so the results grow
/// upward, away from matches, which are shown near the top.
const SEARCH_BOTTOM_GAP: f32 = 14.;
/// The least room kept above the search box.
const SEARCH_TOP_GAP: f32 = 24.;

/// Fully visible for a moment after a change, then a short fade.
const FLASH_HOLD: f32 = 1.2;
const FLASH_FADE: f32 = 0.4;

/// Opacity of something shown briefly: fully visible for `FLASH_HOLD`
/// seconds, then fading out over `FLASH_FADE`.
/// Glyphs a forward search found inside a formula (`2050` in
/// `210a+2050v^{14}`): the reader paints them instead of the words it selected
/// (`words`, kept so copying works) while that selection lasts.
struct SyncGlyphs {
    /// The document's id when they were found; a reload drops them.
    document: String,
    page: usize,
    words: (usize, usize),
    rects: Vec<omapdf::document::Rect>,
}

fn flash_opacity(elapsed: f32) -> f32 {
    if elapsed >= FLASH_HOLD + FLASH_FADE {
        return 0.;
    }
    (1. - (elapsed - FLASH_HOLD) / FLASH_FADE).clamp(0., 1.)
}

/// Opens a file with the desktop's default application.
///
/// `gio open` comes first because it honours `Terminal=true` desktop entries
/// (such as Neovim's) by opening a terminal window. On desktops it does not
/// recognise, such as niri, `xdg-open` runs the program directly on the
/// reader's own standard streams, so a terminal editor takes over the shell
/// the reader was started from, or shows nothing when it was started from a
/// launcher.
fn open_with_default_application(path: &std::path::Path) {
    let path = path.to_owned();
    std::thread::spawn(move || {
        let launch = |program: &str, args: &[&std::ffi::OsStr]| {
            std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if cfg!(target_os = "macos") {
            launch("open", &[path.as_os_str()]);
        } else if !launch("gio", &["open".as_ref(), path.as_os_str()]) {
            launch("xdg-open", &[path.as_os_str()]);
        }
    });
}

/// Shows `path` selected in the file manager: Finder on macOS, elsewhere the freedesktop
/// FileManager1 D-Bus service that file managers such as Nautilus, Dolphin
/// and Bennu provide. Without one, opens the folder that holds it.
fn reveal_in_file_manager(path: &std::path::Path) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    std::thread::spawn(move || {
        // Finder selects the file itself.
        let shown = if cfg!(target_os = "macos") {
            std::process::Command::new("open")
                .arg("-R")
                .arg(&path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        } else {
            std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.FileManager1",
                    "--type=method_call",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                ])
                .arg(format!("array:string:{}", file_uri(&path)))
                .arg("string:")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if !shown && let Some(folder) = path.parent() {
            open_with_default_application(folder);
        }
    });
}

/// A `file://` URI for an absolute path, with every byte outside the
/// unreserved set and `/` percent-encoded (spaces, CJK names, commas: a
/// comma would split dbus-send's array).
fn file_uri(path: &std::path::Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The tallest page's height over its width, which sets the height of every
/// thumbnail row, kept between 0.5 and 2.
fn thumbnail_tallest(doc: &Document) -> f32 {
    doc.pages
        .iter()
        .map(|page| page.height / page.width.max(1.))
        .fold(0.5_f32, f32::max)
        .min(2.)
}

fn estimate_initial_raster_width(
    doc: &Document,
    page_index: usize,
    config: &Config,
    saved_zoom: f32,
    saved_fit: bool,
    saved_span: Option<[f32; 2]>,
) -> u32 {
    let hint = load_viewport_hint();
    let toolbar = if config.toolbar { TOOLBAR_HEIGHT } else { 0. };
    let viewport_width = hint.width.max(150.);
    let viewport_height = (hint.height - toolbar).max(100.);
    let padding = config.page_padding;
    let available = (viewport_width - padding * 2.).max(150.);
    let mode = config.layout;
    let columns = if mode == LayoutMode::Spread { 2. } else { 1. };
    let gap = 16.;
    let page_available = ((available - (columns - 1.) * gap) / columns).max(100.);
    let fit = if !config.restore_position {
        true
    } else {
        saved_fit || saved_zoom <= 0.
    };
    let zoom = if !config.restore_position || saved_zoom <= 0. {
        1.
    } else {
        saved_zoom.clamp(0.2, 5.)
    };
    let target_width = if mode == LayoutMode::Horizontal && fit {
        doc.pages
            .get(if mode.continuous() { 0 } else { page_index })
            .map(|page| {
                ((viewport_height - padding * 2.) * page.width / page.height)
                    .max(100.)
                    .min(page_available)
            })
            .unwrap_or(page_available)
    } else if let Some(span) = saved_span.filter(|_| fit && config.restore_position) {
        omapdf::margins::fitted_width(available, columns, gap, config.max_page_width, span)
    } else if fit {
        page_available.min(config.max_page_width / columns)
    } else {
        800. * zoom
    };
    let page_width = if mode == LayoutMode::Horizontal {
        let first = &doc.pages[0];
        let page = &doc.pages[page_index];
        let strip_height = target_width * first.height / first.width;
        strip_height * page.width / page.height
    } else {
        target_width
    };
    raster::display_width(&doc.pages[page_index], page_width * hint.scale)
}

/// Start opening and pre-rasterizing the initial document while GPUI initializes its GPU.
pub struct PreparedOpen {
    path: PathBuf,
    worker: std::thread::JoinHandle<anyhow::Result<Arc<Document>>>,
}

impl PreparedOpen {
    /// A file replaced during startup needs a fresh open on a worker.
    fn join(self) -> anyhow::Result<Option<Arc<Document>>> {
        let doc = self
            .worker
            .join()
            .map_err(|_| anyhow::anyhow!("Initial document worker failed"))??;
        Ok((omapdf::reload::Revision::read(&self.path).ok() == Some(doc.revision)).then_some(doc))
    }

    pub fn new(
        path: PathBuf,
        page: Option<usize>,
        config: Config,
        library_path: PathBuf,
        rasterizer: Arc<Rasterizer>,
    ) -> Self {
        let source = path.clone();
        Self {
            path,
            worker: std::thread::spawn(move || {
                let doc = Arc::new(Document::open_preview(&source)?);
                let library = Library::load(&library_path).unwrap_or_default();
                let saved = library.documents.get(&doc.id);
                let target_page = page
                    .unwrap_or(if config.restore_position {
                        saved.map_or(0, |state| state.page)
                    } else {
                        0
                    })
                    .min(doc.pages.len() - 1);
                let width = estimate_initial_raster_width(
                    &doc,
                    target_page,
                    &config,
                    saved.map_or(1., |state| state.zoom),
                    saved.is_none_or(|state| state.fit),
                    saved
                        .filter(|state| state.smart_fit)
                        .and_then(|state| state.text_span),
                );
                if config.document_theme {
                    let appearance = Appearance::load();
                    rasterizer.set_palette(Some(DocumentTheme::new(
                        appearance.background,
                        appearance.foreground,
                        appearance.accent,
                    )));
                }
                let _ = rasterizer.render(doc.clone(), target_page, width, config.dark);
                Ok(doc)
            }),
        }
    }
}

pub struct TabChanged;
impl EventEmitter<TabChanged> for Reader {}

impl Reader {
    pub fn new(startup: Startup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Startup {
            library,
            library_path,
            config,
            rasterizer,
            file,
            page,
            commands: startup_commands,
            requests,
            prepared,
            defer,
        } = startup;
        let focus = cx.focus_handle();
        focus.focus(window);
        let config_highlights = config.highlights;
        let config_statusbar = config.statusbar;
        let config_toolbar = config.toolbar;
        let appearance = Appearance::load();
        rasterizer.set_palette(config.document_theme.then_some(DocumentTheme::new(
            appearance.background,
            appearance.foreground,
            appearance.accent,
        )));
        rasterizer.set_contrast(config.dark_contrast);
        rasterizer.set_quality(config.render_scale);
        rasterizer.set_sharpness(config.render_sharpness);
        let mut motion = ScrollMotion::default();
        motion.set_response(config.scroll_response);
        let mut reader = Self {
            focus,
            window: window.window_handle(),
            dark: config.dark,
            appearance,
            prepared,
            editing_setting: None,
            note_target: None,
            settings_message: String::new(),
            import_issues: Vec::new(),
            pending_file_prompt: false,
            deferred_open: None,
            pending_unlock: None,
            cancelled_unlock: None,
            config,
            sequence: vec![],
            startup_commands,
            restore_target: None,
            suppress_open_history: false,
            opens: None,
            loading: false,
            loading_path: None,
            fit_height: false,

            library,
            library_path,
            document: None,
            page: 0,
            zoom: 1.,
            fit: true,
            smart_fit: false,
            text_span: None,
            span_measured: std::sync::Weak::new(),
            span_owner: Arc::new(()),
            span_task: None,
            image: None,
            rasters_dirty: true,
            rasterizer,
            motion,
            animation_time: None,
            menu_motions: std::array::from_fn(|_| ScrollMotion::default()),
            menu_offsets: [None; 5],
            menu_time: None,
            settings_scroll: ScrollHandle::new(),
            completion_scroll: UniformListScrollHandle::new(),
            completion_seed: None,
            completion_index: 0,
            completion_selected: false,
            command_history: Vec::new(),
            status_since: None,
            toast_transition: Transition::default(),
            animation_frame_pending: false,
            ui_animating: false,
            panel_transition: Transition::default(),
            collapsed_headings: BTreeSet::new(),
            outline_open: BTreeSet::new(),
            outline_pointer: None,
            heading_shown: None,
            panel_scroll: UniformListScrollHandle::new(),
            menu_transition: Transition::default(),
            layout_transition: Transition::default(),
            preview_transition: Transition::default(),
            presented_panel: None,
            presented_menu: None,
            presented_preview: None,
            menu_opacity: 0.,
            raster_images: BTreeMap::new(),
            raster_tasks: BTreeMap::new(),
            prefetched: None,
            text_tasks: BTreeMap::new(),
            index_task: None,
            index_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            search_jump_pending: false,
            overlays: Default::default(),
            geometry: None,
            layout_cache: None,
            last_window_title: String::new(),
            saved_viewport_hint: None,
            layout_menu: false,
            layout_index: 0,
            tracking_scroll: false,
            scrollbar_grab: None,
            scroll_save_pending: false,
            visual_mark: None,
            visual_scroll: false,
            visual_task: None,
            visual_generation: 0,
            visual_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            visual_pending: 0,
            selection_page: None,
            selection_end_page: None,
            region_mode: false,
            region_drag: None,
            region_selection: None,
            ask_draft: None,
            input_layout: Default::default(),
            input_dragging: false,
            ask_unsent: String::new(),
            ai_chats: Vec::new(),
            region_action: RegionAction::Select,
            context_menu: None,
            context_scroll: ScrollHandle::new(),
            page_bounds: BTreeMap::new(),
            generation: 0,
            open_generation: 0,
            status: keys("Open a PDF or DjVu with Ctrl+O"),
            prompt: None,
            input: TextBuffer::default(),
            panel: None,
            panel_index: 0,
            panel_filter: String::new(),
            panel_global: false,
            query: String::new(),
            regex_search: false,
            search_case: false,
            search_words: false,
            search_busy: false,
            annotation_busy: 0,
            search_committed: false,
            search_error: None,
            search_generation: 0,
            search_task: None,
            search_cancel: Default::default(),
            search_scroll: UniformListScrollHandle::new(),
            highlight_type: 'a',
            show_highlights: config_highlights,
            show_statusbar: config_statusbar,
            show_toolbar: config_toolbar,
            sidebar_open: false,
            mark_inset: 0.,
            mark_height: 0.,
            thumbnail_scroll: UniformListScrollHandle::new(),
            sidebar_followed: None,
            sidebar_focused: false,
            sidebar_bounds: Default::default(),
            thumbnail_track: Default::default(),
            sidebar_cursor: None,
            thumbnail_bar_seen: None,
            thumbnail_bar_offset: 0.,
            thumbnail_bar_wake: None,
            thumbnails: BTreeMap::new(),
            thumbnail_tasks: BTreeMap::new(),
            thumbnail_look: None,
            edge_drag: None,
            search_bounds: Default::default(),
            scrollbar_seen: None,
            inverse_editor: None,
            scrollbar_offset: [0., 0.],
            scrollbar_wake: None,
            matches: vec![],
            match_index: 0,
            selection: None,
            sync_glyphs: None,
            selecting: false,
            count: String::new(),
            display_width: 1.,
            pending_offset: None,
            zoom_anchor: None,
            zoom_transition: None,
            pinch_zoom: None,
            page_jump: None,
            viewport_origin: [0., 0.],
            viewport_size: [0., 0.],
            canvas_inset: [0., 0.],
            history: History::default(),
            portal_source: None,
            preview_target: None,
            preview_generation: 0,
            helper: None,
            preview: None,
            scroll: ScrollHandle::new(),
        };
        if let Some(path) = file {
            if defer {
                reader.deferred_open = Some((path, page));
            } else {
                reader.open(path, page, cx);
            }
        }
        cx.on_release(|this, cx| {
            this.raster_tasks.clear();
            this.thumbnail_tasks.clear();
            if let Some(helper) = this.helper.take() {
                let _ = helper.update(cx, |_, window, _| window.remove_window());
            }
        })
        .detach();
        let ipc_window = window.window_handle();
        cx.spawn(async move |this, cx| {
            while let Some(request) = requests.recv_async().await {
                let mut batch = vec![request];
                batch.extend(requests.try_iter());
                if ipc_window
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            for request in batch {
                                if let Some(path) = request.file {
                                    this.open(path, request.page, cx);
                                } else if let Some(page) = request.page {
                                    this.goto(page, true, cx);
                                }
                                this.startup_commands.extend(request.commands);
                            }
                            this.run_startup_commands(window, cx);
                        })
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let executor = cx.background_executor().clone();
        let reader_window = window.window_handle();
        let initial_config_stamp = reader.config.directory.as_deref().map(Config::stamp);
        cx.spawn(async move |this, cx| {
            let mut fast = false;
            let mut tick = 0;
            let mut config_stamp = initial_config_stamp;
            let mut pending_config: Option<Config> = None;
            let mut config_error: Option<String> = None;
            let mut document_watch: Option<(
                (String, omapdf::reload::Revision),
                omapdf::reload::Watch,
            )> = None;
            let mut last_reload_attempt: Option<std::time::Instant> = None;
            loop {
                let delay = if fast { 100 } else { 500 };
                executor
                    .timer(std::time::Duration::from_millis(delay))
                    .await;
                let Ok(Ok(())) = reader_window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this
                            .status_since
                            .is_some_and(|since| since.elapsed().as_secs_f32() >= 3.)
                        {
                            this.status_since = None;
                            cx.notify();
                        }
                        if this.scroll_save_pending
                            && this.motion.target.is_none()
                            && this.zoom_transition.is_none()
                        {
                            this.scroll_save_pending = false;
                            this.persist();
                        }
                        // Dispatch independently of paint: hidden Wayland windows may not
                        // receive frames, but settings and IPC commands must still execute.
                        this.run_startup_commands(window, cx);
                        let error = this.library.error.lock().take();
                        if let Some(error) = error {
                            this.set_status(error);
                            cx.notify();
                        }
                        fast = this.search_busy
                            || this.scroll_save_pending
                            || this.status_since.is_some()
                            || !this.startup_commands.is_empty();
                        if this.search_busy {
                            cx.notify();
                        }
                    })
                }) else {
                    break;
                };
                tick += delay;
                if tick < 500 {
                    continue;
                }
                tick = 0;
                let Ok(directory) = this.update(cx, |this, _| this.config.directory.clone()) else {
                    break;
                };
                let previous_stamp = config_stamp;
                let (next_stamp, shared_preferences) = executor
                    .spawn(async move {
                        let next_stamp = directory.as_deref().map(Config::stamp);
                        let preferences = if next_stamp != previous_stamp {
                            directory
                                .map(|directory| Config::load(&directory))
                                .transpose()
                        } else {
                            Ok(None)
                        };
                        (next_stamp, preferences)
                    })
                    .await;
                let (shared_preferences, new_error) = match shared_preferences {
                    Ok(Some(shared)) if pending_config.as_ref() == Some(&shared) => {
                        config_stamp = next_stamp;
                        config_error = None;
                        (Some(shared), None)
                    }
                    Ok(Some(shared)) => {
                        pending_config = Some(shared);
                        config_error = None;
                        (None, None)
                    }
                    Ok(None) => {
                        if pending_config.is_some() {
                            config_stamp = next_stamp;
                        }
                        (pending_config.take(), None)
                    }
                    Err(error) => {
                        pending_config = None;
                        let message = format!("Live configuration reload: {error:#}");
                        let changed = config_error.as_ref() != Some(&message);
                        config_error = Some(message.clone());
                        (None, changed.then_some(message))
                    }
                };
                let _ = this.update(cx, |this, cx| {
                    if let Some(error) = new_error {
                        this.set_status(error);
                        cx.notify();
                    }
                    if let Some(shared) = shared_preferences
                        && this.config != shared
                    {
                        let old = this.config.clone();
                        let (dark, highlights, statusbar, toolbar) = (
                            this.dark,
                            this.show_highlights,
                            this.show_statusbar,
                            this.show_toolbar,
                        );
                        this.config = shared;
                        this.sequence.clear();
                        this.count.clear();
                        this.apply_loaded_config(cx);
                        if old.dark == this.config.dark {
                            this.dark = dark;
                        }
                        if old.highlights == this.config.highlights {
                            this.show_highlights = highlights;
                        }
                        if old.statusbar == this.config.statusbar {
                            this.show_statusbar = statusbar;
                        }
                        if old.toolbar == this.config.toolbar {
                            this.show_toolbar = toolbar;
                        }
                    }
                });
                let Ok(snapshot) = this.update(cx, |this, _| {
                    if this.loading || this.pending_unlock.is_some() || this.region_mode {
                        None
                    } else {
                        this.document.clone()
                    }
                }) else {
                    break;
                };
                let Some(doc) = snapshot else {
                    continue;
                };
                let path = doc.path.clone();
                let changed = executor
                    .spawn(async move { omapdf::reload::Revision::read(&path).ok() })
                    .await;
                if document_watch
                    .as_ref()
                    .is_none_or(|((id, revision), _)| id != &doc.id || *revision != doc.revision)
                {
                    document_watch = Some((
                        (doc.id.clone(), doc.revision),
                        omapdf::reload::Watch::new(doc.revision),
                    ));
                    last_reload_attempt = None;
                }
                if document_watch.as_mut().unwrap().1.observe(changed)
                    && last_reload_attempt.is_none_or(|last| last.elapsed().as_secs_f32() >= 2.)
                {
                    last_reload_attempt = Some(std::time::Instant::now());
                    let _ =
                        this.update(cx, |this, cx| {
                            if !this.loading
                                && !this.cancelled_unlock.as_ref().is_some_and(
                                    |(path, revision)| *path == doc.path && *revision == changed,
                                )
                                && this
                                    .document
                                    .as_ref()
                                    .is_some_and(|current| Arc::ptr_eq(current, &doc))
                            {
                                this.suppress_open_history = true;
                                this.restore_target = this.location();
                                this.open(doc.path.clone(), Some(this.page), cx);
                            }
                        });
                }
            }
        })
        .detach();
        cx.defer_in(window, |this, window, cx| {
            this.run_startup_commands(window, cx)
        });
        reader
    }

    fn run_startup_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut ran = false;
        while !self.loading
            && self.pending_unlock.is_none()
            && !self.region_mode
            && self.prompt != Some(Prompt::Open)
            && !self.search_busy
            && self.annotation_busy == 0
            && !self.startup_commands.is_empty()
        {
            let command = self.startup_commands.remove(0);
            self.execute(&command, window, cx);
            ran = true;
        }
        if ran && self.startup_commands.is_empty() {
            self.persist();
        }
    }

    fn persist(&mut self) {
        let offset = self.local_offset();
        if let Some(doc) = &self.document {
            let mut library = self.library.position_update();
            let state = library.documents.entry(doc.id.clone()).or_default();
            state.page = self.page;
            state.zoom = self.zoom;
            state.fit = self.fit;
            state.smart_fit = self.smart_fit;
            if let Some(span) = self.measured_span() {
                state.text_span = Some(span);
            }
            state.offset = offset;
        }
        self.library.save(self.library_path.clone());
    }

    fn location(&self) -> Option<Location> {
        self.document.as_ref().map(|doc| Location {
            document: doc.id.clone(),
            page: self.page,
            zoom: self.zoom,
            fit: self.fit,
            offset: self.local_offset(),
        })
    }

    fn open(&mut self, path: PathBuf, page: Option<usize>, cx: &mut Context<Self>) {
        self.open_password(path, page, None, cx);
    }

    fn open_password(
        &mut self,
        path: PathBuf,
        page: Option<usize>,
        password: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.deferred_open = None;
        if self.pending_unlock.take().is_some() {
            self.startup_commands.clear();
        }
        self.cancelled_unlock = None;
        self.region_mode = false;
        self.region_drag = None;
        self.region_selection = None;
        if self.prompt == Some(Prompt::Password) {
            self.prompt = None;
            self.input = TextBuffer::default();
        }
        if self.document.is_some() {
            self.persist();
        }
        self.close_visual_mark();
        self.close_preview();
        self.collapsed_headings.clear();
        self.page_jump = None;
        self.pinch_zoom = None;
        self.zoom_transition = None;
        self.search_generation += 1;
        self.search_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.search_task = None;
        self.search_busy = false;
        self.search_error = None;
        self.loading = true;
        self.loading_path = Some(path.clone());
        cx.emit(TabChanged);
        self.context_menu = None;
        self.zoom_anchor = None;
        self.page_bounds.clear();
        self.text_tasks.clear();
        self.index_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.index_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.index_task = None;
        self.motion.cancel();
        self.raster_tasks.clear();
        self.open_generation += 1;
        self.generation += 1;
        let generation = self.open_generation;
        let record = !std::mem::take(&mut self.suppress_open_history);
        let restore = self.restore_target.take();
        self.set_status(format!("Opening {}…", path.display()));
        let pending_path = path.clone();
        let mut prepared = self.prepared.take().filter(|prepared| {
            self.document.is_none() && prepared.path == path && password.is_none()
        });
        // Paint the first frame immediately if opening finished during GPU startup.
        if let Some(ready) = prepared.take_if(|p| p.worker.is_finished())
            && let Some(result) = ready.join().transpose()
        {
            self.finish_open(result, pending_path, page, restore, record, cx);
            cx.notify();
            return;
        }
        let task = cx.background_executor().spawn(async move {
            if let Some(prepared) = prepared
                && let Some(doc) = prepared.join()?
            {
                return Ok(doc);
            }
            match password {
                Some(password) => Document::unlock_preview(&path, password),
                None => Document::open_preview(&path),
            }
            .map(Arc::new)
        });
        let reader_window = self.window;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.open_generation != generation {
                    return;
                }
                this.finish_open(result, pending_path, page, restore, record, cx);
                cx.notify();
            });
            // Loading completion is an event: initial commands need not wait
            // for the periodic IPC/settings housekeeping timer.
            let _ = reader_window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    if this.open_generation == generation {
                        this.run_startup_commands(window, cx);
                    }
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_open(
        &mut self,
        result: anyhow::Result<Arc<Document>>,
        pending_path: PathBuf,
        page: Option<usize>,
        restore: Option<Location>,
        record: bool,
        cx: &mut Context<Self>,
    ) {
        self.loading = false;
        self.loading_path = None;
        cx.emit(TabChanged);
        match result {
            Ok(doc) => {
                if record && let Some(location) = self.location() {
                    self.history.push(location);
                }
                let mut library = self.library.write();
                if let Some(previous) = &self.document
                    && previous.path == doc.path
                    && previous.id != doc.id
                {
                    library.migrate_revision(&previous.id, &doc.id, doc.pages.len());
                }
                library.touch(&doc.id, &doc.path);
                let saved = &library.documents[&doc.id];
                self.page = page
                    .unwrap_or(if self.config.restore_position {
                        saved.page
                    } else {
                        0
                    })
                    .min(doc.pages.len() - 1);
                self.zoom = if saved.zoom > 0. {
                    saved.zoom.clamp(0.2, 5.)
                } else {
                    1.
                };
                self.fit = saved.fit || saved.zoom <= 0.;
                self.smart_fit = saved.smart_fit;
                if let Some(span) = saved.text_span {
                    self.text_span = Some((doc.path.clone(), span));
                }
                if !self.config.restore_position && page.is_none() {
                    self.zoom = 1.;
                    self.fit = true;
                    self.smart_fit = false;
                }
                self.pending_offset = if page.is_none() && self.config.restore_position {
                    Some(saved.offset)
                } else {
                    Some([0., 0.])
                };
                drop(library);
                if let Some(location) = restore {
                    self.page = location.page.min(doc.pages.len() - 1);
                    self.zoom = location.zoom.clamp(0.2, 5.);
                    self.fit = location.fit;
                    self.pending_offset = Some(location.offset);
                }
                self.collapsed_headings = omapdf::outline::collapsed_branches(&doc.outline);
                // A reload (LaTeX ran again) keeps the bars as they were when
                // the expanded headings are still there.
                let title = |doc: &Document, index: usize| {
                    doc.outline.get(index).map(|entry| entry.title.clone())
                };
                let kept = self.document.as_ref().is_some_and(|previous| {
                    previous.path == doc.path
                        && self
                            .outline_open
                            .iter()
                            .all(|&index| title(previous, index) == title(&doc, index))
                });
                if !kept {
                    self.outline_open = omapdf::outline::first_open(&doc.outline);
                }
                self.heading_shown = None;
                if let Some(previous) = self.document.replace(doc)
                    && self
                        .document
                        .as_ref()
                        .is_none_or(|doc| doc.id != previous.id)
                {
                    // A live LaTeX layout keeps its id: its earlier images stay
                    // as placeholders until the new revision is drawn.
                    self.rasterizer.release_document(&previous.id);
                }
                self.prepare_text_index(cx);
                self.selection = None;
                self.matches.clear();
                self.query.clear();
                self.preview = None;

                self.image = None;
                self.rasters_dirty = true;
                self.geometry = None;
                self.layout_cache = None;
                self.selection_page = None;
                self.selection_end_page = None;
                self.set_status("Ready".into());
                if self.startup_commands.is_empty() {
                    self.persist();
                }
            }
            Err(error) => {
                if let Some(required) = error.downcast_ref::<omapdf::document::PasswordRequired>() {
                    self.pending_unlock = Some(UnlockRequest {
                        path: pending_path,
                        page,
                        restore,
                        record,
                    });
                    self.panel = None;
                    self.layout_menu = false;
                    self.prompt(Prompt::Password, cx);
                    self.set_status(required.to_string());
                } else {
                    self.set_status(format!("{error:#}"));
                }
                self.rasters_dirty = true;
                self.prepare_text_index(cx);
            }
        }
    }

    pub fn receive_request(&mut self, request: omapdf::ipc::Request, cx: &mut Context<Self>) {
        if let Some(path) = request.file {
            self.open(path, request.page, cx);
        } else if let Some(page) = request.page {
            self.goto(page, true, cx);
        }
        self.startup_commands.extend(request.commands);
    }

    pub fn set_mark_area(&mut self, inset: f32, height: f32, cx: &mut Context<Self>) {
        if (self.mark_inset, self.mark_height) != (inset, height) {
            self.mark_inset = inset;
            self.mark_height = height;
            cx.notify();
        }
    }

    /// Whether a window position falls on the open sidebar.
    fn over_sidebar(&self, position: Point<Pixels>) -> bool {
        self.sidebar_open
            && self.document.is_some()
            && self
                .sidebar_bounds
                .get()
                .is_some_and(|bounds| bounds.contains(&position))
    }

    fn toolbar_height(&self) -> f32 {
        if self.show_toolbar {
            TOOLBAR_HEIGHT
        } else {
            0.
        }
    }

    fn reader_viewport(&self, window: &Window) -> Size<Pixels> {
        window.viewport_size()
    }

    pub fn ui_appearance(&self) -> (&Appearance, f32) {
        (&self.appearance, self.config.font_size)
    }

    pub fn is_empty(&self) -> bool {
        self.document.is_none() && !self.loading && self.pending_unlock.is_none()
    }

    pub fn tab_path(&self) -> Option<&PathBuf> {
        self.loading_path
            .as_ref()
            .or_else(|| self.deferred_open.as_ref().map(|(path, _)| path))
            .or_else(|| self.pending_unlock.as_ref().map(|request| &request.path))
            .or_else(|| self.document.as_ref().map(|document| &document.path))
    }

    /// Whether the book of `tab_path` is open, not still to be loaded.
    pub fn is_loaded(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|document| Some(&document.path) == self.tab_path())
    }

    pub fn tab_title(&self) -> String {
        self.tab_path()
            .map(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|| "New document".into())
    }

    pub fn hide_tab(&mut self) {
        self.image = None;
        self.raster_tasks.clear();
        self.raster_images.clear();
        self.prefetched = None;
        self.thumbnail_tasks.clear();
        self.thumbnails.clear();
        self.page_jump = None;
        self.overlays.get_mut().clear_transient();
        // Another tab names the window now; name it again when shown.
        self.last_window_title.clear();
    }
    pub fn focus_tab(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    /// Start opening a restored background tab and drawing its saved page,
    /// so the first switch to it shows the page at once. Returns whether a
    /// preload started: false once it has one, or after it was shown.
    pub fn preload_tab(&mut self) -> bool {
        let Some((path, page)) = &self.deferred_open else {
            return false;
        };
        if self.prepared.is_some() {
            return false;
        }
        self.prepared = Some(PreparedOpen::new(
            path.clone(),
            *page,
            self.config.clone(),
            self.library_path.clone(),
            self.rasterizer.clone(),
        ));
        true
    }

    /// Whether a preload started by [`Self::preload_tab`] is still running.
    pub fn preloading(&self) -> bool {
        self.prepared
            .as_ref()
            .is_some_and(|prepared| !prepared.worker.is_finished())
    }

    /// Open a restored background tab's document the first time it is shown.
    pub fn show_tab(&mut self, cx: &mut Context<Self>) {
        if let Some((path, page)) = self.deferred_open.take() {
            self.open(path, page, cx);
        }
    }

    fn open_additional(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(opens) = &self.opens {
            let _ = opens.send(omapdf::ipc::Request {
                file: Some(path),
                ..Default::default()
            });
        } else {
            self.open(path, None, cx);
        }
    }

    /// Carry the continuation to the destination reader, including a new window.
    fn open_ordered(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.persist();
        if let Some(opens) = &self.opens {
            let request = omapdf::ipc::Request {
                file: Some(path),
                commands: std::mem::take(&mut self.startup_commands),
                ..Default::default()
            };
            if opens.send(request).is_err() {
                self.set_status("Cannot open the destination reader".into());
            }
        } else {
            self.open(path, None, cx);
        }
    }

    fn picker(&mut self, cx: &mut Context<Self>) {
        self.annotation_busy += 1;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open PDF or DjVu".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = paths.await;
            let _ = this.update(cx, |this, cx| {
                this.annotation_busy = this.annotation_busy.saturating_sub(1);
                match result {
                    Ok(Ok(Some(mut paths))) if !paths.is_empty() => {
                        let final_path = paths.pop().unwrap();
                        for path in paths {
                            this.open_additional(path, cx);
                        }
                        this.open_ordered(final_path, cx);
                    }
                    Ok(Err(error)) => {
                        this.prompt(Prompt::Open, cx);
                        this.set_status(format!("File chooser: {error}. Enter a document path"));
                    }
                    _ => {
                        this.startup_commands.clear();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prepare_text_index(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        if doc.indexed_pages() == doc.pages.len() {
            return;
        }
        let cancel = self.index_cancel.clone();
        let executor = cx.background_executor().clone();
        let id = doc.id.clone();
        self.index_task = Some(cx.spawn(async move |this, cx| {
            // Let the visible page render before walking the remaining document.
            executor.timer(std::time::Duration::from_millis(500)).await;
            let result = executor
                .spawn(async move { doc.ensure_all_text_until(&cancel) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.document.as_ref().is_none_or(|doc| doc.id != id) {
                    return;
                }
                this.index_task = None;
                if let Err(error) = result {
                    this.set_status(format!("Some text could not be indexed: {error}"));
                }
                cx.notify();
            });
        }));
    }

    fn request_page_text(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        if doc.text_ready(page) || self.text_tasks.contains_key(&page) {
            return;
        }
        let document_id = doc.id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { doc.ensure_page_text(page) });
        self.text_tasks.insert(
            page,
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if this
                        .document
                        .as_ref()
                        .is_none_or(|doc| doc.id != document_id)
                    {
                        return;
                    }
                    if let Err(error) = result {
                        this.set_status(format!("Page text unavailable: {error}"));
                    } else {
                        this.text_tasks.remove(&page);
                    }
                    cx.notify();
                });
            }),
        );
    }

    fn rasterize_page(&mut self, page: usize, width: u32, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        if self
            .raster_images
            .get(&page)
            .is_some_and(|(w, _)| *w == width)
        {
            // A zoom reversal can return to the displayed size before the
            // outstanding resize completes. Don't let it overwrite this image.
            self.raster_tasks.remove(&page);
            return;
        }
        if let Some(image) = self.rasterizer.cached(&doc, page, width, self.dark) {
            self.raster_tasks.remove(&page);
            self.raster_images.insert(page, (width, image));
            return;
        }
        if !self.raster_images.contains_key(&page)
            && let Some((_, image)) = self.rasterizer.cached_nearest(&doc, page, width, self.dark)
        {
            // A placeholder can have the right width but an old live layout
            // or overlay. Only an exact cache hit may satisfy a later request.
            self.raster_images.insert(page, (0, image));
        }
        if self
            .raster_tasks
            .get(&page)
            .is_some_and(|(w, _)| *w == width)
        {
            return;
        }
        self.raster_tasks.remove(&page);
        let generation = self.generation;
        let rasterizer = self.rasterizer.clone();
        let dark = self.dark;
        let executor = cx.background_executor().clone();
        // Debounce only when resizing/zooming an already-visible page, never
        // for a newly scrolled-in page or an initial pre-rasterized upgrade.
        let debounce = self.raster_images.get(&page).is_some_and(|(w, _)| *w != 0);
        let task = cx.spawn(async move |this, cx| {
            // Keep the existing image during resize/zoom bursts; only the latest
            // settled size should enter the native renderer's work queue.
            if debounce {
                executor.timer(std::time::Duration::from_millis(24)).await;
            }
            let owner = Arc::new(());
            let weak = Arc::downgrade(&owner);
            let result = executor
                .spawn(async move { rasterizer.render_while(doc, page, width, dark, weak) })
                .await;
            drop(owner);
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation
                    || this
                        .raster_tasks
                        .get(&page)
                        .is_none_or(|(w, _)| *w != width)
                {
                    return;
                }
                match result {
                    Ok(image) => {
                        this.raster_tasks.remove(&page);
                        this.raster_images.insert(page, (width, image));
                    }
                    // Keep the completed request until the page leaves the
                    // viewport, changes size or reloads. Retrying on every
                    // error notification creates an endless repaint loop.
                    Err(error) => this.set_status(format!("Rendering failed: {error:#}")),
                }
                cx.notify();
            });
        });
        self.raster_tasks.insert(page, (width, task));
    }

    fn local_offset(&self) -> [f32; 2] {
        if let Some(offset) = self.pending_offset {
            return offset;
        }
        let origin = self
            .geometry
            .as_ref()
            .map(|layout| layout.origin(self.page))
            .unwrap_or_default();
        [
            (f32::from(self.scroll.offset().x) + origin[0]) / self.display_width,
            (f32::from(self.scroll.offset().y) + origin[1]) / self.display_width,
        ]
    }

    fn begin_page_jump(&mut self) {
        if !self.config.animations {
            self.page_jump = None;
            return;
        }
        if let (Some((_, image)), Some(bounds)) = (
            self.raster_images.get(&self.page),
            self.page_bounds.get(&self.page),
        ) {
            self.page_jump = Some(PageJump {
                timeout: None,
                image: image.clone(),
                bounds: *bounds,
                fade: Transition::default(),
                created: std::time::Instant::now(),
            });
        }
    }

    /// The margin crop measured for the open document, if any.
    fn measured_span(&self) -> Option<[f32; 2]> {
        let doc = self.document.as_ref()?;
        self.text_span
            .as_ref()
            .filter(|(path, _)| *path == doc.path)
            .map(|(_, span)| *span)
    }

    /// Measure where ink sits on a sample of pages, once per loaded document.
    /// A reload (say, after LaTeX runs again) keeps the old crop until the new
    /// one arrives, so the page does not jump.
    fn measure_margins(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        if std::ptr::eq(self.span_measured.as_ptr(), Arc::as_ptr(&doc)) {
            return;
        }
        self.span_measured = Arc::downgrade(&doc);
        self.span_owner = Arc::new(());
        let owner = Arc::downgrade(&self.span_owner);
        let rasterizer = self.rasterizer.clone();
        let pages = omapdf::margins::sample_pages(doc.pages.len(), self.page);
        let executor = cx.background_executor().clone();
        self.span_task = Some(cx.spawn(async move |this, cx| {
            let measured = doc.clone();
            let spans = executor
                .spawn(async move { rasterizer.ink_spans(measured, pages, owner) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this
                    .document
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &doc))
                {
                    return;
                }
                match spans.map(|spans| omapdf::margins::document_span(&spans)) {
                    Ok(Some(span)) => {
                        if this.measured_span() != Some(span) {
                            this.begin_zoom();
                            this.text_span = Some((doc.path.clone(), span));
                            this.scroll_save_pending = true;
                        }
                    }
                    Ok(None) => this.set_status("No margins found to crop".into()),
                    Err(error) => this.set_status(format!("Cannot measure margins: {error:#}")),
                }
                cx.notify();
            });
        }));
    }

    fn begin_zoom(&mut self) {
        self.pinch_zoom = None;
        self.page_jump = None;
        if self.config.animations && self.display_width > 1. {
            self.zoom_transition
                .get_or_insert_with(|| Transition::settled(self.display_width));
        }
    }

    fn goto(&mut self, page: usize, record: bool, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else {
            return;
        };
        let page = page.min(doc.pages.len() - 1);
        if page == self.page {
            return;
        }
        if record && let Some(location) = self.location() {
            self.history.push(location);
        }
        self.close_visual_mark();
        self.begin_page_jump();
        self.pinch_zoom = None;
        self.zoom_transition = None;
        self.motion.cancel();
        self.animation_time = None;
        self.page = page;
        self.zoom_anchor = None;
        self.context_menu = None;
        self.tracking_scroll = false;
        self.generation += 1;
        self.raster_tasks.clear();
        self.image = None;
        self.rasters_dirty = true;
        self.selection = None;
        self.selection_page = None;
        self.selection_end_page = None;
        self.pending_offset = Some([0., 0.]);
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.persist();
        if self.helper.is_some()
            && let Some(location) = self.nearest_portal()
        {
            self.preview_location(location, cx);
        }
        cx.notify();
    }

    fn zoom_at_pointer(&mut self, factor: f32, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        self.begin_zoom();
        let local = [
            f32::from(pointer.x) - self.viewport_origin[0],
            f32::from(pointer.y) - self.viewport_origin[1],
        ];
        let local = if local[0] >= 0.
            && local[1] >= 0.
            && local[0] <= self.viewport_size[0]
            && local[1] <= self.viewport_size[1]
        {
            local
        } else {
            [self.viewport_size[0] / 2., self.viewport_size[1] / 2.]
        };
        let offset = self.scroll.offset();
        self.zoom_anchor = self.geometry.as_ref().and_then(|layout| {
            omapdf::zoom::Anchor::capture(
                layout,
                local,
                [f32::from(offset.x), f32::from(offset.y)],
                self.canvas_inset,
                self.page,
            )
        });
        // Start from the currently displayed fit width rather than a stale manual zoom value.
        self.zoom = (if self.fit {
            self.display_width / 800.
        } else {
            self.zoom
        } * factor)
            .clamp(0.2, 5.);
        self.fit = false;
        self.fit_height = false;
        self.smart_fit = false;
        self.motion.cancel();
        self.pending_offset = None;
        self.tracking_scroll = false;
        cx.notify();
    }

    fn pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        if matches!(event.phase, TouchPhase::Ended) {
            if self.pinch_zoom.take().is_some() {
                self.scroll_save_pending = true;
                cx.notify();
            }
            return;
        }
        if self.document.is_none()
            || self.pending_unlock.is_some()
            || self.region_mode
            || self.panel.is_some()
            || self.context_menu.is_some()
            || self.prompt.is_some()
            || self.layout_menu
        {
            self.pinch_zoom = None;
            return;
        }
        if matches!(event.phase, TouchPhase::Started) {
            self.zoom_at_pointer(1., event.position, cx);
            // Direct manipulation follows the fingers without easing or frame-dependent anchors.
            self.zoom_transition = None;
            self.pinch_zoom = Some(omapdf::zoom::PinchZoom::new(self.zoom));
        } else if let Some(pinch) = &mut self.pinch_zoom {
            self.zoom = pinch.update(event.scale);
            if let Some(anchor) = &mut self.zoom_anchor {
                anchor.move_to([
                    f32::from(event.position.x) - self.viewport_origin[0],
                    f32::from(event.position.y) - self.viewport_origin[1],
                ]);
            }
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn set_status(&mut self, message: String) {
        let shown = !matches!(message.as_str(), "Ready" | "");
        // The log keeps what the status bar said (errors included), once.
        if shown && message != self.status {
            log::info!(target: "thinread::status", "{message}");
        }
        self.status_since = shown.then(std::time::Instant::now);
        self.status = message;
    }

    fn reset_completion(&mut self) {
        self.completion_seed = None;
        self.completion_index = 0;
        self.completion_selected = false;
        self.menu_motions[4].cancel();
        self.completion_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
    }

    fn command_candidates(&self) -> Vec<omapdf::completion::Candidate> {
        omapdf::completion::candidates(
            self.completion_seed.as_deref().unwrap_or(&self.input.text),
            &self.command_history,
        )
    }

    fn accept_completion(&mut self, candidate: &omapdf::completion::Candidate) {
        let mut value = candidate.value.clone();
        let tail = omapdf::completion::active(&value);
        if (tail.split_once(' ').is_none() && omapdf::completion::usage(tail).is_some())
            || (tail.starts_with("set_preference ") && tail.split_whitespace().count() == 2)
        {
            value.push(' ');
        }
        self.input = TextBuffer::default();
        self.input.replace(None, &value, false);
    }

    fn command_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return false;
        }
        let candidates = self.command_candidates();
        let length = candidates.len();
        if matches!(key.key.as_str(), "up" | "down" | "tab") {
            if length == 0 {
                return true;
            }
            let backwards = key.key == "up" || (key.key == "tab" && key.modifiers.shift);
            if (key.key != "tab" && self.completion_selected) || self.completion_seed.is_some() {
                self.completion_index = if backwards {
                    (self.completion_index + length - 1) % length
                } else {
                    (self.completion_index + 1) % length
                };
            } else if backwards {
                self.completion_index = length - 1;
            }
            self.completion_selected = true;
            self.completion_index = self.completion_index.min(length - 1);
            if key.key == "tab" {
                self.completion_seed
                    .get_or_insert_with(|| self.input.text.clone());
                self.accept_completion(&candidates[self.completion_index]);
            }
            self.menu_motions[4].cancel();
            self.completion_scroll
                .scroll_to_item(self.completion_index, ScrollStrategy::Top);
            return true;
        }
        if key.key == "right"
            && self.input.selection.is_empty()
            && self.input.selection.end == self.input.text.len()
            && let Some(candidate) = candidates.get(self.completion_index)
            && candidate.value.starts_with(&self.input.text)
            && candidate.value != self.input.text
        {
            self.accept_completion(candidate);
            self.reset_completion();
            return true;
        }
        if key.key != "enter" {
            return false;
        }
        if self.input.text.trim().is_empty() && !self.completion_selected {
            return true;
        }
        let tail = omapdf::completion::active(&self.input.text);
        let exact = tail.split_once(' ').is_some() || omapdf::commands::COMMANDS.contains(&tail);
        if (self.completion_selected || !exact)
            && let Some(candidate) = candidates.get(self.completion_index)
        {
            self.accept_completion(candidate);
        }
        let tail = omapdf::completion::active(&self.input.text);
        if tail.split_once(' ').is_none() && omapdf::completion::usage(tail).is_some() {
            let end = self.input.text.len();
            self.input.selection = end..end;
            self.input.replace(None, " ", false);
            self.reset_completion();
            return true;
        }
        if let Some((command, argument)) = tail.split_once(' ')
            && omapdf::completion::usage(command).is_some()
            && (argument.trim().is_empty()
                || (command == "set_preference" && argument.split_whitespace().count() < 2))
        {
            self.reset_completion();
            return true;
        }
        self.command_history
            .retain(|value| value != &self.input.text);
        self.command_history.push(self.input.text.clone());
        if self.command_history.len() > 50 {
            self.command_history.remove(0);
        }
        cx.notify();
        false
    }

    /// The prompt's text after `prefix`, with its selection and a painted
    /// cursor, laid out so `input_mouse` can place the cursor under the
    /// pointer.
    fn input_text(&self, prefix: &str) -> AnyElement {
        let input = &self.input;
        let highlights = if input.selection.is_empty() {
            vec![]
        } else {
            vec![(
                prefix.len() + input.selection.start..prefix.len() + input.selection.end,
                HighlightStyle {
                    background_color: Some(rgb(self.appearance.selection).into()),
                    ..Default::default()
                },
            )]
        };
        let text = StyledText::new(format!("{prefix}{}", input.text)).with_highlights(highlights);
        let layout = text.layout().clone();
        *self.input_layout.borrow_mut() = Some(InputLayout {
            layout: layout.clone(),
            prefix: prefix.len(),
        });
        let caret = prefix.len() + input.head();
        let color = rgb(self.appearance.foreground);
        div()
            .relative()
            .child(text)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let height = layout.line_height();
                        let origin = layout.position_for_index(caret).unwrap_or(bounds.origin);
                        window.paint_quad(fill(Bounds::new(origin, size(px(1.5), height)), color));
                    },
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }

    /// The text offset under the pointer, if the prompt's text is drawn.
    fn input_offset(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.input_layout.borrow();
        let layout = layout.as_ref()?;
        let drawn = match layout.layout.index_for_position(position) {
            Ok(index) | Err(index) => index,
        };
        let offset = drawn
            .saturating_sub(layout.prefix)
            .min(self.input.text.len());
        let text = &self.input.text;
        Some(
            (0..=offset)
                .rev()
                .find(|i| text.is_char_boundary(*i))
                .unwrap_or(0),
        )
    }

    /// Mouse handling for a prompt's text field: click places the cursor,
    /// Shift+click and dragging select, a double click selects a word and a
    /// triple click everything.
    fn input_mouse<E: InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.prompt.is_none() || this.prompt == Some(Prompt::Password) {
                        return;
                    }
                    let Some(offset) = this.input_offset(event.position) else {
                        return;
                    };
                    this.focus.focus(window);
                    match event.click_count {
                        2 => this.input.select_word_at(offset),
                        3.. => this.input.select_all(),
                        _ => this.input.set_cursor(offset, event.modifiers.shift),
                    }
                    this.input_dragging = event.click_count < 2;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if !this.input_dragging {
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    this.input_dragging = false;
                    return;
                }
                if let Some(offset) = this.input_offset(event.position)
                    && offset != this.input.head()
                {
                    this.input.set_cursor(offset, true);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.input_dragging = false),
            )
    }

    fn command_box(&self, viewport_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let candidates = self.command_candidates();
        let count = candidates.len();
        let selected = self.completion_index.min(count.saturating_sub(1));
        let ghost =
            if self.input.selection.end == self.input.text.len() && self.input.marked.is_none() {
                candidates
                    .get(selected)
                    .and_then(|candidate| candidate.value.strip_prefix(&self.input.text))
                    .unwrap_or("")
                    .to_string()
            } else {
                String::new()
            };
        let tail = omapdf::completion::active(&self.input.text);
        let command = tail
            .split_once(' ')
            .map(|(command, _)| command)
            .unwrap_or(tail);
        let usage = omapdf::completion::usage(command).map(|args| format!("{command} {args}"));
        let entity = cx.entity();
        let focus = self.focus.clone();
        let theme = &self.appearance;
        div()
            .id("command-prompt")
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .absolute()
            .bottom(px(24.))
            .left(px((viewport_width - (viewport_width - 48.).min(600.)) / 2.))
            .w(px((viewport_width - 48.).min(600.)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(self.corner_radius(12.))
            .shadow_lg()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.panel))
            .text_sm()
            .when(count > 0, |view| {
                view.child(
                    uniform_list(
                        "command-suggestions",
                        count,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            range
                                .filter_map(|index| {
                                    let candidate = candidates.get(index)?.clone();
                                    let hover = this.appearance.surface;
                                    Some(
                                        div()
                                            .id(("command-candidate", index))
                                            .w_full()
                                            .h(px(32.))
                                            .px_3()
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .rounded(this.corner_radius(4.))
                                            .cursor_pointer()
                                            .when(index == selected, |view| {
                                                view.bg(rgb(this.appearance.selection))
                                            })
                                            .hover(move |style| style.bg(rgb(hover)))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_ellipsis()
                                                    .child(candidate.label.clone()),
                                            )
                                            .child(
                                                div()
                                                    .max_w(px(260.))
                                                    .min_w_0()
                                                    .text_ellipsis()
                                                    .text_xs()
                                                    .text_color(rgb(this.appearance.muted))
                                                    .child(candidate.detail.clone()),
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.accept_completion(&candidate);
                                                this.reset_completion();
                                                this.focus.focus(window);
                                                cx.notify();
                                            })),
                                    )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(self.completion_scroll.clone())
                    .h(px(count.min(6) as f32 * 32.))
                    .mx_2()
                    .mt_2(),
                )
            })
            .when(count == 0, |view| {
                view.child(
                    div()
                        .px_4()
                        .pt_3()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child(
                            usage
                                .clone()
                                .unwrap_or_else(|| "No matching commands".into()),
                        ),
                )
            })
            .child(
                Self::input_mouse(div().id("command-input"), cx)
                    .relative()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .cursor_text()
                    .child(div().mr_2().text_color(rgb(theme.accent)).child(":"))
                    .child(
                        div()
                            .text_color(rgb(theme.foreground))
                            .child(self.input_text("")),
                    )
                    .child(div().text_color(rgb(theme.muted)).child(ghost))
                    .child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |_, bounds, window, cx| {
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, entity.clone()),
                                    cx,
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .pb_2()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child("↑↓ select · Tab complete · Enter run")
                    .child(if count > 0 {
                        format!("{} / {}", selected + 1, count)
                    } else {
                        String::new()
                    }),
            )
            .into_any_element()
    }

    fn menu_handles(&self) -> [ScrollHandle; 5] {
        [
            self.settings_scroll.clone(),
            self.panel_scroll.0.borrow().base_handle.clone(),
            self.search_scroll.0.borrow().base_handle.clone(),
            self.context_scroll.clone(),
            self.completion_scroll.0.borrow().base_handle.clone(),
        ]
    }

    fn menu_wheel(&mut self, event: &ScrollWheelEvent, window: &Window, cx: &mut Context<Self>) {
        let index = if self.context_menu.is_some() {
            Some(3)
        } else if self.prompt == Some(Prompt::Command) {
            Some(4)
        } else {
            self.panel.map(|panel| match panel {
                Panel::Settings => 0,
                Panel::Search => 2,
                _ => 1,
            })
        };
        let Some(index) = index else {
            return;
        };
        let handle = self.menu_handles()[index].clone();
        // Consume modal wheel input even at its edges, so it cannot reach the document.
        cx.stop_propagation();
        if !handle.bounds().contains(&event.position) {
            return;
        }
        let delta = event.delta.pixel_delta(px(20.));
        let precise = event.delta.precise();
        let distance = f32::from(delta.y)
            * if precise {
                1.
            } else {
                self.config.wheel_multiplier
            };
        let offset = handle.offset();
        let current = f32::from(offset.y);
        let limit = f32::from(handle.max_offset().height);
        if precise || !self.config.smooth_scroll || !self.config.animations {
            self.menu_motions[index].cancel();
            handle.set_offset(point(offset.x, px((current + distance).clamp(-limit, 0.))));
        } else {
            if self.menu_offsets[index].is_some_and(|last| (last - current).abs() > 0.5) {
                self.menu_motions[index].cancel();
            }
            self.menu_motions[index].set_response(self.config.scroll_response);
            self.menu_motions[index].classic_wheel_glide = self.config.wheel_scroll_glide;
            self.menu_motions[index].queue_wheel(current, distance, limit);
            self.menu_offsets[index] = Some(current);
            self.menu_time.get_or_insert_with(std::time::Instant::now);
            self.request_scroll_frame(window, cx);
        }
        cx.notify();
    }

    fn animate_menus(&mut self, now: std::time::Instant, window: &Window, cx: &Context<Self>) {
        let elapsed = self
            .menu_time
            .replace(now)
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(1. / 60.);
        let active = if self.context_menu.is_some() {
            Some(3)
        } else if self.prompt == Some(Prompt::Command) {
            Some(4)
        } else {
            self.panel.map(|panel| match panel {
                Panel::Settings => 0,
                Panel::Search => 2,
                _ => 1,
            })
        };
        for (index, handle) in self.menu_handles().into_iter().enumerate() {
            let motion = &mut self.menu_motions[index];
            let offset = handle.offset();
            let current = f32::from(offset.y);
            if active != Some(index)
                || self.menu_offsets[index].is_some_and(|last| (last - current).abs() > 0.5)
            {
                motion.cancel();
            }
            if motion.target.is_some() {
                let next = if self.config.animations && self.config.smooth_scroll {
                    motion.step(current, elapsed, f32::from(handle.max_offset().height))
                } else {
                    let target = motion.target.unwrap();
                    motion.cancel();
                    target
                };
                handle.set_offset(point(offset.x, px(next)));
                self.menu_offsets[index] = Some(next);
            }
        }
        if self
            .menu_motions
            .iter()
            .any(|motion| motion.target.is_some())
        {
            self.request_scroll_frame(window, cx);
        } else {
            self.menu_time = None;
        }
    }

    fn wheel(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.pinch_zoom.is_some() {
            cx.stop_propagation();
            return;
        }
        self.context_menu = None;
        let delta = event.delta.pixel_delta(px(20.));
        if ctrl_held(&event.modifiers) {
            if delta.y != px(0.) {
                let exponent = if event.delta.precise() {
                    (f32::from(delta.y) / 100.).clamp(-1., 1.)
                } else {
                    f32::from(delta.y).signum()
                };
                self.zoom_at_pointer(self.config.zoom_factor.powf(exponent), event.position, cx);
            }
            cx.stop_propagation();
            return;
        }
        let distance =
            if self.config.layout == LayoutMode::Horizontal && delta.x.abs() > delta.y.abs() {
                delta.x
            } else {
                delta.y
            };
        if distance != px(0.)
            && self.visual_scroll
            && (self.visual_mark.is_some() || self.visual_task.is_some())
        {
            self.move_visual(if distance < px(0.) { 1 } else { -1 }, None, cx);
            cx.stop_propagation();
            return;
        }
        if distance != px(0.) {
            let precise = event.delta.precise();
            self.scroll_input(
                f32::from(distance)
                    * if precise {
                        1.
                    } else {
                        self.config.wheel_multiplier
                    },
                self.config.smooth_scroll && !precise,
                !precise,
                window,
                cx,
            );
            cx.stop_propagation();
        }
    }

    fn scroll_by(&mut self, distance: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll_input(distance, self.config.smooth_scroll, false, window, cx);
    }
    fn scroll_input(
        &mut self,
        distance: f32,
        animate: bool,
        wheel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading || self.document.is_none() {
            return;
        }
        self.page_jump = None;
        if self.zoom_transition.take().is_some() {
            // A fresh scroll gesture interrupts scaling at the displayed size;
            // the old zoom anchor must not fight the new scroll offset.
            self.zoom = (self.display_width / 800.).clamp(0.2, 5.);
            self.fit = false;
            self.fit_height = false;
            self.smart_fit = false;
            self.zoom_anchor = None;
            self.pending_offset = None;
            self.scroll_save_pending = true;
        }
        let horizontal = self.config.layout == LayoutMode::Horizontal;
        let current = f32::from(if horizontal {
            self.scroll.offset().x
        } else {
            self.scroll.offset().y
        });
        let limit = f32::from(if horizontal {
            self.scroll.max_offset().width
        } else {
            self.scroll.max_offset().height
        })
        .max(0.);
        let at_edge = if distance < 0. {
            current <= -limit + 0.5
        } else {
            current >= -0.5
        };
        if !self.config.layout.continuous()
            && at_edge
            && self.motion.target.is_none()
            && self.image.is_some()
        {
            let last = self.document.as_ref().unwrap().pages.len() - 1;
            if distance < 0. && self.page < last {
                self.goto(
                    self.page.saturating_add(self.config.layout.step()),
                    false,
                    cx,
                );
                return;
            }
            if distance > 0. && self.page > 0 {
                self.goto(
                    self.page.saturating_sub(self.config.layout.step()),
                    false,
                    cx,
                );
                // Applied after the destination page has been laid out.
                self.pending_offset = Some([0., -10000.]);
                return;
            }
        }
        let idle = self.motion.target.is_none();
        if !animate {
            self.motion.cancel();
        }
        let queued = if wheel {
            self.motion.classic_wheel_glide = self.config.wheel_scroll_glide;
            self.motion.queue_wheel(current, distance, limit)
        } else {
            self.motion.queue(current, distance, limit)
        };
        if queued {
            self.tracking_scroll = true;
            if animate {
                if idle {
                    self.animation_time = Some(std::time::Instant::now());
                }
                self.request_scroll_frame(window, cx);
            } else {
                let target = self.motion.target.unwrap();
                self.motion.cancel();
                let offset = self.scroll.offset();
                self.scroll.set_offset(if horizontal {
                    point(px(target), offset.y)
                } else {
                    point(offset.x, px(target))
                });
            }
            cx.notify();
        }
    }

    fn scrollbar_metrics(&self) -> (bool, f32, f32, f32, f32) {
        let horizontal = self.config.layout == LayoutMode::Horizontal;
        let length = self.viewport_size[if horizontal { 0 } else { 1 }].max(1.);
        let limit = f32::from(if horizontal {
            self.scroll.max_offset().width
        } else {
            self.scroll.max_offset().height
        })
        .max(0.);
        let thumb = (length * length / (length + limit)).max(28.).min(length);
        let offset = self.scroll.offset();
        let current = -f32::from(if horizontal { offset.x } else { offset.y });
        let position = if limit > 0. {
            current.clamp(0., limit) / limit * (length - thumb)
        } else {
            0.
        };
        (horizontal, length, thumb, position, limit)
    }

    fn drag_scrollbar(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(grab) = self.scrollbar_grab else {
            return;
        };
        let (horizontal, length, thumb, _, limit) = self.scrollbar_metrics();
        let coordinate = if horizontal {
            f32::from(pointer.x) - self.viewport_origin[0]
        } else {
            f32::from(pointer.y) - self.viewport_origin[1]
        };
        let fraction = ((coordinate - grab) / (length - thumb).max(1.)).clamp(0., 1.);
        let offset = self.scroll.offset();
        self.motion.cancel();
        self.scroll.set_offset(if horizontal {
            point(px(-fraction * limit), offset.y)
        } else {
            point(offset.x, px(-fraction * limit))
        });
        self.tracking_scroll = true;
        self.scroll_save_pending = true;
        cx.notify();
    }

    fn page_edge(&mut self, horizontal: bool, end: bool) {
        let Some(doc) = &self.document else {
            return;
        };
        let layout = PageLayout::new(
            &doc.pages,
            self.config.layout,
            self.page,
            self.display_width,
            16.,
        );
        let Some(page) = layout.pages.iter().find(|page| page.page == self.page) else {
            return;
        };
        let mut offset = self.local_offset();
        let extent = if horizontal { page.width } else { page.height };
        let viewport = f32::from(if horizontal {
            self.scroll.bounds().size.width
        } else {
            self.scroll.bounds().size.height
        });
        offset[if horizontal { 0 } else { 1 }] = if end {
            -(extent - viewport).max(0.) / self.display_width
        } else {
            0.
        };
        self.pending_offset = Some(offset);
        self.tracking_scroll = false;
        self.motion.cancel();
    }

    /// Opacity of the corner label that stands in for the hidden toolbar: it
    /// appears when the page or zoom changes and fades out after a moment.
    /// Whether the pointer is at the edge where the scrollbar lives.
    fn near_scrollbar(&self, position: Point<Pixels>) -> bool {
        let [left, top] = self.viewport_origin;
        let [width, height] = self.viewport_size;
        let (x, y) = (f32::from(position.x) - left, f32::from(position.y) - top);
        let inside = (0. ..=width).contains(&x) && (0. ..=height).contains(&y);
        inside
            && if self.config.layout == LayoutMode::Horizontal {
                y >= height - 20.
            } else {
                x >= width - 20.
            }
    }

    /// The scrollbar's opacity: shown while scrolling, dragging or with the
    /// pointer at the edge, then faded out. Schedules the frames it needs.
    fn scrollbar_opacity(&mut self, window: &Window, cx: &mut Context<Self>) -> f32 {
        let now = std::time::Instant::now();
        let offset = self.scroll.offset();
        let offset = [f32::from(offset.x), f32::from(offset.y)];
        if offset != self.scrollbar_offset {
            self.scrollbar_offset = offset;
            self.scrollbar_seen = Some(now);
        }
        if self.scrollbar_grab.is_some() || self.near_scrollbar(window.mouse_position()) {
            self.scrollbar_seen = Some(now);
        }
        let Some(seen) = self.scrollbar_seen else {
            return 0.;
        };
        let elapsed = now.duration_since(seen).as_secs_f32();
        let opacity = flash_opacity(elapsed);
        if opacity == 0. {
            self.scrollbar_seen = None;
        } else if elapsed < FLASH_HOLD {
            // Sleep until the fade starts rather than drawing every frame.
            let fade = seen + std::time::Duration::from_secs_f32(FLASH_HOLD);
            if self
                .scrollbar_wake
                .as_ref()
                .is_none_or(|(at, _)| *at > fade || fade.duration_since(*at).as_millis() > 100)
            {
                let executor = cx.background_executor().clone();
                let delay = fade.saturating_duration_since(now);
                let task = cx.spawn(async move |this, cx| {
                    executor.timer(delay).await;
                    let _ = this.update(cx, |this, cx| {
                        this.scrollbar_wake = None;
                        cx.notify();
                    });
                });
                self.scrollbar_wake = Some((fade, task));
            }
        } else {
            self.ui_animating = true;
            self.request_scroll_frame(window, cx);
        }
        opacity
    }

    fn request_scroll_frame(&mut self, window: &Window, cx: &Context<Self>) {
        if self.animation_frame_pending {
            return;
        }
        self.animation_frame_pending = true;
        let reader = cx.weak_entity();
        // GPUI's request_animation_frame() looks up the currently painted view.
        // Input dispatch and Render::render have no such view on its paint stack.
        // Schedule using this reader's explicit identity instead.
        window.on_next_frame(move |_, cx| {
            let _ = reader.update(cx, |reader, cx| {
                reader.animation_frame_pending = false;
                if reader.motion.target.is_some()
                    || reader.menu_motions.iter().any(|m| m.target.is_some())
                    || reader.ui_animating
                {
                    cx.notify();
                }
            });
        });
    }

    fn restore(&mut self, location: Location, cx: &mut Context<Self>) {
        self.begin_page_jump();
        self.zoom = location.zoom.clamp(0.2, 5.);
        self.fit = location.fit;
        if self
            .document
            .as_ref()
            .is_some_and(|doc| doc.id == location.document)
        {
            self.goto(location.page, false, cx);
            self.pending_offset = Some(location.offset);
        } else if let Some(path) = self.library.document_path(&location.document) {
            self.suppress_open_history = true;
            self.restore_target = Some(location.clone());
            self.open(path, Some(location.page), cx);
        }
    }

    fn prompt(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.finish_file_prompt();
        if prompt == Prompt::Command {
            self.panel = None;
            self.context_menu = None;
            self.layout_menu = false;
        }
        self.prompt = Some(prompt);
        self.reset_completion();
        self.input = TextBuffer {
            multiline: matches!(prompt, Prompt::Ask | Prompt::AskNew | Prompt::HighlightNote),
            ..Default::default()
        };
        cx.notify();
    }

    fn search_options(&self) -> omapdf::search::Options {
        omapdf::search::Options {
            case_sensitive: self.search_case,
            whole_word: self.search_words,
            regex: self.regex_search,
        }
    }
    fn begin_search(&mut self, cx: &mut Context<Self>) {
        self.panel = Some(Panel::Search);
        self.prompt = Some(Prompt::Search);
        self.input = TextBuffer::default();
        self.input.replace(None, &self.query, false);
        self.input.selection = 0..self.input.text.len();
        cx.notify();
    }
    fn apply_search(
        &mut self,
        result: anyhow::Result<Vec<omapdf::search::Hit>>,
        jump: bool,
        cx: &mut Context<Self>,
    ) {
        self.search_busy = false;
        let jump = std::mem::take(&mut self.search_jump_pending) || jump;
        self.search_error = None;
        match result {
            Ok(matches) => {
                self.matches = matches;
                self.match_index = self
                    .matches
                    .iter()
                    .position(|(page, _, _)| *page >= self.page)
                    .unwrap_or(0);
                self.search_scroll
                    .scroll_to_item(self.match_index, ScrollStrategy::Center);
                if jump && !self.query.trim().is_empty() {
                    self.search_committed = true;
                    self.jump_match(cx);
                } else if self.panel != Some(Panel::Search) {
                    self.set_status(format!("{} matches", self.matches.len()));
                }
            }
            Err(error) => {
                self.matches.clear();
                self.search_error = Some(error.to_string());
                self.set_status("Invalid search pattern".into());
            }
        }
        cx.notify();
    }
    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        if self.prompt == Some(Prompt::Search) {
            self.input = TextBuffer::default();
            self.input.replace(None, &self.query, false);
        }
        self.panel = Some(Panel::Search);
        self.panel_filter.clear();
        self.start_search(true, cx);
    }
    fn live_search(&mut self, cx: &mut Context<Self>) {
        self.query = self.input.text.clone();
        self.start_search(false, cx);
    }
    fn start_search(&mut self, committed: bool, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else {
            return;
        };
        let query = self.query.clone();
        self.region_selection = None;
        self.selection = None;
        self.search_committed = false;
        self.search_jump_pending = false;
        self.search_generation += 1;
        let generation = self.search_generation;
        self.matches.clear();
        self.search_error = None;
        self.search_busy = !query.trim().is_empty();
        self.search_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.search_task = None;
        if !self.search_busy {
            cx.notify();
            return;
        }
        let options = self.search_options();
        let executor = cx.background_executor().clone();
        self.search_cancel = Default::default();
        let cancel = self.search_cancel.clone();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            if !committed {
                executor.timer(std::time::Duration::from_millis(120)).await;
            }
            let result = executor
                .spawn(
                    async move { omapdf::search::find_until(&document, &query, options, &cancel) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if generation == this.search_generation {
                    this.apply_search(result, committed, cx);
                }
            });
        }));
        cx.notify();
    }
    fn jump_match(&mut self, cx: &mut Context<Self>) {
        self.begin_page_jump();
        self.search_scroll
            .scroll_to_item(self.match_index, ScrollStrategy::Center);
        if let Some(&(page, start, end)) = self.matches.get(self.match_index) {
            self.goto(page, true, cx);
            self.region_selection = None;
            self.selection_end_page = None;
            self.selection = Some((start, end.saturating_sub(1)));
            self.selection_page = Some(page);
            self.focus_word(start);
            if self.panel != Some(Panel::Search) {
                self.set_status(format!(
                    "Match {} / {}",
                    self.match_index + 1,
                    self.matches.len()
                ));
            }
        } else if self.panel != Some(Panel::Search) {
            self.set_status("No matches".into());
        }
        cx.notify();
    }

    /// Ctrl+click on a PDF compiled with SyncTeX: open the clicked word's
    /// source in the editor. False when the document has no SyncTeX data.
    fn synctex_inverse(
        &mut self,
        page: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        if doc.djvu.is_some() || !omapdf::synctex::available(&doc.path) {
            return false;
        }
        let Some(point) = self.page_point(page, position) else {
            return false;
        };
        let reply = omapdf::synctex::inverse(doc, page, point);
        let command = self
            .inverse_editor
            .clone()
            .unwrap_or_else(|| self.config.value("inverse_search_command"));
        cx.spawn(async move |this, cx| {
            let opened = reply
                .recv_async()
                .await
                .unwrap_or_else(|| Err(anyhow::anyhow!("SyncTeX stopped")))
                .and_then(|source| omapdf::synctex::open_in_editor(&command, &source));
            if let Err(error) = opened {
                let _ = this.update(cx, |this, cx| {
                    this.set_status(format!("{error:#}"));
                    cx.notify();
                });
            }
        })
        .detach();
        true
    }

    /// `synctex_forward LINE:COLUMN:FILE`: show and highlight where a TeX
    /// source position appears in the PDF.
    fn synctex_forward(&mut self, argument: &str, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else {
            self.set_status("SyncTeX: no document is open".into());
            return;
        };
        let source = match omapdf::synctex::parse_forward(argument) {
            Ok(source) => source,
            Err(error) => {
                self.set_status(format!("Usage: synctex_forward LINE:COLUMN:FILE ({error})"));
                return;
            }
        };
        let id = doc.id.clone();
        let reply = omapdf::synctex::forward(doc, source);
        cx.spawn(async move |this, cx| {
            let target = reply
                .recv_async()
                .await
                .unwrap_or_else(|| Err(anyhow::anyhow!("SyncTeX stopped")));
            let _ = this.update(cx, |this, cx| {
                // The document may have reloaded meanwhile; its words would differ.
                if this.document.as_ref().is_none_or(|doc| doc.id != id) {
                    return;
                }
                match target {
                    Ok(target) => {
                        this.goto(target.page, true, cx);
                        this.selection_page = Some(target.page);
                        this.selection_end_page = None;
                        this.selection = target.words;
                        this.sync_glyphs =
                            target
                                .words
                                .filter(|_| !target.glyphs.is_empty())
                                .map(|words| SyncGlyphs {
                                    document: id.clone(),
                                    page: target.page,
                                    words,
                                    rects: target.glyphs.clone(),
                                });
                        this.focus_rect(target.page, target.rect);
                        if let Some(note) = target.note {
                            this.set_status(note);
                        }
                    }
                    Err(error) => this.set_status(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `show_words PAGE WORDS`: select a passage and scroll to it.
    fn show_words(&mut self, argument: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            self.set_status("Open a document first".into());
            return;
        };
        let (page, words) = argument.trim().split_once(' ').unwrap_or_default();
        let passage = omapdf::selection::Passage::parse(page.parse().unwrap_or(0), words);
        let passage = match passage {
            Ok(passage) => passage,
            Err(error) => {
                self.set_status(format!("Usage: show_words PAGE WORDS ({error})"));
                return;
            }
        };
        let id = doc.id.clone();
        let cancel = self.index_cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let span = passage.span(&doc, &cancel)?;
            anyhow::Ok((span, span.extract(&doc, &cancel)?))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                // The document may have reloaded meanwhile; its words would differ.
                if this.document.as_ref().is_none_or(|doc| doc.id != id) {
                    return;
                }
                let place = result.map(|(span, fragments)| {
                    let rect = fragments.first()?.rects.first().copied()?;
                    Some((span, rect))
                });
                match place {
                    Ok(Some((span, rect))) => {
                        let (first, last) = span.endpoints();
                        this.goto(first.page, true, cx);
                        this.region_selection = None;
                        this.selection_page = Some(first.page);
                        this.selection_end_page = (last.page != first.page).then_some(last.page);
                        this.selection = Some((first.word, last.word));
                        this.focus_rect(first.page, rect);
                    }
                    Ok(None) => this.set_status("The passage has no text".into()),
                    Err(error) => this.set_status(format!("Passage: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Scroll so `rect` on `page` sits 40% down the viewport.
    fn focus_rect(&mut self, page: usize, rect: omapdf::document::Rect) {
        let Some(content) = self.document.as_ref().and_then(|doc| doc.pages.get(page)) else {
            return;
        };
        let display = self
            .geometry
            .as_ref()
            .and_then(|layout| layout.pages.iter().find(|p| p.page == page))
            .map(|p| p.width)
            .unwrap_or(self.display_width);
        let factor = display / content.width / self.display_width;
        let center = self.viewport_size[1] * 0.4 / self.display_width;
        self.tracking_scroll = false;
        self.pending_offset = Some([
            if self.config.layout == LayoutMode::Horizontal {
                -(rect.x * factor - 0.12).max(0.)
            } else {
                0.
            },
            -(rect.y * factor - center).max(0.),
        ]);
    }

    fn focus_word(&mut self, index: usize) {
        if let Some(page) = self
            .document
            .as_ref()
            .and_then(|doc| doc.pages.get(self.page))
            && let Some(word) = page.words.get(index)
        {
            let display = self
                .geometry
                .as_ref()
                .and_then(|layout| layout.pages.iter().find(|p| p.page == self.page))
                .map(|p| p.width)
                .unwrap_or(self.display_width);
            let factor = display / page.width / self.display_width;
            self.tracking_scroll = false;
            self.pending_offset = Some([
                if self.config.layout == LayoutMode::Horizontal {
                    -(word.rect.x * factor - 0.12).max(0.)
                } else {
                    0.
                },
                -(word.rect.y * factor - 0.08).max(0.),
            ]);
        }
    }

    fn begin_region(&mut self, action: RegionAction, cx: &mut Context<Self>) {
        if self.loading {
            self.set_status("Wait for the document to open".into());
            return;
        }
        if self.document.is_none() {
            self.set_status("Open a document first".into());
            return;
        }
        self.motion.cancel();
        self.tracking_scroll = false;
        self.pinch_zoom = None;
        self.zoom_transition = None;
        self.search_generation += 1;
        self.search_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.search_task = None;
        self.search_busy = false;
        self.search_jump_pending = false;
        self.close_visual_mark();
        self.close_preview();
        self.panel = None;
        self.context_menu = None;
        self.layout_menu = false;
        self.prompt = None;
        self.selection = None;
        self.selecting = false;
        self.region_selection = None;
        self.region_drag = None;
        self.region_action = action;
        self.region_mode = true;
        self.set_status("Drag an area of the visible pages · Escape cancels".into());
        cx.notify();
    }

    fn region_plan(
        &self,
        end: Point<Pixels>,
        density: f32,
    ) -> anyhow::Result<omapdf::region::Region> {
        use omapdf::{
            document::Rect,
            region::{Placement, Region},
        };
        let doc = self
            .document
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No document"))?;
        let start = self
            .region_drag
            .ok_or_else(|| anyhow::anyhow!("Drag a document area"))?
            .0;
        let pages = self
            .page_bounds
            .iter()
            .filter_map(|(index, bounds)| {
                Some(Placement {
                    page: *index,
                    bounds: Rect {
                        x: f32::from(bounds.origin.x),
                        y: f32::from(bounds.origin.y),
                        width: f32::from(bounds.size.width),
                        height: f32::from(bounds.size.height),
                    },
                    size: [doc.pages.get(*index)?.width, doc.pages.get(*index)?.height],
                })
            })
            .collect::<Vec<_>>();
        Region::select(
            start,
            [f32::from(end.x), f32::from(end.y)],
            Rect {
                x: self.viewport_origin[0],
                y: self.viewport_origin[1],
                width: self.viewport_size[0],
                height: self.viewport_size[1],
            },
            density,
            self.appearance.background,
            &pages,
        )
    }

    fn finish_region(&mut self, end: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.region_drag.is_none() {
            return;
        }
        match self.region_plan(end, window.scale_factor()) {
            Ok(mut region) => {
                let doc = self.document.as_ref().unwrap();
                // Capture saved markup and search overlays, excluding the selection border.
                for slice in &mut region.slices {
                    let bounds = &self.page_bounds[&slice.page];
                    let scale = f32::from(bounds.size.width) / doc.pages[slice.page].width;
                    let mut paint = |mut rect: omapdf::document::Rect, color: u32| {
                        rect.x -= 1.5 / scale;
                        rect.y -= 0.75 / scale;
                        rect.width += 3. / scale;
                        rect.height += 1.5 / scale;
                        slice.overlays.push(omapdf::region::Overlay {
                            rect,
                            color: (color & 0xffffff00) | (color & 255).min(85),
                        });
                    };
                    let overlays = self.overlays.get_mut();
                    if self.show_highlights {
                        for &(kind, rect) in overlays.saved(slice.page) {
                            paint(
                                rect,
                                self.config.highlight_colors[(kind.to_ascii_lowercase() as usize)
                                    .saturating_sub('a' as usize)
                                    % 26],
                            );
                        }
                    }
                    let start = self.matches.partition_point(|m| m.0 < slice.page);
                    let end = self.matches.partition_point(|m| m.0 <= slice.page);
                    let (_, matched) = overlays.transient(
                        slice.page,
                        &doc.pages[slice.page].words,
                        None,
                        &self.matches[start..end],
                        self.search_generation,
                        self.show_highlights,
                    );
                    for &rect in matched {
                        paint(rect, self.config.search_color);
                    }
                }
                self.region_selection = Some((doc.id.clone(), region));
                self.region_mode = false;
                self.region_drag = None;
                let action = std::mem::take(&mut self.region_action);
                if matches!(action, RegionAction::Select) {
                    self.set_status(keys(
                        "Area selected · Ctrl+C copies an image · Escape clears",
                    ));
                } else {
                    self.capture_region(action, cx);
                }
            }
            Err(error) => {
                self.region_drag = None;
                self.region_selection = None;
                self.set_status(error.to_string());
            }
        }
        cx.notify();
    }

    fn capture_region(&mut self, action: RegionAction, cx: &mut Context<Self>) {
        let Some((id, region)) = self.region_selection.clone() else {
            self.begin_region(action, cx);
            return;
        };
        let Some(doc) = self.document.clone().filter(|doc| doc.id == id) else {
            self.region_selection = None;
            return;
        };
        let renderer = self.rasterizer.clone();
        let dark = self.dark;
        let generation = self.open_generation;
        self.annotation_busy += 1;
        self.set_status("Rendering selected image…".into());
        let destination = if let RegionAction::Export(path) = action {
            Some(path)
        } else {
            None
        };
        let task = cx.background_executor().spawn(async move {
            let bytes = region.render(doc, &renderer, dark)?;
            if let Some(path) = &destination {
                omapdf::region::write(path, &bytes)?;
            }
            Ok::<_, anyhow::Error>((bytes, destination))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.annotation_busy = this.annotation_busy.saturating_sub(1);
                if this.open_generation != generation {
                    return;
                }
                match result {
                    Ok((bytes, Some(path))) => {
                        drop(bytes);
                        this.set_status(format!("Image saved to {}", path.display()));
                    }
                    Ok((bytes, None)) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                            ImageFormat::Png,
                            bytes,
                        )));
                        this.set_status("Copied image".into());
                    }
                    Err(error) => this.set_status(format!("Image capture: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `ask_ai`: take what the question is about now (a selected area, the
    /// selected text, else the current page), then ask for the question,
    /// unless the command came with one or the script's program asks for it.
    fn begin_ask(&mut self, new_chat: bool, question: &str, cx: &mut Context<Self>) {
        // Say that the script is missing before a question is typed.
        if self.ask_script().is_none() {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            self.set_status("Open a document first".into());
            return;
        };
        let subject = if let Some((_, region)) = self
            .region_selection
            .clone()
            .filter(|(id, _)| *id == doc.id)
        {
            AskSubject::Area(region)
        } else if let Some(span) = self.text_span() {
            AskSubject::Text(span)
        } else {
            AskSubject::Page(self.page)
        };
        self.ask_draft = Some(AskDraft {
            document: doc.id.clone(),
            subject,
            new_chat,
        });
        if question.trim().is_empty() && self.config.ask_question {
            self.prompt(
                if new_chat {
                    Prompt::AskNew
                } else {
                    Prompt::Ask
                },
                cx,
            );
            let unsent = std::mem::take(&mut self.ask_unsent);
            self.input.replace(None, &unsent, false);
        } else {
            self.send_ask(question.to_string(), cx);
        }
    }

    /// Gather the text (and image) of the question's subject in the
    /// background and hand it to the Ask AI script.
    fn send_ask(&mut self, question: String, cx: &mut Context<Self>) {
        let Some(draft) = self.ask_draft.take() else {
            return;
        };
        let Some(doc) = self.document.clone().filter(|doc| doc.id == draft.document) else {
            self.set_status("The document changed; ask again".into());
            return;
        };
        let typed = question.clone();
        let question = match question.trim() {
            "" if !self.config.ask_question => String::new(),
            "" if matches!(draft.subject, AskSubject::Page(_)) => "Explain this page.".to_string(),
            "" => "Explain this.".to_string(),
            question => question.to_string(),
        };
        let Some(script) = self.ask_script() else {
            return;
        };
        let instructions = omapdf::ask::instructions(self.config.directory.as_deref());
        let highlights: Vec<Vec<_>> = self
            .library
            .read()
            .documents
            .get(&doc.id)
            .map(|state| {
                let groups = state.highlight_groups().into_iter();
                groups
                    .map(|parts| parts.into_iter().cloned().collect())
                    .collect()
            })
            .unwrap_or_default();
        let renderer = self.rasterizer.clone();
        let cancel = self.index_cancel.clone();
        let new_chat = draft.new_chat;
        self.set_status(if question.is_empty() {
            "Opening Ask AI…".into()
        } else {
            "Asking AI…".into()
        });
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let words = match &draft.subject {
                AskSubject::Text(span) => Some(span.words()),
                _ => None,
            };
            let start = match &draft.subject {
                AskSubject::Text(span) => Some(span.endpoints().0),
                _ => None,
            };
            let area = match &draft.subject {
                AskSubject::Area(region) => region
                    .slices
                    .iter()
                    .min_by_key(|slice| slice.page)
                    .map(|slice| slice.source),
                _ => None,
            };
            let (first, last, selection, image) = match draft.subject {
                AskSubject::Text(span) => {
                    let fragments = span.extract(&doc, &cancel)?;
                    let first = fragments.first().map_or(0, |fragment| fragment.page);
                    let last = fragments.last().map_or(first, |fragment| fragment.page);
                    let text = omapdf::selection::text(&fragments);
                    (first, last, Some(text), None)
                }
                AskSubject::Area(region) => {
                    let pages = region.slices.iter().map(|slice| slice.page);
                    let first = pages.clone().min().unwrap_or(0);
                    let last = pages.max().unwrap_or(first);
                    let text = omapdf::ask::region_text(&doc, &region, &cancel)?;
                    let png = region.render(doc.clone(), &renderer, false)?;
                    (
                        first,
                        last,
                        Some(text).filter(|text| !text.trim().is_empty()),
                        Some(png),
                    )
                }
                AskSubject::Page(page) => (page, page, None, None),
            };
            let context = omapdf::ask::page_text(&doc, first, &cancel)?;
            let context_lines = omapdf::ask::page_lines(&doc, first, &cancel)?;
            // A scanned page with no text layer goes as a picture.
            let image = match image {
                None if selection.is_none() && context.trim().is_empty() => {
                    Some(omapdf::ask::page_region(&doc, first, 1600)?.render(
                        doc.clone(),
                        &renderer,
                        false,
                    )?)
                }
                image => image,
            };
            let file = std::path::absolute(&doc.path).unwrap_or_else(|_| doc.path.clone());
            // For the assistant to search: the LaTeX source, or else the
            // whole book's text. A question still goes without the text if it
            // cannot be written.
            let source_file = omapdf::ask::source_file(&file);
            let book_text = if source_file.is_some() {
                omapdf::ask::BookText::Unknown
            } else {
                omapdf::ask::ask_dir()
                    .and_then(|dir| omapdf::ask::book_text(&doc, &dir, &cancel))
                    .unwrap_or_else(|error| {
                        log::warn!("Ask AI: no text file for the book: {error:#}");
                        omapdf::ask::BookText::Unknown
                    })
            };
            let place = omapdf::book_notes::Place::new(&doc, first, start, area);
            let notes_file = omapdf::ask::ask_dir()
                .and_then(|dir| omapdf::book_notes::write(&doc, &highlights, &dir, &cancel))
                .unwrap_or_else(|error| {
                    log::warn!("Ask AI: no contents and highlights file: {error:#}");
                    None
                });
            let request = omapdf::ask::Request {
                version: 1,
                file,
                page: first + 1,
                last_page: (last != first).then_some(last + 1),
                words,
                question,
                new_chat,
                selection,
                context_lines: (!context.trim().is_empty()).then_some(context_lines),
                context: Some(context).filter(|context| !context.trim().is_empty()),
                image: None,
                source_file,
                no_text_layer: book_text == omapdf::ask::BookText::Missing,
                text_file: match book_text {
                    omapdf::ask::BookText::File(path) => Some(path),
                    _ => None,
                },
                sections: omapdf::book_notes::location(&doc, place),
                notes_file,
                instructions,
            };
            omapdf::ask::send(&script, request, image)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let message = match result {
                    Ok(message) if !message.is_empty() => message,
                    Ok(_) => "Question sent".into(),
                    Err(error) if typed.trim().is_empty() => format!("Ask AI: {error:#}"),
                    Err(error) => {
                        // Not lost: the next Ask AI prompt starts with it.
                        this.ask_unsent = typed;
                        format!("Ask AI: {error:#} (your question is kept)")
                    }
                };
                this.set_status(message);
                cx.notify();
            });
        })
        .detach();
    }

    /// The Ask AI script in the configuration folder, or None (with a
    /// message) when the user has put none there.
    fn ask_script(&mut self) -> Option<std::path::PathBuf> {
        let Some(script) = self.config.directory.as_deref().map(omapdf::ask::script) else {
            self.set_status("No configuration folder for the Ask AI script".into());
            return None;
        };
        if script.symlink_metadata().is_err() {
            self.set_status(format!(
                "Ask AI needs a script at {} (see Ask AI in the guide)",
                script.display()
            ));
            return None;
        }
        Some(script)
    }

    /// `ai_chats`: list the chats this book's questions can go to.
    fn load_ai_chats(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.as_ref() else {
            self.set_status("Open a document first".into());
            return;
        };
        let path = std::path::absolute(&doc.path).unwrap_or_else(|_| doc.path.clone());
        let Some(script) = self.ask_script() else {
            return;
        };
        self.set_status("Loading AI chats…".into());
        let task = cx
            .background_executor()
            .spawn(async move { omapdf::ask::list(&script, &path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(chats) if chats.is_empty() => {
                        this.set_status("No AI chats yet: ask_ai starts one".into())
                    }
                    Ok(chats) => {
                        this.ai_chats = chats;
                        this.set_status(String::new());
                        this.show_panel(Panel::AiChats, cx);
                    }
                    Err(error) => this.set_status(format!("AI chats: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pin_ai_chat(&mut self, label: &str, cx: &mut Context<Self>) {
        let (Some(chat), Some(doc)) = (
            self.ai_chats
                .iter()
                .find(|chat| ai_chat_label(chat) == label)
                .cloned(),
            self.document.as_ref(),
        ) else {
            return;
        };
        let path = std::path::absolute(&doc.path).unwrap_or_else(|_| doc.path.clone());
        let Some(script) = self.ask_script() else {
            return;
        };
        let task = cx
            .background_executor()
            .spawn(async move { omapdf::ask::pin(&script, &path, &chat.id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.set_status(match result {
                    Ok(message) if !message.is_empty() => message,
                    Ok(_) => "Chat chosen".into(),
                    Err(error) => format!("AI chats: {error:#}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn text_span(&self) -> Option<omapdf::selection::Span> {
        let (a, b) = self.selection?;
        let page = self.selection_page.unwrap_or(self.page);
        Some(omapdf::selection::Span {
            anchor: omapdf::selection::Endpoint { page, word: a },
            focus: omapdf::selection::Endpoint {
                page: self.selection_end_page.unwrap_or(page),
                word: b,
            },
        })
    }

    fn selected(&self) -> Option<(String, Vec<omapdf::document::Rect>)> {
        let fragments = self.text_span()?.cached(self.document.as_ref()?)?;
        Some((
            omapdf::selection::text(&fragments),
            fragments
                .iter()
                .flat_map(|fragment| fragment.rects.iter().copied())
                .collect(),
        ))
    }

    fn apply_text_selection(&mut self, purpose: SelectionUse, cx: &mut Context<Self>) {
        let Some(span) = self.text_span() else {
            self.set_status("Select some text first".into());
            return;
        };
        let Some(doc) = self.document.clone() else {
            return;
        };
        let id = doc.id.clone();
        let generation = self.open_generation;
        let cancel = self.index_cancel.clone();
        self.annotation_busy += 1;
        let task = cx
            .background_executor()
            .spawn(async move { span.extract(&doc, &cancel) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.annotation_busy = this.annotation_busy.saturating_sub(1);
                if this.open_generation != generation
                    || this.document.as_ref().is_none_or(|doc| doc.id != id)
                {
                    return;
                }
                match result {
                    Ok(fragments) => match purpose {
                        SelectionUse::Highlight(kind) => {
                            this.highlight_type = kind;
                            this.library
                                .write()
                                .documents
                                .get_mut(&id)
                                .unwrap()
                                .highlights
                                .extend(omapdf::selection::highlights(fragments, kind, None));
                            this.persist();
                            this.set_status("Highlight added".into());
                        }
                        SelectionUse::Note(note) => {
                            this.note_fragments(fragments, note.as_deref(), cx);
                        }
                        SelectionUse::Copy => {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                omapdf::selection::text(&fragments),
                            ));
                            this.set_status("Copied selection".into());
                        }
                    },
                    Err(error) => this.set_status(format!("Text selection: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn highlight(&mut self, kind: char, cx: &mut Context<Self>) {
        if !(kind.is_ascii_alphabetic() || kind == '_') {
            self.set_status("Highlight type must be a–z, A–Z or _".into());
            return;
        }
        self.apply_text_selection(SelectionUse::Highlight(kind), cx);
    }

    fn preview(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(mut location) = self.location() {
            location.page = page;
            self.preview_location(location, cx);
        }
    }

    fn preview_location(&mut self, location: Location, cx: &mut Context<Self>) {
        let Some(current) = self.document.clone() else {
            return;
        };
        let Some(target_path) = self.library.document_path(&location.document) else {
            return;
        };
        let source_id = current.id.clone();
        let rasterizer = self.rasterizer.clone();
        let dark = self.dark;
        self.preview_generation += 1;
        let generation = self.preview_generation;
        let mut location = location;
        let task = cx.background_executor().spawn(async move {
            let target = if location.document == current.id {
                current
            } else {
                Arc::new(Document::open_preview(&target_path)?)
            };
            location.page = location.page.min(target.pages.len() - 1);
            let width = raster::display_width(&target.pages[location.page], 1200.);
            let image = rasterizer.render(target, location.page, width, dark)?;
            anyhow::Ok((location, image))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.preview_generation
                    || this.document.as_ref().is_none_or(|doc| doc.id != source_id)
                {
                    return;
                }
                match result {
                    Ok((location, image)) => {
                        this.preview = Some((location.page, image.clone()));
                        this.preview_target = Some(location.clone());
                        if let Some(handle) = this.helper {
                            let _ = handle.update(cx, |view, _, cx| {
                                view.image = Some(image);
                                view.title = format!("Portal · page {}", location.page + 1);
                                cx.notify();
                            });
                        }
                    }
                    Err(error) => this.set_status(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_preview(&mut self) {
        self.preview = None;
        self.preview_target = None;
        self.preview_generation += 1;
    }

    fn nearest_portal_index(&self) -> Option<usize> {
        let doc = self.document.as_ref()?;
        omapdf::state::nearest_portal_index(
            doc,
            &self.location()?,
            &self.library.read().documents.get(&doc.id)?.portals,
        )
    }
    fn nearest_portal(&self) -> Option<Location> {
        let index = self.nearest_portal_index()?;
        Some(
            self.library
                .read()
                .documents
                .get(&self.document.as_ref()?.id)?
                .portals[index]
                .destination
                .clone(),
        )
    }

    fn close_visual_mark(&mut self) {
        self.visual_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.visual_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.visual_generation += 1;
        self.visual_task = None;
        self.visual_pending = 0;
        self.visual_mark = None;
    }

    fn visual_seed(&self, position: Point<Pixels>) -> (usize, [f32; 2]) {
        if let Some((page, bounds)) = self
            .page_bounds
            .iter()
            .find(|(_, bounds)| bounds.contains(&position))
            && let Some(doc) = &self.document
        {
            let scale = doc.pages[*page].width / f32::from(bounds.size.width);
            return (
                *page,
                [
                    f32::from(position.x - bounds.origin.x) * scale,
                    f32::from(position.y - bounds.origin.y) * scale,
                ],
            );
        }
        (self.page, [0., 0.])
    }

    fn move_visual(&mut self, delta: i64, seed: Option<(usize, [f32; 2])>, cx: &mut Context<Self>) {
        if seed.is_some() {
            self.close_visual_mark();
        }
        self.visual_pending = (self.visual_pending + delta).clamp(-100_000, 100_000);
        if self.visual_task.is_some() {
            return;
        }
        let Some(doc) = self.document.clone() else {
            return;
        };
        let seed = seed.unwrap_or_else(|| {
            self.visual_seed(point(
                px(self.viewport_origin[0] + self.viewport_size[0] * 0.5),
                px(self.viewport_origin[1] + self.viewport_size[1] * 0.5),
            ))
        });
        let delta = std::mem::take(&mut self.visual_pending);
        let mark = self.visual_mark;
        let generation = self.visual_generation;
        let cancelled = self.visual_cancel.clone();
        let task = cx.background_executor().spawn(async move {
            omapdf::visual::navigate_until(&doc, mark, seed, delta, &cancelled)
        });
        self.visual_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.visual_generation != generation {
                    return;
                }
                this.visual_task = None;
                match result {
                    Ok(Some(mark)) => {
                        this.motion.cancel();
                        if mark.page != this.page {
                            let pending = this.visual_pending;
                            this.goto(mark.page, false, cx);
                            this.visual_pending = pending;
                        }
                        this.visual_mark = Some(mark);
                        // Keep the ruler visible without moving the viewport on every line.
                        let visible = this.page_bounds.get(&mark.page).is_some_and(|bounds| {
                            let scale = f32::from(bounds.size.width)
                                / this.document.as_ref().unwrap().pages[mark.page].width;
                            let top = f32::from(bounds.origin.y) + mark.rect.y * scale;
                            top >= this.viewport_origin[1] + 12.
                                && top + mark.rect.height * scale
                                    <= this.viewport_origin[1] + this.viewport_size[1] - 12.
                                && f32::from(bounds.origin.x) + mark.rect.x * scale
                                    >= this.viewport_origin[0]
                                && f32::from(bounds.origin.x)
                                    + (mark.rect.x + mark.rect.width) * scale
                                    <= this.viewport_origin[0] + this.viewport_size[0]
                        });
                        if !visible {
                            this.focus_word(mark.word);
                        }
                    }
                    Ok(None) => this.set_status("No text lines in this document".into()),
                    Err(error) => this.set_status(format!("Cannot move ruler: {error:#}")),
                }
                if this.visual_pending != 0 {
                    this.move_visual(0, None, cx);
                }
                cx.notify();
            });
        }));
    }

    fn selected_highlight(&self) -> Option<usize> {
        let doc = self.document.as_ref()?;
        let fragments = self.text_span()?.cached(doc)?;
        self.library
            .read()
            .documents
            .get(&doc.id)?
            .highlights
            .iter()
            .rposition(|highlight| {
                fragments
                    .iter()
                    .filter(|fragment| fragment.page == highlight.page)
                    .any(|fragment| {
                        fragment.rects.iter().any(|word| {
                            highlight.rects.iter().any(|area| {
                                let (x, y) = (word.x + word.width / 2., word.y + word.height / 2.);
                                x >= area.x
                                    && x <= area.x + area.width
                                    && y >= area.y
                                    && y <= area.y + area.height
                            })
                        })
                    })
            })
    }

    fn begin_highlight_note(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else {
            return;
        };
        let Some(highlight) = self
            .library
            .read()
            .documents
            .get(&doc.id)
            .and_then(|state| state.highlights.get(index))
            .cloned()
        else {
            return;
        };
        let note = highlight.note.clone().unwrap_or_default();
        self.note_target = Some((doc.id.clone(), NoteTarget::Highlight(highlight.meta)));
        self.prompt(Prompt::HighlightNote, cx);
        self.input.replace(None, &note, false);
    }

    /// Note the selected text: edit the note of the highlight that holds it,
    /// or ask for one that highlights the selection when saved. `note` saves
    /// without asking.
    fn note_fragments(
        &mut self,
        fragments: Vec<omapdf::selection::Fragment>,
        note: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.document.as_ref().map(|doc| doc.id.clone()) else {
            return;
        };
        let existing = self.library.read().documents.get(&id).and_then(|state| {
            omapdf::selection::containing_highlight(&fragments, &state.highlights)
        });
        if let Some(index) = existing {
            self.begin_highlight_note(index, cx);
        } else {
            self.note_target = Some((id, NoteTarget::Selection(fragments)));
            self.prompt(Prompt::HighlightNote, cx);
        }
        if let Some(note) = note {
            self.prompt = None;
            self.save_highlight_note(note, cx);
        }
    }

    fn save_highlight_note(&mut self, note: &str, cx: &mut Context<Self>) {
        let target = self
            .note_target
            .take()
            .filter(|(id, _)| self.document.as_ref().is_some_and(|doc| doc.id == *id));
        let saved = match target {
            Some((id, NoteTarget::Highlight(meta))) => self
                .library
                .write()
                .set_highlight_note(&id, &meta, note)
                .then_some("Highlight note saved"),
            Some((_, NoteTarget::Selection(_))) if note.trim().is_empty() => {
                self.set_status("Empty note: nothing added".into());
                cx.notify();
                return;
            }
            Some((id, NoteTarget::Selection(fragments))) => {
                self.library.write().documents.get_mut(&id).map(|state| {
                    state.highlights.extend(omapdf::selection::highlights(
                        fragments,
                        self.highlight_type,
                        Some(note.to_owned()),
                    ));
                    "Highlight and note added"
                })
            }
            None => None,
        };
        if let Some(status) = saved {
            self.persist();
            self.set_status(status.into());
        } else {
            self.prompt(Prompt::HighlightNote, cx);
            self.input.replace(None, note, false);
            self.set_status("The text changed; copy your note before closing this prompt".into());
        }
        cx.notify();
    }

    fn finish_file_prompt(&mut self) {
        if self.pending_file_prompt {
            self.pending_file_prompt = false;
            self.annotation_busy = self.annotation_busy.saturating_sub(1);
        }
    }

    fn choose_library_file(&mut self, export: bool, cx: &mut Context<Self>) {
        self.annotation_busy += 1;
        if export {
            let directory = self
                .document
                .as_ref()
                .and_then(|doc| doc.path.parent())
                .unwrap_or(std::path::Path::new("."));
            let path = cx.prompt_for_new_path(directory, Some("thinread-library.json"));
            cx.spawn(async move |this, cx| {
                let result = path.await;
                let _ = this.update(cx, |this, cx| {
                    this.annotation_busy = this.annotation_busy.saturating_sub(1);
                    match result {
                        Ok(Ok(Some(path))) => this.export_library(path, cx),
                        Ok(Err(error)) => {
                            this.prompt(Prompt::ExportLibrary, cx);
                            this.annotation_busy += 1;
                            this.pending_file_prompt = true;
                            this.set_status(format!("File chooser: {error}. Enter an export path"));
                            cx.notify();
                        }
                        _ => {}
                    }
                });
            })
            .detach();
        } else {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Import library: JSON or SQLite database files".into()),
            });
            cx.spawn(async move |this, cx| {
                let result = paths.await;
                let _ = this.update(cx, |this, cx| {
                    this.annotation_busy = this.annotation_busy.saturating_sub(1);
                    match result {
                        Ok(Ok(Some(paths))) => this.import_library(paths, cx),
                        Ok(Err(error)) => {
                            this.prompt(Prompt::ImportLibrary, cx);
                            this.annotation_busy += 1;
                            this.pending_file_prompt = true;
                            this.set_status(format!("File chooser: {error}. Enter an import path"));
                            cx.notify();
                        }
                        _ => {}
                    }
                });
            })
            .detach();
        }
    }

    fn import_argument(&mut self, argument: &str, cx: &mut Context<Self>) {
        let result =
            if argument.trim_start().starts_with('[') && !std::path::Path::new(argument).exists() {
                serde_json::from_str::<Vec<PathBuf>>(argument)
            } else {
                Ok(vec![PathBuf::from(argument)])
            };
        match result {
            Ok(paths) => self.import_library(paths, cx),
            Err(error) => {
                self.set_status(format!("Import paths: {error}"));
                cx.notify();
            }
        }
    }

    fn import_library(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.read_library(Some(paths), cx);
    }

    fn read_library(&mut self, paths: Option<Vec<PathBuf>>, cx: &mut Context<Self>) {
        self.persist();
        self.annotation_busy += 1;
        self.set_status("Reading library import…".into());
        let known = self.library.snapshot();
        let active_path = self.library_path.clone();
        let task = cx.background_executor().spawn(async move {
            let mut report = match paths {
                Some(paths) => omapdf::interchange::read_paths(&paths, &known),
                None => omapdf::interchange::retry(&known),
            }?;
            report.library.archive_sources(&active_path)?;
            let backup = known.backup(&active_path)?;
            Ok::<_, anyhow::Error>((report, backup))
        });
        cx.spawn(async move |this,cx| {
            let result=task.await;
            let _=this.update(cx,|this,cx| {
                this.annotation_busy=this.annotation_busy.saturating_sub(1);
                let result=result.and_then(|(report,backup)| {
                    let processed=report.library.documents.len();
                    let active=this.document.as_ref().and_then(|doc| report.library.documents.get(&doc.id).map(|state| Location {
                        document:doc.id.clone(),page:state.page,zoom:state.zoom,fit:state.fit,offset:state.offset,
                    }));
                    let counts=omapdf::interchange::merge(&mut this.library.write(),report.library)?;
                    if let Some(at)=active {this.restore(at,cx);}
                    if let Some(doc)=&this.document {this.library.write().touch(&doc.id,&doc.path);}
                    let summary=format!("Merged {processed} documents: {} new bookmarks, {} highlights, {} portals, {} marks; {} updated, {} issues",
                        counts.bookmarks,counts.highlights,counts.portals,counts.marks,counts.updated,report.issues.len());
                    this.import_issues=vec![summary.clone(),format!("Previous library backup: {}",backup.display())];
                    this.import_issues.extend(report.issues);
                    this.persist();this.set_status(format!("{summary}. Use import_report for details"));
                    Ok(())
                });
                if let Err(error)=result {this.import_issues=vec![format!("Library import: {error:#}")];this.set_status(this.import_issues[0].clone());}
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn export_library(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.persist();
        self.annotation_busy += 1;
        let library = self.library.snapshot();
        let active = self.library_path.clone();
        self.set_status("Exporting library…".into());
        let task = cx.background_executor().spawn(async move {
            omapdf::interchange::write(&path, &library, &active).map(|issues| (path, issues))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.annotation_busy = this.annotation_busy.saturating_sub(1);
                match result {
                    Ok((path, issues)) => {
                        let summary = format!(
                            "Library exported to {}; {} original-format issues",
                            path.display(),
                            issues.len()
                        );
                        this.import_issues = vec![summary.clone()];
                        this.import_issues.extend(issues);
                        this.set_status(summary);
                    }
                    Err(error) => {
                        this.import_issues = vec![format!("Library export: {error:#}")];
                        this.set_status(this.import_issues[0].clone());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn embed_annotations(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        self.annotation_busy += 1;
        self.persist();
        let library = self.library.snapshot();
        let colors = self.config.highlight_colors;
        let task = cx.background_executor().spawn(async move {
            omapdf::annotations::embed(&doc, &library, &colors, &path).map(|counts| (path, counts))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.annotation_busy = this.annotation_busy.saturating_sub(1);
                this.set_status(match result {
                    Ok((path, (highlights, bookmarks))) => format!(
                        "Exported {highlights} highlights and {bookmarks} bookmarks to {}",
                        path.display()
                    ),
                    Err(error) => format!("Annotation export: {error:#}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn import_annotations(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        self.annotation_busy += 1;
        let id = doc.id.clone();
        let colors = self.config.highlight_colors;
        let task = cx
            .background_executor()
            .spawn(async move { omapdf::annotations::read(&doc, &colors) });
        cx.spawn(async move |this,cx| {
            let result = task.await;
            let _ = this.update(cx, |this,cx| {
                this.annotation_busy = this.annotation_busy.saturating_sub(1);
                this.persist();
                let result = result.and_then(|imported| omapdf::annotations::merge(&mut this.library.write(),&id,imported));
                let message = match result {
                    Ok((highlights,bookmarks,unsupported)) => {
                        this.persist();
                        format!("Imported {highlights} highlights and {bookmarks} notes; {unsupported} unsupported annotations retained in PDF")
                    }
                    Err(error) => format!("Annotation import: {error:#}"),
                };
                this.set_status(message);
                cx.notify();
            });
        }).detach();
    }

    fn execute(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, argument) = command
            .trim()
            .split_once(' ')
            .unwrap_or((command.trim(), ""));
        let counted = !self.count.is_empty();
        let count = self.count.parse::<usize>().unwrap_or(1).clamp(1, 100_000);
        self.count.clear();
        if command.contains(';') {
            let mut commands = command
                .split(';')
                .map(str::trim)
                .filter(|command| !command.is_empty());
            while let Some(command) = commands.next() {
                let (name, argument) = command.split_once(' ').unwrap_or((command, ""));
                if matches!(name, "open" | "open_document") && !argument.is_empty() {
                    self.startup_commands
                        .splice(0..0, commands.map(str::to_owned));
                    self.execute(command, window, cx);
                    break;
                }
                self.execute(command, window, cx);
                if self.loading
                    || self.region_mode
                    || self.search_busy
                    || self.annotation_busy > 0
                    || self.prompt == Some(Prompt::Open)
                {
                    self.startup_commands
                        .splice(0..0, commands.map(str::to_owned));
                    break;
                }
            }
            return;
        }
        if matches!(
            name,
            "goto_top_of_page"
                | "goto_bottom_of_page"
                | "goto_left"
                | "goto_right"
                | "zoom_in"
                | "zoom_out"
                | "fit_to_page_width"
                | "fit_to_page"
                | "goto"
                | "goto_beginning"
                | "goto_end"
        ) {
            self.motion.cancel();
            self.animation_time = None;
            self.tracking_scroll = false;
        }
        match name {
            // As in Vim, {N}gt goes to tab N.
            "next_tab" if counted => {
                window.dispatch_action(Box::new(crate::workspace::GotoTab(count - 1)), cx)
            }
            "next_tab" => window.dispatch_action(Box::new(crate::workspace::NextTab), cx),
            "previous_tab" => window.dispatch_action(Box::new(crate::workspace::PreviousTab), cx),
            "close_tab" => window.dispatch_action(Box::new(crate::workspace::CloseTab), cx),
            "tab_overview" => window.dispatch_action(Box::new(crate::workspace::TabOverview), cx),
            "select_rect" => self.begin_region(RegionAction::Select, cx),
            "ask_ai" | "ask_ai_new" => self.begin_ask(name == "ask_ai_new", argument, cx),
            "ai_chats" => self.load_ai_chats(cx),
            "reveal_in_file_manager" => {
                if let Some(doc) = &self.document {
                    reveal_in_file_manager(&doc.path);
                    self.set_status("Showing the file in the file manager".into());
                }
            }
            "copy_file_path" => {
                if let Some(doc) = &self.document {
                    let path = std::path::absolute(&doc.path).unwrap_or_else(|_| doc.path.clone());
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        path.to_string_lossy().into_owned(),
                    ));
                    self.set_status("File path copied".into());
                }
            }
            "copy_image" | "copy_screenshot_to_clipboard" => {
                self.capture_region(RegionAction::Copy, cx)
            }
            "export_image" if argument.is_empty() => {
                self.prompt(Prompt::ExportImage, cx);
                self.pending_file_prompt = true;
                self.annotation_busy += 1;
            }
            "export_image" => {
                self.capture_region(RegionAction::Export(PathBuf::from(argument)), cx)
            }
            "import" | "import_sqlite" if argument.is_empty() => {
                self.choose_library_file(false, cx)
            }
            "import" | "import_sqlite" => self.import_argument(argument, cx),
            "export" if argument.is_empty() => self.choose_library_file(true, cx),
            "export" => self.export_library(PathBuf::from(argument), cx),
            "retry_imports" => self.read_library(None, cx),
            "import_report" => self.show_panel(Panel::ImportReport, cx),
            "copy_import_report" => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.import_issues.join("\n")))
            }
            "edit_selected_highlight"
            | "add_annot_to_highlight"
            | "add_annot_to_selected_highlight" => {
                let note = (!argument.is_empty()).then_some(argument);
                let fragments = self
                    .text_span()
                    .zip(self.document.as_ref())
                    .and_then(|(span, doc)| span.cached(doc));
                // Ask at once when the text is loaded, so typing goes to the prompt.
                if let Some(fragments) = fragments {
                    self.note_fragments(fragments, note, cx);
                } else {
                    self.apply_text_selection(SelectionUse::Note(note.map(str::to_owned)), cx);
                }
            }
            "embed_annotations" if argument.is_empty() => self.prompt(Prompt::EmbedAnnotations, cx),
            "embed_annotations" => self.embed_annotations(PathBuf::from(argument), cx),
            "import_annotations" => self.import_annotations(cx),
            "q" | "quit" => {
                self.raster_tasks.clear();
                self.persist();
                cx.quit();
            }
            "open" | "open_document" if !argument.is_empty() => {
                self.open_ordered(PathBuf::from(argument), cx)
            }
            "open" | "open_document" => self.picker(cx),
            "next_page" => self.goto(
                self.page.saturating_add(count * self.config.layout.step()),
                false,
                cx,
            ),
            "previous_page" => self.goto(
                self.page.saturating_sub(count * self.config.layout.step()),
                false,
                cx,
            ),
            "enter_visual_mark_mode" | "visual_mark_under_cursor" => {
                let position = if name == "visual_mark_under_cursor" {
                    window.mouse_position()
                } else {
                    point(
                        px(self.viewport_origin[0] + self.viewport_size[0] * 0.5),
                        px(self.viewport_origin[1] + self.viewport_size[1] * 0.5),
                    )
                };
                self.move_visual(0, Some(self.visual_seed(position)), cx);
            }
            "close_visual_mark" => self.close_visual_mark(),
            "toggle_visual_scroll" => {
                self.visual_scroll = !self.visual_scroll;
                if self.visual_scroll && self.visual_mark.is_none() {
                    self.move_visual(0, None, cx);
                }
                self.set_status(format!(
                    "Visual scroll {}",
                    if self.visual_scroll { "on" } else { "off" }
                ));
            }
            "move_visual_mark_down"
            | "move_visual_mark_up"
            | "move_visual_mark_next"
            | "move_visual_mark_prev" => {
                self.move_visual(
                    if name.ends_with("up") || name.ends_with("prev") {
                        -(count as i64)
                    } else {
                        count as i64
                    },
                    None,
                    cx,
                );
            }
            "move_down" | "move_up" if self.visual_mark.is_some() || self.visual_task.is_some() => {
                self.move_visual(
                    if name == "move_down" {
                        count as i64
                    } else {
                        -(count as i64)
                    },
                    None,
                    cx,
                );
            }
            "move_down" | "move_up" | "screen_down" | "screen_up" => {
                let distance = if name.starts_with("screen") {
                    f32::from(if self.config.layout == LayoutMode::Horizontal {
                        self.scroll.bounds().size.width
                    } else {
                        self.scroll.bounds().size.height
                    }) * self.config.screen_ratio
                } else {
                    self.config.move_amount
                } * count as f32;
                self.scroll_by(
                    if name.ends_with("down") {
                        -distance
                    } else {
                        distance
                    },
                    window,
                    cx,
                );
                return;
            }
            "move_left" | "move_right" => {
                if self.config.layout == LayoutMode::Horizontal {
                    self.scroll_by(
                        if name == "move_left" {
                            self.config.horizontal_move
                        } else {
                            -self.config.horizontal_move
                        },
                        window,
                        cx,
                    );
                    return;
                }
                let offset = self.scroll.offset();
                let limit = f32::from(self.scroll.max_offset().width);
                self.scroll.set_offset(point(
                    px((f32::from(offset.x)
                        + if name == "move_left" {
                            self.config.horizontal_move
                        } else {
                            -self.config.horizontal_move
                        })
                    .clamp(-limit, 0.)),
                    offset.y,
                ));
            }
            "goto_beginning" | "goto_begining" => self.goto(count.saturating_sub(1), true, cx),
            "goto_end" => self.goto(usize::MAX, true, cx),
            "goto_page_with_page_number" => self.prompt(Prompt::Page, cx),
            "goto" => match argument.parse::<usize>() {
                Ok(page) => self.goto(page.saturating_sub(1), true, cx),
                Err(_) => self.set_status("Usage: goto PAGE".into()),
            },
            "zoom_in" | "zoom_out" | "zoom_in_cursor" | "zoom_out_cursor" => {
                let factor = if name.starts_with("zoom_in") {
                    self.config.zoom_factor
                } else {
                    1. / self.config.zoom_factor
                };
                self.zoom_at_pointer(factor, window.mouse_position(), cx);
            }
            "fit_to_page_width" | "fit_to_page_width_smart" => {
                self.begin_zoom();
                self.zoom_anchor = None;
                self.fit = true;
                self.fit_height = false;
                self.zoom = 1.;
                self.smart_fit = name == "fit_to_page_width_smart";
            }
            "fit_to_page" => {
                self.begin_zoom();
                self.zoom_anchor = None;
                self.fit = true;
                self.fit_height = true;
                self.smart_fit = false;
            }
            "fit_to_page_height" => {
                self.begin_zoom();
                self.fit = true;
                self.fit_height = true;
                self.smart_fit = false;
            }
            "goto_top_of_page" => {
                if self.config.layout.continuous() {
                    self.page_edge(false, false);
                } else {
                    self.scroll
                        .set_offset(point(self.scroll.offset().x, px(0.)));
                }
            }
            "goto_bottom_of_page" => {
                if self.config.layout.continuous() {
                    self.page_edge(false, true);
                } else {
                    self.scroll.scroll_to_bottom();
                }
            }
            "goto_left" => {
                if self.config.layout.continuous() {
                    self.page_edge(true, false);
                } else {
                    self.scroll
                        .set_offset(point(px(0.), self.scroll.offset().y));
                }
            }
            "goto_right" => {
                if self.config.layout.continuous() {
                    self.page_edge(true, true);
                } else {
                    self.scroll.set_offset(point(
                        -self.scroll.max_offset().width,
                        self.scroll.offset().y,
                    ));
                }
            }
            "next_chapter" | "prev_chapter" => {
                if let Some(doc) = &self.document {
                    let target = if name == "next_chapter" {
                        doc.outline
                            .iter()
                            .filter(|entry| entry.page > self.page)
                            .map(|e| e.page)
                            .min()
                    } else {
                        doc.outline
                            .iter()
                            .filter(|entry| entry.page < self.page)
                            .map(|e| e.page)
                            .max()
                    };
                    if let Some(page) = target {
                        self.goto(page, true, cx);
                    }
                }
            }
            "toggle_smooth_scroll_mode" => {
                self.config.smooth_scroll = !self.config.smooth_scroll;
                self.motion.cancel();
            }
            "toggle_dark_mode" => {
                if self.config.document_theme {
                    self.dark = false;
                    self.change_setting("document_theme", "0", cx);
                } else {
                    self.dark = !self.dark;
                    self.rasters_dirty = true;
                }
            }
            "goto_toc" => self.show_panel(Panel::Toc, cx),
            "collapse_toc" | "expand_toc" => {
                self.collapsed_headings = if name == "collapse_toc" {
                    self.document
                        .as_ref()
                        .map(|doc| omapdf::outline::collapsed_branches(&doc.outline))
                        .unwrap_or_default()
                } else {
                    BTreeSet::new()
                };
                self.panel_filter.clear();
                if self.prompt == Some(Prompt::Filter) {
                    self.input = TextBuffer::default();
                }
                self.select_current_heading();
            }
            "open_path" => self.prompt(Prompt::Open, cx),
            "search" | "regex_search" => {
                if name == "regex_search" {
                    self.regex_search = true;
                } else if !argument.is_empty() {
                    self.regex_search = false;
                }
                if argument.is_empty() {
                    self.begin_search(cx);
                } else {
                    self.search(argument.into(), cx);
                }
            }
            "next_item" | "next_match" => {
                if !self.matches.is_empty() {
                    self.match_index = (self.match_index + count) % self.matches.len();
                    self.jump_match(cx);
                }
            }
            "previous_item" | "previous_match" => {
                if !self.matches.is_empty() {
                    self.match_index = (self.match_index + self.matches.len()
                        - count % self.matches.len())
                        % self.matches.len();
                    self.jump_match(cx);
                }
            }
            "command" => self.prompt(Prompt::Command, cx),
            "execute_command" => self.show_panel(Panel::Commands, cx),
            "open_prev_doc" | "recent" => self.show_panel(Panel::Recent, cx),
            "add_bookmark" if argument.is_empty() => {
                self.prompt(Prompt::Bookmark, cx);
                if let Some((text, _)) = self.selected() {
                    self.input.replace(None, &text, false);
                }
            }
            "add_bookmark" => {
                if let Some(location) = self.location() {
                    self.library.write().bookmarks.push(Bookmark {
                        meta: omapdf::state::AnnotationMeta::new(),
                        name: argument.into(),
                        location,
                    });
                    self.persist();
                }
            }
            "goto_bookmark" | "goto_bookmark_g" => {
                self.panel_global = name.ends_with("_g");
                self.show_panel(Panel::Bookmarks, cx);
            }
            "goto_highlight" | "goto_highlight_g" => {
                self.panel_global = name.ends_with("_g");
                self.show_panel(Panel::Highlights, cx);
            }
            "set_mark" => self.prompt(Prompt::SetMark, cx),
            "goto_mark" => self.prompt(Prompt::JumpMark, cx),
            "add_highlight" if argument.is_empty() => self.prompt(Prompt::Highlight, cx),
            "add_highlight_with_current_type" => self.highlight(self.highlight_type, cx),
            "add_highlight" => self.highlight(argument.chars().next().unwrap_or('a'), cx),
            "set_select_highlight_type" => {
                if let Some(kind) = argument
                    .chars()
                    .next()
                    .filter(|kind| kind.is_ascii_alphabetic() || *kind == '_')
                {
                    self.highlight_type = kind;
                }
            }
            "toggle_highlight" => self.show_highlights = !self.show_highlights,
            "toggle_statusbar" => self.show_statusbar = !self.show_statusbar,
            "toggle_toolbar" => self.show_toolbar = !self.show_toolbar,
            "toggle_outline" => {
                // Saved, so the bars stay as they were left. Not through
                // change_setting, which draws the pages again.
                let shown = !self.config.outline_bars;
                if let Err(error) = self
                    .config
                    .set_preference("outline_bars", if shown { "1" } else { "0" })
                {
                    self.set_status(format!("{error:#}"));
                } else if shown
                    && self
                        .document
                        .as_ref()
                        .is_some_and(|doc| doc.outline.is_empty())
                {
                    self.set_status("This document has no table of contents".into());
                }
            }
            "toggle_thumbnails" => {
                self.sidebar_open = !self.sidebar_open;
                // Opened, it takes the keys at once: arrows, Enter, Escape.
                self.sidebar_focused = self.sidebar_open;
                self.sidebar_cursor = None;
            }
            "set_status_string" => self.set_status(argument.into()),
            "show_words" => self.show_words(argument, cx),
            "synctex_forward" => self.synctex_forward(argument, cx),
            "synctex_editor" => {
                self.inverse_editor = Some(argument.trim())
                    .filter(|editor| !editor.is_empty())
                    .map(str::to_owned);
            }
            "clear_status_string" => self.status.clear(),
            "close_overview" => {
                self.close_preview();
            }
            "close_window" => {
                self.persist();
                window.remove_window();
            }
            "goto_next_highlight"
            | "goto_prev_highlight"
            | "goto_next_highlight_of_type"
            | "goto_prev_highlight_of_type" => {
                if let Some(doc) = &self.document {
                    let library = self.library.read();
                    let groups = library.documents[&doc.id].highlight_groups();
                    let mut targets: Vec<_> = groups
                        .iter()
                        .map(|fragments| fragments[0])
                        .filter(|h| !name.ends_with("_of_type") || h.kind == self.highlight_type)
                        .map(|h| h.page)
                        .collect();
                    drop(library);
                    targets.sort_unstable();
                    targets.dedup();
                    let target = if name.contains("next") {
                        targets
                            .iter()
                            .copied()
                            .find(|page| *page > self.page)
                            .or(targets.first().copied())
                    } else {
                        targets
                            .iter()
                            .copied()
                            .rev()
                            .find(|page| *page < self.page)
                            .or(targets.last().copied())
                    };
                    if let Some(page) = target {
                        self.goto(page, true, cx);
                    }
                }
            }
            "delete_highlight" => {
                let index = self.selected_highlight().or_else(|| {
                    self.document.as_ref().and_then(|doc| {
                        self.library
                            .read()
                            .documents
                            .get(&doc.id)?
                            .highlights
                            .iter()
                            .rposition(|highlight| highlight.page == self.page)
                    })
                });
                if let Some(index) = index
                    && let Some(doc) = &self.document
                {
                    let uuid = self.library.read().documents[&doc.id].highlights[index]
                        .meta
                        .uuid
                        .clone();
                    self.library.write().delete_annotation(&uuid);
                    self.persist();
                }
            }
            "delete_bookmark" => {
                let uuid = self.document.as_ref().and_then(|doc| {
                    self.library
                        .read()
                        .bookmarks
                        .iter()
                        .filter(|b| b.location.document == doc.id)
                        .min_by_key(|b| b.location.page.abs_diff(self.page))
                        .map(|b| b.meta.uuid.clone())
                });
                if let Some(uuid) = uuid {
                    self.library.write().delete_annotation(&uuid);
                    self.persist();
                }
            }
            "delete_portal" => {
                if let Some(index) = self.nearest_portal_index()
                    && let Some(doc) = &self.document
                {
                    let uuid = self.library.read().documents[&doc.id].portals[index]
                        .meta
                        .uuid
                        .clone();
                    self.library.write().delete_annotation(&uuid);
                    self.persist();
                }
            }
            "search_selected_text" => {
                if let Some((text, _)) = self.selected() {
                    self.regex_search = false;
                    self.search(text, cx);
                }
            }
            "goto_selected_text" => {
                if let Some((word, _)) = self.selection {
                    let page = self.selection_page.unwrap_or(self.page);
                    self.goto(page, true, cx);
                    self.focus_word(word);
                }
            }
            "portal_to_overview" => {
                if let (Some(source), Some(destination)) = (
                    self.location(),
                    self.preview.as_ref().and(self.preview_target.clone()),
                ) {
                    self.library
                        .write()
                        .documents
                        .get_mut(&source.document)
                        .unwrap()
                        .portals
                        .push(Portal {
                            meta: omapdf::state::AnnotationMeta::new(),
                            source_offset: Some(source.offset),
                            source_page: source.page,
                            destination,
                        });
                    self.persist();
                    self.set_status("Portal saved".into());
                } else {
                    self.set_status("Open an overview before creating its portal".into());
                }
            }
            "copy" if self.region_selection.is_some() => {
                self.capture_region(RegionAction::Copy, cx)
            }
            "copy" => self.apply_text_selection(SelectionUse::Copy, cx),
            "prev_state" | "next_state" => {
                if let Some(location) = self.location() {
                    let target = if name == "prev_state" {
                        self.history.back(location)
                    } else {
                        self.history.forward(location)
                    };
                    if let Some(target) = target {
                        self.restore(target, cx);
                    }
                }
            }
            "portal" | "portal_to_definition" => {
                if let Some(source) = self.portal_source.take() {
                    if let Some(destination) = self.location() {
                        self.library
                            .write()
                            .documents
                            .get_mut(&source.document)
                            .unwrap()
                            .portals
                            .push(Portal {
                                meta: omapdf::state::AnnotationMeta::new(),
                                source_offset: Some(source.offset),
                                source_page: source.page,
                                destination,
                            });
                        self.persist();
                        self.set_status("Portal saved".into());
                    }
                } else {
                    self.portal_source = self.location();
                    self.set_status("Navigate to destination, then run portal again".into());
                }
            }
            "overview" => {
                let page = argument
                    .parse::<usize>()
                    .ok()
                    .map(|n| n.saturating_sub(1))
                    .unwrap_or(self.page);
                self.preview(page, cx);
            }
            "overview_to_portal" => {
                if let Some(location) = self.nearest_portal() {
                    self.preview_location(location, cx);
                }
            }
            "goto_portal" => {
                if let Some(location) = self.nearest_portal() {
                    if let Some(current) = self.location() {
                        self.history.push(current);
                    }
                    self.restore(location, cx);
                }
            }
            "goto_overview" => {
                if let Some(location) = self.preview_target.clone() {
                    if let Some(current) = self.location() {
                        self.history.push(current);
                    }
                    self.restore(location, cx);
                    self.close_preview();
                }
            }
            "toggle_window_configuration" => {
                if let Some(handle) = self.helper.take() {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                } else {
                    let bounds = Bounds::centered(None, size(px(650.), px(850.)), cx);
                    let appearance = self.appearance.clone();
                    match cx.open_window(
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(bounds)),
                            titlebar: Some(TitlebarOptions {
                                hidden: !self.config.titlebar,
                                ..Default::default()
                            }),
                            app_id: Some("io.thinread.helper".into()),
                            ..Default::default()
                        },
                        |_, cx| {
                            cx.new(|_| crate::helper::Helper {
                                title: "Thinread · Portal".into(),
                                image: None,
                                appearance: appearance.clone(),
                            })
                        },
                    ) {
                        Ok(handle) => {
                            self.helper = Some(handle);
                            if let Some(location) = self.nearest_portal() {
                                self.preview_location(location, cx);
                            } else {
                                self.preview(self.page, cx);
                            }
                        }
                        Err(error) => self.set_status(format!("Cannot open helper: {error:#}")),
                    }
                }
            }
            // Live LaTeX preview: "<generation> <overlay PDF>", or "0 -" to clear.
            "live_overlay" => {
                if let Some(doc) = &self.document {
                    let overlay = argument.split_once(' ').and_then(|(generation, path)| {
                        Some(omapdf::live::LiveOverlay {
                            generation: generation.parse().ok().filter(|g| *g > 0)?,
                            path: path.into(),
                        })
                    });
                    *doc.live_overlay.write() = overlay;
                    // Redraw every page, showing the current images until the
                    // new ones arrive; renders under way have the old overlay.
                    for (width, _) in self.raster_images.values_mut() {
                        *width = 0;
                    }
                    self.raster_tasks.clear();
                    self.prefetched = None;
                    cx.notify();
                }
            }
            "reload" => {
                if let Some(doc) = &self.document {
                    let path = doc.path.clone();
                    self.suppress_open_history = true;
                    self.restore_target = self.location();
                    self.open(path, Some(self.page), cx);
                }
            }
            "toggle_fullscreen" => window.toggle_fullscreen(),
            "context_menu" => {
                if self.document.is_some() {
                    let page = self.selection_page.unwrap_or(self.page);
                    let position = self
                        .page_bounds
                        .get(&page)
                        .map(|bounds| {
                            if let Some((start, _)) = self.selection
                                && let Some(word) = self
                                    .document
                                    .as_ref()
                                    .and_then(|doc| doc.pages[page].words.get(start))
                            {
                                let scale = f32::from(bounds.size.width)
                                    / self.document.as_ref().unwrap().pages[page].width;
                                point(
                                    bounds.origin.x + px(word.rect.x * scale + 2.),
                                    bounds.origin.y + px(word.rect.y * scale + 2.),
                                )
                            } else {
                                point(bounds.origin.x + px(80.), bounds.origin.y + px(80.))
                            }
                        })
                        .unwrap_or(point(px(100.), px(100.)));
                    self.open_context(page, position, cx);
                }
            }
            "layout_menu" => {
                self.layout_menu = !self.layout_menu;
                self.layout_index = LayoutMode::ALL
                    .iter()
                    .position(|mode| *mode == self.config.layout)
                    .unwrap_or(0);
            }
            "cycle_layout" => {
                let next = self.config.layout.next();
                self.change_setting("page_layout", next.name(), cx);
            }
            "layout_single" => self.change_setting("page_layout", "single", cx),
            "layout_spread" => self.change_setting("page_layout", "spread", cx),
            "layout_horizontal" => self.change_setting("page_layout", "horizontal", cx),
            "layout_vertical" => self.change_setting("page_layout", "vertical", cx),
            "settings" => {
                self.panel = Some(Panel::Settings);
                self.panel_filter.clear();
                self.prompt = None;
            }
            "prefs_user" => self.open_config("prefs_user.config", cx),
            "prefs" => self.open_config("prefs_reference.config", cx),
            "keys_user" => self.open_config("keys_user.config", cx),
            "keys" => self.open_config("keys_reference.config", cx),
            "filter_settings" => {
                self.panel = Some(Panel::Settings);
                self.prompt(Prompt::Filter, cx);
            }
            "reload_config" => self.reload_config(cx),
            "reset_preferences" => self.reset_preferences(cx),
            "set_preference" => {
                if let Some((key, value)) = argument.split_once(' ') {
                    self.change_setting(key, value, cx);
                } else {
                    self.set_status("Usage: set_preference NAME VALUE".into());
                }
            }
            "help" => self.panel = Some(Panel::Help),
            "close" => {
                self.finish_file_prompt();
                self.panel = None;
                self.prompt = None;
                self.context_menu = None;
                self.layout_menu = false;
                self.close_preview();
            }
            _ => self.set_status(format!("Unknown command: {name}")),
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = menu_keystroke(
            &event.keystroke,
            self.context_menu.is_some() || self.layout_menu,
            self.prompt,
            self.panel,
        );
        if self.context_menu.is_some() {
            let key = &key.key;
            if key == "escape" {
                self.context_menu = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if key == "up" || key == "down" {
                let items = self.context_items();
                if let Some(menu) = &mut self.context_menu {
                    menu.advance(&items, key == "down");
                    self.context_scroll.scroll_to_item(menu.active);
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if key == "enter" {
                let active = self.context_menu.as_ref().unwrap().active;
                if let Some(MenuItem::Action {
                    action,
                    enabled: true,
                    ..
                }) = self.context_items().get(active).cloned()
                {
                    self.context_action(action, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            self.context_menu = None;
            cx.notify();
        }
        let key = &key;
        let text = key.key_char.as_deref().unwrap_or(&key.key);
        if self.region_mode && key.key != "escape" {
            cx.stop_propagation();
            return;
        }
        if self.layout_menu {
            let length = LayoutMode::ALL.len();
            match key.key.as_str() {
                "up" => self.layout_index = (self.layout_index + length - 1) % length,
                "down" => self.layout_index = (self.layout_index + 1) % length,
                "enter" => self.change_setting(
                    "page_layout",
                    LayoutMode::ALL[self.layout_index].name(),
                    cx,
                ),
                "escape" => self.layout_menu = false,
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key.key == "escape"
            && self.sidebar_focused
            && self.sidebar_open
            && !self.region_mode
            && self.prompt.is_none()
            && self.panel.is_none()
            && self.pending_unlock.is_none()
        {
            self.sidebar_open = false;
            self.sidebar_focused = false;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.sidebar_focused
            && self.sidebar_open
            && !self.region_mode
            && self.prompt.is_none()
            && self.panel.is_none()
            && self.pending_unlock.is_none()
            && !key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
            && self.sidebar_key(&key.key, cx)
        {
            self.count.clear();
            self.sequence.clear();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key.key == "escape" {
            if self.region_mode {
                self.startup_commands.clear();
            }
            self.region_mode = false;
            self.region_drag = None;
            self.region_selection = None;
            if matches!(self.prompt, Some(Prompt::Open | Prompt::ExportImage)) {
                self.startup_commands.clear();
            }
            if let Some(request) = self.pending_unlock.take() {
                cx.emit(TabChanged);
                self.cancelled_unlock = Some((
                    request.path.clone(),
                    omapdf::reload::Revision::read(&request.path).ok(),
                ));
                self.startup_commands.clear();
                self.input = TextBuffer::default();
                self.set_status("Unlock cancelled".into());
            }
            self.finish_file_prompt();
            if matches!(self.prompt, Some(Prompt::Ask | Prompt::AskNew)) {
                self.ask_unsent = std::mem::take(&mut self.input.text);
            }
            self.prompt = None;
            self.panel = None;
            self.layout_menu = false;
            self.close_preview();
            self.portal_source = None;
            self.close_visual_mark();
            self.selection = None;
            self.count.clear();
            self.sequence.clear();

            cx.notify();
            return;
        }
        if key.key == "f3"
            || (self.panel == Some(Panel::Search) && ctrl_held(&key.modifiers) && key.key == "g")
        {
            self.execute(
                if key.modifiers.shift {
                    "previous_match"
                } else {
                    "next_match"
                },
                window,
                cx,
            );
            cx.stop_propagation();
            return;
        }
        if let Some(prompt) = self.prompt {
            if prompt == Prompt::Command && self.command_key(key, cx) {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if prompt == Prompt::Search && matches!(key.key.as_str(), "enter" | "up" | "down") {
                if self.search_busy {
                    self.search_jump_pending = true;
                } else if !self.search_committed && !self.matches.is_empty() {
                    self.search_committed = true;
                    self.jump_match(cx);
                } else if !self.matches.is_empty() {
                    let backwards = key.key == "up" || key.modifiers.shift;
                    self.match_index = if backwards {
                        (self.match_index + self.matches.len() - 1) % self.matches.len()
                    } else {
                        (self.match_index + 1) % self.matches.len()
                    };
                    self.jump_match(cx);
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if prompt == Prompt::Search && ctrl_held(&key.modifiers) && key.key == "f" {
                self.input.select_all();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ctrl_held(&key.modifiers) && key.key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.input.replace(None, &text, false);
                }
            } else if prompt == Prompt::Filter
                && self.panel == Some(Panel::Toc)
                && matches!(key.key.as_str(), "left" | "right")
            {
                if let Some(&index) = self.visible_headings().get(self.panel_index) {
                    if key.key == "left" {
                        self.collapsed_headings.insert(index);
                    } else {
                        self.collapsed_headings.remove(&index);
                    }
                }
            } else if prompt == Prompt::Filter && matches!(key.key.as_str(), "up" | "down") {
                let length = self.panel_rows().1.len();
                self.panel_index = if key.key == "up" {
                    self.panel_index.saturating_sub(1)
                } else {
                    (self.panel_index + 1).min(length.saturating_sub(1))
                };
                self.panel_scroll
                    .scroll_to_item(self.panel_index, ScrollStrategy::Top);
            } else if self.input.multiline && key.key == "enter" && key.modifiers.shift {
                self.input.replace(None, "\n", false);
            } else if self.input.multiline && matches!(key.key.as_str(), "up" | "down") {
                self.input.move_line(key.key == "up", key.modifiers.shift);
            } else if key.key == "backspace" || (key.modifiers.control && key.key == "w") {
                if key.modifiers.control || key.modifiers.alt {
                    self.input.delete_word();
                } else {
                    self.input.backspace();
                }
                if prompt == Prompt::Filter {
                    self.filter_changed();
                }
            } else if key.key == "enter"
                || matches!(
                    prompt,
                    Prompt::SetMark | Prompt::JumpMark | Prompt::Highlight
                )
            {
                if matches!(
                    prompt,
                    Prompt::SetMark | Prompt::JumpMark | Prompt::Highlight
                ) {
                    self.input.replace(None, text, false);
                }
                let row = if prompt == Prompt::Filter {
                    self.panel_rows().1.get(self.panel_index).cloned()
                } else {
                    None
                };
                let input = std::mem::take(&mut self.input).text;
                self.prompt = None;
                match prompt {
                    Prompt::ExportImage => {
                        self.finish_file_prompt();
                        self.capture_region(RegionAction::Export(PathBuf::from(input)), cx);
                    }
                    Prompt::Password => {
                        if let Some(request) = self.pending_unlock.take() {
                            cx.emit(TabChanged);
                            self.suppress_open_history = !request.record;
                            self.restore_target = request.restore;
                            self.open_password(request.path, request.page, Some(input), cx);
                        }
                    }
                    Prompt::Filter => {
                        self.panel_filter = input;
                        if let Some((label, location)) = row {
                            self.activate_row(label, location, window, cx);
                        }
                    }
                    Prompt::Preference => {
                        if let Some(key) = self.editing_setting.take() {
                            self.change_setting(&key, &input, cx);
                        }
                    }
                    Prompt::Command => self.execute(&input, window, cx),
                    Prompt::Search => self.search(input, cx),
                    Prompt::Page => self.execute(&format!("goto {input}"), window, cx),
                    Prompt::Open => self.open_ordered(PathBuf::from(input), cx),
                    Prompt::EmbedAnnotations => self.embed_annotations(PathBuf::from(input), cx),
                    Prompt::HighlightNote => self.save_highlight_note(&input, cx),
                    Prompt::Ask | Prompt::AskNew => self.send_ask(input, cx),
                    Prompt::ImportLibrary => {
                        self.finish_file_prompt();
                        self.import_argument(&input, cx);
                    }
                    Prompt::ExportLibrary => {
                        self.finish_file_prompt();
                        self.export_library(PathBuf::from(input), cx);
                    }

                    Prompt::Bookmark => self.execute(&format!("add_bookmark {input}"), window, cx),
                    Prompt::Highlight => self.highlight(input.chars().next().unwrap_or('a'), cx),
                    Prompt::SetMark => {
                        if let Some(mark) = input.chars().next().filter(|c| c.is_ascii_alphabetic())
                            && let Some(location) = self.location()
                        {
                            if mark.is_uppercase() {
                                self.library.write().global_marks.insert(mark, location);
                                self.library
                                    .write()
                                    .global_mark_metadata
                                    .insert(mark, omapdf::state::AnnotationMeta::new());
                            } else {
                                self.library
                                    .write()
                                    .documents
                                    .get_mut(&location.document)
                                    .unwrap()
                                    .marks
                                    .insert(mark, location);
                                self.library
                                    .write()
                                    .documents
                                    .get_mut(&self.document.as_ref().unwrap().id)
                                    .unwrap()
                                    .mark_metadata
                                    .insert(mark, omapdf::state::AnnotationMeta::new());
                            }
                            self.persist();
                            self.set_status(format!("Mark {mark} saved"));
                        }
                    }
                    Prompt::JumpMark => {
                        if let Some(mark) = input.chars().next() {
                            let library = self.library.read();
                            let target = if mark.is_uppercase() {
                                library.global_marks.get(&mark)
                            } else {
                                self.document
                                    .as_ref()
                                    .and_then(|doc| library.documents[&doc.id].marks.get(&mark))
                            }
                            .cloned();
                            drop(library);
                            if let Some(target) = target {
                                if let Some(location) = self.location() {
                                    self.history.push(location);
                                }
                                self.restore(target, cx);
                            }
                        }
                    }
                }
            } else if key.key == "delete" {
                self.input.delete();
            } else if matches!(key.key.as_str(), "left" | "right") {
                self.input.step(
                    key.key == "right",
                    key.modifiers.control || key.modifiers.alt,
                    key.modifiers.shift,
                );
            } else if matches!(key.key.as_str(), "home" | "end") {
                self.input
                    .line_edge(key.key == "end", key.modifiers.control, key.modifiers.shift);
            } else if ctrl_held(&key.modifiers) && key.key == "a" {
                self.input.select_all();
            } else if ctrl_held(&key.modifiers)
                && matches!(key.key.as_str(), "c" | "x")
                && prompt != Prompt::Password
            {
                if self.input.selection.is_empty() {
                    cx.stop_propagation();
                    return;
                }
                let selected = self.input.text[self.input.selection.clone()].to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(selected));
                if key.key == "x" {
                    self.input.replace(None, "", false);
                } else {
                    cx.stop_propagation();
                    return;
                }
            } else {
                return;
            }
            if prompt == Prompt::Command {
                self.reset_completion();
            }
            if prompt == Prompt::Search && self.input.text != self.query {
                self.live_search(cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        cx.stop_propagation();
        let mut modifiers = vec![];
        if key.modifiers.alt {
            modifiers.push("alt");
        }
        if ctrl_held(&key.modifiers) {
            modifiers.push("ctrl");
        }
        let text = if text == "space" { " " } else { text };
        if key.modifiers.shift && (text.chars().count() != 1 || key.key == "space") {
            modifiers.push("shift");
        }
        let token = format!(
            "{}{text}",
            if modifiers.is_empty() {
                String::new()
            } else {
                format!("{}-", modifiers.join("-"))
            }
        );
        if self.sequence.is_empty()
            && modifiers.is_empty()
            && text.len() == 1
            && text.as_bytes()[0].is_ascii_digit()
        {
            if self.count.len() < 6 {
                self.count.push_str(text);
            }
            cx.notify();
            return;
        }
        self.sequence.push(token);
        match self.config.binding(&self.sequence) {
            Binding::Exact(command) => {
                let command = command.to_string();
                self.sequence.clear();
                self.execute(&command, window, cx);
            }
            Binding::Prefix => cx.notify(),
            Binding::Missing => {
                self.sequence.clear();
                self.count.clear();
                cx.notify();
            }
        }
    }

    fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = Some(panel);
        self.panel_index = 0;
        self.panel_filter.clear();
        self.prompt(Prompt::Filter, cx);
        if panel == Panel::Toc {
            self.select_current_heading();
        } else {
            self.panel_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// Select the first result. In the table of contents that is the first
    /// heading that matches, not one listed only for what is under it.
    fn filter_changed(&mut self) {
        self.panel_index = 0;
        if self.panel != Some(Panel::Toc) {
            return;
        }
        if self.input.text.trim().is_empty() {
            self.select_current_heading();
            return;
        }
        if let Some(doc) = &self.document {
            self.panel_index = self
                .visible_headings()
                .iter()
                .position(|&index| {
                    omapdf::outline::matches(&doc.outline[index].title, &self.input.text)
                })
                .unwrap_or(0);
        }
        self.panel_scroll
            .scroll_to_item(self.panel_index, ScrollStrategy::Center);
    }

    /// Select the heading being read in the table of contents, or the folded
    /// one it is under, and bring it into view.
    fn select_current_heading(&mut self) {
        let visible = self.visible_headings();
        self.panel_index = self
            .document
            .as_ref()
            .zip(self.current_heading())
            .and_then(|(doc, index)| omapdf::outline::shown(&doc.outline, &visible, index))
            .and_then(|index| visible.binary_search(&index).ok())
            .unwrap_or(0);
        self.panel_scroll
            .scroll_to_item(self.panel_index, ScrollStrategy::Center);
    }

    fn activate_row(
        &mut self,
        label: String,
        location: Option<Location>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(location) = location {
            if let Some(current) = self.location() {
                self.history.push(current);
            }
            self.restore(location, cx);
            self.prompt = None;
            self.panel = None;
        } else if self.panel == Some(Panel::Commands) {
            self.panel = None;
            self.execute(&label, window, cx);
        } else if self.panel == Some(Panel::AiChats) {
            self.panel = None;
            self.prompt = None;
            self.pin_ai_chat(&label, cx);
        }
        cx.notify();
    }

    fn heading_location(&self, doc: &Document, index: usize) -> Location {
        let entry = &doc.outline[index];
        Location {
            document: doc.id.clone(),
            page: entry.page,
            zoom: self.zoom,
            fit: self.fit,
            offset: entry
                .position
                .map(|[x, y]| {
                    [
                        -x / doc.pages[entry.page].width,
                        -y / doc.pages[entry.page].width,
                    ]
                })
                .unwrap_or([0., 0.]),
        }
    }

    /// The heading being read: the last one above a line a quarter of the way
    /// down the view, where scrolling also counts the page.
    fn current_heading(&self) -> Option<usize> {
        let doc = self.document.as_ref()?;
        let page = doc.pages.get(self.page)?;
        if let Some(HeadingShown { index, place }) = self.heading_shown
            && place.is_none_or(|place| place == (self.page, self.scroll.offset()))
        {
            return Some(index);
        }
        let line = (0.25 * self.viewport_size[1] / self.display_width.max(1.)
            - self.local_offset()[1])
            * page.width;
        omapdf::outline::current(&doc.outline, self.page, line)
    }

    /// The document's outline as bars along the left edge, longer for chapters
    /// than for sections, with the one being read in the accent colour.
    /// Pointing at a bar shows its title at once, a click goes there, and a
    /// right-click expands or closes a chapter.
    fn outline_bars(
        &self,
        room: Size<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(doc) = self
            .document
            .as_ref()
            .filter(|doc| self.config.outline_bars && !doc.outline.is_empty())
        else {
            return vec![];
        };
        let theme = &self.appearance;
        let bars = omapdf::outline::bars(&doc.outline, &self.outline_open);
        // The tab marks are at the bottom of the same edge.
        let height = (room.height - self.mark_height).max(room.height / 2.);
        let layout = omapdf::outline::BarLayout::new(bars.len(), height);
        let listed: Vec<usize> = bars.iter().map(|bar| bar.index).collect();
        let current = self
            .current_heading()
            .and_then(|index| omapdf::outline::shown(&doc.outline, &listed, index));
        // A drag that began on the page goes on over the bars.
        let busy = self.selecting || self.region_mode || self.edge_drag.is_some();
        let pointed = self
            .outline_pointer
            .filter(|_| !busy)
            .and_then(|y| layout.row_at(y));
        let mut strip = div()
            .id("outline-bars")
            .absolute()
            .left_0()
            .top(px(layout.top))
            .h(px(layout.height()))
            .w(px(OUTLINE_STRIP))
            .when(!busy, |strip| {
                strip
                    .occlude()
                    .cursor_pointer()
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        this.point_at_outline(Some(event.position), cx);
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.point_at_outline(None, cx);
                        }
                    }))
                    .on_any_mouse_down(cx.listener(
                        move |this, event: &MouseDownEvent, window, cx| {
                            let expand = match event.button {
                                MouseButton::Left => false,
                                MouseButton::Right => true,
                                _ => return,
                            };
                            cx.stop_propagation();
                            this.focus.focus(window);
                            // A double-click goes there once.
                            if !expand && event.click_count > 1 {
                                return;
                            }
                            let y = f32::from(event.position.y) - this.viewport_origin[1];
                            if let Some(row) = layout.row_at(y) {
                                if expand {
                                    this.expand_outline(listed[row], cx);
                                } else {
                                    this.open_outline(listed[row], cx);
                                }
                            }
                        },
                    ))
            });
        for (row, bar) in bars.iter().enumerate() {
            let active = Some(bar.index) == current;
            let hovered = Some(row) == pointed;
            let length = OUTLINE_BARS[bar.level.min(OUTLINE_BARS.len() - 1)];
            // Thicker and in its own colour when a right-click expands it.
            let expandable = omapdf::outline::has_children(&doc.outline, bar.index);
            let thickness = if expandable {
                (layout.pitch * 0.6).clamp(1., 4.)
            } else {
                (layout.pitch * 0.5).clamp(1., 2.)
            };
            strip = strip.child(
                div()
                    .absolute()
                    .left(px(4.))
                    .top(px(layout.center(row) - layout.top - thickness / 2.))
                    .h(px(thickness))
                    .w(px(length))
                    .bg(rgb(if active {
                        theme.accent
                    } else if expandable {
                        OUTLINE_EXPANDABLE
                    } else if hovered {
                        theme.foreground
                    } else {
                        theme.muted
                    }))
                    .opacity(if active || hovered {
                        1.
                    } else if expandable {
                        0.7
                    } else {
                        0.5
                    }),
            );
        }
        let mut elements = vec![strip.into_any_element()];
        if let Some(row) = pointed {
            let index = bars[row].index;
            let entry = &doc.outline[index];
            // Drawn here rather than as a GPUI tooltip, which waits half a
            // second before it shows and again for each next bar.
            let label_left = OUTLINE_STRIP + 4.;
            let widest = (room.width - label_left - 90.).clamp(60., 420.);
            let title = window
                .text_system()
                .line_wrapper(
                    Font {
                        weight: FontWeight::MEDIUM,
                        ..font(theme.font.clone())
                    },
                    px(12.),
                )
                .truncate_line(
                    entry.title.replace('\n', " ").into(),
                    px(widest),
                    "…",
                    &mut Vec::new(),
                );
            let top = (layout.center(row) - OUTLINE_LABEL / 2.)
                .min(room.height - OUTLINE_LABEL)
                .max(0.);
            elements.push(
                div()
                    .absolute()
                    .left(px(label_left))
                    .top(px(top))
                    .h(px(OUTLINE_LABEL))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(self.corner_radius(4.))
                    .shadow_md()
                    .bg(rgb(theme.surface))
                    .text_color(rgb(theme.foreground))
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(
                        div()
                            .text_color(rgb(theme.muted))
                            .child((entry.page + 1).to_string()),
                    )
                    .when(
                        omapdf::outline::has_children(&doc.outline, index),
                        |label| {
                            let open = bars
                                .get(row + 1)
                                .is_some_and(|next| next.level > bars[row].level);
                            label.child(
                                svg()
                                    .path(if open {
                                        "icons/chevron-down.svg"
                                    } else {
                                        "icons/chevron-right.svg"
                                    })
                                    .size(px(12.))
                                    .text_color(rgb(OUTLINE_EXPANDABLE)),
                            )
                        },
                    )
                    .into_any_element(),
            );
        }
        elements
    }

    /// The pointer moved over the outline bars, or left them.
    fn point_at_outline(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let pointer = position.map(|position| f32::from(position.y) - self.viewport_origin[1]);
        if self.outline_pointer != pointer {
            self.outline_pointer = pointer;
            cx.notify();
        }
    }

    /// Show or hide what is under a bar, without going there.
    fn expand_outline(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else {
            return;
        };
        if omapdf::outline::has_children(&doc.outline, index) {
            if !self.outline_open.remove(&index) {
                self.outline_open.insert(index);
            }
            cx.notify();
        }
    }

    /// Go to a bar's heading, leaving a chapter expanded: its sections are
    /// likely wanted next.
    fn open_outline(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(doc) = self.document.clone() else {
            return;
        };
        if index >= doc.outline.len() {
            return;
        }
        if omapdf::outline::has_children(&doc.outline, index) {
            self.outline_open.insert(index);
        }
        self.goto_heading(&doc, index, cx);
    }

    fn goto_heading(&mut self, doc: &Document, index: usize, cx: &mut Context<Self>) {
        if let Some(current) = self.location() {
            self.history.push(current);
        }
        self.restore(self.heading_location(doc, index), cx);
        self.heading_shown = Some(HeadingShown { index, place: None });
        cx.notify();
    }

    fn panel_rows(&self) -> (&'static str, Vec<(String, Option<Location>)>) {
        self.panel_rows_for(self.panel)
    }
    fn panel_rows_for(
        &self,
        panel: Option<Panel>,
    ) -> (&'static str, Vec<(String, Option<Location>)>) {
        let Some(panel) = panel else {
            return ("", vec![]);
        };
        let mut rows: Vec<(String, Option<Location>)> = vec![];
        let title = match panel {
            Panel::Recent => {
                let library = self.library.read();
                for id in &library.recent {
                    if let Some(state) = library.documents.get(id)
                        && !omapdf::document::is_epub(&state.path)
                    {
                        rows.push((
                            state.path.display().to_string(),
                            Some(Location {
                                document: id.clone(),
                                page: state.page,
                                zoom: state.zoom,
                                offset: state.offset,
                                fit: state.fit,
                            }),
                        ));
                    }
                }
                "Recent documents"
            }
            Panel::Bookmarks => {
                let library = self.library.read();
                let mut bookmarks: Vec<_> = library.bookmarks.iter().collect();
                if self.config.sort_bookmarks {
                    bookmarks.sort_by_key(|b| (&b.location.document, b.location.page));
                }
                for bookmark in bookmarks {
                    if !self.panel_global
                        && self
                            .document
                            .as_ref()
                            .is_some_and(|doc| doc.id != bookmark.location.document)
                    {
                        continue;
                    }
                    rows.push((
                        format!("{} · p{}", bookmark.name, bookmark.location.page + 1),
                        Some(bookmark.location.clone()),
                    ));
                }
                "Bookmarks"
            }
            Panel::Highlights => {
                for (id, state) in &self.library.read().documents {
                    if !self.panel_global && self.document.as_ref().is_some_and(|doc| &doc.id != id)
                    {
                        continue;
                    }
                    for fragments in state.highlight_groups() {
                        let highlight = fragments[0];
                        let end_page = fragments.last().unwrap().page;
                        let pages = if end_page == highlight.page {
                            format!("p{}", highlight.page + 1)
                        } else {
                            format!("p{}–{}", highlight.page + 1, end_page + 1)
                        };
                        let text = fragments
                            .iter()
                            .map(|fragment| fragment.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        rows.push((
                            highlight_label(&pages, &text, highlight.note.as_deref()),
                            Some(Location {
                                document: id.clone(),
                                page: highlight.page,
                                zoom: 1.,
                                fit: true,
                                ..Default::default()
                            }),
                        ));
                    }
                }
                "Highlights"
            }
            Panel::Search => {
                if let Some(doc) = &self.document {
                    for &(page, start, end) in &self.matches {
                        let words = &doc.pages[page].words;
                        let snippet = search_snippet(words, start, end).0;
                        rows.push((
                            format!("p{} · {snippet}", page + 1),
                            Some(Location {
                                document: doc.id.clone(),
                                page,
                                zoom: self.zoom,
                                fit: self.fit,
                                ..Default::default()
                            }),
                        ));
                    }
                }
                "Search results"
            }
            Panel::Toc => {
                if let Some(doc) = &self.document {
                    for index in self.visible_headings() {
                        let entry = &doc.outline[index];
                        rows.push((
                            format!(
                                "{}{} · p{}",
                                "    ".repeat(if self.config.flat_toc { 0 } else { entry.depth }),
                                entry.title,
                                entry.page + 1
                            ),
                            Some(self.heading_location(doc, index)),
                        ));
                    }
                }
                "Table of contents"
            }
            Panel::Settings => "Settings",
            Panel::ImportReport => {
                for issue in &self.import_issues {
                    rows.push((issue.clone(), None));
                }
                "Library import / export report"
            }
            Panel::AiChats => {
                for chat in &self.ai_chats {
                    rows.push((ai_chat_label(chat), None));
                }
                "AI chats · Enter: ask this book's questions there"
            }
            Panel::Commands => {
                for command in omapdf::commands::COMMANDS {
                    rows.push((command.to_string(), None));
                }
                "Commands"
            }
            Panel::Help => {
                for text in [
                    "Ctrl+O  Open PDF or DjVu",
                    "o  Enter document path",
                    "O  Recent documents",
                    "j / k  Scroll · Ctrl+PageDown/Up  Page",
                    "123gg  Go to page 123",
                    "+ / −  Zoom · w  Fit width",
                    "/  Search · n / N  Next / previous",
                    "Drag across words to select",
                    "Ctrl+C  Copy selected text",
                    "h  Highlight · H  List highlights",
                    "b  Bookmark · B  List bookmarks",
                    "m<char>  Set mark · '<char>  Jump",
                    "Uppercase marks span documents",
                    "Alt+Left / Right  History",
                    "t  Contents · F8  Dark mode",
                    "Right click / Menu  Context menu",
                    "p  Start / finish portal",
                    "v  Preview nearest portal",
                    ":overview 12  Preview page 12",
                    ":goto_overview  Jump to preview",
                    ":  Command · F11  Fullscreen",
                    "Escape  Close panels / cancel",
                ] {
                    rows.push((keys(text), None));
                }
                "Keyboard reference"
            }
        };
        let filter = if self.prompt == Some(Prompt::Filter) {
            &self.input.text
        } else {
            &self.panel_filter
        };
        if !filter.is_empty() && panel != Panel::Toc {
            let matches = |value: &str| filter_matches(value, filter);
            rows.retain(|(label, _)| {
                matches(label)
                    || (panel == Panel::Commands && matches(omapdf::commands::description(label)))
            });
            if panel == Panel::Commands {
                // Preserve the existing command-name ordering before help-text matches.
                rows.sort_by_key(|(label, _)| !matches(label));
            }
        }
        (title, rows)
    }

    fn apply_loaded_config(&mut self, cx: &mut Context<Self>) {
        cx.emit(TabChanged);
        if self
            .geometry
            .as_ref()
            .is_some_and(|g| g.mode != self.config.layout)
        {
            self.pending_offset = Some(self.local_offset());
            self.tracking_scroll = false;
            self.geometry = None;
        }
        self.dark = self.config.dark;
        self.show_highlights = self.config.highlights;
        self.show_statusbar = self.config.statusbar;
        self.show_toolbar = self.config.toolbar;
        self.rasterizer.set_contrast(self.config.dark_contrast);
        self.rasterizer.set_quality(self.config.render_scale);
        self.rasterizer.set_sharpness(self.config.render_sharpness);
        self.rasterizer
            .set_palette(self.config.document_theme.then_some(DocumentTheme::new(
                self.appearance.background,
                self.appearance.foreground,
                self.appearance.accent,
            )));
        self.motion.set_response(self.config.scroll_response);
        self.motion.cancel();
        self.generation += 1;
        self.raster_tasks.clear();
        self.rasters_dirty = true;
        cx.notify();
    }
    fn reload_config(&mut self, cx: &mut Context<Self>) {
        if let Some(directory) = &self.config.directory {
            match Config::load(directory) {
                Ok(config) => {
                    self.config = config;
                    self.apply_loaded_config(cx);
                    self.settings_message = "Configuration reloaded".into();
                }
                Err(error) => self.settings_message = format!("{error:#}"),
            }
        }
        self.set_status(self.settings_message.clone());
        cx.notify();
    }
    fn reset_preferences(&mut self, cx: &mut Context<Self>) {
        let defaults = Config::default();
        let mut changes: Vec<_> = SETTINGS
            .iter()
            .map(|s| (s.key.to_string(), defaults.value(s.key)))
            .collect();
        for kind in b'a'..=b'z' {
            let key = format!("highlight_color_{}", kind as char);
            changes.push((key.clone(), defaults.value(&key)));
        }
        match self.config.set_preferences(&changes) {
            Ok(()) => {
                self.apply_loaded_config(cx);
                self.settings_message = "Defaults restored".into();
            }
            Err(error) => self.settings_message = format!("{error:#}"),
        }
        self.set_status(self.settings_message.clone());
        cx.notify();
    }

    fn change_setting(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        match self.config.set_preference(key, value) {
            Ok(()) => {
                if key == "page_layout" {
                    self.tracking_scroll = false;
                    self.pending_offset = Some([0., 0.]);
                    self.geometry = None;
                    self.layout_menu = false;
                }
                if matches!(key, "default_dark_mode" | "dark_mode") {
                    self.dark = self.config.dark;
                }
                if key == "show_highlights" {
                    self.show_highlights = self.config.highlights;
                }
                if key == "show_statusbar" {
                    self.show_statusbar = self.config.statusbar;
                }
                if key == "show_toolbar" {
                    self.show_toolbar = self.config.toolbar;
                }
                self.rasterizer.set_contrast(self.config.dark_contrast);
                self.rasterizer.set_quality(self.config.render_scale);
                self.rasterizer.set_sharpness(self.config.render_sharpness);
                self.rasterizer
                    .set_palette(self.config.document_theme.then_some(DocumentTheme::new(
                        self.appearance.background,
                        self.appearance.foreground,
                        self.appearance.accent,
                    )));
                self.motion.set_response(self.config.scroll_response);
                self.motion.cancel();
                self.rasters_dirty = true;
                if key == "document_theme" {
                    self.page_jump = None;
                    self.raster_tasks.clear();
                }
                self.settings_message = "Saved".into();
            }
            Err(error) => {
                self.settings_message = format!("{error:#}");
                self.set_status(self.settings_message.clone());
            }
        }
        self.set_status(self.settings_message.clone());
        cx.notify();
    }

    fn edit_setting(&mut self, key: &str, cx: &mut Context<Self>) {
        self.editing_setting = Some(key.into());
        self.prompt(Prompt::Preference, cx);
        self.input.replace(None, &self.config.value(key), false);
        self.input.selection = 0..self.input.text.len();
    }

    fn step_setting(&mut self, key: &str, step: f32, min: f32, max: f32, cx: &mut Context<Self>) {
        if let Ok(current) = self.config.value(key).parse::<f32>() {
            self.change_setting(key, &format!("{:.2}", (current + step).clamp(min, max)), cx);
        }
    }

    fn open_config(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(directory) = &self.config.directory else {
            return;
        };
        let path = directory.join(name);
        let result = (|| -> anyhow::Result<()> {
            std::fs::create_dir_all(directory)?;
            if !path.exists() {
                let content = match name {
                    "prefs_reference.config" => omapdf::config::DEFAULT_PREFERENCES,
                    "keys_reference.config" => include_str!("../assets/keys.config"),
                    "menu_user.config" => include_str!("../assets/menu.config"),
                    // Sent as is at the start of an AI chat: no comment line.
                    "ai_instructions.md" => "",
                    _ => "# Thinread user configuration\n",
                };
                std::fs::write(&path, content)?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => open_with_default_application(&path),
            Err(error) => self.set_status(format!("{error:#}")),
        }
        cx.notify();
    }

    fn settings_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.appearance;
        let filter = if self.prompt == Some(Prompt::Filter) {
            &self.input.text
        } else {
            &self.panel_filter
        };
        let filter = filter.to_lowercase();
        let mut content = div().flex().flex_col().gap_1();
        let mut section = "";
        for (index, setting) in SETTINGS.iter().copied().enumerate().filter(|(_, s)| {
            format!("{} {} {}", s.title, s.key, s.section)
                .to_lowercase()
                .contains(&filter)
        }) {
            if setting.section != section {
                section = setting.section;
                content = content.child(
                    div()
                        .mt_5()
                        .mb_2()
                        .text_xs()
                        .text_color(rgb(theme.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(section),
                );
            }
            let value = self.config.value(setting.key);
            let mut control = div().flex().items_center().gap_1();
            match setting.kind {
                Kind::Toggle => {
                    let on = value == "1";
                    control = control.child(
                        div()
                            .id(("setting-toggle", index))
                            .w(px(34.))
                            .h(px(20.))
                            .p(px(3.))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(rgb(if on { theme.accent } else { theme.surface }))
                            .child(
                                div()
                                    .size(px(14.))
                                    .rounded_full()
                                    .bg(rgb(theme.foreground))
                                    .when(on, |div| div.ml(px(14.))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_setting(setting.key, if on { "0" } else { "1" }, cx)
                            })),
                    );
                }
                Kind::Number { min, max, step } => {
                    let hover = theme.surface;
                    control = control
                        .child(
                            div()
                                .id(("setting-dec", index))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(self.corner_radius(4.))
                                .cursor_pointer()
                                .hover(move |style| style.bg(rgb(hover)))
                                .child(
                                    svg()
                                        .path("icons/minus.svg")
                                        .size(px(12.))
                                        .text_color(rgb(theme.muted)),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.step_setting(setting.key, -step, min, max, cx)
                                })),
                        )
                        .child(
                            div()
                                .id(("setting-value", index))
                                .min_w(px(42.))
                                .text_center()
                                .text_xs()
                                .cursor_pointer()
                                .text_color(rgb(theme.foreground))
                                .child(
                                    value
                                        .parse::<f32>()
                                        .map(|v| {
                                            format!("{v:.2}")
                                                .trim_end_matches('0')
                                                .trim_end_matches('.')
                                                .to_string()
                                        })
                                        .unwrap_or(value),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.edit_setting(setting.key, cx)
                                })),
                        )
                        .child(
                            div()
                                .id(("setting-inc", index))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(self.corner_radius(4.))
                                .cursor_pointer()
                                .hover(move |style| style.bg(rgb(hover)))
                                .child(
                                    svg()
                                        .path("icons/plus.svg")
                                        .size(px(12.))
                                        .text_color(rgb(theme.muted)),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.step_setting(setting.key, step, min, max, cx)
                                })),
                        );
                }
                Kind::Layout => {
                    control = control.child(
                        div()
                            .id("setting-layout")
                            .px_2()
                            .py_1()
                            .rounded(self.corner_radius(4.))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .cursor_pointer()
                            .text_xs()
                            .child(
                                svg()
                                    .path(match self.config.layout {
                                        LayoutMode::Single => "icons/file.svg",
                                        LayoutMode::Spread => "icons/columns-2.svg",
                                        LayoutMode::Horizontal => "icons/gallery-horizontal.svg",
                                        LayoutMode::Vertical => "icons/gallery-vertical.svg",
                                    })
                                    .size(px(16.))
                                    .text_color(rgb(theme.foreground)),
                            )
                            .tooltip({
                                let appearance = theme.clone();
                                let label =
                                    format!("{} · click to cycle", self.config.layout.label());
                                move |_, cx| {
                                    cx.new(|_| crate::helper::Hint {
                                        label: label.clone().into(),
                                        appearance: appearance.clone(),
                                    })
                                    .into()
                                }
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.change_setting(
                                    "page_layout",
                                    this.config.layout.next().name(),
                                    cx,
                                );
                            })),
                    );
                }
                Kind::Color => {
                    let current = COLORS
                        .iter()
                        .position(|(_, color)| *color == value)
                        .unwrap_or(0);
                    let color = if setting.key == "text_highlight_color" {
                        self.config.selection_color
                    } else {
                        self.config.search_color
                    };
                    control = control.child(
                        div()
                            .id(("setting-color", index))
                            .px_2()
                            .py_1()
                            .rounded(self.corner_radius(4.))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(18.))
                                    .rounded(self.corner_radius(4.))
                                    .bg(rgb(color >> 8)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_setting(
                                    setting.key,
                                    COLORS[(current + 1) % COLORS.len()].1,
                                    cx,
                                )
                            })),
                    );
                }
            }
            content = content.child(
                div()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .id(("setting-label", index))
                                    .text_sm()
                                    .child(setting.title)
                                    .tooltip({
                                        let appearance = theme.clone();
                                        move |_, cx| {
                                            cx.new(|_| crate::helper::Hint {
                                                label: setting.description.into(),
                                                appearance: appearance.clone(),
                                            })
                                            .into()
                                        }
                                    }),
                            )
                            .child(control),
                    ),
            );
        }
        if filter.is_empty() || "highlight palette".contains(&filter) {
            content = content
                .child(
                    div()
                        .mt_5()
                        .text_xs()
                        .text_color(rgb(theme.accent))
                        .child("Highlight palette"),
                )
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children((0..26).map(|index| {
                            let key = format!("highlight_color_{}", (b'a' + index as u8) as char);
                            let color = self.config.highlight_colors[index];
                            div()
                                .id(("palette", index))
                                .size(px(26.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(self.corner_radius(4.))
                                .cursor_pointer()
                                .bg(rgba(color | 0xff))
                                .text_color(rgb(0x101018))
                                .text_xs()
                                .child(((b'a' + index as u8) as char).to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let value = this.config.value(&key);
                                    let current =
                                        COLORS.iter().position(|(_, c)| *c == value).unwrap_or(0);
                                    this.change_setting(
                                        &key,
                                        COLORS[(current + 1) % COLORS.len()].1,
                                        cx,
                                    );
                                }))
                        })),
                );
        }
        let mut panel = div()
            .id("settings-panel")
            .w_full()
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Settings"))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(self.tool(
                                "settings-search",
                                "Find a setting",
                                "filter_settings",
                                false,
                                cx,
                            ))
                            .child(self.tool(
                                "settings-close",
                                "Close settings",
                                "close",
                                false,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .track_scroll(&self.settings_scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_4()
                    .when(
                        matches!(self.prompt, Some(Prompt::Filter | Prompt::Preference)),
                        |v| v.child(self.dialog_input("Find a setting…", cx)),
                    )
                    .child(content)
                    .child(
                        div()
                            .mt_5()
                            .text_xs()
                            .text_color(rgb(theme.accent))
                            .child("Configuration"),
                    )
                    .children(
                        [
                            ("preferences", "User preferences", "prefs_user.config"),
                            ("keybindings", "Keybindings", "keys_user.config"),
                            ("menu", "Right-click menu", "menu_user.config"),
                            ("ai-instructions", "AI instructions", "ai_instructions.md"),
                            ("reference", "Thinread defaults", "prefs_reference.config"),
                        ]
                        .into_iter()
                        .map(|(id, label, file)| {
                            let hover = theme.surface;
                            div()
                                .id(id)
                                .mt_2()
                                .p_2()
                                .rounded(self.corner_radius(4.))
                                .border_1()
                                .border_color(rgb(theme.border))
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .hover(move |style| style.bg(rgb(hover)))
                                .child(label)
                                .child(
                                    svg()
                                        .path("icons/external-link.svg")
                                        .size(px(14.))
                                        .text_color(rgb(theme.muted)),
                                )
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.open_config(file, cx)),
                                )
                        }),
                    ),
            );
        panel = panel.child(
            div()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(rgb(theme.border))
                .flex()
                .items_center()
                .gap_2()
                .child(self.tool(
                    "reload-settings",
                    "Reload settings from disk",
                    "reload_config",
                    false,
                    cx,
                ))
                .child(div().flex_1())
                .child(self.tool(
                    "reset-settings",
                    "Restore default settings",
                    "reset_preferences",
                    false,
                    cx,
                )),
        );
        panel.into_any_element()
    }

    fn page_point(&self, page: usize, position: Point<Pixels>) -> Option<[f32; 2]> {
        let bounds = self.page_bounds.get(&page)?;
        let content = self.document.as_ref()?.pages.get(page)?;
        let scale = f32::from(bounds.size.width) / content.width;
        Some([
            f32::from(position.x - bounds.origin.x) / scale,
            f32::from(position.y - bounds.origin.y) / scale,
        ])
    }
    fn word_at(&self, page: usize, position: Point<Pixels>) -> Option<usize> {
        let [x, y] = self.page_point(page, position)?;
        self.document.as_ref()?.pages.get(page)?.word_at(x, y)
    }
    fn open_context(&mut self, page: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(doc) = &self.document else {
            return;
        };
        let Some(content) = doc.pages.get(page) else {
            return;
        };
        let word = self.word_at(page, position);
        let pdf_point = self.page_point(page, position);
        let contains = |rect: &omapdf::document::Rect| {
            pdf_point.is_some_and(|[x, y]| {
                x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
            })
        };
        let link = content
            .links
            .iter()
            .find(|link| contains(&link.rect))
            .map(|link| link.target.clone());
        let reference = word.and_then(|word| doc.smart_target(page, word));
        let highlight = self.library.read().documents[&doc.id]
            .highlights
            .iter()
            // The last one is drawn on top.
            .rposition(|h| {
                h.page == page && omapdf::highlight::line_boxes(&h.rects).iter().any(contains)
            });
        if let Some(word) = word {
            if !self
                .text_span()
                .and_then(|span| span.range(page, content.words.len()))
                .is_some_and(|range| range.contains(&word))
            {
                self.selection_end_page = None;
                self.selection = Some((word, word));
                self.selection_page = Some(page);
            }
        } else if self.selection_page != Some(page) {
            self.selection = None;
            self.selection_page = None;
        }
        let recolor = highlight
            .zip(pdf_point)
            .is_some_and(|(index, point)| !self.selects_other_range(index, page, point));
        self.page = page;
        self.motion.cancel();
        self.tracking_scroll = false;
        self.selecting = false;
        self.layout_menu = false;
        self.context_scroll.set_offset(point(px(0.), px(0.)));
        self.context_menu = Some(MenuState {
            x: f32::from(position.x),
            y: f32::from(position.y),
            page,
            word,
            link,
            reference,
            highlight,
            recolor,
            active: 0,
        });
        let items = self.context_items();
        if let Some(menu) = &mut self.context_menu {
            menu.active = items
                .iter()
                .position(|item| matches!(item, MenuItem::Action { enabled: true, .. }))
                .unwrap_or(0);
        }
        cx.notify();
    }
    /// Whether the clicked point lies in a selection of several words that does
    /// not simply cover the highlight, so a colour is meant for the selection.
    fn selects_other_range(&self, index: usize, page: usize, [x, y]: [f32; 2]) -> bool {
        let (Some(doc), Some(span)) = (&self.document, self.text_span()) else {
            return false;
        };
        if span.anchor == span.focus {
            return false;
        }
        let Some(fragments) = span.cached(doc) else {
            return true;
        };
        let clicked = fragments
            .iter()
            .filter(|fragment| fragment.page == page)
            .flat_map(|fragment| omapdf::highlight::line_boxes(&fragment.rects))
            .any(|r| x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height);
        let library = self.library.read();
        let state = &library.documents[&doc.id];
        let highlight = &state.highlights[index];
        clicked
            && !state.highlight_groups().iter().any(|parts| {
                parts.iter().any(|part| std::ptr::eq(*part, highlight))
                    && omapdf::selection::matches_highlight(&fragments, parts)
            })
    }
    /// A colour swatch: recolour the clicked highlight, or highlight the selection.
    fn pick_highlight_color(&mut self, kind: char, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        if !menu.recolor {
            self.highlight(kind, cx);
            return;
        }
        let Some(id) = self.document.as_ref().map(|doc| doc.id.clone()) else {
            return;
        };
        let meta = menu.highlight.and_then(|index| {
            let library = self.library.read();
            let highlight = library.documents.get(&id)?.highlights.get(index)?;
            Some(highlight.meta.clone())
        });
        if meta.is_some_and(|meta| self.library.write().set_highlight_kind(&id, &meta, kind)) {
            self.highlight_type = kind;
            self.persist();
            self.set_status("Highlight colour changed".into());
        }
        cx.notify();
    }
    fn context_items(&self) -> Vec<MenuItem> {
        let Some(menu) = self.context_menu.as_ref().or(self.presented_menu.as_ref()) else {
            return vec![];
        };
        let total = self.document.as_ref().map_or(0, |d| d.pages.len());
        let situation = omapdf::context_menu::Situation {
            selected: self.selected().is_some(),
            region: self.region_selection.is_some(),
            previous: menu.page >= self.config.layout.step(),
            next: menu.page + self.config.layout.step() < total,
            dark: self.dark,
        };
        menu.items(&self.config.menu, situation, |command| {
            self.config
                .bindings
                .iter()
                .filter(|(_, bound)| bound.as_str() == command)
                .map(|(keys, _)| omapdf::context_menu::key_hint(keys))
                .min_by_key(|hint| hint.chars().count())
                .unwrap_or_default()
        })
    }
    fn follow_link(&mut self, target: &str, cx: &mut Context<Self>) {
        if let Some(fragment) = target.strip_prefix('#') {
            let (page, coordinates) = fragment
                .split_once('@')
                .map(|(p, c)| (p, Some(c)))
                .unwrap_or((fragment, None));
            if let Some(page) = page
                .parse::<usize>()
                .ok()
                .and_then(|page| page.checked_sub(1))
            {
                self.goto(page, true, cx);
                if let Some((x, y)) = coordinates.and_then(|c| c.split_once(','))
                    && let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>())
                    && x.is_finite()
                    && y.is_finite()
                    && let Some(content) =
                        self.document.as_ref().and_then(|doc| doc.pages.get(page))
                {
                    self.pending_offset = Some([-x / content.width, -y / content.width]);
                }
                cx.notify();
            }
            return;
        }
        if target.starts_with("https://")
            || target.starts_with("http://")
            || target.starts_with("mailto:")
        {
            cx.open_url(target);
            return;
        }
        let (path, page) = target.rsplit_once('#').unwrap_or((target, ""));
        let page = page.parse::<usize>().ok().map(|p| p.saturating_sub(1));
        let lower = path.to_lowercase();
        if [".pdf", ".djvu", ".djv"]
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            if let Some(doc) = &self.document {
                let path = doc
                    .path
                    .parent()
                    .unwrap_or(std::path::Path::new("."))
                    .join(path);
                self.open(path, page, cx);
            }
        } else if let Some(page) = page
            && !omapdf::document::is_epub(std::path::Path::new(path))
        {
            self.goto(page, true, cx);
        } else {
            self.set_status("Unsupported link target".into());
            cx.notify();
        }
    }
    fn context_action(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        self.page = menu.page;
        match action {
            MenuAction::Command(name) => self.execute(&name, window, cx),
            MenuAction::OpenLink => {
                if let Some(link) = menu.link {
                    self.follow_link(&link, cx);
                }
            }
            MenuAction::CopyLink => {
                if let Some(link) = menu.link {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    self.set_status("Link copied".into());
                }
            }
            MenuAction::JumpReference => {
                if let Some((page, word)) = menu.reference {
                    self.goto(page, true, cx);
                    self.selection_end_page = None;
                    self.selection = Some((word, word));
                    self.selection_page = Some(page);
                    self.focus_word(word);
                }
            }
            MenuAction::PreviewReference => {
                if let Some((page, _)) = menu.reference {
                    self.preview(page, cx);
                }
            }
            MenuAction::EditHighlightNote => {
                if let Some(index) = menu.highlight {
                    self.begin_highlight_note(index, cx);
                }
            }
            MenuAction::DeleteHighlight => {
                if let Some(doc) = &self.document
                    && let Some(index) = menu.highlight
                {
                    let uuid = self.library.read().documents[&doc.id]
                        .highlights
                        .get(index)
                        .map(|h| h.meta.uuid.clone());
                    if let Some(uuid) = uuid {
                        self.library.write().delete_annotation(&uuid);
                        self.persist();
                    }
                }
            }
        }
        cx.notify();
    }
    fn context_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(menu) = self
            .context_menu
            .clone()
            .or_else(|| self.presented_menu.clone())
        else {
            return div().into_any_element();
        };
        let items = self.context_items();
        let height: f32 = items
            .iter()
            .map(|item| match item {
                MenuItem::Separator => 9.,
                MenuItem::Colors => 34.,
                MenuItem::Layouts => 38.,
                _ => 30.,
            })
            .sum::<f32>()
            + 8.;
        let viewport = self.reader_viewport(window);
        let viewport = [f32::from(viewport.width), f32::from(viewport.height)];
        let [x, y] = menu.position(viewport, height);
        let theme = &self.appearance;
        div()
            .id("context-menu")
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .opacity(self.menu_opacity)
            .flex()
            .flex_col()
            .absolute()
            .left(px(x))
            .top(px(y - 5. * (1. - self.menu_opacity)))
            .w(px(260.))
            .max_h(px((viewport[1] - 8.).max(80.)))
            .overflow_y_scroll()
            .track_scroll(&self.context_scroll)
            .p_1()
            .rounded(self.corner_radius(6.))
            .bg(rgb(theme.panel))
            .border_1()
            .border_color(rgb(theme.border))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
            .children(items.into_iter().enumerate().map(|(index, item)| {
                match item {
                    MenuItem::Separator => div()
                        .mx_2()
                        .my_1()
                        .h(px(1.))
                        .bg(rgb(theme.border))
                        .into_any_element(),
                    MenuItem::Colors => div()
                        .id(("menu-colors", index))
                        .flex_shrink_0()
                        .h(px(34.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .children(b"abghxz".iter().copied().enumerate().map(|(i, kind)| {
                            let color = self.config.highlight_colors[(kind - b'a') as usize];
                            div()
                                .id(("menu-color", i))
                                .size(px(22.))
                                .rounded(self.corner_radius(4.))
                                .cursor_pointer()
                                .bg(rgba(color | 0xff))
                                .border_1()
                                .border_color(rgb(theme.border))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pick_highlight_color(kind as char, cx);
                                }))
                        }))
                        .into_any_element(),
                    MenuItem::Layouts => div()
                        .id(("menu-layouts", index))
                        .flex_shrink_0()
                        .h(px(38.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .children(LayoutMode::ALL.into_iter().enumerate().map(|(i, mode)| {
                            let icon = match mode {
                                LayoutMode::Single => "file",
                                LayoutMode::Spread => "columns-2",
                                LayoutMode::Horizontal => "gallery-horizontal",
                                LayoutMode::Vertical => "gallery-vertical",
                            };
                            let hover = theme.surface;
                            div()
                                .id(("menu-layout", i))
                                .w(px(48.))
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(self.corner_radius(4.))
                                .cursor_pointer()
                                .when(mode == self.config.layout, |div| {
                                    div.bg(rgb(theme.selection))
                                })
                                .hover(move |style| style.bg(rgb(hover)))
                                .child(
                                    svg()
                                        .path(format!("icons/{icon}.svg"))
                                        .size(px(16.))
                                        .text_color(rgb(if mode == self.config.layout {
                                            theme.accent
                                        } else {
                                            theme.foreground
                                        })),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.change_setting("page_layout", mode.name(), cx);
                                }))
                        }))
                        .into_any_element(),
                    MenuItem::Action {
                        action,
                        label,
                        icon,
                        hint,
                        enabled,
                    } => {
                        let hover = theme.surface;
                        div()
                            .id(("context-item", index))
                            .flex_shrink_0()
                            .h(px(30.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(self.corner_radius(4.))
                            .text_color(rgb(if enabled {
                                theme.foreground
                            } else {
                                theme.muted
                            }))
                            .when(enabled, |div| {
                                div.cursor_pointer()
                                    .hover(move |style| style.bg(rgb(hover)))
                            })
                            .when(enabled && index == menu.active, |div| {
                                div.bg(rgb(theme.selection))
                            })
                            .child(
                                svg()
                                    .path(format!("icons/{icon}.svg"))
                                    .size(px(14.))
                                    .text_color(rgb(if enabled {
                                        theme.foreground
                                    } else {
                                        theme.muted
                                    })),
                            )
                            .child(div().flex_1().text_size(px(12.)).child(label))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme.muted))
                                    .child(hint),
                            )
                            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                if enabled
                                    && let Some(menu) = &mut this.context_menu
                                    && menu.active != index
                                {
                                    menu.active = index;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if enabled {
                                    this.context_action(action.clone(), window, cx);
                                }
                            }))
                            .into_any_element()
                    }
                }
            }))
            .into_any_element()
    }

    fn page_element(&self, page_index: usize, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let mut page_view = div()
            .id(("page-input", page_index))
            .relative()
            .flex_shrink_0()
            .w(px(width))
            .bg(rgb(if self.config.document_theme {
                self.appearance.background
            } else if self.dark {
                0x000000
            } else {
                0xffffff
            }))
            .when(!self.config.layout.continuous(), |div| {
                div.rounded(self.corner_radius(4.)).shadow_lg()
            });
        {
            let doc = self.document.as_ref().unwrap();
            let page = &doc.pages[page_index];
            let scale = width / page.width;
            page_view = page_view.h(px(page.height * scale));
            if let Some((_, image)) = self.raster_images.get(&page_index) {
                let image = image.clone();
                let corners: Corners<Pixels> = self
                    .corner_radius(if self.config.layout.continuous() {
                        0.
                    } else {
                        4.
                    })
                    .into();
                page_view = page_view.child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |bounds, _, window, _| {
                            let device_scale = window.scale_factor();
                            let mut painted = bounds;
                            let native = image.size(0);
                            // During zoom, keep the previous raster scaled until its replacement arrives.
                            if (f32::from(bounds.size.width) * device_scale - native.width.0 as f32)
                                .abs()
                                <= 1.
                            {
                                painted.origin.x = px((f32::from(bounds.origin.x) * device_scale)
                                    .round()
                                    / device_scale);
                                painted.origin.y = px((f32::from(bounds.origin.y) * device_scale)
                                    .round()
                                    / device_scale);
                                painted.size.width =
                                    px((native.width.0 as f32 - 0.001) / device_scale);
                                painted.size.height =
                                    px((native.height.0 as f32 - 0.001) / device_scale);
                            }
                            let _ = window.paint_image(painted, corners, image.clone(), 0, false);
                        },
                    )
                    .absolute()
                    .size_full(),
                );
            }
            let paint_box = |rect: omapdf::document::Rect, color: u32| {
                let alpha = (color & 0xff).min(85);
                div()
                    .absolute()
                    .left(px(rect.x * scale - 1.5))
                    .top(px(rect.y * scale - 0.75))
                    .w(px(rect.width * scale + 3.))
                    .h(px(rect.height * scale + 1.5))
                    .rounded(self.corner_radius(4.))
                    .bg(rgba((color & 0xffffff00) | alpha))
            };
            let mut overlays = self.overlays.borrow_mut();
            if self.show_highlights {
                for &(kind, rect) in overlays.saved(page_index) {
                    page_view = page_view.child(paint_box(
                        rect,
                        self.config.highlight_colors[(kind.to_ascii_lowercase() as usize)
                            .saturating_sub('a' as usize)
                            % 26],
                    ));
                }
            }
            if let Some(mark) = self.visual_mark.filter(|mark| mark.page == page_index) {
                page_view = page_view.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(mark.rect.y * scale))
                        .w(px(page.width * scale))
                        .h(px(mark.rect.height * scale))
                        .bg(rgba((self.appearance.accent << 8) | 35))
                        .border_b_1()
                        .border_color(rgba((self.appearance.accent << 8) | 180)),
                );
            }
            // A forward search into a formula: its glyphs, not whole words.
            let glyphs = self
                .sync_glyphs
                .as_ref()
                .filter(|glyphs| {
                    glyphs.page == page_index
                        && self
                            .document
                            .as_ref()
                            .is_some_and(|doc| doc.id == glyphs.document)
                        && self.selection == Some(glyphs.words)
                        && self.selection_page == Some(page_index)
                        && self.selection_end_page.is_none()
                })
                .map(|glyphs| &glyphs.rects);
            let selected_range = self
                .text_span()
                .filter(|_| glyphs.is_none())
                .and_then(|span| span.range(page_index, page.words.len()));
            let page_matches = if self.matches.is_empty() {
                &[][..]
            } else {
                let start = self.matches.partition_point(|&(p, _, _)| p < page_index);
                let end = self.matches[start..].partition_point(|&(p, _, _)| p == page_index);
                &self.matches[start..start + end]
            };
            let (selected, matched) = overlays.transient(
                page_index,
                &page.words,
                selected_range,
                page_matches,
                self.search_generation,
                self.show_highlights,
            );
            for (rects, color) in [
                (selected, self.config.selection_color),
                (matched, self.config.search_color),
                (
                    glyphs.map_or(&[][..], Vec::as_slice),
                    self.config.selection_color,
                ),
            ] {
                for &rect in rects {
                    page_view = page_view.child(paint_box(rect, color));
                }
            }
            drop(overlays);
            let library = self.library.read();
            if self.show_highlights
                && let Some(state) = self
                    .document
                    .as_ref()
                    .and_then(|doc| library.documents.get(&doc.id))
            {
                // Invisible boxes over the highlights with a note: resting on one shows it.
                let noted = state
                    .highlights
                    .iter()
                    .filter(|h| h.page == page_index)
                    .filter_map(|h| Some((h, h.note.as_ref().filter(|n| !n.trim().is_empty())?)))
                    .flat_map(|(h, note)| {
                        omapdf::highlight::line_boxes(&h.rects)
                            .into_iter()
                            .map(move |rect| (rect, SharedString::from(note.clone())))
                    });
                for (i, (rect, label)) in noted.enumerate() {
                    let appearance = self.appearance.clone();
                    page_view = page_view.child(paint_box(rect, 0).id(("note", i)).tooltip(
                        move |_, cx| {
                            cx.new(|_| crate::helper::Hint {
                                label: label.clone(),
                                appearance: appearance.clone(),
                            })
                            .into()
                        },
                    ));
                }
            }
            for (i, link) in page.links.iter().enumerate() {
                let target = link.target.clone();
                let rect = link.rect;
                page_view = page_view.child(
                    div()
                        .id(("link", i))
                        .absolute()
                        .left(px(rect.x * scale))
                        .top(px(rect.y * scale))
                        .w(px(rect.width * scale))
                        .h(px(rect.height * scale))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .hover(|style| style.bg(rgba(0x5d9cec44)))
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if event.is_right_click() {
                                return;
                            }
                            this.follow_link(&target, cx);
                        })),
                );
            }
        }
        if let Some((_, region)) = &self.region_selection {
            let scale = width / self.document.as_ref().unwrap().pages[page_index].width;
            for slice in region
                .slices
                .iter()
                .filter(|slice| slice.page == page_index)
            {
                page_view = page_view.child(
                    div()
                        .absolute()
                        .left(px(slice.source.x * scale))
                        .top(px(slice.source.y * scale))
                        .w(px(slice.source.width * scale))
                        .h(px(slice.source.height * scale))
                        .border_2()
                        .border_color(rgb(self.appearance.accent))
                        .bg(rgba((self.appearance.accent << 8) | 25)),
                );
            }
        }
        let reader = cx.entity();
        page_view = page_view
            .cursor_text()
            .when(self.region_mode, |view| view.cursor(CursorStyle::Crosshair))
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, _, cx| {
                        reader.update(cx, |reader, _| {
                            reader.page_bounds.insert(page_index, bounds);
                        })
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.context_menu = None;
                    if this.prompt == Some(Prompt::Search) {
                        this.prompt = None;
                    }
                    this.motion.cancel();
                    this.tracking_scroll = false;
                    this.page = page_index;
                    this.selection_end_page = None;
                    this.region_selection = None;
                    let word = this.word_at(page_index, event.position);
                    // On macOS Ctrl+click is a right click, so Cmd+click does this.
                    if ctrl_held(&event.modifiers) {
                        // SyncTeX inverse search when the PDF has SyncTeX data, else smart jump.
                        if !this.synctex_inverse(page_index, event.position, cx)
                            && let Some((page, word)) = word.and_then(|word| {
                                this.document.as_ref()?.smart_target(page_index, word)
                            })
                        {
                            this.goto(page, true, cx);
                            this.selection_page = Some(page);
                            this.selection = Some((word, word));
                            this.focus_word(word);
                        }
                    } else if this.visual_scroll
                        && (this.visual_mark.is_some() || this.visual_task.is_some())
                    {
                        this.move_visual(0, Some(this.visual_seed(event.position)), cx);
                    } else {
                        this.selection_page = Some(page_index);
                        this.selection = word.map(|word| (word, word));
                        this.selecting = word.is_some();
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_context(page_index, event.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.selecting
                    && let Some(word) = this.word_at(page_index, event.position)
                    && let Some((start, end)) = this.selection
                    && (word != end
                        || this
                            .selection_end_page
                            .unwrap_or(this.selection_page.unwrap_or(this.page))
                            != page_index)
                {
                    this.selection_end_page = Some(page_index);
                    this.selection = Some((start, word));
                    cx.notify();
                }
            }));
        page_view.into_any_element()
    }

    fn tool(
        &self,
        id: &'static str,
        label: &'static str,
        command: &'static str,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = match command {
            "open_document" => "icons/folder-open.svg",
            "goto_toc" => "icons/book-open.svg",
            "collapse_toc" => "icons/chevrons-up.svg",
            "expand_toc" => "icons/chevrons-down.svg",
            "search" | "filter_settings" => "icons/search.svg",
            "previous_match" => "icons/chevron-left.svg",
            "next_match" => "icons/chevron-right.svg",
            "goto_highlight" => "icons/bookmark.svg",
            "previous_page" => "icons/chevron-left.svg",
            "next_page" => "icons/chevron-right.svg",
            "zoom_out" => "icons/minus.svg",
            "zoom_in" => "icons/plus.svg",
            "layout_menu" => match self.config.layout {
                LayoutMode::Single => "icons/file.svg",
                LayoutMode::Spread => "icons/columns-2.svg",
                LayoutMode::Horizontal => "icons/gallery-horizontal.svg",
                LayoutMode::Vertical => "icons/gallery-vertical.svg",
            },
            "fit_to_page_width" if self.fit_height => "icons/file.svg",
            "fit_to_page_width" => "icons/scan.svg",
            "settings" => "icons/settings.svg",
            "toggle_dark_mode" if self.dark || self.config.document_theme => "icons/sun.svg",
            "toggle_dark_mode" => "icons/moon.svg",
            "reload_config" => "icons/refresh-cw.svg",
            "reset_preferences" => "icons/rotate-ccw.svg",
            "close" => "icons/x.svg",
            _ => "icons/command.svg",
        };
        let theme = self.appearance.clone();
        let tooltip_theme = theme.clone();
        let hover = theme.surface;
        div()
            .id(id)
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(self.corner_radius(4.))
            .cursor_pointer()
            .text_color(rgb(if active {
                theme.accent
            } else {
                theme.foreground
            }))
            .when(active, |div| div.bg(rgb(theme.selection)))
            .hover(move |style| style.bg(rgb(hover)))
            .child(svg().path(path).size(px(16.)).text_color(rgb(if active {
                theme.accent
            } else {
                theme.foreground
            })))
            .when(id.starts_with("welcome"), |div| {
                div.w_auto().px_3().gap_2().child(label)
            })
            .tooltip(move |_, cx| {
                cx.new(|_| crate::helper::Hint {
                    label: label.into(),
                    appearance: tooltip_theme.clone(),
                })
                .into()
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_right_click() {
                    return;
                }
                this.focus.focus(window);
                this.context_menu = None;
                if command != "layout_menu" {
                    this.layout_menu = false;
                }
                let panel = match command {
                    "goto_toc" => Some(Panel::Toc),
                    "goto_highlight" => Some(Panel::Highlights),
                    "settings" => Some(Panel::Settings),
                    "search" => Some(Panel::Search),
                    _ => None,
                };
                if id == "fit-button" {
                    this.execute(
                        if this.fit && !this.fit_height {
                            "fit_to_page"
                        } else {
                            "fit_to_page_width"
                        },
                        window,
                        cx,
                    );
                } else if panel.is_some() && this.panel == panel {
                    this.panel = None;
                    this.prompt = None;
                } else {
                    this.execute(command, window, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn search_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.appearance;
        let editing = self.prompt == Some(Prompt::Search);
        let text = if editing {
            &self.input.text
        } else {
            &self.query
        };
        let input_display = if editing && !text.is_empty() {
            self.input_text("")
        } else if text.is_empty() {
            StyledText::new("Search…").into_any_element()
        } else {
            StyledText::new(text.clone()).into_any_element()
        };
        let entity = cx.entity();
        let focus = self.focus.clone();
        let field = div()
            .id("search-field")
            .relative()
            .h(px(SEARCH_FIELD_HEIGHT))
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_1()
            .rounded(self.corner_radius(6.))
            .border_1()
            .border_color(rgb(if editing { theme.accent } else { theme.border }))
            .bg(rgb(theme.surface))
            .text_sm()
            .overflow_hidden()
            .cursor_text()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(input_display),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window);
                    if this.prompt != Some(Prompt::Search) {
                        this.prompt = Some(Prompt::Search);
                        this.input = TextBuffer::default();
                        this.input.replace(None, &this.query, false);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when(editing, |field| Self::input_mouse(field, cx))
            .when(editing, |field| {
                field.child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, cx| {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, entity.clone()),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            });
        // Neovim-style search count, shown as virtual text inside the field.
        let count = if self.search_busy {
            if let Some(doc) = &self.document
                && doc.indexed_pages() < doc.pages.len()
            {
                format!("indexing {}/{}", doc.indexed_pages(), doc.pages.len())
            } else {
                "searching…".to_owned()
            }
        } else if self.query.trim().is_empty() {
            String::new()
        } else if self.matches.is_empty() {
            "no matches".to_owned()
        } else {
            format!("{}/{}", self.match_index + 1, self.matches.len())
        };
        let count = if let Some(error) = &self.search_error {
            let error: SharedString = format!("Invalid expression: {error}").into();
            let appearance = theme.clone();
            div()
                .id("search-count")
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(theme.accent))
                .child("invalid")
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::helper::Hint {
                        label: error.clone(),
                        appearance: appearance.clone(),
                    })
                    .into()
                })
        } else {
            div()
                .id("search-count")
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child(count)
        };
        let field = field.child(count).children(
            [
                (
                    "case",
                    "icons/case-sensitive.svg",
                    "Match case",
                    self.search_case,
                ),
                (
                    "word",
                    "icons/whole-word.svg",
                    "Whole words",
                    self.search_words,
                ),
                (
                    "regex",
                    "icons/regex.svg",
                    "Regular expression",
                    self.regex_search,
                ),
            ]
            .into_iter()
            .map(|(id, icon, hint, active)| {
                let hover = theme.panel;
                div()
                    .id(id)
                    .size(px(24.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(self.corner_radius(4.))
                    .cursor_pointer()
                    .when(active, |view| view.bg(rgb(theme.selection)))
                    .hover(move |style| style.bg(rgb(hover)))
                    .child(svg().path(icon).size(px(14.)).text_color(rgb(if active {
                        theme.accent
                    } else {
                        theme.muted
                    })))
                    .tooltip({
                        let appearance = theme.clone();
                        move |_, cx| {
                            cx.new(|_| crate::helper::Hint {
                                label: hint.into(),
                                appearance: appearance.clone(),
                            })
                            .into()
                        }
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_right_click() {
                            return;
                        }
                        match id {
                            "case" => this.search_case = !this.search_case,
                            "word" => this.search_words = !this.search_words,
                            _ => this.regex_search = !this.regex_search,
                        }
                        if this.prompt != Some(Prompt::Search) {
                            this.input = TextBuffer::default();
                            this.input.replace(None, &this.query, false);
                            this.prompt = Some(Prompt::Search);
                        }
                        this.focus.focus(window);
                        this.live_search(cx);
                    }))
            }),
        );
        let panel = div()
            .id("search-panel")
            .occlude()
            .size_full()
            .flex()
            .flex_col()
            .p(px(SEARCH_PADDING))
            .gap(px(SEARCH_PADDING));
        // The input is the last line; results stack above it.
        if search_collapsed(self.config.search_height) {
            return panel.child(field).into_any_element();
        }
        let gutter = (self
            .document
            .as_ref()
            .map_or(1, |doc| doc.pages.len().to_string().len()) as f32)
            * 8.
            + 4.;
        panel
            .child(
                uniform_list(
                    "search-results",
                    self.matches.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .filter_map(|index| {
                                let &(page, start, end) = this.matches.get(index)?;
                                let content = &this.document.as_ref()?.pages[page];
                                let (snippet, lead, matched) =
                                    search_snippet(&content.words, start, end);
                                let theme = &this.appearance;
                                let hover = theme.surface;
                                Some(
                                    div()
                                        .id(("search-result", index))
                                        .w_full()
                                        .h(px(SEARCH_ROW_HEIGHT))
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .rounded(this.corner_radius(4.))
                                        .cursor_pointer()
                                        .when(index == this.match_index, |view| {
                                            view.bg(rgb(theme.selection))
                                        })
                                        .hover(move |style| style.bg(rgb(hover)))
                                        .child(
                                            div()
                                                .w(px(gutter))
                                                .flex_shrink_0()
                                                .flex()
                                                .justify_end()
                                                .text_xs()
                                                .text_color(rgb(theme.muted))
                                                .child((page + 1).to_string()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_sm()
                                                .child(StyledText::new(snippet).with_highlights([
                                                    (
                                                        lead..lead + matched,
                                                        HighlightStyle {
                                                            color: Some(rgb(theme.accent).into()),
                                                            font_weight: Some(FontWeight::SEMIBOLD),
                                                            ..Default::default()
                                                        },
                                                    ),
                                                ])),
                                        )
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                if event.is_right_click() {
                                                    return;
                                                }
                                                this.match_index = index;
                                                this.search_committed = true;
                                                this.jump_match(cx);
                                                this.focus.focus(window);
                                            },
                                        )),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.search_scroll.clone())
                .flex_1()
                .min_h_0(),
            )
            .child(field)
            .into_any_element()
    }

    fn visible_headings(&self) -> Vec<usize> {
        let filter = if self.prompt == Some(Prompt::Filter) {
            &self.input.text
        } else {
            &self.panel_filter
        };
        self.document
            .as_ref()
            .map(|doc| {
                omapdf::outline::visible(
                    &doc.outline,
                    &self.collapsed_headings,
                    filter,
                    self.config.flat_toc,
                )
            })
            .unwrap_or_default()
    }

    fn corner_radius(&self, pixels: f32) -> Pixels {
        px(if self.config.rounded_corners {
            pixels
        } else {
            0.
        })
    }

    fn panel_content(&self, panel: Option<Panel>, cx: &mut Context<Self>) -> AnyElement {
        if panel == Some(Panel::Settings) {
            return self.settings_panel(cx);
        }
        if panel == Some(Panel::Search) {
            return self.search_panel(cx);
        }
        let (title, rows) = self.panel_rows_for(panel);
        let headings = self.visible_headings();
        let theme = &self.appearance;
        let field = self.dialog_input("Filter…", cx);
        div()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                svg()
                                    .path(match panel {
                                        Some(Panel::Toc) => "icons/book-open.svg",
                                        Some(Panel::Bookmarks | Panel::Highlights) => {
                                            "icons/bookmark.svg"
                                        }
                                        Some(Panel::Recent) => "icons/folder-open.svg",
                                        _ => "icons/command.svg",
                                    })
                                    .size(px(16.))
                                    .text_color(rgb(theme.muted)),
                            )
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(panel == Some(Panel::Toc) && !self.config.flat_toc, |v| {
                                v.child(self.tool(
                                    "toc-collapse-all",
                                    "Collapse all",
                                    "collapse_toc",
                                    false,
                                    cx,
                                ))
                                .child(self.tool(
                                    "toc-expand-all",
                                    "Expand all",
                                    "expand_toc",
                                    false,
                                    cx,
                                ))
                            })
                            .child(self.tool("panel-close", "Close · Escape", "close", false, cx)),
                    ),
            )
            .child(div().px_4().pb_3().child(field))
            .child(if rows.is_empty() {
                div()
                    .flex_1()
                    .p_4()
                    .text_color(rgb(theme.muted))
                    .child(
                        if panel == Some(Panel::Toc)
                            && self
                                .document
                                .as_ref()
                                .is_some_and(|doc| doc.outline.is_empty())
                        {
                            "This document has no table of contents."
                        } else {
                            "No results"
                        },
                    )
                    .into_any_element()
            } else {
                uniform_list(
                    "panel-rows",
                    rows.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let theme = &this.appearance;
                        let hover = theme.surface;
                        range
                            .filter_map(|i| {
                                let (label, location) = rows.get(i)?.clone();
                                let heading = if panel == Some(Panel::Toc) {
                                    headings.get(i).and_then(|&index| {
                                        this.document.as_ref().map(|doc| {
                                            (
                                                index,
                                                &doc.outline[index],
                                                doc.outline.get(index + 1).is_some_and(|entry| {
                                                    entry.depth > doc.outline[index].depth
                                                }),
                                            )
                                        })
                                    })
                                } else {
                                    None
                                };
                                let mut row = div()
                                    .id(("row", i))
                                    // Rows of a uniform list share one height,
                                    // so every highlight has room for a note.
                                    .h(px(if panel == Some(Panel::Highlights) {
                                        56.
                                    } else {
                                        36.
                                    }))
                                    .px_2()
                                    .py_2()
                                    .rounded(this.corner_radius(4.))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(rgb(hover)))
                                    .when(i == this.panel_index, |v| v.bg(rgb(theme.selection)));
                                if let Some((index, entry, children)) = heading {
                                    let depth = if this.config.flat_toc { 0 } else { entry.depth };
                                    let folded = this.collapsed_headings.contains(&index);
                                    row = row
                                        .pl(px(8. + depth as f32 * 18.))
                                        .child(
                                            div()
                                                .id(("heading-fold", index))
                                                .size(px(18.))
                                                .flex_shrink_0()
                                                .cursor_pointer()
                                                .when(children && !this.config.flat_toc, |v| {
                                                    v.child(
                                                        svg()
                                                            .path(if folded {
                                                                "icons/chevron-right.svg"
                                                            } else {
                                                                "icons/chevron-down.svg"
                                                            })
                                                            .size(px(14.))
                                                            .text_color(rgb(theme.muted)),
                                                    )
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if children {
                                                        if !this.collapsed_headings.remove(&index) {
                                                            this.collapsed_headings.insert(index);
                                                        }
                                                        this.panel_index = i;
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .when(depth == 0, |v| {
                                                    v.font_weight(FontWeight::SEMIBOLD)
                                                })
                                                .child(entry.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .text_color(rgb(theme.muted))
                                                .child((entry.page + 1).to_string()),
                                        );
                                } else if panel == Some(Panel::Highlights) {
                                    let (text, note) = match label.split_once('\n') {
                                        Some((text, note)) => (text, Some(note)),
                                        None => (label.as_str(), None),
                                    };
                                    row = row.w_full().child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(div().truncate().child(text.to_owned()))
                                            .when_some(note, |v, note| {
                                                v.child(
                                                    div()
                                                        .truncate()
                                                        .text_color(rgb(theme.accent))
                                                        .child(note.replace('\n', " ")),
                                                )
                                            }),
                                    );
                                    if let Some(note) = note {
                                        let note = SharedString::from(note.to_owned());
                                        let appearance = theme.clone();
                                        row = row.tooltip(move |_, cx| {
                                            cx.new(|_| crate::helper::Hint {
                                                label: note.clone(),
                                                appearance: appearance.clone(),
                                            })
                                            .into()
                                        });
                                    }
                                } else {
                                    row = row.child(
                                        div().min_w_0().text_ellipsis().child(label.clone()),
                                    );
                                }
                                if panel == Some(Panel::Commands) {
                                    let description = omapdf::commands::description(&label);
                                    if !description.is_empty() {
                                        row = row.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .text_xs()
                                                .text_color(rgb(theme.muted))
                                                .child(description),
                                        );
                                        let appearance = theme.clone();
                                        row = row.tooltip(move |_, cx| {
                                            cx.new(|_| crate::helper::Hint {
                                                label: description.into(),
                                                appearance: appearance.clone(),
                                            })
                                            .into()
                                        });
                                    }
                                }
                                Some(row.on_click(cx.listener(move |this, _, window, cx| {
                                    this.activate_row(label.clone(), location.clone(), window, cx)
                                })))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.panel_scroll.clone())
                .flex_1()
                .min_h_0()
                .px_2()
                .pb_3()
                .into_any_element()
            })
            .into_any_element()
    }

    fn dialog_input(&self, placeholder: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let editing = matches!(self.prompt, Some(Prompt::Filter | Prompt::Preference));
        let text = if editing {
            &self.input.text
        } else {
            &self.panel_filter
        };
        let display = if editing && !text.is_empty() {
            self.input_text("")
        } else if text.is_empty() {
            placeholder.into_any_element()
        } else {
            text.clone().into_any_element()
        };
        let entity = cx.entity();
        let focus = self.focus.clone();
        div()
            .id("dialog-input")
            .relative()
            .px_3()
            .py_2()
            .rounded(self.corner_radius(6.))
            .border_1()
            .border_color(rgb(self.appearance.border))
            .bg(rgb(self.appearance.surface))
            .child(display)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window);
                    if !matches!(this.prompt, Some(Prompt::Filter | Prompt::Preference)) {
                        this.prompt = Some(Prompt::Filter);
                        this.input = TextBuffer::default();
                        this.input.replace(None, &this.panel_filter, false);
                    }
                    cx.notify();
                }),
            )
            .when(editing, |v| Self::input_mouse(v, cx).cursor_text())
            .when(editing, |v| {
                v.child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, cx| {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, entity.clone()),
                                cx,
                            )
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    /// The sidebar: page thumbnails, shown with `toggle_thumbnails`. It floats
    /// over the pages, so opening it leaves them as they are, and stays until
    /// it is closed; a click on it makes Escape close it. The strip along its
    /// top moves it; its right edge, bottom edge and bottom-right corner resize
    /// it, and a short document keeps it short.
    fn sidebar(
        &mut self,
        room_width: f32,
        room_height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.appearance.clone();
        // Kept inside the page area and clear of the tab marks, wherever it
        // was put in a larger window.
        let inset = self.mark_inset;
        let width = self
            .config
            .sidebar_width
            .clamp(SIDEBAR_MIN, SIDEBAR_MAX)
            .min(room_width - inset)
            .max(SIDEBAR_MIN.min(room_width));
        let left = self.config.sidebar_x.min(room_width - width).max(inset);
        let width = width.min((room_width - left).max(0.));
        let top = self
            .config
            .sidebar_y
            .min(room_height - SIDEBAR_MIN_HEIGHT)
            .max(0.);
        let room = (room_height - top - SIDEBAR_GAP).max(0.);
        let greatest = if self.config.sidebar_height > 0. {
            self.config.sidebar_height.max(SIDEBAR_MIN_HEIGHT)
        } else {
            room
        };
        // Strip, list and the 1 px border above and below. The least height
        // only limits dragging: a short list keeps the sidebar shorter.
        let natural = SIDEBAR_STRIP + self.sidebar_body_height(width) + 2.;
        let height = greatest.min(natural).min(room);
        let body = self.sidebar_thumbnails(width, window, cx);
        let strip_hover = theme.border;
        // The strip along the top moves the sidebar; a double-click puts it back.
        let strip = div()
            .id("sidebar-move")
            .h(px(SIDEBAR_STRIP))
            .w_full()
            .flex_shrink_0()
            .cursor(CursorStyle::OpenHand)
            .hover(move |style| style.bg(rgb(strip_hover)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.sidebar_focused = true;
                    if event.click_count >= 2 {
                        this.config.sidebar_x = SIDEBAR_GAP;
                        this.config.sidebar_y = SIDEBAR_GAP;
                        this.save_sidebar_layout();
                    } else {
                        this.edge_drag = Some(EdgeDrag::SidebarMove {
                            pointer: [f32::from(event.position.x), f32::from(event.position.y)],
                            start: [left, top],
                        });
                    }
                    cx.notify();
                }),
            );
        let handle_hover = theme.border;
        let focused = self.sidebar_focused;
        let painted = self.sidebar_bounds.clone();
        // A resize handle: on its own edge or corner, with its cursor; a
        // double-click restores the default for what it resizes.
        let handle = |id: &'static str, resize_width: bool, resize_height: bool| {
            div()
                .id(id)
                .absolute()
                .cursor(match (resize_width, resize_height) {
                    (true, true) => CursorStyle::ResizeUpLeftDownRight,
                    (false, _) => CursorStyle::ResizeUpDown,
                    _ => CursorStyle::ResizeLeftRight,
                })
                .hover(move |style| style.bg(rgb(handle_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.sidebar_focused = true;
                        if event.click_count >= 2 {
                            if resize_width {
                                this.config.sidebar_width = SIDEBAR_DEFAULT;
                            }
                            if resize_height {
                                this.config.sidebar_height = 0.;
                            }
                            this.save_sidebar_layout();
                        } else {
                            this.edge_drag = Some(EdgeDrag::Sidebar {
                                pointer: [f32::from(event.position.x), f32::from(event.position.y)],
                                start: [width, height],
                                width: resize_width,
                                height: resize_height,
                            });
                        }
                        cx.notify();
                    }),
                )
        };
        div()
            .id("sidebar")
            .occlude()
            .absolute()
            .top(px(top))
            .left(px(left))
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(self.corner_radius(8.))
            .shadow_lg()
            .bg(rgb(theme.panel))
            .text_color(rgb(theme.foreground))
            .border_1()
            .border_color(rgb(if focused { theme.accent } else { theme.border }))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                if !this.sidebar_focused {
                    this.sidebar_focused = true;
                    cx.notify();
                }
            }))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.thumbnail_bar_seen.is_none() && this.near_thumbnail_bar(event.position) {
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.sidebar_focused && this.edge_drag.is_none() {
                    this.sidebar_focused = false;
                    cx.notify();
                }
            }))
            .child(strip)
            .child(body)
            .child(
                canvas(
                    move |bounds, _, _| painted.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                handle("sidebar-resize-width", true, false)
                    .top_0()
                    .right_0()
                    .h_full()
                    .w(px(5.)),
            )
            .child(
                handle("sidebar-resize-height", false, true)
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(5.)),
            )
            .child(
                handle("sidebar-resize-corner", true, true)
                    .bottom_0()
                    .right_0()
                    .size(px(12.)),
            )
            .into_any_element()
    }

    /// The sidebar item the arrow keys start from: the one they chose, unless
    /// reading has since moved to another page, else what is being read.
    fn sidebar_selection(&self) -> Option<usize> {
        if let Some((item, page)) = self.sidebar_cursor
            && page == self.page
        {
            return Some(item);
        }
        let doc = self.document.as_ref()?;
        Some(self.page.min(doc.pages.len().checked_sub(1)?))
    }

    /// Height of the sidebar's list, from where the sidebar was last painted.
    fn sidebar_list_height(&self) -> f32 {
        self.sidebar_bounds.get().map_or(0., |bounds| {
            f32::from(bounds.size.height) - SIDEBAR_STRIP - 2.
        })
    }

    /// A key while the sidebar is focused: the arrows, Page Up, Page Down,
    /// Home and End choose a thumbnail, and Enter opens it. Other keys go on
    /// to the document.
    fn sidebar_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !matches!(
            key,
            "up" | "down" | "left" | "right" | "pageup" | "pagedown" | "home" | "end" | "enter"
        ) {
            return false;
        }
        let Some(doc) = self.document.clone() else {
            return false;
        };
        let Some(selected) = self.sidebar_selection() else {
            return true;
        };
        let height = self.sidebar_list_height();
        let pages = doc.pages.len();
        let width = self
            .sidebar_bounds
            .get()
            .map_or(0., |b| f32::from(b.size.width));
        let grid = thumbnail_grid(
            pages,
            thumbnail_tallest(&doc),
            width,
            self.config.thumbnail_width,
        );
        let columns = grid.columns;
        let screen = ((height / grid.row_height).floor() as usize).max(1) * columns;
        let last = pages.saturating_sub(1);
        let next = match key {
            "left" => selected.saturating_sub(1),
            "right" => (selected + 1).min(last),
            "up" => selected.checked_sub(columns).unwrap_or(selected),
            "down" if selected + columns <= last => selected + columns,
            "down" => selected,
            "pageup" => selected.saturating_sub(screen),
            "pagedown" => (selected + screen).min(last),
            "home" => 0,
            "end" => last,
            _ => {
                self.goto(selected, true, cx);
                return true;
            }
        };
        self.sidebar_cursor = Some((next, self.page));
        keep_row_visible(
            &self.thumbnail_scroll,
            next / columns,
            grid.row_height,
            0.,
            height - 8.,
        );
        true
    }

    /// How tall the sidebar's list would be with every row shown.
    fn sidebar_body_height(&self, width: f32) -> f32 {
        let Some(doc) = self.document.as_ref() else {
            return 60.;
        };
        let grid = thumbnail_grid(
            doc.pages.len(),
            thumbnail_tallest(doc),
            width,
            self.config.thumbnail_width,
        );
        grid.rows as f32 * grid.row_height + 8.
    }

    fn sidebar_thumbnails(
        &mut self,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(doc) = self.document.clone() else {
            return div().into_any_element();
        };
        let look = self.rasterizer.look(&doc, self.dark);
        if self.thumbnail_look.as_ref() != Some(&look) {
            self.thumbnails.clear();
            self.thumbnail_tasks.clear();
            self.thumbnail_look = Some(look);
        }
        // Every row has one height; pages are fitted into the tallest shape.
        let tallest = thumbnail_tallest(&doc);
        let pages = doc.pages.len();
        let ThumbnailGrid {
            columns,
            rows,
            inner,
            row_height,
        } = thumbnail_grid(pages, tallest, width, self.config.thumbnail_width);
        // Render in 64-pixel steps so small width changes reuse the images, and
        // keep the current images (stretched) while the sidebar edge is dragged.
        let wanted =
            ((inner * window.scale_factor()).round().clamp(32., 1600.) as u32).div_ceil(64) * 64;
        let raster_width = if matches!(self.edge_drag, Some(EdgeDrag::Sidebar { .. })) {
            self.thumbnails
                .values()
                .next()
                .map_or(wanted, |(width, _)| *width)
        } else {
            wanted
        };
        let current = self.page;
        if self.sidebar_followed != Some(current) {
            self.sidebar_followed = Some(current);
            self.thumbnail_scroll
                .scroll_to_item(current / columns, ScrollStrategy::Center);
        }
        let paper = if self.config.document_theme {
            self.appearance.background
        } else if self.dark {
            0x000000
        } else {
            0xffffff
        };
        let chosen = self
            .sidebar_focused
            .then(|| self.sidebar_selection())
            .flatten();
        let list = uniform_list(
            "sidebar-thumbnails",
            rows,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let first = range.start * columns;
                let last = (range.end * columns).min(pages);
                this.request_thumbnails(&doc, first..last, raster_width, cx);
                let theme = this.appearance.clone();
                range
                    .map(|row| {
                        let cells =
                            (row * columns..((row + 1) * columns).min(pages)).filter_map(|page| {
                                let size = doc.pages.get(page)?;
                                let height =
                                    inner * (size.height / size.width.max(1.)).min(tallest);
                                let image =
                                    this.thumbnails.get(&page).map(|(_, image)| image.clone());
                                let active = page == current;
                                let hover = theme.surface;
                                Some(
                                    div()
                                        .id(("sidebar-thumbnail", page))
                                        .w(px(inner + 4.))
                                        .h_full()
                                        .rounded(px(4.))
                                        .when(chosen == Some(page), |cell| {
                                            cell.bg(rgb(theme.selection))
                                        })
                                        .flex_shrink_0()
                                        .pt(px(THUMBNAIL_TOP))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(THUMBNAIL_LABEL_GAP))
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .w(px(inner + 4.))
                                                .h(px(height + 4.))
                                                .flex_shrink_0()
                                                .border_2()
                                                .rounded(px(3.))
                                                .border_color(if active {
                                                    rgb(theme.accent)
                                                } else if chosen == Some(page) {
                                                    rgb(theme.foreground)
                                                } else {
                                                    rgba(0)
                                                })
                                                .hover(move |style| {
                                                    if active || chosen == Some(page) {
                                                        style
                                                    } else {
                                                        style.border_color(rgb(hover))
                                                    }
                                                })
                                                .child(div().size_full().bg(rgb(paper)).when_some(
                                                    image,
                                                    |frame, image| {
                                                        frame.child(img(image).size_full())
                                                    },
                                                )),
                                        )
                                        .child(
                                            div()
                                                .h(px(THUMBNAIL_LABEL))
                                                .flex_shrink_0()
                                                .text_xs()
                                                .line_height(px(THUMBNAIL_LABEL))
                                                .text_color(rgb(if active {
                                                    theme.accent
                                                } else {
                                                    theme.muted
                                                }))
                                                .child((page + 1).to_string()),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focus.focus(window);
                                            this.goto(page, true, cx);
                                            this.sidebar_cursor = Some((page, this.page));
                                            cx.notify();
                                        })),
                                )
                            });
                        div()
                            .h(px(row_height))
                            .w_full()
                            .flex()
                            .justify_center()
                            .gap(px(THUMBNAIL_COLUMN_GAP))
                            .children(cells)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.thumbnail_scroll.clone())
        .flex_1()
        .min_h_0()
        .pb_2();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(self.thumbnail_scrollbar(window, cx))
            .into_any_element()
    }

    /// The thumbnail list's scrollbar: drag its thumb, or press the track to
    /// bring the thumb there, to run through the pages quickly.
    fn thumbnail_scrollbar(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let opacity = self.thumbnail_bar_opacity(window, cx);
        let (offset, range) = {
            let state = self.thumbnail_scroll.0.borrow();
            (
                -f32::from(state.base_handle.offset().y),
                f32::from(state.base_handle.max_offset().height),
            )
        };
        let painted = self.thumbnail_track.clone();
        let thumb = self
            .thumbnail_track
            .get()
            .filter(|_| range > 0.)
            .map(|track| {
                let height = f32::from(track.size.height);
                let length = scrollbar_thumb(height, range);
                let top = (offset / range).clamp(0., 1.) * (height - length);
                (top, length)
            });
        let theme = &self.appearance;
        let color = if matches!(self.edge_drag, Some(EdgeDrag::ThumbnailScroll { .. })) {
            theme.accent
        } else {
            theme.muted
        };
        div()
            .id("thumbnail-scrollbar")
            .absolute()
            .top_0()
            .bottom(px(8.))
            .right(px(5.))
            .w(px(THUMBNAIL_SCROLLBAR))
            .child(
                canvas(
                    move |bounds, _, _| painted.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(thumb.filter(|_| opacity > 0.), |track, (top, length)| {
                track.child(
                    div()
                        .absolute()
                        .left_0()
                        .w_full()
                        .top(px(top))
                        .h(px(length))
                        .rounded(px(THUMBNAIL_SCROLLBAR / 2.))
                        .opacity(opacity)
                        .bg(rgb(color)),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.sidebar_focused = true;
                    let y = f32::from(event.position.y);
                    let grab = match (this.thumbnail_track.get(), thumb) {
                        (Some(track), Some((top, length))) => {
                            let inside = y - f32::from(track.origin.y) - top;
                            if (0. ..=length).contains(&inside) {
                                inside
                            } else {
                                length / 2.
                            }
                        }
                        _ => return,
                    };
                    this.edge_drag = Some(EdgeDrag::ThumbnailScroll { grab });
                    this.scrub_thumbnails(y, grab);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// Whether the pointer is at the thumbnail list's right edge, where its
    /// scrollbar shows.
    fn near_thumbnail_bar(&self, position: Point<Pixels>) -> bool {
        self.sidebar_open
            && self.thumbnail_track.get().is_some_and(|track| {
                let (x, y) = (f32::from(position.x), f32::from(position.y));
                let right = f32::from(track.right());
                x >= right - 20.
                    && x <= right + 5.
                    && y >= f32::from(track.top())
                    && y <= f32::from(track.bottom()) + 8.
            })
    }

    /// The thumbnail scrollbar's opacity: shown while the list scrolls, the
    /// pointer is at its edge or the bar is dragged, then faded out like the
    /// page's scrollbar.
    fn thumbnail_bar_opacity(&mut self, window: &Window, cx: &mut Context<Self>) -> f32 {
        let now = std::time::Instant::now();
        let offset = f32::from(self.thumbnail_scroll.0.borrow().base_handle.offset().y);
        if offset != self.thumbnail_bar_offset {
            self.thumbnail_bar_offset = offset;
            self.thumbnail_bar_seen = Some(now);
        }
        if matches!(self.edge_drag, Some(EdgeDrag::ThumbnailScroll { .. }))
            || self.near_thumbnail_bar(window.mouse_position())
        {
            self.thumbnail_bar_seen = Some(now);
        }
        let Some(seen) = self.thumbnail_bar_seen else {
            return 0.;
        };
        let elapsed = now.duration_since(seen).as_secs_f32();
        let opacity = flash_opacity(elapsed);
        if opacity == 0. {
            self.thumbnail_bar_seen = None;
        } else if elapsed < FLASH_HOLD {
            // Sleep until the fade starts rather than drawing every frame.
            let fade = seen + std::time::Duration::from_secs_f32(FLASH_HOLD);
            if self
                .thumbnail_bar_wake
                .as_ref()
                .is_none_or(|(at, _)| *at > fade || fade.duration_since(*at).as_millis() > 100)
            {
                let executor = cx.background_executor().clone();
                let delay = fade.saturating_duration_since(now);
                let task = cx.spawn(async move |this, cx| {
                    executor.timer(delay).await;
                    let _ = this.update(cx, |this, cx| {
                        this.thumbnail_bar_wake = None;
                        cx.notify();
                    });
                });
                self.thumbnail_bar_wake = Some((fade, task));
            }
        } else {
            self.ui_animating = true;
            self.request_scroll_frame(window, cx);
        }
        opacity
    }

    /// Scroll the thumbnails so the scrollbar's thumb, held `grab` pixels
    /// below its top, sits under the pointer.
    fn scrub_thumbnails(&mut self, y: f32, grab: f32) {
        let Some(track) = self.thumbnail_track.get() else {
            return;
        };
        let state = self.thumbnail_scroll.0.borrow();
        let range = f32::from(state.base_handle.max_offset().height);
        if range <= 0. {
            return;
        }
        let height = f32::from(track.size.height);
        let length = scrollbar_thumb(height, range);
        let top = y - f32::from(track.origin.y) - grab;
        let fraction = (top / (height - length).max(1.)).clamp(0., 1.);
        let x = state.base_handle.offset().x;
        state
            .base_handle
            .set_offset(point(x, px(-fraction * range)));
    }

    /// Render thumbnails for the rows on screen, newest request first, and
    /// forget work and images far from them.
    fn request_thumbnails(
        &mut self,
        doc: &Arc<Document>,
        range: Range<usize>,
        width: u32,
        cx: &mut Context<Self>,
    ) {
        // Keep a screenful of images either side, so scrolling back is instant.
        let margin = range.len().max(12);
        let keep = range.start.saturating_sub(margin)..range.end + margin;
        self.thumbnail_tasks
            .retain(|page, (w, _)| range.contains(page) && *w == width);
        self.thumbnails
            .retain(|page, (w, _)| keep.contains(page) && *w == width);
        for page in range {
            if self.thumbnails.contains_key(&page) || self.thumbnail_tasks.contains_key(&page) {
                continue;
            }
            let raster_width = raster::display_width(&doc.pages[page], width as f32);
            if let Some(image) =
                self.rasterizer
                    .cached_thumbnail(doc, page, raster_width, self.dark)
            {
                self.thumbnails.insert(page, (width, image));
                continue;
            }
            let rasterizer = self.rasterizer.clone();
            let executor = cx.background_executor().clone();
            let (doc, dark) = (doc.clone(), self.dark);
            let task = cx.spawn(async move |this, cx| {
                let owner = Arc::new(());
                let weak = Arc::downgrade(&owner);
                let result = executor
                    .spawn(async move {
                        rasterizer.thumbnail_while(doc, page, raster_width, dark, weak)
                    })
                    .await;
                drop(owner);
                let _ = this.update(cx, |this, cx| {
                    if this
                        .thumbnail_tasks
                        .get(&page)
                        .is_none_or(|(w, _)| *w != width)
                    {
                        return;
                    }
                    if let Ok(image) = result {
                        this.thumbnail_tasks.remove(&page);
                        this.thumbnails.insert(page, (width, image));
                        cx.notify();
                    }
                });
            });
            self.thumbnail_tasks.insert(page, (width, task));
        }
    }

    /// The search box floats over the bottom of the page without dimming it:
    /// the wheel still scrolls the document, a click elsewhere closes it, and
    /// dragging its top edge resizes it down to just the input line.
    fn search_dialog(&self, opacity: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // Positioned in the reader's own frame, which the workspace already
        // lays out below its tab bar: the tab insets must not be added again.
        let viewport = self.reader_viewport(window);
        let (reader_width, reader_height) = (f32::from(viewport.width), f32::from(viewport.height));
        let width = (reader_width - 48.).clamp(180., 720.);
        let room = reader_height - SEARCH_BOTTOM_GAP - SEARCH_TOP_GAP - self.toolbar_height();
        let height = search_box_height(self.config.search_height, room);
        let top = (reader_height - SEARCH_BOTTOM_GAP - height).max(0.);
        let painted = self.search_bounds.clone();
        div()
            .id("panel-dialog")
            .occlude()
            .absolute()
            .left(px(((reader_width - width) / 2.).max(0.)))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(self.corner_radius(10.))
            .shadow_lg()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(self.appearance.border))
            .bg(rgb(self.appearance.panel))
            .opacity(opacity)
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                // The toolbar's search button toggles the box itself.
                let toolbar_bottom = this.toolbar_height();
                if this.panel == Some(Panel::Search)
                    && this.edge_drag.is_none()
                    && f32::from(event.position.y) >= toolbar_bottom
                {
                    this.panel = None;
                    this.prompt = None;
                    cx.notify();
                }
            }))
            .child(self.panel_content(self.presented_panel, cx))
            .child(
                canvas(
                    move |bounds, _, _| painted.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .id("search-resize")
                    .absolute()
                    .left_0()
                    .top_0()
                    .w_full()
                    .h(px(6.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                // Double-click switches between one line and the default size.
                                this.config.search_height =
                                    if search_collapsed(this.config.search_height) {
                                        SEARCH_DEFAULT_HEIGHT
                                    } else {
                                        0.
                                    };
                                this.save_search_height();
                            } else {
                                this.edge_drag = Some(EdgeDrag::Search {
                                    pointer: f32::from(event.position.y),
                                    start: height,
                                });
                            }
                            cx.notify();
                        }),
                    ),
            )
            .into_any_element()
    }

    fn drag_edge(&mut self, position: Point<Pixels>) {
        match self.edge_drag {
            Some(EdgeDrag::Search { pointer, start }) => {
                // The top edge moves: dragging up makes the box taller.
                self.config.search_height = (start + pointer - f32::from(position.y)).max(0.);
            }
            Some(EdgeDrag::Sidebar {
                pointer,
                start,
                width,
                height,
            }) => {
                if width {
                    self.config.sidebar_width = (start[0] + f32::from(position.x) - pointer[0])
                        .clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                }
                if height {
                    self.config.sidebar_height =
                        (start[1] + f32::from(position.y) - pointer[1]).max(SIDEBAR_MIN_HEIGHT);
                }
            }
            Some(EdgeDrag::SidebarMove { pointer, start }) => {
                // Keep part of it in the page area; drawing keeps all of it there.
                let [width, height] = self.viewport_size;
                self.config.sidebar_x = (start[0] + f32::from(position.x) - pointer[0])
                    .clamp(0., (width - SIDEBAR_MIN).max(0.));
                self.config.sidebar_y = (start[1] + f32::from(position.y) - pointer[1])
                    .clamp(0., (height - SIDEBAR_MIN_HEIGHT).max(0.));
            }
            Some(EdgeDrag::ThumbnailScroll { grab }) => {
                self.scrub_thumbnails(f32::from(position.y), grab)
            }
            None => {}
        }
    }

    fn finish_edge_drag(&mut self) {
        match self.edge_drag.take() {
            Some(EdgeDrag::Search { .. }) => self.save_search_height(),
            Some(EdgeDrag::Sidebar { .. } | EdgeDrag::SidebarMove { .. }) => {
                self.save_sidebar_layout()
            }
            Some(EdgeDrag::ThumbnailScroll { .. }) => {}
            None => {}
        }
    }

    fn save_sidebar_layout(&mut self) {
        let changes = [
            (
                "sidebar_width".to_string(),
                format!("{}", self.config.sidebar_width.round()),
            ),
            (
                "sidebar_height".to_string(),
                format!("{}", self.config.sidebar_height.round()),
            ),
            (
                "sidebar_x".to_string(),
                format!("{}", self.config.sidebar_x.round()),
            ),
            (
                "sidebar_y".to_string(),
                format!("{}", self.config.sidebar_y.round()),
            ),
        ];
        if let Err(error) = self.config.set_preferences(&changes) {
            self.set_status(format!("Cannot save the sidebar's place and size: {error}"));
        }
    }

    /// While an edge is dragged, follow the pointer anywhere in the window,
    /// even over elements that block the mouse.
    fn edge_drag_listener(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let drag = self.edge_drag?;
        let reader = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    window.set_window_cursor_style(match drag {
                        EdgeDrag::Search { .. } => CursorStyle::ResizeUpDown,
                        EdgeDrag::Sidebar {
                            width: true,
                            height: true,
                            ..
                        } => CursorStyle::ResizeUpLeftDownRight,
                        EdgeDrag::Sidebar { height: true, .. } => CursorStyle::ResizeUpDown,
                        EdgeDrag::Sidebar { .. } => CursorStyle::ResizeLeftRight,
                        EdgeDrag::SidebarMove { .. } => CursorStyle::ClosedHand,
                        EdgeDrag::ThumbnailScroll { .. } => CursorStyle::Arrow,
                    });
                    let moved = reader.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = moved.update(cx, |this, cx| {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    this.drag_edge(event.position);
                                } else {
                                    // The release went elsewhere: end the drag here.
                                    this.finish_edge_drag();
                                }
                                cx.notify();
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                            let _ = reader.update(cx, |this, cx| {
                                this.finish_edge_drag();
                                cx.notify();
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    fn save_search_height(&mut self) {
        let height = self.config.search_height;
        let value = if search_collapsed(height) {
            "0".to_string()
        } else {
            format!("{}", height.round())
        };
        if let Err(error) = self.config.set_preference("search_height", &value) {
            self.set_status(format!("Cannot save the search box height: {error}"));
        }
    }

    fn panel_dialog(&self, opacity: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.presented_panel == Some(Panel::Search) {
            return self.search_dialog(opacity, window, cx);
        }
        let viewport = self.reader_viewport(window);
        let width = (f32::from(viewport.width) - 48.).clamp(180., 720.);
        let preferred_height = if self.presented_panel == Some(Panel::Toc) {
            self.document
                .as_ref()
                .map(|doc| (doc.outline.len() as f32 * 36. + 110.).clamp(240., 640.))
                .unwrap_or(240.)
        } else {
            640.
        };
        let height = (f32::from(viewport.height) - 120.).clamp(120., preferred_height);
        div()
            .id("panel-backdrop")
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000055))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.panel = None;
                    this.prompt = None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("panel-dialog")
                    .occlude()
                    .w(px(width))
                    .h(px(height))
                    .rounded(self.corner_radius(10.))
                    .shadow_lg()
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(self.appearance.border))
                    .bg(rgb(self.appearance.panel))
                    .opacity(opacity)
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(self.panel_content(self.presented_panel, cx)),
            )
            .into_any_element()
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Set again by whichever prompt field this frame draws.
        *self.input_layout.get_mut() = None;
        if self.helper.is_some_and(|helper| helper.read(cx).is_err()) {
            self.helper = None;
        }
        let window_title = self
            .document
            .as_ref()
            .map(|doc| format!("{} — Thinread", doc.title))
            .unwrap_or_else(|| "Thinread".into());
        if self.last_window_title != window_title {
            window.set_window_title(&window_title);
            self.last_window_title = window_title;
        }
        let now = std::time::Instant::now();
        self.animate_menus(now, window, cx);
        let enabled = self.config.animations;
        let toast_opacity = self.toast_transition.update(
            if self.show_statusbar && self.status_since.is_some() {
                1.
            } else {
                0.
            },
            now,
            enabled,
        );

        if self.panel.is_some() {
            self.presented_panel = self.panel;
        }
        if let Some(menu) = &self.context_menu {
            self.presented_menu = Some(menu.clone());
        }
        if self.preview.is_some() && self.helper.is_none() {
            self.presented_preview = self.preview.clone();
        }
        let panel_opacity =
            self.panel_transition
                .update(if self.panel.is_some() { 1. } else { 0. }, now, enabled);
        self.menu_opacity = self.menu_transition.update(
            if self.context_menu.is_some() { 1. } else { 0. },
            now,
            enabled,
        );
        let layout_opacity =
            self.layout_transition
                .update(if self.layout_menu { 1. } else { 0. }, now, enabled);
        let preview_opacity = self.preview_transition.update(
            if self.preview.is_some() && self.helper.is_none() {
                1.
            } else {
                0.
            },
            now,
            enabled,
        );
        self.ui_animating = [
            &self.panel_transition,
            &self.menu_transition,
            &self.layout_transition,
            &self.preview_transition,
        ]
        .iter()
        .any(|animation| animation.active(now));
        if panel_opacity == 0. && self.panel.is_none() {
            self.presented_panel = None;
        }
        if self.menu_opacity == 0. && self.context_menu.is_none() {
            self.presented_menu = None;
        }
        if preview_opacity == 0. && self.preview.is_none() {
            self.presented_preview = None;
        }
        let padding = self.config.page_padding;
        let viewport = self.reader_viewport(window);
        let available = (f32::from(viewport.width) - padding * 2.).max(150.);
        let mode = self.config.layout;
        let viewport_width = f32::from(viewport.width).max(150.);
        let viewport_height = (f32::from(viewport.height) - self.toolbar_height()).max(100.);
        let toolbar = self.toolbar_height();
        let sidebar_view = (self.sidebar_open && self.document.is_some())
            .then(|| self.sidebar(viewport_width, viewport_height, window, cx));
        let columns = if mode == LayoutMode::Spread { 2. } else { 1. };
        let gap = 16.;
        let page_available = ((available - (columns - 1.) * gap) / columns).max(100.);
        // Margin-cropping fit: widen the page until its inked part fills the window.
        let smart =
            self.smart_fit && self.fit && !self.fit_height && mode != LayoutMode::Horizontal;
        if smart {
            self.measure_margins(cx);
        }
        let span = self.measured_span().filter(|_| smart);
        let reference = self
            .document
            .as_ref()
            .and_then(|doc| doc.pages.get(if mode.continuous() { 0 } else { self.page }));
        let target_width = if self.fit_height || (mode == LayoutMode::Horizontal && self.fit) {
            reference
                .map(|page| {
                    ((viewport_height - padding * 2.) * page.width / page.height)
                        .max(100.)
                        .min(page_available)
                })
                .unwrap_or(page_available)
        } else if let Some(span) = span {
            omapdf::margins::fitted_width(available, columns, gap, self.config.max_page_width, span)
        } else if self.fit {
            page_available.min(self.config.max_page_width / columns)
        } else {
            800. * self.zoom
        };
        let width = if let Some(transition) = &mut self.zoom_transition {
            transition.update(target_width, now, enabled)
        } else {
            target_width
        };
        let zoom_active = self
            .zoom_transition
            .as_ref()
            .is_some_and(|transition| transition.active(now));
        if zoom_active {
            self.ui_animating = true;
            self.request_scroll_frame(window, cx);
        } else {
            self.zoom_transition = None;
        }
        // The page width changed without a zoom (the window was resized): keep the spot at the top of the view where
        // it is. The scroll offset is in pixels, so narrower pages would
        // otherwise carry the reader many pages further on.
        if width != self.display_width
            && self.display_width > 1.
            && self.zoom_anchor.is_none()
            && self.pinch_zoom.is_none()
            && self.pending_offset.is_none()
        {
            let offset = self.scroll.offset();
            self.zoom_anchor = self.geometry.as_ref().and_then(|layout| {
                omapdf::zoom::Anchor::capture(
                    layout,
                    [0., 0.],
                    [f32::from(offset.x), f32::from(offset.y)],
                    self.canvas_inset,
                    self.page,
                )
            });
        }
        self.viewport_origin = [0., self.toolbar_height()];
        self.viewport_size = [viewport_width, viewport_height];
        self.display_width = width;
        if self.motion.target.is_some() {
            let now = std::time::Instant::now();
            let elapsed = self
                .animation_time
                .replace(now)
                .map(|last| now.duration_since(last).as_secs_f32())
                .unwrap_or(1. / 60.);
            let offset = self.scroll.offset();
            let horizontal = mode == LayoutMode::Horizontal;
            let next = self.motion.step(
                f32::from(if horizontal { offset.x } else { offset.y }),
                elapsed,
                f32::from(if horizontal {
                    self.scroll.max_offset().width
                } else {
                    self.scroll.max_offset().height
                }),
            );
            self.scroll.set_offset(if horizontal {
                point(px(next), offset.y)
            } else {
                point(offset.x, px(next))
            });
            if self.motion.target.is_some() {
                self.request_scroll_frame(window, cx);
            } else {
                self.animation_time = None;
            }
        }
        let page_view: AnyElement;
        if let Some(doc) = self.document.clone() {
            let full_viewport = window.viewport_size();
            let scale_factor = window.scale_factor();
            let hint_key = (
                f32::from(full_viewport.width).round() as u32,
                (scale_factor * 100.).round() as u32,
            );
            if hint_key.0 >= 300 && self.saved_viewport_hint != Some(hint_key) {
                self.saved_viewport_hint = Some(hint_key);
                let hint = ViewportHint {
                    width: f32::from(full_viewport.width),
                    height: f32::from(full_viewport.height),
                    scale: scale_factor,
                };
                cx.background_executor()
                    .spawn(async move { save_viewport_hint(hint) })
                    .detach();
            }
            let layout_page = if mode.continuous() { 0 } else { self.page };
            let layout = match &self.layout_cache {
                Some((id, cached_mode, cached_page, cached_w, cached_gap, cached))
                    if *id == doc.id
                        && *cached_mode == mode
                        && *cached_page == layout_page
                        && *cached_w == width.to_bits()
                        && *cached_gap == gap.to_bits() =>
                {
                    cached.clone()
                }
                _ => {
                    let built = Arc::new(PageLayout::new(&doc.pages, mode, self.page, width, gap));
                    self.layout_cache = Some((
                        doc.id.clone(),
                        mode,
                        layout_page,
                        width.to_bits(),
                        gap.to_bits(),
                        built.clone(),
                    ));
                    built
                }
            };
            let content_height = (layout.height + padding * 2.).max(viewport_height);
            let (content_width, center_x) = if let Some(span) = span {
                // Centre the inked part, not the page: the empty margins run past
                // the window's edges, and there is nothing to scroll sideways.
                (
                    viewport_width,
                    omapdf::margins::page_left(viewport_width, width, columns, gap, span),
                )
            } else {
                let content_width = (layout.width + padding * 2.).max(viewport_width);
                (content_width, (content_width - layout.width) / 2.)
            };
            self.canvas_inset = [center_x, padding];
            if let Some(anchor) = self.zoom_anchor
                && let Some([x, y]) = anchor.offset(
                    &layout,
                    self.canvas_inset,
                    self.viewport_size,
                    [content_width, content_height],
                )
            {
                self.scroll.set_offset(point(px(x), px(y)));
                self.geometry = Some(layout.clone());
                if !zoom_active && self.pinch_zoom.is_none() {
                    self.zoom_anchor = None;
                    self.scroll_save_pending = true;
                }
            }
            if let Some([x, y]) = self.pending_offset.take() {
                self.motion.cancel();
                let origin = layout.origin(self.page);
                // Clamp now: the scroll view only clamps when it is laid out,
                // after this frame has chosen its visible pages. Going back a
                // page asks for "the bottom" with a huge offset, and an
                // unclamped one leaves no page visible, so nothing renders
                // until the page jump's one-second timeout repaints.
                let max_x = (content_width - viewport_width).max(0.);
                let max_y = (content_height - viewport_height).max(0.);
                self.scroll.set_offset(point(
                    px((x * width - origin[0]).clamp(-max_x, 0.)),
                    px((y * width - origin[1]).clamp(-max_y, 0.)),
                ));
            }
            let offset = self.scroll.offset();
            let view_x = -f32::from(offset.x) - center_x;
            let view_y = -f32::from(offset.y) - padding;
            if mode.continuous() && self.tracking_scroll {
                let position = if mode == LayoutMode::Horizontal {
                    view_x + viewport_width * 0.25
                } else {
                    view_y + viewport_height * 0.25
                };
                if let Some(page) = layout.page_at(position)
                    && page != self.page
                {
                    self.page = page;
                    self.geometry = Some(layout.clone());
                    // Keep filesystem serialization/fsync out of animation frames.
                    self.scroll_save_pending = true;
                }
            }
            if self.rasters_dirty {
                self.generation += 1;
                self.raster_images.clear();
                self.raster_tasks.clear();
                self.prefetched = None;
                self.rasters_dirty = false;
            }
            let visible = layout.visible(view_x, view_y, viewport_width, viewport_height);
            self.page_bounds
                .retain(|index, _| visible.iter().any(|page| page.page == *index));
            self.overlays.get_mut().update(
                self.library.revision.get(),
                &self.library.read().documents[&doc.id].highlights,
                visible,
            );
            let visible_range =
                visible.first().map_or(0, |p| p.page)..visible.last().map_or(0, |p| p.page + 1);
            self.raster_images
                .retain(|page, _| visible_range.contains(page));
            self.raster_tasks
                .retain(|page, _| visible_range.contains(page));
            self.text_tasks
                .retain(|page, _| visible_range.contains(page));
            let mut current_raster_width = None;
            let current = self.page;
            for page in visible
                .iter()
                .filter(|p| p.page == current)
                .chain(visible.iter().filter(|p| p.page != current))
            {
                let raster_width = raster::display_width(
                    &doc.pages[page.page],
                    page.width * target_width / width * scale_factor,
                );
                if page.page == self.page {
                    current_raster_width = Some(raster_width);
                }
                self.rasterize_page(page.page, raster_width, cx);
                // Prefetched pages can become visible on a cache hit without
                // another frame to start loading their text and links.
                if self.raster_images.contains_key(&page.page) {
                    self.request_page_text(page.page, cx);
                }
            }
            // Prefetch once per viewport, after all visible pages are ready.
            // Requeueing on every animation frame thrashes the cache at high zoom.
            if !zoom_active
                && let Some(active_width) = current_raster_width
                && self.raster_tasks.is_empty()
                && self.prefetched.as_ref() != Some(&(current, active_width, visible_range.clone()))
            {
                self.prefetched = Some((current, active_width, visible_range.clone()));
                let mut remaining = Rasterizer::CACHE_BYTES;
                for (_, image) in self.raster_images.values() {
                    remaining = remaining.saturating_sub(image.as_bytes(0).map_or(0, <[u8]>::len));
                }
                let step = mode.step();
                let mut candidates = [
                    self.page.checked_add(step),
                    self.page.checked_add(step * 2),
                    self.page.checked_sub(step),
                ];
                if mode == LayoutMode::Spread {
                    candidates[1] = self.page.checked_add(step + 1);
                }
                for neighbor in candidates.into_iter().flatten() {
                    if neighbor < doc.pages.len() && !visible_range.contains(&neighbor) {
                        let logical_width = if mode == LayoutMode::Horizontal {
                            layout.pages[neighbor].width
                        } else {
                            target_width
                        };
                        let page = &doc.pages[neighbor];
                        let neighbor_width =
                            raster::display_width(page, logical_width * scale_factor);
                        if !raster::reserve_prefetch(&mut remaining, page, neighbor_width) {
                            continue;
                        }
                        self.rasterizer
                            .prefetch(doc.clone(), neighbor, neighbor_width, self.dark);
                    }
                }
            }
            self.image = self
                .raster_images
                .get(&self.page)
                .map(|(_, image)| image.clone());
            let mut canvas = div()
                .id("document-canvas")
                .flex_shrink_0()
                .relative()
                .w(px(content_width))
                .h(px(content_height));
            for page in visible {
                canvas = canvas.child(
                    div()
                        .id(("pdf-page", page.page))
                        .absolute()
                        .left(px(center_x + page.x))
                        .top(px(padding + page.y))
                        .w(px(page.width))
                        .h(px(page.height))
                        .child(self.page_element(page.page, page.width, cx))
                        .when(
                            self.config.page_separators && page.page + 1 < doc.pages.len(),
                            |view| {
                                view.child(
                                    div()
                                        .absolute()
                                        .bg(rgb(self.appearance.border))
                                        .when(
                                            mode == LayoutMode::Horizontal
                                                || mode == LayoutMode::Spread,
                                            |line| line.right_0().top_0().w(px(1.)).h_full(),
                                        )
                                        .when(
                                            mode != LayoutMode::Horizontal
                                                && mode != LayoutMode::Spread,
                                            |line| line.bottom_0().left_0().h(px(1.)).w_full(),
                                        ),
                                )
                            },
                        ),
                );
            }
            self.geometry = Some(layout);
            page_view = canvas.into_any_element();
        } else {
            page_view = div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .pt_16()
                .gap_3()
                .child(img("icons/logo.png").size(px(64.)))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Thinread"),
                )
                .child(self.tool(
                    "welcome-open",
                    "Open PDF or DjVu",
                    "open_document",
                    false,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(self.appearance.muted))
                        .child(keys("Ctrl+O")),
                )
                .child(self.tool("welcome-recent", "Recent documents", "recent", false, cx))
                .into_any_element();
        }
        // Cache hits are installed while constructing page_view. Check readiness
        // afterwards so a warm-cache jump starts its fade in this same frame.
        let page_ready = !self.rasters_dirty && self.raster_images.contains_key(&self.page);
        let page_opacity = if let Some(jump) = &mut self.page_jump {
            let elapsed = now.duration_since(jump.created);
            let ready = page_ready || elapsed >= std::time::Duration::from_secs(1);
            if !ready && jump.timeout.is_none() {
                let timer = cx
                    .background_executor()
                    .timer(std::time::Duration::from_secs(1) - elapsed);
                jump.timeout = Some(cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                }));
            }
            jump.fade.update(if ready { 1. } else { 0. }, now, enabled)
        } else {
            1.
        };
        if page_opacity >= 1. {
            self.page_jump = None;
        }
        self.ui_animating |= self
            .page_jump
            .as_ref()
            .is_some_and(|jump| jump.fade.active(now));
        self.ui_animating |= self.toast_transition.active(now);
        if self.ui_animating {
            self.request_scroll_frame(window, cx);
        }
        if let Some(shown) = &mut self.heading_shown {
            shown.place.get_or_insert((self.page, self.scroll.offset()));
        }
        let outline_bars = self.outline_bars(size(viewport_width, viewport_height), window, cx);
        let title = self
            .document
            .as_ref()
            .map(|doc| doc.title.clone())
            .unwrap_or_else(|| "Thinread".into());
        let position = self
            .document
            .as_ref()
            .map(|doc| {
                if mode == LayoutMode::Spread {
                    let first = self.page / 2 * 2 + 1;
                    let last = (first + 1).min(doc.pages.len());
                    if first == last {
                        format!("{first} / {}", doc.pages.len())
                    } else {
                        format!("{first}–{last} / {}", doc.pages.len())
                    }
                } else {
                    format!("{} / {}", self.page + 1, doc.pages.len())
                }
            })
            .unwrap_or_default();
        let key_feedback = format!("{}{}", self.count, self.sequence.join(""));
        let zoom_label = if self.fit_height {
            "Fit page".to_string()
        } else if self.fit && self.smart_fit {
            "Fit text".to_string()
        } else if self.fit {
            "Fit width".to_string()
        } else {
            format!("{:.0}%", self.zoom * 100.)
        };
        let scrollbar_opacity = if self.config.scrollbar && self.document.is_some() {
            self.scrollbar_opacity(window, cx)
        } else {
            0.
        };
        let prompt = self
            .prompt
            .filter(|prompt| {
                *prompt != Prompt::Search && !(self.panel.is_some() && *prompt == Prompt::Filter)
            })
            .map(|prompt| match prompt {
                Prompt::Command => ":",
                Prompt::Search => "/",
                Prompt::Page => "Page: ",
                Prompt::Open => "Open: ",
                Prompt::ExportImage => "New PNG image: ",
                Prompt::Password => "Password (Enter unlock · Esc cancel): ",
                Prompt::EmbedAnnotations => "New annotated PDF: ",
                Prompt::HighlightNote
                    if matches!(self.note_target, Some((_, NoteTarget::Selection(_)))) =>
                {
                    "Note on selection (Enter highlights and saves · Shift+Enter new line): "
                }
                Prompt::HighlightNote => "Highlight note (Enter saves · Shift+Enter new line): ",
                Prompt::Ask => "Ask AI (Enter sends · Shift+Enter new line): ",
                Prompt::AskNew => "Ask AI in a new chat (Enter sends · Shift+Enter new line): ",
                Prompt::ImportLibrary => "Import library: ",
                Prompt::ExportLibrary => "Export library: ",
                Prompt::Bookmark => "Bookmark: ",
                Prompt::SetMark => "Set mark: ",
                Prompt::JumpMark => "Jump mark: ",
                Prompt::Highlight => "Highlight type (a–z / A–Z / _): ",
                Prompt::Filter => "Filter · ↑↓ select · Enter open: ",
                Prompt::Preference => "Value: ",
            });
        div()
            .id("reader")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(self.appearance.background))
            .text_color(rgb(self.appearance.foreground))
            .font_family(self.appearance.font.clone())
            .text_size(px(self.config.font_size))
            .on_key_down(cx.listener(Self::key))
            .when(self.region_mode, |view| view.cursor(CursorStyle::Crosshair))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if this.region_mode {
                    if event.button == MouseButton::Left
                        && f32::from(event.position.x) >= this.viewport_origin[0]
                        && f32::from(event.position.y) >= this.viewport_origin[1]
                        && !this.over_sidebar(event.position)
                    {
                        let point = [f32::from(event.position.x), f32::from(event.position.y)];
                        this.region_drag = Some((point, point));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.config.scrollbar
                    && this.scrollbar_seen.is_none()
                    && this.near_scrollbar(event.position)
                {
                    // Reveal the scrollbar; drawing notices the pointer at the edge.
                    cx.notify();
                }
                if this.scrollbar_grab.is_some() {
                    this.drag_scrollbar(event.position, cx);
                    return;
                }
                if this.region_mode && this.region_drag.is_some() {
                    if let Ok(region) = this.region_plan(event.position, window.scale_factor()) {
                        this.region_selection =
                            Some((this.document.as_ref().unwrap().id.clone(), region));
                    }
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, window, cx| {
                if event.button == MouseButton::Left && this.edge_drag.is_some() {
                    this.finish_edge_drag();
                    cx.notify();
                }
                if event.button == MouseButton::Left && this.scrollbar_grab.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
                if this.region_mode && event.button == MouseButton::Left {
                    this.finish_region(event.position, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.scrollbar_grab = None;
                    this.finish_edge_drag();
                    if this.region_mode {
                        this.finish_region(event.position, window, cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                for path in paths.paths() {
                    this.open_additional(path.clone(), cx);
                }
            }))
            .when(self.show_toolbar, |view| {
                view.child(
                    div()
                        .h(px(TOOLBAR_HEIGHT))
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .bg(rgb(self.appearance.panel))
                        .border_b_1()
                        .border_color(rgb(self.appearance.border))
                        .child(self.tool(
                            "contents-button",
                            "Contents · T",
                            "goto_toc",
                            self.panel == Some(Panel::Toc),
                            cx,
                        ))
                        .child(self.tool(
                            "open-button",
                            if cfg!(target_os = "macos") {
                                "Open PDF or DjVu · ⌘O"
                            } else {
                                "Open PDF or DjVu · Ctrl+O"
                            },
                            "open_document",
                            false,
                            cx,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pl_2()
                                .text_ellipsis()
                                .text_size(px(self.config.font_size))
                                .child(title),
                        )
                        .child(self.tool(
                            "previous-button",
                            "Previous page",
                            "previous_page",
                            false,
                            cx,
                        ))
                        .child(
                            div()
                                .id("page-chip")
                                .px_2()
                                .h(px(26.))
                                .flex()
                                .items_center()
                                .rounded(self.corner_radius(4.))
                                .cursor_pointer()
                                .text_color(rgb(self.appearance.foreground))
                                .child(if position.is_empty() {
                                    "—".into()
                                } else {
                                    position.clone()
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.prompt(Prompt::Page, cx)),
                                ),
                        )
                        .child(self.tool("next-button", "Next page", "next_page", false, cx))
                        .child(
                            div()
                                .w(px(1.))
                                .h(px(14.))
                                .mx_1()
                                .bg(rgb(self.appearance.border)),
                        )
                        .child(self.tool("zoom-out-button", "Zoom out · −", "zoom_out", false, cx))
                        .child(
                            div()
                                .w(px(68.))
                                .text_center()
                                .text_color(rgb(self.appearance.muted))
                                .text_xs()
                                .child(zoom_label),
                        )
                        .child(self.tool("zoom-in-button", "Zoom in · +", "zoom_in", false, cx))
                        .child(self.tool(
                            "layout-button",
                            "Page layout · L",
                            "layout_menu",
                            self.layout_menu,
                            cx,
                        ))
                        .child(self.tool(
                            "fit-button",
                            "Toggle fit width / page · w / f",
                            "fit_to_page_width",
                            self.fit,
                            cx,
                        ))
                        .child(
                            div()
                                .w(px(1.))
                                .h(px(14.))
                                .mx_1()
                                .bg(rgb(self.appearance.border)),
                        )
                        .child(self.tool(
                            "search-button",
                            "Search · /",
                            "search",
                            self.panel == Some(Panel::Search),
                            cx,
                        ))
                        .child(self.tool(
                            "notes-button",
                            "Highlights · H",
                            "goto_highlight",
                            self.panel == Some(Panel::Highlights),
                            cx,
                        ))
                        .child(self.tool(
                            "theme-button",
                            "Dark pages · F8",
                            "toggle_dark_mode",
                            self.dark || self.config.document_theme,
                            cx,
                        ))
                        .child(self.tool(
                            "settings-button",
                            if cfg!(target_os = "macos") {
                                "Settings · ⌘,"
                            } else {
                                "Settings · Ctrl+,"
                            },
                            "settings",
                            self.panel == Some(Panel::Settings),
                            cx,
                        )),
                )
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(self.edge_drag_listener(cx))
                    .child(
                        div()
                            .id("pages")
                            .relative()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                    if this.document.is_some() {
                                        this.open_context(this.page, event.position, cx);
                                    }
                                }),
                            )
                            .track_scroll(&self.scroll)
                            .overflow_scroll()
                            .flex_1()
                            .min_w_0()
                            .child(page_view),
                    )
                    .children(outline_bars)
                    .children(sidebar_view),
            )
            .when(self.layout_menu || layout_opacity > 0., |view| {
                view.child(
                    div()
                        .id("layout-menu")
                        .occlude()
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .opacity(layout_opacity)
                        .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            if event.position.y > px(this.toolbar_height()) {
                                this.layout_menu = false;
                                cx.notify();
                            }
                        }))
                        .absolute()
                        .top(px(if self.show_toolbar {
                            TOOLBAR_HEIGHT
                        } else {
                            8.
                        } - 5. * (1. - layout_opacity)))
                        .right_3()
                        .w(px(224.))
                        .p_2()
                        .rounded(self.corner_radius(4.))
                        .shadow_lg()
                        .bg(rgb(self.appearance.panel))
                        .border_1()
                        .border_color(rgb(self.appearance.border))
                        .children(
                            LayoutMode::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(index, mode)| {
                                    let hover = self.appearance.surface;
                                    div()
                                        .id(("layout-option", index))
                                        .px_3()
                                        .py_2()
                                        .rounded(self.corner_radius(4.))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .when(index == self.layout_index, |div| {
                                            div.bg(rgb(self.appearance.selection))
                                                .text_color(rgb(self.appearance.accent))
                                        })
                                        .hover(move |style| style.bg(rgb(hover)))
                                        .child(mode.label())
                                        .when(mode == self.config.layout, |div| {
                                            div.child(
                                                svg()
                                                    .path("icons/check.svg")
                                                    .size(px(14.))
                                                    .text_color(rgb(self.appearance.accent)),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.change_setting("page_layout", mode.name(), cx)
                                        }))
                                }),
                        ),
                )
            })
            // An overlay thumb with no track, shown only while it is in use.
            .when(scrollbar_opacity > 0., |view| {
                let (horizontal, length, thumb, position, limit) = self.scrollbar_metrics();
                if limit <= 0. {
                    return view;
                }
                view.child(
                    div()
                        .id("document-scrollbar")
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                            if this.scrollbar_grab.is_some() {
                                this.drag_scrollbar(event.position, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .absolute()
                        .opacity(scrollbar_opacity)
                        .when(horizontal, |bar| {
                            bar.left_0().bottom_0().w(px(length)).h(px(12.))
                        })
                        .when(!horizontal, |bar| {
                            bar.right_0().top(px(toolbar)).h(px(length)).w(px(12.))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                let coordinate = if horizontal {
                                    f32::from(event.position.x) - this.viewport_origin[0]
                                } else {
                                    f32::from(event.position.y) - this.viewport_origin[1]
                                };
                                this.scrollbar_grab = Some(
                                    if coordinate >= position && coordinate <= position + thumb {
                                        coordinate - position
                                    } else {
                                        thumb / 2.
                                    },
                                );
                                this.drag_scrollbar(event.position, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .rounded_full()
                                .bg(rgb(self.appearance.muted))
                                .when(horizontal, |thumb_view| {
                                    thumb_view
                                        .left(px(position))
                                        .top(px(3.))
                                        .w(px(thumb))
                                        .h(px(6.))
                                })
                                .when(!horizontal, |thumb_view| {
                                    thumb_view
                                        .top(px(position))
                                        .left(px(3.))
                                        .h(px(thumb))
                                        .w(px(6.))
                                }),
                        ),
                )
            })
            .when_some(
                if self.helper.is_none() {
                    self.presented_preview.clone()
                } else {
                    None
                },
                |view, (page, image)| {
                    let image_size = image.size(0);
                    let scale = ((viewport_width - 56.).clamp(1., 396.)
                        / image_size.width.0.max(1) as f32)
                        .min((viewport_height - 92.).max(1.) / image_size.height.0.max(1) as f32);
                    let image_width = image_size.width.0 as f32 * scale;
                    let image_height = image_size.height.0 as f32 * scale;
                    view.child(
                        div()
                            .absolute()
                            .opacity(preview_opacity)
                            .right_4()
                            .top(px(64. + 8. * (1. - preview_opacity)))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .w(px(image_width + 24.))
                            .overflow_hidden()
                            .bg(rgb(self.appearance.panel))
                            .p_3()
                            .shadow_lg()
                            .child(format!("Overview · page {} · Escape to close", page + 1))
                            .child(
                                img(image)
                                    .flex_shrink_0()
                                    .w(px(image_width))
                                    .h(px(image_height)),
                            ),
                    )
                },
            )
            .when(self.pending_unlock.is_some(), |view| {
                view.child(
                    div()
                        .id("password-backdrop")
                        .absolute()
                        .size_full()
                        .bg(rgba(0x00000055))
                        .occlude()
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation()),
                )
            })
            .when(self.prompt == Some(Prompt::Command), |view| {
                view.child(self.command_box(viewport_width, cx))
            })
            .when(
                prompt.is_some() && self.prompt != Some(Prompt::Command),
                |view| {
                    view.child(
                        Self::input_mouse(div().id("prompt-box"), cx)
                            .occlude()
                            .cursor_text()
                            .absolute()
                            .bottom(px(24.))
                            .left(px((viewport_width - 560.).max(24.) / 2.))
                            .w(px((viewport_width - 48.).min(560.)))
                            .rounded(self.corner_radius(12.))
                            .shadow_lg()
                            .px_4()
                            .py_3()
                            .border_1()
                            .border_color(rgb(self.appearance.border))
                            .bg(rgb(self.appearance.panel))
                            .text_xs()
                            .text_color(rgb(self.appearance.muted))
                            .when(prompt.is_some(), |div| {
                                let entity = cx.entity();
                                let focus = self.focus.clone();
                                div.child(
                                    canvas(
                                        |bounds, _, _| bounds,
                                        move |_, bounds, window, cx| {
                                            window.handle_input(
                                                &focus,
                                                ElementInputHandler::new(bounds, entity.clone()),
                                                cx,
                                            );
                                        },
                                    )
                                    .absolute()
                                    .size_full(),
                                )
                            })
                            .child(if let Some(prefix) = prompt {
                                if self.prompt == Some(Prompt::Password) {
                                    StyledText::new(format!(
                                        "{} · {prefix}{}▏{}",
                                        self.status,
                                        "•".repeat(
                                            self.input.text[..self.input.selection.end]
                                                .chars()
                                                .count()
                                        ),
                                        "•".repeat(
                                            self.input.text[self.input.selection.end..]
                                                .chars()
                                                .count()
                                        )
                                    ))
                                    .into_any_element()
                                } else {
                                    // A multi-line prompt's hint is a placeholder: typing replaces it.
                                    let prefix =
                                        if self.input.multiline && !self.input.text.is_empty() {
                                            ""
                                        } else {
                                            prefix
                                        };
                                    self.input_text(prefix)
                                }
                            } else {
                                StyledText::new(format!(
                                    "{}   {}{}",
                                    self.status,
                                    self.count,
                                    self.sequence.join("")
                                ))
                                .into_any_element()
                            }),
                    )
                },
            )
            .when(self.page_jump.is_some(), |view| {
                let jump = self.page_jump.as_ref().unwrap();
                let image = jump.image.clone();
                let bounds = jump.bounds;
                view.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(toolbar))
                        .w(px(viewport_width))
                        .h(px(viewport_height))
                        .overflow_hidden()
                        .opacity(1. - page_opacity)
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |_, _, window, _| {
                                    let _ = window.paint_image(
                                        bounds,
                                        Corners::default(),
                                        image.clone(),
                                        0,
                                        false,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
            })
            .when(
                self.pending_unlock.is_none()
                    && self.presented_panel.is_some()
                    && panel_opacity > 0.,
                |view| view.child(self.panel_dialog(panel_opacity, window, cx)),
            )
            .when(
                self.pending_unlock.is_none()
                    && (self.context_menu.is_some() || self.menu_opacity > 0.),
                |view| view.child(self.context_view(window, cx)),
            )
            .when(
                (toast_opacity > 0. || !key_feedback.is_empty()) && prompt.is_none(),
                |view| {
                    // Above the search box, which sits at the bottom.
                    let bottom = self
                        .search_bounds
                        .get()
                        .filter(|_| self.panel == Some(Panel::Search))
                        .map_or(24., |bounds| {
                            f32::from(window.viewport_size().height - bounds.origin.y) + 10.
                        });
                    view.child(
                        div()
                            .absolute()
                            .bottom(px(bottom))
                            .w_full()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id("notification-pill")
                                    .occlude()
                                    .max_w(px((viewport_width - 48.).max(80.)))
                                    .px_4()
                                    .py_2()
                                    .rounded(self.corner_radius(18.))
                                    .shadow_lg()
                                    .border_1()
                                    .border_color(rgb(self.appearance.border))
                                    .bg(rgb(self.appearance.surface))
                                    .text_color(rgb(self.appearance.foreground))
                                    .text_xs()
                                    .opacity(if key_feedback.is_empty() {
                                        toast_opacity
                                    } else {
                                        1.
                                    })
                                    .child(if key_feedback.is_empty() {
                                        self.status.clone()
                                    } else {
                                        key_feedback.clone()
                                    }),
                            ),
                    )
                },
            )
            // The page number stays in the corner; the toolbar shows its own.
            .when(
                !position.is_empty() && !self.show_toolbar && prompt.is_none(),
                |view| {
                    view.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .right_0()
                            .px_1()
                            .bg(rgb(self.appearance.surface))
                            .text_color(rgb(self.appearance.muted))
                            .text_xs()
                            .child(position.clone()),
                    )
                },
            )
            .child({
                let reader = cx.weak_entity();
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, _| {
                        let pinch_reader = reader.clone();
                        window.on_mouse_event(move |event: &PinchEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = pinch_reader.update(cx, |this, cx| {
                                    let inside = bounds.contains(&event.position)
                                        && event.position.x >= px(this.viewport_origin[0])
                                        && event.position.y >= px(this.viewport_origin[1])
                                        && !this.over_sidebar(event.position);
                                    if inside || this.pinch_zoom.is_some() {
                                        this.pinch(event, cx);
                                    }
                                });
                            }
                        });
                        // The bars are at the window's edge, where the pointer
                        // often leaves without another move inside.
                        let outline_reader = reader.clone();
                        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = outline_reader
                                    .update(cx, |this, cx| this.point_at_outline(None, cx));
                            }
                        });
                        let reader = reader.clone();
                        // Capture on the fixed reader viewport, before GPUI's native
                        // overflow listener can apply an immediate wheel jump.
                        window.on_mouse_event(
                            move |event: &ScrollWheelEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture
                                    && bounds.contains(&event.position)
                                {
                                    let _ = reader.update(cx, |this, cx| {
                                        if this.pending_unlock.is_some() || this.region_mode {
                                            cx.stop_propagation();
                                            return;
                                        }
                                        // Outside the search box the wheel still scrolls the page.
                                        let beside_search = this.panel == Some(Panel::Search)
                                            && !this
                                                .search_bounds
                                                .get()
                                                .is_some_and(|b| b.contains(&event.position));
                                        if (this.panel.is_some() && !beside_search)
                                            || this.context_menu.is_some()
                                            || this.prompt == Some(Prompt::Command)
                                        {
                                            this.menu_wheel(event, window, cx);
                                            return;
                                        }
                                        // Over the sidebar its own list scrolls.
                                        let inside_document = event.position.y
                                            >= bounds.origin.y + px(this.toolbar_height())
                                            && event.position.y < bounds.bottom()
                                            && !this.over_sidebar(event.position);
                                        if inside_document
                                            && (this.panel.is_none() || beside_search)
                                            && this.context_menu.is_none()
                                            && !this.layout_menu
                                        {
                                            this.wheel(event, window, cx);
                                        }
                                    });
                                }
                            },
                        );
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            })
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(doc) = &self.document {
            self.rasterizer.release_document(&doc.id);
        }
        self.search_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.index_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.raster_tasks.clear();
        if self.document.is_some() {
            self.persist();
        }
    }
}

impl EntityInputHandler for Reader {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        self.prompt?;
        if self.prompt == Some(Prompt::Password) {
            return None;
        }
        let range = self.input.from_utf16(range);
        *actual = Some(self.input.to_utf16(range.clone()));
        Some(self.input.text[range].to_string())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.prompt?;
        Some(UTF16Selection {
            range: self.input.to_utf16(self.input.selection.clone()),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.input
            .marked
            .clone()
            .map(|range| self.input.to_utf16(range))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.input.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prompt.is_some() {
            if self.prompt == Some(Prompt::Command) {
                self.reset_completion();
            }
            self.input.replace(range, text, false);
            if self.prompt == Some(Prompt::Filter) {
                self.filter_changed();
            }
            if self.prompt == Some(Prompt::Search) {
                self.live_search(cx);
            }
            cx.notify();
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prompt.is_none() {
            return;
        }
        if self.prompt == Some(Prompt::Command) {
            self.reset_completion();
        }
        let start = self.input.replace(range, text, true);
        if let Some(selected) = selected {
            let base = self.input.to_utf16(start..start).start;
            self.input.selection = self
                .input
                .from_utf16(base + selected.start..base + selected.end);
        }
        if self.prompt == Some(Prompt::Search) {
            self.live_search(cx);
        }
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.input.text.encode_utf16().count())
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::{Panel, Prompt, menu_keystroke};
    use gpui::Keystroke;

    #[test]
    fn vim_menu_keys_preserve_text_input_and_normal_mode() {
        for (input, popup, prompt, panel, expected) in [
            ("j", true, None, None, "down"),
            ("k", true, None, None, "up"),
            ("j", false, None, None, "j"),
            ("j", false, Some(Prompt::Filter), Some(Panel::Toc), "j"),
            ("ctrl-j", false, Some(Prompt::Command), None, "down"),
            ("ctrl-k", false, Some(Prompt::Search), None, "up"),
            (
                "ctrl-h",
                false,
                Some(Prompt::Filter),
                Some(Panel::Toc),
                "left",
            ),
            (
                "ctrl-l",
                false,
                Some(Prompt::Filter),
                Some(Panel::Toc),
                "right",
            ),
            ("ctrl-j", false, Some(Prompt::Password), None, "j"),
        ] {
            let key = Keystroke::parse(input).unwrap();
            assert_eq!(menu_keystroke(&key, popup, prompt, panel).key, expected);
        }
    }
}

#[cfg(test)]
mod chrome_tests {
    use super::{
        SEARCH_COLLAPSED_HEIGHT, SEARCH_MIN_EXPANDED, THUMBNAIL_COLUMN_GAP, THUMBNAIL_EXTRA,
        THUMBNAIL_SIDES, flash_opacity, scrollbar_thumb, search_box_height, search_collapsed,
        thumbnail_grid,
    };

    #[test]
    fn thumbnails_fill_columns_as_the_sidebar_widens() {
        // The default sidebar holds one 160 px thumbnail; wider ones hold more.
        let narrow = thumbnail_grid(10, 1.3, 260., 160.);
        assert_eq!((narrow.columns, narrow.rows), (1, 10));
        let two = thumbnail_grid(10, 1.3, 400., 160.);
        assert_eq!((two.columns, two.rows), (2, 5));
        assert!(two.inner >= 160.);
        let four = thumbnail_grid(10, 1.3, 760., 160.);
        assert_eq!((four.columns, four.rows), (4, 3));
        // Columns, gaps and frames fill the room beside the scrollbar.
        let span = 760. - 2. - (THUMBNAIL_SIDES - 4.);
        let used = 4. * (four.inner + 4.) + 3. * THUMBNAIL_COLUMN_GAP;
        assert!((used - span).abs() < 0.01);
        assert_eq!(four.row_height, four.inner * 1.3 + THUMBNAIL_EXTRA);
    }

    #[test]
    fn scrollbar_thumb_shrinks_with_the_list_but_stays_grabbable() {
        assert_eq!(scrollbar_thumb(400., 400.), 200.);
        assert_eq!(scrollbar_thumb(400., 1_000_000.), 24.);
        assert_eq!(scrollbar_thumb(20., 100.), 20.);
    }

    #[test]
    fn search_box_shrinks_to_one_line() {
        assert!(search_collapsed(0.));
        assert_eq!(search_box_height(0., 900.), SEARCH_COLLAPSED_HEIGHT);
        // Just above the midpoint snaps to the smallest list, not one line.
        assert_eq!(search_box_height(90., 900.), SEARCH_MIN_EXPANDED);
        assert_eq!(search_box_height(400., 900.), 400.);
        assert_eq!(search_box_height(2000., 900.), 900.);
    }

    #[test]
    fn corner_label_holds_then_fades() {
        assert_eq!(flash_opacity(0.), 1.);
        assert_eq!(flash_opacity(1.2), 1.);
        assert!((flash_opacity(1.4) - 0.5).abs() < 1e-5);
        assert_eq!(flash_opacity(1.6), 0.);
        assert_eq!(flash_opacity(30.), 0.);
    }
}

#[cfg(test)]
mod reveal_tests {
    #[test]
    fn file_uri_encodes_spaces_commas_and_cjk() {
        assert_eq!(
            super::file_uri(std::path::Path::new("/b/数学 a,b.djvu")),
            "file:///b/%E6%95%B0%E5%AD%A6%20a%2Cb.djvu"
        );
    }
}

#[cfg(test)]
mod highlight_list_tests {
    use super::{filter_matches, highlight_label};

    #[test]
    fn a_note_follows_the_text_on_its_own_line_and_can_be_filtered() {
        let label = highlight_label("p3", "two\nlines", Some("Check this\nagain\n"));
        assert_eq!(label, "p3 · two lines\nCheck this\nagain");
        assert!(filter_matches(&label, "check"));
        assert!(!filter_matches(&label, "missing"));
        assert_eq!(highlight_label("p3", "text", Some(" ")), "p3 · text");
        assert_eq!(highlight_label("p3", "text", None), "p3 · text");
    }
}
