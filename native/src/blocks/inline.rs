//! Inline paragraph preview helpers (wave 8: math + links).
//!
//! Two layers:
//!
//! 1. [`scan`] — a pure scanner that splits a paragraph's source text into
//!    [`InlineSegment`]s (plain text / inline `$…$` math / `[[wiki]]` /
//!    `[label](url)`) with byte ranges. The source text is never rewritten:
//!    callers slice it with the returned ranges, so `data.text` stays the
//!    single source of truth.
//! 2. [`draw_preview`] — read-only paragraph rendering for non-focused rich
//!    paragraphs: prose is laid out through [`crate::links::layout_job`] and
//!    inline math is typeset in flow with `blocks::math` shapes, wrapped to
//!    the available width. Link clicks turn into navigation requests (wiki
//!    links stash `document-link-nav`, external links go through the OS via
//!    `open_url` only for `http`/`https`/`mailto`); clicking elsewhere asks
//!    the caller to enter edit mode.

use std::sync::Arc;

use egui::{pos2, vec2, CursorIcon, FontId, Painter, Pos2, Rect, Sense, Stroke, Ui};

use crate::links;
use crate::theme;

use super::math;

/// Max characters of LaTeX source between `$` delimiters. Longer `$…$` runs
/// stay literal text (the block-level parser uses the same 4096-char cap).
pub const MAX_INLINE_MATH_CHARS: usize = 4096;

/// Horizontal breathing room on each side of an inline formula, in logical
/// points, so scripts/accents never touch the neighbouring text glyphs.
const MATH_SIDE_PAD: f32 = 2.5;

/// What an [`InlineSegment`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineSegmentKind {
    Text,
    /// `$…$` inline math (display `$$…$$` is never matched).
    InlineMath,
    /// `[[target]]` wiki link.
    WikiLink,
    /// `[label](url)` markdown link.
    ExternalLink,
}

/// One piece of a paragraph: byte range of the whole construct plus inner
/// ranges (`inner_*` = LaTeX source / wiki target / link label, `url_*` = the
/// `url` part of `[label](url)`). Segments cover the text contiguously and in
/// document order, so `segments.iter().map(|s| &text[s.start..s.end]).collect::<String>() == text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSegment {
    pub kind: InlineSegmentKind,
    /// Byte range of the whole construct in the source text.
    pub start: usize,
    pub end: usize,
    /// Inner payload range (LaTeX source, wiki target, or link label).
    pub inner_start: usize,
    pub inner_end: usize,
    /// URL range for `ExternalLink`; empty for every other kind.
    pub url_start: usize,
    pub url_end: usize,
}

impl InlineSegment {
    /// LaTeX source / wiki target / link label, sliced from the source text.
    pub fn inner<'a>(&self, text: &'a str) -> &'a str {
        &text[self.inner_start..self.inner_end]
    }

    /// URL of an `ExternalLink`, sliced from the source text.
    pub fn url<'a>(&self, text: &'a str) -> &'a str {
        &text[self.url_start..self.url_end]
    }
}

fn push_text(out: &mut Vec<InlineSegment>, start: usize, end: usize) {
    if end <= start {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.kind == InlineSegmentKind::Text && last.end == start {
            last.end = end;
            return;
        }
    }
    out.push(InlineSegment {
        kind: InlineSegmentKind::Text,
        start,
        end,
        inner_start: start,
        inner_end: start,
        url_start: start,
        url_end: start,
    });
}

