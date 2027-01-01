//! What an assistant is told about a book besides its text: the sections a
//! question is about, and a file with the table of contents and the reader's
//! highlights. The text itself is in a file of its own (`ask::book_text`): it
//! never changes, is searched rather than read, and some books have none.

use crate::document::{Document, Outline, Rect, Word};
use crate::selection::Endpoint;
use crate::state::Highlight;
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Text above a heading that is less than this many characters is taken for a
/// running header: the section before ends on the page before.
const RUNNING_HEADER: usize = 60;

/// A section a question is about, as a request has it. Pages count from 1.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Section {
    pub title: String,
    pub page: usize,
    pub last_page: usize,
}

/// Where on a page a question's subject begins.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub page: usize,
    /// The first word, if the page has text there.
    pub word: Option<usize>,
    /// The height on the page, from its top.
    pub line: f32,
}

impl Place {
    /// Where selected text (from `start`), an `area` or else the page itself
    /// begins. For a page it is a quarter of the way down, as for the heading
    /// shown as being read: a section that starts at its top counts.
    pub fn new(doc: &Document, page: usize, start: Option<Endpoint>, area: Option<Rect>) -> Self {
        let words: &[Word] = doc.pages.get(page).map_or(&[], |page| &page.words);
        let height = doc.pages.get(page).map_or(0., |page| page.height);
        let line = match (start, area) {
            (Some(start), _) => words
                .get(start.word)
                .map_or(0., |word| word.rect.y + word.rect.height),
            (None, Some(area)) => area.y + area.height / 2.,
            (None, None) => 0.25 * height,
        };
        let word = match (start, area) {
            (Some(start), _) => Some(start.word),
            (None, Some(area)) => words.iter().position(|word| {
                let (x, y) = (
                    word.rect.x + word.rect.width / 2.,
                    word.rect.y + word.rect.height / 2.,
                );
                x >= area.x && x <= area.x + area.width && y >= area.y && y <= area.y + area.height
            }),
            (None, None) => words
                .iter()
                .position(|word| word.rect.y + word.rect.height > line),
        };
        Self { page, word, line }
    }
}

/// An outline entry with its extent, pages counted from 0.
struct Entry<'a> {
    outline: &'a Outline,
    /// The word of its page the section begins with; 0 without text.
    word: usize,
    last_page: usize,
    /// Characters in the section, when the whole book's text is known.
    size: Option<usize>,
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The word of the page a heading begins with. Its title is looked for first,
/// because in two columns a height alone does not tell what comes before it.
fn heading_word(entry: &Outline, words: &[Word]) -> usize {
    let plain = |text: &str| -> Vec<char> {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let height = entry.position.map_or(0., |[_, y]| y);
    let title = plain(&entry.title);
    if title.len() > 1 {
        let (mut text, mut owners) = (Vec::new(), Vec::new());
        for (index, word) in words.iter().enumerate() {
            let letters = plain(&word.text);
            owners.extend(std::iter::repeat_n(index, letters.len()));
            text.extend(letters);
        }
        let found = text
            .windows(title.len())
            .enumerate()
            .filter(|(at, window)| {
                let starts_word = *at == 0 || owners[*at] != owners[at - 1];
                starts_word && *window == title
            })
            .map(|(at, _)| owners[at]);
        let away = |&word: &usize| (words[word].rect.y - height).abs();
        if let Some(word) = found.min_by(|a, b| away(a).total_cmp(&away(b))) {
            return word;
        }
    }
    words
        .iter()
        .position(|word| word.rect.y + word.rect.height > height)
        .unwrap_or(words.len())
}

fn characters(words: &[Word]) -> usize {
    words.iter().map(|word| word.text.chars().count()).sum()
}

fn entries(doc: &Document) -> Vec<Entry<'_>> {
    let words = |page: usize| -> &[Word] { doc.pages.get(page).map_or(&[], |page| &page.words) };
    let complete = (0..doc.pages.len()).all(|page| doc.text_ready(page));
    // Characters before each page.
    let mut before = vec![0];
    for page in 0..doc.pages.len() {
        before.push(before[page] + characters(words(page)));
    }
    let total = before[doc.pages.len()];
    let starts: Vec<usize> = doc
        .outline
        .iter()
        .map(|entry| heading_word(entry, words(entry.page)))
        .collect();
    let offset = |index: usize| {
        let page = doc.outline[index].page;
        before[page] + characters(&words(page)[..starts[index]])
    };
    doc.outline
        .iter()
        .enumerate()
        .map(|(index, outline)| {
            let next = (index + 1..doc.outline.len()).find(|&next| {
                let entry = &doc.outline[next];
                entry.depth <= outline.depth && entry.page >= outline.page
            });
            let last_page = next.map_or(doc.pages.len().saturating_sub(1), |next| {
                let entry = &doc.outline[next];
                let begins_page = if words(entry.page).is_empty() {
                    let height = doc.pages.get(entry.page).map_or(0., |page| page.height);
                    entry.position.is_none_or(|[_, y]| y < 0.15 * height)
                } else {
                    characters(&words(entry.page)[..starts[next]]) < RUNNING_HEADER
                };
                entry.page.saturating_sub(usize::from(begins_page))
            });
            let end = next.map_or(total, offset);
            Entry {
                outline,
                word: starts[index],
                last_page: last_page.max(outline.page),
                size: (complete && total > 0).then(|| end.saturating_sub(offset(index))),
            }
        })
        .collect()
}

