//! promo-text: turning a caption into pixels.
//!
//! Until now text was the one thing the core could not draw — captions were
//! rasterized by the host (CoreText on Apple), which is why a headless render
//! silently dropped them. This does the layout the app documents in
//! `VideoComposer.drawSubtitle`: a panel inset by the style's margins, the
//! text wrapped inside it, the background box sized to the text plus padding
//! and aligned within the panel.
//!
//! Deliberately not a general text engine: one styled block, no rich runs, no
//! bidi tailoring beyond what shaping gives for free.
//!
//! **Against CoreText.** Shaping and metrics match exactly — the same string
//! at the same size lands in an identical glyph bounding box. Weight does
//! not: CoreText dilates stems for light-on-dark text, so unsmoothed output
//! is about 7% lighter. [`TextStyle::smoothing`] recovers roughly half of
//! that by remapping coverage; the remainder would need real outline
//! emboldening, which is the honest next step if captions ever have to match
//! the Apple renderer pixel for pixel.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight};
use std::sync::{Mutex, OnceLock};

/// Where the text sits horizontally inside the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Leading,
    Center,
    Trailing,
}

impl Align {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "center" => Align::Center,
            "trailing" | "right" => Align::Trailing,
            _ => Align::Leading,
        }
    }
}

/// Everything the app's subtitle style carries, flattened.
#[derive(Debug, Clone)]
pub struct TextStyle {
    /// A family name, or None for the system UI font.
    pub font_family: Option<String>,
    pub font_size: f64,
    pub bold: bool,
    pub italic: bool,
    pub align: Align,
    /// Straight (non-premultiplied) RGBA, 0–255.
    pub text_rgba: [u8; 4],
    pub background_rgba: [u8; 4],
    pub padding: f64,
    pub corner_radius: f64,
    pub left_margin: f64,
    pub right_margin: f64,
    /// Distance from the TOP of the canvas, matching the app.
    pub vertical_margin: f64,
    /// Line height as a multiple of font size.
    pub line_height: f64,
    /// Letter spacing in canvas px, added after every glyph but the last on
    /// a line. Zero is the font's own spacing, and the zero path is exactly
    /// what it was before this existed.
    pub tracking: f64,
    /// The face's numeric weight (100–900). None falls back to `bold`,
    /// which only ever chose 700 or 400.
    pub weight: Option<u16>,
    /// Where the box hangs, when a placement rule says so — the same
    /// nine-anchor grid media layers use, only `anchor` and `offset` read
    /// (a caption's size is typography, not a rule). Present, it decides
    /// the position outright and the margins keep only their wrap-width
    /// job.
    pub placement: Option<promo_model::Placement>,
    /// Outline drawn around the glyphs, in canvas pixels. Zero width is no
    /// outline.
    ///
    /// This is what lets a caption sit straight on FOOTAGE with no plate
    /// behind it — the social-caption look — where plain text is grey mush
    /// the moment the frame behind it is bright. It lives inside the
    /// padding: the raster is exactly text-plus-padding, so a stroke wider
    /// than the padding is clipped rather than growing the box (which would
    /// move the caption and resize any plate).
    pub stroke_rgba: [u8; 4],
    pub stroke_width: f64,
    /// A soft drop shadow under everything else. Same padding budget.
    pub shadow_rgba: [u8; 4],
    pub shadow_radius: f64,
    pub shadow_offset: [f64; 2],
    /// Coverage gamma — "font smoothing".
    ///
    /// Glyph antialiasing is blended in sRGB space by the compositor, but
    /// sRGB is not linear: a 50%-covered edge pixel written as 127 carries
    /// only about 21% of white's linear luminance, so light text on a dark
    /// background renders visibly thinner than the outline. Measured against
    /// CoreText on the same string, font and size, unsmoothed output had 7%
    /// less ink for an identical glyph bounding box.
    ///
    /// `None` picks a value from the text colour: light text is thickened,
    /// dark text left alone (dark-on-light has the opposite bias and is much
    /// less pronounced). Set it explicitly to override.
    ///
    /// Measured on "Formulas without friction", Helvetica Neue Bold 54,
    /// white on #0E1726, mean ink over an identical 640x40 glyph box:
    /// unsmoothed 113.3, gamma 2.0 → 117.5, gamma 3.4 → 120.3, CoreText
    /// 122.1. The default is 2.0: it recovers half the gap without hardening
    /// edges. Closing the rest needs outline emboldening (stem darkening),
    /// which coverage remapping cannot do — see the crate docs.
    pub smoothing: Option<f64>,
    /// Styled runs (issue #42): the text in pieces with their own size,
    /// colour and weight. Non-empty, they are the text — the `text` a
    /// caller passes is not drawn.
    pub runs: Vec<StyledRun>,
    /// A paper plate in place of the flat panel.
    pub plate: Option<Plate>,
    /// The widest line's most, as a fraction of the canvas width: the
    /// type shrinks (never grows) until it fits.
    pub fit_width: Option<f64>,
}

/// One piece of a caption's text with its own look.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StyledRun {
    pub text: String,
    /// None: the caption's size.
    pub font_size: Option<f64>,
    /// None: the caption's colour.
    pub rgba: Option<[u8; 4]>,
    /// None: the caption's weight.
    pub weight: Option<u16>,
    /// Continues the line before it rather than starting one.
    pub same_line: bool,
}

/// The paper a card is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plate {
    /// Cream, ruled, a torn foot and a soft shadow.
    IndexCard,
    /// A kraft luggage tag: a point and a punched hole on the left.
    Tag,
    /// A strip of masking tape with torn ends.
    Tape,
}

impl Plate {
    pub fn parse(name: &str) -> Option<Plate> {
        match name {
            "indexCard" => Some(Plate::IndexCard),
            "tag" => Some(Plate::Tag),
            "tape" => Some(Plate::Tape),
            _ => None,
        }
    }

    /// The paper's own colour, when the caption names none.
    fn paper(self) -> [u8; 4] {
        match self {
            Plate::IndexCard => [247, 240, 224, 255],
            Plate::Tag => [214, 182, 136, 255],
            Plate::Tape => [240, 228, 176, 225],
        }
    }
}

/// The text runs say, lines joined by newlines.
pub fn runs_text(runs: &[StyledRun]) -> String {
    let mut out = String::new();
    for (i, run) in runs.iter().enumerate() {
        if i > 0 && !run.same_line {
            out.push('\n');
        }
        out.push_str(&run.text);
    }
    out
}

impl TextStyle {
    /// Every LENGTH in this style multiplied by `factor`, for rasterizing the
    /// same caption at a denser texture size.
    ///
    /// Destructured WITHOUT `..` on purpose: a new field on `TextStyle` stops
    /// this function compiling until someone decides whether it is a length.
    /// The last two added without that decision — `stroke_width` and
    /// `shadow_radius` — were left out of the caller's hand-written list, and
    /// an export denser than the canvas drew the outline and the shadow at a
    /// fraction of their size while the glyphs scaled correctly.
    pub fn scaled_lengths(&self, factor: f64) -> Self {
        let TextStyle {
            font_family,
            font_size,
            bold,
            italic,
            align,
            text_rgba,
            background_rgba,
            padding,
            corner_radius,
            left_margin,
            right_margin,
            vertical_margin,
            line_height,
            tracking,
            weight,
            stroke_rgba,
            stroke_width,
            shadow_rgba,
            shadow_radius,
            shadow_offset,
            placement,
            smoothing,
            runs,
            plate,
            fit_width,
        } = self;
        TextStyle {
            font_family: font_family.clone(),
            font_size: font_size * factor,
            bold: *bold,
            italic: *italic,
            align: *align,
            text_rgba: *text_rgba,
            background_rgba: *background_rgba,
            padding: padding * factor,
            corner_radius: corner_radius * factor,
            left_margin: left_margin * factor,
            right_margin: right_margin * factor,
            vertical_margin: vertical_margin * factor,
            // A multiple of the font size, which already scaled.
            line_height: *line_height,
            // A length: tracking is px at the caption's own size, so a
            // denser texture must open the letters by the same factor.
            tracking: tracking * factor,
            // A weight is not a length.
            weight: *weight,
            stroke_rgba: *stroke_rgba,
            stroke_width: stroke_width * factor,
            shadow_rgba: *shadow_rgba,
            shadow_radius: shadow_radius * factor,
            shadow_offset: [shadow_offset[0] * factor, shadow_offset[1] * factor],
            // The offset is a length; the anchor is not.
            placement: placement.as_ref().map(|rule| {
                let mut scaled = rule.clone();
                if let Some(offset) = scaled.offset {
                    scaled.offset = Some([offset[0] * factor, offset[1] * factor]);
                }
                scaled
            }),
            // Coverage gamma — dimensionless.
            smoothing: *smoothing,
            // A run's size is a length; its colour and weight are not.
            runs: runs
                .iter()
                .map(|r| StyledRun {
                    font_size: r.font_size.map(|f| f * factor),
                    ..r.clone()
                })
                .collect(),
            plate: *plate,
            // A fraction of the canvas, which scales with it.
            fit_width: *fit_width,
        }
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_family: None,
            stroke_rgba: [0, 0, 0, 0],
            stroke_width: 0.0,
            shadow_rgba: [0, 0, 0, 0],
            shadow_radius: 0.0,
            shadow_offset: [0.0, 0.0],
            font_size: 72.0,
            bold: true,
            italic: false,
            align: Align::Center,
            text_rgba: [255, 255, 255, 255],
            background_rgba: [0, 0, 0, 178],
            padding: 16.0,
            corner_radius: 8.0,
            left_margin: 60.0,
            right_margin: 60.0,
            vertical_margin: 80.0,
            line_height: 1.25,
            tracking: 0.0,
            weight: None,
            placement: None,
            smoothing: None,
            runs: Vec::new(),
            plate: None,
            fit_width: None,
        }
    }
}

/// The face weight a style asks for: its own number, or the bold flag's
/// 700/400 — which is every weight anything could say before `weight`.
fn style_weight(style: &TextStyle) -> Weight {
    match style.weight {
        Some(value) => Weight(value.clamp(1, 1000)),
        None if style.bold => Weight::BOLD,
        None => Weight::NORMAL,
    }
}

/// The nearest weight the FAMILY actually has.
///
/// Asked for a weight no face in the family provides, the font stack does
/// not stay put and pick the closest one — it leaves the family. On this
/// Mac "Helvetica Neue" at heavy came back as a stranger face lighter than
/// its own bold, and at black as Helvetica Neue CONDENSED Black: a heavy
/// headline rendered NARROWER than a bold one. Snapping here keeps every
/// weight inside the family and off the condensed faces, so the ladder is
/// monotone and "heavy" on a family that stops at bold is bold.
fn snap_weight(fonts: &FontSystem, family: &ResolvedFamily, want: Weight, italic: bool) -> Weight {
    let ResolvedFamily::Named(name) = family else {
        // A generic family is the font stack's own choice of face; there is
        // no list to snap against.
        return want;
    };
    let faces: Vec<&cosmic_text::fontdb::FaceInfo> = fonts
        .db()
        .faces()
        .filter(|face| face.families.iter().any(|(n, _)| n == name))
        .collect();
    if faces.is_empty() {
        return want;
    }
    // Normal-width faces unless the family has none: a condensed face is a
    // different typeface, not a heavier one.
    let normal: Vec<&&cosmic_text::fontdb::FaceInfo> = faces
        .iter()
        .filter(|f| f.stretch == cosmic_text::fontdb::Stretch::Normal)
        .collect();
    let pool: Vec<&&cosmic_text::fontdb::FaceInfo> = if normal.is_empty() {
        faces.iter().collect()
    } else {
        normal
    };
    // And the requested slant, unless the family has none of it.
    let slanted: Vec<&&&cosmic_text::fontdb::FaceInfo> = pool
        .iter()
        .filter(|f| (f.style == cosmic_text::fontdb::Style::Normal) != italic)
        .collect();
    let pool: Vec<&&cosmic_text::fontdb::FaceInfo> = if slanted.is_empty() {
        pool
    } else {
        slanted.into_iter().copied().collect()
    };
    // A variable face draws any weight its `wght` axis spans — the system's
    // rounded design is ONE such file, which the database lists once, at
    // its default 400. Snapping to that listed weight made every rounded
    // headline Regular; the axis is the real list.
    if let Some(range) = pool.iter().find_map(|face| weight_axis(fonts, face.id)) {
        return Weight((want.0 as f32).clamp(range.0, range.1).round() as u16);
    }
    let heavier_first = want.0 > 500;
    pool.iter()
        .map(|face| face.weight)
        .min_by_key(|w| {
            let distance = w.0.abs_diff(want.0);
            // A tie goes the way the request was heading, so 600 between a
            // 500 and a 700 picks the 700.
            let tie = if heavier_first { u16::MAX - w.0 } else { w.0 };
            (distance, tie)
        })
        .unwrap_or(want)
}

/// The `wght` axis of a variable face, as (min, max); `None` for a face
/// with one weight.
fn weight_axis(fonts: &FontSystem, id: cosmic_text::fontdb::ID) -> Option<(f32, f32)> {
    fonts
        .db()
        .with_face_data(id, |data, index| {
            let face = ttf_parser::Face::parse(data, index).ok()?;
            face.variation_axes()
                .into_iter()
                .find(|axis| axis.tag == ttf_parser::Tag::from_bytes(b"wght"))
                .map(|axis| (axis.min_value, axis.max_value))
        })
        .flatten()
}

/// Distance from every pixel to the nearest covered one, by two chamfer
/// passes. O(w·h) and round enough for an outline; a separable max filter
/// would give square corners on round letters.
fn distance_to_ink(mask: &[f32], width: usize, height: usize) -> Vec<f32> {
    const NEAR: f32 = 1.0;
    const DIAG: f32 = std::f32::consts::SQRT_2;
    let far = (width + height) as f32;
    let mut dist: Vec<f32> = mask
        .iter()
        .map(|&a| if a >= 0.5 { 0.0 } else { far })
        .collect();
    let at = |x: usize, y: usize| y * width + x;
    for y in 0..height {
        for x in 0..width {
            let mut d = dist[at(x, y)];
            if y > 0 {
                d = d.min(dist[at(x, y - 1)] + NEAR);
                if x > 0 {
                    d = d.min(dist[at(x - 1, y - 1)] + DIAG);
                }
                if x + 1 < width {
                    d = d.min(dist[at(x + 1, y - 1)] + DIAG);
                }
            }
            if x > 0 {
                d = d.min(dist[at(x - 1, y)] + NEAR);
            }
            dist[at(x, y)] = d;
        }
    }
    for y in (0..height).rev() {
        for x in (0..width).rev() {
            let mut d = dist[at(x, y)];
            if y + 1 < height {
                d = d.min(dist[at(x, y + 1)] + NEAR);
                if x + 1 < width {
                    d = d.min(dist[at(x + 1, y + 1)] + DIAG);
                }
                if x > 0 {
                    d = d.min(dist[at(x - 1, y + 1)] + DIAG);
                }
            }
            if x + 1 < width {
                d = d.min(dist[at(x + 1, y)] + NEAR);
            }
            dist[at(x, y)] = d;
        }
    }
    dist
}

