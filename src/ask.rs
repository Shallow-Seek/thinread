//! Ask an AI assistant about what the reader shows, without a chat in the
//! reader: Thinread gathers the selection, area or page and hands it to an
//! external helper (`ai_command`), and the conversation continues wherever
//! that helper sends it (for DeepSeek Harness, its browser tab).
//!
//! The helper is called three ways:
//!
//! ```text
//! <ai_command> send REQUEST.json    exit 0 when sent; stdout's last line is shown
//! <ai_command> list BOOK            stdout: JSON array of Chat
//! <ai_command> pin BOOK CHAT_ID     make CHAT_ID the book's chat
//! ```
//!
//! On failure the helper exits non-zero and its last line on stderr is shown.

use crate::document::{Document, Rect};
use crate::region::{Region, Slice};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

/// The helper used when `ai_command` is unset: the DeepSeek Harness bridge
/// installed with Thinread's package.
pub const DEFAULT_COMMAND: &str = "thinread-dsh-ask";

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
    /// What to tell the assistant at the start of a chat (the Settings
    /// window's "AI instructions"). The helper sends it with a chat's first
    /// question, and again after it changes.
    pub instructions: Option<String>,
}

/// The built-in "AI instructions".
pub const DEFAULT_INSTRUCTIONS: &str = include_str!("../assets/ai_instructions.md");

/// The "AI instructions": `ai_instructions.md` in the configuration
/// directory when it has any text, else the built-in ones.
pub fn instructions(config_directory: Option<&Path>) -> String {
    config_directory
        .and_then(|directory| std::fs::read_to_string(directory.join("ai_instructions.md")).ok())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_INSTRUCTIONS.to_string())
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

fn program(template: &str) -> Result<Vec<String>> {
    let template = template.trim();
    let template = if template.is_empty() {
        DEFAULT_COMMAND
    } else {
        template
    };
    let words = shlex::split(template).context("ai_command has unbalanced quotes")?;
    if words.is_empty() {
        bail!("ai_command is empty");
    }
    Ok(words)
}

/// Run the helper and return its last line of output.
fn run(template: &str, arguments: &[&std::ffi::OsStr]) -> Result<String> {
    let words = program(template)?;
    let output = Command::new(&words[0])
        .args(&words[1..])
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("Cannot run {} (set ai_command)", words[0]))?;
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
            format!("{} failed ({})", words[0], output.status)
        } else {
            message
        });
    }
    Ok(last(&output.stdout))
}

/// Send `request`, with `image` as its PNG. Waits for the helper; the files
/// written for it are removed afterwards.
pub fn send(template: &str, mut request: Request, image: Option<Vec<u8>>) -> Result<String> {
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
        .and_then(|()| run(template, &["send".as_ref(), request_path.as_os_str()]));
    let _ = std::fs::remove_file(&request_path);
    if image.is_some() {
        let _ = std::fs::remove_file(&image_path);
    }
    result
}

/// The chats `book`'s questions can go to, the current one first.
pub fn list(template: &str, book: &Path) -> Result<Vec<Chat>> {
    let output = {
        let words = program(template)?;
        Command::new(&words[0])
            .args(&words[1..])
            .args(["list".as_ref(), book.as_os_str()])
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("Cannot run {} (set ai_command)", words[0]))?
    };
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
pub fn pin(template: &str, book: &Path, id: &str) -> Result<String> {
    run(template, &["pin".as_ref(), book.as_os_str(), id.as_ref()])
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
    fn instructions_file_overrides_the_built_in_text() {
        let directory = std::env::temp_dir().join(format!("thinread-ask-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        assert_eq!(instructions(None), DEFAULT_INSTRUCTIONS);
        assert_eq!(instructions(Some(&directory)), DEFAULT_INSTRUCTIONS);
        std::fs::write(directory.join("ai_instructions.md"), "  \n").unwrap();
        assert_eq!(instructions(Some(&directory)), DEFAULT_INSTRUCTIONS);
        std::fs::write(directory.join("ai_instructions.md"), "Answer in Chinese.").unwrap();
        assert_eq!(instructions(Some(&directory)), "Answer in Chinese.");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn default_command_when_unset() {
        assert_eq!(program("  ").unwrap(), vec![DEFAULT_COMMAND]);
        assert_eq!(
            program("node '/a b/ask.mjs'").unwrap(),
            vec!["node", "/a b/ask.mjs"]
        );
        assert!(program("node 'unbalanced").is_err());
    }

    #[test]
    fn helper_output_and_errors() {
        let ok = run("sh -c 'echo one; echo; echo sent' x", &[]).unwrap();
        assert_eq!(ok, "sent");
        let error = run("sh -c 'echo first >&2; echo why >&2; exit 3' x", &[]).unwrap_err();
        assert_eq!(error.to_string(), "why");
        let chats = list("sh -c 'echo \"[{\\\"id\\\":\\\"a\\\",\\\"title\\\":\\\"T\\\",\\\"current\\\":true}]\"' x", Path::new("/b.pdf")).unwrap();
        assert_eq!(chats.len(), 1);
        assert!(chats[0].current && !chats[0].book);
    }
}
