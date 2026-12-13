//! DjVu documents through the pure-Rust `djvu-rs` decoder. Page geometry is
//! reported in PDF points (1/72 inch) in the page's display orientation, so the
//! reader, search, selection and layout code treat DjVu pages like PDF pages.
use crate::document::{Outline, Rect, Word};
use crate::document_theme::DocumentTheme;
use anyhow::{Context, Result};
use djvu_rs::{DjVuDocument, DjVuPage, Rotation, TextZone, TextZoneKind};
use std::{io::Read, path::Path, sync::Arc};

/// Decoded layers kept per document (IW44 wavelets, JB2 masks). Pages outside
/// the current one are released first once the budget is reached.
const DECODE_CACHE_BYTES: usize = 96 * 1024 * 1024;

/// Every DjVu file, bundled or indirect, starts with `AT&TFORM`.
pub fn is_djvu(path: &Path) -> bool {
    let mut magic = [0u8; 8];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok_and(|()| &magic == b"AT&TFORM")
}

/// A parsed DjVu document shared by the reader and the raster worker.
#[derive(Clone)]
pub struct Djvu(Arc<DjVuDocument>);

impl std::fmt::Debug for Djvu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Djvu({} pages)", self.0.page_count())
    }
}

impl Djvu {
    pub fn open(path: &Path) -> Result<Self> {
        let data =
            std::fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
        let document = match DjVuDocument::parse(&data) {
            Ok(document) => document,
            // An indirect document keeps its pages in sibling files.
            Err(djvu_rs::DocError::NoResolver) => {
                DjVuDocument::parse_from_dir(&data, path.parent().unwrap_or(Path::new(".")))
                    .map_err(|error| anyhow::anyhow!("Cannot read DjVu: {error}"))?
            }
            Err(error) => anyhow::bail!("Cannot read DjVu: {error}"),
        };
        anyhow::ensure!(document.page_count() > 0, "Document has no pages");
        Ok(Self(Arc::new(document)))
    }

    pub fn page_count(&self) -> usize {
        self.0.page_count()
    }

    fn page(&self, index: usize) -> Result<&DjVuPage> {
        self.0
            .page(index)
            .map_err(|error| anyhow::anyhow!("Cannot read DjVu page {}: {error}", index + 1))
    }

    /// Title and author from the document's metadata, when it has any.
    pub fn metadata(&self) -> (Option<String>, String) {
        let metadata = self.0.metadata().ok().flatten();
        let title = metadata
            .as_ref()
            .and_then(|m| m.title.clone())
            .filter(|title| !title.trim().is_empty());
        let author = metadata.and_then(|m| m.author).unwrap_or_default();
        (title, author)
    }

    /// The page size in points, in display orientation.
    pub fn page_size(&self, index: usize) -> Result<(f32, f32)> {
        let page = self.page(index)?;
        let points = 72. / dpi(page);
        let (width, height) = (page.width() as f32 * points, page.height() as f32 * points);
        Ok(if quarter_turn(page.rotation()) {
            (height, width)
        } else {
            (width, height)
        })
    }

    /// Words of the page's hidden text layer (OCR), in page points.
    pub fn words(&self, index: usize) -> Result<Vec<Word>> {
        let page = self.page(index)?;
        let Some(layer) = page
            .text_layer()
            .map_err(|error| anyhow::anyhow!("Cannot read DjVu text: {error}"))?
        else {
            return Ok(vec![]);
        };
        let mut words = vec![];
        for zone in &layer.zones {
            collect_words(zone, &mut words);
        }
        let points = 72. / dpi(page);
        let (native_width, native_height) = (page.width() as f32, page.height() as f32);
        let rotation = page.rotation();
        Ok(words
            .into_iter()
            .map(|(text, r)| {
                let (x, y, w, h) = (r.x as f32, r.y as f32, r.width as f32, r.height as f32);
                // Zones are in the page's stored orientation; show them as displayed.
                let (x, y, w, h) = match rotation {
                    Rotation::None => (x, y, w, h),
                    Rotation::Rot180 => (native_width - x - w, native_height - y - h, w, h),
                    Rotation::Cw90 => (native_height - y - h, x, h, w),
                    Rotation::Ccw90 => (y, native_width - x - w, h, w),
                };
                Word {
                    text,
                    rect: Rect {
                        x: x * points,
                        y: y * points,
                        width: w * points,
                        height: h * points,
                    },
                }
            })
            .collect())
    }

