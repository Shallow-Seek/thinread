mod helper;
mod persistence;
mod reader;
mod software_renderer;
mod workspace;

use clap::Parser;
use gpui::*;
use std::{path::PathBuf, sync::Arc};

#[derive(Parser)]
#[command(name = "Thinread", bin_name = "thinread", version, about)]
struct Arguments {
    /// PDF, EPUB or DjVu to open
    files: Vec<PathBuf>,
    /// Initial page (one based)
    #[arg(long)]
    page: Option<usize>,
    /// Inspect a PDF, EPUB or DjVu without starting the GUI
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

/// Thinread was Omapdf: on the first start, copy the named settings or
/// library files from `base/omapdf` to `base/thinread`. The originals stay, so
/// an installed Omapdf keeps working.
fn adopt_omapdf_files(base: &std::path::Path, names: &[&str]) {
    let (old, new) = (base.join("omapdf"), base.join("thinread"));
    if new.exists() || !old.is_dir() {
        return;
    }
    fn copy(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        if from.is_dir() {
            std::fs::create_dir_all(to)?;
            for entry in std::fs::read_dir(from)? {
                let entry = entry?;
                copy(&entry.path(), &to.join(entry.file_name()))?;
            }
            Ok(())
        } else {
            std::fs::copy(from, to).map(|_| ())
        }
    }
    let result = std::fs::create_dir_all(&new).and_then(|()| {
        names
            .iter()
            .map(|name| old.join(name))
            .filter(|from| from.exists())
            .try_for_each(|from| copy(&from, &new.join(from.file_name().unwrap())))
    });
    match result {
        Ok(()) => eprintln!("Thinread: copied Omapdf files from {}", old.display()),
        Err(error) => eprintln!("Thinread: could not copy {}: {error}", old.display()),
    }
}

fn main() -> anyhow::Result<()> {
    omapdf::memory::configure();
    let mut arguments = Arguments::parse();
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
        let epub = arguments
            .config
            .as_ref()
            .map(|directory| omapdf::config::Config::load(directory).map(|config| config.epub))
            .transpose()?
            .unwrap_or_default();
        let document = omapdf::document::Document::open_with_options(
            arguments
                .files
                .first()
                .map(|p| p.as_path())
                .ok_or_else(|| anyhow::anyhow!("--inspect requires a file"))?,
            epub,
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
        adopt_omapdf_files(
            &data,
            &[
                "library.json",
                "library.json.tabs.json",
                "library.json.imports",
            ],
        );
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
    let request = omapdf::ipc::Request {
        file: arguments
            .files
            .first()
            .map(|p| p.canonicalize())
            .transpose()?,
        page: arguments.page.map(|p| p.saturating_sub(1)),
        commands,
    };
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
            return Ok(());
        }
        omapdf::ipc::Instance::Primary(server) => server,
    };
    let requests = server.take_receiver();

    let config_path = arguments.config.unwrap_or_else(|| {
        let config = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        adopt_omapdf_files(&config, &["prefs_user.config", "keys_user.config"]);
        config.join("thinread")
    });
    let config = omapdf::config::Config::load(&config_path)?;
    let prepared_host_font = std::thread::spawn(|| {
        let appearance = omapdf::appearance::Appearance::load();
        appearance
            .font_file()
            .and_then(|path| std::fs::read(path).ok())
    });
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
    Application::new()
        .with_assets(omapdf::appearance::Icons)
        .run(move |cx: &mut App| {
            let mut startup_fonts = vec![
                std::borrow::Cow::Borrowed(
                    include_bytes!("../assets/fonts/ReaderMono.ttf").as_slice(),
                ),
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
            if let Ok(Some(bytes)) = prepared_host_font.join() {
                startup_fonts.push(std::borrow::Cow::Owned(bytes));
            }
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
                                            omapdf::config::Config::load(&config)
                                                .unwrap_or_default(),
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

#[cfg(test)]
mod tests {
    use super::adopt_omapdf_files;

    #[test]
    fn first_start_copies_omapdf_files_once_and_keeps_originals() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("omapdf");
        std::fs::create_dir_all(old.join("library.json.imports")).unwrap();
        std::fs::write(old.join("library.json"), "{}").unwrap();
        std::fs::write(old.join("library.json.imports/a.pdf"), "pdf").unwrap();
        std::fs::write(old.join("library.lock"), "").unwrap();
        let names = [
            "library.json",
            "library.json.tabs.json",
            "library.json.imports",
        ];
        adopt_omapdf_files(base.path(), &names);
        let new = base.path().join("thinread");
        assert_eq!(
            std::fs::read_to_string(new.join("library.json")).unwrap(),
            "{}"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("library.json.imports/a.pdf")).unwrap(),
            "pdf"
        );
        assert!(!new.join("library.lock").exists());
        assert!(old.join("library.json").exists());
        // Once Thinread has its own folder, later Omapdf changes stay separate.
        std::fs::write(old.join("library.json"), "{\"later\":1}").unwrap();
        adopt_omapdf_files(base.path(), &names);
        assert_eq!(
            std::fs::read_to_string(new.join("library.json")).unwrap(),
            "{}"
        );
    }
}
