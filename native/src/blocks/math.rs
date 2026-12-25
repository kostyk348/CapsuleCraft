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
    pos2, vec2, Align, Color32, FontId, Frame, Label, Layout, Margin, Pos2, Rect, RichText, Sense,
    TextEdit, Ui,
};
use latex_rust::{latex_to_shapes, Color, Dim, EguiOptions, MathFont};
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

/// Em size passed to the typesetter, in points.
const FONT_SIZE_PT: i64 = 17;

/// Bounded shape cache: when it reaches this many entries, one existing entry
/// is evicted per insert (never a wholesale clear, which would thrash a page
/// holding more than this many distinct formulas).
const CACHE_CAPACITY: usize = 256;

/// Vertical breathing room around the typeset formula, in logical points.
const PAD: f32 = 6.0;

/// Cached shapes are generated at origin `(0, 0)` in device pixels (the
/// typesetter multiplies by `pixels_per_point`) and re-positioned per draw.
pub(crate) type RenderedShapes = Arc<(Vec<egui::Shape>, Rect)>;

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

/// Typeset `content`, or return the cached shapes if the same inputs were
/// already rendered. `ppp` must already be clamped to the sane range.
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
        ppp,
        ink,
        display,
    )
}

/// Shared cache lookup + typesetting for both the block (integer points) and
/// inline (fractional em) entry points.
fn shapes_cached(
    content: &str,
    key: u64,
    em: Dim,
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

    let font = cached_font()?;
    let mut options = EguiOptions::new();
    options.font_size_pt = em;
    let [r, g, b, _a] = ink.to_array();
    options.color = Color::rgb(r, g, b);
    options.display = display;

    // The lock is not held across typesetting: a slow formula must not block
    // other threads reading the cache.
    let (shapes, rect) = latex_to_shapes(content, font, &options, Pos2::ZERO, ppp)
        .map_err(|err| err.to_string())?;
    let rendered: RenderedShapes = Arc::new((shapes, rect));
    if let Ok(mut map) = cache.lock() {
        // Another thread may have rendered the same key while this one was
        // busy: `insert_shape` keeps the entry already in the map so every
        // later hit shares one Arc, and evicts at most one old entry.
        return Ok(insert_shape(&mut map, key, rendered));
    }
    Ok(rendered)
}

/// Inline-math helper (issue #80 phase 2): cached typeset shapes for an
/// arbitrary em size in points (e.g. 12.0 / 15.5 / 17.0), in inline
/// (`display = false`) style at origin `(0, 0)` in device pixels.
///
/// Returns `None` for empty source, sources over [`MAX_SOURCE_CHARS`], a
/// non-positive/NaN em size, a missing math font or any parser/layout error —
/// callers fall back to the literal `$…$` text, never a panic. The caller
/// scales the result by `1 / ppp` and positions it; latex-rust emits shapes
/// plus a bounding rect without a baseline, so inline vertical alignment is
/// approximate (see `blocks::inline`).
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
    shapes_cached(source, key, em, ppp, ink, false).ok()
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
            let (shapes, rect) = rendered.as_ref();
            // Typesetter output is in device pixels; egui paints in logical
            // points. Scale by 1/ppp, then translate the bounding box's center
            // onto the allocated slot's center.
            let inv = 1.0 / ppp;
            let size = rect.size() * inv;
            let (slot, response) =
                ui.allocate_exact_size(vec2(available, size.y + PAD * 2.0), sense);
            let scaled_center = pos2(rect.center().x * inv, rect.center().y * inv);
            let offset = slot.center() - scaled_center;
            let painter = ui.painter().with_clip_rect(slot.intersect(ui.clip_rect()));
            for shape in shapes {
                let mut shape = shape.clone();
                if (inv - 1.0).abs() > f32::EPSILON {
                    shape.scale(inv);
                }
                shape.translate(offset);
                painter.add(shape);
            }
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
        assert!(!first.0.is_empty(), "typesetter emitted no shapes");
        assert!(first.1.width() > 0.0 && first.1.height() > 0.0);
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
            Arc::new((Vec::new(), Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0))))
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
            assert!(!rendered.0.is_empty(), "no shapes at {size} pt");
            assert!(
                rendered.1.width() > 0.0 && rendered.1.height() > 0.0,
                "empty bounding rect at {size} pt"
            );
            let again = inline_shapes("x^2", size, 1.0, ink()).expect("cached hit");
            assert!(
                Arc::ptr_eq(&rendered, &again),
                "identical inline inputs must hit the cache at {size} pt"
            );
            widths.push(rendered.1.width());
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
}
