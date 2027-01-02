//! LaTeX math block (issue #77) — `type: "math"`, `data: {content, display}`.
//!
//! Renders the formula natively with the vendored `latex-rust` crate
//! (`native/vendor/latex-rust`, its egui feature bumped to egui 0.37).
//! Click the preview to edit the LaTeX source; the preview updates live.
//! Any parse/layout error falls back to the raw source with an error badge —
//! never a panic, never a blank block.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use egui::{
    pos2, vec2, Align, Color32, ColorImage, FontId, Frame, Label, Layout, Margin, Painter, Pos2,
    Rect, RichText, Sense, TextEdit, Ui,
};
use latex_rust::{
    layout_with_em_size_pt, parse, shapes as latex_shapes, Color, Dim, EguiOptions, MathFont,
    MathStyle,
};
use serde_json::{json, Value};

use crate::i18n::{t, Key, Locale};
use crate::icons::Icon;
use crate::theme;
use crate::{hud, icon_button, text_button};

/// Hard cap on the LaTeX source length (characters). Longer sources fall back
/// to the raw-source error view instead of feeding the parser unbounded input.
const MAX_SOURCE_CHARS: usize = 4096;

/// Worst-case UTF-8 bytes per char (4). A source longer than this many bytes
/// is oversized by definition, so the byte-length guard skips the char scan.
const MAX_SOURCE_BYTES: usize = MAX_SOURCE_CHARS * 4;

/// Longest raw-source snippet the error fallback lays out with egui. The full
/// source stays untouched in `data.content`; this only bounds per-frame text
/// layout so a pasted megabyte `.tex` file cannot stall the UI.
const MAX_FALLBACK_CHARS: usize = 300;

/// Em size passed to the typesetter for display blocks, in points. 19pt reads
/// well on 1x panels while keeping sub/superscripts (70% script scale) legible.
const FONT_SIZE_PT: i64 = 19;

/// Bounded shape cache: when it reaches this many entries, one existing entry
/// is evicted per insert (never a wholesale clear, which would thrash a page
/// holding more than this many distinct formulas).
const CACHE_CAPACITY: usize = 256;

/// Vertical breathing room around the typeset formula, in logical points.
const PAD: f32 = 11.0;

/// Supersampling factor per axis: 4x4 = 16 coverage samples per device pixel.
/// epaint does not antialias meshes, so the rasterizer resolves glyph outlines
/// itself and hands egui a texture whose edges carry fractional alpha.
const SS: usize = 4;
const SS_F: f32 = SS as f32;
const SS_TOTAL: usize = SS * SS;

/// Hard limits on the rasterized texture so a pathological formula cannot
/// exhaust memory: at most this many device pixels per side and in total.
const MAX_RASTER_SIDE: usize = 8192;
const MAX_RASTER_PIXELS: usize = 16_000_000;

/// Bound on per-Context texture handles (one per distinct raster key).
const TEXTURE_CACHE_CAPACITY: usize = 160;

/// A typeset formula rasterized with supersampling, in device pixels.
///
/// `image` is premultiplied RGBA (`ColorImage` is premultiplied), generated at
/// `ppp` device pixels per logical point. Draw it through [`paint_raster`],
/// which uploads/caches the egui texture in the `Context`.
pub(crate) struct MathRaster {
    /// Cache key (content, em, ppp, ink, display). Also names the texture.
    pub(crate) key: u64,
    /// Premultiplied RGBA coverage image, `size_px` device pixels.
    pub(crate) image: Arc<ColorImage>,
    /// Raster dimensions in device pixels.
    pub(crate) size_px: [usize; 2],
    /// Device pixels per logical point the raster was generated for.
    pub(crate) ppp: f32,
    /// Layout bounding rect relative to the image origin, in device pixels.
    pub(crate) layout_px: Rect,
    /// Distance from the image top to the formula baseline, in device pixels.
    pub(crate) baseline_px: f32,
}

impl MathRaster {
    /// Raster size in logical points.
    pub(crate) fn size_pt(&self) -> egui::Vec2 {
        vec2(
            self.size_px[0] as f32 / self.ppp,
            self.size_px[1] as f32 / self.ppp,
        )
    }

    /// Baseline offset from the image top, in logical points.
    pub(crate) fn baseline_pt(&self) -> f32 {
        self.baseline_px / self.ppp
    }
}

/// Cached raster, keyed by everything that affects the pixels.
pub(crate) type RenderedShapes = Arc<MathRaster>;

/// Concrete outcome of rendering one LaTeX source string.
enum Rendered {
    Empty,
    Shapes(RenderedShapes),
    Error(String),
}

/// Trim only the outer whitespace — inner spaces are meaningful in LaTeX.
/// The normalized form is what the cache key hashes and what gets typeset.
fn normalized_content(source: &str) -> &str {
    source.trim()
}

/// True when the source exceeds [`MAX_SOURCE_CHARS`]. A byte-length fast path
/// rejects anything longer than `MAX_SOURCE_CHARS * 4` bytes (worst-case
/// UTF-8) without scanning a single char; shorter strings count chars once.
fn is_oversized(source: &str) -> bool {
    source.len() > MAX_SOURCE_BYTES || source.chars().count() > MAX_SOURCE_CHARS
}

/// Display-only preview of the raw source for the error fallback: at most
/// [`MAX_FALLBACK_CHARS`] chars, with a trailing `…` when cut. Returns the
/// preview and whether truncation happened. `data.content` is never modified.
fn fallback_preview(source: &str) -> (String, bool) {
    let preview = crate::util::truncate_chars(normalized_content(source), MAX_FALLBACK_CHARS);
    // `truncate_chars` only appends `…` when it actually cut text, so a
    // preview exceeding the cap means the source was truncated.
    let truncated = preview.chars().count() > MAX_FALLBACK_CHARS;
    (preview, truncated)
}

/// Hint shown under a truncated fallback preview (no dedicated i18n key yet).
fn truncated_hint(locale: Locale) -> &'static str {
    match locale {
        Locale::Ru => "Исходник обрезан для предпросмотра",
        Locale::En => "Source truncated for preview",
    }
}

/// Load STIX Two Math once per process. Font-loading failure is cached too and
/// surfaces as an error string so the block falls back to the raw-source view.
fn cached_font() -> Result<&'static MathFont, String> {
    static FONT: OnceLock<Result<MathFont, String>> = OnceLock::new();
    FONT.get_or_init(|| MathFont::stix_two_math().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(|err| err.clone())
}

/// Process-wide shape cache. Keyed by everything that affects the emitted
/// geometry: normalized source, em size, `pixels_per_point` (the typesetter's
/// output is in device pixels), ink color, and display-vs-inline style.
fn cache_key(content: &str, font_size_pt: i64, ppp: f32, ink: Color32, display: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    content.hash(&mut hasher);
    font_size_pt.hash(&mut hasher);
    ppp.clamp(0.5, 4.0).to_bits().hash(&mut hasher);
    ink.to_array().hash(&mut hasher);
    display.hash(&mut hasher);
    hasher.finish()
}

