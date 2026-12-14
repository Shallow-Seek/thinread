//! Live paragraph overlays (`thinread --lsp`).
//!
//! rtex retypesets the paragraph being edited in about a millisecond and hands
//! over its rows as a display list: glyphs at exact positions. This module
//! keeps the paragraphs edited since the last layout and writes them as a PDF
//! with one page per layout page: a white box over each old row, then the new
//! rows. The reader draws that page over the layout PDF's page, so MuPDF's own
//! PDF interpreter handles fonts (Type 1 glyph names and encodings, OpenType
//! glyph ids) and zoom, dark mode and sharpening apply as to any page.
use anyhow::{Context, Result, bail};
use rtex_core::layout::Fragment;
use rtex_dl::{DisplayList, FontDesc, Item, Sp};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 65781.76 sp = 1 PostScript point, the PDF unit.
const SP_PER_BP: f64 = 65781.76;

fn bp(sp: Sp) -> f64 {
    sp as f64 / SP_PER_BP
}

/// A font as it goes into the PDF.
enum Embedded {
    /// A `.pfb`: its cleartext, encrypted and trailer parts, and the encoding
    /// vector from the font map (`None`: the font's built-in encoding).
    Type1 {
        segments: [Vec<u8>; 3],
        encoding: Option<Vec<String>>,
    },
    /// An OpenType or TrueType file, addressed by glyph id.
    OpenType { bytes: Vec<u8>, cff: bool },
}

struct MapEntry {
    encoding: Option<String>,
    file: Option<String>,
}

/// Finds font files the way LuaTeX's PDF writer does: TFM fonts through
/// `pdftex.map`, everything else by its file name, both with kpsewhich.
#[derive(Default)]
struct Resolver {
    map: Option<HashMap<String, MapEntry>>,
    /// kpsewhich results by file name (`None`: not found).
    paths: HashMap<String, Option<PathBuf>>,
    fonts: HashMap<String, Option<Arc<Embedded>>>,
}

fn kpsewhich(arguments: &[&str]) -> Option<PathBuf> {
    let output = std::process::Command::new("kpsewhich")
        .args(arguments)
        .output()
        .ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.lines().next()?.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn parse_map(text: &str) -> HashMap<String, MapEntry> {
    let mut entries = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['%', '#', ';', '*']) {
            continue;
        }
        let mut tokens = Vec::new();
        let mut rest = line;
        while let Some(start) = rest.find(|c: char| !c.is_whitespace()) {
            rest = &rest[start..];
            if let Some(quoted) = rest.strip_prefix('"') {
                rest = quoted.split_once('"').map_or("", |(_, after)| after);
                continue;
            }
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            tokens.push(&rest[..end]);
            rest = &rest[end..];
        }
        let Some((name, others)) = tokens.split_first() else {
            continue;
        };
        let mut entry = MapEntry {
            encoding: None,
            file: None,
        };
        for token in others {
            let Some(file) = token.strip_prefix('<') else {
                continue;
            };
            let file = file.trim_start_matches(['<', '[']);
            if file.ends_with(".enc") {
                entry.encoding = Some(file.into());
            } else if !file.is_empty() {
                entry.file = Some(file.into());
            }
        }
        entries.entry(name.to_string()).or_insert(entry);
    }
    entries
}

/// `/Name [ /a /b ... ] def` → the 256 glyph names.
fn parse_encoding(text: &str) -> Option<Vec<String>> {
    let text = text
        .lines()
        .map(|line| line.split('%').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let start = text.find('[')?;
    let end = start + text[start..].find(']')?;
    let names = text[start + 1..end]
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|name| !name.is_empty())
        .map(String::from)
        .collect::<Vec<_>>();
    (names.len() == 256).then_some(names)
}