/// A separable box blur, run three times — close enough to a gaussian for a
/// shadow, and linear in the radius rather than quadratic.
fn blur_mask(mask: &[f32], width: usize, height: usize, radius: f64) -> Vec<f32> {
    // THREE passes approximate a gaussian of sigma ≈ radius only when each
    // pass is a THIRD of it. Running each pass at the full radius spreads
    // the alpha roughly 1.7x too far and collapses the peak, which is why a
    // "radius 10" shadow read as a barely-there smudge instead of a shadow.
    let per_pass = (radius / 3.0).max(0.0);
    if per_pass <= 0.0 || width == 0 || height == 0 {
        return mask.to_vec();
    }
    // A box radius has to be a whole number of pixels, and ROUNDING it made
    // the control coarse in a way nothing on screen explained: 8, 9 and 10
    // all rounded to 3 and blurred identically, so two steps in every three
    // did nothing while the number above the slider kept moving. Blend the
    // two neighbouring box radii instead — the softness then follows the
    // value, and a radius that lands exactly on a whole box (9 → 3) still
    // renders exactly as it did before.
    let lower_radius = per_pass.floor();
    let fraction = (per_pass - lower_radius) as f32;
    let lower_radius = lower_radius as usize;
    let lower = if lower_radius == 0 {
        mask.to_vec()
    } else {
        box_blur3(mask, width, height, lower_radius)
    };
    if fraction < 1e-4 {
        return lower;
    }
    let upper = box_blur3(mask, width, height, lower_radius + 1);
    lower
        .iter()
        .zip(&upper)
        .map(|(a, b)| a + (b - a) * fraction)
        .collect()
}

/// Three box passes at radius `r`, horizontal then vertical each time.
fn box_blur3(mask: &[f32], width: usize, height: usize, r: usize) -> Vec<f32> {
    let mut src = mask.to_vec();
    let mut dst = vec![0.0f32; src.len()];
    for _ in 0..3 {
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut n) = (0.0f32, 0.0f32);
                for k in x.saturating_sub(r)..=(x + r).min(width - 1) {
                    sum += src[y * width + k];
                    n += 1.0;
                }
                dst[y * width + x] = sum / n.max(1.0);
            }
        }
        std::mem::swap(&mut src, &mut dst);
        for x in 0..width {
            for y in 0..height {
                let (mut sum, mut n) = (0.0f32, 0.0f32);
                for k in y.saturating_sub(r)..=(y + r).min(height - 1) {
                    sum += src[k * width + x];
                    n += 1.0;
                }
                dst[y * width + x] = sum / n.max(1.0);
            }
        }
        std::mem::swap(&mut src, &mut dst);
    }
    src
}

/// Where one reveal unit — a grapheme, a word, or a whole line — sits inside
/// the raster.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnitSpan {
    /// Visual line, counting wrapped lines separately.
    pub line: u32,
    /// Raster-space x of the unit's left and right edges, padding included.
    pub start_x: f64,
    pub end_x: f64,
    /// Byte offset in [`RevealLayout::text`] where the unit starts: what
    /// times a character or a line inside the word it belongs to.
    pub byte: usize,
}

/// The geometry a reveal needs: where every unit is, in a raster laid out for
/// the WHOLE string.
///
/// Laid out whole on purpose. Re-rasterizing a growing prefix would re-flow
/// it — the measured width decides the box, the box decides the position — so
/// a centred caption would slide as it typed, and every frame would miss the
/// raster cache. The reveal is a crop of one stable picture.
#[derive(Debug, Clone, PartialEq)]
pub struct RevealLayout {
    /// The text laid out (trimmed): what each unit's `byte` counts in.
    pub text: String,
    pub units: Vec<UnitSpan>,
    /// Raster-space y of each line's top, padding included.
    pub line_tops: Vec<f64>,
    pub line_height: f64,
    /// Raster size, so a caller can turn spans into texture fractions.
    pub width: f64,
    pub height: f64,
}

/// Where each reveal unit sits, for text laid out exactly as `rasterize`
/// lays it out.
pub fn reveal_layout(
    text: &str,
    canvas_width: f64,
    canvas_height: f64,
    style: &TextStyle,
    by: RevealBy,
) -> Option<RevealLayout> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let box_ = measure(text, canvas_width, canvas_height, style)?;
    // Laid out exactly as `rasterize` lays it out — same font resolution,
    // same metrics, same wrap width — or the spans would describe a picture
    // nobody drew.
    // The SHARED font system, like every other layout here. A fresh one had
    // no iOS fallback — fontdb finds no fonts there, so it came up empty and
    // the shaper panicked ("no default font found"): on iOS every frame with
    // a revealing caption failed to draw (review 2026-09-27, P2-25). It also
    // re-scanned the system's fonts on every call.
    let mut guard = font_system().lock().expect("font system");
    let fonts = &mut *guard;
    let resolved = resolve_family(fonts, style.font_family.as_deref());
    let metrics = Metrics::new(
        style.font_size as f32,
        (style.font_size * style.line_height) as f32,
    );
    // Decided before the buffer borrows the font system.
    let weight = snap_weight(fonts, &resolved, style_weight(style), style.italic);
    let cjk = cjk_family(fonts, &resolved, text).map(|name| {
        let weight = snap_weight(
            fonts,
            &ResolvedFamily::Named(name.clone()),
            style_weight(style),
            style.italic,
        );
        (name, weight)
    });
    let mut buffer = Buffer::new(fonts, metrics);
    let mut buffer = buffer.borrow_with(fonts);
    buffer.set_size(Some(box_.text_width as f32), None);
    let family = match &resolved {
        ResolvedFamily::Named(name) => Family::Name(name),
        ResolvedFamily::Serif => Family::Serif,
        ResolvedFamily::Monospace => Family::Monospace,
        ResolvedFamily::SansSerif => Family::SansSerif,
    };
    let attrs = Attrs::new()
        .family(family)
        .weight(weight)
        .style(if style.italic {
            Style::Italic
        } else {
            Style::Normal
        });
    let cjk_attrs = cjk
        .as_ref()
        .map(|(name, weight)| attrs.clone().family(Family::Name(name)).weight(*weight));
    set_text_with_cjk(&mut buffer, text, &attrs, cjk_attrs.as_ref());
    buffer.shape_until_scroll(true);

    let padding = style.padding;
    let mut units: Vec<UnitSpan> = Vec::new();
    let mut line_tops: Vec<f64> = Vec::new();

    let tracking = style.tracking;
    let inner_width = box_.width - padding * 2.0;
    // Where each paragraph starts in `text`: a glyph's byte range counts in
    // its paragraph (cosmic-text's buffer line), split at line feeds.
    let paragraph_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    // Where a word starts inside a run of a script written without spaces,
    // as the tokenizer cuts it: a synced reveal maps its words unit for unit.
    let word_starts: std::collections::HashSet<usize> =
        if by == RevealBy::Word && text.chars().any(promo_model::speech::is_unspaced) {
            let offsets: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
            promo_model::speech::tokenize(text)
                .units
                .iter()
                .filter_map(|unit| offsets.get(unit[0] as usize).copied())
                .collect()
        } else {
            Default::default()
        };
    for (line, run) in buffer.layout_runs().enumerate() {
        let base = paragraph_starts.get(run.line_i).copied().unwrap_or(0);
        // The same step the rasterizer applies, and the same nudge, so a
        // reveal wipes exactly the letters it is drawing rather than a box
        // beside them.
        let run_width = run.line_w as f64 + tracking * (run.glyphs.len().max(1) - 1) as f64;
        let aligned = match style.align {
            Align::Leading => 0.0,
            Align::Center => ((inner_width - run_width) / 2.0).max(0.0),
            Align::Trailing => (inner_width - run_width).max(0.0),
        };
        let shift = |index: usize| tracking * index as f64 + aligned;
        line_tops.push(padding + line as f64 * metrics.line_height as f64);
        match by {
            // One span for the whole line, left edge to right edge.
            RevealBy::Line => units.push(UnitSpan {
                line: line as u32,
                start_x: padding + aligned,
                end_x: padding + aligned + run_width,
                byte: base + run.glyphs.iter().map(|g| g.start).min().unwrap_or(0),
            }),
            RevealBy::Character => {
                // By CLUSTER, not byte: a glyph carries the byte range of the
                // cluster it belongs to, so an emoji or a combining accent is
                // one tick of the typewriter rather than several.
                let mut cluster = usize::MAX;
                for (index, glyph) in run.glyphs.iter().enumerate() {
                    let (left, right) = (
                        padding + glyph.x as f64 + shift(index),
                        padding + (glyph.x + glyph.w) as f64 + shift(index),
                    );
                    if glyph.start != cluster {
                        cluster = glyph.start;
                        units.push(UnitSpan {
                            line: line as u32,
                            start_x: left,
                            end_x: right,
                            byte: base + glyph.start,
                        });
                    } else if let Some(last) = units.last_mut() {
                        last.end_x = last.end_x.max(right);
                    }
                }
            }
            RevealBy::Word => {
                // The shaper does not hand back word boundaries, so they come
                // from the run's own text by byte range. Glyphs are matched by
                // range rather than by counting: at a soft wrap the trailing
                // space is dropped from the run entirely, so counts drift.
                let mut current: Option<UnitSpan> = None;
                for (index, glyph) in run.glyphs.iter().enumerate() {
                    let text_of = run.text.get(glyph.start..glyph.end).unwrap_or("");
                    let is_space =
                        !text_of.is_empty() && text_of.chars().all(|c| c.is_whitespace());
                    if is_space {
                        if let Some(span) = current.take() {
                            units.push(span);
                        }
                        continue;
                    }
                    // A script without spaces: the next word starts here.
                    if word_starts.contains(&(base + glyph.start))
                        && current
                            .as_ref()
                            .is_some_and(|c| c.byte != base + glyph.start)
                    {
                        if let Some(span) = current.take() {
                            units.push(span);
                        }
                    }
                    let left = padding + glyph.x as f64 + shift(index);
                    let right = padding + (glyph.x + glyph.w) as f64 + shift(index);
                    match current.as_mut() {
                        Some(span) => {
                            span.start_x = span.start_x.min(left);
                            span.end_x = span.end_x.max(right);
                        }
                        None => {
                            current = Some(UnitSpan {
                                line: line as u32,
                                start_x: left,
                                end_x: right,
                                byte: base + glyph.start,
                            })
                        }
                    }
                }
                if let Some(span) = current.take() {
                    units.push(span);
                }
            }
        }
    }

    Some(RevealLayout {
        text: text.to_string(),
        units,
        line_tops,
        line_height: metrics.line_height as f64,
        width: box_.width,
        height: box_.height,
    })
}

/// Which unit a reveal walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealBy {
    Character,
    Word,
    Line,
}

/// A rasterized caption and where it belongs on the canvas.
#[derive(Debug, Clone)]
pub struct RasterizedText {
    /// Straight RGBA rows, `width * height * 4`.
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Top-left position in canvas coordinates, y down — what the compositor
    /// wants. The app's rule is stated bottom-up; the conversion happens here
    /// so no caller has to remember which way is up.
    pub x: f64,
    pub y: f64,
    /// How many lines it wrapped to.
    pub lines: u32,
}

/// What `resolve_family` settled on.
#[derive(Debug)]
enum ResolvedFamily {
    Named(String),
    SansSerif,
    Serif,
    Monospace,
}

/// "system": Helvetica Neue wherever it is installed — every Mac and every
/// iPhone — so a caption is the same picture whether or not someone
/// installed SF Pro, and the editor draws it in the same face (review
/// 2026-09-27, P2-29). SF Pro came first here once, and a render changed
/// with the machine's fonts. (SF itself is a variable font fontdb reads at
/// Regular only; Helvetica Neue has every weight.) After it, Helvetica's
/// metric twins, then the common sans faces.
const UI_SANS: &[&str] = &[
    "Helvetica Neue",
    "Helvetica",
    "Liberation Sans",
    "Arimo",
    "Nimbus Sans",
    "Inter",
    "Segoe UI",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];

/// "rounded": the system's rounded design, then rounded faces; a machine
/// with none falls back to the UI sans.
const ROUNDED: &[&str] = &[
    ".SF NS Rounded",
    "SF Pro Rounded",
    "Arial Rounded MT Bold",
    "Nunito",
    "Varela Round",
];

/// "serif": the system's serif design (New York), then the common serifs.
const SERIF: &[&str] = &[
    ".New York",
    "New York",
    "Georgia",
    "Times New Roman",
    "Liberation Serif",
    "Tinos",
    "DejaVu Serif",
];

/// "monospaced": the system's monospace (SF Mono), then Menlo and the common
/// monospaced faces.
const MONO: &[&str] = &[
    ".SF NS Mono",
    "SF Mono",
    "Menlo",
    "Liberation Mono",
    "Cousine",
    "DejaVu Sans Mono",
];

/// The first family of `chain` this font database has.
fn first_installed(fonts: &FontSystem, chain: &[&str]) -> Option<String> {
    chain
        .iter()
        .find(|candidate| has_family(fonts, candidate))
        .map(|family| (*family).to_string())
}

