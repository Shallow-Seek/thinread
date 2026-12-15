//! Persistent, statically linked MuPDF workers drawing pages in parallel. Native objects
//! stay on their creating thread; only immutable BGRA images cross into GPUI. No
//! subprocess, PNG, or disk round trip.
use crate::{
    document::{Document, Page},
    document_theme::DocumentTheme,
    live::LiveOverlay,
};
use anyhow::{Context, Result};
use gpui::RenderImage;
use parking_lot::{Condvar, Mutex as FastMutex};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering},
        mpsc,
    },
};

// Leave room below the 64 MP limit for rounding when MuPDF scales the bounds.
fn max_sample_width(page: &Page) -> u32 {
    (63_000_000. * page.width as f64 / page.height as f64)
        .sqrt()
        .min(8192.) as u32
}

/// Fit the backing image within the raster and texture limits without
/// changing the logical zoom or the placement of words and annotations.
pub fn display_width(page: &Page, requested: f32) -> u32 {
    let height_limit = (16_384. * page.width as f64 / page.height as f64) as u32;
    (requested.round() as u32)
        .max(64)
        .min(max_sample_width(page))
        .min(height_limit)
        .max(1)
}

/// Reserve space for one adjacent page after accounting for the pages on
/// screen. At high zoom a single page can use the entire cache.
pub fn reserve_prefetch(remaining: &mut usize, page: &Page, width: u32) -> bool {
    let height = (width as f64 * page.height as f64 / page.width as f64).ceil() as usize;
    let bytes = height.saturating_mul(width as usize * 4);
    if bytes > *remaining {
        return false;
    }
    *remaining -= bytes;
    true
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    document: String,
    page: usize,
    width: u32,
    dark: bool,
    contrast: u8,
    quality: u16,
    sharpness: u8,
    theme: Option<DocumentTheme>,
    /// Snapshot the overlay with the request. It may change while queued.
    overlay: Option<LiveOverlay>,
    /// The file revision: live LaTeX layouts keep their id from one pass to
    /// the next. Images of other revisions still serve as placeholders.
    revision: crate::reload::Revision,
}

/// Which open native document can render `document`: its id and revision.
fn native_key(document: &Document) -> String {
    format!("{}@{:?}", document.id, document.revision)
}
/// See [`Rasterizer::look`].
#[derive(Clone, PartialEq, Eq)]
pub struct Look(Key);
struct Entry {
    key: Key,
    image: Arc<RenderImage>,
    bytes: usize,
}
struct Cache {
    entries: VecDeque<Entry>,
    bytes: usize,
    budget: usize,
}
impl Cache {
    fn with_budget(budget: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            budget,
        }
    }
    fn get(&mut self, key: &Key) -> Option<Arc<RenderImage>> {
        let index = self.entries.iter().position(|entry| &entry.key == key)?;
        let entry = self.entries.remove(index)?;
        let image = entry.image.clone();
        self.entries.push_front(entry);
        Some(image)
    }
    fn get_nearest(&self, key: &Key) -> Option<(u32, Arc<RenderImage>)> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.key.document == key.document
                    && entry.key.page == key.page
                    && entry.key.dark == key.dark
                    && entry.key.contrast == key.contrast
                    && entry.key.quality == key.quality
                    && entry.key.sharpness == key.sharpness
                    && entry.key.theme == key.theme
            })
            .min_by_key(|entry| entry.key.width.abs_diff(key.width))
            .map(|entry| (entry.key.width, entry.image.clone()))
    }
    fn insert(&mut self, key: Key, image: Arc<RenderImage>) {
        if self.entries.iter().any(|entry| entry.key == key) {
            return;
        }
        let bytes = image.as_bytes(0).map_or(0, <[u8]>::len);
        self.bytes += bytes;
        self.entries.push_front(Entry { key, image, bytes });
        // Reserve headroom for the native store and atlas copies. Keep one
        // oversized current page so it does not trigger a render loop.
        while self.bytes > self.budget && self.entries.len() > 1 {
            if let Some(entry) = self.entries.pop_back() {
                self.bytes -= entry.bytes;
            }
        }
    }
}
struct Reply {
    sender: mpsc::Sender<Result<Arc<RenderImage>>>,
    owner: std::sync::Weak<()>,
}
struct Work {
    document: Arc<Document>,
    key: Key,
    replies: Vec<Reply>,
    /// Sidebar thumbnails: rendered after visible pages, kept in their own
    /// small cache so they never evict the pages being read.
    thumbnail: bool,
}

