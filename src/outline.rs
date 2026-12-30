//! Outline visibility preserves document hierarchy while filtering and folding sections.
use crate::document::Outline;
use std::collections::BTreeSet;

/// Only branches can be folded; leaves remain visible when a parent is opened.
pub fn collapsed_branches(entries: &[Outline]) -> BTreeSet<usize> {
    entries
        .windows(2)
        .enumerate()
        .filter_map(|(index, pair)| (pair[1].depth > pair[0].depth).then_some(index))
        .collect()
}

/// Whether a title holds the filter's characters, in order.
pub fn matches(title: &str, filter: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    let mut terms = filter.chars();
    let mut next = terms.next();
    for ch in title.to_lowercase().chars() {
        if next == Some(ch) {
            next = terms.next();
        }
    }
    next.is_none()
}

pub fn visible(
    entries: &[Outline],
    collapsed: &BTreeSet<usize>,
    filter: &str,
    flat: bool,
) -> Vec<usize> {
    let filter = filter.trim();
    let mut ancestors: Vec<usize> = vec![];
    let mut included = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        while ancestors
            .last()
            .is_some_and(|&i| entries[i].depth >= entry.depth)
        {
            ancestors.pop();
        }
        if !filter.is_empty() {
            if matches(&entry.title, filter) {
                included.insert(index);
                included.extend(ancestors.iter().copied());
            }
        } else if flat || ancestors.iter().all(|i| !collapsed.contains(i)) {
            included.insert(index);
        }
        ancestors.push(index);
    }
    included.into_iter().collect()
}

/// The section being read: the last heading that starts on `page` no lower
/// than `line` (in the page's units, from its top), or on an earlier page. A
/// heading without a position counts as the top of its page.
pub fn current(entries: &[Outline], page: usize, line: f32) -> Option<usize> {
    let start = |entry: &Outline| (entry.page, entry.position.map_or(0., |[_, y]| y));
    let mut best: Option<(usize, (usize, f32))> = None;
    for (index, entry) in entries.iter().enumerate() {
        let at = start(entry);
        // The top of the page always counts, even scrolled out of view.
        if (at.0 < page || (at.0 == page && at.1 <= line.max(0.)))
            && best.is_none_or(|(_, best)| best <= at)
        {
            best = Some((index, at));
        }
    }
    best.map(|(index, _)| index)
}

/// `index` itself when it is listed, else its nearest listed ancestor.
pub fn shown(entries: &[Outline], visible: &[usize], mut index: usize) -> Option<usize> {
    loop {
        if visible.binary_search(&index).is_ok() {
            return Some(index);
        }
        index = parent(entries, index)?;
    }
}

/// The heading `index` belongs under.
pub fn parent(entries: &[Outline], index: usize) -> Option<usize> {
    let depth = entries.get(index)?.depth;
    (0..index).rev().find(|&i| entries[i].depth < depth)
}

pub fn has_children(entries: &[Outline], index: usize) -> bool {
    entries
        .get(index + 1)
        .is_some_and(|next| next.depth > entries[index].depth)
}

/// One of the outline bars at the window's edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub index: usize,
    /// How many headings it is under.
    pub level: usize,
}

/// The bars shown while the headings in `open` are expanded: the top level,
/// and every heading whose ancestors are all expanded.
pub fn bars(entries: &[Outline], open: &BTreeSet<usize>) -> Vec<Bar> {
    let mut ancestors: Vec<usize> = vec![];
    let mut bars = vec![];
    for (index, entry) in entries.iter().enumerate() {
        while ancestors
            .last()
            .is_some_and(|&i| entries[i].depth >= entry.depth)
        {
            ancestors.pop();
        }
        if ancestors.iter().all(|up| open.contains(up)) {
            bars.push(Bar {
                index,
                level: ancestors.len(),
            });
        }
        ancestors.push(index);
    }
    bars
}