/// The sections `place` is in, from the chapter down to the smallest. Empty
/// for a book with no outline, or before its first heading.
pub fn location(doc: &Document, place: Place) -> Vec<Section> {
    let entries = entries(doc);
    let begun = |entry: &Entry| {
        let heading = entry.outline;
        heading.page < place.page
            || (heading.page == place.page
                && match place.word {
                    Some(word) => entry.word <= word,
                    None => heading.position.is_none_or(|[_, y]| y <= place.line),
                })
    };
    let mut at = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| begun(entry))
        .max_by_key(|(_, entry)| (entry.outline.page, entry.word))
        .map(|(index, _)| index);
    let mut sections = Vec::new();
    while let Some(index) = at {
        let entry = &entries[index];
        sections.push(Section {
            title: one_line(&entry.outline.title),
            page: entry.outline.page + 1,
            last_page: entry.last_page + 1,
        });
        at = crate::outline::parent(&doc.outline, index);
    }
    sections.reverse();
    sections
}

fn pages(first: usize, last: usize) -> String {
    if first == last {
        format!("p. {first}")
    } else {
        format!("pp. {first}–{last}")
    }
}

/// About how much text: 0 is not said, and the rest is rounded.
fn size(characters: usize) -> Option<String> {
    let step = match characters {
        0 => return None,
        1..1_000 => 100,
        1_000..10_000 => 500,
        _ => 1_000,
    };
    let rounded = (characters.div_ceil(step) * step).to_string();
    let digits = rounded.len();
    let grouped: String = rounded
        .char_indices()
        .flat_map(|(index, digit)| {
            let comma = index > 0 && (digits - index) % 3 == 0;
            comma.then_some(',').into_iter().chain([digit])
        })
        .collect();
    Some(format!("about {grouped} characters"))
}

/// `p. 68, lines 4–6`: the lines of the page's text a highlight covers, as
/// the text file numbers them. Only the page when it covers none.
fn lines_of(highlight: &Highlight, words: &[Word]) -> (usize, String) {
    let page = highlight.page + 1;
    let covered = |word: &Word| {
        let (x, y) = (
            word.rect.x + word.rect.width / 2.,
            word.rect.y + word.rect.height / 2.,
        );
        highlight.rects.iter().any(|rect| {
            x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
        })
    };
    let lines: Vec<usize> = crate::selection::lines(words)
        .into_iter()
        .enumerate()
        .filter(|(_, line)| words[line.clone()].iter().any(covered))
        .map(|(index, _)| index + 1)
        .collect();
    match (lines.first(), lines.last()) {
        (Some(first), Some(last)) if first == last => (*first, format!("p. {page}, line {first}")),
        (Some(first), Some(last)) => (*first, format!("p. {page}, lines {first}–{last}")),
        _ => (0, format!("p. {page}")),
    }
}

