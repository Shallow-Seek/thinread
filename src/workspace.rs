use crate::reader::{PreparedOpen, Reader, Startup};
use gpui::{prelude::*, *};
use omapdf::{
    config::Config,
    ipc::{Request, SignalSender, signal_channel},
    raster::Rasterizer,
    state::Library,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf, sync::Arc};

actions!(workspace, [NextTab, PreviousTab, CloseTab, TabOverview]);

/// Width of one tab in the tab bar.
const TAB_WIDTH: f32 = 192.;
pub(crate) const TAB_BAR_HEIGHT: f32 = 32.;
/// Width of the strip of tab marks; the marks themselves are narrower.
const TAB_MARK_STRIP: f32 = 12.;
/// Each tab's mark; with many tabs they shrink to fit the window.
const TAB_MARK_HEIGHT: f32 = 50.;
/// Room above the first tab mark, and between marks.
const TAB_MARK_TOP: f32 = 8.;
const TAB_MARK_GAP: f32 = 4.;
/// Width of the tab overview's labels.
const OVERVIEW_WIDTH: f32 = 380.;
/// One colour per tab, in tab order, readable on light and dark themes.
const TAB_MARK_COLORS: [u32; 8] = [
    0x7fc8ff, 0xffb86c, 0x8bd5a0, 0xf5a3d0, 0xb4a7f5, 0x7ed6c8, 0xf2d27a, 0xf38ba8,
];

