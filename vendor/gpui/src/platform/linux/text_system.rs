use crate::{
    Bounds, DevicePixels, Font, FontFeatures, FontId, FontMetrics, FontRun, FontStyle, FontWeight,
    GlyphId, LineLayout, Pixels, PlatformTextSystem, Point, RenderGlyphParams, SUBPIXEL_VARIANTS_X,
    SUBPIXEL_VARIANTS_Y, ShapedGlyph, ShapedRun, SharedString, Size, point, size,
};
use anyhow::{Context as _, Ok, Result};
use collections::{HashMap, HashSet};
use cosmic_text::{
    Attrs, AttrsList, CacheKey, Family, Font as CosmicTextFont, FontFeatures as CosmicFontFeatures,
    FontSystem, ShapeBuffer, ShapeLine, SwashCache,
};

use itertools::Itertools;
use parking_lot::RwLock;
use pathfinder_geometry::{
    rect::{RectF, RectI},
    vector::{Vector2F, Vector2I},
};
use smallvec::SmallVec;
use std::{borrow::Cow, path::PathBuf, sync::Arc};

pub(crate) struct CosmicTextSystem(RwLock<CosmicTextSystemState>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    family: SharedString,
    weight_bits: u32,
    style: FontStyle,
    features: FontFeatures,
}

impl FontKey {
    fn new(font: &Font) -> Self {
        Self {
            family: font.family.clone(),
            weight_bits: font.weight.0.to_bits(),
            style: font.style,
            features: font.features.clone(),
        }
    }
}

struct CosmicTextSystemState {
    swash_cache: SwashCache,
    font_system: FontSystem,
    scratch: ShapeBuffer,
    /// Contains all already loaded fonts, including all faces. Indexed by `FontId`.
    loaded_fonts: Vec<LoadedFont>,
    /// Caches resolved `FontId` per requested `(family, weight, style, features)`
    /// so we only load the single matching font face instead of every weight/style in a family.
    font_id_cache: HashMap<FontKey, FontId>,
    loaded_font_paths: HashSet<PathBuf>,
    loaded_families: HashSet<String>,
    system_fonts_loaded: bool,
}

struct LoadedFont {
    font: Arc<CosmicTextFont>,
    features: CosmicFontFeatures,
    is_known_emoji_font: bool,
}

impl CosmicTextSystem {
    pub(crate) fn new() -> Self {
        // Start with an empty fontdb rather than scanning every installed
        // system font file on startup. Families are loaded on demand via
        // fontconfig's binary cache, falling back to full system scan only
        // when needed (e.g. missing Unicode fallback glyphs or font listing).
        let locale = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LC_CTYPE"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_else(|_| "en-US".to_string());
        let font_system =
            FontSystem::new_with_locale_and_db(locale, cosmic_text::fontdb::Database::new());
        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            swash_cache: SwashCache::new(),
            scratch: ShapeBuffer::default(),
            loaded_fonts: Vec::new(),
            font_id_cache: HashMap::default(),
            loaded_font_paths: HashSet::default(),
            loaded_families: HashSet::default(),
            system_fonts_loaded: false,
        }))
    }

    fn state(&self) -> &RwLock<CosmicTextSystemState> {
        &self.0
    }
}

