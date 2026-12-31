//! `thinread --lsp`: a language server that only listens. Editors run it
//! beside texlab; it receives every unsaved change of a `.tex` buffer and
//! feeds it to a realtime-tex session, whose layouts the reader shows.
//!
//! It offers code actions to start, show and stop the live preview. Nothing
//! is remembered between sessions: a project compiles only after the user
//! starts its preview in the running editor. Start and show open the preview
//! at the cursor, as a forward search would: the code action carries the
//! cursor's 1-based line and byte column after the URI.
use crate::{
    ipc::Request,
    live,
    live_errors::{self, Errors},
};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use rtex_core::{Event, Session, SessionConfig, session::CompileStatus};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const START: &str = "thinread.live.start";
const STOP: &str = "thinread.live.stop";

type Output = Arc<Mutex<Box<dyn Write + Send>>>;

fn send(output: &Output, message: &Value) {
    let body = message.to_string();
    let mut output = output.lock();
    let _ = write!(output, "Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = output.flush();
}

fn show_message(output: &Output, error: bool, text: &str) {
    if error {
        log::error!("{text}");
    } else {
        log::info!("{text}");
    }
    send(
        output,
        &json!({"jsonrpc": "2.0", "method": "window/showMessage",
                "params": {"type": if error { 1 } else { 3 }, "message": text}}),
    );
}

fn read_message(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let mut body = vec![0; length.context("LSP message without Content-Length")?];
    input.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

/// `file:///home/a%20b/x.tex` → `/home/a b/x.tex`.
fn uri_path(uri: &str) -> Option<PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[index + 1..index + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

/// `/home/a b/x.tex` → `file:///home/a%20b/x.tex`.
fn path_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// Shows `errors` in the editor in place of the `shown` ones.
fn publish(output: &Output, shown: &mut Errors, errors: Errors) {
    let send = |file: &Path, diagnostics: &[Value]| {
        send(
            output,
            &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                    "params": {"uri": path_uri(file), "diagnostics": diagnostics}}),
        );
    };
    for file in shown.keys().filter(|file| !errors.contains_key(*file)) {
        send(file, &[]);
    }
    for (file, diagnostics) in &errors {
        if shown.get(file) != Some(diagnostics) {
            send(file, diagnostics);
        }
    }
    *shown = errors;
}

/// A source position to show once the preview is on screen.
#[derive(Clone, Debug, PartialEq)]
struct Jump {
    line: u32,
    column: u32,
    file: PathBuf,
}

impl Jump {
    /// `[uri, line, column]`: the position, when the line is given.
    fn from_arguments(file: &Path, arguments: &[Value]) -> Option<Self> {
        let number = |index: usize| {
            arguments
                .get(index)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        };
        Some(Self {
            line: number(1).filter(|&line| line > 0)?,
            column: number(2).unwrap_or(1).max(1),
            file: file.to_path_buf(),
        })
    }

    /// LINE:COLUMN:FILE, as `--synctex-forward` and its command take it.
    fn position(&self) -> Option<String> {
        let file = self
            .file
            .to_str()
            .filter(|file| !file.contains([';', '\n']))?;
        Some(format!("{}:{}:{file}", self.line, self.column))
    }
}

/// The 1-based line and byte column of an LSP position (a 0-based line and a
/// column in UTF-16 code units) in `text`.
fn byte_position(text: &str, line: u32, character: u32) -> (u32, u32) {
    let row = text.split('\n').nth(line as usize).unwrap_or_default();
    let mut units = 0;
    let mut column = row.len();
    for (index, character_here) in row.char_indices() {
        if units >= character {
            column = index;
            break;
        }
        units += character_here.len_utf16() as u32;
    }
    (line + 1, u32::try_from(column).unwrap_or(u32::MAX - 1) + 1)
}

/// A running preview: the session and the thread forwarding its layouts.
struct Live {
    main: PathBuf,
    root: PathBuf,
    session: Arc<Mutex<Option<Arc<Session>>>>,
    show: Arc<AtomicBool>,
    /// Where to open the preview the next time it is shown.
    jump: Arc<Mutex<Option<Jump>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Live {
    /// The PDF the reader shows for this preview.
    fn pdf(&self) -> PathBuf {
        live::layout_pdf(&live::build_dir(&self.main).unwrap_or_default(), &self.main)
    }

    /// Ends the session and removes its source map: a tab left open then
    /// shows an ordinary PDF, and forward searches go to the compiled one.
    fn shut_down(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(session) = self.session.lock().take()
            && let Ok(session) = Arc::try_unwrap(session)
        {
            session.close();
        }
        let _ = std::fs::remove_file(live::source_map_path(&self.pdf()));
    }
}

/// Tells the reader to show or reload the layout. Starts the reader when it
/// is not running and the preview should be shown.
struct Reader {
    library: Option<PathBuf>,
    started: Option<Instant>,
}

impl Reader {
    fn library(&self) -> PathBuf {
        self.library.clone().unwrap_or_else(|| {
            dirs::data_local_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("thinread/library.json")
        })
    }
    /// Shows `overlay` (generation, PDF) over the layout, or clears it.
    fn overlay(&mut self, pdf: &Path, overlay: Option<(u64, &Path)>) {
        let command = match overlay {
            Some((generation, path)) => format!("live_overlay {generation} {}", path.display()),
            None => "live_overlay 0 -".into(),
        };
        let request = Request {
            activation_token: None,
            file: Some(pdf.to_path_buf()),
            page: None,
            commands: vec![command],
        };
        let _ = crate::ipc::forward(&self.library(), &request);
    }
    /// Closes the tab showing `pdf`, if the reader runs.
    fn close(&mut self, pdf: &Path) {
        let request = Request {
            activation_token: None,
            file: Some(pdf.to_path_buf()),
            page: None,
            commands: vec!["live_close".into()],
        };
        let _ = crate::ipc::forward(&self.library(), &request);
    }
    /// Reloads the preview of `pdf`, or shows it when `show`, at `jump`.
    fn notify(&mut self, pdf: &Path, show: bool, jump: Option<Jump>) {
        let request = Request {
            activation_token: None,
            file: Some(pdf.to_path_buf()),
            page: None,
            commands: vec![if show { "live_open" } else { "live_reload" }.into()],
        };
        let position = jump.as_ref().filter(|_| show).and_then(Jump::position);
        let forwarded = crate::ipc::forward(&self.library(), &request);
        if let Err(error) = &forwarded {
            log::warn!("cannot reach the reader for {}: {error:#}", pdf.display());
        }
        match forwarded {
            Ok(true) => {
                // The forward search finds the live tab through its source map.
                if let Some(position) = position {
                    let request = Request {
                        activation_token: None,
                        file: None,
                        page: None,
                        commands: vec![format!("synctex_forward {position}")],
                    };
                    let _ = crate::ipc::forward(&self.library(), &request);
                }
            }
            // No reader: start one for a preview the user asked to see, but
            // never reopen one the user closed while typing.
            Ok(false) | Err(_) if show => {
                if self
                    .started
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
                {
                    return;
                }
                self.started = Some(Instant::now());
                if let Ok(executable) = std::env::current_exe() {
                    let mut command = std::process::Command::new(executable);
                    command.arg(pdf);
                    if let Some(position) = position {
                        command.arg("--synctex-forward").arg(position);
                    }
                    if let Some(library) = &self.library {
                        command.arg("--library").arg(library);
                    }
                    use std::os::unix::process::CommandExt;
                    match command
                        .process_group(0)
                        .env_remove("RTEX_TEXDIR")
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(_) => log::info!("no reader running: started one for {}", pdf.display()),
                        Err(error) => log::error!("cannot start the reader: {error}"),
                    }
                }
            }
            _ => {}
        }
    }
}

struct Server {
    output: Output,
    /// The editor's text of every open `.tex` buffer.
    documents: Arc<Mutex<HashMap<PathBuf, String>>>,
    /// When the text of a buffer last changed.
    typed: Arc<Mutex<Instant>>,
    lives: Vec<Live>,
    reader: Arc<Mutex<Reader>>,
}

impl Server {
    fn live_index(&self, main: &Path) -> Option<usize> {
        self.lives.iter().position(|live| live.main == main)
    }

    /// Forgets previews whose thread has ended, such as a session that could
    /// not start, so the editor offers to start them again. A preview still
    /// starting keeps its thread and stays.
    fn forget_ended(&mut self) {
        let (ended, running): (Vec<_>, Vec<_>) = std::mem::take(&mut self.lives)
            .into_iter()
            .partition(|live| live.thread.as_ref().is_none_or(JoinHandle::is_finished));
        self.lives = running;
        for live in ended {
            live.shut_down();
        }
    }

    fn main_of(&self, path: &Path) -> PathBuf {
        let text = self.documents.lock().get(path).cloned().unwrap_or_default();
        live::main_file(path, &text)
    }

    /// Starts the project's preview, or shows it again if it is running, at
    /// `jump` as soon as there is a layout.
    fn start(&mut self, main: &Path, jump: Option<Jump>) {
        log::info!("live preview of {} requested", main.display());
        if let Some(index) = self.live_index(main) {
            let live = &self.lives[index];
            *live.jump.lock() = jump;
            live.show.store(true, Ordering::Release);
            let pdf = live.pdf();
            if pdf.is_file() && live::source_map_path(&pdf).is_file() {
                live.show.store(false, Ordering::Release);
                let jump = live.jump.lock().take();
                self.reader.lock().notify(&pdf, true, jump);
            }
            return;
        }
        let Some(root) = main.parent().map(Path::to_path_buf) else {
            return;
        };
        let session = Arc::new(Mutex::new(None));
        let show_flag = Arc::new(AtomicBool::new(true));
        let jump = Arc::new(Mutex::new(jump));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (main, root) = (main.to_path_buf(), root.clone());
            let (session, show, stop) = (session.clone(), show_flag.clone(), stop.clone());
            let jump = jump.clone();
            let documents = self.documents.clone();
            let typed = self.typed.clone();
            let output = self.output.clone();
            let reader = self.reader.clone();
            std::thread::Builder::new()
                .name("live-session".into())
                .spawn(move || {
                    run_session(
                        &main, &root, &session, &show, &jump, &stop, &documents, &typed, &output,
                        &reader,
                    )
                })
        };
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                show_message(
                    &self.output,
                    true,
                    &format!("Thinread live preview: cannot start a thread: {error}"),
                );
                return;
            }
        };
        self.lives.push(Live {
            main: main.to_path_buf(),
            root,
            session,
            show: show_flag,
            jump,
            stop,
            thread,
        });
    }

    /// Stops the project's preview and closes its tab. (An editor that quits
    /// ends its previews through `shut_down` alone, leaving the tabs open.)
    fn stop(&mut self, main: &Path) {
        log::info!("live preview of {} stopped", main.display());
        if let Some(index) = self.live_index(main) {
            let live = self.lives.remove(index);
            let pdf = live.pdf();
            live.shut_down();
            self.reader.lock().close(&pdf);
        }
    }

    fn changed(&self, path: &Path, text: String) {
        let mut documents = self.documents.lock();
        self.feed(path, &text);
        documents.insert(path.to_path_buf(), text);
        *self.typed.lock() = Instant::now();
    }

    /// A buffer closed, perhaps without saving: rtex still holds its last
    /// text, so give it the file as saved, or no text when the file was never
    /// saved or is gone.
    fn closed(&self, path: &Path) {
        let mut documents = self.documents.lock();
        documents.remove(path);
        let text = std::fs::read_to_string(path).unwrap_or_default();
        self.feed(path, &text);
    }

    /// Gives `text` to every running session whose project holds `path`.
    fn feed(&self, path: &Path, text: &str) {
        for live in &self.lives {
            if let Ok(relative) = path.strip_prefix(&live.root)
                && let Some(session) = live.session.lock().as_ref()
                && let Some(relative) = relative.to_str()
            {
                let _ = session.set_document(relative, text);
            }
        }
    }

    /// The actions for the buffer `uri`, whose cursor is at `position` (an
    /// LSP position): start and show carry the cursor to open the preview
    /// there.
    fn code_actions(&self, uri: &str, position: &Value) -> Value {
        let Some(path) = uri_path(uri) else {
            return json!([]);
        };
        let main = self.main_of(&path);
        let cursor = self.documents.lock().get(&path).and_then(|text| {
            let number = |key: &str| position[key].as_u64().and_then(|n| u32::try_from(n).ok());
            Some(byte_position(text, number("line")?, number("character")?))
        });
        let arguments = match cursor {
            Some((line, column)) => json!([uri, line, column]),
            None => json!([uri]),
        };
        let action = |title: &str, command: &str| {
            json!({"title": title,
                   "command": {"title": title, "command": command, "arguments": arguments}})
        };
        if self.live_index(&main).is_some() {
            json!([
                action("Thinread: show live preview", START),
                action("Thinread: stop live preview", STOP)
            ])
        } else {
            json!([action("Thinread: start live preview", START)])
        }
    }

    fn execute(&mut self, command: &str, arguments: &[Value]) {
        let Some(path) = arguments.first().and_then(Value::as_str).and_then(uri_path) else {
            return;
        };
        let main = self.main_of(&path);
        if command == START {
            self.start(&main, Jump::from_arguments(&path, arguments));
        } else {
            self.stop(&main);
        }
    }

    fn handle(&mut self, message: Value) -> bool {
        self.forget_ended();
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        let id = message.get("id").cloned();
        let result = match method {
            "initialize" => Some(json!({
                "capabilities": {
                    "textDocumentSync": {"openClose": true, "change": 1},
                    "codeActionProvider": true,
                    "executeCommandProvider": {"commands": [START, STOP]},
                },
                "serverInfo": {"name": "thinread-live", "version": env!("CARGO_PKG_VERSION")},
            })),
            "textDocument/didOpen" => {
                let document = &params["textDocument"];
                if let Some(path) = document["uri"].as_str().and_then(uri_path) {
                    let text = document["text"].as_str().unwrap_or_default().to_string();
                    self.changed(&path, text);
                }
                None
            }
            "textDocument/didChange" => {
                if let Some(path) = params["textDocument"]["uri"].as_str().and_then(uri_path)
                    && let Some(text) = params["contentChanges"]
                        .as_array()
                        .and_then(|changes| changes.last())
                        .and_then(|change| change["text"].as_str())
                {
                    self.changed(&path, text.to_string());
                }
                None
            }
            "textDocument/didClose" => {
                if let Some(path) = params["textDocument"]["uri"].as_str().and_then(uri_path) {
                    self.closed(&path);
                }
                None
            }
            "textDocument/codeAction" => Some(self.code_actions(
                params["textDocument"]["uri"].as_str().unwrap_or_default(),
                &params["range"]["start"],
            )),
            "workspace/executeCommand" => {
                let command = params["command"].as_str().unwrap_or_default().to_string();
                let arguments = params["arguments"].as_array().cloned().unwrap_or_default();
                self.execute(&command, &arguments);
                Some(Value::Null)
            }
            "shutdown" => {
                for live in std::mem::take(&mut self.lives) {
                    live.shut_down();
                }
                Some(Value::Null)
            }
            "exit" => return false,
            _ => None,
        };
        if let Some(id) = id {
            let reply = match result {
                Some(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                None if method.starts_with('$') || method.is_empty() => return true,
                None => json!({"jsonrpc": "2.0", "id": id,
                               "error": {"code": -32601, "message": "Method not found"}}),
            };
            send(&self.output, &reply);
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    main: &Path,
    root: &Path,
    slot: &Mutex<Option<Arc<Session>>>,
    show: &AtomicBool,
    jump: &Mutex<Option<Jump>>,
    stop: &AtomicBool,
    documents: &Mutex<HashMap<PathBuf, String>>,
    typed: &Mutex<Instant>,
    output: &Output,
    reader: &Mutex<Reader>,
) {
    let opened = (|| -> Result<(Session, PathBuf)> {
        let build = live::build_dir(main)?;
        std::fs::create_dir_all(&build)?;
        let name = main
            .file_name()
            .and_then(|name| name.to_str())
            .context("Main file name is not UTF-8")?;
        let mut config = SessionConfig::new(root, name);
        config.build_dir = build.clone();
        config.debounce = Duration::from_millis(200);
        Ok((Session::open(config)?, build))
    })();
    let (session, build) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            show_message(
                output,
                true,
                &format!("Thinread live preview of {}: {error:#}", main.display()),
            );
            return;
        }
    };
    let session = Arc::new(session);
    {
        // The editor's unsaved text replaces what Session::open read from disk.
        let documents = documents.lock();
        for (path, text) in documents.iter() {
            if let Ok(relative) = path.strip_prefix(root)
                && let Some(relative) = relative.to_str()
            {
                let _ = session.set_document(relative, text);
            }
        }
        *slot.lock() = Some(session.clone());
    }
    let pdf = live::layout_pdf(&build, main);
    let overlay_dir = build.join("overlay");
    let mut overlays = crate::live_overlay::Overlays::default();
    // The reader draws each retypeset paragraph over the page at once (an
    // overlay); a layout once typing pauses then moves what follows it.
    const QUIET: Duration = Duration::from_millis(150);
    let mut live_since: Option<Instant> = None;
    // Half-typed text is full of errors: new ones wait for a longer pause.
    const SETTLED: Duration = Duration::from_millis(700);
    let mut shown_errors = Errors::new();
    let mut new_errors: Option<Errors> = None;
    let send_overlay = |overlays: &mut crate::live_overlay::Overlays| {
        if overlays.is_empty() {
            reader.lock().overlay(&pdf, None);
            return;
        }
        match overlays.write(&overlay_dir) {
            Ok((generation, path)) => reader.lock().overlay(&pdf, Some((generation, &path))),
            // A paragraph the overlay cannot draw waits for the layout.
            Err(_) => reader.lock().overlay(&pdf, None),
        }
    };
    while !stop.load(Ordering::Acquire) {
        if live_since.is_some_and(|since| since.elapsed() >= QUIET) {
            live_since = None;
            session.request_layout();
        }
        if let Some(errors) = new_errors.take_if(|errors| {
            live_errors::only_fewer(errors, &shown_errors) || typed.lock().elapsed() >= SETTLED
        }) {
            publish(output, &mut shown_errors, errors);
        }
        let timeout = if live_since.is_some() || new_errors.is_some() {
            50
        } else {
            200
        };
        for event in session.poll(Duration::from_millis(timeout)) {
            match event {
                Event::ParagraphUpdate {
                    par_id,
                    versions,
                    status,
                    dl,
                    fragments,
                    ..
                } => {
                    live_since = Some(Instant::now());
                    if overlays.paragraph(
                        par_id.0,
                        versions.source_revision,
                        &status,
                        dl,
                        fragments,
                    ) {
                        send_overlay(&mut overlays);
                    }
                }
                Event::LayoutUpdate {
                    versions,
                    compile,
                    pages_total,
                    pages_changed,
                    placements,
                    ..
                } => {
                    if matches!(compile, CompileStatus::Failed) || pages_total == 0 {
                        // Its diagnostics say why; the reader keeps the last layout.
                        log::debug!("live layout of {} failed", main.display());
                        continue;
                    }
                    log::debug!(
                        "live layout of {}: {pages_total} pages, {} changed",
                        main.display(),
                        pages_changed.len()
                    );
                    overlays.layout(
                        versions.source_revision,
                        &pages_changed,
                        pages_total,
                        &placements,
                    );
                    // Forward and inverse search in the live tab read this map.
                    let map = overlays.source_map(&session.layout_units(), root, |file| {
                        session.document_text(file)
                    });
                    let map_path = live::source_map_path(&pdf);
                    let partial = map_path.with_extension("partial");
                    if let Ok(json) = serde_json::to_vec(&map)
                        && std::fs::write(&partial, json).is_ok()
                    {
                        let _ = std::fs::rename(&partial, &map_path);
                    }
                    if pdf.is_file() {
                        let show = show.swap(false, Ordering::AcqRel);
                        let jump = if show { jump.lock().take() } else { None };
                        reader.lock().notify(&pdf, show, jump);
                        // Edits typed while the pass ran stay drawn.
                        if !overlays.is_empty() {
                            send_overlay(&mut overlays);
                        }
                    }
                    overlays.prepare_fonts(&pages_changed);
                }
                // Each layout reports all its errors; a paragraph's come sooner
                // but name no file.
                Event::Diagnostics { source, items } if source == "background" => {
                    let documents = documents.lock();
                    let text = |path: &Path| {
                        documents
                            .get(path)
                            .cloned()
                            .or_else(|| std::fs::read_to_string(path).ok())
                    };
                    let open: Vec<_> = documents
                        .keys()
                        .filter(|path| path.starts_with(root))
                        .cloned()
                        .collect();
                    // The engine's two alternating output folders.
                    let logs = ["pass-0", "pass-1"].map(|pass| {
                        let job = Path::new(main.file_name().unwrap_or_default());
                        build.join("bg").join(pass).join(job.with_extension("log"))
                    });
                    if let Some(errors) =
                        live_errors::collect(&items, &logs, main, root, text, &open)
                    {
                        new_errors = Some(errors);
                    }
                }
                _ => {}
            }
        }
    }
    publish(output, &mut shown_errors, Errors::new());
}