/// What is expanded when a document opens: nothing, unless its whole outline
/// is under one heading (the book's title), which would leave a single bar.
pub fn first_open(entries: &[Outline]) -> BTreeSet<usize> {
    let mut open = BTreeSet::new();
    let mut last = None;
    loop {
        let mut under = bars(entries, &open)
            .into_iter()
            .map(|bar| bar.index)
            .filter(|&index| parent(entries, index) == last);
        match (under.next(), under.next()) {
            (Some(only), None) if has_children(entries, only) => {
                open.insert(only);
                last = Some(only);
            }
            _ => return open,
        }
    }
}

/// Where the outline bars sit along an edge of a given height: evenly spaced
/// from the top, so a chapter that opens only moves the bars below it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarLayout {
    pub top: f32,
    /// From one bar to the next.
    pub pitch: f32,
    pub count: usize,
}

impl BarLayout {
    const PITCH: f32 = 14.;
    const MARGIN: f32 = 12.;

    /// Many bars move closer together rather than run off the edge.
    pub fn new(count: usize, height: f32) -> Self {
        let room = (height - Self::MARGIN * 2.).max(1.);
        Self {
            top: Self::MARGIN,
            pitch: (room / count.max(1) as f32).min(Self::PITCH),
            count,
        }
    }

    pub fn height(&self) -> f32 {
        self.pitch * self.count as f32
    }

    /// The middle of a row's bar.
    pub fn center(&self, row: usize) -> f32 {
        self.top + (row as f32 + 0.5) * self.pitch
    }