impl Default for CosmicTextSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformTextSystem for CosmicTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.state().write().add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut state = self.state().write();
        state.ensure_system_fonts_loaded();
        let mut result = state
            .font_system
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|family| family.0.clone()))
            .collect_vec();
        result.sort();
        result.dedup();
        result
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let key = FontKey::new(font);
        if let Some(&font_id) = self.state().read().font_id_cache.get(&key) {
            return Ok(font_id);
        }
        let mut state = self.state().write();
        if let Some(&font_id) = state.font_id_cache.get(&key) {
            return Ok(font_id);
        }
        let font_id = state.resolve_font(font)?;
        state.font_id_cache.insert(key, font_id);
        Ok(font_id)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        let metrics = self
            .state()
            .read()
            .loaded_font(font_id)
            .font
            .as_swash()
            .metrics(&[]);

        FontMetrics {
            units_per_em: metrics.units_per_em as u32,
            ascent: metrics.ascent,
            descent: -metrics.descent, // todo(linux) confirm this is correct
            line_gap: metrics.leading,
            underline_position: metrics.underline_offset,
            underline_thickness: metrics.stroke_size,
            cap_height: metrics.cap_height,
            x_height: metrics.x_height,
            // todo(linux): Compute this correctly
            bounding_box: Bounds {
                origin: point(0.0, 0.0),
                size: size(metrics.max_width, metrics.ascent + metrics.descent),
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        let lock = self.state().read();
        let glyph_metrics = lock.loaded_font(font_id).font.as_swash().glyph_metrics(&[]);
        let glyph_id = glyph_id.0 as u16;
        // todo(linux): Compute this correctly
        // see https://github.com/servo/font-kit/blob/master/src/loaders/freetype.rs#L614-L620
        Ok(Bounds {
            origin: point(0.0, 0.0),
            size: size(
                glyph_metrics.advance_width(glyph_id),
                glyph_metrics.advance_height(glyph_id),
            ),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.state().read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.state().read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.state().write().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.state().write().rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.state().write().layout_line(text, font_size, runs)
    }
}

impl CosmicTextSystemState {
    fn loaded_font(&self, font_id: FontId) -> &LoadedFont {
        &self.loaded_fonts[font_id.0]
    }

    #[profiling::function]
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        let db = self.font_system.db_mut();
        for bytes in fonts {
            match bytes {
                Cow::Borrowed(embedded_font) => {
                    db.load_font_data(embedded_font.to_vec());
                }
                Cow::Owned(bytes) => {
                    db.load_font_data(bytes);
                }
            }
        }
        Ok(())
    }

    fn load_family_from_fontconfig(&mut self, name: &str) {
        let start = std::time::Instant::now();
        let source = font_kit::source::SystemSource::new();
        let mut loaded = 0usize;
        if let std::result::Result::Ok(family) = source.select_family_by_name(name) {
            for handle in family.fonts() {
                if let font_kit::handle::Handle::Path { path, .. } = handle
                    && self.loaded_font_paths.insert(path.clone())
                    && self.font_system.db_mut().load_font_file(path).is_ok()
                {
                    loaded += 1;
                }
            }
        }
        if loaded == 0
            && let std::result::Result::Ok(font_kit::handle::Handle::Path { path, .. }) = source
                .select_best_match(
                    &[font_kit::family_name::FamilyName::Title(name.to_owned())],
                    &font_kit::properties::Properties::default(),
                )
            && self.loaded_font_paths.insert(path.clone())
            && self.font_system.db_mut().load_font_file(&path).is_ok()
        {
            loaded += 1;
        }
        crate::platform::linux::profile_startup(&format!(
            "fontconfig family load for '{name}' ({loaded} files) in {:.2}ms",
            start.elapsed().as_secs_f64() * 1000.0
        ));
    }

    fn shape_line(
        &mut self,
        text: &str,
        attrs_list: &AttrsList,
        font_size: Pixels,
    ) -> Vec<cosmic_text::LayoutLine> {
        let line = ShapeLine::new(
            &mut self.font_system,
            text,
            attrs_list,
            cosmic_text::Shaping::Advanced,
            4,
        );
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            font_size.0,
            None, // We do our own wrapping
            cosmic_text::Wrap::None,
            None,
            &mut layout_lines,
            None,
        );
        layout_lines
    }

    /// The characters no loaded font could draw, grouped by the weight and
    /// slant of the run they appear in.
    fn missing_glyph_requests(
        &self,
        text: &str,
        layout_lines: &[cosmic_text::LayoutLine],
    ) -> Vec<FallbackRequest> {
        let mut requests: Vec<FallbackRequest> = Vec::new();
        let Some(line) = layout_lines.first() else {
            return requests;
        };
        for glyph in line.glyphs.iter().filter(|glyph| glyph.glyph_id == 0) {
            let Some(face) = self
                .loaded_fonts
                .get(glyph.metadata)
                .and_then(|loaded| self.font_system.db().face(loaded.font.id()))
            else {
                continue;
            };
            let weight = face.weight.0;
            let italic = face.style != cosmic_text::Style::Normal;
            let chars = text
                .get(glyph.start..glyph.end)
                .unwrap_or_default()
                .chars()
                .filter(|&c| needs_fallback_font(c));
            let index = match requests
                .iter()
                .position(|request| request.weight == weight && request.italic == italic)
            {
                Some(index) => index,
                None => {
                    requests.push(FallbackRequest {
                        weight,
                        italic,
                        chars: Vec::new(),
                    });
                    requests.len() - 1
                }
            };
            for c in chars {
                if !requests[index].chars.contains(&c) {
                    requests[index].chars.push(c);
                }
            }
        }
        requests.retain(|request| !request.chars.is_empty());
        requests
    }

    /// Loads the font fontconfig picks for each request's characters. Returns
    /// whether any font file was added to the database.
    fn load_fallback_from_fontconfig(&mut self, requests: &[FallbackRequest]) -> bool {
        let start = std::time::Instant::now();
        let locale = self.font_system.locale().to_owned();
        let before = self.loaded_font_paths.len();
        let mut matched = Vec::new();
        for request in requests {
            let Some((path, family)) = fontconfig_fallback(request, &locale) else {
                continue;
            };
            if self.loaded_font_paths.insert(path.clone()) {
                let _ = self.font_system.db_mut().load_font_file(&path);
            }
            // Load the rest of the family too, so bold and light text find
            // their own weights instead of the first one matched.
            if let Some(family) = family
                && self.loaded_families.insert(family.clone())
            {
                self.load_family_from_fontconfig(&family);
            }
            matched.push(path);
        }
        crate::platform::linux::profile_startup(&format!(
            "fontconfig fallback {matched:?}: {} new files in {:.2}ms",
            self.loaded_font_paths.len() - before,
            start.elapsed().as_secs_f64() * 1000.0
        ));
        self.loaded_font_paths.len() > before
    }

    fn ensure_system_fonts_loaded(&mut self) {
        if self.system_fonts_loaded {
            return;
        }
        self.system_fonts_loaded = true;
        let start = std::time::Instant::now();
        self.font_system.db_mut().load_system_fonts();
        crate::platform::linux::profile_startup(&format!(
            "fallback load_system_fonts finished in {:.2}ms",
            start.elapsed().as_secs_f64() * 1000.0
        ));
    }

    #[profiling::function]
    fn resolve_font(&mut self, font: &Font) -> Result<FontId> {
        // TODO: Determine the proper system UI font.
        let name = crate::text_system::font_name_with_fallbacks(&font.family, "IBM Plex Sans");
        let target_props = font_into_properties(font);

        let collect_faces = |db: &cosmic_text::fontdb::Database| {
            db.faces()
                .filter(|face| face.families.iter().any(|family| *name == family.0))
                .map(|face| {
                    (
                        face.id,
                        face.post_script_name.clone(),
                        face_info_into_properties(face),
                    )
                })
                .collect::<SmallVec<[_; 4]>>()
        };

        let mut faces = collect_faces(self.font_system.db());
        let has_exact_weight_style = faces.iter().any(|(_, _, props)| {
            (props.weight.0 - target_props.weight.0).abs() < 1.0
                && props.style == target_props.style
        });
        if (!has_exact_weight_style || faces.is_empty())
            && !self.system_fonts_loaded
            && self.loaded_families.insert(name.to_owned())
        {
            self.load_family_from_fontconfig(name);
            faces = collect_faces(self.font_system.db());
        }
        if faces.is_empty() && !self.system_fonts_loaded {
            self.ensure_system_fonts_loaded();
            faces = collect_faces(self.font_system.db());
        }

        // HACK: To let the storybook run and render Windows caption icons. We should actually do better font fallback.
        let allowed_bad_font_names = [
            "SegoeFluentIcons", // NOTE: Segoe fluent icons postscript name is inconsistent
            "Segoe Fluent Icons",
        ];

        loop {
            let candidate_properties: SmallVec<[_; 4]> =
                faces.iter().map(|(_, _, props)| *props).collect();
            let ix = font_kit::matching::find_best_match(&candidate_properties, &target_props)
                .context(
                    "requested font family contains no font matching the other parameters",
                )?;
            let (db_id, postscript_name, _) = faces.remove(ix);

            let loaded = self
                .font_system
                .get_font(db_id)
                .context("Could not load font")?;

            if loaded.as_swash().charmap().map('m') == 0
                && !allowed_bad_font_names.contains(&postscript_name.as_str())
            {
                self.font_system.db_mut().remove_face(loaded.id());
                if faces.is_empty() && !self.system_fonts_loaded {
                    self.ensure_system_fonts_loaded();
                    faces = collect_faces(self.font_system.db());
                }
                continue;
            }

            let features: CosmicFontFeatures = (&font.features).try_into()?;
            let font_id = FontId(self.loaded_fonts.len());
            self.loaded_fonts.push(LoadedFont {
                font: loaded,
                features,
                is_known_emoji_font: check_is_known_emoji_font(&postscript_name),
            });
            return Ok(font_id);
        }
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        let glyph_metrics = self.loaded_font(font_id).font.as_swash().glyph_metrics(&[]);
        Ok(Size {
            width: glyph_metrics.advance_width(glyph_id.0 as u16),
            height: glyph_metrics.advance_height(glyph_id.0 as u16),
        })
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let glyph_id = self.loaded_font(font_id).font.as_swash().charmap().map(ch);
        if glyph_id == 0 {
            None
        } else {
            Some(GlyphId(glyph_id.into()))
        }
    }

    fn raster_bounds(&mut self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let font = &self.loaded_fonts[params.font_id.0].font;
        let subpixel_shift = point(
            params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
            params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
        );
        let image = self
            .swash_cache
            .get_image(
                &mut self.font_system,
                CacheKey::new(
                    font.id(),
                    params.glyph_id.0 as u16,
                    (params.font_size * params.scale_factor).into(),
                    (subpixel_shift.x, subpixel_shift.y.trunc()),
                    cosmic_text::CacheKeyFlags::empty(),
                )
                .0,
            )
            .clone()
            .with_context(|| format!("no image for {params:?} in font {font:?}"))?;
        Ok(Bounds {
            origin: point(image.placement.left.into(), (-image.placement.top).into()),
            size: size(image.placement.width.into(), image.placement.height.into()),
        })
    }

    #[profiling::function]
    fn rasterize_glyph(
        &mut self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        } else {
            let bitmap_size = glyph_bounds.size;
            let font = &self.loaded_fonts[params.font_id.0].font;
            let subpixel_shift = point(
                params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
                params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
            );
            let mut image = self
                .swash_cache
                .get_image(
                    &mut self.font_system,
                    CacheKey::new(
                        font.id(),
                        params.glyph_id.0 as u16,
                        (params.font_size * params.scale_factor).into(),
                        (subpixel_shift.x, subpixel_shift.y.trunc()),
                        cosmic_text::CacheKeyFlags::empty(),
                    )
                    .0,
                )
                .clone()
                .with_context(|| format!("no image for {params:?} in font {font:?}"))?;

            if params.is_emoji {
                // Convert from RGBA to BGRA.
                for pixel in image.data.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
            }

            Ok((bitmap_size, image.data))
        }
    }

    /// This is used when cosmic_text has chosen a fallback font instead of using the requested
    /// font, typically to handle some unicode characters. When this happens, `loaded_fonts` may not
    /// yet have an entry for this fallback font, and so one is added.
    ///
    /// Note that callers shouldn't use this `FontId` somewhere that will retrieve the corresponding
    /// `LoadedFont.features`, as it will have an arbitrarily chosen or empty value. The only
    /// current use of this field is for the *input* of `layout_line`, and so it's fine to use
    /// `font_id_for_cosmic_id` when computing the *output* of `layout_line`.
    fn font_id_for_cosmic_id(&mut self, id: cosmic_text::fontdb::ID) -> FontId {
        if let Some(ix) = self
            .loaded_fonts
            .iter()
            .position(|loaded_font| loaded_font.font.id() == id)
        {
            FontId(ix)
        } else {
            let font = self.font_system.get_font(id).unwrap();
            let face = self.font_system.db().face(id).unwrap();

            let font_id = FontId(self.loaded_fonts.len());
            self.loaded_fonts.push(LoadedFont {
                font,
                features: CosmicFontFeatures::new(),
                is_known_emoji_font: check_is_known_emoji_font(&face.post_script_name),
            });

            font_id
        }
    }

    #[profiling::function]
    fn layout_line(&mut self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        let mut attrs_list = AttrsList::new(&Attrs::new());
        let mut offs = 0;
        for run in font_runs {
            let loaded_font = self.loaded_font(run.font_id);
            let font = self.font_system.db().face(loaded_font.font.id()).unwrap();

            attrs_list.add_span(
                offs..(offs + run.len),
                &Attrs::new()
                    .metadata(run.font_id.0)
                    .family(Family::Name(&font.families.first().unwrap().0))
                    .stretch(font.stretch)
                    .style(font.style)
                    .weight(font.weight)
                    .font_features(loaded_font.features.clone()),
            );
            offs += run.len;
        }

        let mut layout_lines = self.shape_line(text, &attrs_list, font_size);
        // A glyph id of 0 means no loaded font has the character. Ask
        // fontconfig which font covers it, as `fc-match` would, and load only
        // that file; scan every system font only when fontconfig cannot help.
        let mut rounds = 0;
        while !self.system_fonts_loaded {
            let requests = self.missing_glyph_requests(text, &layout_lines);
            if requests.is_empty() {
                break;
            }
            rounds += 1;
            if rounds > 4 || !self.load_fallback_from_fontconfig(&requests) {
                self.ensure_system_fonts_loaded();
            }
            layout_lines = self.shape_line(text, &attrs_list, font_size);
        }
        let layout = layout_lines.first().unwrap();

        let mut runs: Vec<ShapedRun> = Vec::new();
        for glyph in &layout.glyphs {
            let mut font_id = FontId(glyph.metadata);
            let mut loaded_font = self.loaded_font(font_id);
            if loaded_font.font.id() != glyph.font_id {
                font_id = self.font_id_for_cosmic_id(glyph.font_id);
                loaded_font = self.loaded_font(font_id);
            }
            let is_emoji = loaded_font.is_known_emoji_font;

            // HACK: Prevent crash caused by variation selectors.
            if glyph.glyph_id == 3 && is_emoji {
                continue;
            }

            let shaped_glyph = ShapedGlyph {
                id: GlyphId(glyph.glyph_id as u32),
                position: point(glyph.x.into(), glyph.y.into()),
                index: glyph.start,
                is_emoji,
            };

            if let Some(last_run) = runs
                .last_mut()
                .filter(|last_run| last_run.font_id == font_id)
            {
                last_run.glyphs.push(shaped_glyph);
            } else {
                runs.push(ShapedRun {
                    font_id,
                    glyphs: vec![shaped_glyph],
                });
            }
        }

        LineLayout {
            font_size,
            width: layout.w.into(),
            ascent: layout.max_ascent.into(),
            descent: layout.max_descent.into(),
            runs,
            len: text.len(),
        }
    }
}