/// The file's contents; none for a book with neither an outline nor
/// highlights. The text of the highlighted pages has to be loaded.
fn contents(doc: &Document, file: &Path, highlights: &[Vec<Highlight>]) -> Option<String> {
    if doc.outline.is_empty() && highlights.is_empty() {
        return None;
    }
    let mut text = format!(
        "# {}\n\nPages count from 1, as in the text file, and need not match the printed numbers.\n",
        file.file_name().unwrap_or_default().to_string_lossy()
    );
    if !doc.outline.is_empty() {
        text.push_str("\n## Contents\n\n");
        for entry in entries(doc) {
            let extent = std::iter::once(pages(entry.outline.page + 1, entry.last_page + 1))
                .chain(entry.size.and_then(size))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!(
                "{}- {} ({extent})\n",
                "  ".repeat(entry.outline.depth),
                one_line(&entry.outline.title)
            ));
        }
    }
    if !highlights.is_empty() {
        text.push_str(
            "\n## The reader's highlights and notes\n\nThe type is a letter the reader chose.\n\n",
        );
        let mut items: Vec<_> = highlights
            .iter()
            .filter_map(|parts| {
                let first = parts.first()?;
                let places: Vec<_> = parts
                    .iter()
                    .map(|part| {
                        let words = doc.pages.get(part.page).map_or(&[][..], |page| &page.words);
                        lines_of(part, words)
                    })
                    .collect();
                let order = (first.page, places[0].0);
                let places = places.into_iter().map(|(_, place)| place);
                let quote = parts.iter().map(|part| part.text.as_str());
                let mut item = format!(
                    "- [{}] (type {}) “{}”\n",
                    places.collect::<Vec<_>>().join("; "),
                    first.kind,
                    one_line(&quote.collect::<Vec<_>>().join(" "))
                );
                let mut notes: Vec<&str> = Vec::new();
                for note in parts.iter().filter_map(|part| part.note.as_deref()) {
                    if !note.trim().is_empty() && !notes.contains(&note) {
                        notes.push(note);
                    }
                }
                for note in notes {
                    item.push_str(&format!("  Note: {}\n", one_line(note)));
                }
                Some((order, item))
            })
            .collect();
        items.sort_by_key(|(order, _)| *order);
        text.extend(items.into_iter().map(|(_, item)| item));
    }
    Some(text)
}

/// Write the table of contents and the highlights to a file in `dir`, anew for
/// each question because highlights change. None when the book has neither.
pub fn write(
    doc: &Document,
    highlights: &[Vec<Highlight>],
    dir: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Option<PathBuf>> {
    for part in highlights.iter().flatten() {
        if part.page < doc.pages.len() {
            doc.ensure_pages_text(part.page..part.page + 1, cancel)?;
        }
    }
    let path = dir.join(format!("book-{}.notes.md", doc.id));
    let Some(text) = contents(doc, &doc.path, highlights) else {
        let _ = std::fs::remove_file(&path);
        return Ok(None);
    };
    let partial = dir.join(format!("book-{}.notes.{}.part", doc.id, std::process::id()));
    std::fs::write(&partial, text)
        .and_then(|()| std::fs::rename(&partial, &path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })
        .with_context(|| format!("Cannot write {}", path.display()))?;
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32) -> Word {
        let rect = Rect {
            x,
            y,
            width: 40.,
            height: 10.,
        };
        Word {
            text: text.into(),
            rect,
        }
    }

    fn heading(title: &str, y: f32) -> Outline {
        Outline {
            title: title.into(),
            page: 0,
            depth: 0,
            position: Some([0., y]),
        }
    }

    #[test]
    fn a_heading_is_found_by_its_title_in_the_other_column() {
        let words = [
            word("Left", 0., 20.),
            word("text", 0., 400.),
            word("2", 300., 50.),
            word("On", 320., 50.),
            word("Time", 360., 50.),
            word("right", 300., 70.),
        ];
        assert_eq!(heading_word(&heading("2 On  Time", 45.), &words), 2);
        // Without its title on the page, the height decides.
        assert_eq!(heading_word(&heading("Missing", 300.), &words), 1);
        assert_eq!(heading_word(&heading("Missing", 900.), &words), words.len());
        assert_eq!(heading_word(&heading("Missing", 0.), &[]), 0);
    }

    #[test]
    fn a_title_named_twice_is_the_one_at_the_height() {
        let words = [
            word("Results", 0., 10.),
            word("text", 0., 200.),
            word("Results", 0., 500.),
        ];
        assert_eq!(heading_word(&heading("Results", 495.), &words), 2);
    }

    #[test]
    fn sizes_are_round() {
        assert_eq!(size(0), None);
        assert_eq!(size(120).unwrap(), "about 200 characters");
        assert_eq!(size(6_100).unwrap(), "about 6,500 characters");
        assert_eq!(size(1_234_500).unwrap(), "about 1,235,000 characters");
    }

    #[test]
    fn highlights_name_the_lines_they_cover() {
        let words = [word("a", 0., 0.), word("b", 0., 20.), word("c", 0., 40.)];
        let highlight = |y: f32, height: f32| Highlight {
            meta: Default::default(),
            page: 6,
            text: "b c".into(),
            kind: 'h',
            note: None,
            rects: vec![Rect {
                x: 0.,
                y,
                width: 100.,
                height,
            }],
        };
        assert_eq!(lines_of(&highlight(18., 34.), &words).1, "p. 7, lines 2–3");
        assert_eq!(lines_of(&highlight(18., 14.), &words).1, "p. 7, line 2");
        assert_eq!(lines_of(&highlight(200., 14.), &words).1, "p. 7");
    }
}