/// Lowercased with spaces, hyphens and underscores removed, so the name a
/// project stores can be compared with the name the system installed.
fn normalized_family(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// The installed family matching `name`, if any.
///
/// Projects store the app's wire spelling — "georgia", "markerFelt",
/// "timesNewRoman" — while the installed families are "Georgia", "Marker
/// Felt", "Times New Roman". An exact comparison missed EVERY curated font,
/// which then fell through to the UI sans below: the picker previewed
/// Georgia and the video rendered Helvetica, with no error anywhere. The
/// prefix pass is for names that carry a suffix the wire spelling omits,
/// such as "chalkboard" against "Chalkboard SE".
fn matching_family(fonts: &FontSystem, name: &str) -> Option<String> {
    let wanted = normalized_family(name);
    if wanted.is_empty() {
        return None;
    }
    let mut prefix_match: Option<String> = None;
    for face in fonts.db().faces() {
        for (family, _) in face.families.iter() {
            let candidate = normalized_family(family);
            if candidate == wanted {
                return Some(family.clone());
            }
            if prefix_match.is_none() && candidate.starts_with(&wanted) {
                prefix_match = Some(family.clone());
            }
        }
    }
    prefix_match
}

fn has_family(fonts: &FontSystem, name: &str) -> bool {
    matching_family(fonts, name).is_some()
}

/// Libre stand-ins for the curated Apple faces, consulted only after the
/// named family itself came up absent. Ordered best-first: metric-compatible
/// where one exists — Liberation and the URW base35 clones cover the
/// classics, Gelasio is Georgia's — same-spirit otherwise. A miss on every
/// candidate still falls through to the UI sans, so this table only ever
/// upgrades the degradation: a Linux render of a Mac-authored project gets
/// "a serif shaped like Times" instead of "the system sans".
const STAND_INS: &[(&str, &[&str])] = &[
    (
        "helveticaneue",
        &["Liberation Sans", "Arimo", "Nimbus Sans"],
    ),
    ("avenirnext", &["Nunito", "URW Gothic"]),
    ("gillsans", &["Gillius ADF", "Lato"]),
    ("futura", &["URW Gothic", "Jost", "Century Gothic"]),
    ("trebuchetms", &["Fira Sans", "DejaVu Sans"]),
    ("georgia", &["Gelasio", "P052"]),
    ("palatino", &["P052", "TeX Gyre Pagella", "URW Palladio L"]),
    (
        "timesnewroman",
        &["Liberation Serif", "Tinos", "Nimbus Roman", "FreeSerif"],
    ),
    ("americantypewriter", &["Nimbus Mono PS", "Liberation Mono"]),
    (
        "couriernew",
        &["Liberation Mono", "Cousine", "Nimbus Mono PS", "FreeMono"],
    ),
    ("chalkboard", &["Comic Neue", "Comic Relief"]),
    ("markerfelt", &["Comic Neue", "Comic Relief"]),
    ("snellroundhand", &["Z003", "URW Chancery L"]),
];

/// The first installed stand-in for a curated name, from the given table —
/// injectable so a test can prove the mechanism with a font database it
/// built itself, on a machine whose installed fonts it knows nothing about.
fn stand_in_from(fonts: &FontSystem, name: &str, table: &[(&str, &[&str])]) -> Option<String> {
    let wanted = normalized_family(name);
    let (_, candidates) = table.iter().find(|(key, _)| *key == wanted)?;
    candidates
        .iter()
        .find_map(|candidate| matching_family(fonts, candidate))
}

fn resolve_family(fonts: &mut FontSystem, requested: Option<&str>) -> ResolvedFamily {
    // The app's four system designs, each an explicit chain — the same
    // families the app's editor draws them in — rather than whatever fontdb
    // calls its default serif or mono, and "rounded" no longer falls
    // through to plain sans.
    match requested {
        Some("rounded") => {
            if let Some(family) = first_installed(fonts, ROUNDED) {
                return ResolvedFamily::Named(family);
            }
        }
        Some("serif") => {
            return first_installed(fonts, SERIF)
                .map(ResolvedFamily::Named)
                .unwrap_or(ResolvedFamily::Serif)
        }
        Some("monospaced") | Some("mono") | Some("monospace") => {
            return first_installed(fonts, MONO)
                .map(ResolvedFamily::Named)
                .unwrap_or(ResolvedFamily::Monospace)
        }
        // A named font that exists wins; one that does not falls through to
        // the UI sans below, rather than silently handing back whatever
        // fontdb happens to default to.
        Some(name) if name != "system" && name != "rounded" && !name.is_empty() => {
            if let Some(family) = matching_family(fonts, name) {
                return ResolvedFamily::Named(family);
            }
            if let Some(family) = stand_in_from(fonts, name, STAND_INS) {
                return ResolvedFamily::Named(family);
            }
        }
        _ => {}
    }
    first_installed(fonts, UI_SANS)
        .map(ResolvedFamily::Named)
        .unwrap_or(ResolvedFamily::SansSerif)
}

/// Process-wide font system. Discovery scans the OS font directories, which
/// costs tens of milliseconds — far too much to repeat per frame of a video.
/// The outlines of `text` set in `family` (bold, italic): every glyph's
/// closed contours as polylines, all glyphs together, in EM units — the
/// text is 1 em tall at its size — y up, centred on the text's box. Curves
/// are flattened to `curve_segments` straight pieces each. `None` when
/// nothing shapes to a glyph: empty text, or no font on this host.
pub struct TextOutlines {
    pub contours: Vec<Vec<[f32; 2]>>,
    pub width: f32,
    pub height: f32,
}

pub fn outlines(
    text: &str,
    family: Option<&str>,
    bold: bool,
    italic: bool,
    curve_segments: usize,
) -> Option<TextOutlines> {
    const EM: f32 = 100.0;
    struct Placed {
        font_id: cosmic_text::fontdb::ID,
        glyph_id: u16,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
    }
    let mut fonts = font_system().lock().ok()?;
    let resolved = resolve_family(&mut fonts, family);
    let cjk = cjk_family(&fonts, &resolved, text);
    let placed: Vec<Placed> = {
        let metrics = Metrics::new(EM, EM * 1.2);
        let mut buffer = Buffer::new(&mut fonts, metrics);
        let mut buffer = buffer.borrow_with(&mut fonts);
        buffer.set_size(None, None);
        let family = match &resolved {
            ResolvedFamily::Named(name) => Family::Name(name),
            ResolvedFamily::Serif => Family::Serif,
            ResolvedFamily::Monospace => Family::Monospace,
            ResolvedFamily::SansSerif => Family::SansSerif,
        };
        let attrs = Attrs::new()
            .family(family)
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if italic { Style::Italic } else { Style::Normal });
        let cjk_attrs = cjk
            .as_ref()
            .map(|name| attrs.clone().family(Family::Name(name)));
        set_text_with_cjk(&mut buffer, text, &attrs, cjk_attrs.as_ref());
        buffer.shape_until_scroll(true);
        let mut placed = Vec::new();
        for run in buffer.layout_runs() {
            for g in run.glyphs {
                placed.push(Placed {
                    font_id: g.font_id,
                    glyph_id: g.glyph_id,
                    x: g.x + g.x_offset,
                    y: run.line_y + g.y - g.y_offset,
                    size: g.font_size,
                    weight: g.font_weight,
                });
            }
        }
        placed
    };
    let mut contours: Vec<Vec<[f32; 2]>> = Vec::new();
    for g in placed {
        let Some(index) = fonts.db().face(g.font_id).map(|info| info.index) else {
            continue;
        };
        let Some(font) = fonts.get_font(g.font_id, g.weight) else {
            continue;
        };
        let Ok(mut face) = ttf_parser::Face::parse(font.data(), index) else {
            continue;
        };
        // A variable face (the system's rounded design is one file) draws
        // the weight the layout chose, not its default instance.
        if face.is_variable() {
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), g.weight.0 as f32);
        }
        let scale = g.size / face.units_per_em() as f32;
        let mut flat = Flattener {
            contours: Vec::new(),
            current: Vec::new(),
            last: [0.0, 0.0],
            segments: curve_segments.max(1),
            origin: [g.x, g.y],
            scale,
        };
        if face
            .outline_glyph(ttf_parser::GlyphId(g.glyph_id), &mut flat)
            .is_some()
        {
            contours.extend(flat.finish());
        }
    }
    if contours.is_empty() {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for c in &contours {
        for p in c {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
    }
    let (cx, cy) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
    for c in &mut contours {
        for p in c.iter_mut() {
            // Layout space is y-down; the body stands y-up.
            *p = [(p[0] - cx) / EM, -(p[1] - cy) / EM];
        }
    }
    Some(TextOutlines {
        contours,
        width: (max_x - min_x) / EM,
        height: (max_y - min_y) / EM,
    })
}

/// Collects a glyph's outline as closed polylines in layout space, curves
/// flattened to a fixed number of pieces.
struct Flattener {
    contours: Vec<Vec<[f32; 2]>>,
    current: Vec<[f32; 2]>,
    last: [f32; 2],
    segments: usize,
    origin: [f32; 2],
    scale: f32,
}

impl Flattener {
    fn map(&self, x: f32, y: f32) -> [f32; 2] {
        // Font units are y-up; the layout is y-down.
        [
            self.origin[0] + x * self.scale,
            self.origin[1] - y * self.scale,
        ]
    }
    fn take(&mut self) {
        if self.current.len() >= 3 {
            if let (Some(f), Some(l)) =
                (self.current.first().copied(), self.current.last().copied())
            {
                if (f[0] - l[0]).abs() < 1e-4 && (f[1] - l[1]).abs() < 1e-4 {
                    self.current.pop();
                }
            }
            if self.current.len() >= 3 {
                self.contours.push(std::mem::take(&mut self.current));
                return;
            }
        }
        self.current.clear();
    }
    fn finish(mut self) -> Vec<Vec<[f32; 2]>> {
        self.take();
        self.contours
    }
}

impl ttf_parser::OutlineBuilder for Flattener {
    fn move_to(&mut self, x: f32, y: f32) {
        self.take();
        let p = self.map(x, y);
        self.current.push(p);
        self.last = p;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.current.push(p);
        self.last = p;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, c, p) = (self.last, self.map(x1, y1), self.map(x, y));
        for i in 1..=self.segments {
            let t = i as f32 / self.segments as f32;
            let u = 1.0 - t;
            self.current.push([
                u * u * a[0] + 2.0 * u * t * c[0] + t * t * p[0],
                u * u * a[1] + 2.0 * u * t * c[1] + t * t * p[1],
            ]);
        }
        self.last = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, c1, c2, p) = (
            self.last,
            self.map(x1, y1),
            self.map(x2, y2),
            self.map(x, y),
        );
        for i in 1..=self.segments {
            let t = i as f32 / self.segments as f32;
            let u = 1.0 - t;
            let (uu, tt) = (u * u, t * t);
            self.current.push([
                uu * u * a[0] + 3.0 * uu * t * c1[0] + 3.0 * u * tt * c2[0] + tt * t * p[0],
                uu * u * a[1] + 3.0 * uu * t * c1[1] + 3.0 * u * tt * c2[1] + tt * t * p[1],
            ]);
        }
        self.last = p;
    }
    fn close(&mut self) {
        self.take();
    }
}

/// Han and kana, with the marks and full-width forms written among them.
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
        | 0x3000..=0x30FF | 0x31F0..=0x31FF | 0xFF00..=0xFFEF)
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F)
}

/// Sans families for Japanese and Chinese, best first, across the platforms.
/// A shaper left to itself looks for one family, and on macOS that one is out
/// of reach of a font scan: each character then landed in whatever face had
/// it, thin serif beside bold sans.
const JAPANESE_FAMILIES: &[&str] = &[
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "Yu Gothic",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "Source Han Sans JP",
    "IPAGothic",
];
const CHINESE_FAMILIES: &[&str] = &[
    "PingFang SC",
    "Hiragino Sans GB",
    "Heiti SC",
    "Microsoft YaHei",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "WenQuanYi Micro Hei",
];

/// Whether `family` draws `c`, by its first face.
fn family_draws(fonts: &FontSystem, family: &ResolvedFamily, c: char) -> bool {
    let ResolvedFamily::Named(name) = family else {
        return false;
    };
    fonts
        .db()
        .faces()
        .find(|face| face.families.iter().any(|(n, _)| n == name))
        .is_some_and(|face| face_draws(fonts, face.id, c))
}

fn face_draws(fonts: &FontSystem, id: cosmic_text::fontdb::ID, c: char) -> bool {
    fonts
        .db()
        .with_face_data(id, |data, index| {
            ttf_parser::Face::parse(data, index)
                .ok()
                .and_then(|face| face.glyph_index(c))
                .is_some()
        })
        .unwrap_or(false)
}

/// The family `text`'s Han and kana are drawn in when its own font has none
/// of them. Text with any kana reads as Japanese, other Han as Chinese: a
/// caption does not say its language here, and a Japanese label in kanji
/// alone takes the Chinese family's shapes.
fn cjk_family(fonts: &FontSystem, family: &ResolvedFamily, text: &str) -> Option<String> {
    let sample = text
        .chars()
        .find(|c| is_cjk(*c) && !matches!(*c as u32, 0x3000..=0x303F | 0xFF00..=0xFF65))?;
    if family_draws(fonts, family, sample) {
        return None;
    }
    let list = if text.chars().any(is_kana) {
        JAPANESE_FAMILIES
    } else {
        CHINESE_FAMILIES
    };
    list.iter()
        .find(|name| {
            fonts
                .db()
                .faces()
                .any(|face| face.families.iter().any(|(n, _)| n == *name))
        })
        .map(|name| (*name).to_string())
}

/// `text` into `buffer` in `attrs`, its Han and kana in `cjk` when it has one.
fn set_text_with_cjk(buffer: &mut Buffer, text: &str, attrs: &Attrs, cjk: Option<&Attrs>) {
    let Some(cjk) = cjk else {
        buffer.set_text(text, attrs, Shaping::Advanced, None);
        return;
    };
    let mut spans: Vec<(&str, Attrs)> = Vec::new();
    let mut start = 0;
    let mut in_cjk = None;
    for (at, c) in text.char_indices() {
        let now = is_cjk(c);
        if in_cjk.is_some_and(|was| was != now) {
            spans.push((
                &text[start..at],
                if now { attrs.clone() } else { cjk.clone() },
            ));
            start = at;
        }
        in_cjk = Some(now);
    }
    spans.push((
        &text[start..],
        if in_cjk == Some(true) {
            cjk.clone()
        } else {
            attrs.clone()
        },
    ));
    buffer.set_rich_text(spans, attrs, Shaping::Advanced, None);
}