impl TryFrom<&FontFeatures> for CosmicFontFeatures {
    type Error = anyhow::Error;

    fn try_from(features: &FontFeatures) -> Result<Self> {
        let mut result = CosmicFontFeatures::new();
        for feature in features.0.iter() {
            let name_bytes: [u8; 4] = feature
                .0
                .as_bytes()
                .try_into()
                .context("Incorrect feature flag format")?;

            let tag = cosmic_text::FeatureTag::new(&name_bytes);

            result.set(tag, feature.1);
        }
        Ok(result)
    }
}

impl From<RectF> for Bounds<f32> {
    fn from(rect: RectF) -> Self {
        Bounds {
            origin: point(rect.origin_x(), rect.origin_y()),
            size: size(rect.width(), rect.height()),
        }
    }
}

impl From<RectI> for Bounds<DevicePixels> {
    fn from(rect: RectI) -> Self {
        Bounds {
            origin: point(DevicePixels(rect.origin_x()), DevicePixels(rect.origin_y())),
            size: size(DevicePixels(rect.width()), DevicePixels(rect.height())),
        }
    }
}

impl From<Vector2I> for Size<DevicePixels> {
    fn from(value: Vector2I) -> Self {
        size(value.x().into(), value.y().into())
    }
}

impl From<RectI> for Bounds<i32> {
    fn from(rect: RectI) -> Self {
        Bounds {
            origin: point(rect.origin_x(), rect.origin_y()),
            size: size(rect.width(), rect.height()),
        }
    }
}