/// The three parts of a `.pfb` (segments 1, 2 and the rest).
fn parse_pfb(bytes: &[u8]) -> Result<[Vec<u8>; 3]> {
    let mut parts: [Vec<u8>; 3] = Default::default();
    let mut index = 0;
    let mut part = 0;
    while index + 6 <= bytes.len() {
        if bytes[index] != 0x80 {
            bail!("Not a PFB font");
        }
        let kind = bytes[index + 1];
        if kind == 3 {
            break;
        }
        let length = u32::from_le_bytes(bytes[index + 2..index + 6].try_into()?) as usize;
        let data = bytes
            .get(index + 6..index + 6 + length)
            .context("Truncated PFB font")?;
        // ASCII, binary, ASCII: a second ASCII segment starts the trailer.
        if kind == 2 {
            part = 1;
        } else if part == 1 {
            part = 2;
        }
        parts[part].extend_from_slice(data);
        index += 6 + length;
    }
    if parts[0].is_empty() || parts[1].is_empty() {
        bail!("Incomplete PFB font");
    }
    Ok(parts)
}

impl Resolver {
    /// Finds `file` with kpsewhich, remembering the answer.
    fn find(&mut self, file: &str) -> Option<PathBuf> {
        if Path::new(file).is_absolute() {
            return Some(PathBuf::from(file));
        }
        self.paths
            .entry(file.to_string())
            .or_insert_with(|| kpsewhich(&[file]))
            .clone()
    }

    /// Looks up the files of `fonts` with a single kpsewhich run (each run
    /// costs tens of milliseconds), then loads them.
    fn prepare<'a>(&mut self, fonts: impl IntoIterator<Item = (&'a FontDesc, bool)>) {
        let fonts = fonts
            .into_iter()
            .filter(|(font, glyph_ids)| {
                !self
                    .fonts
                    .contains_key(&format!("{}\0{glyph_ids}", font.key()))
            })
            .collect::<Vec<_>>();
        if fonts.is_empty() {
            return;
        }
        let mut files = Vec::new();
        for (font, glyph_ids) in &fonts {
            if *glyph_ids {
                files.extend(font.filename.clone());
            } else if let Some(entry) = font.name.as_deref().and_then(|name| self.map().get(name)) {
                files.extend(entry.file.clone());
                files.extend(entry.encoding.clone());
            }
        }
        files.retain(|file| !Path::new(file).is_absolute() && !self.paths.contains_key(file));
        files.sort();
        files.dedup();
        if !files.is_empty()
            && let Ok(output) = std::process::Command::new("kpsewhich")
                .args(&files)
                .output()
        {
            let found = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            for file in files {
                let path = found
                    .iter()
                    .find(|path| path.file_name().is_some_and(|name| name == file.as_str()))
                    .cloned();
                self.paths.insert(file, path);
            }
        }
        for (font, glyph_ids) in fonts {
            self.get(font, glyph_ids);
        }
    }

    fn map(&mut self) -> &HashMap<String, MapEntry> {
        self.map.get_or_insert_with(|| {
            kpsewhich(&["-format=map", "pdftex.map"])
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map(|text| parse_map(&text))
                .unwrap_or_default()
        })
    }

    fn load(&mut self, font: &FontDesc, glyph_ids: bool) -> Result<Embedded> {
        if glyph_ids {
            let file = font.filename.as_deref().context("Font without a file")?;
            let path = self.find(file).context("Font file not found")?;
            if font.subfont.unwrap_or(0) > 0 {
                bail!("Font collections are not supported");
            }
            let bytes = std::fs::read(path)?;
            let cff = bytes.starts_with(b"OTTO");
            return Ok(Embedded::OpenType { bytes, cff });
        }
        let name = font.name.as_deref().context("Font without a name")?;
        let (file, encoding) = {
            let entry = self.map().get(name).context("Font not in pdftex.map")?;
            (
                entry.file.clone().context("Font is not embedded")?,
                entry.encoding.clone(),
            )
        };
        if !file.ends_with(".pfb") {
            bail!("Only PFB Type 1 fonts are supported for TFM fonts");
        }
        let segments = parse_pfb(&std::fs::read(
            self.find(&file).context("Font file not found")?,
        )?)?;
        let encoding = match encoding {
            Some(file) => Some(
                self.find(&file)
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .and_then(|text| parse_encoding(&text))
                    .context("Unreadable encoding file")?,
            ),
            None => None,
        };
        Ok(Embedded::Type1 { segments, encoding })
    }

    fn get(&mut self, font: &FontDesc, glyph_ids: bool) -> Option<Arc<Embedded>> {
        let key = format!("{}\0{glyph_ids}", font.key());
        if let Some(found) = self.fonts.get(&key) {
            return found.clone();
        }
        let loaded = self.load(font, glyph_ids).ok().map(Arc::new);
        self.fonts.insert(key, loaded.clone());
        loaded
    }
}

