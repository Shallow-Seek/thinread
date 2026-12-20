use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    /// The smallest rectangle holding both.
    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub rect: Rect,
}

/// Chinese and Japanese characters (and their punctuation) are written
/// without spaces, so each is a word of its own: selection and search can
/// then start and end at any character.
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x2FDF // radicals
        | 0x3000..=0x30FF // CJK punctuation, hiragana, katakana
        | 0x3100..=0x312F | 0x31A0..=0x31FF // bopomofo
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF // ideographs
        | 0xFE30..=0xFE4F // vertical punctuation forms
        | 0xFF00..=0xFFEF // fullwidth punctuation and forms
        | 0x20000..=0x3134F)
}

/// Whether two neighbouring words are written without a space between them.
pub fn glued(before: &str, after: &str) -> bool {
    before.chars().next_back().is_some_and(is_cjk) || after.chars().next().is_some_and(is_cjk)
}

/// Words as text: spaces between them, except next to CJK characters.
pub fn join_words<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    let mut text = String::new();
    let mut previous: Option<&str> = None;
    for word in words {
        if previous.is_some_and(|previous| !glued(previous, word)) {
            text.push(' ');
        }
        text.push_str(word);
        previous = Some(word);
    }
    text
}

/// The words of one text line: split at spaces, with each CJK character on
/// its own.
fn line_words(chars: impl IntoIterator<Item = (char, Rect)>, words: &mut Vec<Word>) {
    let mut current: Option<Word> = None;
    for (c, rect) in chars {
        let alone = is_cjk(c);
        if (c.is_whitespace() || alone)
            && let Some(word) = current.take()
        {
            words.push(word);
        }
        if c.is_whitespace() {
            continue;
        }
        if alone {
            words.push(Word {
                text: c.to_string(),
                rect,
            });
        } else if let Some(word) = &mut current {
            word.text.push(c);
            word.rect = word.rect.union(&rect);
        } else {
            current = Some(Word {
                text: c.to_string(),
                rect,
            });
        }
    }
    words.extend(current);
}

#[derive(Clone, Debug)]
pub struct Link {
    pub rect: Rect,
    pub target: String,
}

#[derive(Clone, Debug)]
pub struct Outline {
    pub title: String,
    pub page: usize,
    pub depth: usize,
    pub position: Option<[f32; 2]>,
}

/// MuPDF exposes trailing UTF-16 NUL bookmark padding as replacement characters.
/// Strip only the suffix; meaningful Unicode and replacement characters inside
/// a title must retain their position.
pub fn clean_outline_title(title: &str) -> String {
    title
        .trim_end_matches(|c: char| c == '\0' || c == '\u{fffd}' || c.is_whitespace())
        .to_owned()
}

/// Immutable once loaded; cloned document snapshots share the same page index.
#[derive(Clone, Debug)]
pub struct SharedVec<T>(Arc<OnceLock<Vec<T>>>);
impl<T> Default for SharedVec<T> {
    fn default() -> Self {
        Self(Arc::new(OnceLock::new()))
    }
}
impl<T> SharedVec<T> {
    pub fn ready(&self) -> bool {
        self.0.get().is_some()
    }
    fn set(&self, values: Vec<T>) {
        let _ = self.0.set(values);
    }
}
impl<T> From<Vec<T>> for SharedVec<T> {
    fn from(values: Vec<T>) -> Self {
        Self(Arc::new(OnceLock::from(values)))
    }
}
impl<T> FromIterator<T> for SharedVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        values.into_iter().collect::<Vec<_>>().into()
    }
}
impl<T> Deref for SharedVec<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.0.get().map(Vec::as_slice).unwrap_or(&[])
    }
}
impl<'a, T> IntoIterator for &'a SharedVec<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl<T: Clone> SharedVec<T> {
    pub fn push(&mut self, item: T) {
        let slot = Arc::make_mut(&mut self.0);
        if slot.get().is_none() {
            let _ = slot.set(vec![]);
        }
        slot.get_mut().unwrap().push(item);
    }
}

#[derive(Clone, Debug)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub words: SharedVec<Word>,
    pub links: SharedVec<Link>,
}