impl From<Point<u32>> for Vector2I {
    fn from(size: Point<u32>) -> Self {
        Vector2I::new(size.x as i32, size.y as i32)
    }
}

impl From<Vector2F> for Size<f32> {
    fn from(vec: Vector2F) -> Self {
        size(vec.x(), vec.y())
    }
}

impl From<FontWeight> for cosmic_text::Weight {
    fn from(value: FontWeight) -> Self {
        cosmic_text::Weight(value.0 as u16)
    }
}

impl From<FontStyle> for cosmic_text::Style {
    fn from(style: FontStyle) -> Self {
        match style {
            FontStyle::Normal => cosmic_text::Style::Normal,
            FontStyle::Italic => cosmic_text::Style::Italic,
            FontStyle::Oblique => cosmic_text::Style::Oblique,
        }
    }
}

fn font_into_properties(font: &crate::Font) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match font.style {
            crate::FontStyle::Normal => font_kit::properties::Style::Normal,
            crate::FontStyle::Italic => font_kit::properties::Style::Italic,
            crate::FontStyle::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(font.weight.0),
        stretch: Default::default(),
    }
}

fn face_info_into_properties(
    face_info: &cosmic_text::fontdb::FaceInfo,
) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match face_info.style {
            cosmic_text::Style::Normal => font_kit::properties::Style::Normal,
            cosmic_text::Style::Italic => font_kit::properties::Style::Italic,
            cosmic_text::Style::Oblique => font_kit::properties::Style::Oblique,
        },
        // both libs use the same values for weight
        weight: font_kit::properties::Weight(face_info.weight.0.into()),
        stretch: match face_info.stretch {
            cosmic_text::Stretch::Condensed => font_kit::properties::Stretch::CONDENSED,
            cosmic_text::Stretch::Expanded => font_kit::properties::Stretch::EXPANDED,
            cosmic_text::Stretch::ExtraCondensed => font_kit::properties::Stretch::EXTRA_CONDENSED,
            cosmic_text::Stretch::ExtraExpanded => font_kit::properties::Stretch::EXTRA_EXPANDED,
            cosmic_text::Stretch::Normal => font_kit::properties::Stretch::NORMAL,
            cosmic_text::Stretch::SemiCondensed => font_kit::properties::Stretch::SEMI_CONDENSED,
            cosmic_text::Stretch::SemiExpanded => font_kit::properties::Stretch::SEMI_EXPANDED,
            cosmic_text::Stretch::UltraCondensed => font_kit::properties::Stretch::ULTRA_CONDENSED,
            cosmic_text::Stretch::UltraExpanded => font_kit::properties::Stretch::ULTRA_EXPANDED,
        },
    }
}