/// Measuring where ink sits on some pages, for the margin-cropping fit.
struct SpanWork {
    document: Arc<Document>,
    pages: Vec<usize>,
    sender: mpsc::Sender<Result<Vec<Option<[f32; 2]>>>>,
    owner: std::sync::Weak<()>,
}
enum Job {
    Page(Work),
    Spans(SpanWork),
}

#[derive(Default)]
struct Queue {
    foreground: VecDeque<Work>,
    spans: VecDeque<SpanWork>,
    thumbnails: VecDeque<Work>,
    prefetch: VecDeque<Work>,
    stop: bool,
    /// Documents closed since each worker last looked, by worker.
    released: Vec<std::collections::HashSet<String>>,
    /// Pages being drawn now.
    running: Vec<Key>,
    /// Workers busy with thumbnails or prefetching.
    background: usize,
}

/// How many threads draw pages. MuPDF's internal locks limit how much
/// threads help: measured on text and scanned PDFs, two drew a screen of
/// pages faster than one, and four slower than two. Each also holds its own
/// open document.
const WORKERS: usize = 2;

impl Queue {
    /// The next job for a worker, and whether it is background work. A page
    /// another worker is drawing waits for that image instead of drawing it
    /// twice, and background work never takes the last free worker, so a page
    /// the reader asks for starts at once. Only the first worker draws
    /// reflowable books: opening one lays out the whole book, which is slower
    /// than drawing its few text pages, so more workers would only repeat it.
    fn next(&mut self, worker: usize, workers: usize) -> Option<(Job, bool)> {
        let wanted = |work: &Work| work.replies.iter().any(|r| r.owner.strong_count() > 0);
        let mine = |document: &Document| worker == 0 || !document.reflowable;
        self.foreground.retain(wanted);
        if let Some(index) = self
            .foreground
            .iter()
            .position(|work| mine(&work.document) && !self.running.contains(&work.key))
        {
            let work = self.foreground.remove(index)?;
            self.running.push(work.key.clone());
            return Some((Job::Page(work), false));
        }
        self.spans.retain(|job| job.owner.strong_count() > 0);
        if let Some(index) = self.spans.iter().position(|job| mine(&job.document)) {
            return Some((Job::Spans(self.spans.remove(index)?), false));
        }
        if self.background + 1 >= workers {
            return None;
        }
        self.thumbnails.retain(wanted);
        let free = |work: &Work| mine(&work.document) && !self.running.contains(&work.key);
        let work = if let Some(index) = self.thumbnails.iter().position(free) {
            self.thumbnails.remove(index)?
        } else {
            let index = self.prefetch.iter().position(free)?;
            self.prefetch.remove(index)?
        };
        self.running.push(work.key.clone());
        self.background += 1;
        Some((Job::Page(work), true))
    }
}

