//! SyncTeX navigation between TeX sources and the PDFs compiled from them.
//!
//! SyncTeX itself records only source lines. Word precision comes from the
//! `synctex-parser` heuristics, which match the clicked PDF words against the
//! TeX source (inverse search), and from matching the source words around the
//! cursor against the PDF words inside the line box SyncTeX returns (forward
//! search). Inside a formula, both directions match single glyphs instead:
//! the formula's printed glyphs are aligned with the PDF's characters there.
//! A source saved after the PDF was built keeps word and glyph precision when
//! the PDF's text confirms the match; otherwise only the line is shown.
use crate::document::{Document, Page, Rect, Word};
use crate::ipc::{SignalReceiver, SignalSender, signal_channel};
use anyhow::{Context, Result, bail};
use md5::{Digest, Md5};
use std::{
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
};
use synctex_parser as engine;

/// Sends the jump to every Neovim that VimTeX has registered. VimTeX's own
/// handler acts only in the instance whose project contains the file and
/// switches to its window; the cursor is then placed by byte column.
/// (`VimtexInverseSearch L:C` moves by screen column, which lands early on
/// lines wrapped with 'linebreak'.) The file name sits in a Lua long string, so
/// quotes and spaces in paths need no escaping.
pub const DEFAULT_INVERSE_COMMAND: &str = concat!(
    r#"nvim --headless -c "lua pcall(function() "#,
    r#"local l, c, f = %{line}, %{byte_column}, [==[%{file}]==] "#,
    r#"for _, s in ipairs(vim.fn.readfile(vim.fn['vimtex#cache#path']('nvim_servernames.log'))) do "#,
    r#"local ok, ch = pcall(vim.fn.sockconnect, 'pipe', s, {rpc = true}) "#,
    r#"if ok then vim.rpcnotify(ch, 'nvim_exec_lua', "#,
    r#"[=[local l, c, f = ... if vim.fn['vimtex#view#inverse_search'](l, f, 0) == 0 then vim.fn.cursor(l, c) end]=], "#,
    r#"{l, c, f}) vim.fn.chanclose(ch) end end end)" -c "qa!""#,
);

/// Source lines searched around the SyncTeX anchor for the clicked word.
const WORD_RADIUS: u32 = 12;

/// A position in a TeX source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePosition {
    pub file: PathBuf,
    /// 1-based.
    pub line: u32,
    /// 1-based Unicode scalar column.
    pub column: u32,
    /// 1-based UTF-8 byte column, as Vim's `col()` reports it.
    pub byte_column: u32,
}

/// Where a source position appears in the PDF.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// 0-based page.
    pub page: usize,
    /// The SyncTeX box, in page points from the top-left corner.
    pub rect: Rect,
    /// First and last word to highlight; one word when the cursor's word was found.
    pub words: Option<(usize, usize)>,
    /// Boxes of single glyphs to highlight instead of `words`: what the
    /// cursor's token prints inside a formula (`2050` in `210a+2050v^{14}`).
    pub glyphs: Vec<Rect>,
    /// Why the highlight is less precise than the cursor, for the status bar.
    pub note: Option<String>,
    /// How the search went, for the log: the SyncTeX engine's warning, and
    /// whether the source was newer than the PDF.
    pub detail: Option<String>,
}

/// Whether `pdf` has a SyncTeX file next to it, in any of the names TeX engines use.
pub fn available(pdf: &Path) -> bool {
    let mut candidates = vec![];
    for extension in ["synctex.gz", "synctex"] {
        candidates.push(pdf.with_extension(extension));
        let mut name = pdf.as_os_str().to_os_string();
        name.push(format!(".{extension}"));
        candidates.push(PathBuf::from(name));
    }
    if let Some(directory) = std::env::var_os("SYNCTEX_BUILD_DIRECTORY")
        && let (Some(name), Some(parent)) = (pdf.file_name(), pdf.parent())
    {
        let base = parent.join(directory).join(name);
        for extension in ["synctex.gz", "synctex"] {
            candidates.push(base.with_extension(extension));
        }
    }
    candidates.iter().any(|path| path.is_file()) || crate::live::source_map_path(pdf).is_file()
}

enum Job {
    Inverse {
        document: Box<Document>,
        point: engine::InversePoint,
        hint: Option<(String, usize)>,
        reply: SignalSender<Result<SourcePosition>>,
    },
    Forward {
        document: Box<Document>,
        source: SourcePosition,
        reply: SignalSender<Result<Target>>,
    },
}

/// One thread owns the parsed SyncTeX data, so repeated clicks skip decompression.
struct Worker(mpsc::Sender<Job>);

fn worker() -> &'static Worker {
    static WORKER: OnceLock<Worker> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("synctex".into())
            .spawn(move || {
                let mut cache = engine::SyncTeXCache::default();
                for job in jobs {
                    match job {
                        Job::Inverse {
                            document,
                            point,
                            hint,
                            reply,
                        } => {
                            let started = std::time::Instant::now();
                            let result = inverse_now(&document, point, hint.clone(), &mut cache);
                            log_inverse(&document.path, &point, hint.as_ref(), &result, started);
                            let _ = reply.send(result);
                        }
                        Job::Forward {
                            document,
                            source,
                            reply,
                        } => {
                            let started = std::time::Instant::now();
                            let result = forward_now(&document, &source);
                            log_forward(&document, &source, &result, started);
                            let _ = reply.send(result);
                        }
                    }
                }
            })
            .expect("Cannot start SyncTeX thread");
        Worker(sender)
    })
}

/// The source position of a click at page point `[x, y]` on 0-based `page`.
pub fn inverse(
    document: &Document,
    page: usize,
    [x, y]: [f32; 2],
) -> SignalReceiver<Result<SourcePosition>> {
    let (reply, receiver) = signal_channel();
    let Some(content) = document.pages.get(page) else {
        let _ = reply.send(Err(anyhow::anyhow!("Page out of range")));
        return receiver;
    };
    // A live layout's units can be long (a proof, the bibliography), so its
    // matcher gets the words around the click across lines too.
    let live = crate::live::source_map_path(&document.path).is_file();
    let hint = content.word_at(x, y).map(|word| {
        if live {
            wide_context(&content.words, word, x)
        } else {
            click_context(&content.words, word, x)
        }
    });
    let job = Job::Inverse {
        document: Box::new(document.clone()),
        point: engine::InversePoint {
            page: page as u32 + 1,
            x,
            y_from_top: y,
            page_height_pt: content.height,
        },
        hint,
        reply,
    };
    if let Err(mpsc::SendError(Job::Inverse { reply, .. })) = worker().0.send(job) {
        let _ = reply.send(Err(anyhow::anyhow!("SyncTeX thread stopped")));
    }
    receiver
}