/// The families `text` is drawn in, laid out as a caption is: what says a line
/// of one script stayed in one face.
pub fn families_drawing(text: &str, style: &TextStyle) -> Vec<String> {
    let Ok(mut fonts) = font_system().lock() else {
        return Vec::new();
    };
    let resolved = resolve_family(&mut fonts, style.font_family.as_deref());
    let cjk = cjk_family(&fonts, &resolved, text);
    let weight = style_weight(style);
    let metrics = Metrics::new(style.font_size as f32, style.font_size as f32);
    let mut buffer = Buffer::new(&mut fonts, metrics);
    let family = match &resolved {
        ResolvedFamily::Named(name) => Family::Name(name),
        ResolvedFamily::Serif => Family::Serif,
        ResolvedFamily::Monospace => Family::Monospace,
        ResolvedFamily::SansSerif => Family::SansSerif,
    };
    let attrs = Attrs::new().family(family).weight(weight);
    let cjk_attrs = cjk
        .as_ref()
        .map(|name| attrs.clone().family(Family::Name(name)));
    set_text_with_cjk(&mut buffer, text, &attrs, cjk_attrs.as_ref());
    buffer.shape_until_scroll(&mut fonts, true);
    let mut names: Vec<String> = Vec::new();
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let name = fonts
                .db()
                .face(glyph.font_id)
                .and_then(|face| face.families.first())
                .map(|(name, _)| name.clone())
                .unwrap_or_default();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// A character of `text` no font on this machine draws, if any: it would come
/// out as a box or as nothing. Asked per script, the first of each block.
pub fn undrawable(text: &str) -> Option<char> {
    static KNOWN: OnceLock<Mutex<std::collections::HashMap<u32, bool>>> = OnceLock::new();
    let mut known = KNOWN.get_or_init(Default::default).lock().ok()?;
    let fonts = font_system().lock().ok()?;
    text.chars()
        .filter(|c| c.is_alphanumeric() && !c.is_ascii())
        .find(|c| {
            !*known.entry(*c as u32 >> 8).or_insert_with(|| {
                fonts
                    .db()
                    .faces()
                    .any(|face| face_draws(&fonts, face.id, *c))
            })
        })
}

/// The face text falls back to when the machine has no fonts at all:
/// Tuffy, public domain, small enough to carry in every binary.
pub const FALLBACK_FONT: &[u8] = include_bytes!("../fonts/Tuffy.ttf");
/// The family name inside [`FALLBACK_FONT`].
pub const FALLBACK_FAMILY: &str = "Tuffy";
/// What a render prints, once, when it falls back to [`FALLBACK_FONT`].
pub const FALLBACK_WARNING: &str = "warning: no fonts found on this machine; text is drawn in the \
     built-in Tuffy face. Install fonts for the project's own fonts \
     (Debian/Ubuntu: apt-get install fonts-dejavu-core fonts-liberation).";

/// Loads [`FALLBACK_FONT`] into `db` and makes it every generic family, so
/// `sans-serif`, `serif` and `monospace` all resolve to it.
pub fn load_fallback_font(db: &mut cosmic_text::fontdb::Database) {
    db.load_font_data(FALLBACK_FONT.to_vec());
    db.set_sans_serif_family(FALLBACK_FAMILY);
    db.set_serif_family(FALLBACK_FAMILY);
    db.set_monospace_family(FALLBACK_FAMILY);
    db.set_cursive_family(FALLBACK_FAMILY);
    db.set_fantasy_family(FALLBACK_FAMILY);
}

fn font_system() -> &'static Mutex<FontSystem> {
    static FONTS: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = FontSystem::new();
        // fontdb has no iOS branch: on device and simulator alike its unix
        // fallback scans /usr/share/fonts, which does not exist there, and an
        // EMPTY font db makes cosmic-text's shaper panic ("no default font
        // found") — which crossed the FFI and aborted the host app the first
        // time an iOS test drew a caption. Load the Apple directories
        // ourselves when discovery came up empty: /System/Library/Fonts
        // holds the iOS fonts on a device and the macOS fonts under the
        // simulator (simulated processes read the host filesystem).
        if fonts.db().is_empty() {
            for dir in ["/System/Library/Fonts", "/Library/Fonts"] {
                fonts.db_mut().load_fonts_dir(dir);
            }
        }
        // A machine with no fonts at all (a bare container) would panic the
        // same way at the first caption. Draw with the built-in face instead,
        // and say so: the text is legible but not the font the project asked
        // for.
        if fonts.db().is_empty() {
            load_fallback_font(fonts.db_mut());
            eprintln!("{FALLBACK_WARNING}");
        }
        Mutex::new(fonts)
    })
}

fn swash_cache() -> &'static Mutex<SwashCache> {
    static CACHE: OnceLock<Mutex<SwashCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(SwashCache::new()))
}

/// Where a caption's box lands, without drawing it.
///
/// The editing canvas needs this and only this: it draws captions with the
/// host's own text stack for live editing, and used to guess the box by
/// measuring at INFINITE width — so a headline long enough to wrap showed as
/// one overflowing line in the editor and two lines in the export. Same
/// layout, one answer, no guessing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    /// The panel's size in canvas px, padding included.
    pub width: f64,
    pub height: f64,
    /// Top-left in canvas coordinates, y down.
    pub x: f64,
    pub y: f64,
    /// The width the text itself wraps within — panel minus padding.
    pub text_width: f64,
    pub lines: u32,
}

/// Lays out `text` and reports its box. `None` for empty text.
pub fn measure(
    text: &str,
    canvas_width: f64,
    canvas_height: f64,
    style: &TextStyle,
) -> Option<TextBox> {
    layout(text, canvas_width, canvas_height, style).map(|l| l.box_)
}

/// Lays out and draws `text` for a canvas of `canvas_width` × `canvas_height`.
///
/// Returns `None` for empty text — an empty caption is not a zero-sized image,
/// it is nothing to draw at all.
struct Layout {
    box_: TextBox,
}

/// Everything both entry points need, computed once. `rasterize` then draws
/// into the box this decided; `measure` just reports it.
fn layout(text: &str, canvas_width: f64, canvas_height: f64, style: &TextStyle) -> Option<Layout> {
    let raster = rasterize_inner(text, canvas_width, canvas_height, style, false)?;
    Some(Layout {
        box_: TextBox {
            width: raster.width as f64,
            height: raster.height as f64,
            x: raster.x,
            y: raster.y,
            text_width: (canvas_width - style.left_margin - style.right_margin).max(10.0)
                - style.padding * 2.0,
            lines: raster.lines,
        },
    })
}

pub fn rasterize(
    text: &str,
    canvas_width: f64,
    canvas_height: f64,
    style: &TextStyle,
) -> Option<RasterizedText> {
    rasterize_inner(text, canvas_width, canvas_height, style, true)
}