/// One page-drawing thread. MuPDF objects stay on the thread that made them.
struct Worker {
    queue: Arc<(FastMutex<Queue>, Condvar)>,
    cache: Arc<FastMutex<Cache>>,
    thumbnails: Arc<FastMutex<Cache>>,
    stop: Arc<AtomicBool>,
    index: usize,
    count: usize,
}
impl Worker {
    fn run(self) {
        let mut active: Option<(String, NativeDocument)> = None;
        let mut resizer = fast_image_resize::Resizer::new();
        let (lock, condvar) = &*self.queue;
        // Whether memory may have been freed since the last trim.
        let mut untrimmed = false;
        loop {
            let (job, background) = {
                let mut state = lock.lock();
                loop {
                    if state.stop || self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    let released = std::mem::take(&mut state.released[self.index]);
                    untrimmed |= !released.is_empty();
                    if active.as_ref().is_some_and(|(key, _)| {
                        released.iter().any(|id| key.starts_with(&format!("{id}@")))
                    }) {
                        active = None;
                        resizer.reset_internal_buffers();
                    }
                    if let Some(job) = state.next(self.index, self.count) {
                        break job;
                    }
                    if !untrimmed {
                        condvar.wait(&mut state);
                    } else if condvar
                        .wait_for(&mut state, std::time::Duration::from_secs(1))
                        .timed_out()
                    {
                        // Idle for a second: decoded scans and closed
                        // documents left free memory in malloc's arenas.
                        untrimmed = false;
                        parking_lot::MutexGuard::unlocked(&mut state, crate::memory::trim);
                    }
                }
            };
            untrimmed = true;
            let running = match job {
                Job::Spans(job) => {
                    self.spans(&mut active, job);
                    None
                }
                Job::Page(work) => {
                    let key = work.key.clone();
                    self.page(&mut active, &mut resizer, work);
                    Some(key)
                }
            };
            {
                let mut state = lock.lock();
                if background {
                    state.background -= 1;
                }
                if let Some(key) = running {
                    state.running.retain(|other| *other != key);
                }
            }
            // Wake workers waiting for this page or for a free slot.
            condvar.notify_all();
        }
    }

    fn spans(&self, active: &mut Option<(String, NativeDocument)>, job: SpanWork) {
        let result = (|| {
            let key = native_key(&job.document);
            if active.as_ref().is_none_or(|(active, _)| *active != key) {
                *active = Some((key, NativeDocument::open(&job.document)?));
            }
            let native = &mut active.as_mut().unwrap().1;
            // Plain colours: dark mode is applied after drawing, and
            // a document theme would only blur paper and ink.
            Ok(job
                .pages
                .iter()
                .map(|&page| {
                    native
                        .render(page, crate::margins::SAMPLE_WIDTH, None, None)
                        .ok()
                        .and_then(|image| crate::margins::ink_span(&image))
                })
                .collect())
        })();
        let _ = job.sender.send(result);
    }

    fn page(
        &self,
        active: &mut Option<(String, NativeDocument)>,
        resizer: &mut fast_image_resize::Resizer,
        work: Work,
    ) {
        let target = if work.thumbnail {
            &self.thumbnails
        } else {
            &self.cache
        };
        let result = (|| {
            if let Some(image) = target.lock().get(&work.key) {
                return Ok(image);
            }
            let key = native_key(&work.document);
            if active.as_ref().is_none_or(|(active, _)| *active != key) {
                *active = Some((key, NativeDocument::open(&work.document)?));
            }
            let page = work
                .document
                .pages
                .get(work.key.page)
                .context("Page out of range")?;
            let final_height =
                (work.key.width as f64 * page.height as f64 / page.width as f64).ceil() as u32;
            anyhow::ensure!(
                (1..=8192).contains(&work.key.width)
                    && (1..=16_384).contains(&final_height)
                    && final_height as u64 * work.key.width as u64 <= 64_000_000,
                "Page raster exceeds memory limit"
            );
            let max_width = max_sample_width(page);
            let sample_width = ((work.key.width as f32 * work.key.quality as f32 / 100.).ceil()
                as u32)
                .min(max_width)
                .max(1);
            let source = active.as_mut().unwrap().1.render(
                work.key.page,
                sample_width,
                work.key.theme,
                work.key.overlay.as_ref(),
            )?;
            // The worker already has the unlocked, laid-out document open.
            if !work.thumbnail
                && !work.replies.is_empty()
                && !work.document.text_ready(work.key.page)
            {
                active
                    .as_ref()
                    .unwrap()
                    .1
                    .extract_text(&work.document, work.key.page, page);
            }
            let mut pixels = if source.width() == work.key.width
                && (work.key.quality == 100 || source.height() == final_height)
            {
                source
            } else {
                use fast_image_resize::{
                    FilterType, PixelType, ResizeAlg, ResizeOptions, images::Image,
                };
                let input = Image::from_vec_u8(
                    source.width(),
                    source.height(),
                    source.into_raw(),
                    PixelType::U8x4,
                )?;
                let mut output = Image::new(work.key.width, final_height, PixelType::U8x4);
                // Pages are painted onto opaque white; alpha multiplication is unnecessary.
                let options = ResizeOptions::new()
                    .resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3))
                    .use_alpha(false);
                resizer.resize(&input, &mut output, &options)?;
                image::RgbaImage::from_raw(work.key.width, final_height, output.into_vec())
                    .context("Invalid resized page")?
            };
            sharpen(&mut pixels, work.key.sharpness);
            if work.key.theme.is_none() && work.key.dark {
                darken(pixels.as_mut(), work.key.contrast);
            }
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
            target.lock().insert(work.key, image.clone());
            Ok(image)
        })();
        if resizer.size_of_internal_buffers() > 32 * 1024 * 1024 {
            resizer.reset_internal_buffers();
        }
        for reply in work.replies {
            let _ = reply.sender.send(
                result
                    .as_ref()
                    .cloned()
                    .map_err(|e| anyhow::anyhow!("{e:#}")),
            );
        }
    }
}