#[derive(Clone, Copy)]
struct Box_ {
    x: Sp,
    top: Sp,
    width: Sp,
    height: Sp,
}

/// One edited paragraph, as rtex last typeset it.
struct Unit {
    revision: u64,
    dl: DisplayList,
    fragments: Vec<Fragment>,
}

/// What the overlay needs from the latest layout, and the paragraphs edited
/// since.
#[derive(Default)]
pub struct Overlays {
    resolver: Resolver,
    /// Each page's rows as boxes, by baseline position.
    rows: HashMap<i64, Vec<(Sp, Sp, Box_)>>,
    page_size: HashMap<i64, (Sp, Sp)>,
    pages_total: i64,
    placements: HashMap<u64, Vec<Fragment>>,
    units: BTreeMap<u64, Unit>,
    generation: u64,
}

impl Overlays {
    /// A new layout: it contains every edit up to `revision`.
    pub fn layout(
        &mut self,
        revision: u64,
        pages: &[rtex_core::session::PageUpdate],
        pages_total: i64,
        placements: &[rtex_core::session::ParagraphPlacement],
    ) {
        for page in pages {
            let rows = page
                .dl
                .lines
                .iter()
                .map(|line| {
                    (
                        line.x,
                        line.y,
                        Box_ {
                            x: line.x,
                            top: line.y - line.h,
                            width: line.w,
                            height: line.h + line.d,
                        },
                    )
                })
                .collect();
            self.rows.insert(page.page, rows);
            if let (Some(width), Some(height)) = (page.dl.page_width, page.dl.page_height) {
                self.page_size.insert(page.page, (width, height));
            }
        }
        self.pages_total = pages_total;
        self.rows.retain(|page, _| *page <= pages_total);
        self.placements = placements
            .iter()
            .map(|placement| (placement.par_id.0, placement.fragments.clone()))
            .collect();
        self.units.retain(|_, unit| unit.revision > revision);
    }

    /// The source map of the last layout: `units` from
    /// `Session::layout_units`, their files relative to `root`, with `text`
    /// giving each file's content as rtex holds it.
    pub fn source_map(
        &self,
        units: &[rtex_core::session::LayoutUnitInfo],
        root: &Path,
        text: impl Fn(&str) -> Option<String>,
    ) -> crate::live::SourceMap {
        let mut map = crate::live::SourceMap::default();
        let mut names = HashMap::new();
        for unit in units {
            let (Some(par_id), Some(file)) = (unit.span, unit.file.as_deref()) else {
                continue;
            };
            let Some(fragments) = self.placements.get(&par_id.0) else {
                continue;
            };
            let path = names
                .entry(file.to_string())
                .or_insert_with(|| {
                    let relative = file.trim_start_matches("./");
                    let path = root.join(relative);
                    let path = path.canonicalize().unwrap_or(path);
                    if let Some(content) =
                        text(relative).or_else(|| std::fs::read_to_string(&path).ok())
                    {
                        map.files.insert(path.clone(), content);
                    }
                    path
                })
                .clone();
            let mut rows = Vec::new();
            for fragment in fragments {
                for (x, baseline) in fragment.xs.iter().zip(&fragment.baselines) {
                    let found = self.rows.get(&fragment.page).and_then(|rows| {
                        rows.iter()
                            .find(|(row_x, row_y, _)| row_y == baseline && row_x == x)
                    });
                    // A row the layout does not list: assume a text line.
                    let row = found.map_or(
                        Box_ {
                            x: *x,
                            top: baseline - 8 * SP_PER_BP as i64,
                            width: self
                                .page_size
                                .get(&fragment.page)
                                .map_or(400 * SP_PER_BP as i64, |(width, _)| width - 2 * x),
                            height: 11 * SP_PER_BP as i64,
                        },
                        |(_, _, row)| *row,
                    );
                    rows.push(crate::live::MapRow {
                        page: (fragment.page - 1).max(0) as usize,
                        x: (row.x as f64 / SP_PER_BP) as f32,
                        y: (row.top as f64 / SP_PER_BP) as f32,
                        width: (row.width as f64 / SP_PER_BP) as f32,
                        height: (row.height as f64 / SP_PER_BP) as f32,
                    });
                }
            }
            map.units.push(crate::live::MapUnit {
                file: path,
                first_line: unit.first_line.max(1) as u32,
                last_line: unit
                    .last_line
                    .unwrap_or(unit.first_line)
                    .max(unit.first_line)
                    .max(1) as u32,
                rows,
            });
        }
        map
    }