fn log_forward(
    document: &Document,
    source: &SourcePosition,
    result: &Result<Target>,
    started: std::time::Instant,
) {
    let request = format!(
        "{}:{}:{} in {}",
        source.file.display(),
        source.line,
        source.byte_column,
        document.path.display()
    );
    let elapsed = started.elapsed().as_millis();
    match result {
        Ok(target) => {
            let page = document.pages.get(target.page);
            let text = |(first, last): (usize, usize)| -> String {
                page.map(|page| {
                    (first..=last.min(first + 8))
                        .filter_map(|index| page.words.get(index).map(|word| word.text.as_str()))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default()
            };
            let shown = if !target.glyphs.is_empty() {
                format!(
                    "{} glyphs in {:?}",
                    target.glyphs.len(),
                    target.words.map(text).unwrap_or_default()
                )
            } else {
                match target.words {
                    Some((first, last)) if first == last => {
                        format!("word {:?}", text((first, last)))
                    }
                    Some(words) => format!("line {:?}", text(words)),
                    None => "box only".into(),
                }
            };
            let detail = target
                .detail
                .as_ref()
                .map_or_else(String::new, |detail| format!(" [{detail}]"));
            log::info!(
                "forward {request} -> page {}: {shown} ({elapsed} ms){detail}",
                target.page + 1
            );
        }
        Err(error) => log::warn!("forward {request} failed ({elapsed} ms): {error:#}"),
    }
}

fn log_inverse(
    pdf: &Path,
    point: &engine::InversePoint,
    hint: Option<&(String, usize)>,
    result: &Result<SourcePosition>,
    started: std::time::Instant,
) {
    let word = hint
        .and_then(|(text, offset)| {
            let words = engine::words(text);
            let index = engine::word_index_at(text, &words, *offset)?;
            Some(words[index].1.to_owned())
        })
        .unwrap_or_default();
    let request = format!(
        "{} page {} at {:.0},{:.0} {word:?}",
        pdf.display(),
        point.page,
        point.x,
        point.y_from_top
    );
    let elapsed = started.elapsed().as_millis();
    match result {
        Ok(position) => log::info!(
            "inverse {request} -> {}:{}:{} ({elapsed} ms)",
            position.file.display(),
            position.line,
            position.column
        ),
        Err(error) => log::warn!("inverse {request} failed ({elapsed} ms): {error:#}"),
    }
}

/// Where `source` appears in `document`.
pub fn forward(document: &Document, source: SourcePosition) -> SignalReceiver<Result<Target>> {
    let (reply, receiver) = signal_channel();
    let job = Job::Forward {
        document: Box::new(document.clone()),
        source,
        reply,
    };
    if let Err(mpsc::SendError(Job::Forward { reply, .. })) = worker().0.send(job) {
        let _ = reply.send(Err(anyhow::anyhow!("SyncTeX thread stopped")));
    }
    receiver
}

fn inverse_now(
    document: &Document,
    point: engine::InversePoint,
    hint: Option<(String, usize)>,
    cache: &mut engine::SyncTeXCache,
) -> Result<SourcePosition> {
    let pdf = document.path.as_path();
    if let Some(map) = crate::live::source_map(pdf) {
        return live_inverse(&map, &point, hint);
    }
    let resolution = engine::resolve_inverse_with_cache(
        pdf,
        point,
        hint.as_ref().map(|(text, offset)| (text.as_str(), *offset)),
        WORD_RADIUS,
        &engine::Operation::default(),
        false,
        Some(cache),
    )
    .map_err(|error| anyhow::anyhow!("SyncTeX: {error}"))?;
    let location = resolution.location;
    let precise = location.precise;
    let position = SourcePosition {
        file: PathBuf::from(location.file),
        line: location.line,
        column: location.column_char.max(1) as u32,
        byte_column: location.byte_column as u32 + 1,
    };
    Ok(formula_inverse(document, &point, &position, precise).unwrap_or(position))
}

/// Source lines either side of SyncTeX's line whose formulas a click may be in.
const FORMULA_LINES: u32 = 3;
/// How far above and below a click the characters lined up with a formula
/// reach, in points: a display formula with fractions is about this tall.
const FORMULA_REACH: f32 = 20.;
/// Share of the matched PDF text a formula must explain to place a click.
const FORMULA_CLICK: f32 = 0.6;

/// When the click at `point` is on a formula glyph, the source token that
/// prints it, found by lining up the formulas near SyncTeX's `position` with
/// the characters around the click (as forward search does). Better than the
/// word matcher's answer in math: it tolerates glyphs PDF text cannot name
/// (the big integral of TeX's old math fonts) and glyphs set out of source
/// order (a superscript written before its subscript).
fn formula_inverse(
    document: &Document,
    point: &engine::InversePoint,
    position: &SourcePosition,
    precise: bool,
) -> Option<SourcePosition> {
    let text = std::fs::read_to_string(&position.file).ok()?;
    // A prose word the word matcher placed precisely stays where it is.
    let located = text
        .split_inclusive('\n')
        .take(position.line.saturating_sub(1) as usize)
        .map(str::len)
        .sum::<usize>()
        + position.byte_column.saturating_sub(1) as usize;
    if precise && !engine::in_formula(&text, located.min(text.len())) {
        return None;
    }
    let chars = document
        .page_chars(point.page.checked_sub(1)? as usize)
        .ok()?;
    let (x, y) = (point.x, point.y_from_top);
    let near: Vec<&(char, Rect)> = chars
        .iter()
        .filter(|(_, rect)| (rect.y + rect.height / 2. - y).abs() <= FORMULA_REACH)
        .collect();
    let contains = |rect: &Rect, slack: f32| {
        x >= rect.x - slack
            && x <= rect.x + rect.width + slack
            && y >= rect.y - slack
            && y <= rect.y + rect.height + slack
    };
    let clicked = near
        .iter()
        .position(|(_, rect)| contains(rect, 0.))
        .or_else(|| near.iter().position(|(_, rect)| contains(rect, 1.5)))?;
    let values: Vec<char> = near.iter().map(|(c, _)| *c).collect();
    let main = crate::live::main_file(&position.file, &text);
    let main_text = (main != position.file)
        .then(|| std::fs::read_to_string(&main).ok())
        .flatten();
    let extra: Vec<&str> = main_text.as_deref().into_iter().collect();
    let lines = position.line.saturating_sub(FORMULA_LINES).max(1)..=position.line + FORMULA_LINES;
    let found = engine::formula_source(&text, &extra, lines, position.line, &values, clicked)?;
    // A few glyphs of a formula can line up with any text: most of it must
    // match, or a good many glyphs of a formula taller than the search area.
    if found.share < FORMULA_CLICK || found.coverage < 0.5 && found.matched < 8 {
        return None;
    }
    // The clicked glyph sits among the others matched (an equation number
    // far to the right is not part of the formula).
    let others = found
        .pdf
        .iter()
        .filter(|&&index| index != clicked)
        .filter_map(|&index| near.get(index).map(|(_, rect)| *rect))
        .reduce(|a, b| a.union(&b))?;
    let center = near[clicked].1.x + near[clicked].1.width / 2.;
    if center < others.x - 12. || center > others.x + others.width + 12. {
        return None;
    }
    // And all of the clicked PDF word: `mod` in a formula is not "modified".
    let page = document.pages.get(point.page as usize - 1)?;
    if let Some(word) = page.words.iter().find(|word| contains(&word.rect, 0.)) {
        let whole = near
            .iter()
            .enumerate()
            .filter(|(_, (_, rect))| inside(rect, &word.rect))
            .all(|(index, _)| found.pdf.contains(&index));
        if !whole {
            return None;
        }
    }
    let line_start = text[..found.byte].rfind('\n').map_or(0, |at| at + 1);
    let line = text[..found.byte].matches('\n').count() as u32 + 1;
    Some(SourcePosition {
        file: position.file.clone(),
        line,
        column: text[line_start..found.byte].chars().count() as u32 + 1,
        byte_column: (found.byte - line_start) as u32 + 1,
    })
}

/// The words on the clicked word's line, and the byte offset of the clicked
/// character in their joined text: the matcher compares whole phrases, which
/// tells repeated words apart.
fn wide_context(words: &[Word], clicked: usize, x: f32) -> (String, usize) {
    let first = clicked.saturating_sub(25);
    let last = (clicked + 25).min(words.len() - 1);
    joined_context(words, first, last, clicked, x)
}

fn click_context(words: &[Word], clicked: usize, x: f32) -> (String, usize) {
    let same_line = |a: &Rect, b: &Rect| {
        let overlap = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
        overlap > 0.5 * a.height.min(b.height)
    };
    let line = &words[clicked].rect;
    let mut first = clicked;
    while first > 0
        && clicked - first < 12
        && same_line(&words[first - 1].rect, line)
        && words[first - 1].rect.x < words[first].rect.x
    {
        first -= 1;
    }
    let mut last = clicked;
    while last + 1 < words.len()
        && last - clicked < 12
        && same_line(&words[last + 1].rect, line)
        && words[last + 1].rect.x > words[last].rect.x
    {
        last += 1;
    }
    joined_context(words, first, last, clicked, x)
}

/// Words `first..=last` joined by spaces, and the byte offset of the clicked
/// character of word `clicked` in them.
fn joined_context(
    words: &[Word],
    first: usize,
    last: usize,
    clicked: usize,
    x: f32,
) -> (String, usize) {
    let mut text = String::new();
    let mut offset = 0;
    for (index, word) in words.iter().enumerate().take(last + 1).skip(first) {
        if !text.is_empty() {
            text.push(' ');
        }
        if index == clicked {
            let characters = word.text.chars().count().max(1);
            let fraction = ((x - word.rect.x) / word.rect.width.max(0.01)).clamp(0., 1.);
            let character = ((fraction * characters as f32) as usize).min(characters - 1);
            offset = text.len()
                + word
                    .text
                    .char_indices()
                    .nth(character)
                    .map_or(0, |(byte, _)| byte);
        }
        text.push_str(&word.text);
    }
    (text, offset)
}

fn forward_now(document: &Document, source: &SourcePosition) -> Result<Target> {
    if let Some(map) = crate::live::source_map(&document.path) {
        let mut target = live_forward(&map, document, source)?;
        let file = source
            .file
            .canonicalize()
            .unwrap_or_else(|_| source.file.clone());
        if let Some(formula) = map
            .files
            .get(&file)
            .and_then(|text| Formula::at(text, &file, source))
        {
            formula.narrow(document, &mut target, MATCHED_FORMULA);
        }
        return Ok(target);
    }
    let text = std::fs::read_to_string(&source.file)
        .with_context(|| format!("Cannot read {}", source.file.display()))?;
    let line = text
        .lines()
        .nth(source.line.saturating_sub(1) as usize)
        .unwrap_or_default();
    let column = word_column(line, character_column(line, source.byte_column));
    // Saved after the last build (latexmk may still be compiling): the
    // source's line and column may no longer match the PDF, so the word or
    // formula found there must be confirmed by the PDF's own text.
    let stale = !latexmk_compiled_this(&document.path, &source.file)
        && newer_than(&source.file, &document.path);
    let threshold = if stale {
        UNCHANGED_FORMULA
    } else {
        MATCHED_FORMULA
    };
    let formula = Formula::at(&text, &source.file, source);
    let result = engine::resolve_forward_with_selector(
        &document.path,
        &source.file,
        source.line,
        column,
        engine::ForwardSource {
            source_unchanged: true,
            ..engine::ForwardSource::default()
        },
        |_, candidates, hint, anchor| {
            // A formula row: SyncTeX may give several boxes (the rows of an
            // `align`); take the one whose characters match the formula best.
            if let Some(formula) = &formula {
                let best = candidates
                    .iter()
                    .filter_map(|candidate| {
                        let page = candidate.page.checked_sub(1)? as usize;
                        let rect = search_rect(candidate.rect);
                        let (_, found) = formula.glyphs(document, page, &rect)?;
                        (found.share >= threshold).then_some((found.matched, *candidate))
                    })
                    .max_by_key(|(matched, _)| *matched);
                if let Some((_, candidate)) = best {
                    return Ok(candidate);
                }
            }
            let Some(hint) = hint else {
                return Ok(anchor);
            };
            // A source line can span several PDF lines; take the one holding the cursor's word.
            Ok(candidates
                .iter()
                .filter_map(|candidate| {
                    let page = candidate.page.checked_sub(1)? as usize;
                    document.ensure_page_text(page).ok()?;
                    let rect = search_rect(candidate.rect);
                    let (score, _) = best_word(document.pages.get(page)?, &rect, hint)?;
                    Some((score, *candidate))
                })
                .max_by_key(|(score, _)| *score)
                .map_or(anchor, |(_, candidate)| candidate))
        },
    )
    .map_err(|error| anyhow::anyhow!("SyncTeX: {error}"))?;
    let page = result
        .page
        .checked_sub(1)
        .context("SyncTeX page out of range")? as usize;
    let content = document
        .pages
        .get(page)
        .context("SyncTeX page out of range")?;
    document.ensure_page_text(page)?;
    let rect = search_rect(result.rect());
    let word = result.word.as_ref().and_then(|hint| {
        best_word(content, &rect, hint).filter(|(score, _)| !stale || confirmed(*score, hint))
    });
    let mut target = Target {
        page,
        rect,
        words: word
            .map(|(_, word)| (word, word))
            .or_else(|| words_in(content, &rect)),
        glyphs: vec![],
        note: None,
        detail: [
            stale.then(|| "source saved after the PDF was built".to_owned()),
            // The engine's routine note on every word it keeps says nothing.
            result
                .warning
                .clone()
                .filter(|warning| !warning.starts_with("assuming saved source")),
        ]
        .into_iter()
        .flatten()
        .reduce(|a, b| format!("{a}; {b}")),
    };
    let narrowed = formula
        .as_ref()
        .is_some_and(|formula| formula.narrow(document, &mut target, threshold));
    if !narrowed && stale && word.is_none() {
        target.note =
            Some("SyncTeX: the PDF is older than the source, so only the line is shown".into());
    }
    Ok(target)
}

/// Share of a formula's stretch of PDF text that must match its source for
/// forward search to highlight single glyphs in it.
const MATCHED_FORMULA: f32 = 0.5;
/// The same, when the source was saved after the PDF was built: the formula
/// may have changed since, so nearly all of it must still match.
const UNCHANGED_FORMULA: f32 = 0.85;

/// Whether `path` was modified after `other`.
fn newer_than(path: &Path, other: &Path) -> bool {
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    matches!((modified(path), modified(other)), (Some(a), Some(b)) if a > b)
}

/// Whether a PDF word that scored `score` against the source words around
/// the cursor (`hint`) is surely the cursor's word: one of its neighbours
/// matched too, or the line has no neighbours to compare.
fn confirmed(score: usize, hint: &engine::ForwardWord) -> bool {
    score >= 2 || hint.words.len() == 1
}

/// A cursor inside a formula, for glyph-precise forward search.
struct Formula<'a> {
    /// The source as the PDF was built from it.
    text: &'a str,
    /// The project's main file, whose macros apply, when it is another file.
    main: Option<String>,
    /// The cursor's byte offset in `text`.
    byte: usize,
    /// Each page's characters, read once.
    pages: std::cell::RefCell<std::collections::HashMap<usize, Vec<(char, Rect)>>>,
}

impl<'a> Formula<'a> {
    /// The cursor at `source` in `text` (the contents of `file`); `None` when
    /// it is not inside a formula.
    fn at(text: &'a str, file: &Path, source: &SourcePosition) -> Option<Self> {
        let byte = text
            .split_inclusive('\n')
            .take(source.line.saturating_sub(1) as usize)
            .map(str::len)
            .sum::<usize>()
            .checked_add(source.byte_column.saturating_sub(1) as usize)
            .filter(|byte| *byte < text.len() && text.is_char_boundary(*byte))?;
        // Cheap test first: no formula, nothing to do.
        if !engine::in_formula(text, byte) {
            return None;
        }
        let main = crate::live::main_file(file, text);
        let main = (main != file)
            .then(|| std::fs::read_to_string(&main).ok())
            .flatten();
        Some(Self {
            text,
            main,
            byte,
            pages: Default::default(),
        })
    }

    /// The boxes of the glyphs the cursor's token prints among the characters
    /// around the SyncTeX box `rect` on `page`, and how well the formula
    /// matched them. The box can be a piece of the row (an `align` cell) and
    /// leave out a fraction's numerator, so the whole width of the page is
    /// searched, a box's height above and below too.
    fn glyphs(
        &self,
        document: &Document,
        page: usize,
        rect: &Rect,
    ) -> Option<(Vec<Rect>, engine::FormulaMatch)> {
        let mut pages = self.pages.borrow_mut();
        let chars = match pages.entry(page) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(document.page_chars(page).ok()?)
            }
        };
        let reach = rect.height.max(8.);
        let band = Rect {
            x: f32::MIN / 4.,
            y: rect.y - reach,
            width: f32::MAX / 2.,
            height: rect.height + 2. * reach,
        };
        let chars: Vec<&(char, Rect)> = chars.iter().filter(|(_, r)| inside(r, &band)).collect();
        let values: Vec<char> = chars.iter().map(|(c, _)| *c).collect();
        let extra: Vec<&str> = self.main.as_deref().into_iter().collect();
        let found = engine::formula_glyphs(self.text, &extra, self.byte, &values)?;
        Some((found.glyphs.iter().map(|&at| chars[at].1).collect(), found))
    }

    /// Narrow `target` to the glyphs of the cursor's token when the formula
    /// matches its box well enough (`threshold`). Returns whether it did.
    fn narrow(&self, document: &Document, target: &mut Target, threshold: f32) -> bool {
        let Some((glyphs, found)) = self.glyphs(document, target.page, &target.rect) else {
            return false;
        };
        if found.share < threshold || glyphs.is_empty() {
            return false;
        }
        // Select the words holding those glyphs, so copying still works.
        if let Some(page) = document.pages.get(target.page) {
            let mut holding = page
                .words
                .iter()
                .enumerate()
                .filter(|(_, word)| glyphs.iter().any(|glyph| inside(glyph, &word.rect)));
            if let Some((first, _)) = holding.next() {
                let last = holding.next_back().map_or(first, |(last, _)| last);
                target.words = Some((first, last));
            }
        }
        target.glyphs = glyphs;
        true
    }
}