    /// The row nearest to `y`: there are no gaps between bars to miss.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        let last = self.count.checked_sub(1)?;
        Some((((y - self.top) / self.pitch).max(0.) as usize).min(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(entries: &[(usize, usize, Option<f32>)]) -> Vec<Outline> {
        entries
            .iter()
            .map(|&(depth, page, y)| Outline {
                title: String::new(),
                page,
                depth,
                position: y.map(|y| [0., y]),
            })
            .collect()
    }

    fn shown_bars(entries: &[Outline], open: &[usize]) -> Vec<(usize, usize)> {
        bars(entries, &open.iter().copied().collect())
            .iter()
            .map(|bar| (bar.index, bar.level))
            .collect()
    }

    #[test]
    fn each_chapter_expands_on_its_own() {
        // Chapter (two sections, the first with a subsection), leaf, chapter.
        let entries = book(&[
            (0, 0, None),
            (1, 0, None),
            (2, 1, None),
            (1, 2, None),
            (0, 3, None),
            (0, 4, None),
            (1, 5, None),
        ]);
        assert!(first_open(&entries).is_empty());
        assert_eq!(shown_bars(&entries, &[]), [(0, 0), (4, 0), (5, 0)]);
        assert_eq!(
            shown_bars(&entries, &[0]),
            [(0, 0), (1, 1), (3, 1), (4, 0), (5, 0)]
        );
        assert_eq!(
            shown_bars(&entries, &[0, 1, 5]),
            [(0, 0), (1, 1), (2, 2), (3, 1), (4, 0), (5, 0), (6, 1)]
        );
        // A section left open inside a closed chapter stays out of sight.
        assert_eq!(shown_bars(&entries, &[1]), [(0, 0), (4, 0), (5, 0)]);
    }

    #[test]
    fn an_outline_under_one_title_starts_with_its_chapters() {
        let entries = book(&[(0, 0, None), (2, 1, None), (3, 1, None), (2, 2, None)]);
        assert_eq!(first_open(&entries), BTreeSet::from([0]));
        assert_eq!(shown_bars(&entries, &[0]), [(0, 0), (1, 1), (3, 1)]);
        assert!(first_open(&book(&[(0, 0, None)])).is_empty());
        assert!(first_open(&[]).is_empty());
    }

    #[test]
    fn bars_start_at_the_top_and_always_fit() {
        let layout = BarLayout::new(10, 500.);
        assert_eq!((layout.pitch, layout.top), (14., 12.));
        for row in 0..10 {
            assert_eq!(layout.row_at(layout.center(row)), Some(row));
        }
        assert_eq!(layout.row_at(0.), Some(0));
        assert_eq!(layout.row_at(500.), Some(9));
        // Bars added below leave a row where it was.
        assert_eq!(BarLayout::new(16, 500.).center(4), layout.center(4));
        let many = BarLayout::new(1000, 500.);
        assert!(many.top + many.height() <= 488.01);
        assert_eq!(BarLayout::new(0, 500.).row_at(100.), None);
    }

    #[test]
    fn several_headings_on_one_page_are_told_apart() {
        let entries = book(&[
            (0, 0, Some(50.)),
            (0, 2, Some(100.)),
            (1, 2, Some(300.)),
            (1, 2, Some(600.)),
        ]);
        assert_eq!(current(&entries, 1, 900.), Some(0));
        assert_eq!(current(&entries, 2, 50.), Some(0));
        assert_eq!(current(&entries, 2, 100.), Some(1));
        assert_eq!(current(&entries, 2, 400.), Some(2));
        assert_eq!(current(&entries, 3, 0.), Some(3));
    }

    #[test]
    fn folding_and_filtering_preserve_nested_heading_context() {
        let entries: Vec<_> = [
            ("Part one", 0),
            ("Chapter", 1),
            ("Routing", 3),
            ("Switching", 3),
            ("Part two", 0),
            ("Appendix", 1),
        ]
        .into_iter()
        .map(|(title, depth)| Outline {
            title: title.into(),
            depth,
            page: 0,
            position: None,
        })
        .collect();
        let collapsed = BTreeSet::from([0]);
        assert_eq!(visible(&entries, &collapsed, "", false), vec![0, 4, 5]);
        assert_eq!(visible(&entries, &collapsed, "rtng", false), vec![0, 1, 2]);
        assert!(visible(&entries, &collapsed, "absent", false).is_empty());
        assert_eq!(
            visible(&entries, &collapsed, "", true),
            vec![0, 1, 2, 3, 4, 5]
        );
        assert_eq!(
            visible(&entries, &BTreeSet::from([1]), "", false),
            vec![0, 1, 4, 5]
        );
    }
    #[test]
    fn default_folds_every_branch_and_opening_one_does_not_open_descendants() {
        let entries: Vec<_> = [
            ("Book", 0),
            ("Chapter one", 1),
            ("Section", 2),
            ("Detail", 3),
            ("Chapter two", 1),
            ("Section two", 2),
        ]
        .into_iter()
        .map(|(title, depth)| Outline {
            title: title.into(),
            depth,
            page: 0,
            position: None,
        })
        .collect();
        let mut folded = collapsed_branches(&entries);
        assert_eq!(folded, BTreeSet::from([0, 1, 2, 4]));
        assert_eq!(visible(&entries, &folded, "", false), vec![0]);
        folded.remove(&0);
        assert_eq!(visible(&entries, &folded, "", false), vec![0, 1, 4]);
        assert_eq!(
            visible(&entries, &folded, "detail", false),
            vec![0, 1, 2, 3]
        );
        assert_eq!(
            visible(&entries, &BTreeSet::new(), "", false),
            vec![0, 1, 2, 3, 4, 5]
        );
        assert!(collapsed_branches(&[]).is_empty());
    }

    #[test]
    fn current_section_follows_the_page_and_folded_parents() {
        let entries: Vec<_> = [
            ("Intro", 0, 0),
            ("Part", 0, 2),
            ("One", 1, 2),
            ("Two", 1, 5),
        ]
        .into_iter()
        .map(|(title, depth, page)| Outline {
            title: title.into(),
            depth,
            page,
            position: None,
        })
        .collect();
        assert_eq!(current(&entries, 0, 0.), Some(0));
        // Several headings on one page: the last one is where reading is.
        assert_eq!(current(&entries, 3, 0.), Some(2));
        assert_eq!(current(&entries, 9, 0.), Some(3));
        let late: Vec<_> = entries[1..].to_vec();
        assert_eq!(current(&late, 0, 0.), None);
        let folded = visible(&entries, &BTreeSet::from([1]), "", false);
        assert_eq!(folded, vec![0, 1]);
        assert_eq!(shown(&entries, &folded, 3), Some(1));
        assert_eq!(shown(&entries, &folded, 0), Some(0));
    }
}