/// Cache key for the inline (f32 em) variant. The domain tag keeps it from
/// colliding with the block-level [`cache_key`] (i64 points).
fn cache_key_em(content: &str, font_size_pt: f32, ppp: f32, ink: Color32, display: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "inline-em-v1".hash(&mut hasher);
    content.hash(&mut hasher);
    font_size_pt.clamp(1.0, 96.0).to_bits().hash(&mut hasher);
    ppp.clamp(0.5, 4.0).to_bits().hash(&mut hasher);
    ink.to_array().hash(&mut hasher);
    display.hash(&mut hasher);
    hasher.finish()
}

fn shape_cache() -> &'static Mutex<HashMap<u64, RenderedShapes>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, RenderedShapes>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Store `rendered` under `key` and return the entry now cached for it. If
/// another render won the race, keep its `Arc` (so every later hit shares one
/// Arc). At capacity, evict a single existing entry instead of clearing the
/// whole map.
fn insert_shape(
    map: &mut HashMap<u64, RenderedShapes>,
    key: u64,
    rendered: RenderedShapes,
) -> RenderedShapes {
    if let Some(existing) = map.get(&key) {
        return Arc::clone(existing);
    }
    if map.len() >= CACHE_CAPACITY {
        if let Some(oldest) = map.keys().next().copied() {
            map.remove(&oldest);
        }
    }
    map.insert(key, Arc::clone(&rendered));
    rendered
}

/// Typeset + rasterize `content`, or return the cached raster if the same
/// inputs were already rendered. `ppp` must already be clamped.
fn shapes_for(
    content: &str,
    font_size_pt: i64,
    ppp: f32,
    ink: Color32,
    display: bool,
) -> Result<RenderedShapes, String> {
    let key = cache_key(content, font_size_pt, ppp, ink, display);
    shapes_cached(
        content,
        key,
        Dim::from_i64(font_size_pt),
        font_size_pt as f32,
        ppp,
        ink,
        display,
    )
}

/// Shared cache lookup + typeset + supersampled rasterization for both the
/// block (integer points) and inline (fractional em) entry points.
fn shapes_cached(
    content: &str,
    key: u64,
    em: Dim,
    em_pt: f32,
    ppp: f32,
    ink: Color32,
    display: bool,
) -> Result<RenderedShapes, String> {
    let cache = shape_cache();
    if let Ok(map) = cache.lock() {
        if let Some(hit) = map.get(&key) {
            return Ok(Arc::clone(hit));
        }
    }

    // The lock is not held across typesetting/rasterizing: a slow formula must
    // not block other threads reading the cache.
    let rendered = build_raster(key, content, &em, em_pt, ppp, ink, display)?;
    if let Ok(mut map) = cache.lock() {
        // Another thread may have rendered the same key while this one was
        // busy: `insert_shape` keeps the entry already in the map so every
        // later hit shares one Arc, and evicts at most one old entry.
        return Ok(insert_shape(&mut map, key, rendered));
    }
    Ok(rendered)
}

/// Lay the formula out with `latex-rust`, emit its egui primitives (glyph
/// meshes, rules/rects, fraction bars as line segments), then rasterize them
/// at `ppp` device pixels per point with 4x4 supersampling so every edge gets
/// fractional alpha. Returns the premultiplied RGBA image plus the geometry
/// needed to align it (layout rect and baseline in device pixels).
fn build_raster(
    key: u64,
    content: &str,
    em: &Dim,
    em_pt: f32,
    ppp: f32,
    ink: Color32,
    display: bool,
) -> Result<RenderedShapes, String> {
    let font = cached_font()?;
    let ast = parse(content).map_err(|err| err.to_string())?;
    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let tree = layout_with_em_size_pt(&ast, font, style, em).map_err(|err| err.to_string())?;
    let mut options = EguiOptions::new();
    options.font_size_pt = em.clone();
    let [r, g, b, _a] = ink.to_array();
    options.color = Color::rgb(r, g, b);
    options.display = display;
    let (shapes, layout_rect) = latex_shapes(&tree, font, &options, Pos2::ZERO, ppp)
        .map_err(|err| err.to_string())?;

    let em_px = em_pt * ppp;
    let baseline_px = f32::from_bits(tree.height.to_ieee32_bits()) * em_px;

    // Union of the layout box and everything the primitives actually paint
    // (glyph outlines can overhang the layout box), plus a 1px AA margin.
    let mut bounds = layout_rect;
    shapes_bounds(&shapes, &mut bounds);
    let x0 = bounds.min.x.floor() - 1.0;
    let y0 = bounds.min.y.floor() - 1.0;
    let x1 = bounds.max.x.ceil() + 1.0;
    let y1 = bounds.max.y.ceil() + 1.0;
    let wf = (x1 - x0).max(1.0);
    let hf = (y1 - y0).max(1.0);
    let w = wf.round() as usize;
    let h = hf.round() as usize;
    if w > MAX_RASTER_SIDE
        || h > MAX_RASTER_SIDE
        || (w as u64) * (h as u64) > MAX_RASTER_PIXELS as u64
    {
        return Err(format!(
            "formula too large to rasterize ({w}x{h} px exceeds {MAX_RASTER_SIDE}px side / {MAX_RASTER_PIXELS} pixel limit)"
        ));
    }

    let mut masks = Masks::new(w, h);
    rasterize_shapes(&shapes, x0, y0, w, h, &mut masks);
    let pixels = masks.composite();
    let image = ColorImage::new([w, h], pixels);
    let origin_shift = vec2(x0, y0);
    Ok(Arc::new(MathRaster {
        key,
        image: Arc::new(image),
        size_px: [w, h],
        ppp,
        layout_px: layout_rect.translate(-origin_shift),
        baseline_px: baseline_px - y0,
    }))
}

/// Grow `out` to cover every primitive in `shapes` (recursing into groups).
fn shapes_bounds(shapes: &[egui::Shape], out: &mut Rect) {
    for shape in shapes {
        match shape {
            egui::Shape::Vec(list) => shapes_bounds(list, out),
            egui::Shape::Mesh(mesh) => {
                for vertex in &mesh.vertices {
                    *out = out.union(Rect::from_min_max(vertex.pos, vertex.pos));
                }
            }
            egui::Shape::Rect(rs) => {
                *out = out.union(rs.rect.expand(rs.stroke.width * 0.5));
            }
            egui::Shape::LineSegment { points, stroke } => {
                let r = Rect::from_two_pos(points[0], points[1]).expand(stroke.width * 0.5);
                *out = out.union(r);
            }
            _ => {}
        }
    }
}