fn tab_mark_color(index: usize) -> u32 {
    TAB_MARK_COLORS[index % TAB_MARK_COLORS.len()]
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Session {
    paths: Vec<PathBuf>,
    active: usize,
}

impl Session {
    fn from_tabs(tabs: impl Iterator<Item = Option<PathBuf>>, active: usize) -> Self {
        let mut session = Self::default();
        for (index, path) in tabs.enumerate() {
            if let Some(path) = path {
                if index <= active {
                    session.active = session.paths.len();
                }
                session.paths.push(path);
            }
        }
        session
    }

    fn restore(path: &std::path::Path) -> Self {
        let Some(session): Option<Self> = fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
        else {
            return Self::default();
        };
        Self::from_tabs(
            session
                .paths
                .into_iter()
                .map(|path| (!omapdf::document::is_epub(&path) && path.is_file()).then_some(path)),
            session.active,
        )
    }

    fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        fs::create_dir_all(parent)?;
        let file = tempfile::NamedTempFile::new_in(parent)?;
        {
            let mut writer = std::io::BufWriter::new(file.as_file());
            serde_json::to_writer(&mut writer, self)?;
            writer.flush()?;
        }
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

pub struct Workspace {
    tabs: Vec<(Entity<Reader>, SignalSender<Request>)>,
    active: usize,
    library: PathBuf,
    config_path: PathBuf,
    initial_config: Config,
    shared: crate::persistence::LibraryHandle,
    rasterizer: Arc<Rasterizer>,
    opens: SignalSender<Request>,
    session_path: Option<PathBuf>,
    saved_session: Option<Session>,
    session_save_queue: crate::persistence::Pending<(PathBuf, Session)>,
    tab_scroll: ScrollHandle,
    marks: bool,
    /// The tab overview, while open: the tab its selection is on.
    overview: Option<usize>,
    overview_focus: FocusHandle,
}

pub struct PreparedWorkspace {
    library: Library,
    session_path: PathBuf,
    restored: Session,
    had_session_file: bool,
}
impl PreparedWorkspace {
    /// The restored tab that will be shown first, to open ahead of the window.
    pub fn active_path(&self) -> Option<&std::path::Path> {
        let session = &self.restored;
        session
            .paths
            .get(session.active.min(session.paths.len().saturating_sub(1)))
            .map(PathBuf::as_path)
    }

    pub fn load(path: &std::path::Path, restore: bool) -> Self {
        Self::tabs(path, restore).with_library(path)
    }

    /// Read only the saved tabs, a small file, so the first one can start
    /// opening before the library loads and the GPU initializes.
    pub fn tabs(path: &std::path::Path, restore: bool) -> Self {
        let mut session_path = path.as_os_str().to_owned();
        session_path.push(".tabs.json");
        let session_path = PathBuf::from(session_path);
        let had_session_file = session_path.exists();
        let restored = if restore {
            Session::restore(&session_path)
        } else {
            Session::default()
        };
        Self {
            library: Library::default(),
            session_path,
            restored,
            had_session_file,
        }
    }

    pub fn with_library(mut self, path: &std::path::Path) -> Self {
        self.library = Library::load(path).unwrap_or_default();
        self
    }
}

#[allow(clippy::too_many_arguments)]
pub fn open_window_prepared(
    library: PathBuf,
    config_path: PathBuf,
    config: Config,
    initial: PreparedWorkspace,
    rasterizer: Arc<Rasterizer>,
    requests: Vec<Request>,
    prepared: Option<PreparedOpen>,
    cx: &mut App,
) -> WindowHandle<Workspace> {
    let shared = crate::persistence::SharedLibrary::new(initial.library);
    let session = (
        initial.session_path,
        initial.restored,
        initial.had_session_file,
    );
    open_workspace(
        library,
        config_path,
        config,
        shared,
        rasterizer,
        requests,
        prepared,
        Some(session),
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn open_workspace(
    library: PathBuf,
    config_path: PathBuf,
    config: Config,
    shared: crate::persistence::LibraryHandle,
    rasterizer: Arc<Rasterizer>,
    requests: Vec<Request>,
    mut prepared: Option<PreparedOpen>,
    session: Option<(PathBuf, Session, bool)>,
    cx: &mut App,
) -> WindowHandle<Workspace> {
    let (width, height) = crate::reader::initial_window_size();
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(width), px(height)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Thinread".into()),
                ..Default::default()
            }),
            app_id: Some("io.thinread".into()),
            ..Default::default()
        },
        |window, cx| {
            cx.new(|cx| {
                let (opens, pending) = signal_channel();
                let (session_path, restored, had_session_file) =
                    session.map(|(p, s, h)| (Some(p), s, h)).unwrap_or_default();
                let restored_snapshot =
                    (!restored.paths.is_empty() || !had_session_file).then(|| restored.clone());
                let mut workspace = Workspace {
                    tabs: vec![],
                    active: 0,
                    library: library.clone(),
                    config_path,
                    initial_config: config,
                    shared,
                    rasterizer,
                    opens,
                    session_path,
                    saved_session: restored_snapshot,
                    session_save_queue: Default::default(),
                    tab_scroll: ScrollHandle::new(),
                    marks: false,
                    overview: None,
                    overview_focus: cx.focus_handle(),
                };
                // Only the tab shown first opens now, with the head start
                // main gave it; the others open when first shown.
                let restored_active = restored.active.min(restored.paths.len().saturating_sub(1));
                for (index, path) in restored.paths.into_iter().enumerate() {
                    let shown = index == restored_active;
                    let prepared = if shown { prepared.take() } else { None };
                    workspace.add_tab(
                        Request {
                            file: Some(path),
                            ..Default::default()
                        },
                        prepared,
                        !shown,
                        window,
                        cx,
                    );
                }
                if !workspace.tabs.is_empty() {
                    workspace.activate(restored.active, window, cx);
                }
                for request in requests {
                    if workspace.tabs.is_empty() {
                        workspace.add_prepared(request, prepared.take(), window, cx);
                    } else {
                        workspace.receive(request, window, cx);
                    }
                }
                if workspace.tabs.is_empty() {
                    workspace.add(Request::default(), window, cx);
                }
                workspace.save_session(cx);
                // Once the shown tab has its page on screen, prepare the other
                // restored tabs one at a time, so a first switch shows its page
                // at once instead of the empty view while the file opens.
                cx.spawn(async move |this, cx| {
                    let executor = cx.background_executor().clone();
                    executor.timer(std::time::Duration::from_millis(500)).await;
                    loop {
                        let Ok(Some(reader)) = this.update(cx, |this, cx| {
                            this.tabs
                                .iter()
                                .map(|(reader, _)| reader.clone())
                                .find(|reader| reader.update(cx, |reader, _| reader.preload_tab()))
                        }) else {
                            break;
                        };
                        loop {
                            executor.timer(std::time::Duration::from_millis(25)).await;
                            match reader.update(cx, |reader, _| reader.preloading()) {
                                Ok(true) => {}
                                // Finished, shown meanwhile, or the tab was closed.
                                _ => break,
                            }
                        }
                    }
                })
                .detach();
                let handle = window.window_handle();
                cx.spawn(async move |this, cx| {
                    while let Some(request) = pending.recv_async().await {
                        let mut batch = vec![request];
                        batch.extend(pending.try_iter());
                        if handle
                            .update(cx, |_, window, cx| {
                                this.update(cx, |this, cx| {
                                    for request in batch {
                                        this.receive(request, window, cx);
                                    }
                                })
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                workspace
            })
        },
    )
    .expect("Cannot open reader window")
}

impl Workspace {
    fn add(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        self.add_prepared(request, None, window, cx);
    }

    fn add_prepared(
        &mut self,
        request: Request,
        prepared: Option<PreparedOpen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_tab(request, prepared, false, window, cx);
    }

    fn add_tab(
        &mut self,
        request: Request,
        prepared: Option<PreparedOpen>,
        defer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sender, requests) = signal_channel();
        let config = self
            .tabs
            .get(self.active)
            .map_or(&self.initial_config, |(reader, _)| &reader.read(cx).config)
            .clone();
        let library = self.shared.clone();
        let rasterizer = self.rasterizer.clone();
        let reader = cx.new(|cx| {
            Reader::new(
                Startup {
                    library,
                    library_path: self.library.clone(),
                    config,
                    rasterizer,
                    file: request.file,
                    page: request.page,
                    commands: request.commands,
                    requests,
                    prepared,
                    defer,
                },
                window,
                cx,
            )
        });
        reader.update(cx, |reader, _| reader.opens = Some(self.opens.clone()));
        cx.subscribe(&reader, |this, _, _: &crate::reader::TabChanged, cx| {
            this.save_session(cx);
            cx.notify();
        })
        .detach();
        self.hide_active(cx);
        self.tabs.push((reader, sender));
        self.active = self.tabs.len() - 1;
        self.tab_scroll.scroll_to_item(self.active);
        cx.notify();
    }

    pub fn receive(&mut self, mut request: Request, window: &mut Window, cx: &mut Context<Self>) {
        // Live LaTeX preview (thinread --lsp): a new layout reloads the tab
        // showing it and leaves the keyboard with the editor; a closed tab
        // stays closed until the preview is shown again.
        if let Some(file) = request.file.clone()
            && request
                .commands
                .iter()
                .any(|command| command == "live_close")
        {
            // The preview was stopped: its tab would only show an old layout.
            if let Some(index) = self
                .tabs
                .iter()
                .position(|(reader, _)| reader.read(cx).tab_path() == Some(&file))
            {
                self.close(index, window, cx);
            }
            cx.notify();
            return;
        }
        if let Some(file) = request.file.clone()
            && let Some(index) = request
                .commands
                .iter()
                .position(|command| command.starts_with("live_overlay "))
        {
            let command = request.commands.remove(index);
            if let Some((_, sender)) = self
                .tabs
                .iter()
                .find(|(reader, _)| reader.read(cx).tab_path() == Some(&file))
            {
                let _ = sender.send(Request {
                    file: None,
                    page: None,
                    commands: vec![command],
                });
            }
            return;
        }
        if let Some(file) = request.file.clone()
            && let Some(live) = request
                .commands
                .iter()
                .position(|command| matches!(command.as_str(), "live_open" | "live_reload"))
        {
            let show = request.commands.remove(live) == "live_open";
            let tab = self
                .tabs
                .iter()
                .position(|(reader, _)| reader.read(cx).tab_path() == Some(&file));
            match tab {
                Some(index) => {
                    let _ = self.tabs[index].1.send(Request {
                        file: None,
                        page: None,
                        commands: vec!["reload".into()],
                    });
                    if show {
                        self.activate(index, window, cx);
                        window.activate_window();
                    }
                }
                None if show => self.add(request, window, cx),
                None => {}
            }
            cx.notify();
            return;
        }
        // A forward search into a source with a live preview goes to the live
        // tab, which shows what is being typed, rather than the compiled PDF.
        if let Some(source) = request.commands.iter().find_map(|command| {
            let argument = command.trim_start().strip_prefix("synctex_forward ")?;
            omapdf::synctex::parse_forward(argument).ok()
        }) && let Some(index) = self.tabs.iter().position(|(reader, _)| {
            reader
                .read(cx)
                .tab_path()
                .is_some_and(|pdf| omapdf::synctex::live_shows(pdf, &source.file))
        }) {
            self.activate(index, window, cx);
            let _ = self.tabs[index].1.send(Request {
                file: None,
                ..request
            });
            return;
        }
        // SyncTeX forward search reuses the tab showing the PDF, and leaves the
        // keyboard focus with the editor.
        if let Some(file) = &request.file
            && request
                .commands
                .iter()
                .any(|command| command.trim_start().starts_with("synctex_forward "))
            && let Some(index) = self
                .tabs
                .iter()
                .position(|(reader, _)| reader.read(cx).tab_path() == Some(file))
        {
            self.activate(index, window, cx);
            let _ = self.tabs[index].1.send(Request {
                file: None,
                ..request
            });
            return;
        }
        if request.file.is_none() {
            let _ = self.tabs[self.active].1.send(request);
        } else {
            let new_windows = self.tabs[self.active]
                .0
                .read(cx)
                .config
                .value("open_in_new_windows")
                == "1";
            let empty = self.tabs.len() == 1 && self.tabs[0].0.read(cx).is_empty();
            if empty {
                self.tabs[0]
                    .0
                    .update(cx, |reader, cx| reader.receive_request(request, cx));
            } else if new_windows {
                open_workspace(
                    self.library.clone(),
                    self.config_path.clone(),
                    self.tabs[self.active].0.read(cx).config.clone(),
                    self.shared.clone(),
                    self.rasterizer.clone(),
                    vec![request],
                    None,
                    None,
                    cx,
                );
                return;
            } else {
                self.add(request, window, cx);
            }
        }
        self.save_session(cx);
        window.activate_window();
        cx.notify();
    }

    fn save_session(&mut self, cx: &App) {
        let Some(path) = &self.session_path else {
            return;
        };
        if let Some(saved) = &self.saved_session {
            let mut active = 0;
            let mut count = 0;
            let same = self.tabs.iter().enumerate().all(|(i, (reader, _))| {
                let Some(path) = reader.read(cx).tab_path() else {
                    return true;
                };
                if i <= self.active {
                    active = count;
                }
                count += 1;
                saved.paths.get(count - 1) == Some(path)
            });
            if same && count == saved.paths.len() && active == saved.active {
                return;
            }
        }
        let session = Session::from_tabs(
            self.tabs
                .iter()
                .map(|(reader, _)| reader.read(cx).tab_path().cloned()),
            self.active,
        );
        if self.saved_session.as_ref() == Some(&session) {
            return;
        }
        self.saved_session = Some(session.clone());
        self.session_save_queue
            .submit((path.clone(), session), |(path, session)| {
                if let Err(error) = session.save(&path) {
                    eprintln!("Could not save tabs to {}: {error}", path.display());
                }
            });
    }
    fn hide_active(&self, cx: &mut App) {
        if let Some((reader, _)) = self.tabs.get(self.active) {
            reader.update(cx, |reader, _| reader.hide_tab());
        }
    }
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != index {
            self.hide_active(cx);
        }
        self.active = index;
        self.tabs[index].0.update(cx, |reader, cx| {
            reader.show_tab(cx);
            reader.focus_tab(window);
        });
        self.tab_scroll.scroll_to_item(index);
        self.save_session(cx);
        cx.notify();
    }

    /// Open the tab overview on the active tab, or close it.
    fn toggle_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.is_some() {
            self.close_overview(window, cx);
        } else {
            self.overview = Some(self.active);
            self.overview_focus.focus(window);
            cx.notify();
        }
    }

    fn close_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.take().is_some() {
            if let Some((reader, _)) = self.tabs.get(self.active) {
                reader.read(cx).focus_tab(window);
            }
            cx.notify();
        }
    }

    /// Keys while the tab overview is open: j and k (or the arrows) move the
    /// selection, Enter or a digit switches, Escape or q closes.
    fn overview_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.overview else {
            return;
        };
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let len = self.tabs.len();
        let key = event.keystroke.key.as_str();
        let choose = match key {
            "escape" | "q" => {
                self.close_overview(window, cx);
                None
            }
            "j" | "down" | "tab" if !modifiers.shift => {
                self.overview = Some((selected + 1) % len);
                cx.notify();
                None
            }
            "k" | "up" | "tab" => {
                self.overview = Some((selected + len - 1) % len);
                cx.notify();
                None
            }
            "enter" | "space" | "l" => Some(selected),
            digit => digit
                .parse::<usize>()
                .ok()
                .filter(|&n| (1..=len).contains(&n))
                .map(|n| n - 1),
        };
        if let Some(index) = choose {
            self.overview = None;
            self.activate(index, window, cx);
        }
        cx.stop_propagation();
    }

    /// The tab overview: every tab's number, file name, folder and page, at
    /// once. With tab marks each label sits beside its mark, row for row;
    /// with a tab bar the labels hang below the bar.
    fn overview_panel(
        &self,
        theme: &omapdf::appearance::Appearance,
        marks: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let selected = self.overview?;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let rows = self.tabs.iter().enumerate().map(|(index, (reader, _))| {
            let reader = reader.read(cx);
            let path = reader.tab_path().cloned();
            let name = reader.tab_title();
            let folder = path
                .as_ref()
                .and_then(|path| path.parent())
                .map(|folder| match &home {
                    Some(home) if folder.starts_with(home) => {
                        let rest = folder.strip_prefix(home).unwrap_or(folder);
                        if rest.as_os_str().is_empty() {
                            "~".to_string()
                        } else {
                            format!("~/{}", rest.display())
                        }
                    }
                    _ => folder.display().to_string(),
                })
                .unwrap_or_default();
            let page = reader
                .tab_page()
                .map(|(page, pages)| format!("{page} / {pages}"))
                .unwrap_or_default();
            let active = index == self.active;
            let chosen = index == selected;
            div()
                .id(("tab-overview", index))
                .h(px(TAB_MARK_HEIGHT))
                .min_h(px(10.))
                .flex_shrink()
                .w_full()
                .overflow_hidden()
                .px_2()
                .flex()
                .flex_col()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if chosen { theme.accent } else { theme.border }))
                .bg(rgb(if chosen { theme.selection } else { theme.panel }))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(rgb(tab_mark_color(index)))
                                .child(if index < 9 {
                                    (index + 1).to_string()
                                } else {
                                    " ".into()
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(if active {
                                    theme.accent
                                } else {
                                    theme.foreground
                                }))
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(theme.muted))
                                .child(page),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child(folder),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.overview = None;
                    this.activate(index, window, cx);
                }))
        });
        Some(
            div()
                .id("tab-overview")
                .track_focus(&self.overview_focus)
                .occlude()
                .absolute()
                .left(px(if marks { TAB_MARK_STRIP } else { 8. }))
                .top(px(if marks { 0. } else { TAB_BAR_HEIGHT }))
                .max_h_full()
                .w(px(OVERVIEW_WIDTH))
                .py(px(TAB_MARK_TOP))
                .flex()
                .flex_col()
                .gap(px(TAB_MARK_GAP))
                .on_key_down(cx.listener(Self::overview_key))
                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    this.close_overview(window, cx);
                }))
                .children(rows)
                .into_any_element(),
        )
    }

    fn cycle(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.tabs.len();
        if len > 1 {
            let step = if backwards { len - 1 } else { 1 };
            self.activate((self.active + step) % len, window, cx);
        }
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.overview = None;
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.save_session(cx);
            window.remove_window();
        } else {
            let active = self.active.saturating_sub(usize::from(index < self.active));
            self.activate(active.min(self.tabs.len() - 1), window, cx);
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.tabs.is_empty() {
            return div().into_any_element();
        }
        let reader = self.tabs[self.active].0.read(cx);
        let marks = reader.tab_indicators();
        if self.marks != marks {
            // A bar shown again starts scrolled to the active tab.
            self.marks = marks;
            self.tab_scroll = ScrollHandle::new();
            self.tab_scroll.scroll_to_item(self.active);
        }
        let (theme, font_size) = reader.ui_appearance();
        let theme = theme.clone();
        let inset = if marks && self.tabs.len() > 1 {
            TAB_MARK_STRIP
        } else {
            0.
        };
        self.tabs[self.active]
            .0
            .update(cx, |reader, cx| reader.set_mark_inset(inset, cx));
        if marks {
            return self.render_with_marks(theme, font_size, cx);
        }
        let bar =
            div()
                .id("document-tabs")
                .flex()
                .flex_shrink_0()
                .items_center()
                .px_2()
                .w_full()
                .h(px(TAB_BAR_HEIGHT))
                .overflow_x_scroll()
                .border_b_1()
                .track_scroll(&self.tab_scroll)
                .gap_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.panel))
                .text_color(rgb(theme.foreground))
                .children(self.tabs.iter().enumerate().map(|(index, (reader, _))| {
                    let title = reader.read(cx).tab_title();
                    div()
                        .id(("tab", index))
                        .flex_shrink_0()
                        .flex()
                        .gap_2()
                        .px_2()
                        .h(px(24.))
                        .w(px(TAB_WIDTH))
                        .rounded(px(4.))
                        .items_center()
                        .cursor_pointer()
                        .when(index == self.active, |row| {
                            row.bg(rgb(theme.selection)).text_color(rgb(theme.accent))
                        })
                        .hover({
                            let surface = theme.surface;
                            move |row| row.bg(rgb(surface))
                        })
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate(index, window, cx);
                        }))
                        .child(div().id(("close-tab", index)).px_1().child("×").on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close(index, window, cx);
                            }),
                        ))
                }));
        let overview = self.overview_panel(&theme, false, cx);
        Self::tab_keys(div(), cx)
            .size_full()
            .relative()
            .font_family(theme.font.clone())
            .text_size(px(font_size))
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.tabs[self.active].0.clone()),
            )
            .children(overview)
            .into_any_element()
    }
}