fn rasterize_inner(
    text: &str,
    canvas_width: f64,
    canvas_height: f64,
    style: &TextStyle,
    draw: bool,
) -> Option<RasterizedText> {
    // Runs are the text when there are any (issue #42); their byte ranges
    // index this exact string, so it is not trimmed.
    let joined;
    let text = if style.runs.is_empty() {
        text.trim()
    } else {
        joined = runs_text(&style.runs);
        joined.as_str()
    };
    if text.trim().is_empty() {
        return None;
    }

    // The app's rule, verbatim: panel inset by the margins, text inset again
    // by the padding.
    let panel_width = (canvas_width - style.left_margin - style.right_margin).max(10.0);
    let text_width = (panel_width - style.padding * 2.0).max(10.0);

    let mut fonts = font_system().lock().ok()?;
    // `Family::SansSerif` leans on fontdb's default family, which is unset on
    // a bare FontSystem — on this machine it resolved to a MONOSPACE face and
    // every headline came out looking like terminal output. Pick a real UI
    // font by name instead, from what the machine actually has. Resolved
    // before the buffer borrows the font system.
    let resolved = resolve_family(&mut fonts, style.font_family.as_deref());
    let cjk = cjk_family(&fonts, &resolved, text).map(|name| {
        let weight = snap_weight(
            &fonts,
            &ResolvedFamily::Named(name.clone()),
            style_weight(style),
            style.italic,
        );
        (name, weight)
    });

    let family = match &resolved {
        ResolvedFamily::Named(name) => Family::Name(name),
        ResolvedFamily::Serif => Family::Serif,
        ResolvedFamily::Monospace => Family::Monospace,
        ResolvedFamily::SansSerif => Family::SansSerif,
    };
    let attrs = Attrs::new()
        .family(family)
        .weight(snap_weight(
            &fonts,
            &resolved,
            style_weight(style),
            style.italic,
        ))
        .style(if style.italic {
            Style::Italic
        } else {
            Style::Normal
        });
    let cjk_attrs = cjk
        .as_ref()
        .map(|(name, weight)| attrs.clone().family(Family::Name(name)).weight(*weight));
    let run_weights: Vec<Weight> = style
        .runs
        .iter()
        .map(|r| {
            snap_weight(
                &fonts,
                &resolved,
                r.weight.map(Weight).unwrap_or_else(|| style_weight(style)),
                style.italic,
            )
        })
        .collect();
    // The text laid out at `scale` of its sizes, wrapped at `wrap`: plain
    // (with its CJK fallback) or as the runs' spans, each its own size,
    // colour and weight.
    let lay = |fonts: &mut FontSystem, scale: f64, wrap: Option<f32>| -> Buffer {
        let size = style.font_size * scale;
        let metrics = Metrics::new(size as f32, (size * style.line_height) as f32);
        let mut buffer = Buffer::new(fonts, metrics);
        buffer.set_size(wrap, None);
        if style.runs.is_empty() {
            set_text_with_cjk(&mut buffer, text, &attrs, cjk_attrs.as_ref());
        } else {
            let mut spans: Vec<(&str, Attrs)> = Vec::new();
            let mut at = 0usize;
            for (i, run) in style.runs.iter().enumerate() {
                if i > 0 && !run.same_line {
                    spans.push((&text[at..at + 1], attrs.clone()));
                    at += 1;
                }
                let end = at + run.text.len();
                let fs = run.font_size.unwrap_or(style.font_size) * scale;
                let mut a = attrs
                    .clone()
                    .metrics(Metrics::new(fs as f32, (fs * style.line_height) as f32))
                    .weight(run_weights[i]);
                if let Some(c) = run.rgba {
                    a = a.color(cosmic_text::Color::rgba(c[0], c[1], c[2], c[3]));
                }
                spans.push((&text[at..end], a));
                at = end;
            }
            buffer.set_rich_text(spans, &attrs, Shaping::Advanced, None);
        }
        buffer.shape_until_scroll(fonts, true);
        buffer
    };

    // Fitted (issue #42): the widest line, unwrapped, shrinks the type
    // until it fits `fitWidth` of the canvas — never grows it. The fit
    // also sets the wrap width.
    let mut scale = 1.0;
    let text_width = match style.fit_width {
        Some(fit) => {
            let target = (fit * canvas_width - style.padding * 2.0).max(10.0);
            let probe = lay(&mut fonts, 1.0, None);
            let widest = probe
                .layout_runs()
                .map(|r| r.line_w as f64 + style.tracking * (r.glyphs.len().max(1) - 1) as f64)
                .fold(0.0f64, f64::max);
            // Shaping is not perfectly linear in size (hinting, rounding),
            // so the fit leaves 1.5% of slack: a line scaled exactly to the
            // target can come back a hair wider and wrap.
            if widest > target {
                scale = target / widest * 0.985;
            }
            target
        }
        None => text_width,
    };
    let panel_width = match style.fit_width {
        Some(_) => text_width + style.padding * 2.0,
        None => panel_width,
    };
    let metrics = Metrics::new(
        (style.font_size * scale) as f32,
        (style.font_size * scale * style.line_height) as f32,
    );
    let buffer = lay(&mut fonts, scale, Some(text_width as f32));

    // Letter spacing is not a shaping feature here — cosmic-text has none —
    // so it is applied when the glyphs are placed: every glyph after the
    // first on a line moves right by one more step. The width has to know,
    // or the box would crop the letters it just opened out.
    let tracking = style.tracking * scale;
    let opened = |glyphs: usize| tracking * (glyphs.max(1) - 1) as f64;

    // Measured, not assumed: the widest run decides the box width, so a short
    // headline gets a snug background instead of a full-width bar.
    let mut measured_width: f32 = 0.0;
    let mut line_count = 0usize;
    for run in buffer.layout_runs() {
        measured_width = measured_width.max(run.line_w + opened(run.glyphs.len()) as f32);
        line_count += 1;
    }
    let line_height = metrics.line_height as f64;
    // Runs of several sizes: the lines' own heights, as laid out. One size
    // keeps the count × height it always was.
    let text_height = if style.runs.is_empty() {
        (line_count.max(1) as f64 * line_height).ceil()
    } else {
        buffer
            .layout_runs()
            .map(|r| (r.line_top + r.line_height) as f64)
            .fold(line_height, f64::max)
            .ceil()
    };
    // A plate's paper needs room the panel never did: a tag's point and
    // hole on the left, the tape's torn ends, a card's shadow.
    let font_px = style.font_size * scale;
    let (plate_left, plate_right, plate_bottom) = match style.plate {
        Some(Plate::Tag) => ((text_height + style.padding * 2.0) * 0.42, 0.0, 0.0),
        Some(Plate::Tape) => (font_px * 0.35, font_px * 0.35, 0.0),
        Some(Plate::IndexCard) => (0.0, (font_px * 0.22).max(4.0), (font_px * 0.3).max(5.0)),
        None => (0.0, 0.0, 0.0),
    };

    let bg_width = panel_width.min(measured_width.ceil() as f64 + style.padding * 2.0)
        + plate_left
        + plate_right;
    let bg_height = text_height + style.padding * 2.0 + plate_bottom;
    let bg_x = match style.align {
        Align::Leading => style.left_margin,
        Align::Center => style.left_margin + (panel_width - bg_width) / 2.0,
        Align::Trailing => style.left_margin + panel_width - bg_width,
    };

    // A placement rule positions the measured box outright — anchor cell
    // plus offset — and the margins keep only the wrap width they already
    // decided above. Without one, the box sits where it always has: at the
    // align-derived x, vertical_margin down from the top.
    let (bg_x, bg_y) = match &style.placement {
        Some(rule) => rule.position_box(bg_width, bg_height, canvas_width, canvas_height),
        None => (bg_x, style.vertical_margin),
    };

    let width = bg_width.round().max(1.0) as u32;
    let height = bg_height.round().max(1.0) as u32;
    if !draw {
        // Measuring only: the box is decided, and glyph rasterization is the
        // expensive half. An editor overlay asks for this on every layout
        // pass, so it must not pay for pixels it throws away.
        return Some(RasterizedText {
            rgba: Vec::new(),
            width,
            height,
            x: bg_x,
            y: bg_y,
            lines: line_count.max(1) as u32,
        });
    }
    let mut rgba = vec![0u8; (width * height * 4) as usize];

    // A plate's paper (issue #42), else the background panel with
    // anti-aliased rounded corners.
    if let Some(plate) = style.plate {
        let paper = if style.background_rgba[3] > 0 {
            style.background_rgba
        } else {
            plate.paper()
        };
        let baselines: Vec<f64> = buffer
            .layout_runs()
            .map(|r| r.line_y as f64 + style.padding)
            .collect();
        draw_plate(
            &mut rgba,
            width,
            height,
            plate,
            paper,
            font_px,
            &baselines,
            [plate_left, plate_right, plate_bottom],
        );
    } else if style.background_rgba[3] > 0 {
        fill_rounded_rect(
            &mut rgba,
            width,
            height,
            style.corner_radius,
            style.background_rgba,
        );
    }

    // Text, drawn inside the padding. cosmic-text hands back coverage per
    // pixel; blend it over whatever the panel put there.
    // Coverage gamma, chosen from the text colour unless the caller said.
    let text_luma = (0.2126 * style.text_rgba[0] as f64
        + 0.7152 * style.text_rgba[1] as f64
        + 0.0722 * style.text_rgba[2] as f64)
        / 255.0;
    let gamma = style
        .smoothing
        .unwrap_or(if text_luma > 0.5 { 2.0 } else { 1.0 })
        .max(0.1);

    let mut cache = swash_cache().lock().ok()?;
    let color = cosmic_text::Color::rgba(
        style.text_rgba[0],
        style.text_rgba[1],
        style.text_rgba[2],
        style.text_rgba[3],
    );
    // Coverage is collected into a mask FIRST when there is a stroke or a
    // shadow, because both are derived from the glyph shapes: cosmic-text
    // hands back coverage per pixel and no outlines, so the outline is a
    // dilation of that mask and the shadow is a blur of it. Drawing the
    // glyphs straight into the buffer, as the plain path does, throws the
    // shape away before either can be built.
    let wants_effects = (style.stroke_width > 0.0 && style.stroke_rgba[3] > 0)
        || (style.shadow_rgba[3] > 0
            && (style.shadow_radius > 0.0 || style.shadow_offset != [0.0, 0.0]));
    let mut mask: Vec<f32> = if wants_effects {
        vec![0.0; (width * height) as usize]
    } else {
        Vec::new()
    };
    let mut ink: Vec<[u8; 3]> = if wants_effects && !style.runs.is_empty() {
        vec![
            [style.text_rgba[0], style.text_rgba[1], style.text_rgba[2]];
            (width * height) as usize
        ]
    } else {
        Vec::new()
    };
    // Horizontal alignment inside the box: the box is already sized to the
    // text, so runs are nudged by the difference for multi-line blocks.
    let inner_width = bg_width - style.padding * 2.0 - plate_left - plate_right;
    // ALIGNMENT INSIDE THE BOX. The box is shrink-wrapped to the widest
    // line, so a shorter line has to be nudged within it — otherwise a
    // "center" two-line headline draws its short first line flush left
    // while the app's own canvas centres it, and the two disagree on the
    // picture. cosmic-text lays every run out from the left; this is the
    // only place that can put it right.
    let nudge = |run: &cosmic_text::LayoutRun| -> f64 {
        let run_width = run.line_w as f64 + opened(run.glyphs.len());
        match style.align {
            Align::Leading => 0.0,
            Align::Center => ((inner_width - run_width) / 2.0).max(0.0),
            Align::Trailing => (inner_width - run_width).max(0.0),
        }
    };
    let mut draw_pixel = |gx: i32, gy: i32, gw: u32, gh: u32, gcolor: cosmic_text::Color| {
        let raw = gcolor.a() as f64 / 255.0;
        if raw <= 0.0 {
            return;
        }
        // Fully covered pixels are unaffected; only the partial edge changes.
        let a = raw.powf(1.0 / gamma);
        for dy in 0..gh {
            for dx in 0..gw {
                let px = gx + dx as i32;
                let py = gy + dy as i32;
                let x = px as f64 + style.padding + plate_left;
                let y = py as f64 + style.padding;
                if x < 0.0 || y < 0.0 || x >= width as f64 || y >= height as f64 {
                    continue;
                }
                if !mask.is_empty() {
                    // Effects on: only the SHAPE is recorded here. Blending
                    // the glyph now would put the fill under the stroke that
                    // is derived from it, and the outline would swallow the
                    // letter. A run's own colour is kept beside it.
                    let index = y as usize * width as usize + x as usize;
                    if let Some(slot) = mask.get_mut(index) {
                        if a as f32 > *slot {
                            if let Some(ink) = ink.get_mut(index) {
                                *ink = [gcolor.r(), gcolor.g(), gcolor.b()];
                            }
                        }
                        *slot = slot.max(a as f32);
                    }
                    continue;
                }
                blend(
                    &mut rgba,
                    width,
                    x as u32,
                    y as u32,
                    [gcolor.r(), gcolor.g(), gcolor.b()],
                    a,
                );
            }
        }
    };
    for run in buffer.layout_runs() {
        let shift = nudge(&run);
        for (index, glyph) in run.glyphs.iter().enumerate() {
            let physical = glyph.physical(((tracking * index as f64 + shift) as f32, 0.0), 1.0);
            let glyph_color = glyph.color_opt.unwrap_or(color);
            cache.with_pixels(&mut fonts, physical.cache_key, glyph_color, |x, y, c| {
                draw_pixel(physical.x + x, run.line_y as i32 + physical.y + y, 1, 1, c);
            });
        }
    }

    // Shadow, then outline, then the letters — the order they must be read
    // in. Each is derived from the one mask above.
    if !mask.is_empty() {
        let (w, h) = (width as usize, height as usize);
        // The outline's coverage, needed before the shadow: a shadow is cast
        // by the SILHOUETTE — glyph plus outline — not by the glyph alone.
        // Casting it from the glyph buried its strongest part under the
        // stroke that was painted over it, leaving only the weak outer tail,
        // and a stroked caption looked as though it had no shadow at all
        // (measured: a third of the effect of the same shadow unstroked).
        let stroked = style.stroke_width > 0.0 && style.stroke_rgba[3] > 0;
        let dist = if stroked || style.shadow_rgba[3] > 0 {
            distance_to_ink(&mask, w, h)
        } else {
            Vec::new()
        };
        let stroke_coverage = |index: usize| -> f32 {
            if !stroked {
                return 0.0;
            }
            (style.stroke_width as f32 + 0.5 - dist[index]).clamp(0.0, 1.0)
        };
        if style.shadow_rgba[3] > 0 {
            let silhouette: Vec<f32> = if stroked {
                mask.iter()
                    .enumerate()
                    .map(|(i, &a)| a.max(stroke_coverage(i)))
                    .collect()
            } else {
                mask.clone()
            };
            let blurred = blur_mask(&silhouette, w, h, style.shadow_radius);
            let (dx, dy) = (style.shadow_offset[0], style.shadow_offset[1]);
            let alpha = style.shadow_rgba[3] as f64 / 255.0;
            for y in 0..h {
                for x in 0..w {
                    let sx = x as f64 - dx;
                    let sy = y as f64 - dy;
                    if sx < 0.0 || sy < 0.0 || sx >= w as f64 || sy >= h as f64 {
                        continue;
                    }
                    let a = blurred[sy as usize * w + sx as usize] as f64 * alpha;
                    if a <= 0.001 {
                        continue;
                    }
                    blend(
                        &mut rgba,
                        width,
                        x as u32,
                        y as u32,
                        [
                            style.shadow_rgba[0],
                            style.shadow_rgba[1],
                            style.shadow_rgba[2],
                        ],
                        a,
                    );
                }
            }
        }
        if stroked {
            let alpha = style.stroke_rgba[3] as f64 / 255.0;
            for y in 0..h {
                for x in 0..w {
                    // Anti-aliased at the outer edge: the half-pixel is what
                    // keeps a thin outline from looking like a staircase.
                    let coverage = stroke_coverage(y * w + x);
                    if coverage <= 0.001 {
                        continue;
                    }
                    blend(
                        &mut rgba,
                        width,
                        x as u32,
                        y as u32,
                        [
                            style.stroke_rgba[0],
                            style.stroke_rgba[1],
                            style.stroke_rgba[2],
                        ],
                        coverage as f64 * alpha,
                    );
                }
            }
        }
        for y in 0..h {
            for x in 0..w {
                let a = mask[y * w + x] as f64;
                if a <= 0.001 {
                    continue;
                }
                let colour = ink.get(y * w + x).copied().unwrap_or([
                    style.text_rgba[0],
                    style.text_rgba[1],
                    style.text_rgba[2],
                ]);
                blend(&mut rgba, width, x as u32, y as u32, colour, a);
            }
        }
    }

    // Top-left origin, matching the app: both its SwiftUI preview
    // (`.offset(y: verticalMargin)`) and its exporter (a bitmap context
    // flipped to top-left in `makeBitmapContext`) treat the vertical margin as
    // a distance from the TOP. This module used to measure from the bottom,
    // which put every caption somewhere else than the app drew it.
    let y = bg_y;

    Some(RasterizedText {
        rgba,
        width,
        height,
        x: bg_x,
        y,
        lines: line_count.max(1) as u32,
    })
}

/// A deterministic 0–1 value for an integer lattice point: paper grain and
/// torn edges that are the same on every host and every frame.
fn hash01(x: i64, y: i64, seed: u64) -> f64 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Smooth 1-D value noise, 0–1, one feature every `period` px.
fn wobble(t: f64, period: f64, seed: u64) -> f64 {
    let u = t / period.max(1.0);
    let i = u.floor();
    let f = u - i;
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash01(i as i64, 0, seed);
    let b = hash01(i as i64 + 1, 0, seed);
    a + (b - a) * s
}

/// Paints `inside` (canvas-pixel point → in the shape) with `colour` at
/// 4×4 supersampled coverage, the colour a function of the pixel.
fn fill_shape(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    inside: &dyn Fn(f64, f64) -> bool,
    colour: &dyn Fn(u32, u32) -> [u8; 4],
) {
    for y in 0..height {
        for x in 0..width {
            let mut hits = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    if inside(
                        x as f64 + (sx as f64 + 0.5) / 4.0,
                        y as f64 + (sy as f64 + 0.5) / 4.0,
                    ) {
                        hits += 1;
                    }
                }
            }
            if hits == 0 {
                continue;
            }
            let c = colour(x, y);
            let a = hits as f64 / 16.0 * c[3] as f64 / 255.0;
            blend(rgba, width, x, y, [c[0], c[1], c[2]], a);
        }
    }
}

/// The paper behind a card (issue #42), drawn into the caption's own box:
/// `room` is the left, right and bottom space the plate was given beyond
/// the text and its padding; `baselines` the text lines' baselines (for an
/// index card's ruling). Grain and torn edges come from fixed noise.
#[allow(clippy::too_many_arguments)]
fn draw_plate(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    plate: Plate,
    paper: [u8; 4],
    font_px: f64,
    baselines: &[f64],
    room: [f64; 3],
) {
    let (w, h) = (width as f64, height as f64);
    let grain = |x: u32, y: u32| -> [u8; 4] {
        let n = (hash01(x as i64, y as i64, 11) - 0.5) * 10.0
            + (wobble(x as f64 + y as f64 * 0.3, 9.0, 12) - 0.5) * 6.0;
        let ch = |c: u8| (c as f64 + n).clamp(0.0, 255.0) as u8;
        [ch(paper[0]), ch(paper[1]), ch(paper[2]), paper[3]]
    };
    match plate {
        Plate::IndexCard => {
            let [_, right, bottom] = room;
            let (pw, ph) = (w - right, h - bottom);
            let tear = bottom * 0.55;
            let foot = |x: f64| ph - tear * (0.35 + 0.65 * wobble(x, font_px * 0.45, 21));
            let on_paper = |x: f64, y: f64| x >= 0.0 && x < pw && y >= 0.0 && y < foot(x);
            // The shadow: the paper's silhouette, dropped and softened.
            let (dx, dy) = (right * 0.5, bottom * 0.6);
            let mut shadow = vec![0f32; (width * height) as usize];
            for y in 0..height {
                for x in 0..width {
                    if on_paper(x as f64 + 0.5 - dx, y as f64 + 0.5 - dy) {
                        shadow[(y * width + x) as usize] = 1.0;
                    }
                }
            }
            let soft = blur_mask(&shadow, width as usize, height as usize, bottom * 0.45);
            for y in 0..height {
                for x in 0..width {
                    let a = soft[(y * width + x) as usize] as f64 * 0.3;
                    if a > 0.002 {
                        blend(rgba, width, x, y, [40, 30, 20], a);
                    }
                }
            }
            fill_shape(rgba, width, height, &on_paper, &grain);
            // Ruled: a red head line, a pale blue line under every text line.
            let rule = |y: f64, colour: [u8; 3], strength: f64, rgba: &mut [u8]| {
                let thick = (font_px * 0.035).max(1.0);
                for x in 0..pw.ceil() as u32 {
                    for t in 0..thick.ceil() as u32 {
                        let yy = (y + t as f64).round();
                        if yy >= 0.0 && yy < foot(x as f64) && yy < h {
                            blend(rgba, width, x, yy as u32, colour, strength);
                        }
                    }
                }
            };
            let descent = font_px * 0.22;
            for (i, baseline) in baselines.iter().enumerate() {
                rule(baseline + descent, [126, 166, 205], 0.55, rgba);
                if i == 0 {
                    let head = baseline - font_px * 1.05;
                    if head > 2.0 {
                        rule(head, [214, 104, 98], 0.6, rgba);
                    }
                }
            }
        }
        Plate::Tag => {
            let [left, _, _] = room;
            let cut = left * 0.55;
            let on_tag = |x: f64, y: f64| {
                if x < 0.0 || x >= w || y < 0.0 || y >= h {
                    return false;
                }
                // The point: corners cut on the left, down to a third.
                if x < cut {
                    let edge = (cut - x) / cut * h * 0.34;
                    if y < edge || y > h - edge {
                        return false;
                    }
                }
                let (hx, hy, r) = (left * 0.55, h / 2.0, (h * 0.09).min(left * 0.22));
                (x - hx).powi(2) + (y - hy).powi(2) > r * r
            };
            fill_shape(rgba, width, height, &on_tag, &grain);
            // A darker rim round the punched hole.
            let (hx, hy, r) = (left * 0.55, h / 2.0, (h * 0.09).min(left * 0.22));
            let ring = |x: f64, y: f64| {
                let d = ((x - hx).powi(2) + (y - hy).powi(2)).sqrt();
                d > r && d < r * 1.45
            };
            let rim = [
                (paper[0] as f64 * 0.72) as u8,
                (paper[1] as f64 * 0.72) as u8,
                (paper[2] as f64 * 0.72) as u8,
                200,
            ];
            fill_shape(rgba, width, height, &ring, &|_, _| rim);
        }
        Plate::Tape => {
            let [left, right, _] = room;
            let teeth = (h / (font_px * 0.3).max(4.0)).round().max(2.0);
            let zig = |y: f64, seed: u64| {
                let t = (y / h * teeth).fract();
                let tri = 1.0 - (t * 2.0 - 1.0).abs();
                tri * 0.7 + wobble(y, h / teeth, seed) * 0.3
            };
            let on_tape = |x: f64, y: f64| {
                y >= 0.0 && y < h && x >= left * zig(y, 31) && x < w - right * zig(y, 32)
            };
            fill_shape(rgba, width, height, &on_tape, &grain);
        }
    }
}

