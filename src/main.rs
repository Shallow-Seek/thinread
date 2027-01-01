mod helper;
mod persistence;
mod reader;
#[cfg(target_os = "linux")]
mod software_renderer;
mod workspace;

use clap::Parser;
use gpui::*;
use std::{path::PathBuf, sync::Arc};

#[derive(Parser)]
#[command(name = "Thinread", bin_name = "thinread", version, about)]
struct Arguments {
    /// PDF or DjVu to open
    files: Vec<PathBuf>,
    /// Initial page (one based)
    #[arg(long)]
    page: Option<usize>,
    /// Select these words of the page and scroll to them, such as 120-240, or
    /// 120-24.15 to end on word 15 of page 24, or L7-12 for whole lines. An Ask
    /// AI request has them.
    #[arg(long, requires = "page")]
    words: Option<String>,
    /// Inspect a PDF or DjVu without starting the GUI
    #[arg(long)]
    inspect: bool,
    /// Use a separate library file
    #[arg(long)]
    library: Option<PathBuf>,
    /// Directory containing keys_user.config and prefs_user.config
    #[arg(long)]
    config: Option<PathBuf>,
    /// Execute a command after the document loads (repeatable)
    #[arg(long = "execute-command")]
    commands: Vec<String>,
    /// Stay resident in the background after closing windows for instant document opens
    #[arg(long)]
    daemon: bool,
    /// Show where a TeX source position appears in the PDF (SyncTeX forward search).
    /// COLUMN is a 1-based byte column, as Vim's col('.') reports it.
    /// Without a PDF, the main file's PDF is shown (found as the live preview
    /// finds it: %!TEX root, \documentclass, or the file that includes it).
    #[arg(long = "synctex-forward", value_name = "LINE:COLUMN:FILE")]
    synctex_forward: Option<String>,
    /// The editor command a Ctrl+click on this PDF runs (SyncTeX inverse search),
    /// for the tab showing it. %{file}, %{line}, %{column} and %{byte_column} are
    /// replaced. A forward search without it returns clicks to the default editor.
    #[arg(long = "inverse-search", value_name = "COMMAND")]
    inverse_search: Option<String>,
    /// Run as a language server on stdin/stdout for live LaTeX preview: editors
    /// start it beside texlab, and it shows unsaved changes in the reader.
    #[arg(long)]
    lsp: bool,
}