pub struct Rasterizer {
    stop: Arc<AtomicBool>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    contrast: AtomicU8,
    quality: AtomicU16,
    sharpness: AtomicU8,
    theme: Mutex<Option<DocumentTheme>>,
    queue: Arc<(FastMutex<Queue>, Condvar)>,
    cache: Arc<FastMutex<Cache>>,
    thumbnail_cache: Arc<FastMutex<Cache>>,
}
impl Default for Rasterizer {
    fn default() -> Self {
        Self::new()
    }
}
impl Rasterizer {
    pub const CACHE_BYTES: usize = 128 * 1024 * 1024;

    pub fn new() -> Self {
        let queue = Arc::new((FastMutex::new(Queue::default()), Condvar::new()));
        let cache = Arc::new(FastMutex::new(Cache::with_budget(Self::CACHE_BYTES)));
        let thumbnail_cache = Arc::new(FastMutex::new(Cache::with_budget(32 * 1024 * 1024)));
        let stop = Arc::new(AtomicBool::new(false));
        let count = WORKERS;
        queue.0.lock().released = vec![Default::default(); count];
        let workers = (0..count)
            .map(|index| {
                let worker = Worker {
                    queue: queue.clone(),
                    cache: cache.clone(),
                    thumbnails: thumbnail_cache.clone(),
                    stop: stop.clone(),
                    index,
                    count,
                };
                std::thread::Builder::new()
                    .name(format!("pdf-raster-{index}"))
                    .spawn(move || worker.run())
                    .expect("Cannot start PDF renderer")
            })
            .collect();
        Self {
            stop,
            workers: Mutex::new(workers),
            contrast: AtomicU8::new(255),
            quality: AtomicU16::new(100),
            sharpness: AtomicU8::new(0),
            theme: Mutex::new(None),
            queue,
            cache,
            thumbnail_cache,
        }
    }
    pub fn release_document(&self, id: &str) {
        let (lock, cv) = &*self.queue;
        {
            let mut queue = lock.lock();
            queue.prefetch.retain(|work| work.key.document != id);
            queue.thumbnails.retain(|work| work.key.document != id);
            for released in &mut queue.released {
                released.insert(id.into());
            }
        }
        for cache in [&self.cache, &self.thumbnail_cache] {
            let mut cache = cache.lock();
            cache.entries.retain(|e| e.key.document != id);
            cache.bytes = cache.entries.iter().map(|e| e.bytes).sum();
        }
        cv.notify_all();
    }
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        {
            let (lock, condvar) = &*self.queue;
            let mut state = lock.lock();
            state.stop = true;
            state.foreground.clear();
            state.spans.clear();
            state.thumbnails.clear();
            state.prefetch.clear();
            condvar.notify_all();
        }
        // Native page rendering cannot be interrupted mid-call. Each worker owns
        // its documents and shares the caches and stop flag, so let it finish the
        // current call without blocking the UI on tab close or application quit.
        // Dropping the handles detaches them; the stop flag prevents the next
        // queued render.
        self.workers.lock().unwrap().clear();
    }
    pub fn set_theme(&self, palette: Option<(u32, u32)>) {
        self.set_palette(palette.map(|(bg, fg)| DocumentTheme::new(bg, fg, fg)));
    }
    pub fn set_palette(&self, palette: Option<DocumentTheme>) {
        *self.theme.lock().unwrap() = palette;
    }
    fn theme(&self) -> Option<DocumentTheme> {
        *self.theme.lock().unwrap()
    }
    pub fn set_sharpness(&self, amount: f32) {
        self.sharpness.store(
            (amount.clamp(0., 1.) * 100.).round() as u8,
            Ordering::Relaxed,
        );
    }
    pub fn set_quality(&self, quality: f32) {
        self.quality.store(
            (quality.clamp(1., 2.5) * 100.).round() as u16,
            Ordering::Relaxed,
        );
    }
    pub fn set_contrast(&self, contrast: f32) {
        self.contrast.store(
            (contrast.clamp(0.1, 1.) * 255.).round() as u8,
            Ordering::Relaxed,
        );
    }
    /// How pages of `document` currently look, apart from page and size: when
    /// this changes, images rendered earlier are out of date.
    pub fn look(&self, document: &Document, dark: bool) -> Look {
        Look(self.make_key(document, 0, 0, dark))
    }
    fn make_key(&self, document: &Document, page: usize, width: u32, dark: bool) -> Key {
        Key {
            document: document.id.clone(),
            page,
            width,
            dark,
            quality: self.quality.load(Ordering::Relaxed),
            sharpness: self.sharpness.load(Ordering::Relaxed),
            theme: self.theme(),
            revision: document.revision,
            overlay: document.live_overlay.read().clone(),
            contrast: if dark {
                self.contrast.load(Ordering::Relaxed)
            } else {
                255
            },
        }
    }
    pub fn cached(
        &self,
        document: &Document,
        page: usize,
        width: u32,
        dark: bool,
    ) -> Option<Arc<RenderImage>> {
        let key = self.make_key(document, page, width, dark);
        self.cache.lock().get(&key)
    }
    pub fn cached_nearest(
        &self,
        document: &Document,
        page: usize,
        width: u32,
        dark: bool,
    ) -> Option<(u32, Arc<RenderImage>)> {
        let key = self.make_key(document, page, width, dark);
        self.cache.lock().get_nearest(&key)
    }
    pub fn render(
        &self,
        document: Arc<Document>,
        page: usize,
        width: u32,
        dark: bool,
    ) -> Result<Arc<RenderImage>> {
        let owner = Arc::new(());
        self.render_while(document, page, width, dark, Arc::downgrade(&owner))
    }
    /// The caller keeps the owner alive only while this page is still wanted.
    pub fn render_while(
        &self,
        document: Arc<Document>,
        page: usize,
        width: u32,
        dark: bool,
        owner: std::sync::Weak<()>,
    ) -> Result<Arc<RenderImage>> {
        anyhow::ensure!(!self.stop.load(Ordering::Acquire), "PDF renderer is closed");
        let key = self.make_key(&document, page, width, dark);
        if let Some(image) = self.cache.lock().get(&key) {
            return Ok(image);
        }
        let (reply, result) = mpsc::channel();
        {
            let (lock, condvar) = &*self.queue;
            let mut state = lock.lock();
            anyhow::ensure!(!state.stop, "PDF worker stopped");
            let reply = Reply {
                sender: reply,
                owner,
            };
            state
                .foreground
                .retain(|work| work.replies.iter().any(|r| r.owner.strong_count() > 0));
            if let Some(work) = state.foreground.iter_mut().find(|w| w.key == key) {
                work.replies.push(reply);
            } else {
                state.prefetch.retain(|w| w.key != key);
                state.foreground.push_back(Work {
                    document,
                    key,
                    replies: vec![reply],
                    thumbnail: false,
                });
            }
            condvar.notify_all();
        }
        result.recv().context("PDF worker stopped")?
    }
    pub fn cached_thumbnail(
        &self,
        document: &Document,
        page: usize,
        width: u32,
        dark: bool,
    ) -> Option<Arc<RenderImage>> {
        let key = self.make_key(document, page, width, dark);
        self.thumbnail_cache.lock().get(&key)
    }
    /// A sidebar thumbnail, rendered after the pages on screen. The caller
    /// keeps the owner alive only while the thumbnail is still wanted.
    pub fn thumbnail_while(
        &self,
        document: Arc<Document>,
        page: usize,
        width: u32,
        dark: bool,
        owner: std::sync::Weak<()>,
    ) -> Result<Arc<RenderImage>> {
        anyhow::ensure!(!self.stop.load(Ordering::Acquire), "PDF renderer is closed");
        let key = self.make_key(&document, page, width, dark);
        if let Some(image) = self.thumbnail_cache.lock().get(&key) {
            return Ok(image);
        }
        let (reply, result) = mpsc::channel();
        {
            let (lock, condvar) = &*self.queue;
            let mut state = lock.lock();
            anyhow::ensure!(!state.stop, "PDF worker stopped");
            let reply = Reply {
                sender: reply,
                owner,
            };
            state
                .thumbnails
                .retain(|work| work.replies.iter().any(|r| r.owner.strong_count() > 0));
            if let Some(work) = state.thumbnails.iter_mut().find(|w| w.key == key) {
                work.replies.push(reply);
            } else {
                state.thumbnails.push_back(Work {
                    document,
                    key,
                    replies: vec![reply],
                    thumbnail: true,
                });
            }
            condvar.notify_all();
        }
        result.recv().context("PDF worker stopped")?
    }
    /// Where ink sits across each of `pages`, as shares of the page width;
    /// `None` for a blank page. Drawn small and plain, after the pages on
    /// screen. Blocks; the caller keeps `owner` alive while it wants the answer.
    pub fn ink_spans(
        &self,
        document: Arc<Document>,
        pages: Vec<usize>,
        owner: std::sync::Weak<()>,
    ) -> Result<Vec<Option<[f32; 2]>>> {
        anyhow::ensure!(!self.stop.load(Ordering::Acquire), "PDF renderer is closed");
        let (sender, result) = mpsc::channel();
        {
            let (lock, condvar) = &*self.queue;
            let mut state = lock.lock();
            anyhow::ensure!(!state.stop, "PDF worker stopped");
            state.spans.retain(|job| job.owner.strong_count() > 0);
            state.spans.push_back(SpanWork {
                document,
                pages,
                sender,
                owner,
            });
            condvar.notify_all();
        }
        result.recv().context("PDF worker stopped")?
    }
    pub fn prefetch(&self, document: Arc<Document>, page: usize, width: u32, dark: bool) {
        if self.stop.load(Ordering::Acquire) || page >= document.pages.len() {
            return;
        }
        let key = self.make_key(&document, page, width, dark);
        if self.cache.lock().get(&key).is_some() {
            return;
        }
        let (lock, condvar) = &*self.queue;
        let mut state = lock.lock();
        if state.stop
            || state.running.contains(&key)
            || state
                .prefetch
                .iter()
                .chain(&state.foreground)
                .any(|work| work.key == key)
        {
            return;
        }
        if state.prefetch.len() >= 6 {
            state.prefetch.pop_front();
        }
        state.prefetch.push_back(Work {
            document,
            key,
            replies: vec![],
            thumbnail: false,
        });
        condvar.notify_all();
    }
}