impl Page {
    fn new(width: f32, height: f32) -> Result<Self> {
        anyhow::ensure!(
            width.is_finite() && height.is_finite() && width > 0. && height > 0.,
            "Invalid page geometry"
        );
        Ok(Self {
            width,
            height,
            words: SharedVec::default(),
            links: SharedVec::default(),
        })
    }

    pub fn word_at(&self, x: f32, y: f32) -> Option<usize> {
        self.words.iter().position(|word| {
            x >= word.rect.x - 1.
                && x <= word.rect.x + word.rect.width + 1.
                && y >= word.rect.y - 1.
                && y <= word.rect.y + word.rect.height + 1.
        })
    }

    pub fn find_regex(&self, pattern: &regex::Regex) -> Vec<(usize, usize)> {
        let mut text = String::new();
        let mut ranges = vec![];
        let mut previous: Option<&str> = None;
        for word in &self.words {
            if previous.is_some_and(|previous| !glued(previous, &word.text)) {
                text.push(' ');
            }
            previous = Some(&word.text);
            let start = text.len();
            text.push_str(&word.text);
            ranges.push(start..text.len());
        }
        pattern
            .find_iter(&text)
            .filter(|matched| !matched.is_empty())
            .map(|matched| {
                let start = ranges.partition_point(|range| range.end <= matched.start());
                let end = ranges.partition_point(|range| range.start < matched.end());
                (start, end)
            })
            .collect()
    }
    pub fn text(&self) -> String {
        join_words(self.words.iter().map(|w| w.text.as_str()))
    }
}

/// A password stays in memory only while an unlocked document/session worker owns it.
struct Password(Vec<u8>);
impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
impl Drop for Password {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}
impl Password {
    fn text(&self) -> &str {
        std::str::from_utf8(&self.0).expect("UTF-8 password")
    }
}
static PASSWORDS: std::sync::LazyLock<
    Mutex<std::collections::BTreeMap<PathBuf, std::sync::Weak<Password>>>,
> = std::sync::LazyLock::new(|| Mutex::new(std::collections::BTreeMap::new()));

#[derive(Debug)]
pub struct PasswordRequired {
    pub rejected: bool,
}
impl std::fmt::Display for PasswordRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.rejected {
            "Incorrect password; try again"
        } else {
            "This document requires a password"
        })
    }
}
impl std::error::Error for PasswordRequired {}