    /// Loads the fonts of the layout's pages ahead of the first edit.
    pub fn prepare_fonts(&mut self, pages: &[rtex_core::session::PageUpdate]) {
        let fonts = pages
            .iter()
            .flat_map(|page| {
                let glyph_ids = page
                    .dl
                    .lines
                    .iter()
                    .flat_map(|line| &line.items)
                    .filter_map(|item| match item {
                        Item::Glyph { font, index, .. } => Some((*font, index.is_some())),
                        _ => None,
                    })
                    .collect::<HashMap<_, _>>();
                page.dl
                    .fonts
                    .values()
                    .map(move |font| (font, glyph_ids.get(&font.id).copied().unwrap_or(false)))
            })
            .collect::<Vec<_>>();
        self.resolver.prepare(fonts);
    }

    /// A paragraph rtex retypeset. Returns whether the overlay changed.
    pub fn paragraph(
        &mut self,
        par_id: u64,
        revision: u64,
        status: &str,
        dl: DisplayList,
        fragments: Vec<Fragment>,
    ) -> bool {
        let drawable = matches!(status, "ok")
            && dl.is_exact()
            && dl.lines.iter().flat_map(|line| &line.items).all(|item| {
                matches!(
                    item,
                    Item::Glyph { .. } | Item::Rule { .. } | Item::Color { .. } | Item::Math { .. }
                )
            });
        if !drawable {
            // Keep showing the layout: the next pass draws it.
            return self.units.remove(&par_id).is_some();
        }
        self.units.insert(
            par_id,
            Unit {
                revision,
                dl,
                fragments,
            },
        );
        true
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// The old rows of `par_id`, from the layout.
    fn old_rows(&self, par_id: u64) -> Vec<(i64, Box_)> {
        let mut boxes = Vec::new();
        for fragment in self.placements.get(&par_id).into_iter().flatten() {
            let Some(rows) = self.rows.get(&fragment.page) else {
                continue;
            };
            for (x, baseline) in fragment.xs.iter().zip(&fragment.baselines) {
                if let Some((_, _, row)) = rows
                    .iter()
                    .find(|(row_x, row_y, _)| row_y == baseline && row_x == x)
                {
                    boxes.push((fragment.page, *row));
                }
            }
        }
        boxes
    }

    /// Writes the overlay PDF into `directory` and returns it with its
    /// generation; older overlays there are removed.
    pub fn write(&mut self, directory: &Path) -> Result<(u64, PathBuf)> {
        self.generation += 1;
        let generation = self.generation;
        let pdf = self.pdf()?;
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!("overlay-{generation}.pdf"));
        let staging = path.with_extension("pdf.tmp");
        std::fs::write(&staging, pdf)?;
        std::fs::rename(&staging, &path)?;
        if generation > 3 {
            let _ = std::fs::remove_file(directory.join(format!("overlay-{}.pdf", generation - 3)));
        }
        Ok((generation, path))
    }