impl Drop for Rasterizer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum NativeDocument {
    Mupdf(MupdfDocument),
    Djvu(crate::djvu::Djvu),
}
impl NativeDocument {
    fn open(document: &Document) -> Result<Self> {
        if let Some(djvu) = &document.djvu {
            return Ok(Self::Djvu(djvu.clone()));
        }
        let access = crate::document::native_access(document.epub_options)?;
        Ok(Self::Mupdf(MupdfDocument {
            options: document.epub_options,
            document: document.reopen_native(&access)?,
            lists: VecDeque::new(),
            overlay: None,
        }))
    }
    fn render(
        &mut self,
        index: usize,
        width: u32,
        theme: Option<DocumentTheme>,
        overlay: Option<&LiveOverlay>,
    ) -> Result<image::RgbaImage> {
        match self {
            Self::Mupdf(native) => native.render(index, width, theme, overlay),
            Self::Djvu(djvu) => djvu.render(index, width, theme),
        }
    }
    /// Text for a page the worker is drawing anyway; failures leave it to the indexer.
    fn extract_text(&self, document: &Document, index: usize, page: &crate::document::Page) {
        match self {
            Self::Mupdf(native) => {
                let _ = Document::extract_page(&native.document, index, page);
            }
            Self::Djvu(_) => {
                let _ = document.ensure_page_text(index);
            }
        }
    }
}