fn blend(rgba: &mut [u8], width: u32, x: u32, y: u32, color: [u8; 3], alpha: f64) {
    let i = ((y * width + x) * 4) as usize;
    if i + 3 >= rgba.len() {
        return;
    }
    let dst_a = rgba[i + 3] as f64 / 255.0;
    let out_a = alpha + dst_a * (1.0 - alpha);
    if out_a <= 0.0 {
        return;
    }
    for c in 0..3 {
        let src = color[c] as f64;
        let dst = rgba[i + c] as f64;
        rgba[i + c] = (((src * alpha) + dst * dst_a * (1.0 - alpha)) / out_a).round() as u8;
    }
    rgba[i + 3] = (out_a * 255.0).round() as u8;
}

/// Fills the whole buffer with `color`, rounding the corners. Coverage is
/// sampled from the corner circle so the edge is not a staircase.
fn fill_rounded_rect(rgba: &mut [u8], width: u32, height: u32, radius: f64, color: [u8; 4]) {
    let r = radius
        .max(0.0)
        .min(width as f64 / 2.0)
        .min(height as f64 / 2.0);
    let alpha = color[3] as f64 / 255.0;
    for y in 0..height {
        for x in 0..width {
            let coverage = if r <= 0.0 {
                1.0
            } else {
                corner_coverage(
                    x as f64 + 0.5,
                    y as f64 + 0.5,
                    width as f64,
                    height as f64,
                    r,
                )
            };
            if coverage <= 0.0 {
                continue;
            }
            blend(
                rgba,
                width,
                x,
                y,
                [color[0], color[1], color[2]],
                alpha * coverage,
            );
        }
    }
}

/// 1 inside, 0 outside, and a soft edge across the last pixel of the corner
/// arc.
fn corner_coverage(x: f64, y: f64, w: f64, h: f64, r: f64) -> f64 {
    let cx = if x < r {
        r
    } else if x > w - r {
        w - r
    } else {
        return 1.0;
    };
    let cy = if y < r {
        r
    } else if y > h - r {
        h - r
    } else {
        return 1.0;
    };
    let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_nothing_to_draw() {
        assert!(rasterize("", 1920.0, 1080.0, &TextStyle::default()).is_none());
        assert!(rasterize("   ", 1920.0, 1080.0, &TextStyle::default()).is_none());
    }

    /// Letter spacing is real ink, not a number the style carries: the box
    /// grows by exactly one step per gap, the last letter moves right by
    /// the same amount, and negative tracking tightens the same way. The
    /// untracked picture is unchanged, which is what lets this ship without
    /// re-rendering every caption ever authored.
    #[test]
    fn tracking_opens_the_letters_and_the_box() {
        let plain = TextStyle {
            font_size: 64.0,
            background_rgba: [0, 0, 0, 0],
            padding: 0.0,
            ..TextStyle::default()
        };
        let tracked = TextStyle {
            tracking: 12.0,
            ..plain.clone()
        };
        let tight = TextStyle {
            tracking: -3.0,
            ..plain.clone()
        };
        let text = "WIDE";
        let (a, b, c) = (
            rasterize(text, 1920.0, 1080.0, &plain).expect("plain"),
            rasterize(text, 1920.0, 1080.0, &tracked).expect("tracked"),
            rasterize(text, 1920.0, 1080.0, &tight).expect("tight"),
        );
        // Four letters, three gaps, twelve points each.
        let grew = b.width as i64 - a.width as i64;
        assert!(
            (grew - 36).abs() <= 2,
            "the box grew by three steps: {grew}"
        );
        let shrank = a.width as i64 - c.width as i64;
        assert!((shrank - 9).abs() <= 2, "and tightens: {shrank}");

        // The ink moved, not just the box: the rightmost lit column sits a
        // full three steps further right.
        let right_edge = |out: &RasterizedText| -> i64 {
            let mut edge = 0i64;
            for y in 0..out.height {
                for x in 0..out.width {
                    let index = ((y * out.width + x) * 4 + 3) as usize;
                    if out.rgba[index] > 8 {
                        edge = edge.max(x as i64);
                    }
                }
            }
            edge
        };
        let moved = right_edge(&b) - right_edge(&a);
        assert!((moved - 36).abs() <= 3, "the last letter moved: {moved}");
        // The first letter did not: tracking opens the gaps, it does not
        // indent the line.
        let first_column = |out: &RasterizedText| -> i64 {
            for x in 0..out.width {
                for y in 0..out.height {
                    let index = ((y * out.width + x) * 4 + 3) as usize;
                    if out.rgba[index] > 8 {
                        return x as i64;
                    }
                }
            }
            -1
        };
        assert_eq!(
            first_column(&a),
            first_column(&b),
            "the line does not indent"
        );
    }

    /// A centred two-line caption centres BOTH lines inside its box. The
    /// box is shrink-wrapped to the widest line, so the short one has to be
    /// nudged; without that it drew flush left while the app's own canvas
    /// centred it, and a two-line store headline came out lopsided.
    #[test]
    fn lines_align_inside_the_box() {
        let at = |align: Align| {
            let style = TextStyle {
                font_size: 60.0,
                align,
                padding: 0.0,
                background_rgba: [0, 0, 0, 0],
                ..TextStyle::default()
            };
            let out = rasterize("Touch Typing\nMeets Arcade Action", 1920.0, 1080.0, &style)
                .expect("rasterized");
            // The lit span of the FIRST line only — the short one.
            let (mut left, mut right) = (out.width as i64, 0i64);
            let half = out.height / 2;
            for y in 0..half {
                for x in 0..out.width {
                    if out.rgba[((y * out.width + x) * 4 + 3) as usize] > 8 {
                        left = left.min(x as i64);
                        right = right.max(x as i64);
                    }
                }
            }
            (left, right, out.width as i64)
        };
        let (l, r, w) = at(Align::Center);
        let (gap_left, gap_right) = (l, w - 1 - r);
        // Ink edges, not advances: the first glyph's left bearing and the
        // last one's right bearing differ by face (DejaVu on Linux leaves
        // 5 px where Helvetica Neue leaves 1), so the tolerance scales with
        // the box. A flush-left short line misses it by hundreds of pixels.
        assert!(
            (gap_left - gap_right).abs() <= (w / 50).max(4),
            "centred: {gap_left} px left vs {gap_right} px right of a {w}px box"
        );
        let (l, _, _) = at(Align::Leading);
        assert!(l <= 4, "leading keeps the short line flush left: {l}");
        let (_, r, w) = at(Align::Trailing);
        assert!(
            w - 1 - r <= (w / 50).max(4),
            "trailing pushes it right: {}",
            w - 1 - r
        );
    }

    /// A weight is chosen by number, and the flag keeps its old meaning
    /// when nothing says otherwise — so every caption written before this
    /// existed still asks for exactly the face it used to.
    #[test]
    fn weight_beats_the_bold_flag() {
        let bold = TextStyle {
            bold: true,
            weight: None,
            ..TextStyle::default()
        };
        let plain = TextStyle {
            bold: false,
            ..bold.clone()
        };
        assert_eq!(style_weight(&bold), Weight::BOLD);
        assert_eq!(style_weight(&plain), Weight::NORMAL);
        assert_eq!(
            style_weight(&TextStyle {
                weight: Some(300),
                ..bold.clone()
            }),
            Weight(300),
            "the number wins over the flag"
        );
        // Out-of-range numbers are clamped rather than wrapped: fontdb
        // matches on distance, and a zero would match the lightest face.
        assert_eq!(
            style_weight(&TextStyle {
                weight: Some(0),
                ..bold.clone()
            }),
            Weight(1)
        );
    }

    /// Line height is the caption's to set: two lines at 1.0 sit exactly
    /// one font size apart, and the box is that much shorter than at 2.0.
    #[test]
    fn line_height_spaces_the_lines() {
        let at = |multiple: f64| TextStyle {
            font_size: 50.0,
            line_height: multiple,
            padding: 0.0,
            background_rgba: [0, 0, 0, 0],
            ..TextStyle::default()
        };
        let tight = rasterize("one\ntwo", 1920.0, 1080.0, &at(1.0)).expect("tight");
        let loose = rasterize("one\ntwo", 1920.0, 1080.0, &at(2.0)).expect("loose");
        assert_eq!(tight.lines, 2);
        let grew = loose.height as i64 - tight.height as i64;
        assert!(
            (grew - 100).abs() <= 2,
            "two lines, one extra font size each: {grew}"
        );
    }

    /// And the number reaches real faces: the same word puts down more ink
    /// at each step the family HAS, and never less at a step it does not.
    ///
    /// The second half is the bug `snap_weight` fixes. Asked for a weight
    /// no face in the family provides, the font stack leaves the family:
    /// on this Mac "heavy" came back lighter than the family's own bold,
    /// and "black" came back as Helvetica Neue CONDENSED Black — a heavier
    /// request rendering NARROWER type. The ladder must never go backwards.
    #[test]
    fn heavier_weights_never_put_down_less_ink() {
        let measure = |weight: u16| -> (u32, u64) {
            let style = TextStyle {
                font_size: 90.0,
                bold: false,
                weight: Some(weight),
                padding: 0.0,
                background_rgba: [0, 0, 0, 0],
                ..TextStyle::default()
            };
            let out = rasterize("Weight", 1920.0, 1080.0, &style).expect("rasterized");
            (
                out.width,
                out.rgba.chunks_exact(4).map(|px| px[3] as u64).sum(),
            )
        };
        let (mut last_width, mut last_ink) = (0u32, 0u64);
        let mut steps = 0;
        for weight in [100u16, 200, 300, 400, 500, 600, 700, 800, 900] {
            let (width, ink) = measure(weight);
            assert!(
                ink >= last_ink,
                "{weight} is not lighter than the step before: {ink} vs {last_ink}"
            );
            assert!(
                width >= last_width,
                "{weight} is not narrower: {width} vs {last_width}"
            );
            if ink > last_ink {
                steps += 1;
            }
            last_width = width;
            last_ink = ink;
        }
        // How many weights the RESOLVED family actually has, since that is
        // the ceiling on how many distinct pictures the ladder can make. A
        // Linux host with only Liberation and DejaVu has two per family,
        // and requiring four there would fail for the host's font list
        // rather than for anything this crate did.
        let available = {
            let fonts = font_system().lock().expect("font system");
            let resolved = {
                let mut probe = FontSystem::new();
                resolve_family(&mut probe, None)
            };
            match resolved {
                ResolvedFamily::Named(name) => {
                    let mut weights: Vec<u16> = fonts
                        .db()
                        .faces()
                        .filter(|f| {
                            f.families.iter().any(|(n, _)| *n == name)
                                && f.stretch == cosmic_text::fontdb::Stretch::Normal
                                && f.style == cosmic_text::fontdb::Style::Normal
                        })
                        .map(|f| f.weight.0)
                        .collect();
                    weights.sort_unstable();
                    weights.dedup();
                    weights.len()
                }
                _ => 1,
            }
        };
        assert!(
            steps >= available.min(4),
            "the number reaches every face the family has: {steps} distinct of {available}"
        );
    }

    /// And it stays inside the family: every weight the ladder asks for
    /// snaps to one the family actually has, so a caption never silently
    /// changes typeface to answer a weight.
    #[test]
    fn a_weight_snaps_to_a_face_the_family_has() {
        let fonts = font_system().lock().expect("font system");
        let family = ResolvedFamily::Named("Helvetica Neue".to_string());
        let ResolvedFamily::Named(name) = &family else {
            unreachable!()
        };
        let available: Vec<u16> = fonts
            .db()
            .faces()
            .filter(|f| {
                f.families.iter().any(|(n, _)| n == name)
                    && f.stretch == cosmic_text::fontdb::Stretch::Normal
                    && f.style == cosmic_text::fontdb::Style::Normal
            })
            .map(|f| f.weight.0)
            .collect();
        if available.is_empty() {
            return; // A host without the family proves nothing either way.
        }
        for want in [100u16, 200, 300, 400, 500, 600, 700, 800, 900] {
            let snapped = snap_weight(&fonts, &family, Weight(want), false);
            assert!(
                available.contains(&snapped.0),
                "{want} snapped to {} which the family does not have ({available:?})",
                snapped.0
            );
        }
        // And a family the host does not have leaves the request alone.
        let missing = ResolvedFamily::Named("No Such Family Here".to_string());
        assert_eq!(snap_weight(&fonts, &missing, Weight(800), false).0, 800);
    }

    #[test]
    fn a_headline_produces_visible_pixels() {
        let out = rasterize("A faster spreadsheet", 1440.0, 900.0, &TextStyle::default())
            .expect("rasterized");
        assert!(out.width > 100, "width {}", out.width);
        assert!(out.height > 40, "height {}", out.height);
        assert_eq!(out.rgba.len(), (out.width * out.height * 4) as usize);
        let lit = out.rgba.chunks_exact(4).filter(|px| px[3] > 0).count();
        assert!(lit > 0, "something was drawn");
    }

    /// The box hugs the text rather than spanning the panel — otherwise every
    /// caption is a full-width bar.
    #[test]
    fn the_box_is_sized_to_the_text() {
        let style = TextStyle::default();
        let short = rasterize("Hi", 1440.0, 900.0, &style).unwrap();
        let long = rasterize(
            "Formulas without friction, and quite a lot more besides",
            1440.0,
            900.0,
            &style,
        )
        .unwrap();
        assert!(
            long.width > short.width,
            "{} vs {}",
            long.width,
            short.width
        );
        assert!(
            short.width < 1440,
            "a two-letter caption must not span the canvas"
        );
    }

    /// Alignment moves the box inside the panel, per the app's rule.
    #[test]
    fn alignment_positions_the_box_within_the_panel() {
        let mut style = TextStyle {
            align: Align::Leading,
            ..Default::default()
        };
        let leading = rasterize("Hello", 1440.0, 900.0, &style).unwrap();
        style.align = Align::Center;
        let center = rasterize("Hello", 1440.0, 900.0, &style).unwrap();
        style.align = Align::Trailing;
        let trailing = rasterize("Hello", 1440.0, 900.0, &style).unwrap();

        assert_eq!(leading.x, style.left_margin);
        assert!(center.x > leading.x);
        assert!(trailing.x > center.x);
        assert!(
            trailing.x + trailing.width as f64 <= 1440.0 - style.right_margin + 0.5,
            "trailing must not cross the right margin"
        );
    }

    /// The app measures the vertical margin from the bottom; a caller reading
    /// this as "from the top" would put every caption in the wrong half.
    #[test]
    fn a_placement_hangs_the_measured_box_on_the_grid() {
        let mut style = TextStyle {
            font_size: 48.0,
            ..TextStyle::default()
        };
        let plain = measure("Anchored words", 1920.0, 1080.0, &style).expect("box");

        style.placement = Some(promo_model::Placement {
            height: None,
            width: None,
            mode: None,
            anchor: Some(promo_model::Anchor::BottomRight),
            offset: Some([-24.0, -12.0]),
            ..Default::default()
        });
        let placed = measure("Anchored words", 1920.0, 1080.0, &style).expect("box");

        assert_eq!(
            (placed.width, placed.height),
            (plain.width, plain.height),
            "placement moves the box, never sizes it"
        );
        assert!(
            (placed.x - (1920.0 - placed.width - 24.0)).abs() < 0.6,
            "bottom-right anchor, nudged 24 left: x={}",
            placed.x
        );
        assert!(
            (placed.y - (1080.0 - placed.height - 12.0)).abs() < 0.6,
            "and 12 up: y={}",
            placed.y
        );
    }

    #[test]
    fn vertical_margin_is_measured_from_the_top() {
        // The app's own two renderers both place a caption's TOP edge at
        // `verticalMargin`. This crate measured from the bottom, so the same
        // project drew captions in one place in the app and another in the
        // CLI — with nothing to catch it, because the app's parity tests
        // compare its CoreText drawing against itself.
        let style = TextStyle {
            vertical_margin: 80.0,
            ..Default::default()
        };
        let out = rasterize("Top", 1440.0, 900.0, &style).unwrap();
        assert!(
            (out.y - 80.0).abs() < 1.5,
            "expected ~80 from the top, got {}",
            out.y
        );
    }

    /// The editor asks `measure`, the renderer calls `rasterize`; if those
    /// two ever disagree the canvas draws a caption somewhere the export does
    /// not. They share a layout precisely so this test can be short.
    #[test]
    fn measuring_agrees_with_drawing() {
        let style = TextStyle {
            font_size: 64.0,
            left_margin: 300.0,
            right_margin: 300.0,
            ..Default::default()
        };
        for text in [
            "Short",
            "Two\nlines",
            "A considerably longer headline that cannot possibly fit on one line",
        ] {
            let drawn = rasterize(text, 1440.0, 900.0, &style).expect(text);
            let measured = measure(text, 1440.0, 900.0, &style).expect(text);
            assert_eq!(measured.width, drawn.width as f64, "{text}");
            assert_eq!(measured.height, drawn.height as f64, "{text}");
            assert_eq!(measured.x, drawn.x, "{text}");
            assert_eq!(measured.y, drawn.y, "{text}");
            assert_eq!(measured.lines, drawn.lines, "{text}");
        }
        // And it really is measuring more than one line.
        assert_eq!(
            measure("Two\nlines", 1440.0, 900.0, &style).unwrap().lines,
            2
        );
        assert!(
            measure(
                "A considerably longer headline that cannot possibly fit on one line",
                1440.0,
                900.0,
                &style
            )
            .unwrap()
            .lines
                >= 2
        );
    }

    #[test]
    fn wrapping_grows_the_box_downward() {
        let style = TextStyle {
            font_size: 64.0,
            left_margin: 400.0,
            right_margin: 400.0,
            ..Default::default()
        };
        let one = rasterize("Short", 1440.0, 900.0, &style).unwrap();
        let many = rasterize(
            "A considerably longer headline that cannot possibly fit on one line",
            1440.0,
            900.0,
            &style,
        )
        .unwrap();
        assert!(
            many.height > one.height,
            "{} vs {}",
            many.height,
            one.height
        );
    }
}