fn check_is_known_emoji_font(postscript_name: &str) -> bool {
    // TODO: Include other common emoji fonts
    postscript_name == "NotoColorEmoji"
}

struct FallbackRequest {
    weight: u16,
    italic: bool,
    chars: Vec<char>,
}

/// Characters that never need a font of their own: controls, joiners and
/// variation selectors shape as part of their neighbours.
fn needs_fallback_font(c: char) -> bool {
    !c.is_control()
        && !c.is_whitespace()
        && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// The fontconfig language for the characters, so the user's per-language
/// font choices apply: Han characters are shared by Chinese, Japanese and
/// Korean, and the locale decides between them.
fn fallback_language(chars: &[char], locale: &str) -> Option<&'static str> {
    let locale = locale.to_ascii_lowercase().replace('_', "-");
    let has = |ranges: &[std::ops::RangeInclusive<u32>]| {
        chars
            .iter()
            .any(|&c| ranges.iter().any(|range| range.contains(&(c as u32))))
    };
    if has(&[0x3040..=0x30FF, 0x31F0..=0x31FF]) {
        return Some("ja");
    }
    if has(&[0x1100..=0x11FF, 0x3130..=0x318F, 0xAC00..=0xD7AF]) {
        return Some("ko");
    }
    if !has(&[
        0x2E80..=0x2FDF,
        0x3000..=0x303F,
        0x3400..=0x4DBF,
        0x4E00..=0x9FFF,
        0xF900..=0xFAFF,
        0xFF00..=0xFFEF,
        0x20000..=0x3FFFF,
    ]) {
        return None;
    }
    Some(if locale.starts_with("ja") {
        "ja"
    } else if locale.starts_with("ko") {
        "ko"
    } else if locale.starts_with("zh-tw") || locale.contains("hant") {
        "zh-tw"
    } else if locale.starts_with("zh-hk") || locale.starts_with("zh-mo") {
        "zh-hk"
    } else {
        "zh-cn"
    })
}