impl Workspace {
    fn tab_keys(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.cycle(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| this.close(this.active, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &TabOverview, window, cx| this.toggle_overview(window, cx)),
            )
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.control {
                    match event.keystroke.key.as_str() {
                        "tab" => this.cycle(event.keystroke.modifiers.shift, window, cx),
                        "w" => this.close(this.active, window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }
            }))
    }

    /// Tabs as niri-style marks: one coloured bar per tab along the left edge,
    /// the active one wider and brighter; hover names the file, click switches
    /// and middle-click closes. A single tab shows no mark.
    fn render_with_marks(
        &mut self,
        theme: omapdf::appearance::Appearance,
        font_size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strip = (self.tabs.len() > 1).then(|| {
            div()
                .id("tab-marks")
                .occlude()
                .absolute()
                .left_0()
                .top_0()
                // Only as tall as its marks, so the rest of the edge stays clickable.
                .max_h_full()
                .w(px(TAB_MARK_STRIP))
                .py(px(TAB_MARK_TOP))
                .flex()
                .flex_col()
                .gap(px(TAB_MARK_GAP))
                .children(self.tabs.iter().enumerate().map(|(index, (reader, _))| {
                    let title: SharedString = reader.read(cx).tab_title().into();
                    let active = index == self.active;
                    let group = SharedString::from(format!("tab-mark-{index}"));
                    let appearance = theme.clone();
                    div()
                        .id(("tab-mark", index))
                        .group(group.clone())
                        .h(px(TAB_MARK_HEIGHT))
                        .min_h(px(10.))
                        .flex_shrink()
                        .w_full()
                        .pl(px(3.))
                        .cursor_pointer()
                        .child(
                            div()
                                .h_full()
                                .w(px(if active { 5. } else { 3. }))
                                .rounded(px(2.))
                                .bg(rgb(tab_mark_color(index)))
                                .opacity(if active { 1. } else { 0.45 })
                                .group_hover(group, |mark| mark.opacity(0.85)),
                        )
                        .tooltip(move |_, cx| {
                            cx.new(|_| crate::helper::Hint {
                                label: title.clone(),
                                appearance: appearance.clone(),
                            })
                            .into()
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate(index, window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close(index, window, cx);
                            }),
                        )
                }))
        });
        let overview = self.overview_panel(&theme, true, cx);
        Self::tab_keys(div(), cx)
            .size_full()
            .relative()
            .font_family(theme.font.clone())
            .text_size(px(font_size))
            .child(div().size_full().child(self.tabs[self.active].0.clone()))
            .children(strip)
            .children(overview)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Session;
    use omapdf::config::{Binding, Config};
    use std::fs;

    #[test]
    fn vim_tab_sequences_share_the_reader_keymap() {
        let config = Config::default();
        assert!(matches!(config.binding(&["g".into()]), Binding::Prefix));
        for (key, expected) in [("t", "next_tab"), ("T", "previous_tab"), ("q", "close_tab")] {
            assert!(
                matches!(config.binding(&["g".into(), key.into()]), Binding::Exact(command) if command == expected)
            );
        }
        assert!(matches!(
            config.binding(&["g".into(), "g".into()]),
            Binding::Exact("goto_beginning")
        ));
    }

    #[test]
    fn restore_skips_old_epub_tabs_without_losing_the_active_pdf() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tabs.json");
        let paths = ["first.djvu", "book.EpUb", "last.pdf"].map(|name| directory.path().join(name));
        for file in &paths {
            fs::write(file, []).unwrap();
        }
        Session {
            paths: paths.to_vec(),
            active: 2,
        }
        .save(&path)
        .unwrap();
        let restored = Session::restore(&path);
        assert_eq!(restored.paths, [paths[0].clone(), paths[2].clone()]);
        assert_eq!(restored.active, 1);
        Session {
            paths: paths.to_vec(),
            active: 1,
        }
        .save(&path)
        .unwrap();
        assert_eq!(Session::restore(&path).active, 0);
    }

    #[test]
    fn session_preserves_tab_order_and_selection_and_skips_missing_documents() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.json.tabs.json");
        let first = directory.path().join("first.pdf");
        let second = directory.path().join("second.djvu");
        fs::write(&first, []).unwrap();
        fs::write(&second, []).unwrap();
        let session = Session::from_tabs(
            [None, Some(first.clone()), Some(second.clone())].into_iter(),
            2,
        );
        session.save(&path).unwrap();
        assert_eq!(Session::restore(&path), session);
        fs::remove_file(first).unwrap();
        assert_eq!(
            Session::restore(&path),
            Session {
                paths: vec![second],
                active: 0
            }
        );
        Session::default().save(&path).unwrap();
        assert_eq!(Session::restore(&path), Session::default());
        fs::write(&path, b"{ incomplete").unwrap();
        assert_eq!(Session::restore(&path), Session::default());
    }
}