struct MupdfDocument {
    options: crate::document::EpubOptions,
    document: mupdf::Document,
    lists: VecDeque<(usize, mupdf::DisplayList)>,
    /// The live LaTeX overlay last drawn, by generation.
    overlay: Option<(LiveOverlay, mupdf::Document)>,
}
impl MupdfDocument {
    /// The page of the live overlay to draw over page `index`, if any.
    fn overlay_page(&mut self, overlay: Option<&LiveOverlay>, index: usize) -> Option<mupdf::Page> {
        let overlay = overlay?;
        if self
            .overlay
            .as_ref()
            .is_none_or(|(loaded, _)| loaded != overlay)
        {
            self.overlay = mupdf::Document::open(overlay.path.to_str()?)
                .ok()
                .map(|document| (overlay.clone(), document));
        }
        let (_, document) = self.overlay.as_ref()?;
        if index as i32 >= document.page_count().ok()? {
            return None;
        }
        document.load_page(index as i32).ok()
    }

    fn render(
        &mut self,
        index: usize,
        width: u32,
        theme: Option<DocumentTheme>,
        overlay: Option<&LiveOverlay>,
    ) -> Result<image::RgbaImage> {
        let _access = crate::document::native_access(self.options)?;
        let overlay_page = self.overlay_page(overlay, index);
        if let Some(position) = self.lists.iter().position(|(page, _)| *page == index) {
            let item = self.lists.remove(position).unwrap();
            self.lists.push_front(item);
        } else {
            let page = self.document.load_page(index as i32)?;
            self.lists.push_front((index, page.to_display_list(true)?));
            // Kept per worker: with several workers, fewer each.
            self.lists.truncate(6);
        }
        let mut combined = None;
        if let Some(overlay_page) = overlay_page {
            let base = &self.lists[0].1;
            let mut list = mupdf::DisplayList::new(base.bounds())?;
            {
                let device = mupdf::Device::from_display_list(&mut list)?;
                base.run(&device, &mupdf::Matrix::IDENTITY, mupdf::Rect::INF)?;
                overlay_page.run(&device, &mupdf::Matrix::IDENTITY)?;
            }
            combined = Some(list);
        }
        let list = combined.as_ref().unwrap_or(&self.lists[0].1);
        let bounds = list.bounds();
        let scale = width as f32 / (bounds.x1 - bounds.x0);
        let matrix =
            mupdf::Matrix::new(scale, 0., 0., scale, -bounds.x0 * scale, -bounds.y0 * scale);
        let pixmap = if let Some(theme) = theme {
            crate::document_theme::render(list, &matrix, theme)?
        } else {
            // Render directly into an opaque-white 4-channel BGRA pixmap to avoid
            // a per-pixel 3-byte BGR -> 4-byte BGRA expansion copy.
            let mut pixmap = mupdf::Pixmap::new_with_rect(
                &mupdf::Colorspace::device_bgr(),
                bounds.transform(&matrix).round(),
                true,
            )?;
            pixmap.samples_mut().fill(255);
            let target = mupdf::Device::from_pixmap(&pixmap)?;
            list.run(&target, &matrix, mupdf::Rect::INF)?;
            pixmap
        };
        anyhow::ensure!(
            pixmap.n() == 4 && pixmap.width() > 0 && pixmap.height() > 0,
            "Unexpected MuPDF pixel format"
        );
        let row_bytes = pixmap.width() as usize * 4;
        let height = pixmap.height() as usize;
        let stride = pixmap.stride() as usize;
        let bytes = if stride == row_bytes {
            pixmap.samples()[..row_bytes * height].to_vec()
        } else {
            let mut bytes = Vec::with_capacity(row_bytes * height);
            for row in pixmap.samples().chunks(stride).take(height) {
                bytes.extend_from_slice(&row[..row_bytes]);
            }
            bytes
        };
        image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), bytes)
            .context("Invalid raster dimensions")
    }
}