/// Whether the live layout `pdf` shows `source` (a canonical path).
pub fn live_shows(pdf: &Path, source: &Path) -> bool {
    crate::live::source_map(pdf).is_some_and(|map| map.files.contains_key(source))
}

fn map_rect(row: &crate::live::MapRow) -> Rect {
    Rect {
        x: row.x,
        y: row.y,
        width: row.width,
        height: row.height,
    }
}

/// The lines of `text` from 1-based `first` to `last`, with the byte offset
/// where they start.
fn line_range(text: &str, first: u32, last: u32) -> (usize, &str) {
    let mut start = text.len();
    let mut end = text.len();
    let mut line = 1;
    if first <= 1 {
        start = 0;
    }
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            line += 1;
            if line == first {
                start = index + 1;
            }
            if line == last + 1 {
                end = index;
                break;
            }
        }
    }
    (start.min(end), &text[start.min(end)..end])
}

/// Forward search in a live layout: the rows of the unit holding the line,
/// then the row holding the cursor's word.
fn live_forward(
    map: &crate::live::SourceMap,
    document: &Document,
    source: &SourcePosition,
) -> Result<Target> {
    let file = source
        .file
        .canonicalize()
        .unwrap_or_else(|_| source.file.clone());
    let unit = map
        .units
        .iter()
        .filter(|unit| {
            unit.file == file
                && !unit.rows.is_empty()
                && (unit.first_line..=unit.last_line).contains(&source.line)
        })
        .min_by_key(|unit| unit.last_line - unit.first_line)
        .or_else(|| {
            // Between units (a blank line, a comment): the next one shown.
            map.units
                .iter()
                .filter(|unit| unit.file == file && !unit.rows.is_empty())
                .filter(|unit| unit.first_line >= source.line)
                .min_by_key(|unit| unit.first_line)
        })
        .context("Live preview: this line is not on the pages")?;
    let lines_of: Vec<&str> = map
        .files
        .get(&file)
        .map(|text| text.lines().collect())
        .unwrap_or_default();
    let index = source.line.saturating_sub(1) as usize;
    let line = lines_of.get(index).copied().unwrap_or_default();
    let column = word_column(line, character_column(line, source.byte_column));
    // A short line ("L.~Chen.") says little: its neighbours in the source,
    // comments left out, tell repeated words apart.
    let uncommented = |line: &str| -> String {
        let mut escaped = false;
        let end = line
            .char_indices()
            .find(|(_, c)| {
                let comment = *c == '%' && !escaped;
                escaped = *c == '\\' && !escaped;
                comment
            })
            .map_or(line.len(), |(at, _)| at);
        line[..end].to_string()
    };
    let before = lines_of[index.saturating_sub(2).min(lines_of.len())..index.min(lines_of.len())]
        .iter()
        .map(|line| uncommented(line))
        .collect::<Vec<_>>()
        .join(" ");
    let after = lines_of
        .iter()
        .skip(index + 1)
        .take(2)
        .map(|line| uncommented(line))
        .collect::<Vec<_>>()
        .join(" ");
    let context = format!("{before} {} {after}", uncommented(line));
    let hint = engine::ForwardWord::at(&context, column + before.chars().count() as u32 + 1)
        .or_else(|| engine::ForwardWord::at(line, column));
    // The row as far into the unit as the line is: where to look first, and
    // the answer when the line has no word to match.
    let lines = (unit.last_line - unit.first_line + 1) as usize;
    let at = source.line.saturating_sub(unit.first_line) as usize;
    let expected = (at * unit.rows.len() / lines).min(unit.rows.len() - 1);
    let best = hint.as_ref().and_then(|hint| {
        unit.rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                document.ensure_page_text(row.page).ok()?;
                let rect = map_rect(row);
                let (score, word) = best_word(document.pages.get(row.page)?, &rect, hint)?;
                Some((
                    (score, std::cmp::Reverse(index.abs_diff(expected))),
                    row,
                    word,
                ))
            })
            .max_by_key(|(score, _, _)| *score)
    });
    if let Some((_, row, word)) = best {
        return Ok(Target {
            page: row.page,
            rect: map_rect(row),
            words: Some((word, word)),
            glyphs: vec![],
            note: None,
            detail: Some("live layout".into()),
        });
    }
    let row = &unit.rows[expected];
    let page = document
        .pages
        .get(row.page)
        .context("Live preview: page out of range")?;
    document.ensure_page_text(row.page)?;
    let rect = map_rect(row);
    let words = words_in(page, &rect);
    Ok(Target {
        page: row.page,
        rect,
        words,
        glyphs: vec![],
        note: None,
        detail: Some("live layout".into()),
    })
}