    fn pdf(&mut self) -> Result<Vec<u8>> {
        let pages = self.pages_total.max(1);
        let default_size = self
            .page_size
            .values()
            .next()
            .copied()
            .unwrap_or((39158276, 55380990));
        let mut contents: BTreeMap<i64, String> = BTreeMap::new();
        let mut fonts: Vec<(String, Arc<Embedded>, bool)> = Vec::new();
        let mut font_index: HashMap<String, usize> = HashMap::new();
        let unit_ids = self.units.keys().copied().collect::<Vec<_>>();
        for par_id in unit_ids {
            let old = self.old_rows(par_id);
            let unit = &self.units[&par_id];
            let page_height =
                |page: i64| self.page_size.get(&page).copied().unwrap_or(default_size).1;
            // Erase the old rows and the area of the new ones.
            let mut erase: Vec<(i64, Box_)> = old;
            let mut placed: Vec<(i64, &rtex_dl::Line, Sp, Sp)> = Vec::new();
            for fragment in &unit.fragments {
                let first = (fragment.first_line - 1).max(0) as usize;
                let last = (fragment.last_line as usize).min(unit.dl.lines.len());
                for (j, line) in unit.dl.lines[first.min(last)..last].iter().enumerate() {
                    let (Some(&x), Some(&baseline)) =
                        (fragment.xs.get(j), fragment.baselines.get(j))
                    else {
                        continue;
                    };
                    erase.push((
                        fragment.page,
                        Box_ {
                            x,
                            top: baseline - line.h,
                            width: line.w,
                            height: line.h + line.d,
                        },
                    ));
                    placed.push((fragment.page, line, x - line.x, baseline - line.y));
                }
            }
            for (page, area) in &erase {
                let height = page_height(*page);
                let content = contents.entry(*page).or_default();
                // A little wider than the box: ink can overhang it.
                let (pad_x, pad_y) = (1.0, 0.3);
                let _ = writeln!(
                    content,
                    "q 1 g {:.3} {:.3} {:.3} {:.3} re f Q",
                    bp(area.x) - pad_x,
                    bp(height - area.top - area.height) - pad_y,
                    bp(area.width) + 2. * pad_x,
                    bp(area.height) + 2. * pad_y
                );
            }
            for (page, line, dx, dy) in placed {
                let height = page_height(page);
                let content = contents.entry(page).or_default();
                let mut colors: Vec<String> = vec!["0 g 0 G".into()];
                let mut in_text = false;
                content.push_str("q 0 g 0 G\n");
                for item in &line.items {
                    match item {
                        Item::Color { cmd, data, .. } => {
                            // rtex may not know the command: as LuaTeX writes
                            // colour stacks, an empty operator string pops.
                            let cmd = cmd.or(Some(if data.trim().is_empty() { 2 } else { 1 }));
                            match cmd {
                                Some(1) => colors.push(data.clone()),
                                Some(2) => {
                                    if colors.len() > 1 {
                                        colors.pop();
                                    }
                                }
                                _ => {
                                    if let Some(top) = colors.last_mut() {
                                        *top = data.clone();
                                    }
                                }
                            }
                            if let Some(top) = colors.last()
                                && !top.trim().is_empty()
                            {
                                let _ = writeln!(content, "{top}");
                            }
                        }
                        Item::Rule {
                            x,
                            y_top,
                            width,
                            height: rule_height,
                        } => {
                            if in_text {
                                content.push_str("ET\n");
                                in_text = false;
                            }
                            let _ = writeln!(
                                content,
                                "{:.3} {:.3} {:.3} {:.3} re f",
                                bp(x + dx),
                                bp(height - (y_top + dy) - rule_height),
                                bp(*width),
                                bp(*rule_height)
                            );
                        }
                        Item::Glyph {
                            font,
                            char,
                            index,
                            x,
                            y,
                            expansion,
                            ..
                        } => {
                            let Some(desc) = unit.dl.fonts.get(&font.to_string()) else {
                                continue;
                            };
                            let glyph_ids = index.is_some();
                            let key = format!("{}\0{glyph_ids}", desc.key());
                            let number = match font_index.get(&key) {
                                Some(number) => *number,
                                None => {
                                    let Some(embedded) = self.resolver.get(desc, glyph_ids) else {
                                        bail!(
                                            "Font {} cannot be embedded",
                                            desc.name.as_deref().unwrap_or("?")
                                        );
                                    };
                                    fonts.push((
                                        desc.psname
                                            .clone()
                                            .or(desc.name.clone())
                                            .unwrap_or_default(),
                                        embedded,
                                        glyph_ids,
                                    ));
                                    font_index.insert(key, fonts.len() - 1);
                                    fonts.len() - 1
                                }
                            };
                            if !in_text {
                                content.push_str("BT\n");
                                in_text = true;
                            }
                            let size = bp(desc.size.unwrap_or(655360.) as Sp);
                            let extend = desc
                                .extend
                                .filter(|extend| *extend != 0.)
                                .map_or(1., |extend| extend / 1000.);
                            let slant = desc.slant.unwrap_or(0.) / 1000.;
                            let scale = (1. + *expansion as f64 / 1e6) * extend;
                            let code = match index {
                                Some(gid) => format!("{:04X}", gid),
                                None => format!("{:02X}", char & 0xFF),
                            };
                            let _ = writeln!(
                                content,
                                "/F{number} {size:.4} Tf {scale:.6} 0 {slant:.6} 1 {:.3} {:.3} Tm <{code}> Tj",
                                bp(x + dx),
                                bp(height - (y + dy))
                            );
                        }
                        _ => {}
                    }
                }
                if in_text {
                    content.push_str("ET\n");
                }
                content.push_str("Q\n");
            }
        }
        Ok(write_pdf(
            pages,
            |page| self.page_size.get(&page).copied().unwrap_or(default_size),
            &contents,
            &fonts,
        ))
    }
}

