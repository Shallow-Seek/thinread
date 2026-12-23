use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// UTF-8 storage with UTF-16 ranges at the platform input boundary.
#[derive(Default, Debug)]
pub struct TextBuffer {
    pub text: String,
    pub selection: Range<usize>,
    pub marked: Option<Range<usize>>,
    /// Keep line breaks (the Ask AI and highlight note prompts); other prompts turn them into
    /// spaces.
    pub multiline: bool,
    /// The cursor is at the start of `selection`, not its end (a selection
    /// made leftwards with Shift or the mouse).
    pub reversed: bool,
}

impl TextBuffer {
    pub fn from_utf16(&self, range: Range<usize>) -> Range<usize> {
        utf16_offset(&self.text, range.start)..utf16_offset(&self.text, range.end)
    }
    pub fn to_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.text[..range.start].encode_utf16().count()
            ..self.text[..range.end].encode_utf16().count()
    }
    pub fn replace(&mut self, range: Option<Range<usize>>, text: &str, marked: bool) -> usize {
        let range = range
            .map(|r| self.from_utf16(r))
            .or(self.marked.clone())
            .unwrap_or(self.selection.clone());
        let text = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.replace(['\n', '\r'], " ")
        };
        self.text.replace_range(range.clone(), &text);
        let end = range.start + text.len();
        self.selection = end..end;
        self.reversed = false;
        self.marked = (marked && !text.is_empty()).then_some(range.start..end);
        range.start
    }
    pub fn backspace(&mut self) {
        if self.selection.is_empty() {
            self.selection.start = self.previous_boundary(self.selection.start);
        }
        self.replace(None, "", false);
    }
    pub fn delete(&mut self) {
        if self.selection.is_empty() {
            self.selection.end = self.next_boundary(self.selection.end);
        }
        self.replace(None, "", false);
    }
    pub fn move_cursor(&mut self, right: bool) {
        let offset = if !self.selection.is_empty() {
            if right {
                self.selection.end
            } else {
                self.selection.start
            }
        } else if right {
            self.next_boundary(self.selection.end)
        } else {
            self.previous_boundary(self.selection.start)
        };
        self.set_cursor(offset, false);
    }
    /// Move the cursor to the line above or below, keeping its column (in
    /// characters) where the line is long enough. False on the first or
    /// last line.
    pub fn move_line(&mut self, up: bool, extend: bool) -> bool {
        let cursor = self.head();
        let start = self.text[..cursor].rfind('\n').map_or(0, |i| i + 1);
        let column = self.text[start..cursor].chars().count();
        let target = if up {
            if start == 0 {
                return false;
            }
            self.text[..start - 1].rfind('\n').map_or(0, |i| i + 1)
        } else {
            match self.text[cursor..].find('\n') {
                Some(i) => cursor + i + 1,
                None => return false,
            }
        };
        let end = self.text[target..]
            .find('\n')
            .map_or(self.text.len(), |i| target + i);
        let offset = self.text[target..end]
            .char_indices()
            .nth(column)
            .map_or(end, |(i, _)| target + i);
        self.set_cursor(offset, extend);
        true
    }
    /// Where the cursor is: the moving end of the selection.
    pub fn head(&self) -> usize {
        if self.reversed {
            self.selection.start
        } else {
            self.selection.end
        }
    }
    /// The fixed end of the selection.
    pub fn anchor(&self) -> usize {
        if self.reversed {
            self.selection.end
        } else {
            self.selection.start
        }
    }
    /// Put the cursor at `offset`; with `extend`, keep the anchor and select
    /// what lies between.
    pub fn set_cursor(&mut self, offset: usize, extend: bool) {
        let offset = offset.min(self.text.len());
        let anchor = if extend { self.anchor() } else { offset };
        self.selection = anchor.min(offset)..anchor.max(offset);
        self.reversed = offset < anchor;
        self.marked = None;
    }
    pub fn select_all(&mut self) {
        self.selection = 0..self.text.len();
        self.reversed = false;
        self.marked = None;
    }
    /// Left or right by a grapheme, or with `word` to the edge of a word;
    /// with `extend`, grow the selection.
    pub fn step(&mut self, right: bool, word: bool, extend: bool) {
        if !extend && !word && !self.selection.is_empty() {
            return self.move_cursor(right);
        }
        let head = self.head();
        let offset = match (right, word) {
            (true, true) => self.word_end(head),
            (false, true) => self.word_start(head),
            (true, false) => self.next_boundary(head),
            (false, false) => self.previous_boundary(head),
        };
        self.set_cursor(offset, extend);
    }
    /// Home or End: the start or end of the cursor's line, or of the whole
    /// text with `whole`.
    pub fn line_edge(&mut self, end: bool, whole: bool, extend: bool) {
        let head = self.head();
        let offset = match (end, whole) {
            (false, true) => 0,
            (true, true) => self.text.len(),
            (false, false) => self.text[..head].rfind('\n').map_or(0, |i| i + 1),
            (true, false) => self.text[head..]
                .find('\n')
                .map_or(self.text.len(), |i| head + i),
        };
        self.set_cursor(offset, extend);
    }
    /// Ctrl+Backspace: delete back to the start of the word.
    pub fn delete_word(&mut self) {
        if self.selection.is_empty() {
            self.selection.start = self.word_start(self.selection.start);
        }
        self.replace(None, "", false);
    }
    /// Select the word (or run of spaces or punctuation) around `offset`.
    pub fn select_word_at(&mut self, offset: usize) {
        let offset = offset.min(self.text.len());
        let class = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        let Some(c) = self.text[offset..]
            .chars()
            .next()
            .or_else(|| self.text[..offset].chars().next_back())
        else {
            return;
        };
        let kind = class(c);
        let start = self.text[..offset]
            .char_indices()
            .rev()
            .take_while(|(_, c)| class(*c) == kind)
            .last()
            .map_or(offset, |(i, _)| i);
        let end = self.text[offset..]
            .char_indices()
            .find(|(_, c)| class(*c) != kind)
            .map_or(self.text.len(), |(i, _)| offset + i);
        self.selection = start..end;
        self.reversed = false;
        self.marked = None;
    }
    fn word_start(&self, offset: usize) -> usize {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let before = &self.text[..offset];
        let trimmed = before.trim_end_matches(|c: char| !word(c));
        trimmed
            .char_indices()
            .rev()
            .take_while(|(_, c)| word(*c))
            .last()
            .map_or(trimmed.len(), |(i, _)| i)
    }
    fn word_end(&self, offset: usize) -> usize {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let after = &self.text[offset..];
        let skip = after.find(word).unwrap_or(after.len());
        let rest = &after[skip..];
        offset + skip + rest.find(|c: char| !word(c)).unwrap_or(rest.len())
    }
    fn previous_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .take_while(|index| *index < offset)
            .last()
            .unwrap_or(0)
    }
    fn next_boundary(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|index| *index > offset)
            .unwrap_or(self.text.len())
    }
}