    /// The bookmarks (NAVM chunk) that point at a page of this document.
    pub fn outline(&self) -> Vec<Outline> {
        let pages: Vec<String> = self
            .0
            .component_directory()
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.kind == 'P')
            .map(|entry| entry.id)
            .collect();
        let mut outline = vec![];
        flatten(
            self.0.bookmarks(),
            0,
            &pages,
            self.page_count(),
            &mut outline,
        );
        outline
    }

    /// Render a page `width` pixels wide as opaque BGRA, the layout GPUI images use.
    pub fn render(
        &self,
        index: usize,
        width: u32,
        theme: Option<DocumentTheme>,
    ) -> Result<image::RgbaImage> {
        let page = self.page(index)?;
        let mut options = djvu_rs::djvu_render::RenderOptions::fit_to_width(page, width);
        options.resampling = djvu_rs::djvu_render::Resampling::Lanczos3;
        let pixmap = djvu_rs::djvu_render::render_pixmap(page, &options)
            .map_err(|error| anyhow::anyhow!("Cannot render DjVu page {}: {error}", index + 1))?;
        self.0.enforce_cache_budget(
            DECODE_CACHE_BYTES,
            &[index.saturating_sub(1), index, index + 1],
        );
        let (w, h) = (pixmap.width, pixmap.height);
        let mut bytes = pixmap.data;
        anyhow::ensure!(
            w > 0 && h > 0 && bytes.len() == w as usize * h as usize * 4,
            "Unexpected DjVu pixel format"
        );
        let palette = theme.map(Palette::from);
        for pixel in bytes.as_chunks_mut::<4>().0 {
            let [r, g, b, _] = *pixel;
            let [r, g, b] = match &palette {
                Some(palette) => palette.map([r, g, b]),
                None => [r, g, b],
            };
            *pixel = [b, g, r, 255];
        }
        image::RgbaImage::from_raw(w, h, bytes).context("Invalid DjVu raster")
    }
}

fn dpi(page: &DjVuPage) -> f32 {
    match page.dpi() {
        0 => 300.,
        dpi => dpi as f32,
    }
}

fn quarter_turn(rotation: Rotation) -> bool {
    matches!(rotation, Rotation::Cw90 | Rotation::Ccw90)
}

/// Word zones, or a line's text when its words were not segmented.
fn collect_words(zone: &TextZone, output: &mut Vec<(String, djvu_rs::text::Rect)>) {
    match zone.kind {
        TextZoneKind::Word => {
            let text = zone.text.trim();
            if !text.is_empty() {
                output.push((text.to_owned(), zone.rect.clone()));
            }
        }
        TextZoneKind::Line if zone.children.is_empty() => {
            split_line(&zone.text, &zone.rect, output)
        }
        TextZoneKind::Character => {}
        _ => {
            for child in &zone.children {
                collect_words(child, output);
            }
        }
    }
}

/// Some OCR layers stop at lines. Give each word the share of the line's width
/// its characters take, so clicks, selection and search land near the word.
fn split_line(
    text: &str,
    rect: &djvu_rs::text::Rect,
    output: &mut Vec<(String, djvu_rs::text::Rect)>,
) {
    let chars: Vec<char> = text.trim().chars().collect();
    let (total, width) = (chars.len() as u64, rect.width as u64);
    let mut start = 0;
    while start < chars.len() {
        if chars[start].is_whitespace() {
            start += 1;
            continue;
        }
        let end = (start..chars.len())
            .find(|&i| chars[i].is_whitespace())
            .unwrap_or(chars.len());
        let x0 = width * start as u64 / total;
        let x1 = (width * end as u64 / total).max(x0 + 1);
        output.push((
            chars[start..end].iter().collect(),
            djvu_rs::text::Rect {
                x: rect.x + x0 as u32,
                y: rect.y,
                width: (x1 - x0) as u32,
                height: rect.height,
            },
        ));
        start = end;
    }
}