/// Inverse search in a live layout: the unit row under the click, then the
/// clicked word among the unit's source words.
fn live_inverse(
    map: &crate::live::SourceMap,
    point: &engine::InversePoint,
    hint: Option<(String, usize)>,
) -> Result<SourcePosition> {
    let page = point.page.saturating_sub(1) as usize;
    let [x, y] = [point.x, point.y_from_top];
    let distance = |row: &crate::live::MapRow| {
        let dy = (row.y - y).max(y - row.y - row.height).max(0.);
        let dx = (row.x - x).max(x - row.x - row.width).max(0.);
        dy * 4. + dx
    };
    let (unit, index) = map
        .units
        .iter()
        .flat_map(|unit| {
            unit.rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.page == page)
                .map(move |(index, row)| (unit, index, distance(row)))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(unit, index, _)| (unit, index))
        .context("Live preview: nothing on this page comes from the source")?;
    let text = map.files.get(&unit.file).map_or("", String::as_str);
    let (offset, lines) = line_range(text, unit.first_line, unit.last_line);
    let found = hint.and_then(|(phrase, at)| {
        let clicked = engine::words(&phrase);
        let selected = engine::word_index_at(&phrase, &clicked, at)?;
        let clicked: Vec<String> = clicked.iter().map(|(_, word)| normalized(word)).collect();
        let source: Vec<(usize, String)> = engine::words(lines)
            .into_iter()
            .filter(|(start, _)| !lines[..*start].ends_with('\\'))
            .map(|(start, word)| (start, normalized(word)))
            .collect();
        // Rows hold the unit's words in order: prefer matches near the
        // clicked row's share of the unit.
        let expected = index as f32 / unit.rows.len().max(1) as f32;
        source
            .iter()
            .enumerate()
            .filter(|(_, (_, word))| *word == clicked[selected])
            .map(|(at, (start, _))| {
                // Math reads differently in the PDF and the source ("2α" is
                // `2\alpha`), so a neighbour may sit a few words off.
                let mut score = 0.;
                for (offset, word) in clicked.iter().enumerate() {
                    if offset == selected {
                        continue;
                    }
                    let wanted = (at + offset) as isize - selected as isize;
                    let found = (wanted - 3..=wanted + 3)
                        .filter(|position| (*position < at as isize) == (offset < selected))
                        .filter_map(|position| usize::try_from(position).ok())
                        .any(|position| {
                            position != at
                                && source
                                    .get(position)
                                    .is_some_and(|(_, source)| source == word)
                        });
                    if found {
                        score += 1.;
                    }
                }
                let share = at as f32 / source.len().max(1) as f32;
                (score - (share - expected).abs(), *start)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, start)| offset + start)
    });
    let byte = found.unwrap_or_else(|| {
        // The row's share of the unit's lines.
        let line = (index * (unit.last_line - unit.first_line + 1) as usize) / unit.rows.len();
        line_range(
            text,
            unit.first_line + line as u32,
            unit.first_line + line as u32,
        )
        .0
    });
    let before = &text[..byte.min(text.len())];
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    Ok(SourcePosition {
        file: unit.file.clone(),
        line: before.matches('\n').count() as u32 + 1,
        column: before[line_start..].chars().count() as u32 + 1,
        byte_column: (byte - line_start) as u32 + 1,
    })
}

