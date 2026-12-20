//! Thinread's log file: what went wrong, and how SyncTeX searches resolved.
//!
//! Every Thinread process appends to one file: the reader, the `--lsp`
//! server an editor runs, and the short-lived processes that only forward a
//! request (`--synctex-forward` from an editor) to the running reader. Each
//! line names its process: `2026-12-20 12:30:01.123 reader[4242] WARN
//! omapdf::synctex: …`. Warnings and errors also go to stderr, which an
//! editor shows in its language-server log.
//!
//! The file is `$XDG_STATE_HOME/thinread/thinread.log`
//! (`~/.local/state/thinread/thinread.log`); on systems without a state
//! folder (macOS), `thinread/thinread.log` in the cache folder. When it
//! passes 1 MiB at start-up it becomes `thinread.log.1`, replacing the
//! previous one. `THINREAD_LOG` sets the level (`error`, `warn`, `info`,
//! `debug`, `trace` or `off`; default `info` for Thinread, `warn` for the
//! libraries it uses).
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

/// Size past which the log is set aside at start-up.
const ROTATE_BYTES: u64 = 1 << 20;

/// The log file's path.
pub fn path() -> Option<PathBuf> {
    let directory = dirs::state_dir().or_else(dirs::cache_dir)?;
    Some(directory.join("thinread").join("thinread.log"))
}

struct Logger {
    /// `reader`, `lsp` or `cli`.
    role: std::sync::RwLock<&'static str>,
    file: Option<Mutex<File>>,
    /// The most detailed level written for Thinread's own modules.
    own: log::LevelFilter,
    /// The same, for libraries (gpui, rtex).
    others: log::LevelFilter,
}

impl Logger {
    fn own_module(target: &str) -> bool {
        target.starts_with("omapdf") || target.starts_with("thinread")
    }
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        let limit = if Self::own_module(metadata.target()) {
            self.own
        } else {
            self.others
        };
        metadata.level() <= limit
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{} {}[{}] {} {}: {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            self.role.read().map_or("?", |role| *role),
            std::process::id(),
            record.level(),
            record.target(),
            record.args()
        );
        if let Some(file) = &self.file
            && let Ok(mut file) = file.lock()
        {
            // One write per line: with O_APPEND, lines from several
            // processes do not interleave.
            let _ = file.write_all(line.as_bytes());
        }
        if record.level() <= log::Level::Warn {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
    }

    fn flush(&self) {
        if let Some(file) = &self.file
            && let Ok(mut file) = file.lock()
        {
            let _ = file.flush();
        }
    }
}

/// The levels `THINREAD_LOG` asks for: `(Thinread's modules, libraries)`.
fn levels(setting: Option<&str>) -> (log::LevelFilter, log::LevelFilter) {
    match setting.map(str::trim).and_then(|value| value.parse().ok()) {
        Some(level) => (level, level.min(log::LevelFilter::Warn)),
        None => (log::LevelFilter::Info, log::LevelFilter::Warn),
    }
}

fn open(path: &PathBuf) -> std::io::Result<File> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > ROTATE_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    OpenOptions::new().create(true).append(true).open(path)
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Rename this process in later lines: a start that turns out to be the
/// reader rather than a request forwarded to it.
pub fn set_role(role: &'static str) {
    if let Some(logger) = LOGGER.get()
        && let Ok(mut current) = logger.role.write()
    {
        *current = role;
    }
}

/// Start logging for this process, `role` naming it in each line. Panics are
/// logged too. Calling it again does nothing.
pub fn init(role: &'static str) {
    if LOGGER.get().is_some() {
        return;
    }
    let (own, others) = levels(std::env::var("THINREAD_LOG").ok().as_deref());
    let file = path().and_then(|path| match open(&path) {
        Ok(file) => Some(Mutex::new(file)),
        Err(error) => {
            eprintln!("Thinread: cannot open the log {}: {error}", path.display());
            None
        }
    });
    let logger = LOGGER.get_or_init(|| Logger {
        role: std::sync::RwLock::new(role),
        file,
        own,
        others,
    });
    if log::set_logger(logger).is_err() {
        return;
    }
    log::set_max_level(own.max(others));
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!(target: "thinread", "{info}");
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::LevelFilter::*;

    #[test]
    fn level_setting() {
        assert_eq!(levels(None), (Info, Warn));
        assert_eq!(levels(Some("debug")), (Debug, Warn));
        assert_eq!(levels(Some("error")), (Error, Error));
        assert_eq!(levels(Some("off")), (Off, Off));
        assert_eq!(levels(Some("nonsense")), (Info, Warn));
    }
}