fn authenticate(native: &mut mupdf::Document, password: Option<&Password>) -> Result<()> {
    if native.needs_password()?
        && !native.authenticate(password.map(Password::text).unwrap_or(""))?
    {
        return Err(PasswordRequired {
            rejected: password.is_some(),
        }
        .into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Document {
    pub path: PathBuf,
    pub id: String,
    pub title: String,
    pub pages: Vec<Page>,
    pub outline: Vec<Outline>,
    pub revision: crate::reload::Revision,
    pub author: String,
    /// The DjVu decoder, for DjVu files; every other format goes through MuPDF.
    pub djvu: Option<crate::djvu::Djvu>,
    /// Live LaTeX preview: paragraphs edited since this layout, drawn over
    /// its pages (see `live_overlay`).
    pub live_overlay: Arc<parking_lot::RwLock<Option<crate::live::LiveOverlay>>>,
    indexing: Arc<parking_lot::Mutex<()>>,
    password: Option<Arc<Password>>,
}

/// Old saved tabs can still refer to books that Thinread no longer opens.
pub fn is_epub(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("epub"))
}

fn open_native(path: &Path, password: Option<&Password>) -> Result<mupdf::Document> {
    let mut document = mupdf::Document::open(path)?;
    authenticate(&mut document, password)?;
    Ok(document)
}

type GeometryCache = std::collections::VecDeque<(String, Arc<[(f32, f32)]>)>;
fn geometry_cache() -> &'static parking_lot::Mutex<GeometryCache> {
    static CACHE: std::sync::LazyLock<parking_lot::Mutex<GeometryCache>> =
        std::sync::LazyLock::new(Default::default);
    &CACHE
}
impl Document {
    /// Open a fully indexed PDF. DjVu text layers stay lazy.
    pub fn open(path: &Path) -> Result<Self> {
        let document = Self::open_preview(path)?;
        if document.djvu.is_none() {
            document.ensure_all_text()?;
        }
        Ok(document)
    }

    /// Read page sizes and the first page's text and links.
    pub fn open_preview(path: &Path) -> Result<Self> {
        Self::open_authenticated(path, None)
    }

    pub fn unlock_preview(path: &Path, password: String) -> Result<Self> {
        Self::open_authenticated(path, Some(Arc::new(Password(password.into_bytes()))))
    }

    fn check_revision(&self) -> Result<()> {
        anyhow::ensure!(
            crate::reload::Revision::read(&self.path)? == self.revision,
            "Document changed on disk during loading"
        );
        Ok(())
    }

    pub(crate) fn reopen_native(&self) -> Result<mupdf::Document> {
        anyhow::ensure!(self.djvu.is_none(), "Not available for DjVu documents");
        let native = open_native(&self.path, self.password.as_deref())?;
        // Check after opening so an atomic replacement cannot supply pages
        // for an older document's geometry and text index.
        self.check_revision()?;
        Ok(native)
    }
    pub(crate) fn authenticate_native(&self, native: &mut mupdf::Document) -> Result<()> {
        authenticate(native, self.password.as_deref())
    }
    fn open_authenticated(path: &Path, password: Option<Arc<Password>>) -> Result<Self> {
        let path = path
            .canonicalize()
            .with_context(|| format!("Cannot open {}", path.display()))?;
        anyhow::ensure!(
            !is_epub(&path),
            "Thinread opens PDF and DjVu files, not EPUB books"
        );
        let mut file = std::fs::File::open(&path)?;
        let revision = crate::reload::Revision::from_metadata(&file.metadata()?);
        let cache = dirs::cache_dir().map(|path| path.join("thinread/fingerprints-v1"));
        let id = crate::fingerprint::document_id(&mut file, &path, revision, cache.as_deref())?;
        if crate::djvu::is_djvu(&file) {
            return Self::open_djvu(path, revision, id);
        }
        let password = match password {
            Some(password) => Some(password),
            None => PASSWORDS
                .lock()
                .map_err(|_| anyhow::anyhow!("Document session unavailable"))?
                .get(&path)
                .and_then(std::sync::Weak::upgrade),
        };
        let native = open_native(&path, password.as_deref())
            .with_context(|| format!("Cannot read {}", path.display()))?;
        let title = native
            .metadata(mupdf::MetadataName::Title)
            .ok()
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let author = native
            .metadata(mupdf::MetadataName::Author)
            .unwrap_or_default();
        let total = native.page_count()?;
        anyhow::ensure!(
            total > 0 && total <= 100_000,
            "Document has no pages or exceeds the page limit"
        );
        // Live layouts share a library id across revisions. Only the content
        // hash identifies a particular set of page sizes.
        let total = total as usize;
        let cached = geometry_cache()
            .lock()
            .iter()
            .find(|(key, sizes)| key == &id && sizes.len() == total)
            .map(|(_, sizes)| sizes.clone());
        let mut pages = Vec::with_capacity(total);
        for index in 0..total {
            if index > 0
                && let Some(sizes) = &cached
            {
                let (width, height) = sizes[index];
                pages.push(Page::new(width, height)?);
                continue;
            }
            let page = native.load_page(index as i32)?;
            let bounds = page.bounds()?;
            let content = Page::new(bounds.width(), bounds.height())?;
            if index == 0 {
                Self::extract_loaded(&page, bounds, &content)?;
            }
            pages.push(content);
        }

        fn flatten(
            source: &[mupdf::Outline],
            depth: usize,
            output: &mut Vec<Outline>,
            total: usize,
        ) {
            for entry in source {
                // Group headings may have no destination of their own. Keep their
                // level and use the first navigable child rather than dropping them.
                fn first_destination(
                    entry: &mupdf::Outline,
                    total: usize,
                ) -> Option<mupdf::link::LinkDestination> {
                    entry
                        .dest
                        .filter(|dest| (dest.loc.page_number as usize) < total)
                        .or_else(|| {
                            entry
                                .down
                                .iter()
                                .find_map(|child| first_destination(child, total))
                        })
                }
                if let Some(dest) = first_destination(entry, total) {
                    let page = dest.loc.page_number as usize;
                    if page < total {
                        output.push(Outline {
                            title: clean_outline_title(&entry.title),
                            page,
                            depth,
                            position: match dest.kind {
                                mupdf::DestinationKind::XYZ { left, top, .. } => {
                                    Some([left.unwrap_or(0.), top.unwrap_or(0.)])
                                }
                                _ => None,
                            },
                        });
                    }
                }
                flatten(&entry.down, depth + 1, output, total);
            }
        }
        let mut outline = vec![];
        flatten(&native.outlines()?, 0, &mut outline, pages.len());
        anyhow::ensure!(
            crate::reload::Revision::read(&path)? == revision,
            "Document changed while opening; waiting for a complete write"
        );
        if cached.is_none() {
            let sizes = pages
                .iter()
                .map(|p| (p.width, p.height))
                .collect::<Vec<_>>();
            let mut geometry = geometry_cache().lock();
            geometry.retain(|(key, _)| key != &id);
            geometry.push_front((id.clone(), sizes.into()));
            geometry.truncate(8);
        }
        let id = crate::live::stable_document_id(&path).unwrap_or(id);
        if let Some(password) = &password {
            let mut sessions = PASSWORDS
                .lock()
                .map_err(|_| anyhow::anyhow!("Document session unavailable"))?;
            sessions.retain(|_, value| value.strong_count() > 0);
            sessions.insert(path.clone(), Arc::downgrade(password));
        }
        Ok(Self {
            password,
            path,
            id,
            title,
            pages,
            outline,
            revision,
            author,
            djvu: None,
            indexing: Default::default(),
            live_overlay: Default::default(),
        })
    }
    fn open_djvu(path: PathBuf, revision: crate::reload::Revision, id: String) -> Result<Self> {
        let djvu = crate::djvu::Djvu::open(&path)?;
        let total = djvu.page_count();
        anyhow::ensure!(
            total <= 100_000,
            "Document has no pages or exceeds the page limit"
        );
        let mut pages = Vec::with_capacity(total);
        for index in 0..total {
            let (width, height) = djvu.page_size(index)?;
            pages.push(Page::new(width, height)?);
        }
        // Text layers are decoded lazily, like PDF pages; the first one now.
        Self::extract_djvu(&djvu, 0, &pages[0])?;
        let (title, author) = djvu.metadata();
        let title = title.unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        let outline = djvu.outline();
        anyhow::ensure!(
            crate::reload::Revision::read(&path)? == revision,
            "Document changed while opening; waiting for a complete write"
        );
        Ok(Self {
            password: None,
            path,
            id,
            title,
            pages,
            outline,
            revision,
            author,
            djvu: Some(djvu),
            indexing: Default::default(),
            live_overlay: Default::default(),
        })
    }
    fn extract_djvu(djvu: &crate::djvu::Djvu, index: usize, output: &Page) -> Result<()> {
        if output.words.ready() && output.links.ready() {
            return Ok(());
        }
        let words = djvu.words(index)?;
        output.links.set(vec![]);
        output.words.set(words);
        Ok(())
    }
    pub fn text_ready(&self, page: usize) -> bool {
        self.pages
            .get(page)
            .is_some_and(|page| page.words.ready() && page.links.ready())
    }
    pub fn indexed_pages(&self) -> usize {
        self.pages.iter().filter(|page| page.words.ready()).count()
    }
    pub fn ensure_page_text(&self, page: usize) -> Result<()> {
        if self.text_ready(page) {
            return Ok(());
        }
        let output = self.pages.get(page).context("Page out of range")?;
        if let Some(djvu) = &self.djvu {
            return Self::extract_djvu(djvu, page, output);
        }
        Self::extract_page(&self.reopen_native()?, page, output)
    }
    pub fn ensure_all_text(&self) -> Result<()> {
        self.ensure_all_text_until(&std::sync::atomic::AtomicBool::new(false))
    }
    pub fn ensure_all_text_until(&self, cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
        self.ensure_pages_text(0..self.pages.len(), cancel)
    }
    pub fn ensure_pages_text(
        &self,
        range: std::ops::Range<usize>,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        anyhow::ensure!(range.end <= self.pages.len(), "Page out of range");
        let done = || {
            cancel.load(std::sync::atomic::Ordering::Relaxed)
                || range.clone().all(|i| self.text_ready(i))
        };
        if done() {
            return Ok(());
        }
        // Small selections may run ahead of a full-document indexer.
        let _indexing = if range.len() == self.pages.len() {
            Some(loop {
                if let Some(lock) = self
                    .indexing
                    .try_lock_for(std::time::Duration::from_millis(15))
                {
                    break lock;
                }
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(());
                }
            })
        } else {
            None
        };
        if done() {
            return Ok(());
        }
        if let Some(djvu) = &self.djvu {
            for index in range {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                Self::extract_djvu(djvu, index, &self.pages[index])?;
            }
            return Ok(());
        }
        let native = self.reopen_native()?;
        for index in range {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(());
            }
            if !self.text_ready(index) {
                Self::extract_page(&native, index, &self.pages[index])?;
            }
        }
        self.check_revision()
    }
    pub(crate) fn extract_page(
        native: &mupdf::Document,
        index: usize,
        output: &Page,
    ) -> Result<()> {
        let page = native.load_page(index as i32)?;
        Self::extract_loaded(&page, page.bounds()?, output)
    }
    /// A page's words, positioned from the page's top-left corner. MuPDF's own
    /// words split only at spaces, which makes a whole line of Chinese one
    /// word, so they are built from characters instead.
    pub(crate) fn page_words(page: &mupdf::Page, bounds: mupdf::Rect) -> Result<Vec<Word>> {
        let mut words = Vec::new();
        for line in Self::text_lines(page, bounds)? {
            line_words(line, &mut words);
        }
        Ok(words)
    }
    /// A page's text lines as characters with their boxes, positioned from
    /// the page's top-left corner, in MuPDF's reading order.
    fn text_lines(page: &mupdf::Page, bounds: mupdf::Rect) -> Result<Vec<Vec<(char, Rect)>>> {
        let text = page.to_text_page(mupdf::TextPageFlags::empty())?;
        let mut lines = Vec::new();
        for block in text.blocks() {
            if block.r#type() != mupdf::text_page::TextBlockType::Text {
                continue;
            }
            for line in block.lines() {
                lines.push(
                    line.chars()
                        .filter_map(|ch| {
                            let r = mupdf::Rect::from(ch.quad());
                            Some((
                                ch.char()?,
                                Rect {
                                    x: r.x0 - bounds.x0,
                                    y: r.y0 - bounds.y0,
                                    width: r.x1 - r.x0,
                                    height: r.y1 - r.y0,
                                },
                            ))
                        })
                        .collect(),
                );
            }
        }
        Ok(lines)
    }
    /// The characters of 0-based `page` with their boxes, spaces left out, in
    /// reading order. Read from the file on each call: forward search into a
    /// formula needs single glyphs, which the word index does not keep.
    pub fn page_chars(&self, page: usize) -> Result<Vec<(char, Rect)>> {
        let native = self.reopen_native()?;
        let page = native.load_page(page as i32)?;
        let bounds = page.bounds()?;
        Ok(Self::text_lines(&page, bounds)?
            .into_iter()
            .flatten()
            .filter(|(c, _)| !c.is_whitespace())
            .collect())
    }
    fn extract_loaded(page: &mupdf::Page, bounds: mupdf::Rect, output: &Page) -> Result<()> {
        let rect = |r: mupdf::Rect| Rect {
            x: r.x0 - bounds.x0,
            y: r.y0 - bounds.y0,
            width: r.x1 - r.x0,
            height: r.y1 - r.y0,
        };
        let words = Self::page_words(page, bounds)?;
        let links = page
            .links()?
            .map(|link| {
                let target = link
                    .dest
                    .map(|dest| {
                        if let mupdf::DestinationKind::XYZ { left, top, .. } = dest.kind {
                            format!(
                                "#{}@{},{}",
                                dest.loc.page_number + 1,
                                left.unwrap_or(0.),
                                top.unwrap_or(0.)
                            )
                        } else {
                            format!("#{}", dest.loc.page_number + 1)
                        }
                    })
                    .unwrap_or(link.uri);
                Link {
                    rect: rect(link.bounds),
                    target,
                }
            })
            .collect();
        output.links.set(links);
        output.words.set(words);
        Ok(())
    }

    pub fn render(&self, page: usize, width: u32, directory: &Path, dark: bool) -> Result<PathBuf> {
        anyhow::ensure!(page < self.pages.len(), "Page out of range");
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!("{}-{page}-{width}-{dark}.png", self.id));
        if !path.exists() {
            let renderer = crate::raster::Rasterizer::new();
            let rendered = renderer.render(std::sync::Arc::new(self.clone()), page, width, dark)?;
            let mut bytes = rendered.as_bytes(0).context("Empty raster")?.to_vec();
            for pixel in bytes.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let size = rendered.size(0);
            image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bytes)
                .context("Invalid raster")?
                .save(&path)?;
            prune_cache(directory, &path);
        }
        Ok(path)
    }

    /// Resolve common figure, table, section, equation and bibliography references.
    pub fn smart_target(&self, page: usize, index: usize) -> Option<(usize, usize)> {
        let words = &self.pages.get(page)?.words;
        let word = &words.get(index)?.text;
        let reference = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        let label = reference.to_lowercase();
        let labels = [
            "figure", "fig.", "fig", "table", "section", "sec.", "equation", "eq.",
        ];
        let (kind, number) = if labels.contains(&label.as_str()) {
            (
                Some(label),
                words
                    .get(index + 1)?
                    .text
                    .trim_matches(|c: char| !c.is_alphanumeric() && c != '.')
                    .trim_end_matches('.')
                    .to_string(),
            )
        } else if index > 0 && labels.contains(&words[index - 1].text.to_lowercase().as_str()) {
            (
                Some(words[index - 1].text.to_lowercase()),
                reference.trim_end_matches('.').to_string(),
            )
        } else if word.starts_with('[') || word.starts_with('(') {
            (
                None,
                word.trim_matches(|c: char| !c.is_ascii_digit()).to_string(),
            )
        } else {
            return None;
        };
        if number.is_empty() {
            return None;
        }
        let bracket = format!("[{number}]");
        let paren = format!("({number})");
        let mut best = None;
        for (p, content) in self.pages.iter().enumerate() {
            for (i, word) in content.words.iter().enumerate() {
                if p == page && i.abs_diff(index) < 3 {
                    continue;
                }
                let matches = if let Some(kind) = &kind {
                    let prefix = kind.trim_end_matches('.');
                    word.text
                        .get(..prefix.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
                        && content.words.get(i + 1).is_some_and(|w| {
                            w.text
                                .trim_matches(|c: char| !c.is_alphanumeric() && c != '.')
                                .trim_end_matches('.')
                                == number
                        })
                } else {
                    word.text == bracket || word.text == paren
                };
                if matches {
                    let line_start =
                        i == 0 || (content.words[i - 1].rect.y - word.rect.y).abs() > 3.;
                    let rank = (!line_start, p.abs_diff(page), p, i);
                    if best.is_none_or(|old| rank < old) {
                        best = Some(rank);
                    }
                }
            }
        }
        best.map(|(_, _, p, i)| (p, i))
    }
}

