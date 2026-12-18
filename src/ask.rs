//! Ask an AI assistant about what the reader shows, without a chat in the
//! reader: Thinread gathers the selection, area or page and hands it to the
//! Ask AI script, `ask-ai` in the configuration folder, and the conversation
//! continues wherever that script sends it (for DeepSeek Harness, its
//! browser tab).
//!
//! The script is called three ways:
//!
//! ```text
//! ask-ai send REQUEST.json    exit 0 when sent; stdout's last line is shown
//! ask-ai list BOOK            stdout: JSON array of Chat
//! ask-ai pin BOOK CHAT_ID     make CHAT_ID the book's chat
//! ```
//!
//! On failure the script exits non-zero and its last line on stderr is shown.

use crate::document::{Document, Rect};
use crate::region::{Region, Slice};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

/// The Ask AI script's name in the configuration folder.
pub const SCRIPT_NAME: &str = "ask-ai";

/// The script Thinread writes there the first time it starts: the DeepSeek
/// Harness bridge.
const DEFAULT_SCRIPT: &str = include_str!("../assets/ask-ai");

/// Notes, beside the library, that the default script has been written, so
/// that a script the user deletes stays deleted.
const WRITTEN_MARKER: &str = "ask-ai-written";

/// Where the Ask AI script is.
pub fn script(config_directory: &Path) -> PathBuf {
    config_directory.join(SCRIPT_NAME)
}

/// Write the default script into `config_directory`, once: after the first
/// time (noted in `data_directory`) the file is the user's to edit, replace
/// or delete. A script already there is left alone. Returns whether it wrote
/// the script.
pub fn write_default_script(config_directory: &Path, data_directory: &Path) -> Result<bool> {
    let marker = data_directory.join(WRITTEN_MARKER);
    if marker.exists() {
        return Ok(false);
    }
    let path = script(config_directory);
    let wrote = if path.symlink_metadata().is_ok() {
        false
    } else {
        std::fs::create_dir_all(config_directory)
            .with_context(|| format!("Cannot create {}", config_directory.display()))?;
        std::fs::write(&path, DEFAULT_SCRIPT)
            .with_context(|| format!("Cannot write {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        true
    };
    std::fs::create_dir_all(data_directory)
        .with_context(|| format!("Cannot create {}", data_directory.display()))?;
    std::fs::write(
        &marker,
        format!(
            "Thinread wrote its default Ask AI script to {} and will not write it again.\n",
            path.display()
        ),
    )
    .with_context(|| format!("Cannot write {}", marker.display()))?;
    Ok(wrote)
}

/// What `send` reads from REQUEST.json. Pages are 1-based positions in the
/// file.
#[derive(Debug, Serialize)]
pub struct Request {
    pub version: u32,
    pub file: PathBuf,
    pub page: usize,
    pub last_page: Option<usize>,
    pub question: String,
    pub new_chat: bool,
    /// The selected text, or the text layer inside a selected area.
    pub selection: Option<String>,
    /// The text of the page, for context.
    pub context: Option<String>,
    /// A PNG of the selected area (or of a page with no text layer).
    pub image: Option<PathBuf>,
    /// What to tell the assistant at the start of a chat (Settings → AI
    /// instructions), if anything. The helper sends it with a chat's first
    /// question, and again after it changes.
    pub instructions: Option<String>,
}

/// The "AI instructions": the text of `ai_instructions.md` in the
/// configuration directory (Settings → AI instructions). None when it is
/// missing or blank: no instructions are sent.
pub fn instructions(config_directory: Option<&Path>) -> Option<String> {
    config_directory
        .and_then(|directory| std::fs::read_to_string(directory.join("ai_instructions.md")).ok())
        .filter(|text| !text.trim().is_empty())
}

/// One chat `list` offers.
#[derive(Clone, Debug, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub ago: String,
    /// The chat this book's questions go to now.
    #[serde(default)]
    pub current: bool,
    /// A chat that has had questions about this book.
    #[serde(default)]
    pub book: bool,
}

/// Where requests and images are written: `~/.cache/thinread/ask`.
pub fn ask_dir() -> Result<PathBuf> {
    let dir = dirs::cache_dir()
        .context("No cache directory")?
        .join("thinread/ask");
    std::fs::create_dir_all(&dir).with_context(|| format!("Cannot create {}", dir.display()))?;
    Ok(dir)
}

/// Start the script at `path` with `arguments`, and wait for it.
fn output(path: &Path, arguments: &[&std::ffi::OsStr]) -> Result<std::process::Output> {
    if path.symlink_metadata().is_err() {
        bail!("No Ask AI script at {}", path.display());
    }
    Command::new(path)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("Cannot run {}", path.display()))
}

/// Run the script and return its last line of output.
fn run(path: &Path, arguments: &[&std::ffi::OsStr]) -> Result<String> {
    let output = output(path, arguments)?;
    let last = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.trim().to_string())
            .unwrap_or_default()
    };
    if !output.status.success() {
        let message = last(&output.stderr);
        bail!(if message.is_empty() {
            format!("{} failed ({})", path.display(), output.status)
        } else {
            message
        });
    }
    Ok(last(&output.stdout))
}