/// `#12`, `#page=12`, `#page_12`, `#page12` (1-based) or `#<component id>`.
fn bookmark_page(url: &str, pages: &[String], total: usize) -> Option<usize> {
    let fragment = url.strip_prefix('#')?.trim();
    let numbered = fragment
        .strip_prefix("page")
        .map(|rest| rest.trim_start_matches(['=', '_']))
        .unwrap_or(fragment);
    let page = match numbered.parse::<usize>() {
        Ok(number) => number.checked_sub(1)?,
        Err(_) => pages.iter().position(|id| id == fragment)?,
    };
    (page < total).then_some(page)
}

fn flatten(
    bookmarks: &[djvu_rs::DjVuBookmark],
    depth: usize,
    pages: &[String],
    total: usize,
    output: &mut Vec<Outline>,
) {
    for bookmark in bookmarks {
        // A heading without a target of its own opens its first child.
        fn first_page(
            bookmark: &djvu_rs::DjVuBookmark,
            pages: &[String],
            total: usize,
        ) -> Option<usize> {
            bookmark_page(&bookmark.url, pages, total).or_else(|| {
                bookmark
                    .children
                    .iter()
                    .find_map(|child| first_page(child, pages, total))
            })
        }
        if let Some(page) = first_page(bookmark, pages, total) {
            output.push(Outline {
                title: crate::document::clean_outline_title(&bookmark.title),
                page,
                depth,
                position: None,
            });
        }
        flatten(&bookmark.children, depth + 1, pages, total, output);
    }
}

/// The document theme for scanned pages: neutral pixels take the theme's
/// background and foreground by lightness; coloured pixels (photos, stamps)
/// keep their colour.
struct Palette {
    background: [f32; 3],
    foreground: [f32; 3],
}
impl From<DocumentTheme> for Palette {
    fn from(theme: DocumentTheme) -> Self {
        let rgb = |c: u32| {
            [
                (c >> 16 & 255) as f32,
                (c >> 8 & 255) as f32,
                (c & 255) as f32,
            ]
        };
        Self {
            background: rgb(theme.background),
            foreground: rgb(theme.foreground),
        }
    }
}
impl Palette {
    fn map(&self, [r, g, b]: [u8; 3]) -> [u8; 3] {
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        if max - min > 24 {
            return [r, g, b];
        }
        let light = (r as f32 * 0.2126 + g as f32 * 0.7152 + b as f32 * 0.0722) / 255.;
        std::array::from_fn(|i| {
            (self.foreground[i] * (1. - light) + self.background[i] * light).round() as u8
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_resolve_numbers_and_component_ids() {
        let pages = vec!["p0001.djvu".to_owned(), "p0002.djvu".to_owned()];
        assert_eq!(bookmark_page("#2", &pages, 2), Some(1));
        assert_eq!(bookmark_page("#page=1", &pages, 2), Some(0));
        assert_eq!(bookmark_page("#page_2", &pages, 2), Some(1));
        assert_eq!(bookmark_page("#p0002.djvu", &pages, 2), Some(1));
        assert_eq!(bookmark_page("#3", &pages, 2), None);
        assert_eq!(bookmark_page("#0", &pages, 2), None);
        assert_eq!(bookmark_page("https://example.com", &pages, 2), None);
    }

    #[test]
    fn unsegmented_lines_split_by_characters() {
        let mut words = vec![];
        let rect = djvu_rs::text::Rect {
            x: 100,
            y: 7,
            width: 110,
            height: 20,
        };
        split_line(" ab cdefgh  ij ", &rect, &mut words);
        let got: Vec<_> = words
            .iter()
            .map(|(t, r)| (t.as_str(), r.x, r.width))
            .collect();
        // "ab cdefgh  ij" is 13 characters over 110 pixels.
        assert_eq!(got, [("ab", 100, 16), ("cdefgh", 125, 51), ("ij", 193, 17)]);
        assert!(words.iter().all(|(_, r)| r.y == 7 && r.height == 20));
    }

    #[test]
    fn themed_scans_keep_colour_and_map_greys() {
        let palette = Palette::from(DocumentTheme::new(0x101010, 0xf0f0f0, 0xff0000));
        assert_eq!(palette.map([255, 255, 255]), [16, 16, 16]);
        assert_eq!(palette.map([0, 0, 0]), [240, 240, 240]);
        assert_eq!(palette.map([200, 30, 30]), [200, 30, 30]);
    }
}