/// Per-color coverage masks: one `u16` per device pixel, one bit per (4x4)
/// subsample. OR-ing coverage bits across shapes removes seams on shared
/// edges; each distinct paint color gets its own layer (usually just one).
struct Masks {
    w: usize,
    h: usize,
    layers: Vec<(Color32, Vec<u16>)>,
}

impl Masks {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            layers: Vec::new(),
        }
    }

    fn layer(&mut self, color: Color32) -> &mut [u16] {
        if let Some(idx) = self.layers.iter().position(|(c, _)| *c == color) {
            return &mut self.layers[idx].1;
        }
        self.layers.push((color, vec![0u16; self.w * self.h]));
        let last = self.layers.len() - 1;
        &mut self.layers[last].1
    }

    /// Resolve coverage masks into premultiplied RGBA pixels.
    fn composite(&self) -> Vec<Color32> {
        let n = self.w * self.h;
        let mut pixels = vec![Color32::TRANSPARENT; n];
        if let Some((color, bits)) = self.layers.first() {
            let cr = color.r() as u32;
            let cg = color.g() as u32;
            let cb = color.b() as u32;
            let ca = color.a() as f32 / 255.0;
            for (i, &mask) in bits.iter().enumerate() {
                if mask == 0 {
                    continue;
                }
                let cov = mask.count_ones() as f32 / SS_TOTAL as f32;
                let alpha = (cov * ca * 255.0).round().clamp(0.0, 255.0) as u8;
                let a = alpha as u32;
                pixels[i] = Color32::from_rgba_premultiplied(
                    ((cr * a + 127) / 255) as u8,
                    ((cg * a + 127) / 255) as u8,
                    ((cb * a + 127) / 255) as u8,
                    alpha,
                );
            }
        }
        if self.layers.len() > 1 {
            // Multi-color formula (\color / \colorbox): plain source-over.
            for i in 0..n {
                let mut dst = [0.0f32; 4];
                for (color, bits) in &self.layers {
                    let mask = bits[i];
                    if mask == 0 {
                        continue;
                    }
                    let cov = mask.count_ones() as f32 / SS_TOTAL as f32;
                    let sa = cov * (color.a() as f32 / 255.0);
                    let inv = 1.0 - sa;
                    dst[0] = color.r() as f32 / 255.0 * sa + dst[0] * inv;
                    dst[1] = color.g() as f32 / 255.0 * sa + dst[1] * inv;
                    dst[2] = color.b() as f32 / 255.0 * sa + dst[2] * inv;
                    dst[3] = sa + dst[3] * inv;
                }
                pixels[i] = Color32::from_rgba_premultiplied(
                    (dst[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (dst[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (dst[2] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (dst[3] * 255.0).round().clamp(0.0, 255.0) as u8,
                );
            }
        }
        pixels
    }
}

fn rasterize_shapes(shapes: &[egui::Shape], x0: f32, y0: f32, w: usize, h: usize, out: &mut Masks) {
    for shape in shapes {
        match shape {
            egui::Shape::Vec(list) => rasterize_shapes(list, x0, y0, w, h, out),
            egui::Shape::Mesh(mesh) => {
                let verts = &mesh.vertices;
                for tri in mesh.indices.chunks_exact(3) {
                    let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                    if i0 >= verts.len() || i1 >= verts.len() || i2 >= verts.len() {
                        continue;
                    }
                    let color = verts[i0].color;
                    if color.a() == 0 {
                        continue;
                    }
                    let mask = out.layer(color);
                    fill_triangle(
                        mask,
                        w,
                        h,
                        x0,
                        y0,
                        verts[i0].pos,
                        verts[i1].pos,
                        verts[i2].pos,
                    );
                }
            }
            egui::Shape::Rect(rs) => {
                if rs.fill.a() > 0 {
                    let mask = out.layer(rs.fill);
                    fill_rect(mask, w, h, x0, y0, rs.rect);
                }
                if rs.stroke.width > 0.0 && rs.stroke.color.a() > 0 {
                    let half = rs.stroke.width * 0.5;
                    let outer = rs.rect.expand(half);
                    let inner = rs.rect.shrink(half);
                    let mask = out.layer(rs.stroke.color);
                    fill_ring(mask, w, h, x0, y0, outer, inner);
                }
            }
            egui::Shape::LineSegment { points, stroke } => {
                if stroke.width <= 0.0 || stroke.color.a() == 0 {
                    continue;
                }
                let mask = out.layer(stroke.color);
                fill_capsule(
                    mask,
                    w,
                    h,
                    x0,
                    y0,
                    points[0],
                    points[1],
                    stroke.width * 0.5,
                );
            }
            _ => {}
        }
    }
}

/// Clamp a device-space box to a range of subsample indices.
fn sub_bounds(
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    min: Pos2,
    max: Pos2,
) -> Option<(usize, usize, usize, usize)> {
    let sw = (w * SS) as f32;
    let sh = (h * SS) as f32;
    let sx0 = ((min.x - x0) * SS_F).floor().clamp(0.0, sw) as usize;
    let sx1 = ((max.x - x0) * SS_F).ceil().clamp(0.0, sw) as usize;
    let sy0 = ((min.y - y0) * SS_F).floor().clamp(0.0, sh) as usize;
    let sy1 = ((max.y - y0) * SS_F).ceil().clamp(0.0, sh) as usize;
    if sx0 >= sx1 || sy0 >= sy1 {
        return None;
    }
    Some((sx0, sx1, sy0, sy1))
}

#[inline]
fn set_bit(mask: &mut [u16], w: usize, sx: usize, sy: usize) {
    mask[(sy / SS) * w + (sx / SS)] |= 1u16 << ((sy % SS) * SS + (sx % SS));
}

fn fill_rect(mask: &mut [u16], w: usize, h: usize, x0: f32, y0: f32, r: Rect) {
    if r.max.x <= r.min.x || r.max.y <= r.min.y {
        return;
    }
    let Some((sx0, sx1, sy0, sy1)) = sub_bounds(w, h, x0, y0, r.min, r.max) else {
        return;
    };
    for sy in sy0..sy1 {
        let py = y0 + (sy as f32 + 0.5) / SS_F;
        if py < r.min.y || py > r.max.y {
            continue;
        }
        for sx in sx0..sx1 {
            let px = x0 + (sx as f32 + 0.5) / SS_F;
            if px >= r.min.x && px <= r.max.x {
                set_bit(mask, w, sx, sy);
            }
        }
    }
}

/// Stroke ring: inside `outer` but outside `inner`.
fn fill_ring(mask: &mut [u16], w: usize, h: usize, x0: f32, y0: f32, outer: Rect, inner: Rect) {
    if outer.max.x <= outer.min.x || outer.max.y <= outer.min.y {
        return;
    }
    let Some((sx0, sx1, sy0, sy1)) = sub_bounds(w, h, x0, y0, outer.min, outer.max) else {
        return;
    };
    let inner_valid = inner.max.x > inner.min.x && inner.max.y > inner.min.y;
    for sy in sy0..sy1 {
        let py = y0 + (sy as f32 + 0.5) / SS_F;
        if py < outer.min.y || py > outer.max.y {
            continue;
        }
        for sx in sx0..sx1 {
            let px = x0 + (sx as f32 + 0.5) / SS_F;
            if px < outer.min.x || px > outer.max.x {
                continue;
            }
            let in_inner = inner_valid
                && px >= inner.min.x
                && px <= inner.max.x
                && py >= inner.min.y
                && py <= inner.max.y;
            if !in_inner {
                set_bit(mask, w, sx, sy);
            }
        }
    }
}

fn fill_triangle(
    mask: &mut [u16],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    a: Pos2,
    b: Pos2,
    c: Pos2,
) {
    // Skip degenerate triangles: the inclusive edge test would fill their box.
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    if area.abs() < 1e-6 {
        return;
    }
    let min = pos2(a.x.min(b.x).min(c.x), a.y.min(b.y).min(c.y));
    let max = pos2(a.x.max(b.x).max(c.x), a.y.max(b.y).max(c.y));
    let Some((sx0, sx1, sy0, sy1)) = sub_bounds(w, h, x0, y0, min, max) else {
        return;
    };
    for sy in sy0..sy1 {
        let py = y0 + (sy as f32 + 0.5) / SS_F;
        for sx in sx0..sx1 {
            let px = x0 + (sx as f32 + 0.5) / SS_F;
            let d1 = (px - b.x) * (a.y - b.y) - (a.x - b.x) * (py - b.y);
            let d2 = (px - c.x) * (b.y - c.y) - (b.x - c.x) * (py - c.y);
            let d3 = (px - a.x) * (c.y - a.y) - (c.x - a.x) * (py - a.y);
            let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
            let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
            if !(has_neg && has_pos) {
                set_bit(mask, w, sx, sy);
            }
        }
    }
}

/// Round-capped line (capsule) of radius `r` around `a`–`b`.
fn fill_capsule(mask: &mut [u16], w: usize, h: usize, x0: f32, y0: f32, a: Pos2, b: Pos2, r: f32) {
    if r <= 0.0 {
        return;
    }
    let min = pos2(a.x.min(b.x) - r, a.y.min(b.y) - r);
    let max = pos2(a.x.max(b.x) + r, a.y.max(b.y) + r);
    let Some((sx0, sx1, sy0, sy1)) = sub_bounds(w, h, x0, y0, min, max) else {
        return;
    };
    let d = b - a;
    let len2 = d.x * d.x + d.y * d.y;
    let r2 = r * r;
    for sy in sy0..sy1 {
        let py = y0 + (sy as f32 + 0.5) / SS_F;
        for sx in sx0..sx1 {
            let px = x0 + (sx as f32 + 0.5) / SS_F;
            let t = if len2 > 0.0 {
                (((px - a.x) * d.x + (py - a.y) * d.y) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let qx = a.x + d.x * t;
            let qy = a.y + d.y * t;
            let rx = px - qx;
            let ry = py - qy;
            if rx * rx + ry * ry <= r2 {
                set_bit(mask, w, sx, sy);
            }
        }
    }
}

fn texture_cache_id() -> egui::Id {
    egui::Id::new("capsulecraft-math-raster-textures-v1")
}

/// Upload the raster to the egui texture manager (once per Context+key) and
/// return its texture id. Texture handles live in `Context` temp data, never in
/// the global raster cache so headless tests with fresh contexts stay valid.
fn raster_texture(ctx: &egui::Context, raster: &MathRaster) -> Option<egui::TextureId> {
    let max_side = ctx.input(|i| i.max_texture_side).max(1);
    if raster.size_px[0] > max_side || raster.size_px[1] > max_side {
        return None;
    }
    let cache_id = texture_cache_id();
    if let Some(id) = ctx
        .data(|d| d.get_temp::<HashMap<u64, egui::TextureHandle>>(cache_id))
        .and_then(|map| map.get(&raster.key).map(|h| h.id()))
    {
        return Some(id);
    }
    let handle = ctx.load_texture(
        format!("math-raster-{:016x}", raster.key),
        (*raster.image).clone(),
        egui::TextureOptions::LINEAR,
    );
    let id = handle.id();
    ctx.data_mut(|d| {
        let map = d.get_temp_mut_or_default::<HashMap<u64, egui::TextureHandle>>(cache_id);
        if map.len() >= TEXTURE_CACHE_CAPACITY {
            if let Some(oldest) = map.keys().next().copied() {
                map.remove(&oldest);
            }
        }
        map.insert(raster.key, handle);
    });
    Some(id)
}

/// Paint `raster` into `rect` (logical points) via the texture cache.
pub(crate) fn paint_raster(
    ctx: &egui::Context,
    painter: &Painter,
    raster: &MathRaster,
    rect: Rect,
) {
    if let Some(tex) = raster_texture(ctx, raster) {
        painter.image(
            tex,
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

/// Inline-math helper (issue #80 phase 2): cached supersampled raster for an
/// arbitrary em size in points (e.g. 12.0 / 15.5 / 19.0), in inline
/// (`display = false`) style, generated at `ppp` device pixels per point.
///
/// Returns `None` for empty source, sources over [`MAX_SOURCE_CHARS`], a
/// non-positive/NaN em size, a missing math font, any parser/layout error or a
/// formula too large to rasterize — callers fall back to the literal `$…$`
/// text, never a panic. The raster carries its baseline (`MathRaster::baseline_pt`)
/// so callers align it on the surrounding text baseline.
pub(crate) fn inline_shapes(
    content: &str,
    font_size_pt: f32,
    ppp: f32,
    ink: Color32,
) -> Option<RenderedShapes> {
    let source = normalized_content(content);
    if source.is_empty() || is_oversized(source) {
        return None;
    }
    if !font_size_pt.is_finite() || font_size_pt <= 0.0 {
        return None;
    }
    let ppp = ppp.clamp(0.5, 4.0);
    let clamped = font_size_pt.clamp(1.0, 96.0);
    // Hundredth-of-a-point precision keeps 15.5 distinct from 15 and 16 while
    // staying an exact rational em for the typesetter.
    let hundredths = (clamped * 100.0).round() as i64;
    let em = Dim::ratio(hundredths, 100);
    let key = cache_key_em(source, clamped, ppp, ink, false);
    shapes_cached(source, key, em, clamped, ppp, ink, false).ok()
}

/// Render a source string: empty → placeholder, oversized/parse error → error
/// fallback, otherwise cached typeset shapes.
fn render_source(source: &str, ink: Color32, display: bool, ppp: f32) -> Rendered {
    let source = normalized_content(source);
    if source.is_empty() {
        return Rendered::Empty;
    }
    if is_oversized(source) {
        return Rendered::Error(format!(
            "LaTeX source exceeds {MAX_SOURCE_CHARS} characters"
        ));
    }
    let ppp = ppp.clamp(0.5, 4.0);
    match shapes_for(source, FONT_SIZE_PT, ppp, ink, display) {
        Ok(shapes) => Rendered::Shapes(shapes),
        Err(err) => Rendered::Error(err),
    }
}

fn with_cursor(response: egui::Response, interactive: bool) -> egui::Response {
    if interactive {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Draw the formula (or placeholder/error fallback) into the current layout
/// column. When `interactive` the returned response is clickable and carries
/// a pointing-hand cursor.
fn draw_preview(
    ui: &mut Ui,
    source: &str,
    display: bool,
    locale: Locale,
    interactive: bool,
) -> egui::Response {
    let ppp = ui.ctx().pixels_per_point().clamp(0.5, 4.0);
    let available = ui.available_width().max(1.0);
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };

    match render_source(source, theme::ink(), display, ppp) {
        Rendered::Empty => {
            let galley = ui.painter().layout(
                t(locale, Key::MathPlaceholder).to_string(),
                FontId::new(12.0, theme::mono()),
                theme::faint(),
                available,
            );
            let (slot, response) =
                ui.allocate_exact_size(vec2(available, galley.size().y + PAD * 2.0), sense);
            let pos = pos2(
                slot.center().x - galley.size().x / 2.0,
                slot.center().y - galley.size().y / 2.0,
            );
            ui.painter().galley(pos, galley, theme::faint());
            with_cursor(response, interactive)
        }
        Rendered::Shapes(rendered) => {
            let raster = rendered.as_ref();
            let size = raster.size_pt();
            // Layout-box center in logical points (the raster itself carries a
            // little padding around the ink).
            let layout_center = pos2(
                raster.layout_px.center().x / ppp,
                raster.layout_px.center().y / ppp,
            );
            // A formula wider than the available column is scaled down to fit
            // instead of being clipped by the block's clip rect.
            let fit = if size.x > available && size.x > 0.0 {
                (available / size.x).clamp(0.01, 1.0)
            } else {
                1.0
            };
            let shown = size * fit;
            let (slot, response) =
                ui.allocate_exact_size(vec2(available, shown.y + PAD * 2.0), sense);
            let image_min = slot.center() - layout_center.to_vec2() * fit;
            let image_rect = Rect::from_min_size(image_min, shown);
            let painter = ui.painter().with_clip_rect(slot.intersect(ui.clip_rect()));
            paint_raster(ui.ctx(), &painter, raster, image_rect);
            with_cursor(response, interactive)
        }
        Rendered::Error(err) => {
            // The raw source can be a pasted megabyte file: lay out a bounded
            // preview instead of every character, every frame.
            let (preview, truncated) = fallback_preview(source);
            let area = ui
                .vertical(|ui| {
                    let badge = hud(ui, t(locale, Key::MathError), theme::bad());
                    let _ = badge.on_hover_text(&err);
                    ui.add_space(4.0);
                    ui.add(
                        Label::new(
                            RichText::new(preview)
                                .font(FontId::new(12.0, theme::mono()))
                                .color(theme::muted()),
                        )
                        .wrap(),
                    );
                    if truncated {
                        ui.add_space(2.0);
                        let _ = hud(ui, truncated_hint(locale), theme::faint());
                    }
                })
                .response;
            let response = if interactive {
                area.interact(Sense::click())
            } else {
                area
            };
            with_cursor(response, interactive)
        }
    }
}

pub fn draw_math_block(ui: &mut Ui, block: &mut Value, locale: Locale) -> bool {
    let mut changed = false;
    let block_id = block
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("blk")
        .to_string();
    let editing_key = ui.scope_id().with(("math-editing", block_id.as_str()));
    let editor_id = ui.scope_id().with(("math-editor", block_id.as_str()));
    let mut editing: bool = ui.data(|d| d.get_temp(editing_key).unwrap_or(false));

    Frame::new()
        .fill(theme::sunken())
        .corner_radius(theme::RADIUS)
        .stroke(theme::hairline())
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 10,
            bottom: 12,
        })
        .show(ui, |ui| {
            let display = block
                .get("data")
                .and_then(|data| data.get("display"))
                .and_then(Value::as_bool)
                .unwrap_or(true);

            // ── Header: label + edit toggle / hint ────────────────────────
            ui.horizontal(|ui| {
                let _ = hud(ui, "LaTeX", theme::faint());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if editing {
                        if text_button(ui, None, t(locale, Key::Done), true).clicked() {
                            editing = false;
                            ui.memory_mut(|m| m.surrender_focus(editor_id));
                        }
                    } else {
                        if icon_button(
                            ui,
                            Icon::Pen,
                            t(locale, Key::MathEditHint),
                            true,
                            false,
                        )
                        .clicked()
                        {
                            editing = true;
                            ui.memory_mut(|m| m.request_focus(editor_id));
                        }
                        let _ = hud(ui, t(locale, Key::MathEditHint), theme::faint());
                    }
                });
            });
            ui.add_space(8.0);

            if editing {
                let mut content = block
                    .get("data")
                    .and_then(|data| data.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let rows = content.lines().count().max(2);
                let editor = ui.add(
                    TextEdit::multiline(&mut content)
                        .id(editor_id)
                        .code_editor()
                        .font(FontId::new(12.5, theme::mono()))
                        .text_color(theme::ink())
                        .frame(Frame::NONE)
                        .margin(Margin::same(0))
                        .desired_width(f32::INFINITY)
                        .desired_rows(rows)
                        .hint_text(t(locale, Key::MathPlaceholder)),
                );
                if editor.changed() {
                    block["data"]["content"] = json!(content);
                    changed = true;
                }
                // egui itself releases text-edit focus when Esc is pressed, so
                // don't require `has_focus()` here: either way the block leaves
                // edit mode on Esc.
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    editing = false;
                    editor.surrender_focus();
                }
                ui.add_space(8.0);
                // Live preview: edits update the typeset formula every frame.
                let _ = draw_preview(ui, &content, display, locale, false);
            } else {
                // Borrow the stored source instead of cloning it every frame:
                // a pasted megabyte `.tex` file must not be copied per frame.
                let content = block
                    .get("data")
                    .and_then(|data| data.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let preview = draw_preview(ui, content, display, locale, true);
                if preview.clicked() {
                    editing = true;
                    ui.memory_mut(|m| m.request_focus(editor_id));
                }
            }

            ui.data_mut(|d| d.insert_temp(editing_key, editing));
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ink() -> Color32 {
        theme::ink()
    }

    #[test]
    fn normalized_content_trims_only_outer_whitespace() {
        assert_eq!(normalized_content("  \\frac{a}{b}\n"), "\\frac{a}{b}");
        assert_eq!(normalized_content("\t x + y "), "x + y");
        assert_eq!(normalized_content("   "), "");
        // Inner whitespace is significant and must survive normalization.
        assert_eq!(normalized_content(" a b "), "a b");
    }

    #[test]
    fn cache_key_tracks_every_render_input() {
        let base = cache_key("x", 17, 1.0, ink(), true);
        assert_eq!(base, cache_key("x", 17, 1.0, ink(), true));
        assert_ne!(base, cache_key("y", 17, 1.0, ink(), true));
        assert_ne!(base, cache_key("x", 18, 1.0, ink(), true));
        assert_ne!(base, cache_key("x", 17, 1.0, ink(), false));
        assert_ne!(base, cache_key("x", 17, 2.0, ink(), true));
        assert_ne!(
            base,
            cache_key("x", 17, 1.0, Color32::from_rgb(1, 2, 3), true)
        );
        // Out-of-range ppp is clamped before hashing.
        assert_eq!(
            cache_key("x", 17, 0.01, ink(), true),
            cache_key("x", 17, 0.5, ink(), true)
        );
        assert_eq!(
            cache_key("x", 17, 99.0, ink(), true),
            cache_key("x", 17, 4.0, ink(), true)
        );
    }

    #[test]
    fn renders_and_caches_valid_formula_shapes() {
        let first = shapes_for("\\frac{a}{b}", FONT_SIZE_PT, 1.0, ink(), true)
            .expect("valid formula must typeset");
        assert!(
            !first.image.pixels.is_empty(),
            "typesetter rasterized no pixels"
        );
        assert!(first.size_pt().x > 0.0 && first.size_pt().y > 0.0);
        let second = shapes_for("\\frac{a}{b}", FONT_SIZE_PT, 1.0, ink(), true)
            .expect("cached formula must typeset");
        assert!(
            Arc::ptr_eq(&first, &second),
            "identical inputs must hit the shape cache"
        );
    }

    #[test]
    fn render_source_classifies_empty_oversized_and_invalid() {
        assert!(matches!(
            render_source("   ", ink(), true, 1.0),
            Rendered::Empty
        ));
        assert!(matches!(
            render_source("\\frac{a}{b}", ink(), true, 1.0),
            Rendered::Shapes(_)
        ));
        let oversized = "x".repeat(MAX_SOURCE_CHARS + 1);
        match render_source(&oversized, ink(), true, 1.0) {
            Rendered::Error(err) => assert!(err.contains("4096"), "{err}"),
            _ => panic!("oversized source must fall back to the error view"),
        }
        match render_source("\\frac{", ink(), true, 1.0) {
            Rendered::Error(err) => assert!(!err.is_empty()),
            _ => panic!("unterminated \\frac must fall back to the error view"),
        }
    }

    #[test]
    fn draws_valid_and_invalid_formulas_headlessly() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0))),
            ..Default::default()
        };
        let mut valid = json!({
            "id": "math-valid",
            "type": "math",
            "data": { "content": "\\frac{a}{b}", "display": true }
        });
        let mut invalid = json!({
            "id": "math-invalid",
            "type": "math",
            "data": { "content": "\\frac{", "display": true }
        });
        let mut empty = json!({
            "id": "math-empty",
            "type": "math",
            "data": { "content": "", "display": true }
        });
        let valid_before = valid.clone();
        let invalid_before = invalid.clone();
        let empty_before = empty.clone();

        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert!(!draw_math_block(ui, &mut valid, Locale::En));
                assert!(!draw_math_block(ui, &mut invalid, Locale::En));
                assert!(!draw_math_block(ui, &mut empty, Locale::En));
            });
        });
        out.textures_delta.clear();
        assert!(
            !out.shapes.is_empty(),
            "the block must paint something for every formula"
        );

        // Drawing without edits must not touch the block JSON — including the
        // invalid formula, which falls back to the raw source + error badge.
        assert_eq!(valid, valid_before);
        assert_eq!(invalid, invalid_before);
        assert_eq!(empty, empty_before);
    }

    #[test]
    fn editing_writes_back_text_and_esc_exits() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0));
        let mut block = json!({
            "id": "math-edit",
            "type": "math",
            "data": { "content": "a", "display": true }
        });

        // Frame 1: force edit mode, focus the source editor, type "+b".
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![egui::Event::Text("+b".to_string())],
            ..Default::default()
        };
        let mut changed = false;
        let mut editing_after = true;
        let mut out = ctx.run_ui(raw, |ui| {
            let editing_key = ui.scope_id().with(("math-editing", "math-edit"));
            let editor_id = ui.scope_id().with(("math-editor", "math-edit"));
            ui.data_mut(|d| d.insert_temp(editing_key, true));
            ui.memory_mut(|m| m.request_focus(editor_id));
            changed = draw_math_block(ui, &mut block, Locale::En);
            editing_after = ui.data(|d| d.get_temp(editing_key).unwrap_or(false));
        });
        out.textures_delta.clear();
        assert!(
            changed,
            "typing into the editor must report a change to the block"
        );
        assert!(
            editing_after,
            "the block must stay in edit mode while typing"
        );
        let content = block["data"]["content"].as_str().unwrap_or("");
        assert!(
            content.contains("a") && content.contains("+b"),
            "typed text must be written back to data.content, got {content:?}"
        );

        // Frame 2: Esc exits edit mode (temp state flips back to false).
        let esc = egui::Modifiers::NONE;
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: esc,
            }],
            ..Default::default()
        };
        let mut editing_after_esc = true;
        let mut out = ctx.run_ui(raw, |ui| {
            let editing_key = ui.scope_id().with(("math-editing", "math-edit"));
            let _ = draw_math_block(ui, &mut block, Locale::En);
            editing_after_esc = ui.data(|d| d.get_temp(editing_key).unwrap_or(false));
        });
        out.textures_delta.clear();
        assert!(!editing_after_esc, "Esc must leave edit mode");
    }

    #[test]
    fn renders_when_font_is_missing_via_error_fallback_shape() {
        // Exercise the error view path directly: the error message is rendered
        // as a badge + raw monospace source, never a panic.
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let response = draw_preview(ui, "\\frac{", true, Locale::En, true);
                assert!(response.rect.width() > 0.0);
            });
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }

    /// Fallback previews are bounded: long sources get a `…`-terminated
    /// snippet of at most `MAX_FALLBACK_CHARS` chars, short ones stay intact.
    #[test]
    fn fallback_preview_bounds_long_sources_and_keeps_short_ones() {
        let (short, short_truncated) = fallback_preview("\\frac{");
        assert!(!short_truncated, "short source must not be marked truncated");
        assert_eq!(short, "\\frac{");

        let exact = "x".repeat(MAX_FALLBACK_CHARS);
        let (exact_preview, exact_truncated) = fallback_preview(&exact);
        assert!(!exact_truncated);
        assert_eq!(exact_preview.chars().count(), MAX_FALLBACK_CHARS);
        assert!(!exact_preview.ends_with('…'));

        let over = "y".repeat(MAX_FALLBACK_CHARS + 1);
        let (over_preview, over_truncated) = fallback_preview(&over);
        assert!(over_truncated);
        assert_eq!(over_preview.chars().count(), MAX_FALLBACK_CHARS + 1);
        assert!(over_preview.ends_with('…'));

        // Multi-byte source: truncation counts chars, not bytes.
        let wide = "é".repeat(100_000);
        let (wide_preview, wide_truncated) = fallback_preview(&wide);
        assert!(wide_truncated);
        assert_eq!(wide_preview.chars().count(), MAX_FALLBACK_CHARS + 1);

        // Byte-length fast path and char count agree on the boundary.
        assert!(!is_oversized(&"é".repeat(MAX_SOURCE_CHARS)));
        assert!(is_oversized(&"é".repeat(MAX_SOURCE_CHARS + 1)));
        assert!(is_oversized(&"x".repeat(100_000)));
    }

    /// A 100k-char source renders headlessly without panicking, shows a
    /// bounded snippet, and leaves the stored `data.content` untouched.
    #[test]
    fn oversized_source_renders_headlessly_without_panic() {
        let huge = "\\frac{a}{b}\n".repeat(10_000);
        assert!(huge.chars().count() > 100_000);
        assert_eq!(
            fallback_preview(&huge).0.chars().count(),
            MAX_FALLBACK_CHARS + 1
        );

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0))),
            ..Default::default()
        };
        let mut block = json!({
            "id": "math-huge",
            "type": "math",
            "data": { "content": huge.clone(), "display": true }
        });
        let before = block.clone();
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert!(!draw_math_block(ui, &mut block, Locale::En));
            });
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty(), "fallback must still paint something");
        assert_eq!(block, before, "oversized render must not touch data.content");
    }

    /// Shape cache eviction drops one entry at capacity; it never clears the
    /// whole map, and duplicate inserts keep the stored Arc.
    #[test]
    fn shape_cache_evicts_one_entry_instead_of_clearing() {
        let fake = || -> RenderedShapes {
            Arc::new(MathRaster {
                key: 0,
                image: Arc::new(ColorImage::new([1, 1], vec![Color32::TRANSPARENT])),
                size_px: [1, 1],
                ppp: 1.0,
                layout_px: Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0)),
                baseline_px: 1.0,
            })
        };
        let mut map: HashMap<u64, RenderedShapes> = HashMap::new();
        for key in 0..CACHE_CAPACITY as u64 {
            insert_shape(&mut map, key, fake());
        }
        assert_eq!(map.len(), CACHE_CAPACITY);

        let inserted = insert_shape(&mut map, CACHE_CAPACITY as u64, fake());
        assert_eq!(
            map.len(),
            CACHE_CAPACITY,
            "evicts exactly one entry, not the whole map"
        );
        assert!(map.contains_key(&(CACHE_CAPACITY as u64)));
        let survivors = (0..CACHE_CAPACITY as u64)
            .filter(|key| map.contains_key(key))
            .count();
        assert_eq!(survivors, CACHE_CAPACITY - 1, "all but one old entry survive");

        // Re-inserting an existing key returns the already-cached Arc.
        let again = insert_shape(&mut map, CACHE_CAPACITY as u64, fake());
        assert!(Arc::ptr_eq(&inserted, &again));
        assert_eq!(map.len(), CACHE_CAPACITY);
    }

    /// Inline helper typesets `x^2` at arbitrary fractional em sizes
    /// (12 / 15.5 / 17) and keeps them as distinct cache entries.
    #[test]
    fn inline_shapes_builds_shapes_at_arbitrary_font_sizes() {
        let mut widths = Vec::new();
        for size in [12.0_f32, 15.5, 17.0] {
            let rendered = inline_shapes("x^2", size, 1.0, ink())
                .unwrap_or_else(|| panic!("x^2 must typeset at {size} pt"));
            assert!(
                !rendered.image.pixels.is_empty(),
                "no raster pixels at {size} pt"
            );
            assert!(
                rendered.size_pt().x > 0.0 && rendered.size_pt().y > 0.0,
                "empty raster at {size} pt"
            );
            let again = inline_shapes("x^2", size, 1.0, ink()).expect("cached hit");
            assert!(
                Arc::ptr_eq(&rendered, &again),
                "identical inline inputs must hit the cache at {size} pt"
            );
            widths.push(rendered.size_pt().x);
        }
        // A larger em produces a wider formula.
        assert!(
            widths[0] < widths[2],
            "12 pt must be narrower than 17 pt: {widths:?}"
        );

        // Fractional sizes are distinct cache keys, not rounded together.
        let a = inline_shapes("x^2", 15.5, 1.0, ink()).unwrap();
        let b = inline_shapes("x^2", 16.0, 1.0, ink()).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
    }

    /// Invalid / empty / oversized input and bad em sizes return `None`
    /// (literal-text fallback in the caller) and never panic.
    #[test]
    fn inline_shapes_rejects_invalid_and_oversized_without_panicking() {
        assert!(inline_shapes("", 15.5, 1.0, ink()).is_none());
        assert!(inline_shapes("   ", 15.5, 1.0, ink()).is_none());
        assert!(inline_shapes("\\frac{", 15.5, 1.0, ink()).is_none());
        assert!(inline_shapes("\\begin{matrix}", 15.5, 1.0, ink()).is_none());
        let oversized = "x".repeat(MAX_SOURCE_CHARS + 1);
        assert!(inline_shapes(&oversized, 15.5, 1.0, ink()).is_none());
        assert!(inline_shapes("x^2", 0.0, 1.0, ink()).is_none());
        assert!(inline_shapes("x^2", -12.0, 1.0, ink()).is_none());
        assert!(inline_shapes("x^2", f32::NAN, 1.0, ink()).is_none());
        assert!(inline_shapes("x^2", f32::INFINITY, 1.0, ink()).is_none());

        // Out-of-range em sizes are clamped, never rejected with a panic.
        assert!(inline_shapes("x^2", 1000.0, 4.0, ink()).is_some());
        // ppp is clamped like the block path (0.01 and 0.5 share one entry).
        let clamped = inline_shapes("x^2", 15.5, 0.5, ink()).unwrap();
        let below = inline_shapes("x^2", 15.5, 0.01, ink()).unwrap();
        assert!(Arc::ptr_eq(&clamped, &below));
    }

    #[test]
    fn cache_key_em_tracks_size_ppp_and_rejects_collisions_with_block_key() {
        assert_eq!(
            cache_key_em("x", 15.5, 1.0, ink(), false),
            cache_key_em("x", 15.5, 1.0, ink(), false)
        );
        assert_ne!(
            cache_key_em("x", 15.5, 1.0, ink(), false),
            cache_key_em("x", 15.0, 1.0, ink(), false)
        );
        assert_ne!(
            cache_key_em("x", 15.5, 1.0, ink(), false),
            cache_key_em("x", 15.5, 2.0, ink(), false)
        );
        assert_ne!(
            cache_key_em("x", 15.5, 1.0, ink(), false),
            cache_key_em("y", 15.5, 1.0, ink(), false)
        );
        // Integer em sizes are clamped to [1, 96] before hashing.
        assert_eq!(
            cache_key_em("x", 0.0, 1.0, ink(), false),
            cache_key_em("x", 1.0, 1.0, ink(), false)
        );
        assert_eq!(
            cache_key_em("x", 1000.0, 1.0, ink(), false),
            cache_key_em("x", 96.0, 1.0, ink(), false)
        );
    }

    fn shape_has_textured_mesh(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Mesh(mesh) => mesh.texture_id != egui::TextureId::default(),
            egui::Shape::Vec(list) => list.iter().any(shape_has_textured_mesh),
            _ => false,
        }
    }

    fn has_textured_mesh(shapes: &[egui::epaint::ClippedShape]) -> bool {
        shapes
            .iter()
            .any(|clipped| shape_has_textured_mesh(&clipped.shape))
    }

    /// Supersampling: glyph edges land on fractional alpha, not only 0/255.
    #[test]
    fn raster_has_antialiased_edges_with_intermediate_alpha() {
        let raster = shapes_for("\\sqrt{x^2+y^2}", FONT_SIZE_PT, 1.0, ink(), true)
            .expect("valid formula must rasterize");
        let mut transparent = 0usize;
        let mut opaque = 0usize;
        let mut partial = 0usize;
        for pixel in &raster.image.pixels {
            match pixel.a() {
                0 => transparent += 1,
                255 => opaque += 1,
                _ => partial += 1,
            }
        }
        assert!(opaque > 0, "formula must paint solid ink pixels");
        assert!(transparent > 0, "raster must keep a transparent margin");
        assert!(
            partial > 20,
            "expected fractional-alpha edge pixels (real AA), got {partial} \
             (opaque={opaque}, transparent={transparent})"
        );
    }

    /// ppp 1.0/1.25/1.5/2.0 produce distinct cache entries whose device raster
    /// scales with ppp while the logical size stays constant.
    #[test]
    fn raster_ppp_variants_are_distinct_and_keep_logical_size() {
        let source = "\\frac{a}{b}";
        let mut logical = Vec::new();
        let mut keys = Vec::new();
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let raster = shapes_for(source, FONT_SIZE_PT, ppp, ink(), true).expect("typeset");
            assert_eq!(raster.ppp, ppp);
            assert_eq!(
                raster.key,
                cache_key(source, FONT_SIZE_PT, ppp, ink(), true)
            );
            assert_eq!(
                raster.size_px[0] * raster.size_px[1],
                raster.image.pixels.len(),
                "image pixels must match size_px at ppp {ppp}"
            );
            let again = shapes_for(source, FONT_SIZE_PT, ppp, ink(), true).unwrap();
            assert!(Arc::ptr_eq(&raster, &again), "cache hit at ppp {ppp}");
            keys.push(raster.key);
            logical.push(raster.size_pt());
        }
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 4, "each ppp must be its own cache entry");

        // Device raster grows with ppp, logical size is invariant (±1px round).
        let lo = shapes_for(source, FONT_SIZE_PT, 1.0, ink(), true).unwrap();
        let hi = shapes_for(source, FONT_SIZE_PT, 2.0, ink(), true).unwrap();
        assert!(
            hi.size_px[0] as f32 > lo.size_px[0] as f32 * 1.8,
            "2x raster must be ~twice as wide in device px: {:?} vs {:?}",
            lo.size_px,
            hi.size_px
        );
        for size in &logical {
            assert!(
                (size.x - logical[0].x).abs() < 2.0 && (size.y - logical[0].y).abs() < 2.0,
                "logical size must not depend on ppp: {logical:?}"
            );
        }
    }

    /// Raster stays compact around the formula and keeps layout/baseline sane.
    #[test]
    fn raster_bounds_stay_compact_around_the_formula() {
        let raster = shapes_for("x", FONT_SIZE_PT, 1.0, ink(), true).expect("typeset");
        let size = raster.size_pt();
        let em = FONT_SIZE_PT as f32;
        assert!(size.x < em * 3.0, "raster too wide: {size:?}");
        assert!(size.y < em * 2.5, "raster too tall: {size:?}");
        let image = Rect::from_min_size(
            Pos2::ZERO,
            vec2(raster.size_px[0] as f32, raster.size_px[1] as f32),
        );
        assert!(
            image.contains_rect(raster.layout_px),
            "layout {:?} must sit inside the raster {:?}",
            raster.layout_px,
            image
        );
        assert!(
            raster.baseline_px > 0.0 && raster.baseline_px < raster.size_px[1] as f32,
            "baseline {} must lie inside the raster",
            raster.baseline_px
        );
    }

    /// A formula too wide to fit a texture falls back to the error view
    /// instead of allocating an unbounded raster.
    #[test]
    fn excessive_raster_size_falls_back_to_error() {
        let wide = "x+".repeat(1200);
        assert!(wide.chars().count() < MAX_SOURCE_CHARS);
        match render_source(&wide, ink(), true, 2.0) {
            Rendered::Error(err) => {
                assert!(err.contains("too large"), "unexpected error: {err}")
            }
            Rendered::Shapes(_) => panic!("expected the oversized raster to be rejected"),
            Rendered::Empty => panic!("unexpected empty"),
        }
    }

    /// Headless block draw uploads the raster texture once and then reuses it.
    #[test]
    fn headless_block_draw_uploads_texture_once() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0));
        let mut block = json!({
            "id": "math-tex",
            "type": "math",
            "data": { "content": "\\int_0^1 x^2 \\, dx", "display": true }
        });
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = draw_math_block(ui, &mut block, Locale::En);
                });
            },
        );
        assert!(
            !out.textures_delta.set.is_empty(),
            "first draw must upload the raster texture"
        );
        assert!(
            has_textured_mesh(&out.shapes),
            "formula must be painted through the raster texture"
        );
        out.textures_delta.clear();

        let mut out2 = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = draw_math_block(ui, &mut block, Locale::En);
                });
            },
        );
        assert!(
            out2.textures_delta.set.is_empty(),
            "second frame must reuse the cached texture"
        );
        assert!(has_textured_mesh(&out2.shapes));
    }
}