/// OpenType weights (100–900) on fontconfig's scale.
fn fontconfig_weight(weight: u16) -> i32 {
    match weight {
        ..=150 => 0,
        151..=250 => 40,
        251..=325 => 50,
        326..=375 => 75,
        376..=450 => 80,
        451..=550 => 100,
        551..=650 => 180,
        651..=750 => 200,
        751..=850 => 205,
        _ => 210,
    }
}

/// The font file and family fontconfig matches for the characters, as
/// `fc-match ':charset=…:lang=…:weight=…'` would.
fn fontconfig_fallback(
    request: &FallbackRequest,
    locale: &str,
) -> Option<(PathBuf, Option<String>)> {
    use fontconfig_sys::{FcResultMatch, constants, statics::LIB_RESULT};
    let fc = LIB_RESULT.as_ref().ok()?;
    let language = fallback_language(&request.chars, locale)
        .map(|language| std::ffi::CString::new(language).unwrap());
    // SAFETY: every object created here is destroyed before returning, and
    // the matched file name is copied out before its pattern is destroyed.
    unsafe {
        let pattern = (fc.FcPatternCreate)();
        if pattern.is_null() {
            return None;
        }
        let charset = (fc.FcCharSetCreate)();
        if !charset.is_null() {
            for &c in &request.chars {
                (fc.FcCharSetAddChar)(charset, c as u32);
            }
            (fc.FcPatternAddCharSet)(pattern, constants::FC_CHARSET.as_ptr(), charset);
            (fc.FcCharSetDestroy)(charset);
        }
        if let Some(language) = &language {
            (fc.FcPatternAddString)(
                pattern,
                constants::FC_LANG.as_ptr(),
                language.as_ptr().cast(),
            );
        }
        (fc.FcPatternAddInteger)(
            pattern,
            constants::FC_WEIGHT.as_ptr(),
            fontconfig_weight(request.weight),
        );
        (fc.FcPatternAddInteger)(
            pattern,
            constants::FC_SLANT.as_ptr(),
            if request.italic {
                constants::FC_SLANT_ITALIC
            } else {
                constants::FC_SLANT_ROMAN
            },
        );
        (fc.FcConfigSubstitute)(
            std::ptr::null_mut(),
            pattern,
            fontconfig_sys::FcMatchPattern,
        );
        (fc.FcDefaultSubstitute)(pattern);
        let mut result = FcResultMatch;
        let matched = (fc.FcFontMatch)(std::ptr::null_mut(), pattern, &mut result);
        (fc.FcPatternDestroy)(pattern);
        if matched.is_null() {
            return None;
        }
        let string = |key: &std::ffi::CStr| {
            let mut value = std::ptr::null_mut();
            ((fc.FcPatternGetString)(matched, key.as_ptr(), 0, &mut value) == FcResultMatch
                && !value.is_null())
            .then(|| std::ffi::CStr::from_ptr(value.cast()).to_bytes().to_vec())
        };
        let path = string(constants::FC_FILE).map(|bytes| {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_vec(bytes))
        });
        let family = string(constants::FC_FAMILY).and_then(|bytes| String::from_utf8(bytes).ok());
        (fc.FcPatternDestroy)(matched);
        Some((path?, family))
    }
}