fn prune_cache(directory: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.extension()? != "png" {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            Some((metadata.modified().ok()?, metadata.len(), path))
        })
        .collect();
    let mut bytes: u64 = files.iter().map(|(_, length, _)| length).sum();
    files.sort_unstable();
    for (modified, length, path) in files {
        if bytes <= 256 * 1024 * 1024 {
            break;
        }
        if path != current
            && modified.elapsed().is_ok_and(|age| age.as_secs() > 5)
            && std::fs::remove_file(path).is_ok()
        {
            bytes = bytes.saturating_sub(length);
        }
    }
}

pub fn parse_metadata(xml: &str, pages: &mut [Page]) -> Result<Vec<Outline>> {
    let tree = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )?;
    let mut outline = vec![];
    for node in tree.descendants().filter(|n| n.has_tag_name("item")) {
        if let Some(page) = node
            .attribute("page")
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|p| p.checked_sub(1))
            .filter(|p| *p < pages.len())
        {
            outline.push(Outline {
                title: node
                    .children()
                    .filter_map(|child| child.text())
                    .collect::<String>()
                    .trim()
                    .to_string(),
                page,
                position: None,
                depth: node
                    .ancestors()
                    .filter(|n| n.has_tag_name("item"))
                    .count()
                    .saturating_sub(1),
            });
        }
    }
    for node in tree.descendants().filter(|n| n.has_tag_name("page")) {
        let Some(page) = node
            .attribute("number")
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|p| p.checked_sub(1))
            .and_then(|p| pages.get_mut(p))
        else {
            continue;
        };
        for text in node.children().filter(|n| n.has_tag_name("text")) {
            for anchor in text.descendants().filter(|n| n.has_tag_name("a")) {
                if let Some(target) = anchor.attribute("href") {
                    let number = |key| {
                        text.attribute(key)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0.)
                    };
                    page.links.push(Link {
                        target: target.to_string(),
                        rect: Rect {
                            x: number("left"),
                            y: number("top"),
                            width: number("width"),
                            height: number("height"),
                        },
                    });
                }
            }
        }
    }
    Ok(outline)
}