fn utf16_offset(text: &str, target: usize) -> usize {
    let mut offset = 0;
    for (byte, character) in text.char_indices() {
        if offset >= target {
            return byte;
        }
        offset += character.len_utf16();
        if offset > target {
            return byte;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    #[test]
    fn multiline_keeps_breaks_and_moves_between_lines() {
        let mut one = TextBuffer::default();
        one.replace(None, "a\nb", false);
        assert_eq!(one.text, "a b");
        let mut text = TextBuffer {
            multiline: true,
            ..Default::default()
        };
        text.replace(None, "abcd\r\nx\nwxyz", false);
        assert_eq!(text.text, "abcd\nx\nwxyz");
        text.selection = 3..3; // abc|d
        assert!(!text.move_line(true, false));
        assert!(text.move_line(false, false)); // x| (a short line: its end)
        assert_eq!(text.selection, 6..6);
        assert!(text.move_line(false, false)); // w|xyz: column 1, as on the line above
        assert_eq!(text.selection, 8..8);
        assert!(!text.move_line(false, false));
        assert!(text.move_line(true, false));
        assert!(text.move_line(true, false));
        assert_eq!(text.selection, 1..1); // a|bcd
    }

    use super::*;
    #[test]
    fn navigation_and_deletion_keep_extended_graphemes_whole() {
        for cluster in ["e\u{301}", "👩🏽‍💻", "🇹🇭", "ก้"] {
            let mut input = TextBuffer::default();
            input.replace(None, &format!("a{cluster}z"), false);
            input.move_cursor(false);
            input.move_cursor(false);
            assert_eq!(input.selection, 1..1);
            input.move_cursor(true);
            assert_eq!(input.selection, 1 + cluster.len()..1 + cluster.len());
            input.backspace();
            assert_eq!(input.text, "az");
            input.replace(None, cluster, false);
            input.move_cursor(false);
            input.delete();
            assert_eq!(input.text, "az");
        }
    }
    #[test]
    fn shift_word_and_line_motions() {
        let mut input = TextBuffer {
            multiline: true,
            ..Default::default()
        };
        input.replace(None, "one two, three\nfour", false);
        input.set_cursor(8, false); // after the comma
        input.step(false, true, false);
        assert_eq!(input.selection, 4..4); // |two
        input.step(true, true, true);
        assert_eq!((input.selection.clone(), input.reversed), (4..7, false));
        input.set_cursor(4, false);
        input.step(false, false, true);
        input.step(false, false, true);
        assert_eq!((input.selection.clone(), input.reversed), (2..4, true));
        assert_eq!(input.head(), 2);
        input.line_edge(true, false, false);
        assert_eq!(input.selection, 14..14);
        input.line_edge(false, false, true);
        assert_eq!((input.selection.clone(), input.reversed), (0..14, true));
        input.set_cursor(14, false);
        input.delete_word();
        assert_eq!(input.text, "one two, \nfour");
        input.select_word_at(5);
        assert_eq!(input.selection, 4..7);
        assert!(input.move_line(false, true));
        assert_eq!(input.anchor(), 4);
    }
    #[test]
    fn arrows_collapse_selection_to_its_edges() {
        let mut input = TextBuffer::default();
        input.replace(None, "abcd", false);
        input.selection = 1..3;
        input.move_cursor(false);
        assert_eq!(input.selection, 1..1);
        input.selection = 1..3;
        input.move_cursor(true);
        assert_eq!(input.selection, 3..3);
    }
}