/// Send `request`, with `image` as its PNG, to the script at `path`. Waits
/// for the script; the files written for it are removed afterwards.
pub fn send(path: &Path, mut request: Request, image: Option<Vec<u8>>) -> Result<String> {
    let dir = ask_dir()?;
    let stamp = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_millis())
            .unwrap_or_default()
    );
    let image_path = dir.join(format!("request-{stamp}.png"));
    let request_path = dir.join(format!("request-{stamp}.json"));
    if let Some(bytes) = &image {
        std::fs::write(&image_path, bytes).context("Cannot save the selected area")?;
        request.image = Some(image_path.clone());
    }
    let result = std::fs::write(&request_path, serde_json::to_vec_pretty(&request)?)
        .context("Cannot write the question")
        .and_then(|()| run(path, &["send".as_ref(), request_path.as_os_str()]));
    let _ = std::fs::remove_file(&request_path);
    if image.is_some() {
        let _ = std::fs::remove_file(&image_path);
    }
    result
}

/// The chats `book`'s questions can go to, the current one first.
pub fn list(path: &Path, book: &Path) -> Result<Vec<Chat>> {
    let output = output(path, &["list".as_ref(), book.as_os_str()])?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(if message.is_empty() {
            "Listing chats failed".to_string()
        } else {
            message
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('['))
        .context("The chat list was not JSON")?;
    serde_json::from_str(line).context("The chat list was not JSON")
}

/// Make `id` the chat `book`'s questions go to.
pub fn pin(path: &Path, book: &Path, id: &str) -> Result<String> {
    run(path, &["pin".as_ref(), book.as_os_str(), id.as_ref()])
}

/// The text layer of `page` (0-based), loading it if needed.
pub fn page_text(doc: &Document, page: usize, cancel: &AtomicBool) -> Result<String> {
    doc.ensure_pages_text(page..page + 1, cancel)?;
    let words = &doc.pages.get(page).context("Page out of range")?.words;
    Ok(crate::document::join_words(
        words.iter().map(|word| word.text.as_str()),
    ))
}

/// The text layer inside a selected area: the words whose centres lie in it.
pub fn region_text(doc: &Document, region: &Region, cancel: &AtomicBool) -> Result<String> {
    let mut parts = Vec::new();
    for slice in &region.slices {
        doc.ensure_pages_text(slice.page..slice.page + 1, cancel)?;
        let Some(page) = doc.pages.get(slice.page) else {
            continue;
        };
        let s = slice.source;
        let inside = page.words.iter().filter(|word| {
            let x = word.rect.x + word.rect.width / 2.;
            let y = word.rect.y + word.rect.height / 2.;
            x >= s.x && x <= s.x + s.width && y >= s.y && y <= s.y + s.height
        });
        let text = crate::document::join_words(inside.map(|word| word.text.as_str()));
        if !text.is_empty() {
            parts.push(text);
        }
    }
    Ok(parts.join("\n"))
}

/// A whole page as an area, about `width` pixels wide: what is sent for a
/// scanned page with no text layer.
pub fn page_region(doc: &Document, page: usize, width: u32) -> Result<Region> {
    let content = doc.pages.get(page).context("Page out of range")?;
    let width = width.clamp(64, 4096);
    let height = ((width as f32) * content.height / content.width).ceil() as u32;
    anyhow::ensure!(
        (2..=8192).contains(&height),
        "The page is too tall to send as an image"
    );
    Ok(Region {
        width,
        height,
        background: 0xffffff,
        slices: vec![Slice {
            page,
            source: Rect {
                x: 0.,
                y: 0.,
                width: content.width,
                height: content.height,
            },
            target: Rect {
                x: 0.,
                y: 0.,
                width: width as f32,
                height: height as f32,
            },
            size: [content.width, content.height],
            raster_width: width,
            overlays: Vec::new(),
        }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_come_only_from_the_file() {
        let directory = std::env::temp_dir().join(format!("thinread-ask-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        assert_eq!(instructions(None), None);
        assert_eq!(instructions(Some(&directory)), None);
        std::fs::write(directory.join("ai_instructions.md"), "  \n").unwrap();
        assert_eq!(instructions(Some(&directory)), None);
        std::fs::write(directory.join("ai_instructions.md"), "Answer in Chinese.").unwrap();
        assert_eq!(
            instructions(Some(&directory)).as_deref(),
            Some("Answer in Chinese.")
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    fn temporary(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("thinread-ask-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn default_script_is_written_once() {
        let root = temporary("once");
        let (config, data) = (root.join("config"), root.join("data"));
        assert!(write_default_script(&config, &data).unwrap());
        let path = script(&config);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_SCRIPT);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        // Deleted by the user: it stays deleted.
        std::fs::remove_file(&path).unwrap();
        assert!(!write_default_script(&config, &data).unwrap());
        assert!(!path.exists());
        let error = run(&path, &[]).unwrap_err().to_string();
        assert!(error.starts_with("No Ask AI script at "), "{error}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn existing_script_is_kept() {
        let root = temporary("kept");
        let (config, data) = (root.join("config"), root.join("data"));
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(script(&config), "mine").unwrap();
        assert!(!write_default_script(&config, &data).unwrap());
        assert_eq!(std::fs::read_to_string(script(&config)).unwrap(), "mine");
        assert!(data.join(WRITTEN_MARKER).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn script_output_and_errors() {
        use std::os::unix::fs::PermissionsExt;
        let root = temporary("run");
        let write = |name: &str, body: &str| {
            let path = root.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let ok = write("ok", "echo one; echo; echo sent");
        assert_eq!(run(&ok, &[]).unwrap(), "sent");
        let failing = write("fail", "echo first >&2; echo why >&2; exit 3");
        assert_eq!(run(&failing, &[]).unwrap_err().to_string(), "why");
        let chats = write("list", r#"echo '[{"id":"a","title":"T","current":true}]'"#);
        let chats = list(&chats, Path::new("/b.pdf")).unwrap();
        assert_eq!(chats.len(), 1);
        assert!(chats[0].current && !chats[0].book);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