#[cfg(test)]
mod smoothing_tests {
    use super::*;

    fn ink(out: &RasterizedText) -> f64 {
        // Mean alpha-weighted luminance over the whole panel.
        let mut total = 0.0;
        for px in out.rgba.chunks_exact(4) {
            let a = px[3] as f64 / 255.0;
            total += a * (0.2126 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.0722 * px[2] as f64);
        }
        total / (out.width * out.height).max(1) as f64
    }

    /// Smoothing must add weight without moving a single glyph: it remaps
    /// edge coverage, it does not re-lay-out anything.
    #[test]
    fn smoothing_thickens_light_text_without_changing_metrics() {
        let plain = TextStyle {
            font_size: 54.0,
            smoothing: Some(1.0),
            background_rgba: [0, 0, 0, 0],
            ..Default::default()
        };
        let smoothed = TextStyle {
            smoothing: Some(2.0),
            ..plain.clone()
        };
        let a = rasterize("Formulas without friction", 1920.0, 200.0, &plain).unwrap();
        let b = rasterize("Formulas without friction", 1920.0, 200.0, &smoothed).unwrap();

        assert_eq!(
            (a.width, a.height),
            (b.width, b.height),
            "smoothing must not change layout"
        );
        assert!(
            ink(&b) > ink(&a),
            "smoothed text should carry more ink: {} vs {}",
            ink(&b),
            ink(&a)
        );
    }

    /// Dark text on a light background has the opposite bias, and much
    /// weaker; leave it alone rather than making it blotchy.
    #[test]
    fn dark_text_is_not_smoothed_by_default() {
        let dark = TextStyle {
            text_rgba: [10, 20, 30, 255],
            ..Default::default()
        };
        let forced = TextStyle {
            smoothing: Some(1.0),
            ..dark.clone()
        };
        let a = rasterize("Format every detail", 1440.0, 900.0, &dark).unwrap();
        let b = rasterize("Format every detail", 1440.0, 900.0, &forced).unwrap();
        assert_eq!(a.rgba, b.rgba, "default for dark text is no smoothing");
    }

    /// A caption with no plate over bright footage is unreadable without an
    /// outline — that is the whole reason this exists. White text with a
    /// black stroke must therefore put DARK pixels immediately around the
    /// light ones, so the letters survive whatever is behind them.
    #[test]
    fn a_stroke_puts_dark_pixels_around_light_letters() {
        let mut style = TextStyle {
            text_rgba: [255, 255, 255, 255],
            background_rgba: [0, 0, 0, 0], // no plate: the social-caption look
            padding: 24.0,
            ..TextStyle::default()
        };
        let plain = rasterize("Hold", 1920.0, 1080.0, &style).expect("plain");
        style.stroke_rgba = [0, 0, 0, 255];
        style.stroke_width = 6.0;
        let stroked = rasterize("Hold", 1920.0, 1080.0, &style).expect("stroked");

        // Same box: the outline lives inside the padding and must not move
        // the caption or resize it.
        assert_eq!((plain.width, plain.height), (stroked.width, stroked.height));
        assert_eq!((plain.x, plain.y), (stroked.x, stroked.y));

        let dark_opaque = |r: &RasterizedText| {
            r.rgba
                .chunks_exact(4)
                .filter(|px| px[3] > 128 && px[0] < 60 && px[1] < 60 && px[2] < 60)
                .count()
        };
        assert_eq!(dark_opaque(&plain), 0, "no plate, no stroke: nothing dark");
        assert!(
            dark_opaque(&stroked) > 200,
            "the stroke drew {} dark pixels",
            dark_opaque(&stroked)
        );

        // And the letters are still white on top — an outline that swallowed
        // the fill would be worse than none.
        let white = |r: &RasterizedText| {
            r.rgba
                .chunks_exact(4)
                .filter(|px| px[3] > 200 && px[0] > 220 && px[1] > 220 && px[2] > 220)
                .count()
        };
        let (before, after) = (white(&plain), white(&stroked));
        assert!(
            after as f64 > before as f64 * 0.7,
            "fill survives the outline: {before} -> {after}"
        );
    }

    /// A stroke wider than the padding is CLIPPED, not grown into: the box
    /// is text-plus-padding, and letting it grow would move every caption
    /// and resize any plate behind it.
    #[test]
    fn a_stroke_never_moves_the_caption() {
        let base = TextStyle {
            padding: 8.0,
            ..TextStyle::default()
        };
        let plain = rasterize("Ship", 1920.0, 1080.0, &base).expect("plain");
        let huge = TextStyle {
            stroke_rgba: [255, 0, 0, 255],
            stroke_width: 40.0,
            ..base
        };
        let stroked = rasterize("Ship", 1920.0, 1080.0, &huge).expect("stroked");
        assert_eq!((plain.width, plain.height), (stroked.width, stroked.height));
        assert_eq!((plain.x, plain.y), (stroked.x, stroked.y));
    }

    /// The shadow sits UNDER the letters and is offset from them, so it
    /// darkens what is behind the caption without dulling the text.
    #[test]
    fn a_shadow_darkens_below_without_touching_the_letters() {
        let style = TextStyle {
            text_rgba: [255, 255, 255, 255],
            background_rgba: [0, 0, 0, 0],
            padding: 28.0,
            shadow_rgba: [0, 0, 0, 220],
            shadow_radius: 6.0,
            shadow_offset: [0.0, 6.0],
            ..TextStyle::default()
        };
        let out = rasterize("Now", 1920.0, 1080.0, &style).expect("shadowed");
        let w = out.width as usize;
        let rows = |from: usize, to: usize| {
            out.rgba[from * w * 4..to * w * 4]
                .chunks_exact(4)
                .filter(|px| px[3] > 20 && px[0] < 80)
                .count()
        };
        let h = out.height as usize;
        // More shadow below the text than above it, because it is offset down.
        assert!(
            rows(h / 2, h) > rows(0, h / 4),
            "the shadow falls below: {} vs {}",
            rows(h / 2, h),
            rows(0, h / 4)
        );
        let white = out
            .rgba
            .chunks_exact(4)
            .filter(|px| px[3] > 200 && px[0] > 220)
            .count();
        assert!(white > 0, "the letters are still white");
    }

    /// The font picker writes the app's wire spelling into the project, so a
    /// caption asking for "georgia" or "markerFelt" has to reach the same
    /// face the picker showed. It used to reach none of them: an exact
    /// comparison against the installed "Georgia" failed and every curated
    /// font silently rendered in the UI sans.
    ///
    /// Measured against the SANS, not against the installed name — asking
    /// for "Georgia" goes down the same resolution path, so using it as the
    /// reference made this test pass with that path disabled entirely.
    #[test]
    fn a_caption_gets_the_font_the_picker_named() {
        let width_of = |family: &str| -> f64 {
            let style = TextStyle {
                font_family: Some(family.into()),
                font_size: 72.0,
                ..TextStyle::default()
            };
            measure("Handgloves", 1920.0, 1080.0, &style)
                .map(|b| b.width)
                .unwrap_or(0.0)
        };
        let sans = width_of("system");
        let probes = ["georgia", "markerFelt", "futura", "timesNewRoman"];
        // A machine with neither the curated faces nor any stand-in — a bare
        // container — cannot answer the wiring question this test asks; the
        // hermetic stand_in_tests below carry the resolver's guarantee
        // there. Any installed face keeps this test armed, and CI installs
        // one (Linux: fonts-liberation) precisely so it stays armed.
        let answerable = {
            let fonts = font_system().lock().unwrap();
            probes.iter().any(|name| {
                matching_family(&fonts, name).is_some()
                    || stand_in_from(&fonts, name, STAND_INS).is_some()
            })
        };
        if !answerable {
            eprintln!(
                "a_caption_gets_the_font_the_picker_named: no curated face or \
                 stand-in installed — this machine cannot arm the probe"
            );
            return;
        }
        let measured: Vec<(&str, f64)> =
            probes.iter().map(|name| (*name, width_of(name))).collect();
        assert!(
            measured.iter().any(|(_, width)| (width - sans).abs() > 0.5),
            "every curated font measured exactly like the fallback sans ({sans}): \
             {measured:?} — the picker's font is not reaching the renderer"
        );
    }

    /// The resolver, proved against a font database the test built itself —
    /// so it answers the same on a Mac, a fontless container, or CI. The
    /// fixture face is Tuffy (public domain), a family no OS ships, which is
    /// the point: the only way these tests pass is through the table.
    mod stand_in_tests {
        use super::super::*;

        fn fonts_with_tuffy() -> FontSystem {
            let mut db = cosmic_text::fontdb::Database::new();
            db.load_font_data(include_bytes!("../fonts/Tuffy.ttf").to_vec());
            FontSystem::new_with_locale_and_db("en-US".into(), db)
        }

        /// A machine with no fonts at all: every design and every named
        /// font lands on the built-in face and shapes real glyphs, where an
        /// empty database made cosmic-text panic "no default font found".
        #[test]
        fn a_fontless_machine_draws_in_the_built_in_face() {
            let mut db = cosmic_text::fontdb::Database::new();
            load_fallback_font(&mut db);
            let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
            for wanted in [
                None,
                Some("system"),
                Some("serif"),
                Some("mono"),
                Some("rounded"),
                Some("Not A Font"),
            ] {
                let resolved = resolve_family(&mut fonts, wanted);
                let family = match &resolved {
                    ResolvedFamily::Named(name) => Family::Name(name),
                    ResolvedFamily::Serif => Family::Serif,
                    ResolvedFamily::Monospace => Family::Monospace,
                    ResolvedFamily::SansSerif => Family::SansSerif,
                };
                let mut buffer = Buffer::new(&mut fonts, Metrics::new(40.0, 48.0));
                let mut buffer = buffer.borrow_with(&mut fonts);
                buffer.set_text(
                    "Hello",
                    &Attrs::new().family(family),
                    Shaping::Advanced,
                    None,
                );
                buffer.shape_until_scroll(true);
                let glyphs: Vec<_> = buffer
                    .layout_runs()
                    .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
                    .collect();
                assert_eq!(glyphs.len(), 5, "{wanted:?}");
                assert!(
                    glyphs.iter().all(|&g| g != 0),
                    "{wanted:?} drew .notdef: {glyphs:?}"
                );
            }
        }

