//! Margin cropping for `fit_to_page_width_smart`, after Sioyek's command of the
//! same name: find where ink sits across a sample of pages, so the page can be
//! widened until that ink spans the window and the empty margins fall outside.

use image::RgbaImage;

/// Pages drawn to measure a document: at most this many, spread evenly.
pub const SAMPLE_PAGES: usize = 16;
/// Width of the small, plain render used for measuring.
pub const SAMPLE_WIDTH: u32 = 300;
/// Paper kept on each side of the ink, as a share of the page width.
const BREATHING: f32 = 0.02;
/// How far from the paper colour a pixel must be to count as ink.
const INK_CONTRAST: u32 = 48;
/// Narrower than this share of the page, a measurement is not trusted.
const NARROWEST: f32 = 0.2;

/// Pages to measure: the current one plus pages spread evenly through the
/// document, first and last included.
pub fn sample_pages(count: usize, current: usize) -> Vec<usize> {
    let mut pages: Vec<usize> = if count <= SAMPLE_PAGES {
        (0..count).collect()
    } else {
        let spread = SAMPLE_PAGES - 1;
        (0..spread)
            .map(|i| i * (count - 1) / (spread - 1))
            .collect()
    };
    if current < count {
        pages.push(current);
    }
    pages.sort_unstable();
    pages.dedup();
    pages
}

/// The columns of a page that hold ink, as shares of its width: `[left,
/// right]`, or `None` for a blank page. The paper colour is the median along
/// the page's border, so scans, tinted paper and dark slides work too.
pub fn ink_span(image: &RgbaImage) -> Option<[f32; 2]> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let luma = |x: u32, y: u32| {
        let [r, g, b, _] = image.get_pixel(x, y).0;
        (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000
    };
    let mut border: Vec<u32> = (0..width)
        .flat_map(|x| [luma(x, 0), luma(x, height - 1)])
        .chain((0..height).flat_map(|y| [luma(0, y), luma(width - 1, y)]))
        .collect();
    border.sort_unstable();
    let paper = border[border.len() / 2];
    // Two inked pixels in a column, so a lone speck of scanner noise is ignored.
    let inked = |x: u32| {
        (0..height)
            .filter(|&y| luma(x, y).abs_diff(paper) > INK_CONTRAST)
            .nth(1)
            .is_some()
    };
    let left = (0..width).find(|&x| inked(x))?;
    let right = (left..width).rev().find(|&x| inked(x))?;
    Some([
        left as f32 / width as f32,
        (right + 1) as f32 / width as f32,
    ])
}

/// One crop for the whole document, so every page keeps the same width: the
/// union of the measured pages, leaving out the most extreme tenth on each
/// side (a cover, a stray wide figure), with a little paper kept around it.
pub fn document_span(spans: &[Option<[f32; 2]>]) -> Option<[f32; 2]> {
    let mut lefts: Vec<f32> = spans.iter().flatten().map(|span| span[0]).collect();
    let mut rights: Vec<f32> = spans.iter().flatten().map(|span| span[1]).collect();
    if lefts.is_empty() {
        return None;
    }
    lefts.sort_by(f32::total_cmp);
    rights.sort_by(f32::total_cmp);
    let skip = lefts.len() / 10;
    let left = (lefts[skip] - BREATHING).max(0.);
    let right = (rights[rights.len() - 1 - skip] + BREATHING).min(1.);
    (right - left >= NARROWEST).then_some([left, right])
}

/// The page width at which the inked part of `columns` pages side by side
/// fills `available`, keeping it no wider than `max_width`, the reading width.
pub fn fitted_width(available: f32, columns: f32, gap: f32, max_width: f32, span: [f32; 2]) -> f32 {
    let reading = available.min(max_width);
    let pages = columns - 1. + (span[1] - span[0]);
    ((reading - (columns - 1.) * gap) / pages).max(100.)
}

/// Where the page's left edge goes, relative to the window's, so the inked
/// part of `columns` pages of `width` sits in the middle of `viewport`. It is
/// negative when the left margin runs past the window edge.
pub fn page_left(viewport: f32, width: f32, columns: f32, gap: f32, span: [f32; 2]) -> f32 {
    let first = span[0] * width;
    let last = (columns - 1.) * (width + gap) + span[1] * width;
    viewport / 2. - (first + last) / 2.
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn page(
        width: u32,
        height: u32,
        paper: [u8; 3],
        ink: [u8; 3],
        columns: std::ops::Range<u32>,
    ) -> RgbaImage {
        let [r, g, b] = paper;
        let mut image = RgbaImage::from_pixel(width, height, Rgba([r, g, b, 255]));
        let [r, g, b] = ink;
        for x in columns {
            for y in height / 4..height / 2 {
                image.put_pixel(x, y, Rgba([r, g, b, 255]));
            }
        }
        image
    }

    #[test]
    fn finds_the_inked_columns() {
        let span = ink_span(&page(300, 400, [255; 3], [0; 3], 60..240)).unwrap();
        assert_eq!(span, [0.2, 0.8]);
        // Light text on a dark slide, and grey ink on tinted scan paper.
        assert_eq!(
            ink_span(&page(300, 400, [20; 3], [230; 3], 30..270)),
            Some([0.1, 0.9])
        );
        assert_eq!(
            ink_span(&page(300, 400, [235, 228, 210], [90; 3], 75..225)),
            Some([0.25, 0.75])
        );
    }

    #[test]
    fn blank_pages_and_specks_hold_no_ink() {
        assert_eq!(ink_span(&page(300, 400, [255; 3], [0; 3], 0..0)), None);
        let mut speck = page(300, 400, [255; 3], [0; 3], 0..0);
        speck.put_pixel(10, 200, Rgba([0, 0, 0, 255]));
        assert_eq!(ink_span(&speck), None);
    }

    #[test]
    fn one_crop_covers_the_document_but_not_its_outliers() {
        let body = Some([0.2, 0.8]);
        let mut spans = vec![body; 9];
        spans.push(Some([0.0, 1.0])); // a full-bleed cover
        spans.push(None); // a blank page
        let [left, right] = document_span(&spans).unwrap();
        assert!((left - 0.18).abs() < 1e-6 && (right - 0.82).abs() < 1e-6);
        // Too few pages to call one an outlier: the cover counts.
        assert_eq!(document_span(&[body, Some([0.0, 1.0])]), Some([0.0, 1.0]));
        assert_eq!(document_span(&[None, None]), None);
        assert_eq!(document_span(&[Some([0.45, 0.55])]), None);
    }

    #[test]
    fn samples_spread_through_the_document() {
        assert_eq!(sample_pages(3, 1), vec![0, 1, 2]);
        let pages = sample_pages(300, 123);
        assert_eq!(pages.len(), SAMPLE_PAGES);
        assert_eq!((pages[0], *pages.last().unwrap()), (0, 299));
        assert!(pages.contains(&123));
    }

    #[test]
    fn the_inked_part_fills_and_centres_in_the_window() {
        let span = [0.25, 0.75];
        let width = fitted_width(1000., 1., 16., 1200., span);
        assert_eq!(width, 2000.);
        assert_eq!(page_left(1000., width, 1., 16., span), -500.);
        // The reading width still caps how wide the text grows.
        assert_eq!(fitted_width(3000., 1., 16., 1200., span), 2400.);
        // Two pages: the inner margins stay, the outer ones are cut.
        let width = fitted_width(1016., 2., 16., 4000., span);
        assert_eq!(width, 1000. / 1.5);
        let left = page_left(1016., width, 2., 16., span);
        assert!((left + 0.25 * width).abs() < 1e-3);
    }
}