fn search_rect(rect: engine::SearchRect) -> Rect {
    Rect {
        x: rect.left,
        y: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

/// Whether latexmk's record next to `pdf` shows that it compiled `source` with
/// the content it has now. Saving without changes makes the source newer than
/// its SyncTeX file while latexmk skips the build; the word under the cursor is
/// still right then, so forward search can keep it.
fn latexmk_compiled_this(pdf: &Path, source: &Path) -> bool {
    let Ok(record) = std::fs::read_to_string(pdf.with_extension("fdb_latexmk")) else {
        return false;
    };
    let Ok(source) = source.canonicalize() else {
        return false;
    };
    let Ok(content) = std::fs::read(&source) else {
        return false;
    };
    let digest = format!("{:x}", Md5::digest(&content));
    let folders = [pdf.parent(), source.parent()];
    record.lines().any(|line| {
        let Some((path, rest)) = line
            .trim_start()
            .strip_prefix('"')
            .and_then(|line| line.split_once('"'))
        else {
            return false;
        };
        rest.split_whitespace().nth(2) == Some(digest.as_str())
            && folders.iter().flatten().any(|folder| {
                folder
                    .join(path)
                    .canonicalize()
                    .is_ok_and(|path| path == source)
            })
    })
}

/// A cursor on the space right after a word (where a click at the word's end
/// puts it) means that word.
fn word_column(line: &str, column: u32) -> u32 {
    let mut characters = line.chars().skip(column.saturating_sub(2) as usize);
    match (characters.next(), characters.next()) {
        (Some(before), Some(at))
            if column > 1 && at.is_whitespace() && before.is_alphanumeric() =>
        {
            column - 1
        }
        _ => column,
    }
}

/// Vim reports byte columns; the SyncTeX engine counts characters.
fn character_column(line: &str, byte_column: u32) -> u32 {
    let mut byte = (byte_column.max(1) as usize - 1).min(line.len());
    while !line.is_char_boundary(byte) {
        byte -= 1;
    }
    line[..byte].chars().count() as u32 + 1
}

/// Whether a PDF word sits inside a SyncTeX box (baseline at the bottom edge).
fn inside(word: &Rect, rect: &Rect) -> bool {
    let center_x = word.x + word.width / 2.;
    let center_y = word.y + word.height / 2.;
    center_x >= rect.x - 1.
        && center_x <= rect.x + rect.width + 1.
        && center_y >= rect.y - 2.
        && center_y <= rect.y + rect.height + 2.
}

fn words_in(page: &Page, rect: &Rect) -> Option<(usize, usize)> {
    let mut found = page
        .words
        .iter()
        .enumerate()
        .filter(|(_, word)| inside(&word.rect, rect))
        .map(|(index, _)| index);
    let first = found.next()?;
    Some((first, found.next_back().unwrap_or(first)))
}

fn normalized(token: &str) -> String {
    token.chars().flat_map(char::to_lowercase).collect()
}

/// The PDF word inside `rect` that best matches the source word under the
/// cursor, scored by how many of its neighbouring source words also match.
fn best_word(page: &Page, rect: &Rect, hint: &engine::ForwardWord) -> Option<(usize, usize)> {
    // Tokenize PDF words the way the engine tokenizes source, keeping each
    // token's first word. Join them first: CJK text has one word per
    // character, and the engine reads a run of characters as one token.
    let mut text = String::new();
    let mut owners: Vec<(usize, usize)> = vec![];
    let mut previous: Option<&str> = None;
    for (index, word) in page.words.iter().enumerate() {
        if inside(&word.rect, rect) {
            if previous.is_some_and(|previous| !crate::document::glued(previous, &word.text)) {
                text.push(' ');
            }
            owners.push((text.len(), index));
            text.push_str(&word.text);
            previous = Some(&word.text);
        }
    }
    let tokens: Vec<(String, usize)> = engine::words(&text)
        .into_iter()
        .map(|(start, token)| {
            let owner = owners[owners.partition_point(|(at, _)| *at <= start) - 1].1;
            (normalized(token), owner)
        })
        .collect();
    let wanted: Vec<String> = hint.words.iter().map(|word| normalized(word)).collect();
    let selected = wanted.get(hint.selected)?;
    tokens
        .iter()
        .enumerate()
        .filter(|(_, (token, _))| token == selected)
        .map(|(at, (_, word))| {
            let mut score = 1;
            for (offset, source) in wanted.iter().enumerate() {
                let Some(position) = (at + offset).checked_sub(hint.selected) else {
                    continue;
                };
                if offset != hint.selected
                    && tokens
                        .get(position)
                        .is_some_and(|(token, _)| token == source)
                {
                    score += 1;
                }
            }
            (score, *word)
        })
        .max_by_key(|(score, _)| *score)
}

/// Parse `LINE:COLUMN:FILE` (COLUMN is a 1-based byte column, Vim's `col()`).
/// The PDF that the TeX source `file` compiles into: `<main>.pdf` beside the
/// project's main file (its `%!TEX root`, the file itself when it has a
/// `\documentclass`, or the file that includes it), for a forward search
/// given without a PDF.
pub fn pdf_for_source(file: &Path) -> PathBuf {
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    crate::live::main_file(&file, &text).with_extension("pdf")
}

pub fn parse_forward(argument: &str) -> Result<SourcePosition> {
    let mut parts = argument.splitn(3, ':');
    let (Some(line), Some(column), Some(file)) = (parts.next(), parts.next(), parts.next()) else {
        bail!("Expected LINE:COLUMN:FILE");
    };
    let line: u32 = line.trim().parse().context("Invalid SyncTeX line")?;
    // An editor that has no column may leave its placeholder unreplaced (an
    // unpatched texlab turns %c into "c"): fall back to the line's start.
    let byte_column: u32 = column.trim().parse().unwrap_or(1);
    anyhow::ensure!(line > 0, "SyncTeX lines start at 1");
    anyhow::ensure!(!file.is_empty(), "Missing TeX file");
    Ok(SourcePosition {
        file: PathBuf::from(file),
        line,
        column: 0,
        byte_column: byte_column.max(1),
    })
}

/// The command that tells the tab showing a PDF where Ctrl+clicks go, for a
/// launch with `--inverse-search` (`template`) and/or `--synctex-forward`
/// (`forward`). Each editor that shows a PDF names itself, as Zathura's `-x`
/// does per window; a forward search that names no editor goes back to the
/// default one (VimTeX), and a plain open leaves the tab's editor alone.
pub fn editor_command(template: Option<&str>, forward: bool) -> Result<Option<String>> {
    match template.map(str::trim) {
        Some(template) => {
            anyhow::ensure!(!template.is_empty(), "--inverse-search needs a command");
            // Commands are separated by ';', one per line.
            anyhow::ensure!(
                !template.contains([';', '\n']),
                "--inverse-search cannot contain ';' or a line break"
            );
            shlex::split(template).context("--inverse-search has unbalanced quotes")?;
            Ok(Some(format!("synctex_editor {template}")))
        }
        None if forward => Ok(Some("synctex_editor".into())),
        None => Ok(None),
    }
}

/// Run the configured editor command for `position`, without a shell.
/// Placeholders: `%{file}`, `%{line}`, `%{column}` (1-based character column)
/// and `%{byte_column}` (1-based byte column, Vim's `col()`).
pub fn open_in_editor(template: &str, position: &SourcePosition) -> Result<()> {
    let template = if template.trim().is_empty() {
        DEFAULT_INVERSE_COMMAND
    } else {
        template
    };
    let arguments =
        shlex::split(template).context("inverse_search_command has unbalanced quotes")?;
    let file = position.file.to_string_lossy();
    let arguments: Vec<String> = arguments
        .iter()
        .map(|argument| {
            argument
                .replace("%{file}", &file)
                .replace("%{line}", &position.line.to_string())
                .replace("%{column}", &position.column.to_string())
                .replace("%{byte_column}", &position.byte_column.to_string())
        })
        .collect();
    let (program, rest) = arguments
        .split_first()
        .context("inverse_search_command is empty")?;
    let mut child = std::process::Command::new(program)
        .args(rest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("Cannot run {program}"))?;
    // Reap the editor helper when it exits.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forward_search_without_a_pdf_shows_the_main_files_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let main = dir.join("paper.tex");
        let chapter = dir.join("intro.tex");
        std::fs::write(
            &main,
            "\\documentclass{article}\\begin{document}\\input{intro}\\end{document}",
        )
        .unwrap();
        std::fs::write(&chapter, "Hello.").unwrap();
        assert_eq!(pdf_for_source(&main), dir.join("paper.pdf"));
        assert_eq!(pdf_for_source(&chapter), dir.join("paper.pdf"));
    }

    #[test]
    fn line_ranges_cover_whole_lines() {
        let text = "one\ntwo\nthree\nfour";
        assert_eq!(line_range(text, 1, 1), (0, "one"));
        assert_eq!(line_range(text, 2, 3), (4, "two\nthree"));
        assert_eq!(line_range(text, 4, 9), (14, "four"));
    }

    #[test]
    fn live_inverse_finds_the_clicked_repeat() {
        let file = PathBuf::from("/paper/main.tex");
        let text = "Intro line.\nWe say hello world here.\n% note\nThen hello again, my friend.\n";
        let row = |y| crate::live::MapRow {
            page: 0,
            x: 72.,
            y,
            width: 400.,
            height: 10.,
        };
        let map = crate::live::SourceMap {
            files: [(file.clone(), text.to_string())].into(),
            units: vec![crate::live::MapUnit {
                file: file.clone(),
                first_line: 2,
                last_line: 4,
                rows: vec![row(100.), row(112.)],
            }],
        };
        let point = engine::InversePoint {
            page: 1,
            x: 100.,
            y_from_top: 115.,
            page_height_pt: 800.,
        };
        // The second "hello", clicked with its neighbours.
        let phrase = "Then hello again, my friend.";
        let position = live_inverse(&map, &point, Some((phrase.into(), 6))).unwrap();
        assert_eq!((position.line, position.byte_column), (4, 6));
        assert_eq!(position.file, file);
        // Without words, the clicked row's share of the unit.
        let position = live_inverse(&map, &point, None).unwrap();
        assert_eq!(position.line, 3);
    }

    #[test]
    fn a_missing_column_falls_back_to_the_line() {
        let position = parse_forward("5:c:/tmp/main.tex").unwrap();
        assert_eq!((position.line, position.byte_column), (5, 1));
        assert_eq!(parse_forward("5:82:/tmp/main.tex").unwrap().byte_column, 82);
        assert!(parse_forward("x:1:/tmp/main.tex").is_err());
    }

    #[test]
    fn each_editor_names_where_clicks_go() {
        let zed = "zeditor %{file}:%{line}:%{column}";
        assert_eq!(
            editor_command(Some(zed), true).unwrap().as_deref(),
            Some("synctex_editor zeditor %{file}:%{line}:%{column}")
        );
        // A forward search from an editor that names none (VimTeX) resets the tab.
        assert_eq!(
            editor_command(None, true).unwrap().as_deref(),
            Some("synctex_editor")
        );
        // A plain open leaves the tab's editor as it was.
        assert_eq!(editor_command(None, false).unwrap(), None);
        assert!(editor_command(Some("a; rm -rf x"), false).is_err());
        assert!(editor_command(Some("  "), false).is_err());
        assert!(editor_command(Some("zed 'unbalanced"), false).is_err());
    }

    fn word(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.into(),
            rect: Rect {
                x,
                y,
                width: 10. * text.chars().count() as f32,
                height: 10.,
            },
        }
    }

    #[test]
    fn click_context_joins_the_line_and_points_at_the_character() {
        let words = vec![
            word("Title", 0., 0.),
            word("the", 0., 20.),
            word("quick", 40., 20.),
            word("fox", 100., 20.),
            word("next", 0., 40.),
        ];
        // Third character of "quick".
        assert_eq!(click_context(&words, 2, 65.), ("the quick fox".into(), 6));
        assert_eq!(click_context(&words, 0, 1.), ("Title".into(), 0));
    }

    #[test]
    fn byte_columns_become_character_columns() {
        assert_eq!(character_column("abc", 1), 1);
        assert_eq!(character_column("abc", 3), 3);
        assert_eq!(character_column("héllo", 4), 3);
        assert_eq!(character_column("héllo", 3), 2);
        assert_eq!(character_column("ab", 99), 3);
    }

    #[test]
    fn forward_word_prefers_the_occurrence_with_matching_neighbours() {
        let page = Page {
            width: 600.,
            height: 800.,
            words: vec![
                word("the", 0., 100.),
                word("cat", 40., 100.),
                word("saw", 80., 100.),
                word("the", 120., 100.),
                word("dog.", 160., 100.),
                word("the", 0., 300.),
            ]
            .into(),
            links: vec![].into(),
        };
        let rect = Rect {
            x: 0.,
            y: 98.,
            width: 400.,
            height: 10.,
        };
        let hint = engine::ForwardWord {
            words: vec!["saw".into(), "the".into(), "dog".into()],
            selected: 1,
        };
        assert_eq!(best_word(&page, &rect, &hint), Some((3, 3)));
        assert_eq!(words_in(&page, &rect), Some((0, 4)));
    }

    #[test]
    fn a_cursor_after_a_word_means_that_word() {
        let line = "A bond with a 价值 value";
        // 1-based characters: "bond" is 3..=6, the space after it 7.
        assert_eq!(super::word_column(line, 7), 6);
        assert_eq!(super::word_column(line, 4), 4);
        // The space after the one-letter word "A".
        assert_eq!(super::word_column(line, 2), 1);
        // After "价值" (characters 15 and 16).
        assert_eq!(super::word_column(line, 17), 16);
        assert_eq!(super::word_column(line, 1), 1);
        assert_eq!(super::word_column(line, 99), 99);
    }

    #[test]
    fn latexmk_checksums_tell_an_unchanged_save() {
        let dir = std::env::temp_dir().join(format!("thinread-fdb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tex = dir.join("main.tex");
        std::fs::write(&tex, "Hello\n").unwrap();
        let digest = format!("{:x}", Md5::digest(b"Hello\n"));
        std::fs::write(
            dir.join("main.fdb_latexmk"),
            format!(
                "# Fdb version 4\n[\"pdflatex\"] 1 \"{}\" \"main.pdf\" \"main\" 1 0\n  \"main.tex\" 1 6 {digest} \"\"\n",
                tex.display()
            ),
        )
        .unwrap();
        let pdf = dir.join("main.pdf");
        assert!(super::latexmk_compiled_this(&pdf, &tex));
        std::fs::write(&tex, "Hello, edited\n").unwrap();
        assert!(!super::latexmk_compiled_this(&pdf, &tex));
        assert!(!super::latexmk_compiled_this(&dir.join("other.pdf"), &tex));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forward_arguments_keep_colons_in_paths() {
        let position = parse_forward("12:5:/tmp/a:b.tex").unwrap();
        assert_eq!(position.line, 12);
        assert_eq!(position.byte_column, 5);
        assert_eq!(position.file, PathBuf::from("/tmp/a:b.tex"));
        assert!(parse_forward("x:1:a.tex").is_err());
        assert!(parse_forward("3:1").is_err());
    }

    #[test]
    fn default_inverse_command_is_one_lua_chunk_then_quit() {
        let arguments = shlex::split(DEFAULT_INVERSE_COMMAND).unwrap();
        assert_eq!(arguments.len(), 6);
        assert_eq!(arguments[..3], ["nvim", "--headless", "-c"]);
        assert_eq!(arguments[4..], ["-c", "qa!"]);
        let lua = &arguments[3];
        assert!(lua.starts_with("lua pcall(function() "));
        for placeholder in ["%{line}", "%{byte_column}", "[==[%{file}]==]"] {
            assert_eq!(lua.matches(placeholder).count(), 1, "{placeholder}");
        }
        // Preference values end at " #".
        assert!(!DEFAULT_INVERSE_COMMAND.contains(" #"));
    }
}