fn main() -> anyhow::Result<()> {
    let mut arguments = Arguments::parse();
    // A plain start is a request forwarded to the running reader until it
    // turns out to be the reader itself.
    omapdf::logging::init(if arguments.lsp { "lsp" } else { "cli" });
    if arguments.lsp {
        // rtex reads its support folder from the environment. Set it now,
        // while this process has a single thread.
        if std::env::var_os("RTEX_TEXDIR").is_none() {
            let directory = omapdf::live::support_files()?;
            // SAFETY: no other thread exists yet.
            unsafe { std::env::set_var("RTEX_TEXDIR", directory) };
        }
        return omapdf::lsp::run(arguments.library);
    }
    if arguments.inspect {
        let document = omapdf::document::Document::open_preview(
            arguments
                .files
                .first()
                .map(|p| p.as_path())
                .ok_or_else(|| anyhow::anyhow!("--inspect requires a file"))?,
        )?;
        println!(
            "{}\n{} pages\nSHA256 {}",
            document.title,
            document.pages.len(),
            document.id
        );
        return Ok(());
    }
    let library = arguments.library.unwrap_or_else(|| {
        let data = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        data.join("thinread/library.json")
    });
    let mut commands = arguments.commands.clone();
    if let Some(command) = omapdf::synctex::editor_command(
        arguments.inverse_search.as_deref(),
        arguments.synctex_forward.is_some(),
    )? {
        commands.push(command);
    }
    if let Some(forward) = &arguments.synctex_forward {
        let source = omapdf::synctex::parse_forward(forward)?;
        // Without a PDF, show the one the source compiles into.
        if arguments.files.is_empty() {
            arguments
                .files
                .push(omapdf::synctex::pdf_for_source(&source.file));
        }
        let file = source
            .file
            .canonicalize()
            .map_err(|error| anyhow::anyhow!("Cannot find {}: {error}", source.file.display()))?;
        let file = file
            .to_str()
            .filter(|file| !file.contains([';', '\n']))
            .ok_or_else(|| anyhow::anyhow!("Unsupported TeX file name: {}", file.display()))?;
        commands.push(format!(
            "synctex_forward {}:{}:{file}",
            source.line, source.byte_column
        ));
    }
    if let (Some(page), Some(words)) = (arguments.page, &arguments.words) {
        omapdf::selection::Passage::parse(page, words)?;
        commands.push(format!("show_words {page} {words}"));
    }
    let request = omapdf::ipc::Request {
        file: arguments
            .files
            .first()
            .map(|p| p.canonicalize())
            .transpose()?,
        page: arguments.page.map(|p| p.saturating_sub(1)),
        commands,
        activation_token: std::env::var("XDG_ACTIVATION_TOKEN")
            .ok()
            .filter(|token| !token.is_empty()),
    };
    #[cfg(target_os = "linux")]
    if let Some(mut command) = software_renderer::fallback_command(&library)? {
        use std::os::unix::process::CommandExt;
        // Restart before acquiring the primary-instance lock or accepting IPC.
        return Err(command.exec().into());
    }
    let mut server = match omapdf::ipc::Server::start(&library, &request)? {
        omapdf::ipc::Instance::Forwarded => {
            for file in arguments.files.iter().skip(1) {
                omapdf::ipc::Server::start(
                    &library,
                    &omapdf::ipc::Request {
                        file: Some(file.canonicalize()?),
                        ..Default::default()
                    },
                )?;
            }
            log::info!(
                "forwarded to the running reader: {} {:?}",
                request
                    .file
                    .as_ref()
                    .map_or_else(|| "(no file)".into(), |file| file.display().to_string()),
                request.commands
            );
            return Ok(());
        }
        omapdf::ipc::Instance::Primary(server) => {
            omapdf::logging::set_role("reader");
            log::info!(
                "Thinread {} started: {:?} {:?}",
                env!("CARGO_PKG_VERSION"),
                request.file,
                request.commands
            );
            server
        }
    };
    let requests = server.take_receiver();

    let config_path = arguments.config.unwrap_or_else(|| {
        let config = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        config.join("thinread")
    });
    let config = omapdf::config::Config::load(&config_path)?;
    let rasterizer = Arc::new(omapdf::raster::Rasterizer::new());
    rasterizer.set_contrast(config.dark_contrast);
    rasterizer.set_quality(config.render_scale);
    rasterizer.set_sharpness(config.render_sharpness);
    // Start opening the document shown first right away: the one named on
    // the command line, or else the active tab saved at the last exit.
    let initial_tabs = workspace::PreparedWorkspace::tabs(&library, request.file.is_none());
    let daemon = arguments.daemon;
    let has_initial = request.file.is_some() || !request.commands.is_empty();
    let first_file = request.file.clone().or_else(|| {
        // A daemon without a request opens no window yet.
        (!daemon || has_initial)
            .then(|| initial_tabs.active_path().map(PathBuf::from))
            .flatten()
    });
    let prepared_library = {
        let library_path = library.clone();
        std::thread::spawn(move || initial_tabs.with_library(&library_path))
    };
    let prepared = first_file.map(|path| {
        reader::PreparedOpen::new(
            path,
            request.file.as_ref().and(request.page),
            config.clone(),
            library.clone(),
            rasterizer.clone(),
        )
    });
    let application = Application::new().with_assets(omapdf::appearance::Icons);
    // Finder (double-click, Open With, dropping on the Dock icon) hands files to
    // the app as URLs instead of arguments. Send each one through the control
    // socket, which delivers it like `thinread FILE` from a second process.
    #[cfg(target_os = "macos")]
    {
        let library = library.clone();
        application.on_open_urls(move |urls| {
            let library = library.clone();
            std::thread::spawn(move || {
                for file in urls.iter().filter_map(|url| file_url_path(url)) {
                    let request = omapdf::ipc::Request {
                        file: Some(file),
                        ..Default::default()
                    };
                    let _ = omapdf::ipc::forward(&library, &request);
                }
            });
        });
    }
    application.run(move |cx: &mut App| {
        let startup_fonts = vec![
            std::borrow::Cow::Borrowed(
                include_bytes!("../assets/fonts/ReaderSans-Regular.ttf").as_slice(),
            ),
            std::borrow::Cow::Borrowed(
                include_bytes!("../assets/fonts/ReaderSans-Medium.ttf").as_slice(),
            ),
            std::borrow::Cow::Borrowed(
                include_bytes!("../assets/fonts/ReaderSans-Bold.ttf").as_slice(),
            ),
        ];
        cx.text_system()
            .add_fonts(startup_fonts)
            .expect("Cannot load bundled UI font");
        cx.on_window_closed(move |cx| {
            if !daemon && cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let initial_library = prepared_library.join().expect("Loading initial workspace");
        let mut initial_handle: Option<WindowHandle<workspace::Workspace>> = None;
        if !daemon || has_initial {
            let mut initial = vec![request];
            for path in arguments.files.into_iter().skip(1) {
                initial.push(omapdf::ipc::Request {
                    file: Some(path),
                    ..Default::default()
                });
            }
            initial_handle = Some(workspace::open_window_prepared(
                library.clone(),
                config_path.clone(),
                config.clone(),
                initial_library,
                rasterizer.clone(),
                initial,
                prepared,
                cx,
            ));
        }
        let ipc_library = library.clone();
        let ipc_config_path = config_path.clone();
        let ipc_rasterizer = rasterizer.clone();
        cx.spawn(async move |cx| {
            while let Some(request) = requests.recv_async().await {
                let mut pending = vec![request];
                pending.extend(requests.try_iter());
                for mut request in pending {
                    let needs_window = cx
                        .update(|cx| {
                            !cx.windows()
                                .into_iter()
                                .any(|w| w.downcast::<workspace::Workspace>().is_some())
                        })
                        .unwrap_or(false);
                    if needs_window {
                        // A live layout reloads an open preview and a stopped
                        // one closes it; without a window only "show the
                        // preview" opens one.
                        if request.commands.iter().any(|c| {
                            c == "live_reload"
                                || c == "live_close"
                                || c.starts_with("live_overlay ")
                        }) {
                            continue;
                        }
                        request.commands.retain(|c| c != "live_open");
                    }
                    let mut prepared = None;
                    if needs_window {
                        let path = ipc_library.clone();
                        let config = ipc_config_path.clone();
                        let restore = request.file.is_none();
                        prepared = Some(
                            cx.background_executor()
                                .spawn(async move {
                                    persistence::flush();
                                    (
                                        workspace::PreparedWorkspace::load(&path, restore),
                                        omapdf::config::Config::load(&config).unwrap_or_default(),
                                    )
                                })
                                .await,
                        );
                    }
                    let _ = cx.update(|cx| {
                        let target = cx
                            .active_window()
                            .and_then(|w| w.downcast::<workspace::Workspace>())
                            .or_else(|| {
                                cx.windows()
                                    .into_iter()
                                    .find_map(|w| w.downcast::<workspace::Workspace>())
                            })
                            .or(initial_handle);
                        let delivered = target.is_some_and(|handle| {
                            handle
                                .update(cx, |workspace, window, cx| {
                                    workspace.receive(request.clone(), window, cx)
                                })
                                .is_ok()
                        });
                        if !delivered {
                            if request.file.is_none()
                                && request.commands.iter().any(|c| {
                                    c.split(';').any(|part| matches!(part.trim(), "q" | "quit"))
                                })
                            {
                                cx.quit();
                                return;
                            }
                            let Some((initial, fresh_config)) = prepared else {
                                return;
                            };
                            let handle = workspace::open_window_prepared(
                                ipc_library.clone(),
                                ipc_config_path.clone(),
                                fresh_config,
                                initial,
                                ipc_rasterizer.clone(),
                                vec![request],
                                None,
                                cx,
                            );
                            initial_handle = Some(handle);
                            workspace::activate_app(cx);
                        }
                    });
                }
            }
        })
        .detach();
        cx.activate(true);
    });
    persistence::flush();
    Ok(())
}

/// The path of a `file://` URL, decoding `%XX` escapes.
#[cfg(target_os = "macos")]
fn file_url_path(url: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = url.strip_prefix("file://")?;
    // Skip an authority such as `localhost`.
    let rest = &rest[rest.find('/')?..];
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = rest
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    // Not `super::*`: gpui's glob import brings its own `test` attribute.
    use super::file_url_path;
    use std::path::PathBuf;
    #[test]
    fn file_urls_become_paths() {
        assert_eq!(
            file_url_path("file:///Users/me/My%20Book.pdf"),
            Some(PathBuf::from("/Users/me/My Book.pdf"))
        );
        assert_eq!(
            file_url_path("file://localhost/tmp/a.djvu"),
            Some(PathBuf::from("/tmp/a.djvu"))
        );
        assert_eq!(file_url_path("https://example.com/a.pdf"), None);
    }
}
