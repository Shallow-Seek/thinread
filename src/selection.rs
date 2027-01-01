//! Page-aware text selections and logical highlights across lazy native pages.
use crate::{
    document::{Document, Rect, Word},
    state::{AnnotationMeta, Highlight},
};
use anyhow::{Result, ensure};
use std::{
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Endpoint {
    pub page: usize,
    pub word: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub anchor: Endpoint,
    pub focus: Endpoint,
}
/// A passage to show on a page, as `--words` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passage {
    /// Some words (see `Span::words`).
    Words(Span),
    /// Whole lines, `L7-12` or `L7`. All count from 0 here.
    Lines {
        page: usize,
        first: usize,
        last: usize,
    },
}
impl Passage {
    /// `page` counts from 1, as the lines in `text` do.
    pub fn parse(page: usize, text: &str) -> Result<Self> {
        let Some(lines) = text.strip_prefix('L') else {
            return Span::from_words(page, text).map(Self::Words);
        };
        let number = |text: &str| -> Option<usize> { text.parse::<usize>().ok()?.checked_sub(1) };
        let parse = || {
            let (first, last) = lines.split_once('-').unwrap_or((lines, lines));
            let (first, last) = (number(first)?, number(last)?);
            let page = page.checked_sub(1)?;
            (first <= last).then_some(Self::Lines { page, first, last })
        };
        parse().ok_or_else(|| anyhow::anyhow!("Expected lines such as L7-12"))
    }
    /// The words it stands for. Lines after the last one are left out.
    pub fn span(self, doc: &Document, cancel: &AtomicBool) -> Result<Span> {
        let (page, first, last) = match self {
            Self::Words(span) => return Ok(span),
            Self::Lines { page, first, last } => (page, first, last),
        };
        ensure!(page < doc.pages.len(), "The document has no such page");
        doc.ensure_pages_text(page..page + 1, cancel)?;
        let lines = lines(&doc.pages[page].words);
        ensure!(first < lines.len(), "The page has no such line");
        let end = lines[last.min(lines.len() - 1)].end;
        Ok(Span {
            anchor: Endpoint {
                page,
                word: lines[first].start,
            },
            focus: Endpoint {
                page,
                word: end - 1,
            },
        })
    }
}
/// The text lines of a page as ranges of its words: a word starts a new line
/// when its middle lies above or below the line so far.
pub fn lines(words: &[Word]) -> Vec<Range<usize>> {
    let mut lines: Vec<Range<usize>> = Vec::new();
    let mut line = Rect::default();
    for (index, word) in words.iter().enumerate() {
        let middle = word.rect.y + word.rect.height / 2.;
        match lines.last_mut() {
            Some(range) if middle >= line.y && middle <= line.y + line.height => {
                line = line.union(&word.rect);
                range.end = index + 1;
            }
            _ => {
                line = word.rect;
                lines.push(index..index + 1);
            }
        }
    }
    lines
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub page: usize,
    pub text: String,
    pub rects: Vec<Rect>,
}
impl Span {
    /// The place of the selection as `--words` and an Ask AI request have it:
    /// `120-240`, or `120-24.15` when it ends on word 15 of page 24. Pages and
    /// words count from 1; the first page is given beside it.
    pub fn words(self) -> String {
        let (first, last) = self.endpoints();
        let (start, end) = (first.word + 1, last.word + 1);
        if first.page == last.page {
            format!("{start}-{end}")
        } else {
            format!("{start}-{}.{end}", last.page + 1)
        }
    }
    /// The selection `words` stands for, on `page` (counted from 1).
    pub fn from_words(page: usize, words: &str) -> Result<Self> {
        let number = |text: &str| -> Option<usize> { text.parse::<usize>().ok()?.checked_sub(1) };
        let parse = || {
            let page = page.checked_sub(1)?;
            let (start, end) = words.split_once('-')?;
            let (last_page, end) = match end.split_once('.') {
                Some((last_page, end)) => (number(last_page)?, end),
                None => (page, end),
            };
            let anchor = Endpoint {
                page,
                word: number(start)?,
            };
            let focus = Endpoint {
                page: last_page,
                word: number(end)?,
            };
            (anchor <= focus).then_some(Self { anchor, focus })
        };
        parse().ok_or_else(|| {
            anyhow::anyhow!("Expected words such as 120-240, or 120-24.15 to end on page 24")
        })
    }
    pub fn endpoints(self) -> (Endpoint, Endpoint) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
    pub fn range(self, page: usize, count: usize) -> Option<Range<usize>> {
        let (first, last) = self.endpoints();
        if page < first.page || page > last.page || count == 0 {
            return None;
        }
        let start = if page == first.page {
            first.word.min(count)
        } else {
            0
        };
        let end = if page == last.page {
            last.word.saturating_add(1).min(count)
        } else {
            count
        };
        (start < end).then_some(start..end)
    }
    pub fn cached(self, doc: &Document) -> Option<Vec<Fragment>> {
        let (first, last) = self.endpoints();
        let pages = doc.pages.get(first.page..=last.page)?;
        if pages.iter().any(|page| !page.words.ready()) {
            return None;
        }
        if first.word >= pages.first()?.words.len() || last.word >= pages.last()?.words.len() {
            return None;
        }
        Some(
            pages
                .iter()
                .enumerate()
                .filter_map(|(offset, page)| {
                    let index = first.page + offset;
                    let range = self.range(index, page.words.len())?;
                    let words = &page.words[range];
                    Some(Fragment {
                        page: index,
                        text: crate::document::join_words(
                            words.iter().map(|word| word.text.as_str()),
                        ),
                        rects: words.iter().map(|word| word.rect).collect(),
                    })
                })
                .collect(),
        )
    }
    pub fn extract(self, doc: &Document, cancel: &AtomicBool) -> Result<Vec<Fragment>> {
        ensure!(!cancel.load(Ordering::Relaxed), "Selection cancelled");
        if let Some(fragments) = self.cached(doc) {
            return Ok(fragments);
        }
        let (first, last) = self.endpoints();
        ensure!(
            last.page < doc.pages.len(),
            "Selection page is outside the document"
        );
        ensure!(
            crate::reload::Revision::read(&doc.path)? == doc.revision,
            "Document changed before selected text loaded; select it again"
        );
        doc.ensure_pages_text(first.page..last.page + 1, cancel)?;
        ensure!(!cancel.load(Ordering::Relaxed), "Selection cancelled");
        ensure!(
            crate::reload::Revision::read(&doc.path)? == doc.revision,
            "Document changed while selected text loaded; select it again"
        );
        self.cached(doc)
            .ok_or_else(|| anyhow::anyhow!("Selection endpoints are outside the page text"))
    }
}
pub fn text(fragments: &[Fragment]) -> String {
    let mut text = String::new();
    let mut previous = None;
    for fragment in fragments {
        if let Some(page) = previous {
            for _ in page..fragment.page {
                text.push('\n');
            }
        }
        text.push_str(&fragment.text);
        previous = Some(fragment.page);
    }
    text
}
/// Whether a selection covers the same lines as a logical highlight's parts.
/// Compares line boxes, as imported highlights may not store word rectangles.
pub fn matches_highlight(fragments: &[Fragment], parts: &[&Highlight]) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() < 1.;
    fragments.len() == parts.len()
        && fragments.iter().all(|fragment| {
            let selected = crate::highlight::line_boxes(&fragment.rects);
            parts.iter().any(|part| {
                let marked = crate::highlight::line_boxes(&part.rects);
                part.page == fragment.page
                    && selected.len() == marked.len()
                    && selected.iter().zip(&marked).all(|(a, b)| {
                        near(a.x, b.x)
                            && near(a.y, b.y)
                            && near(a.width, b.width)
                            && near(a.height, b.height)
                    })
            })
        })
}
/// The topmost highlight that holds every selected word, on all its pages.
pub fn containing_highlight(fragments: &[Fragment], highlights: &[Highlight]) -> Option<usize> {
    if fragments.iter().all(|fragment| fragment.rects.is_empty()) {
        return None;
    }
    highlights.iter().rposition(|highlight| {
        let parts: Vec<&Highlight> = match &highlight.meta.group {
            Some(group) => highlights
                .iter()
                .filter(|part| part.meta.group.as_ref() == Some(group))
                .collect(),
            None => vec![highlight],
        };
        fragments.iter().all(|fragment| {
            fragment.rects.iter().all(|word| {
                let (x, y) = (word.x + word.width / 2., word.y + word.height / 2.);
                parts
                    .iter()
                    .filter(|part| part.page == fragment.page)
                    .flat_map(|part| &part.rects)
                    .any(|area| {
                        x >= area.x
                            && x <= area.x + area.width
                            && y >= area.y
                            && y <= area.y + area.height
                    })
            })
        })
    })
}
pub fn highlights(fragments: Vec<Fragment>, kind: char, note: Option<String>) -> Vec<Highlight> {
    let parent = AnnotationMeta::new();
    let grouped = fragments.len() > 1;
    fragments
        .into_iter()
        .map(|fragment| {
            let mut meta = parent.clone();
            if grouped {
                meta.group = Some(parent.uuid.clone());
                meta.uuid =
                    AnnotationMeta::stable(&parent.uuid, &serde_json::json!(fragment.page)).uuid;
            }
            Highlight {
                meta,
                page: fragment.page,
                text: fragment.text,
                rects: fragment.rects,
                kind,
                note: note.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_goes_to_the_highlight_holding_the_whole_selection() {
        let words = |page, range: Range<usize>| Fragment {
            page,
            text: String::new(),
            rects: range
                .map(|word| Rect {
                    x: word as f32 * 20.,
                    y: 10.,
                    width: 15.,
                    height: 10.,
                })
                .collect(),
        };
        let noted = highlights(
            vec![words(1, 5..9), words(2, 0..3)],
            'b',
            Some("why?".into()),
        );
        assert!(
            noted
                .iter()
                .all(|part| part.kind == 'b' && part.note.as_deref() == Some("why?"))
        );
        // Inside one part, and across both pages of the same highlight.
        assert_eq!(containing_highlight(&[words(1, 6..8)], &noted), Some(1));
        let both = [words(1, 7..9), words(2, 0..2)];
        assert_eq!(containing_highlight(&both, &noted), Some(1));
        // Reaching outside it, elsewhere, or empty: not that highlight.
        for other in [
            words(1, 4..8),
            words(2, 2..4),
            words(3, 0..1),
            words(1, 0..0),
        ] {
            assert_eq!(containing_highlight(&[other], &noted), None);
        }
    }

    #[test]
    fn lines_are_a_passage_too() {
        let lines = |first, last| Passage::Lines {
            page: 22,
            first,
            last,
        };
        assert_eq!(Passage::parse(23, "L7-12").unwrap(), lines(6, 11));
        assert_eq!(Passage::parse(23, "L7").unwrap(), lines(6, 6));
        let words = Span::from_words(23, "7-12").unwrap();
        assert_eq!(Passage::parse(23, "7-12").unwrap(), Passage::Words(words));
        for wrong in ["L", "L0", "L9-3", "L1-", "Lx", "L1-2.3"] {
            assert!(Passage::parse(23, wrong).is_err(), "{wrong}");
        }
    }
    #[test]
    fn the_words_of_a_selection_lead_back_to_it() {
        let at = |page, word| Endpoint { page, word };
        let span = |anchor, focus| Span { anchor, focus };
        let one_page = span(at(22, 119), at(22, 239));
        assert_eq!(one_page.words(), "120-240");
        assert_eq!(span(at(22, 239), at(22, 119)).words(), "120-240");
        assert_eq!(Span::from_words(23, "120-240").unwrap(), one_page);
        let two_pages = span(at(22, 119), at(23, 14));
        assert_eq!(two_pages.words(), "120-24.15");
        assert_eq!(Span::from_words(23, "120-24.15").unwrap(), two_pages);
        for wrong in ["", "5", "0-3", "9-3", "1-22.5", "1-x", "1-24.0", "-1-3"] {
            assert!(Span::from_words(23, wrong).is_err(), "{wrong}");
        }
        assert!(Span::from_words(0, "1-2").is_err());
    }
}
