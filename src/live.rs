//! Live LaTeX preview through realtime-tex: shared pieces of `thinread --lsp`
//! (which runs the rtex session) and the reader (which shows its layouts).
//!
//! The session runs in the LSP process the editor starts, never in the reader,
//! so the reader only ever opens a PDF and a hanging or crashing LuaLaTeX
//! cannot take it down. A document can run Lua with the user's privileges, so
//! a project is only compiled after the user starts the preview for it.
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/rtex_tex.rs"));

/// Paragraphs retypeset since the layout a reader shows: page `n` of the PDF
/// at `path` is drawn over page `n` of the layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveOverlay {
    pub generation: u64,
    pub path: PathBuf,
}

/// Where live builds go: `~/.cache/thinread/live`.
pub fn cache_root() -> Option<PathBuf> {
    dirs::cache_dir().map(|cache| cache.join("thinread/live"))
}

/// The build directory of the project whose main file is `main`.
pub fn build_dir(main: &Path) -> Result<PathBuf> {
    let root = cache_root().context("No cache directory")?;
    let hash = format!("{:x}", Sha256::digest(main.as_os_str().as_encoded_bytes()));
    let stem = main
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(root.join(format!("{stem}-{}", &hash[..16])))
}

/// The PDF of the latest layout, as rtex keeps it in its build directory.
pub fn layout_pdf(build_dir: &Path, main: &Path) -> PathBuf {
    let stem = main.file_stem().unwrap_or_default();
    build_dir.join("bg").join(stem).with_extension("pdf")
}

/// Where each part of the source sits in a live layout, written by the LSP
/// beside the layout PDF: rtex writes no SyncTeX file, so forward and
/// inverse search in a live tab use this.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct SourceMap {
    /// The sources as the layout was built from them (unsaved edits included).
    pub files: std::collections::BTreeMap<PathBuf, String>,
    pub units: Vec<MapUnit>,
}

/// One unit rtex typesets: a paragraph, display, heading or environment.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MapUnit {
    pub file: PathBuf,
    /// 1-based source lines, inclusive.
    pub first_line: u32,
    pub last_line: u32,
    pub rows: Vec<MapRow>,
}

/// A row of a unit, in page points from the page's top-left corner.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct MapRow {
    /// 0-based page.
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The source map of the live layout `pdf`.
pub fn source_map_path(pdf: &Path) -> PathBuf {
    pdf.with_extension("thinread-map.json")
}

/// The source map beside `pdf`, if it is a live layout; parsed maps are
/// kept until the file changes.
pub fn source_map(pdf: &Path) -> Option<std::sync::Arc<SourceMap>> {
    use std::sync::{Arc, Mutex, OnceLock};
    type Cache = Mutex<Option<(PathBuf, std::time::SystemTime, Arc<SourceMap>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let path = source_map_path(pdf);
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    if let Some((cached, time, map)) = cache.as_ref()
        && *cached == path
        && *time == modified
    {
        return Some(map.clone());
    }
    let map: Arc<SourceMap> = Arc::new(serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?);
    *cache = Some((path, modified, map.clone()));
    Some(map)
}

fn is_live_output(path: &Path) -> bool {
    cache_root()
        .and_then(|root| root.canonicalize().ok())
        .is_some_and(|root| path.starts_with(root))
}

/// One library entry per live project instead of one per layout: every pass
/// writes a PDF with new content, which would otherwise get a new id each time.
pub fn stable_document_id(path: &Path) -> Option<String> {
    is_live_output(path).then(|| {
        let mut hash = Sha256::new();
        hash.update(b"thinread-live\0");
        hash.update(path.as_os_str().as_encoded_bytes());
        format!("{:x}", hash.finalize())
    })
}

/// Live layouts are not documents the user opened: keep them out of Recent.
pub fn hide_from_recent(path: &Path) -> bool {
    is_live_output(path)
}

/// Writes rtex's support files to the cache (once per version) and returns
/// the directory for `RTEX_TEXDIR`.
pub fn support_files() -> Result<PathBuf> {
    let mut hash = Sha256::new();
    for (name, bytes) in RTEX_TEX_FILES {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(bytes);
    }
    let digest = format!("{:x}", hash.finalize());
    let directory = dirs::cache_dir()
        .context("No cache directory")?
        .join("thinread/rtex-tex")
        .join(&digest[..16]);
    if directory.join(".complete").is_file() {
        return Ok(directory);
    }
    let staging = directory.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    for (name, bytes) in RTEX_TEX_FILES {
        let path = staging.join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, bytes)?;
    }
    std::fs::write(staging.join(".complete"), "")?;
    match std::fs::rename(&staging, &directory) {
        Ok(()) => {}
        // Another process finished first.
        Err(_) if directory.join(".complete").is_file() => {
            let _ = std::fs::remove_dir_all(&staging);
        }
        Err(error) => return Err(error).context("Cannot install rtex support files"),
    }
    Ok(directory)
}

fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'%' && (index == 0 || bytes[index - 1] != b'\\') {
            return &line[..index];
        }
    }
    line
}

fn has_documentclass(text: &str) -> bool {
    text.lines().any(|line| {
        strip_comment(line)
            .trim_start()
            .starts_with("\\documentclass")
    })
}

/// `% !TEX root = main.tex` (as VimTeX, TeXShop and texlab read it).
fn magic_root(text: &str) -> Option<&str> {
    text.lines().take(20).find_map(|line| {
        let comment = line.trim_start().strip_prefix('%')?.trim_start();
        let comment = comment.strip_prefix('!')?.trim_start();
        let (key, value) = comment.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("tex root")
            .then(|| value.trim())
            .filter(|value| !value.is_empty())
    })
}

/// Whether `main` pulls in `file` (by `\input`, `\include` or `\subfile`).
fn includes(main: &str, file: &Path, main_dir: &Path) -> bool {
    let Ok(relative) = file.strip_prefix(main_dir) else {
        return false;
    };
    let relative = relative.with_extension("");
    let relative = relative.to_string_lossy();
    ["\\input{", "\\include{", "\\subfile{", "\\import{"]
        .iter()
        .any(|command| {
            main.match_indices(command).any(|(index, _)| {
                let rest = &main[index + command.len()..];
                rest.split('}').next().is_some_and(|name| {
                    let name = name.trim().trim_start_matches("./");
                    name.strip_suffix(".tex").unwrap_or(name) == relative
                })
            })
        })
}

/// The main file of the project `file` belongs to: its `% !TEX root`, itself
/// when it has a `\documentclass`, else a file beside it or one folder up that
/// includes it. `text` is the editor's (possibly unsaved) text of `file`.
pub fn main_file(file: &Path, text: &str) -> PathBuf {
    let directory = file.parent().unwrap_or(Path::new("/"));
    if let Some(root) = magic_root(text) {
        let root = directory.join(root);
        return root.canonicalize().unwrap_or(root);
    }
    if has_documentclass(text) {
        return file.to_path_buf();
    }
    for candidate_dir in [Some(directory), directory.parent()].into_iter().flatten() {
        let Ok(entries) = std::fs::read_dir(candidate_dir) else {
            continue;
        };
        let mut candidates = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "tex"))
            .collect::<Vec<_>>();
        candidates.sort();
        for candidate in candidates {
            if let Ok(main) = std::fs::read_to_string(&candidate)
                && has_documentclass(&main)
                && includes(&main, file, candidate_dir)
            {
                return candidate;
            }
        }
    }
    file.to_path_buf()
}

/// Projects whose preview the user started, by main file, so reopening one of
/// their files starts it again: `live-projects.json` beside the library.
pub struct Projects {
    path: Option<PathBuf>,
    mains: Vec<PathBuf>,
}

impl Projects {
    pub fn load(library: &Path) -> Self {
        let path = Some(library.with_file_name("live-projects.json"));
        let mains = path
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { path, mains }
    }
    pub fn contains(&self, main: &Path) -> bool {
        self.mains.iter().any(|known| known == main)
    }
    pub fn set(&mut self, main: &Path, enabled: bool) -> Result<()> {
        self.mains.retain(|known| known != main);
        if enabled {
            self.mains.push(main.to_path_buf());
        }
        let path = self.path.as_ref().context("No data directory")?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let staging = path.with_extension("json.tmp");
        std::fs::write(&staging, serde_json::to_vec_pretty(&self.mains)?)?;
        std::fs::rename(staging, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_main_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("chapters")).unwrap();
        std::fs::write(
            root.join("paper.tex"),
            "% \\documentclass{book}\n\\documentclass{article}\n\\input{chapters/intro}\n",
        )
        .unwrap();
        let intro = root.join("chapters/intro.tex");
        assert_eq!(main_file(&intro, "Hello"), root.join("paper.tex"));
        let paper = root.join("paper.tex");
        assert_eq!(main_file(&paper, "\\documentclass{article}"), paper);
        assert_eq!(
            main_file(&intro, "%! TEX root = ../paper.tex\nHello"),
            root.join("paper.tex")
        );
        let lone = root.join("notes.tex");
        assert_eq!(main_file(&lone, "% \\documentclass{x}\nNo class"), lone);
    }

    #[test]
    fn embeds_the_support_files() {
        assert!(
            RTEX_TEX_FILES
                .iter()
                .any(|(name, _)| *name == "rtex-dl.lua")
        );
        assert!(
            RTEX_TEX_FILES
                .iter()
                .any(|(name, _)| *name == "latex/rtex-capture.sty")
        );
        assert!(
            !RTEX_TEX_FILES
                .iter()
                .any(|(name, _)| name.starts_with("tests"))
        );
    }
}