/// Split `text` into contiguous text / inline-math / link segments.
///
/// Rules for inline math `$…$`:
/// - the opening `$` must not be followed by whitespace and must not start a
///   `$$` run (`$$…$$` display math stays literal in a paragraph);
/// - the closing `$` must not be preceded by whitespace and must not be part
///   of a `$$` run;
/// - the content must be non-empty, single-line and ≤ [`MAX_INLINE_MATH_CHARS`];
/// - `\$` never opens or closes math (it stays literal), and `\$` inside math
///   is skipped when looking for the closer;
/// - backtick code spans are skipped verbatim (a `$` inside `` `…` `` is not
///   math);
/// - an unmatched `$` (e.g. plain currency `$5`) stays literal text.
pub fn scan(text: &str) -> Vec<InlineSegment> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out: Vec<InlineSegment> = Vec::new();
    let mut text_start = 0usize;
    let mut i = 0usize;

    while i < len {
        // 0. Markdown image ![alt](target): stays a plain text run here (the
        // paragraph inline layer renders/strips it; no link/math inside).
        if bytes[i] == b'!' && text[i..].starts_with("![") {
            if let Some(mid) = text[i + 2..].find("](") {
                let close_start = i + 2 + mid + 2;
                if let Some(close) = text[close_start..].find(')') {
                    let end = close_start + close + 1;
                    let alt = &text[i + 2..i + 2 + mid];
                    if !alt.contains('\n') && !text[close_start..end - 1].contains('\n') {
                        i = end;
                        continue;
                    }
                }
            }
        }

        // 1. Backtick code span: skip verbatim so `$` inside is not math.
        if bytes[i] == b'`' {
            if let Some(close) = text[i + 1..].find('`') {
                let raw = &text[i + 1..i + 1 + close];
                if !raw.is_empty() && !raw.contains('\n') {
                    i = i + 1 + close + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        // 2. Escaped dollar `\$`: literal text.
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'$' {
            i += 2;
            continue;
        }

        // 3. Wiki link: [[...]] — same rules as links::spans.
        if text[i..].starts_with("[[") {
            if let Some(close) = text[i + 2..].find("]]") {
                let inner_end = i + 2 + close;
                let end = inner_end + 2;
                let raw = &text[i + 2..inner_end];
                if !raw.contains('[') && !raw.contains(']') && !raw.trim().is_empty() {
                    push_text(&mut out, text_start, i);
                    out.push(InlineSegment {
                        kind: InlineSegmentKind::WikiLink,
                        start: i,
                        end,
                        inner_start: i + 2,
                        inner_end,
                        url_start: end,
                        url_end: end,
                    });
                    i = end;
                    text_start = end;
                    continue;
                }
            }
        }

        // 4. External link: [label](url) — same rules as links::inline_spans.
        if bytes[i] == b'[' {
            if let Some(close_bracket) = text[i + 1..].find(']') {
                let bracket_end = i + 1 + close_bracket;
                if bracket_end + 1 < len && bytes[bracket_end + 1] == b'(' {
                    if let Some(close_paren) = text[bracket_end + 2..].find(')') {
                        let end = bracket_end + 2 + close_paren + 1;
                        let label = &text[i + 1..bracket_end];
                        let url = &text[bracket_end + 2..end - 1];
                        if !label.is_empty() && !url.contains('\n') && !label.contains('\n') {
                            push_text(&mut out, text_start, i);
                            out.push(InlineSegment {
                                kind: InlineSegmentKind::ExternalLink,
                                start: i,
                                end,
                                inner_start: i + 1,
                                inner_end: bracket_end,
                                url_start: bracket_end + 2,
                                url_end: end - 1,
                            });
                            i = end;
                            text_start = end;
                            continue;
                        }
                    }
                }
            }
        }

        // 5. Inline math: $...$ or (LLM-style) \(...\)
        if bytes[i] == b'\\' && text[i..].starts_with("\\(") {
            if let Some(end) = match_paren_math(text, i) {
                push_text(&mut out, text_start, i);
                out.push(InlineSegment {
                    kind: InlineSegmentKind::InlineMath,
                    start: i,
                    end,
                    inner_start: i + 2,
                    inner_end: end - 2,
                    url_start: end,
                    url_end: end,
                });
                i = end;
                text_start = end;
                continue;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'$' {
            if let Some(end) = match_inline_math(text, i) {
                push_text(&mut out, text_start, i);
                out.push(InlineSegment {
                    kind: InlineSegmentKind::InlineMath,
                    start: i,
                    end,
                    inner_start: i + 1,
                    inner_end: end - 1,
                    url_start: end,
                    url_end: end,
                });
                i = end;
                text_start = end;
                continue;
            }
            i += 1;
            continue;
        }

        // Advance to the next UTF-8 char boundary.
        i += text[i..].chars().next().map_or(1, |c| c.len_utf8());
    }

    push_text(&mut out, text_start, len);
    out
}

/// If a valid `\(…\)` inline-math construct starts at byte `start`, return the
/// byte index just past its closing `\)`.
///
/// Same rules as `$…$`: single line, no whitespace right after `\(` or right
/// before `\)`, non-empty, at most [`MAX_INLINE_MATH_CHARS`] inner chars.
fn match_paren_math(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    debug_assert!(text[start..].starts_with("\\("));

    let content_start = start + 2;
    if content_start >= len {
        return None;
    }
    let first = text[content_start..].chars().next()?;
    if first.is_whitespace() {
        return None;
    }

    let mut j = content_start;
    let mut chars = 0usize;
    while j < len {
        let b = bytes[j];
        if b == b'\n' || b == b'\r' {
            return None;
        }
        if b == b'\\' && j + 1 < len && bytes[j + 1] == b')' {
            if j == content_start {
                return None;
            }
            let last = text[content_start..j].chars().next_back()?;
            if last.is_whitespace() {
                return None;
            }
            if chars == 0 || chars > MAX_INLINE_MATH_CHARS {
                return None;
            }
            return Some(j + 2);
        }
        let c = text[j..].chars().next()?;
        chars += 1;
        if chars > MAX_INLINE_MATH_CHARS {
            return None;
        }
        j += c.len_utf8();
    }
    None
}

/// If a valid `$…$` inline-math construct starts at byte `start`, return the
/// byte index just past its closing `$`.
fn match_inline_math(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    debug_assert_eq!(bytes.get(start), Some(&b'$'));

    // Need at least `$x$` and `$$` is display math (stays literal).
    if start + 1 >= len || bytes[start + 1] == b'$' {
        return None;
    }
    // Opening `$` must not be followed by whitespace (this also rejects an
    // immediate newline).
    let first = text[start + 1..].chars().next()?;
    if first.is_whitespace() {
        return None;
    }

    let mut j = start + 1;
    let mut chars = 0usize;
    while j < len {
        let b = bytes[j];
        if b == b'\\' {
            // Skip the escaped character (`\$` does not close the math).
            j += 1;
            if j < len {
                let c = text[j..].chars().next()?;
                if c == '\n' || c == '\r' {
                    return None;
                }
                chars += 1;
                if chars > MAX_INLINE_MATH_CHARS {
                    return None;
                }
                j += c.len_utf8();
            }
            continue;
        }
        if b == b'$' {
            // A `$$` run is never a closer.
            if j + 1 < len && bytes[j + 1] == b'$' {
                return None;
            }
            if j == start + 1 {
                return None;
            }
            let last = text[start + 1..j].chars().next_back()?;
            if last.is_whitespace() {
                return None;
            }
            if chars == 0 || chars > MAX_INLINE_MATH_CHARS {
                return None;
            }
            return Some(j + 1);
        }
        if b == b'\n' || b == b'\r' {
            return None;
        }
        let c = text[j..].chars().next()?;
        chars += 1;
        if chars > MAX_INLINE_MATH_CHARS {
            return None;
        }
        j += c.len_utf8();
    }
    None
}

/// True when the paragraph has anything the read-only preview can render:
/// inline math, a wiki link or an external markdown link. Plain prose (and
/// prose with only bold/italic/code) keeps the regular `TextEdit` path.
pub fn has_rich_content(text: &str) -> bool {
    scan(text)
        .iter()
        .any(|segment| segment.kind != InlineSegmentKind::Text)
}

/// Scheme guard for external markdown links. Only `http://`, `https://` and
/// `mailto:` may be handed to the OS; `javascript:`, `file:`, `data:` and
/// anything else are rejected. No network access happens in-app.
pub fn safe_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

// ── Preview rendering ───────────────────────────────────────────────────────

/// What happened to a preview paragraph this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewAction {
    /// Nothing clicked.
    None,
    /// A click on non-link content: the caller should enter edit mode.
    Clicked,
    /// A link was activated; navigation was already requested.
    LinkActivated,
}

struct PlacedText {
    galley: Arc<egui::Galley>,
    pos: Pos2,
    /// Optional clip rectangle in preview-local coordinates, used to paint a
    /// single row of a multi-row galley.
    clip: Option<Rect>,
}

struct PlacedMath {
    shapes: math::RenderedShapes,
    /// Logical (points) rect of the raster image in preview-local coordinates.
    rect: Rect,
}

struct LinkHit {
    /// Clickable rectangle in preview-local coordinates.
    rect: Rect,
    kind: InlineSegmentKind,
    /// Wiki target or external URL.
    payload: String,
}

struct Flow {
    texts: Vec<PlacedText>,
    maths: Vec<PlacedMath>,
    hits: Vec<LinkHit>,
    x: f32,
    y: f32,
    line_h: f32,
    base_line_h: f32,
    /// Distance from the line top to the text baseline (from a probe glyph).
    base_ascent: f32,
    /// Text descent below the baseline for a plain prose line.
    base_descent: f32,
    /// Baseline y of the current line in preview-local coordinates.
    baseline: f32,
    avail: f32,
    size: f32,
    wrap: bool,
    max_w: f32,
}

impl Flow {
    fn new(avail: f32, size: f32, base_line_h: f32, base_ascent: f32, wrap: bool) -> Self {
        let base_ascent = base_ascent.clamp(1.0, base_line_h);
        Self {
            texts: Vec::new(),
            maths: Vec::new(),
            hits: Vec::new(),
            x: 0.0,
            y: 0.0,
            line_h: base_line_h,
            base_line_h,
            base_ascent,
            base_descent: (base_line_h - base_ascent).max(0.0),
            baseline: base_ascent,
            avail,
            size,
            wrap,
            max_w: 0.0,
        }
    }

    fn break_line(&mut self) {
        self.y += self.line_h;
        self.x = 0.0;
        self.line_h = self.base_line_h;
        self.baseline = self.y + self.base_ascent;
    }

    /// Place a text piece formatted through `links::layout_job`. Link chunks
    /// are kept whole so their hit rectangle covers the full laid-out link.
    fn place_text(
        &mut self,
        painter: &Painter,
        chunk: &str,
        link: Option<(InlineSegmentKind, String)>,
    ) {
        if chunk.is_empty() {
            return;
        }

        if let Some((kind, payload)) = link {
            if !self.wrap {
                let galley = painter.layout_job(links::layout_job(chunk, self.size, f32::INFINITY));
                self.push_text_block(galley, None);
                return;
            }
            // Measure unwrapped first: a link that fits moves to the next line
            // as a whole instead of breaking at an awkward point.
            let probe = painter.layout_job(links::layout_job(chunk, self.size, f32::INFINITY));
            let probe_w = probe.rect.width();
            if self.x > 0.0 && self.x + probe_w > self.avail + 0.5 && probe_w <= self.avail {
                self.break_line();
            }
            let width = (self.avail - self.x).max(1.0);
            let galley = if probe_w <= width {
                probe
            } else {
                painter.layout_job(links::layout_job(chunk, self.size, width))
            };
            let rect = Rect::from_min_size(pos2(self.x, self.y), galley.rect.size());
            self.hits.push(LinkHit { rect, kind, payload });
            self.push_text_block(galley, None);
            return;
        }

        let mut remaining = chunk;
        while !remaining.is_empty() {
            let width = if self.wrap {
                (self.avail - self.x).max(1.0)
            } else {
                f32::INFINITY
            };
            // No room for a single glyph on this line: wrap first.
            if self.wrap && self.x > 0.0 && width < self.size {
                self.break_line();
                continue;
            }
            let galley = painter.layout_job(links::layout_job(remaining, self.size, width));
            if galley.rows.is_empty() {
                break;
            }
            let rows = galley.rows.len();
            let total_chars: usize = galley.rows.iter().map(row_char_count).sum();
            let whole = rows == 1 || total_chars != remaining.chars().count();
            let split_ok = if whole {
                false
            } else {
                let split = row_split_byte(remaining, &galley.rows[0]);
                let crosses = split > 0
                    && split < remaining.len()
                    && has_format_markers(remaining)
                    && links::inline_spans(remaining)
                        .iter()
                        .any(|span| span.start < split && split < span.end);
                !crosses && split > 0 && split < remaining.len()
            };

            if !split_ok {
                // Whole galley: either it fits one row, or the row/char
                // mapping is not trustworthy, or a formatting span crosses the
                // wrap point. Paint it in one go.
                self.push_text_block(galley, None);
                break;
            }

            // Paint only the first row here; re-layout the remainder at the
            // left margin next iteration.
            let split = row_split_byte(remaining, &galley.rows[0]);
            let row0 = &galley.rows[0];
            let pos = pos2(self.x, self.y);
            let clip = Rect::from_min_size(
                pos2(0.0, self.y + row0.pos.y),
                vec2(self.avail.max(self.x + row0.size.x) + 4.0, row0.size.y),
            );
            let row_w = row0.size.x;
            let row_h = row0.size.y;
            self.texts.push(PlacedText {
                galley,
                pos,
                clip: Some(clip),
            });
            self.x += row_w;
            if row_h > self.line_h {
                self.line_h = row_h;
            }
            self.max_w = self.max_w.max(self.x);
            self.break_line();
            remaining = &remaining[split..];
        }
    }

    /// Append a galley painted as-is and update the flow cursor from its rows.
    fn push_text_block(&mut self, galley: Arc<egui::Galley>, clip: Option<Rect>) {
        let rows = galley.rows.len();
        if rows == 0 {
            return;
        }
        let pos = pos2(self.x, self.y);
        let h = galley.rect.height();
        let last_w = galley.rows.last().map(|r| r.size.x).unwrap_or(0.0);
        let last_h = galley
            .rows
            .last()
            .map(|r| r.size.y)
            .unwrap_or(self.base_line_h);
        self.texts.push(PlacedText { galley, pos, clip });
        if rows == 1 {
            self.x += last_w;
            if last_h > self.line_h {
                self.line_h = last_h;
            }
        } else {
            // Later rows sit at the same x (galley rows are relative to pos).
            self.y += h;
            self.x += last_w;
            self.line_h = last_h;
        }
        self.max_w = self.max_w.max(self.x);
    }

    /// Place an inline-math raster in the flow, aligned on the text baseline.
    /// Small side margins keep adjacent glyphs from touching the ink; the
    /// raster itself already carries a 1px AA margin around the formula.
    fn place_math(&mut self, rendered: math::RenderedShapes) {
        let raster = rendered.as_ref();
        let size = raster.size_pt();
        let w = size.x + MATH_SIDE_PAD * 2.0;
        let h = size.y;
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return;
        }
        if self.wrap && self.x > 0.0 && self.x + w > self.avail + 0.5 {
            self.break_line();
        }
        let ascent = raster.baseline_pt();
        let descent = (h - ascent).max(0.0);
        // First item on the line and taller above the baseline than prose:
        // push the whole line down so accents/numerators are not clipped.
        if self.x == 0.0 {
            let need = (ascent + 0.5 - self.base_ascent).max(0.0);
            if need > 0.0 {
                self.y += need;
                self.baseline += need;
                let text_bottom = self.baseline + self.base_descent;
                self.line_h = (text_bottom - self.y).max(self.line_h - need);
            }
        }
        let top = self.baseline - ascent;
        let rect = Rect::from_min_size(pos2(self.x + MATH_SIDE_PAD, top), size);
        self.maths.push(PlacedMath {
            shapes: rendered,
            rect,
        });
        self.x += w;
        let bottom = self.baseline + descent + 1.0;
        let line_bottom = (self.y + self.line_h).max(bottom);
        self.line_h = line_bottom - self.y;
        self.max_w = self.max_w.max(self.x);
    }
}

fn row_char_count(row: &egui::epaint::text::PlacedRow) -> usize {
    let mut count = row.glyphs.iter().filter(|g| g.chr != '\n').count();
    if row.ends_with_newline {
        count += 1;
    }
    count
}

/// Byte offset in `chunk` where the row after `row` starts (0 when the row has
/// no glyphs, `chunk.len()` when it covers everything).
fn row_split_byte(chunk: &str, row: &egui::epaint::text::PlacedRow) -> usize {
    let chars = row_char_count(row);
    if chars == 0 {
        return 0;
    }
    chunk
        .char_indices()
        .nth(chars)
        .map(|(byte, _)| byte)
        .unwrap_or(chunk.len())
}

fn has_format_markers(text: &str) -> bool {
    text.bytes()
        .any(|b| matches!(b, b'*' | b'_' | b'`' | b'['))
}

/// Lay out and paint a read-only paragraph preview: prose through
/// `links::layout_job`, inline math as typeset shapes in the text flow, links
/// hoverable/clickable. Returns what the pointer did this frame.
pub fn draw_preview(ui: &mut Ui, text: &str, size: f32, wrap_body: bool) -> PreviewAction {
    let avail = if wrap_body {
        ui.available_width().max(1.0)
    } else {
        f32::INFINITY
    };
    let ppp = ui.ctx().pixels_per_point().clamp(0.5, 4.0);
    let font_id = FontId::new(size, egui::FontFamily::Proportional);
    let base_line_h = ui.fonts_mut(|fonts| fonts.row_height(&font_id)).max(size);
    let painter = ui.painter().clone();
    let segments = scan(text);

    // Text baseline offset from the top of a line, measured from a probe
    // glyph (`Glyph::pos.y` is the baseline relative to its row). Inline math
    // is aligned to this baseline so `x^2` and `\frac` sit on the text line.
    let probe = painter.layout_no_wrap("x".to_string(), font_id.clone(), theme::ink());
    let base_ascent = probe
        .rows
        .first()
        .and_then(|row| row.glyphs.first().map(|g| row.pos.y + g.pos.y))
        .filter(|a| a.is_finite() && *a > 0.0)
        .unwrap_or(base_line_h * 0.75);

    let mut flow = Flow::new(avail, size, base_line_h, base_ascent, wrap_body);

    for seg in &segments {
        match seg.kind {
            InlineSegmentKind::Text => {
                flow.place_text(&painter, &text[seg.start..seg.end], None);
            }
            InlineSegmentKind::WikiLink => {
                let target = text[seg.inner_start..seg.inner_end].trim().to_string();
                flow.place_text(
                    &painter,
                    &text[seg.start..seg.end],
                    Some((InlineSegmentKind::WikiLink, target)),
                );
            }
            InlineSegmentKind::ExternalLink => {
                let url = text[seg.url_start..seg.url_end].trim().to_string();
                if safe_external_url(&url) {
                    flow.place_text(
                        &painter,
                        &text[seg.start..seg.end],
                        Some((InlineSegmentKind::ExternalLink, url)),
                    );
                } else {
                    // Rejected scheme: laid out as inert text, not clickable.
                    flow.place_text(&painter, &text[seg.start..seg.end], None);
                }
            }
            InlineSegmentKind::InlineMath => {
                let source = &text[seg.inner_start..seg.inner_end];
                match math::inline_shapes(source, size, ppp, theme::ink()) {
                    Some(rendered) => {
                        let before_x = flow.x;
                        let before_y = flow.y;
                        flow.place_math(rendered);
                        if flow.x == before_x && flow.y == before_y {
                            // Degenerate geometry: keep the literal source.
                            flow.place_text(&painter, &text[seg.start..seg.end], None);
                        }
                    }
                    // Invalid LaTeX / oversize / parser error → literal text.
                    None => flow.place_text(&painter, &text[seg.start..seg.end], None),
                }
            }
        }
    }

    let total_h = (flow.y + flow.line_h).max(base_line_h);
    let width = if wrap_body {
        avail
    } else {
        flow.max_w.max(1.0)
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, total_h), Sense::click());
    let offset = rect.min.to_vec2();
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let hovered = pointer.and_then(|p| {
        flow.hits
            .iter()
            .position(|hit| hit.rect.translate(offset).contains(p))
    });

    if let Some(hi) = hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        let r = flow.hits[hi].rect.translate(offset);
        painter.rect_filled(
            r.expand2(vec2(1.0, 1.0)),
            2.0,
            theme::fade(theme::accent(), 0.12),
        );
    }

    for item in &flow.texts {
        let pos = item.pos + offset;
        match item.clip {
            Some(clip) => {
                let clip_screen = clip.translate(offset).intersect(ui.clip_rect());
                ui.painter()
                    .with_clip_rect(clip_screen)
                    .galley(pos, Arc::clone(&item.galley), theme::ink());
            }
            None => painter.galley(pos, Arc::clone(&item.galley), theme::ink()),
        }
    }

    for item in &flow.maths {
        let rect = item.rect.translate(offset);
        let clipped = ui.painter().with_clip_rect(ui.clip_rect());
        math::paint_raster(ui.ctx(), &clipped, item.shapes.as_ref(), rect);
    }

    if let Some(hi) = hovered {
        let r = flow.hits[hi].rect.translate(offset);
        painter.line_segment(
            [
                pos2(r.left(), r.bottom() + 1.0),
                pos2(r.right(), r.bottom() + 1.0),
            ],
            Stroke::new(1.5, theme::accent()),
        );
    }

    if response.clicked() {
        let click = response.interact_pointer_pos().or(pointer);
        if let Some(hi) = click.and_then(|p| {
            flow.hits
                .iter()
                .position(|hit| hit.rect.translate(offset).contains(p))
        }) {
            let hit = &flow.hits[hi];
            match hit.kind {
                InlineSegmentKind::WikiLink => {
                    ui.data_mut(|d| {
                        d.insert_temp(egui::Id::new("document-link-nav"), hit.payload.clone())
                    });
                    return PreviewAction::LinkActivated;
                }
                InlineSegmentKind::ExternalLink if safe_external_url(&hit.payload) => {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(hit.payload.clone()));
                    return PreviewAction::LinkActivated;
                }
                _ => {}
            }
        }
        return PreviewAction::Clicked;
    }

    PreviewAction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<InlineSegmentKind> {
        scan(text).iter().map(|s| s.kind).collect()
    }

    #[test]
    fn plain_text_is_a_single_text_segment() {
        let text = "just plain prose, no markers";
        let segs = scan(text);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].kind, InlineSegmentKind::Text);
        assert_eq!((segs[0].start, segs[0].end), (0, text.len()));
        assert!(!has_rich_content(text));
    }

    #[test]
    fn scan_is_contiguous_and_lossless() {
        let text = "a $x^2$ b [[Page]] c [site](https://e.test) d";
        let segs = scan(text);
        let mut cursor = 0;
        for seg in &segs {
            assert_eq!(seg.start, cursor, "segments must be contiguous");
            cursor = seg.end;
        }
        assert_eq!(cursor, text.len());
        let joined: String = segs.iter().map(|s| &text[s.start..s.end]).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn valid_inline_math_has_inner_source_range() {
        let text = "area $x^2 + 1$ ok";
        let segs = scan(text);
        assert_eq!(
            kinds(text),
            vec![
                InlineSegmentKind::Text,
                InlineSegmentKind::InlineMath,
                InlineSegmentKind::Text
            ]
        );
        let math = &segs[1];
        assert_eq!(&text[math.start..math.end], "$x^2 + 1$");
        assert_eq!(math.inner(text), "x^2 + 1");
        assert!(has_rich_content(text));
    }

    #[test]
    fn escaped_dollar_is_literal() {
        let text = r"costs \$5 and $x$";
        let segs = scan(text);
        assert_eq!(
            kinds(text),
            vec![InlineSegmentKind::Text, InlineSegmentKind::InlineMath]
        );
        assert_eq!(segs[0].start, 0);
        assert!(text[segs[0].start..segs[0].end].contains(r"\$5"));
        assert_eq!(segs[1].inner(text), "x");

        // Escape-only text has no math at all.
        assert!(!has_rich_content(r"\$x\$"));
    }

    #[test]
    fn escaped_dollar_inside_math_does_not_close() {
        let text = r"$\$5$";
        let segs = scan(text);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].kind, InlineSegmentKind::InlineMath);
        assert_eq!(segs[0].inner(text), r"\$5");
    }

    #[test]
    fn display_math_stays_literal() {
        assert!(!has_rich_content("$$x^2$$"));
        assert!(!has_rich_content("a $$x$$ b"));
        assert_eq!(kinds("$$x^2$$"), vec![InlineSegmentKind::Text]);
    }

    #[test]
    fn unmatched_and_currency_dollars_stay_literal() {
        for text in ["price $5", "price $5 and more", "$x", "$", "a $ b $"] {
            assert!(
                !has_rich_content(text),
                "{text:?} must not produce inline math"
            );
        }
        // Closing `$` preceded by whitespace is not accepted.
        assert!(!has_rich_content("$x $"));
        assert!(!has_rich_content("$ x$"));
    }

    #[test]
    fn newline_in_math_is_rejected() {
        assert!(!has_rich_content("$x\ny$"));
        assert!(!has_rich_content("$x\r\ny$"));
        assert!(!has_rich_content("$x\n$"));
    }

    #[test]
    fn backtick_code_span_is_skipped() {
        let text = "use `$x$` or $y$";
        let segs = scan(text);
        assert_eq!(
            kinds(text),
            vec![InlineSegmentKind::Text, InlineSegmentKind::InlineMath]
        );
        assert!(text[segs[0].start..segs[0].end].contains("`$x$`"));
        assert_eq!(segs[1].inner(text), "y");
        assert!(!has_rich_content("`$x$` only"));
    }

    #[test]
    fn math_length_limit_is_enforced() {
        let max = "a".repeat(MAX_INLINE_MATH_CHARS);
        let ok = format!("${max}$");
        assert_eq!(kinds(&ok), vec![InlineSegmentKind::InlineMath]);
        assert_eq!(
            scan(&ok)[0].inner(&ok).chars().count(),
            MAX_INLINE_MATH_CHARS
        );

        let over = "a".repeat(MAX_INLINE_MATH_CHARS + 1);
        let too_long = format!("${over}$");
        assert!(!has_rich_content(&too_long));
        assert_eq!(kinds(&too_long), vec![InlineSegmentKind::Text]);
    }

    #[test]
    fn wiki_and_external_links_are_scanned() {
        let text = "see [[Alpha]] and [site](https://example.test/x)";
        let segs = scan(text);
        let wiki = segs
            .iter()
            .find(|s| s.kind == InlineSegmentKind::WikiLink)
            .expect("wiki link");
        assert_eq!(wiki.inner(text), "Alpha");
        assert_eq!(&text[wiki.start..wiki.end], "[[Alpha]]");
        let ext = segs
            .iter()
            .find(|s| s.kind == InlineSegmentKind::ExternalLink)
            .expect("external link");
        assert_eq!(ext.inner(text), "site");
        assert_eq!(ext.url(text), "https://example.test/x");
    }

    #[test]
    fn url_scheme_guard_allows_only_safe_schemes() {
        assert!(safe_external_url("https://example.test/x"));
        assert!(safe_external_url("http://example.test"));
        assert!(safe_external_url("HTTPS://EXAMPLE.TEST"));
        assert!(safe_external_url("mailto:user@example.test"));
        assert!(safe_external_url("  https://example.test  "));
        assert!(!safe_external_url("javascript:alert(1)"));
        assert!(!safe_external_url("JavaScript:alert(1)"));
        assert!(!safe_external_url("file:///C:/Windows/System32/cmd.exe"));
        assert!(!safe_external_url("FILE:///etc/passwd"));
        assert!(!safe_external_url("data:text/html,<script>"));
        assert!(!safe_external_url("vbscript:msgbox"));
        assert!(!safe_external_url("example.test"));
        assert!(!safe_external_url(""));
        assert!(!safe_external_url("https://example.test/\nfoo"));
    }

    fn preview_raw(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0))),
            events,
            ..Default::default()
        }
    }

    #[test]
    fn preview_with_inline_math_paints_without_panic() {
        let ctx = egui::Context::default();
        let text = "Euler: $e^{i\\pi}+1=0$ and broken $\\frac{$ stays literal.";
        let before = text.to_string();
        let mut action = PreviewAction::Clicked;
        let mut out = ctx.run_ui(preview_raw(Vec::new()), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                action = draw_preview(ui, text, 15.5, true);
            });
        });
        out.textures_delta.clear();
        assert_eq!(action, PreviewAction::None);
        assert!(!out.shapes.is_empty(), "preview must paint text + math");
        assert_eq!(text, before, "preview never mutates the source text");
    }

    #[test]
    fn preview_plain_and_invalid_math_do_not_panic() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(preview_raw(Vec::new()), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert_eq!(draw_preview(ui, "$x $", 15.5, true), PreviewAction::None);
                assert_eq!(draw_preview(ui, "$5", 15.5, true), PreviewAction::None);
            });
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }

    #[test]
    fn paren_delimited_inline_math_is_scanned() {
        let text = "area \\(x^2 + 1\\) ok";
        let segs = scan(text);
        assert_eq!(
            kinds(text),
            vec![
                InlineSegmentKind::Text,
                InlineSegmentKind::InlineMath,
                InlineSegmentKind::Text
            ]
        );
        let math = &segs[1];
        assert_eq!(&text[math.start..math.end], "\\(x^2 + 1\\)");
        assert_eq!(math.inner(text), "x^2 + 1");
        assert!(has_rich_content(text));
        let joined: String = segs.iter().map(|s| &text[s.start..s.end]).collect();
        assert_eq!(joined, text, "segments must stay contiguous and lossless");
    }

    #[test]
    fn paren_delimited_math_respects_rules() {
        // Whitespace right after the opener / before the closer is rejected.
        for text in ["\\( x\\)", "\\(x \\)", "\\( x \\)"] {
            assert!(!has_rich_content(text), "{text:?} must stay literal");
        }
        // Empty, unterminated and multi-line constructs stay literal.
        for text in ["\\(\\)", "\\(x", "\\(x\ny\\)", "\\(x\r\ny\\)"] {
            assert!(!has_rich_content(text), "{text:?} must stay literal");
        }
        // Commands inside are content, not a closer.
        let text = "\\(\\frac{a}{b}\\)";
        let segs = scan(text);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].kind, InlineSegmentKind::InlineMath);
        assert_eq!(segs[0].inner(text), "\\frac{a}{b}");

        // Length cap applies to the inner source.
        let ok = format!("\\({}\\)", "a".repeat(MAX_INLINE_MATH_CHARS));
        assert_eq!(kinds(&ok), vec![InlineSegmentKind::InlineMath]);
        let over = format!("\\({}\\)", "a".repeat(MAX_INLINE_MATH_CHARS + 1));
        assert!(!has_rich_content(&over));

        // Backtick code spans still win over \(...\)
        assert!(!has_rich_content("use `\\(x\\)` here"));
    }

    #[test]
    fn preview_with_paren_math_paints_without_panic() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(preview_raw(Vec::new()), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert_eq!(
                    draw_preview(ui, "inline \\(\\frac{a}{b}\\) text", 15.5, true),
                    PreviewAction::None
                );
            });
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}