/// A PDF with one page per layout page; page `n` (1-based) draws `contents[n]`.
fn write_pdf(
    pages: i64,
    size: impl Fn(i64) -> (Sp, Sp),
    contents: &BTreeMap<i64, String>,
    fonts: &[(String, Arc<Embedded>, bool)],
) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    // 1 catalog, 2 pages, 3 resources; fonts and pages follow.
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(Vec::new());
    objects.push(Vec::new());
    let mut font_refs = String::new();
    let stream = |dictionary: &str, data: &[u8]| -> Vec<u8> {
        let mut object =
            format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        object
    };
    for (number, (name, embedded, _)) in fonts.iter().enumerate() {
        let name = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<String>();
        let name = if name.is_empty() {
            format!("F{number}")
        } else {
            name
        };
        let file_ref = objects.len() + 1;
        let descriptor_ref = file_ref + 1;
        match &**embedded {
            Embedded::Type1 { segments, encoding } => {
                let data = segments.concat();
                objects.push(stream(
                    &format!(
                        "/Length1 {} /Length2 {} /Length3 {}",
                        segments[0].len(),
                        segments[1].len(),
                        segments[2].len()
                    ),
                    &data,
                ));
                objects.push(
                    format!(
                        "<< /Type /FontDescriptor /FontName /{name} /Flags 4 \
                         /FontBBox [-1000 -1000 2000 2000] /ItalicAngle 0 /Ascent 800 \
                         /Descent -200 /CapHeight 700 /StemV 80 /FontFile {file_ref} 0 R >>"
                    )
                    .into_bytes(),
                );
                let encoding = encoding
                    .as_ref()
                    .map(|names| {
                        let names = names
                            .iter()
                            .map(|name| format!("/{name}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        format!(" /Encoding << /Type /Encoding /Differences [0 {names}] >>")
                    })
                    .unwrap_or_default();
                objects.push(
                    format!(
                        "<< /Type /Font /Subtype /Type1 /BaseFont /{name} \
                         /FontDescriptor {descriptor_ref} 0 R{encoding} >>"
                    )
                    .into_bytes(),
                );
            }
            Embedded::OpenType { bytes, cff } => {
                let (file_key, dictionary, subtype) = if *cff {
                    ("FontFile3", "/Subtype /OpenType", "CIDFontType0")
                } else {
                    ("FontFile2", "", "CIDFontType2")
                };
                objects.push(stream(dictionary, bytes));
                objects.push(
                    format!(
                        "<< /Type /FontDescriptor /FontName /{name} /Flags 4 \
                         /FontBBox [-1000 -1000 2000 2000] /ItalicAngle 0 /Ascent 800 \
                         /Descent -200 /CapHeight 700 /StemV 80 /{file_key} {file_ref} 0 R >>"
                    )
                    .into_bytes(),
                );
                let cid_ref = objects.len() + 1;
                let map = if *cff { "" } else { " /CIDToGIDMap /Identity" };
                objects.push(
                    format!(
                        "<< /Type /Font /Subtype /{subtype} /BaseFont /{name} \
                         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                         /FontDescriptor {descriptor_ref} 0 R /DW 1000{map} >>"
                    )
                    .into_bytes(),
                );
                objects.push(
                    format!(
                        "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
                         /DescendantFonts [{cid_ref} 0 R] >>"
                    )
                    .into_bytes(),
                );
            }
        }
        let _ = write!(font_refs, " /F{number} {} 0 R", objects.len());
    }
    objects[2] = format!("<< /Font <<{font_refs} >> >>").into_bytes();
    let mut kids = Vec::new();
    for page in 1..=pages {
        let (width, height) = size(page);
        let content = contents.get(&page).map(String::as_bytes).unwrap_or(b"");
        objects.push(stream("", content));
        let content_ref = objects.len();
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] \
                 /Resources 3 0 R /Contents {content_ref} 0 R >>",
                bp(width),
                bp(height)
            )
            .into_bytes(),
        );
        kids.push(format!("{} 0 R", objects.len()));
    }
    objects[1] = format!(
        "<< /Type /Pages /Kids [{}] /Count {pages} >>",
        kids.join(" ")
    )
    .into_bytes();
    let mut pdf = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_map_lines() {
        let map = parse_map(
            "% comment\ncmr6 CMR6 <cmr6.pfb\n\
             rm-lmr9 LMRoman9-Regular \" enclmrm ReEncodeFont \" <lm-rm.enc <lmr9.pfb\n\
             ptmr8r Times-Roman \"TeXBase1Encoding ReEncodeFont\" <8r.enc\n",
        );
        assert_eq!(map["cmr6"].file.as_deref(), Some("cmr6.pfb"));
        assert_eq!(map["cmr6"].encoding, None);
        assert_eq!(map["rm-lmr9"].file.as_deref(), Some("lmr9.pfb"));
        assert_eq!(map["rm-lmr9"].encoding.as_deref(), Some("lm-rm.enc"));
        assert_eq!(map["ptmr8r"].file, None);
    }

    #[test]
    fn parses_encodings_and_pfb_segments() {
        let names = (0..256)
            .map(|i| format!("/g{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let encoding = parse_encoding(&format!("% x [ \n/enc [ {names} ] def")).unwrap();
        assert_eq!(encoding[255], "g255");
        let mut pfb = vec![0x80, 1, 3, 0, 0, 0];
        pfb.extend(b"abc");
        pfb.extend([0x80, 2, 2, 0, 0, 0]);
        pfb.extend([1, 2]);
        pfb.extend([0x80, 1, 1, 0, 0, 0, b'z', 0x80, 3]);
        let parts = parse_pfb(&pfb).unwrap();
        assert_eq!(parts, [b"abc".to_vec(), vec![1, 2], b"z".to_vec()]);
    }

    #[test]
    fn writes_a_pdf_mupdf_opens() {
        let mut contents = BTreeMap::new();
        contents.insert(2, "q 1 g 10 10 100 20 re f Q\n".to_string());
        let pdf = write_pdf(3, |_| (39158276, 55380990), &contents, &[]);
        let document = mupdf::Document::from_bytes(&pdf, "application/pdf").unwrap();
        assert_eq!(document.page_count().unwrap(), 3);
        let page = document.load_page(1).unwrap();
        assert!((page.bounds().unwrap().x1 - 595.28).abs() < 0.01);
    }
}