pub fn parse_bbox(xml: &str) -> Result<Vec<Page>> {
    let tree = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )?;
    let number = |node: roxmltree::Node<'_, '_>, name| -> Result<f32> {
        node.attribute(name)
            .with_context(|| format!("Missing {name}"))?
            .parse()
            .context("Invalid PDF coordinate")
    };
    tree.descendants()
        .filter(|n| n.has_tag_name("page"))
        .map(|node| {
            let width = number(node, "width")?;
            let height = number(node, "height")?;
            anyhow::ensure!(width > 0. && height > 0., "Invalid page size");
            let words = node
                .descendants()
                .filter(|n| n.has_tag_name("word"))
                .map(|word| {
                    let x = number(word, "xMin")?;
                    let y = number(word, "yMin")?;
                    Ok(Word {
                        text: word.text().unwrap_or_default().into(),
                        rect: Rect {
                            x,
                            y,
                            width: number(word, "xMax")? - x,
                            height: number(word, "yMax")? - y,
                        },
                    })
                })
                .collect::<Result<_>>()?;
            Ok(Page {
                width,
                height,
                words,
                links: vec![].into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Vec<Word> {
        // One unit of width per character, so rects show which characters a word holds.
        let mut words = vec![];
        line_words(
            text.chars().enumerate().map(|(i, c)| {
                (
                    c,
                    Rect {
                        x: i as f32,
                        y: 0.,
                        width: 1.,
                        height: 1.,
                    },
                )
            }),
            &mut words,
        );
        words
    }

    #[test]
    fn chinese_splits_into_characters_and_latin_into_words() {
        let words = line("始于19世纪“师夷” and more");
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "始", "于", "19", "世", "纪", "“", "师", "夷", "”", "and", "more"
            ]
        );
        let nineteen = &words[2].rect;
        assert_eq!((nineteen.x, nineteen.width), (2., 2.));
    }

    #[test]
    fn joined_text_has_no_spaces_inside_chinese() {
        let words = line("始于19世纪“师夷” and more");
        assert_eq!(
            join_words(words.iter().map(|w| w.text.as_str())),
            "始于19世纪“师夷” and more"
        );
        assert_eq!(join_words(["hello", "world"]), "hello world");
    }

    #[test]
    fn search_finds_part_of_a_chinese_line() {
        let page = Page {
            width: 100.,
            height: 100.,
            words: line("在历史的风陵渡口").into(),
            links: vec![].into(),
        };
        let pattern = regex::Regex::new("历史").unwrap();
        assert_eq!(page.find_regex(&pattern), vec![(1, 3)]);
    }
}