        /// A chain answers with its first installed family.
        #[test]
        fn a_chain_takes_its_first_installed_family() {
            let fonts = fonts_with_tuffy();
            assert_eq!(
                first_installed(&fonts, &["Not Here", "Tuffy", "Also Not"]),
                Some("Tuffy".to_string())
            );
            assert_eq!(first_installed(&fonts, &["Not Here"]), None);
        }

        /// "system" is Helvetica Neue first, on every machine: an installed
        /// SF Pro used to change what a render looked like.
        #[test]
        fn system_is_helvetica_neue_before_anything_installed() {
            assert_eq!(UI_SANS[0], "Helvetica Neue");
            assert!(!UI_SANS.iter().any(|f| f.starts_with("SF ")), "{UI_SANS:?}");
        }

        /// On a Mac the four designs land on the faces the app's editor
        /// draws them in: Helvetica Neue, and the system's rounded, serif
        /// (New York) and monospaced (SF Mono) designs.
        #[cfg(target_os = "macos")]
        #[test]
        fn the_designs_are_the_systems_on_a_mac() {
            let mut fonts = font_system().lock().unwrap();
            let named =
                |fonts: &mut FontSystem, wanted: &str| match resolve_family(fonts, Some(wanted)) {
                    ResolvedFamily::Named(name) => name,
                    other => format!("{other:?}"),
                };
            assert_eq!(named(&mut fonts, "system"), "Helvetica Neue");
            assert!(
                named(&mut fonts, "rounded").contains("Rounded"),
                "{}",
                named(&mut fonts, "rounded")
            );
            assert!(
                named(&mut fonts, "serif").contains("New York"),
                "{}",
                named(&mut fonts, "serif")
            );
            assert!(
                named(&mut fonts, "monospaced").contains("Mono"),
                "{}",
                named(&mut fonts, "monospaced")
            );
        }

        /// The system's rounded design is ONE variable file the font
        /// database lists once, at 400. Snapped to that listing, every
        /// rounded headline drew Regular whatever weight it asked for (a
        /// demo agent's report, 2026-10-01); the weight axis is the real
        /// list, so heavy draws heavier than regular — and stays rounded.
        #[cfg(target_os = "macos")]
        #[test]
        fn rounded_draws_the_weight_it_asks_for() {
            let ink = |weight: u16| {
                let style = TextStyle {
                    font_family: Some("rounded".into()),
                    font_size: 72.0,
                    weight: Some(weight),
                    background_rgba: [0, 0, 0, 0],
                    ..TextStyle::default()
                };
                let raster =
                    rasterize("Rounded Headline 42", 1920.0, 1080.0, &style).expect("rendered");
                raster.rgba.chunks(4).filter(|p| p[3] > 128).count()
            };
            let (regular, heavy) = (ink(400), ink(800));
            assert!(
                heavy as f64 > regular as f64 * 1.4,
                "heavy {heavy} vs regular {regular}"
            );
            let fonts = font_system().lock().unwrap();
            let resolved = ResolvedFamily::Named(".SF NS Rounded".into());
            if has_family(&fonts, ".SF NS Rounded") {
                assert_eq!(
                    snap_weight(&fonts, &resolved, Weight(800), false),
                    Weight(800)
                );
            }
        }

        /// A curated face that is absent takes the first INSTALLED stand-in,
        /// in table order — not the first listed.
        #[test]
        fn a_missing_face_takes_its_first_installed_stand_in() {
            let fonts = fonts_with_tuffy();
            let table: &[(&str, &[&str])] = &[("georgia", &["Gelasio", "Tuffy", "DejaVu Serif"])];
            assert_eq!(
                stand_in_from(&fonts, "Georgia", table).as_deref(),
                Some("Tuffy"),
                "Gelasio is not in the db, Tuffy is — order walked, spelling \
                 normalized on the way in"
            );
        }

        /// A name with no table entry answers None and the caller falls
        /// through to the UI sans — the stated degradation, unchanged.
        #[test]
        fn an_unlisted_face_has_no_stand_in() {
            let fonts = fonts_with_tuffy();
            assert_eq!(stand_in_from(&fonts, "Zapfino", STAND_INS), None);
        }

        /// The resolver end to end on the hermetic db: a curated name whose
        /// stand-in is installed resolves NAMED, not to the sans fallback.
        #[test]
        fn resolution_reaches_the_stand_in_not_the_fallback() {
            let mut fonts = fonts_with_tuffy();
            let table: &[(&str, &[&str])] = &[("markerfelt", &["Tuffy"])];
            let got = match matching_family(&fonts, "markerFelt") {
                Some(f) => Some(f),
                None => stand_in_from(&fonts, "markerFelt", table),
            };
            assert_eq!(got.as_deref(), Some("Tuffy"));
            // And the real resolve_family path stays a fallback when the
            // real table has no installed candidate in this db.
            match resolve_family(&mut fonts, Some("markerFelt")) {
                ResolvedFamily::Named(name) => {
                    panic!("nothing in this db should match, got {name}")
                }
                ResolvedFamily::SansSerif => {}
                other => panic!("expected the sans fallback, got {other:?}"),
            }
        }

        /// Every table key is one of the app's curated wire spellings,
        /// normalized — a typo here would be a stand-in nobody can reach.
        #[test]
        fn every_stand_in_key_is_a_curated_wire_spelling() {
            let curated = [
                "helveticaNeue",
                "avenirNext",
                "gillSans",
                "futura",
                "trebuchetMS",
                "georgia",
                "palatino",
                "timesNewRoman",
                "americanTypewriter",
                "courierNew",
                "chalkboard",
                "markerFelt",
                "snellRoundhand",
            ];
            let normalized: Vec<String> = curated.iter().map(|n| normalized_family(n)).collect();
            for (key, candidates) in STAND_INS {
                assert!(
                    normalized.iter().any(|n| n == key),
                    "`{key}` is not a curated wire spelling"
                );
                assert!(!candidates.is_empty(), "`{key}` lists no candidates");
            }
        }
    }

    /// Every step of the blur control has to do something. The box radius is
    /// a whole number of pixels and used to be ROUNDED, so 8, 9 and 10 all
    /// blurred identically: the slider moved, the number moved, the render
    /// did not.
    #[test]
    fn every_step_of_the_blur_softens_the_shadow_a_little_more() {
        // Total shadow alpha is constant under blur; its SPREAD is what
        // grows, so measure how far the faint edge reaches.
        let spread = |radius: f64| -> usize {
            let style = TextStyle {
                text_rgba: [255, 255, 255, 255],
                background_rgba: [0, 0, 0, 0],
                padding: 40.0,
                shadow_rgba: [0, 0, 0, 220],
                shadow_radius: radius,
                shadow_offset: [0.0, 0.0],
                ..TextStyle::default()
            };
            let out = rasterize("Now", 1920.0, 1080.0, &style).expect("shadowed");
            out.rgba
                .chunks_exact(4)
                .filter(|px| px[3] > 4 && px[0] < 80)
                .count()
        };

        let (at_8, at_9, at_10) = (spread(8.0), spread(9.0), spread(10.0));
        assert!(
            at_8 != at_9 && at_9 != at_10,
            "8/9/10 must not render the same: {at_8}, {at_9}, {at_10}"
        );

        // And more blur is always softer, never less.
        let mut previous = 0;
        for step in 0..=8 {
            let here = spread(f64::from(step) * 3.0);
            assert!(
                here >= previous,
                "radius {} narrowed the shadow: {here} after {previous}",
                step * 3
            );
            previous = here;
        }
    }

    /// Neither effect is on by default, so every project that existed before
    /// them renders exactly as it did.
    #[test]
    fn effects_are_off_unless_asked_for() {
        let style = TextStyle::default();
        assert_eq!(style.stroke_width, 0.0);
        assert_eq!(style.stroke_rgba[3], 0);
        assert_eq!(style.shadow_rgba[3], 0);
        let a = rasterize("Same", 1920.0, 1080.0, &style).expect("a");
        let b = rasterize(
            "Same",
            1920.0,
            1080.0,
            &TextStyle {
                stroke_rgba: [255, 0, 0, 255],
                stroke_width: 0.0,
                ..TextStyle::default()
            },
        )
        .expect("b");
        assert_eq!(a.rgba, b.rgba, "a zero-width stroke changes nothing");
    }

    /// A shadow is cast by the SILHOUETTE — glyph plus outline — not by the
    /// glyph alone. Casting it from the glyph buries its strongest part
    /// under the stroke painted over it, and a stroked caption then looks
    /// as though it has no shadow: measured at a third of the effect the
    /// same shadow has on unstroked text, which is what a reviewer spotted
    /// by eye.
    #[test]
    fn a_shadow_is_cast_by_the_outline_too() {
        let base = TextStyle {
            text_rgba: [255, 255, 255, 255],
            background_rgba: [0, 0, 0, 0],
            padding: 30.0,
            ..TextStyle::default()
        };
        let shadow = |st: TextStyle| TextStyle {
            shadow_rgba: [0, 0, 0, 220],
            shadow_radius: 12.0,
            shadow_offset: [0.0, 6.0],
            ..st
        };
        let ink =
            |r: &RasterizedText| -> f64 { r.rgba.chunks_exact(4).map(|px| px[3] as f64).sum() };
        let plain = rasterize("Hold", 1920.0, 1080.0, &base).expect("plain");
        let plain_shadowed =
            rasterize("Hold", 1920.0, 1080.0, &shadow(base.clone())).expect("plain shadowed");

        let stroked_style = TextStyle {
            stroke_rgba: [0, 0, 0, 255],
            stroke_width: 5.0,
            ..base.clone()
        };
        let stroked = rasterize("Hold", 1920.0, 1080.0, &stroked_style).expect("stroked");
        let stroked_shadowed =
            rasterize("Hold", 1920.0, 1080.0, &shadow(stroked_style)).expect("stroked shadowed");

        let plain_gain = ink(&plain_shadowed) - ink(&plain);
        let stroked_gain = ink(&stroked_shadowed) - ink(&stroked);
        assert!(plain_gain > 0.0, "the shadow does something on plain text");
        assert!(
            stroked_gain > plain_gain * 0.6,
            "the outline swallowed the shadow: {stroked_gain} vs {plain_gain} unstroked"
        );
    }
}

#[cfg(test)]
mod reveal_layout_tests {
    use super::*;

    fn style() -> TextStyle {
        TextStyle {
            font_size: 48.0,
            padding: 10.0,
            left_margin: 40.0,
            right_margin: 40.0,
            ..TextStyle::default()
        }
    }

    /// The spans have to describe the picture `rasterize` draws, so they are
    /// laid out the same way — and they must march left to right without
    /// gaps or overlaps, or a typewriter would stutter.
    #[test]
    fn word_spans_march_across_the_line_in_order() {
        let layout = reveal_layout("one two three", 1920.0, 1080.0, &style(), RevealBy::Word)
            .expect("layout");
        assert_eq!(layout.units.len(), 3, "three words");
        assert!(layout.units.iter().all(|u| u.line == 0), "all on one line");
        for pair in layout.units.windows(2) {
            assert!(
                pair[0].end_x <= pair[1].start_x,
                "words must not overlap: {:?}",
                pair
            );
            assert!(pair[0].start_x < pair[1].start_x, "and must be in order");
        }
        let last = layout.units.last().unwrap();
        assert!(last.end_x <= layout.width, "inside the raster");
    }

    /// Every unit says where it starts in the text, across paragraphs: what
    /// a synced reveal times a letter or a line inside its word by.
    #[test]
    fn units_carry_their_byte_offsets() {
        let text = "ab cd\nef";
        let chars =
            reveal_layout(text, 1920.0, 1080.0, &style(), RevealBy::Character).expect("layout");
        assert_eq!(chars.text, text);
        let bytes: Vec<usize> = chars.units.iter().map(|u| u.byte).collect();
        assert!(bytes.starts_with(&[0, 1]), "{bytes:?}");
        assert!(bytes.contains(&3) && bytes.contains(&4), "{bytes:?}");
        assert!(bytes.ends_with(&[6, 7]), "the second paragraph: {bytes:?}");
        let lines = reveal_layout(text, 1920.0, 1080.0, &style(), RevealBy::Line).expect("layout");
        let starts: Vec<usize> = lines.units.iter().map(|u| u.byte).collect();
        assert_eq!(starts, vec![0, 6]);
        let words = reveal_layout(text, 1920.0, 1080.0, &style(), RevealBy::Word).expect("layout");
        let starts: Vec<usize> = words.units.iter().map(|u| u.byte).collect();
        assert_eq!(starts, vec![0, 3, 6]);
    }

    /// A typewriter ticks per CLUSTER: an emoji or a combining accent is one
    /// keystroke, not several.
    #[test]
    fn character_spans_are_clusters_not_bytes() {
        let plain =
            reveal_layout("abc", 1920.0, 1080.0, &style(), RevealBy::Character).expect("layout");
        assert_eq!(plain.units.len(), 3);

        let accented = reveal_layout("e\u{0301}", 1920.0, 1080.0, &style(), RevealBy::Character)
            .expect("layout");
        assert_eq!(accented.units.len(), 1, "e + combining acute is one letter");
    }

    /// Wrapped text reveals one line at a time: the spans carry which line
    /// they are on, and the line tops tile the raster.
    #[test]
    fn wrapped_text_reports_a_line_per_span() {
        let long = "wrapping happens when the words no longer fit on a single line at all";
        let layout = reveal_layout(long, 700.0, 1080.0, &style(), RevealBy::Word).expect("layout");
        let lines: Vec<u32> = layout.units.iter().map(|u| u.line).collect();
        assert!(lines.iter().max().copied().unwrap_or(0) > 0, "it wrapped");
        assert!(lines.windows(2).all(|w| w[0] <= w[1]), "in reading order");
        assert_eq!(
            layout.line_tops.len(),
            lines.iter().max().unwrap().to_owned() as usize + 1
        );
        for pair in layout.line_tops.windows(2) {
            assert!(
                (pair[1] - pair[0] - layout.line_height).abs() < 0.001,
                "lines tile by exactly one line height"
            );
        }
    }

    /// A reveal must not move the caption: the layout it measures is the
    /// same box `measure` reports for the whole string.
    #[test]
    fn the_reveal_layout_matches_the_measured_box() {
        let text = "the box must not move";
        let measured = measure(text, 1920.0, 1080.0, &style()).expect("measure");
        let layout = reveal_layout(text, 1920.0, 1080.0, &style(), RevealBy::Word).expect("layout");
        assert_eq!(layout.width, measured.width);
        assert_eq!(layout.height, measured.height);
    }
}