/// Invert BGRA pages at the configured contrast. Most of a text page is
/// opaque white. For the rest, process contiguous bytes so the compiler can
/// vectorize the arithmetic, then restore the original alpha channels.
fn darken(bytes: &mut [u8], contrast: u8) {
    let invert = |channel: u8| ((255 - channel) as u16 * contrast as u16 / 255) as u8;
    let (blocks, tail) = bytes.as_chunks_mut::<128>();
    for block in blocks {
        if *block == [255; 128] {
            block.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
            continue;
        }
        let mut output = *block;
        for channel in &mut output {
            *channel = invert(*channel);
        }
        for i in (3..output.len()).step_by(4) {
            output[i] = block[i];
        }
        *block = output;
    }
    for pixel in tail.as_chunks_mut::<4>().0 {
        for channel in &mut pixel[..3] {
            *channel = invert(*channel);
        }
    }
}

/// Mild four-neighbour unsharp mask. Preserve flat areas and opaque alpha.
fn sharpen(image: &mut image::RgbaImage, amount: u8) {
    if amount == 0 || image.width() < 3 || image.height() < 3 {
        return;
    }
    let width = image.width() as usize;
    let height = image.height() as usize;
    let stride = width * 4;
    let (mut above, mut row) = (image.as_raw()[..stride].to_vec(), vec![0; stride]);
    let output: &mut [u8] = image.as_mut();
    for y in 1..height - 1 {
        row.copy_from_slice(&output[y * stride..(y + 1) * stride]);
        for x in 1..width - 1 {
            let i = x * 4;
            for channel in 0..3 {
                let i = i + channel;
                let center = row[i] as i32;
                let detail = center * 4
                    - row[i - 4] as i32
                    - row[i + 4] as i32
                    - above[i] as i32
                    - output[(y + 1) * stride + i] as i32;
                output[y * stride + i] =
                    (center + detail * amount as i32 / 400).clamp(0, 255) as u8;
            }
        }
        std::mem::swap(&mut above, &mut row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_zoom_respects_raster_and_prefetch_limits() {
        let mut page = Page {
            width: 600.,
            height: 800.,
            words: Default::default(),
            links: Default::default(),
        };
        assert_eq!(display_width(&page, 1200.), 1200);
        let width = display_width(&page, 8000.);
        assert!(width > 6800);
        assert!(width as f64 * (width as f64 * 4. / 3.).ceil() <= 64_000_000.);

        let mut remaining = Rasterizer::CACHE_BYTES;
        assert!(reserve_prefetch(&mut remaining, &page, 4000));
        assert!(!reserve_prefetch(&mut remaining, &page, 4000));
        assert!(reserve_prefetch(&mut remaining, &page, 1200));
        page.height = 6000.;
        assert_eq!(display_width(&page, 4000.), 1638);
        page.height = 180_000.;
        assert_eq!(display_width(&page, 4000.), 54);
    }

    #[test]
    fn dark_mode_matches_per_channel_conversion_including_alpha_and_tail() {
        let mut bytes = vec![255; 128];
        for value in 0..=u8::MAX {
            bytes.extend_from_slice(&[value, 255 - value, value / 2, value]);
        }
        bytes.extend_from_slice(&[100, 24, 53, 170]);
        for contrast in [26, 128, 204, 255] {
            let mut actual = bytes.clone();
            darken(&mut actual, contrast);
            for (i, (&before, &after)) in bytes.iter().zip(&actual).enumerate() {
                let expected = if i % 4 == 3 {
                    before
                } else {
                    ((255 - before) as u16 * contrast as u16 / 255) as u8
                };
                assert_eq!(after, expected);
            }
        }
    }

    #[test]
    fn sharpening_preserves_flat_fields_and_strengthens_a_soft_edge() {
        let mut image = image::RgbaImage::from_pixel(5, 5, image::Rgba([180, 180, 180, 255]));
        let original = image.clone();
        sharpen(&mut image, 35);
        assert_eq!(image, original);
        image.put_pixel(2, 2, image::Rgba([80, 80, 80, 255]));
        sharpen(&mut image, 35);
        assert!(image.get_pixel(2, 2)[0] < 80);
        assert_eq!(image.get_pixel(0, 0), original.get_pixel(0, 0));
        assert!(image.pixels().all(|pixel| pixel[3] == 255));
    }
}