/// Runs the server on stdin and stdout until the editor sends `exit`.
pub fn run(library: Option<PathBuf>) -> Result<()> {
    let reader = Reader {
        library,
        started: None,
    };
    let output: Output = Arc::new(Mutex::new(Box::new(std::io::stdout())));
    let mut server = Server {
        output,
        documents: Arc::default(),
        typed: Arc::new(Mutex::new(Instant::now())),
        lives: Vec::new(),
        reader: Arc::new(Mutex::new(reader)),
    };
    log::info!("language server started ({})", env!("CARGO_PKG_VERSION"));
    let mut input = BufReader::new(std::io::stdin().lock());
    let ended = (|| -> Result<()> {
        while let Some(message) = read_message(&mut input)? {
            if !server.handle(message) {
                break;
            }
        }
        Ok(())
    })();
    for live in std::mem::take(&mut server.lives) {
        live.shut_down();
    }
    match &ended {
        Ok(()) => log::info!("language server ended"),
        Err(error) => log::error!("language server stopped: {error:#}"),
    }
    ended
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            uri_path("file:///home/a%20b/%E5%8E%84.tex"),
            Some(PathBuf::from("/home/a b/厄.tex"))
        );
        assert_eq!(uri_path("untitled:1"), None);
    }

    #[test]
    fn encodes_file_uris() {
        let path = Path::new("/home/a b/厄 100%.tex");
        assert_eq!(path_uri(path), "file:///home/a%20b/%E5%8E%84%20100%25.tex");
        assert_eq!(uri_path(&path_uri(path)).as_deref(), Some(path));
    }

    #[test]
    fn reads_the_cursor_of_a_start_command() {
        let file = Path::new("/doc/main.tex");
        let uri = json!("file:///doc/main.tex");
        assert_eq!(Jump::from_arguments(file, std::slice::from_ref(&uri)), None);
        let jump = Jump::from_arguments(file, &[uri.clone(), json!(12), json!(5)]).unwrap();
        assert_eq!(jump.position().as_deref(), Some("12:5:/doc/main.tex"));
        let jump = Jump::from_arguments(file, &[uri, json!(3)]).unwrap();
        assert_eq!(jump.position().as_deref(), Some("3:1:/doc/main.tex"));
    }

    #[test]
    fn turns_lsp_positions_into_byte_columns() {
        // "é" is 2 bytes and 1 UTF-16 unit; "𝑥" is 4 bytes and 2 units.
        let text = "first\nié𝑥 word\n";
        assert_eq!(byte_position(text, 0, 0), (1, 1));
        assert_eq!(byte_position(text, 1, 2), (2, 4));
        assert_eq!(byte_position(text, 1, 4), (2, 8));
        // Past the end of the line, or of the text: the line's end.
        assert_eq!(byte_position(text, 0, 99), (1, 6));
        assert_eq!(byte_position(text, 9, 0), (10, 1));
    }

    #[test]
    fn forgets_previews_whose_session_ended() {
        let live = |main: &str, thread: JoinHandle<()>, stop: Arc<AtomicBool>| Live {
            main: PathBuf::from(main),
            root: PathBuf::from("/nonexistent"),
            session: Arc::default(),
            show: Arc::default(),
            jump: Arc::default(),
            stop,
            thread: Some(thread),
        };
        let output: Output = Arc::new(Mutex::new(Box::new(std::io::sink())));
        let mut server = Server {
            output,
            documents: Arc::default(),
            typed: Arc::new(Mutex::new(Instant::now())),
            lives: Vec::new(),
            reader: Arc::new(Mutex::new(Reader {
                library: None,
                started: None,
            })),
        };
        // A session that failed to start: its thread returned at once.
        let failed = std::thread::spawn(|| {});
        while !failed.is_finished() {
            std::thread::yield_now();
        }
        server
            .lives
            .push(live("/nonexistent/failed.tex", failed, Arc::default()));
        // A session still running until it is stopped.
        let stop = Arc::new(AtomicBool::new(false));
        let running = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        server
            .lives
            .push(live("/nonexistent/running.tex", running, stop));

        server.forget_ended();
        assert_eq!(
            server.live_index(Path::new("/nonexistent/failed.tex")),
            None
        );
        assert_eq!(
            server.live_index(Path::new("/nonexistent/running.tex")),
            Some(0)
        );
        for live in std::mem::take(&mut server.lives) {
            live.shut_down();
        }
    }

    #[test]
    fn frames_messages() {
        let body = r#"{"jsonrpc":"2.0","method":"exit"}"#;
        let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        let message = read_message(&mut framed.as_bytes()).unwrap().unwrap();
        assert_eq!(message["method"], "exit");
        assert!(read_message(&mut "".as_bytes()).unwrap().is_none());
    }
}
