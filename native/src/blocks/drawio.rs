//! draw.io diagram block (issue #77) — `type: "drawio"`,
//! `data: {content, zoom, caption, source_name}`.
//!
//! `content` holds the mxGraphModel XML inline (greppable/diffable in the
//! .eml). Parsed with `roxmltree` into a small pure model and painted with
//! `egui::Painter`; unsupported constructs fall back to an editable raw XML
//! box with a copy/save/browser hint.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Read as _;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin,
    Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use serde_json::{json, Value};

use crate::i18n::{t, Key, Locale};
use crate::icons::{self, Icon};
use crate::theme;
use crate::{hud, icon_button, text_button};

/// Hard cap for files handed to the decoder (16 MiB).
const MAX_DRAWIO_BYTES: usize = 16 * 1024 * 1024;
/// Above this size the block shows the raw XML editor instead of painting,
/// so a pathological file cannot stall the frame.
const MAX_RENDER_BYTES: usize = 512 * 1024;
/// How many characters of an oversized XML the read-only preview shows.
const XML_PREVIEW_CHARS: usize = 4000;

// ── Model ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VShape {
    Rect,
    Ellipse,
    Rhombus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
pub struct Vtx {
    pub rect: Rect,
    pub label: String,
    pub fill: Option<Color32>,
    pub stroke: Option<Color32>,
    pub stroke_w: f32,
    pub dashed: bool,
    pub rounded: bool,
    pub shape: VShape,
    pub font_size: f32,
    pub font_color: Option<Color32>,
    pub align: LabelAlign,
    pub wrap: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Vertex(usize),
    Point(Pos2),
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub src: Anchor,
    pub dst: Anchor,
    pub points: Vec<Pos2>,
    pub label: String,
    pub stroke: Option<Color32>,
    pub stroke_w: f32,
    pub dashed: bool,
    pub arrow_end: bool,
    pub arrow_start: bool,
    pub orthogonal: bool,
}

#[derive(Clone, Debug)]
pub struct Diagram {
    pub vertices: Vec<Vtx>,
    pub edges: Vec<Edge>,
    pub bounds: Rect,
}

// ── Decoding a .drawio file ─────────────────────────────────────────────

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decode `%XX` escapes (drawio applies `encodeURIComponent` to the XML
/// before deflating it). Invalid escapes are left untouched.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64_decode_any(input: &str) -> Option<Vec<u8>> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    STANDARD
        .decode(input)
        .or_else(|_| STANDARD_NO_PAD.decode(input))
        .or_else(|_| URL_SAFE.decode(input))
        .or_else(|_| URL_SAFE_NO_PAD.decode(input))
        .ok()
}

fn inflate_raw(data: &[u8]) -> Option<Vec<u8>> {
    let decoder = flate2::read::DeflateDecoder::new(data);
    let mut limited = decoder.take((MAX_DRAWIO_BYTES as u64).saturating_mul(2));
    let mut out = Vec::new();
    limited.read_to_end(&mut out).ok()?;
    if out.len() > MAX_DRAWIO_BYTES * 2 {
        return None;
    }
    Some(out)
}

fn looks_like_mxgraph(text: &str) -> bool {
    text.contains("<mxGraphModel") || text.contains("<mxfile")
}

fn try_base64_inflate(input: &str) -> Option<String> {
    let raw = base64_decode_any(input)?;
    let inflated = inflate_raw(&raw)?;
    String::from_utf8(inflated).ok()
}

fn try_base64_plain(input: &str) -> Option<String> {
    let raw = base64_decode_any(input)?;
    String::from_utf8(raw).ok()
}

/// Decode the payload inside `<diagram>`: drawio writes
/// `base64(raw-deflate(percent-encoded XML))`. We try that order first and
/// keep a couple of fallbacks for older/plain payloads.
fn decode_compressed_payload(payload: &str) -> Option<String> {
    let cleaned: String = payload.chars().filter(|ch| !ch.is_whitespace()).collect();
    if cleaned.is_empty() {
        return None;
    }

    // Spec order: base64 → inflate (raw deflate) → percent-decode.
    if let Some(inflated) = try_base64_inflate(&cleaned) {
        let decoded = percent_decode(&inflated);
        if looks_like_mxgraph(&decoded) {
            return Some(decoded);
        }
        if looks_like_mxgraph(&inflated) {
            return Some(inflated);
        }
    }

    // Some payloads are base64 of the plain (still percent-encoded) XML.
    if let Some(plain) = try_base64_plain(&cleaned) {
        let decoded = percent_decode(&plain);
        if looks_like_mxgraph(&decoded) {
            return Some(decoded);
        }
        if looks_like_mxgraph(&plain) {
            return Some(plain);
        }
    }

    // Fallback order: percent-decode the payload before base64.
    let percent_first = percent_decode(&cleaned);
    if percent_first != cleaned {
        let compact: String = percent_first
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        if let Some(inflated) = try_base64_inflate(&compact) {
            let decoded = percent_decode(&inflated);
            if looks_like_mxgraph(&decoded) {
                return Some(decoded);
            }
            if looks_like_mxgraph(&inflated) {
                return Some(inflated);
            }
        }
        if let Some(plain) = try_base64_plain(&compact) {
            let decoded = percent_decode(&plain);
            if looks_like_mxgraph(&decoded) {
                return Some(decoded);
            }
            if looks_like_mxgraph(&plain) {
                return Some(plain);
            }
        }
    }

    None
}

/// Decode a `.drawio` file (plain `<mxfile>`/`<mxGraphModel>` or the
/// compressed base64+deflate `<diagram>` payload) into mxGraphModel XML text.
pub fn decode_drawio_file(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("empty .drawio file".to_string());
    }
    if bytes.len() > MAX_DRAWIO_BYTES {
        return Err(format!(
            "draw.io file too large ({} bytes, limit {})",
            bytes.len(),
            MAX_DRAWIO_BYTES
        ));
    }
    let text = String::from_utf8_lossy(bytes).to_string();
    if text.trim().is_empty() {
        return Err("empty .drawio file".to_string());
    }
    // Plain inline model: nothing to unpack.
    if text.contains("<mxGraphModel") {
        return Ok(text);
    }
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if let Ok(doc) = roxmltree::Document::parse(trimmed) {
        if let Some(diagram) = doc
            .descendants()
            .find(|node| node.is_element() && node.tag_name().name() == "diagram")
        {
            let payload: String = diagram
                .children()
                .filter(|child| child.is_text())
                .filter_map(|child| child.text())
                .collect();
            let payload = payload.trim();
            if payload.starts_with('<') {
                return Ok(text);
            }
            if !payload.is_empty() {
                if let Some(decoded) = decode_compressed_payload(payload) {
                    return Ok(decoded);
                }
            }
        }
    }
    // A bare compressed payload (no wrapper).
    if let Some(decoded) = decode_compressed_payload(trimmed) {
        return Ok(decoded);
    }
    // Never hard-fail plain text XML — the editor fallback can show it.
    Ok(text)
}

// ── Parsing the mxGraphModel ────────────────────────────────────────────

/// Label colour for a vertex: an explicit `fontColor` always wins; otherwise
/// pick dark or light ink from the fill's luminance so white labels never sit
/// on a pale-yellow diamond (real drawio fills are light by default while the
/// app's dark theme ink is white).
fn vertex_label_color(font_color: Option<Color32>, fill: Option<Color32>) -> Color32 {
    if let Some(color) = font_color {
        return color;
    }
    if let Some(fill) = fill {
        // Relative luminance (Rec. 709 weights, sRGB values are close enough
        // for a legibility threshold).
        let luminance =
            (0.2126 * fill.r() as f32 + 0.7152 * fill.g() as f32 + 0.0722 * fill.b() as f32)
                / 255.0;
        if luminance > 0.55 {
            return Color32::from_rgb(0x1a, 0x1d, 0x23);
        }
    }
    theme::ink()
}

fn parse_color(raw: &str) -> Option<Color32> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    if matches!(lower.as_str(), "none" | "default" | "transparent") {
        return None;
    }
    let hex = value.strip_prefix('#')?;
    // The length/slice math below is byte-indexed: bail out before touching
    // it when the payload is not pure ASCII (e.g. `#€`) so we never slice
    // through a multibyte character.
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some(Color32::from_rgb(r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color32::from_rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Color32::from_rgba_unmultiplied(r, g, b, a))
        }
        _ => None,
    }
}

fn parse_style(style: &str) -> HashMap<&str, &str> {
    let mut map = HashMap::new();
    for part in style.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((key, value)) = part.split_once('=') {
            map.insert(key.trim(), value.trim());
        } else {
            map.entry(part).or_insert("1");
        }
    }
    map
}

/// A style flag is on unless it is explicitly 0/false/none/off.
fn flag_on(style: &HashMap<&str, &str>, key: &str) -> Option<bool> {
    style.get(key).map(|value| {
        !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "none" | "off" | ""
        )
    })
}

fn style_f32(style: &HashMap<&str, &str>, key: &str, default: f32) -> f32 {
    style
        .get(key)
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(default)
}

fn unescape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        // Char-boundary-safe window: `rest.len().min(12)` is a byte count and
        // would panic when byte 12 lands inside a multibyte character.
        let window_end = rest
            .char_indices()
            .nth(12)
            .map(|(index, _)| index)
            .unwrap_or(rest.len());
        let window = &rest[..window_end];
        if let Some(semi) = window.find(';') {
            // `semi` is the byte offset of an ASCII ';', and `rest[0]` is '&'
            // (also ASCII), so both slices are on char boundaries.
            let entity = &rest[1..semi];
            let replacement: Option<char> = match entity.to_ascii_lowercase().as_str() {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ => {
                    let numeric = entity.strip_prefix('#').and_then(|num| {
                        if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                            u32::from_str_radix(hex, 16).ok()
                        } else {
                            num.parse::<u32>().ok()
                        }
                    });
                    numeric.and_then(char::from_u32)
                }
            };
            if let Some(ch) = replacement {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// Strip drawio's HTML formatting from a cell label, turning `<br>` and
/// block boundaries into newlines and unescaping entities.
fn clean_label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw.as_bytes()[i] == b'<' {
            if let Some(end_rel) = raw[i..].find('>') {
                let tag = &raw[i + 1..i + end_rel];
                let inner = tag.trim().trim_start_matches('/');
                let name = inner
                    .split(|ch: char| ch.is_whitespace() || ch == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if name == "br" {
                    out.push('\n');
                } else if matches!(
                    name.as_str(),
                    "div" | "p" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                ) && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
                i += end_rel + 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        i += ch.len_utf8();
    }
    let unescaped = unescape_html(&out).replace('\r', "");
    unescaped.trim().to_string()
}

fn attr<'a>(cell: roxmltree::Node<'a, 'a>, wrapper: Option<roxmltree::Node<'a, 'a>>, key: &str) -> Option<&'a str> {
    cell.attribute(key)
        .or_else(|| wrapper.and_then(|node| node.attribute(key)))
}

fn attr_f32(node: Option<roxmltree::Node>, key: &str) -> f32 {
    node.and_then(|node| node.attribute(key))
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

fn point_from(node: roxmltree::Node) -> Pos2 {
    pos2(attr_f32(Some(node), "x"), attr_f32(Some(node), "y"))
}

struct PendingVertex {
    id: String,
    parent: Option<String>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    label: String,
    fill: Option<Color32>,
    stroke: Option<Color32>,
    stroke_w: f32,
    dashed: bool,
    rounded: bool,
    shape: VShape,
    font_size: f32,
    font_color: Option<Color32>,
    align: LabelAlign,
    wrap: bool,
}

struct PendingEdge {
    source_id: Option<String>,
    target_id: Option<String>,
    source_point: Option<Pos2>,
    target_point: Option<Pos2>,
    points: Vec<Pos2>,
    label: String,
    stroke: Option<Color32>,
    stroke_w: f32,
    dashed: bool,
    arrow_end: bool,
    arrow_start: bool,
    orthogonal: bool,
}

fn parse_model(model: roxmltree::Node) -> Result<Diagram, String> {
    let mut pending_vertices: Vec<PendingVertex> = Vec::new();
    let mut pending_edges: Vec<PendingEdge> = Vec::new();

    for cell in model
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "mxCell")
    {
        let wrapper = cell.parent_element().filter(|parent| {
            matches!(parent.tag_name().name(), "object" | "UserObject")
        });
        let is_vertex = matches!(attr(cell, wrapper, "vertex"), Some("1") | Some("true"));
        let is_edge = matches!(attr(cell, wrapper, "edge"), Some("1") | Some("true"));
        if !is_vertex && !is_edge {
            continue;
        }
        let id = attr(cell, wrapper, "id").unwrap_or("").to_string();
        let raw_label = cell
            .attribute("value")
            .filter(|value| !value.is_empty())
            .or_else(|| wrapper.and_then(|node| node.attribute("label")))
            .or_else(|| wrapper.and_then(|node| node.attribute("value")))
            .unwrap_or("");
        let label = clean_label(raw_label);
        let style_raw = cell
            .attribute("style")
            .or_else(|| wrapper.and_then(|node| node.attribute("style")))
            .unwrap_or("");
        let style = parse_style(style_raw);

        let geometry = cell
            .children()
            .find(|child| child.is_element() && child.tag_name().name() == "mxGeometry");

        if is_vertex {
            let stroke_w = style_f32(&style, "strokeWidth", 1.0).clamp(0.0, 64.0);
            let mut font_size = style_f32(&style, "fontSize", 12.0);
            if !(font_size > 0.0) {
                font_size = 12.0;
            }
            let shape = if flag_on(&style, "ellipse") == Some(true)
                || style
                    .get("shape")
                    .is_some_and(|value| value.eq_ignore_ascii_case("ellipse"))
            {
                VShape::Ellipse
            } else if flag_on(&style, "rhombus") == Some(true)
                || style
                    .get("shape")
                    .is_some_and(|value| value.eq_ignore_ascii_case("rhombus"))
            {
                VShape::Rhombus
            } else {
                VShape::Rect
            };
            let align = match style
                .get("align")
                .map(|value| value.to_ascii_lowercase())
                .as_deref()
            {
                Some("left") | Some("start") => LabelAlign::Left,
                Some("right") | Some("end") => LabelAlign::Right,
                _ => LabelAlign::Center,
            };
            let wrap = style
                .get("whiteSpace")
                .is_some_and(|value| value.eq_ignore_ascii_case("wrap"))
                || style
                    .get("wrap")
                    .is_some_and(|value| value.eq_ignore_ascii_case("wrap") || *value == "1");
            pending_vertices.push(PendingVertex {
                id,
                parent: attr(cell, wrapper, "parent").map(str::to_string),
                x: attr_f32(geometry, "x"),
                y: attr_f32(geometry, "y"),
                width: attr_f32(geometry, "width").max(0.0),
                height: attr_f32(geometry, "height").max(0.0),
                label,
                fill: style.get("fillColor").and_then(|value| parse_color(value)),
                stroke: style
                    .get("strokeColor")
                    .and_then(|value| parse_color(value)),
                stroke_w,
                dashed: flag_on(&style, "dashed") == Some(true),
                rounded: flag_on(&style, "rounded") == Some(true),
                shape,
                font_size,
                font_color: style
                    .get("fontColor")
                    .and_then(|value| parse_color(value)),
                align,
                wrap,
            });
        } else {
            let mut source_point = None;
            let mut target_point = None;
            let mut waypoints = Vec::new();
            if let Some(geometry) = geometry {
                for child in geometry.children().filter(|node| node.is_element()) {
                    match child.tag_name().name() {
                        "mxPoint" => {
                            match child.attribute("as") {
                                Some("sourcePoint") => source_point = Some(point_from(child)),
                                Some("targetPoint") => target_point = Some(point_from(child)),
                                _ => {}
                            }
                        }
                        "Array" => {
                            if child
                                .attribute("as")
                                .map(|value| value == "points")
                                .unwrap_or(true)
                            {
                                for point in child.children().filter(|node| {
                                    node.is_element() && node.tag_name().name() == "mxPoint"
                                }) {
                                    waypoints.push(point_from(point));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            let orthogonal = style.get("edgeStyle").is_some_and(|value| {
                let value = value.to_ascii_lowercase();
                value.contains("orthogonal") || value.contains("elbow")
            });
            let arrow_on = |value: &str| {
                !matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "none" | "0" | "false" | "off" | ""
                )
            };
            let stroke_w = style_f32(&style, "strokeWidth", 1.0).clamp(0.0, 64.0);
            pending_edges.push(PendingEdge {
                source_id: attr(cell, wrapper, "source").map(str::to_string),
                target_id: attr(cell, wrapper, "target").map(str::to_string),
                source_point,
                target_point,
                points: waypoints,
                label,
                stroke: style
                    .get("strokeColor")
                    .and_then(|value| parse_color(value)),
                stroke_w,
                dashed: flag_on(&style, "dashed") == Some(true),
                // drawio's defaults: endArrow = classic, startArrow = none.
                // (An edge is a one-way arrow unless the style asks otherwise.)
                arrow_end: style
                    .get("endArrow")
                    .map(|value| arrow_on(value))
                    .unwrap_or(true),
                arrow_start: style
                    .get("startArrow")
                    .map(|value| arrow_on(value))
                    .unwrap_or(false),
                orthogonal,
            });
        }
    }

    // Resolve transitive parent offsets among vertices.
    let mut id_map: HashMap<String, usize> = HashMap::new();
    for (index, vertex) in pending_vertices.iter().enumerate() {
        if !vertex.id.is_empty() {
            id_map.insert(vertex.id.clone(), index);
        }
    }

    fn absolute_min(
        index: usize,
        pending: &[PendingVertex],
        id_map: &HashMap<String, usize>,
        visiting: &mut [bool],
        memo: &mut [Option<Pos2>],
    ) -> Pos2 {
        if let Some(pos) = memo[index] {
            return pos;
        }
        if visiting[index] {
            return pos2(0.0, 0.0);
        }
        visiting[index] = true;
        let base = pending[index]
            .parent
            .as_deref()
            .and_then(|parent_id| id_map.get(parent_id).copied())
            .map(|parent_index| {
                absolute_min(parent_index, pending, id_map, visiting, memo)
            })
            .unwrap_or_else(|| pos2(0.0, 0.0));
        let pos = pos2(base.x + pending[index].x, base.y + pending[index].y);
        visiting[index] = false;
        memo[index] = Some(pos);
        pos
    }

    let mut visiting = vec![false; pending_vertices.len()];
    let mut memo = vec![None; pending_vertices.len()];
    let mut vertices = Vec::with_capacity(pending_vertices.len());
    for index in 0..pending_vertices.len() {
        let abs = absolute_min(index, &pending_vertices, &id_map, &mut visiting, &mut memo);
        let pending = &pending_vertices[index];
        vertices.push(Vtx {
            rect: Rect::from_min_size(abs, vec2(pending.width, pending.height)),
            label: pending.label.clone(),
            fill: pending.fill,
            stroke: pending.stroke,
            stroke_w: pending.stroke_w,
            dashed: pending.dashed,
            rounded: pending.rounded,
            shape: pending.shape,
            font_size: pending.font_size,
            font_color: pending.font_color,
            align: pending.align,
            wrap: pending.wrap,
        });
    }

    let mut edges = Vec::new();
    for pending in pending_edges {
        let src = if let Some(index) = pending
            .source_id
            .as_deref()
            .and_then(|id| id_map.get(id).copied())
        {
            Anchor::Vertex(index)
        } else if let Some(point) = pending.source_point {
            Anchor::Point(point)
        } else {
            continue;
        };
        let dst = if let Some(index) = pending
            .target_id
            .as_deref()
            .and_then(|id| id_map.get(id).copied())
        {
            Anchor::Vertex(index)
        } else if let Some(point) = pending.target_point {
            Anchor::Point(point)
        } else {
            continue;
        };
        edges.push(Edge {
            src,
            dst,
            points: pending.points,
            label: pending.label,
            stroke: pending.stroke,
            stroke_w: pending.stroke_w,
            dashed: pending.dashed,
            arrow_end: pending.arrow_end,
            arrow_start: pending.arrow_start,
            orthogonal: pending.orthogonal,
        });
    }

    // Bounds = union of vertex rects and edge points, inflated by 16 px.
    let mut bounds: Option<Rect> = None;
    let mut include = |rect: Rect| {
        bounds = Some(match bounds {
            Some(existing) => existing.union(rect),
            None => rect,
        });
    };
    for vertex in &vertices {
        include(vertex.rect);
    }
    for edge in &edges {
        for point in &edge.points {
            include(Rect::from_min_max(*point, *point));
        }
        for anchor in [edge.src, edge.dst] {
            if let Anchor::Point(point) = anchor {
                include(Rect::from_min_max(point, point));
            }
        }
    }
    let Some(bounds) = bounds else {
        return Err("empty diagram".to_string());
    };

    Ok(Diagram {
        vertices,
        edges,
        bounds: bounds.expand(16.0),
    })
}

/// Parse mxGraphModel XML (or an mxfile wrapper, including compressed
/// `<diagram>` payloads) into the small paint model.
pub fn parse_mxgraph(xml: &str) -> Result<Diagram, String> {
    let trimmed = xml.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("empty diagram".to_string());
    }
    match roxmltree::Document::parse(trimmed) {
        Ok(doc) => {
            if let Some(model) = doc
                .descendants()
                .find(|node| node.is_element() && node.tag_name().name() == "mxGraphModel")
            {
                return parse_model(model);
            }
            if let Some(diagram) = doc
                .descendants()
                .find(|node| node.is_element() && node.tag_name().name() == "diagram")
            {
                let payload: String = diagram
                    .children()
                    .filter(|child| child.is_text())
                    .filter_map(|child| child.text())
                    .collect();
                let payload = payload.trim();
                if !payload.is_empty() && !payload.starts_with('<') {
                    if let Some(decoded) = decode_compressed_payload(payload) {
                        let inner = roxmltree::Document::parse(decoded.trim())
                            .map_err(|err| format!("invalid diagram XML: {err}"))?;
                        if let Some(model) = inner.descendants().find(|node| {
                            node.is_element() && node.tag_name().name() == "mxGraphModel"
                        }) {
                            return parse_model(model);
                        }
                    }
                }
            }
            Err("no mxGraphModel found".to_string())
        }
        Err(err) => {
            if let Some(decoded) = decode_compressed_payload(trimmed) {
                let doc = roxmltree::Document::parse(decoded.trim())
                    .map_err(|parse_err| format!("invalid XML: {parse_err}"))?;
                if let Some(model) = doc
                    .descendants()
                    .find(|node| node.is_element() && node.tag_name().name() == "mxGraphModel")
                {
                    return parse_model(model);
                }
            }
            Err(format!("invalid XML: {err}"))
        }
    }
}

// ── Cache ───────────────────────────────────────────────────────────────

static DIAGRAMS: OnceLock<Mutex<DiagramCache>> = OnceLock::new();
/// Maximum entries in `DIAGRAMS` (successes and errors alike).
const DIAGRAM_CACHE_CAP: usize = 32;

struct DiagramCache {
    entries: HashMap<u64, Result<Arc<Diagram>, String>>,
    /// Insertion order for FIFO eviction; oldest key first.
    order: std::collections::VecDeque<u64>,
}

impl DiagramCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: std::collections::VecDeque::new(),
        }
    }

    fn get(&self, hash: u64) -> Option<Result<Arc<Diagram>, String>> {
        self.entries.get(&hash).cloned()
    }

    fn insert(&mut self, hash: u64, value: Result<Arc<Diagram>, String>) {
        if !self.entries.contains_key(&hash) {
            // FIFO eviction of a single oldest entry — clearing the whole map
            // would thrash when a document holds more than `DIAGRAM_CACHE_CAP`
            // diagrams and re-parse all of them every frame.
            while self.entries.len() >= DIAGRAM_CACHE_CAP {
                match self.order.pop_front() {
                    Some(oldest) => {
                        self.entries.remove(&oldest);
                    }
                    None => break,
                }
            }
            self.order.push_back(hash);
        }
        self.entries.insert(hash, value);
    }
}

fn hash_xml(xml: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    xml.hash(&mut hasher);
    hasher.finish()
}

/// Parsed-diagram cache keyed by a hash of the XML. Both successes and
/// failures are cached so a malformed diagram is not re-parsed every frame.
pub(crate) fn diagram_for(xml: &str) -> Result<Arc<Diagram>, String> {
    let hash = hash_xml(xml);
    let cache = DIAGRAMS.get_or_init(|| Mutex::new(DiagramCache::new()));
    {
        let map = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(hit) = map.get(hash) {
            return hit;
        }
    }
    let result = parse_mxgraph(xml).map(Arc::new);
    {
        let mut map = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        map.insert(hash, result.clone());
    }
    result
}

#[cfg(test)]
fn diagram_cache_len() -> usize {
    let cache = DIAGRAMS.get_or_init(|| Mutex::new(DiagramCache::new()));
    let map = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    map.entries.len()
}

// ── Painting helpers ────────────────────────────────────────────────────

fn anchor_center(anchor: Anchor, vertices: &[Vtx]) -> Option<Pos2> {
    match anchor {
        Anchor::Vertex(index) => vertices.get(index).map(|vertex| vertex.rect.center()),
        Anchor::Point(point) => Some(point),
    }
}

/// Intersect the ray `from → toward` with the border of `rect` (slab method).
/// Used so edges and arrows stop at the vertex box instead of its center.
fn clip_to_rect_edge(rect: Rect, from: Pos2, toward: Pos2) -> Pos2 {
    let dir = toward - from;
    if dir.length_sq() < 1e-6 {
        return from;
    }
    let mut t_min = f32::INFINITY;
    if dir.x.abs() > 1e-6 {
        let tx = if dir.x > 0.0 {
            (rect.max.x - from.x) / dir.x
        } else {
            (rect.min.x - from.x) / dir.x
        };
        if tx >= 0.0 && tx < t_min {
            t_min = tx;
        }
    }
    if dir.y.abs() > 1e-6 {
        let ty = if dir.y > 0.0 {
            (rect.max.y - from.y) / dir.y
        } else {
            (rect.min.y - from.y) / dir.y
        };
        if ty >= 0.0 && ty < t_min {
            t_min = ty;
        }
    }
    if t_min.is_finite() {
        pos2(from.x + dir.x * t_min, from.y + dir.y * t_min)
    } else {
        from
    }
}

fn edge_polyline(edge: &Edge, diagram: &Diagram) -> Option<Vec<Pos2>> {
    let start_center = anchor_center(edge.src, &diagram.vertices)?;
    let end_center = anchor_center(edge.dst, &diagram.vertices)?;
    let mut waypoints = edge.points.clone();
    // Orthogonal edges without explicit waypoints get a simple elbow so the
    // `orthogonal` style actually changes the picture.
    if edge.orthogonal
        && waypoints.is_empty()
        && (start_center.x - end_center.x).abs() > 1e-3
        && (start_center.y - end_center.y).abs() > 1e-3
    {
        let mid_x = (start_center.x + end_center.x) / 2.0;
        waypoints.push(pos2(mid_x, start_center.y));
        waypoints.push(pos2(mid_x, end_center.y));
    }
    let first_next = waypoints.first().copied().unwrap_or(end_center);
    let last_prev = waypoints.last().copied().unwrap_or(start_center);
    let start = match edge.src {
        Anchor::Vertex(index) => {
            let vertex = diagram.vertices.get(index)?;
            clip_to_rect_edge(vertex.rect, start_center, first_next)
        }
        Anchor::Point(_) => start_center,
    };
    let end = match edge.dst {
        Anchor::Vertex(index) => {
            let vertex = diagram.vertices.get(index)?;
            clip_to_rect_edge(vertex.rect, end_center, last_prev)
        }
        Anchor::Point(_) => end_center,
    };
    let mut points = Vec::with_capacity(waypoints.len() + 2);
    points.push(start);
    points.extend(waypoints);
    points.push(end);
    Some(points)
}

fn polyline_midpoint(points: &[Pos2]) -> Option<Pos2> {
    if points.is_empty() {
        return None;
    }
    let total: f32 = points
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).length())
        .sum();
    if total < 1e-3 {
        return Some(points[0]);
    }
    let mut remaining = total * 0.5;
    for pair in points.windows(2) {
        let segment = (pair[1] - pair[0]).length();
        if segment > 0.0 && remaining <= segment {
            let t = remaining / segment;
            return Some(pair[0] + (pair[1] - pair[0]) * t);
        }
        remaining -= segment;
    }
    points.last().copied()
}

fn paint_arrow(painter: &egui::Painter, tip: Pos2, from: Pos2, color: Color32, scale: f32) {
    let delta = tip - from;
    let length = delta.length();
    if length < 1e-3 {
        return;
    }
    let dir = delta / length;
    let arrow_len = (8.0 * scale).clamp(5.0, 14.0).min(length * 0.6);
    let half = arrow_len * 0.45;
    let perp = vec2(-dir.y, dir.x);
    let base = tip - dir * arrow_len;
    let points = vec![
        tip,
        base + perp * half,
        base - perp * half,
    ];
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

fn ellipse_polyline(center: Pos2, radius: Vec2, segments: usize) -> Vec<Pos2> {
    (0..=segments)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / segments as f32;
            pos2(
                center.x + radius.x * angle.cos(),
                center.y + radius.y * angle.sin(),
            )
        })
        .collect()
}

// ── Renderer ────────────────────────────────────────────────────────────

fn save_suggested_name(source_name: &str) -> String {
    let trimmed = source_name.trim();
    if trimmed.is_empty() {
        "diagram.drawio".to_string()
    } else if trimmed.to_ascii_lowercase().ends_with(".drawio") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.drawio")
    }
}

/// Char-boundary-safe prefix of at most `max_chars` characters, used to show
/// a bounded read-only summary instead of laying out a multi-megabyte XML.
fn preview_prefix(content: &str, max_chars: usize) -> String {
    content.chars().take(max_chars).collect()
}

fn draw_xml_editor(ui: &mut Ui, content: &mut String, block_id: &str, locale: Locale) -> bool {
    let mut changed = false;
    ScrollArea::vertical()
        .id_salt(("drawio-xml-scroll", block_id))
        .max_height(220.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let response = ui.add(
                TextEdit::multiline(&mut *content)
                    .font(FontId::new(11.0, theme::mono()))
                    .text_color(theme::ink())
                    .desired_rows(8)
                    .desired_width(f32::INFINITY)
                    .hint_text(t(locale, Key::DrawioEmpty)),
            );
            if response.changed() {
                changed = true;
            }
        });
    changed
}

/// Read-only, size-bounded preview for oversized XML. Never hands the full
/// string to `TextEdit`, so galley layout stays cheap.
fn draw_xml_preview(ui: &mut Ui, preview: &str, block_id: &str) {
    ScrollArea::vertical()
        .id_salt(("drawio-xml-preview-scroll", block_id))
        .max_height(220.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut read_only = preview.to_string();
            ui.add(
                TextEdit::multiline(&mut read_only)
                    .font(FontId::new(11.0, theme::mono()))
                    .text_color(theme::ink())
                    .desired_rows(8)
                    .desired_width(f32::INFINITY)
                    .interactive(false),
            );
        });
}

fn save_drawio_dialog(
    ui: &mut Ui,
    content: &str,
    source_name: &str,
    saved_key: egui::Id,
    locale: Locale,
) {
    let suggested = save_suggested_name(source_name);
    if let Some(path) = crate::util::dialog::FileDialog::new()
        .set_title(t(locale, Key::DrawioSaveFile))
        .add_filter("draw.io", &["drawio"])
        .set_file_name(suggested)
        .save_file()
    {
        if std::fs::write(&path, content.as_bytes()).is_ok() {
            let now = ui.input(|input| input.time);
            ui.data_mut(|data| data.insert_temp(saved_key, now));
        }
    }
}

fn paint_diagram(ui: &mut Ui, diagram: &Diagram, zoom: u64, block_id: &str) {
    let available = ui.available_width().max(60.0);
    let bounds = diagram.bounds;
    let fit = ((available - 16.0) / bounds.width().max(1.0)).max(0.05);
    let scale = fit * (zoom as f32 / 100.0);
    let content_height = (bounds.height() * scale).max(80.0);

    let paint = |ui: &mut Ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(available, content_height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, theme::RADIUS, theme::wash());
        painter.rect_stroke(rect, theme::RADIUS, theme::hairline(), StrokeKind::Inside);
        let map = |point: Pos2| -> Pos2 {
            let delta = point - bounds.min;
            pos2(rect.min.x + delta.x * scale, rect.min.y + delta.y * scale)
        };

        let dash_len = (6.0 * scale).clamp(3.0, 12.0);
        let gap_len = (4.0 * scale).clamp(2.0, 8.0);

        // ── Edges (lines + arrows) ──────────────────────────────────────
        for edge in &diagram.edges {
            let Some(points) = edge_polyline(edge, diagram) else {
                continue;
            };
            let screen: Vec<Pos2> = points.iter().map(|point| map(*point)).collect();
            if screen.len() < 2 {
                continue;
            }
            let color = edge.stroke.unwrap_or_else(theme::line_strong);
            let width = (edge.stroke_w * scale).clamp(1.0, 8.0);
            let stroke = Stroke::new(width, color);
            if edge.dashed {
                for shape in Shape::dashed_line(&screen, stroke, dash_len, gap_len) {
                    painter.add(shape);
                }
            } else {
                painter.add(Shape::line(screen.clone(), stroke));
            }
            if edge.arrow_start {
                if let Some(pair) = screen
                    .windows(2)
                    .find(|pair| (pair[1] - pair[0]).length() > 0.5)
                {
                    paint_arrow(&painter, pair[0], pair[1], color, scale);
                }
            }
            if edge.arrow_end {
                if let Some(pair) = screen
                    .windows(2)
                    .rev()
                    .find(|pair| (pair[1] - pair[0]).length() > 0.5)
                {
                    paint_arrow(&painter, pair[1], pair[0], color, scale);
                }
            }
        }

        // ── Vertices ───────────────────────────────────────────────────
        for vertex in &diagram.vertices {
            let min = map(vertex.rect.min);
            let max = map(vertex.rect.max);
            let shape_rect = Rect::from_min_max(min, max);
            let fill = vertex.fill.unwrap_or_else(theme::panel);
            let stroke_color = vertex.stroke.unwrap_or_else(theme::line_strong);
            let width = (vertex.stroke_w * scale).clamp(1.0, 8.0);
            let stroke = Stroke::new(width, stroke_color);
            match vertex.shape {
                VShape::Rect => {
                    let radius = if vertex.rounded {
                        CornerRadius::same((8.0 * scale).clamp(2.0, 16.0) as u8)
                    } else {
                        CornerRadius::ZERO
                    };
                    if vertex.dashed {
                        painter.rect_filled(shape_rect, radius, fill);
                        let outline = [
                            shape_rect.left_top(),
                            shape_rect.right_top(),
                            shape_rect.right_bottom(),
                            shape_rect.left_bottom(),
                            shape_rect.left_top(),
                        ];
                        for shape in Shape::dashed_line(&outline, stroke, dash_len, gap_len) {
                            painter.add(shape);
                        }
                    } else {
                        painter.rect(shape_rect, radius, fill, stroke, StrokeKind::Inside);
                    }
                }
                VShape::Ellipse => {
                    let center = shape_rect.center();
                    let radius = vec2(shape_rect.width() / 2.0, shape_rect.height() / 2.0);
                    if vertex.dashed {
                        painter.add(Shape::ellipse_filled(center, radius, fill));
                        let outline = ellipse_polyline(center, radius, 36);
                        for shape in Shape::dashed_line(&outline, stroke, dash_len, gap_len) {
                            painter.add(shape);
                        }
                    } else {
                        painter.add(Shape::ellipse_filled(center, radius, fill));
                        painter.add(Shape::ellipse_stroke(center, radius, stroke));
                    }
                }
                VShape::Rhombus => {
                    let center = shape_rect.center();
                    let outline = vec![
                        pos2(center.x, shape_rect.top()),
                        pos2(shape_rect.right(), center.y),
                        pos2(center.x, shape_rect.bottom()),
                        pos2(shape_rect.left(), center.y),
                    ];
                    if vertex.dashed {
                        painter.add(Shape::convex_polygon(outline.clone(), fill, Stroke::NONE));
                        let mut closed = outline;
                        closed.push(closed[0]);
                        for shape in Shape::dashed_line(&closed, stroke, dash_len, gap_len) {
                            painter.add(shape);
                        }
                    } else {
                        painter.add(Shape::convex_polygon(outline, fill, stroke));
                    }
                }
            }
        }

        // ── Edge labels ────────────────────────────────────────────────
        for edge in &diagram.edges {
            if edge.label.is_empty() {
                continue;
            }
            let Some(points) = edge_polyline(edge, diagram) else {
                continue;
            };
            let screen: Vec<Pos2> = points.iter().map(|point| map(*point)).collect();
            if let Some(mid) = polyline_midpoint(&screen) {
                let font = FontId::new(
                    (11.0 * scale).clamp(8.0, 24.0),
                    FontFamily::Proportional,
                );
                painter.text(
                    mid,
                    Align2::CENTER_CENTER,
                    &edge.label,
                    font,
                    theme::ink(),
                );
            }
        }

        // ── Vertex labels ──────────────────────────────────────────────
        for vertex in &diagram.vertices {
            if vertex.label.is_empty() {
                continue;
            }
            let min = map(vertex.rect.min);
            let max = map(vertex.rect.max);
            let shape_rect = Rect::from_min_max(min, max);
            let font_size = (vertex.font_size * scale).clamp(8.0, 40.0);
            let font = FontId::new(font_size, theme::medium());
            let color = vertex_label_color(vertex.font_color, vertex.fill);
            let center = shape_rect.center();
            let pad = (6.0 * scale).clamp(2.0, 8.0);
            if vertex.wrap {
                let wrap_width = (shape_rect.width() - pad * 2.0).max(12.0);
                let galley = painter.layout(vertex.label.clone(), font, color, wrap_width);
                let galley_size = galley.size();
                let x = match vertex.align {
                    LabelAlign::Left => shape_rect.left() + pad,
                    LabelAlign::Center => center.x - galley_size.x / 2.0,
                    LabelAlign::Right => shape_rect.right() - pad - galley_size.x,
                };
                let y = center.y - galley_size.y / 2.0;
                painter.galley(pos2(x, y), galley, color);
            } else {
                let (anchor, x) = match vertex.align {
                    LabelAlign::Left => (Align2::LEFT_CENTER, shape_rect.left() + pad),
                    LabelAlign::Center => (Align2::CENTER_CENTER, center.x),
                    LabelAlign::Right => (Align2::RIGHT_CENTER, shape_rect.right() - pad),
                };
                painter.text(pos2(x, center.y), anchor, &vertex.label, font, color);
            }
        }
    };

    if content_height > 560.0 {
        ScrollArea::vertical()
            .id_salt(("drawio-scroll", block_id))
            .max_height(560.0)
            .auto_shrink([false, false])
            .show(ui, paint);
    } else {
        paint(ui);
    }
}

pub fn draw_drawio_block(ui: &mut Ui, block: &mut Value, locale: Locale) -> bool {
    let block_id = block
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut content = block
        .get("data")
        .and_then(|data| data.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let source_name = block
        .get("data")
        .and_then(|data| data.get("source_name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut zoom = block
        .get("data")
        .and_then(|data| data.get("zoom"))
        .and_then(Value::as_u64)
        .unwrap_or(100)
        .clamp(50, 200);
    let mut caption = block
        .get("data")
        .and_then(|data| data.get("caption"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let edit_key = ui.scope_id().with(("drawio-edit", block_id.clone()));
    let saved_key = ui.scope_id().with(("drawio-saved", block_id.clone()));
    let mut edit_mode = ui.data(|data| data.get_temp::<bool>(edit_key).unwrap_or(false));
    let mut changed = false;

    Frame::new()
        .fill(theme::sunken())
        .corner_radius(theme::RADIUS)
        .stroke(theme::hairline())
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            let too_large = content.len() > MAX_RENDER_BYTES;
            let parsed: Result<Arc<Diagram>, String> =
                if content.trim().is_empty() || too_large {
                    Err(String::new())
                } else {
                    diagram_for(&content)
                };

            // ── Header ──────────────────────────────────────────────────
            ui.horizontal(|ui| {
                icons::paint(
                    ui.painter(),
                    Rect::from_min_size(ui.cursor().min + vec2(0.0, 2.0), vec2(14.0, 14.0)),
                    Icon::Graph,
                    theme::accent_ink(),
                );
                ui.add_space(20.0);
                let name = if source_name.trim().is_empty() {
                    t(locale, Key::BlockDrawio).to_string()
                } else {
                    source_name.trim().to_string()
                };
                ui.label(RichText::new(name).size(12.0).color(theme::ink()));
                if let Ok(diagram) = &parsed {
                    ui.add_space(6.0);
                    let _ = hud(
                        ui,
                        &format!(
                            "{} {}",
                            diagram.vertices.len(),
                            t(locale, Key::DrawioSummary)
                        ),
                        theme::faint(),
                    );
                    ui.add_space(6.0);
                    let _ = hud(
                        ui,
                        &format!("{} {}", diagram.edges.len(), t(locale, Key::DrawioEdges)),
                        theme::faint(),
                    );
                }
                if let Some(saved_at) = ui.data(|data| data.get_temp::<f64>(saved_key)) {
                    let now = ui.input(|input| input.time);
                    if now - saved_at < 2.5 {
                        ui.add_space(6.0);
                        let _ = hud(ui, t(locale, Key::DrawioSaved), theme::ok());
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(500));
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !content.trim().is_empty()
                        && text_button(
                            ui,
                            Some(Icon::Copy),
                            t(locale, Key::DrawioCopyXml),
                            false,
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(content.clone());
                    }
                    if !content.trim().is_empty()
                        && text_button(
                            ui,
                            Some(Icon::Download),
                            t(locale, Key::DrawioSaveFile),
                            false,
                        )
                        .clicked()
                    {
                        save_drawio_dialog(ui, &content, &source_name, saved_key, locale);
                    }
                    let edit_label = if edit_mode {
                        t(locale, Key::DrawioDone)
                    } else {
                        t(locale, Key::DrawioEdit)
                    };
                    if text_button(ui, Some(Icon::Code), edit_label, edit_mode).clicked() {
                        edit_mode = !edit_mode;
                        ui.data_mut(|data| data.insert_temp(edit_key, edit_mode));
                    }
                    if icon_button(
                        ui,
                        Icon::Plus,
                        t(locale, Key::CommandZoomIn),
                        zoom < 200,
                        false,
                    )
                    .clicked()
                    {
                        zoom = (zoom + 25).min(200);
                        block["data"]["zoom"] = json!(zoom);
                        changed = true;
                    }
                    let _ = hud(ui, &format!("{zoom}%"), theme::muted());
                    if icon_button(
                        ui,
                        Icon::Minus,
                        t(locale, Key::CommandZoomOut),
                        zoom > 50,
                        false,
                    )
                    .clicked()
                    {
                        zoom = zoom.saturating_sub(25).max(50);
                        block["data"]["zoom"] = json!(zoom);
                        changed = true;
                    }
                });
            });

            ui.add_space(10.0);

            let available = ui.available_width();

            // ── Body ────────────────────────────────────────────────────
            if content.trim().is_empty() && !edit_mode {
                let height = 74.0_f32.min(available * 0.3);
                let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
                let stroke = Stroke::new(1.0, theme::hairline().color);
                let box_rect = rect.shrink(0.5);
                let outline = [
                    box_rect.left_top(),
                    box_rect.right_top(),
                    box_rect.right_bottom(),
                    box_rect.left_bottom(),
                    box_rect.left_top(),
                ];
                for shape in Shape::dashed_line(&outline, stroke, 5.0, 4.0) {
                    ui.painter().add(shape);
                }
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink(10.0))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                let _ = hud(&mut child, t(locale, Key::DrawioEmpty), theme::faint());
                child.add_space(8.0);
                if text_button(
                    &mut child,
                    Some(Icon::Plus),
                    t(locale, Key::DrawioChoose),
                    false,
                )
                .clicked()
                {
                    if let Some(path) = crate::util::dialog::FileDialog::new()
                        .set_title(t(locale, Key::DrawioChoose))
                        .add_filter("draw.io", &["drawio"])
                        .pick_file()
                    {
                        if let Ok(bytes) = std::fs::read(&path) {
                            if let Ok(xml) = decode_drawio_file(&bytes) {
                                block["data"]["content"] = json!(xml);
                                let name = path
                                    .file_name()
                                    .and_then(|name| name.to_str())
                                    .unwrap_or("diagram.drawio")
                                    .to_string();
                                block["data"]["source_name"] = json!(name);
                                changed = true;
                            }
                        }
                    }
                }
            } else if too_large {
                // Never feed a >512 KiB string to `TextEdit`: egui layouts the
                // whole text and would stall the frame. Show a bounded,
                // char-boundary-safe read-only preview; the stored
                // `data.content` is left untouched.
                let _ = hud(ui, t(locale, Key::DrawioFallback), theme::muted());
                ui.add_space(6.0);
                let preview = preview_prefix(&content, XML_PREVIEW_CHARS);
                draw_xml_preview(ui, &preview, &block_id);
                ui.add_space(6.0);
                let _ = hud(ui, t(locale, Key::DrawioOpenHint), theme::faint());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if text_button(ui, Some(Icon::Copy), t(locale, Key::DrawioCopyXml), false)
                        .clicked()
                    {
                        ui.ctx().copy_text(content.clone());
                    }
                    if text_button(ui, Some(Icon::Download), t(locale, Key::DrawioSaveFile), false)
                        .clicked()
                    {
                        save_drawio_dialog(ui, &content, &source_name, saved_key, locale);
                    }
                });
            } else if content.trim().is_empty() || edit_mode || parsed.is_err() {
                let parse_error = !content.trim().is_empty() && parsed.is_err();
                if parse_error {
                    let _ = hud(ui, t(locale, Key::DrawioFallback), theme::muted());
                    ui.add_space(6.0);
                }
                if draw_xml_editor(ui, &mut content, &block_id, locale) {
                    block["data"]["content"] = json!(content);
                    changed = true;
                }
                ui.add_space(6.0);
                let _ = hud(ui, t(locale, Key::DrawioOpenHint), theme::faint());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if text_button(ui, Some(Icon::Copy), t(locale, Key::DrawioCopyXml), false)
                        .clicked()
                    {
                        ui.ctx().copy_text(content.clone());
                    }
                    if text_button(ui, Some(Icon::Plus), t(locale, Key::DrawioChoose), false)
                        .clicked()
                    {
                        if let Some(path) = crate::util::dialog::FileDialog::new()
                            .set_title(t(locale, Key::DrawioChoose))
                            .add_filter("draw.io", &["drawio"])
                            .pick_file()
                        {
                            if let Ok(bytes) = std::fs::read(&path) {
                                if let Ok(xml) = decode_drawio_file(&bytes) {
                                    block["data"]["content"] = json!(xml);
                                    content = xml;
                                    let name = path
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .unwrap_or("diagram.drawio")
                                        .to_string();
                                    block["data"]["source_name"] = json!(name);
                                    changed = true;
                                }
                            }
                        }
                    }
                });
            } else if let Ok(diagram) = &parsed {
                paint_diagram(ui, diagram, zoom, &block_id);
            }

            // ── Caption ─────────────────────────────────────────────────
            let response = ui.add(
                TextEdit::singleline(&mut caption)
                    .font(FontId::new(12.0, FontFamily::Proportional))
                    .text_color(theme::muted())
                    .frame(Frame::NONE)
                    .margin(Margin::same(0))
                    .desired_width(f32::INFINITY)
                    .hint_text(t(locale, Key::ImageCaption)),
            );
            if response.changed() {
                block["data"]["caption"] = json!(caption);
                changed = true;
            }
        });

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use std::io::Write as _;

    const SIMPLE: &str = r#"<mxGraphModel><root>
<mxCell id="0"/>
<mxCell id="1" parent="0"/>
<mxCell id="2" value="Start" style="rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;" vertex="1" parent="1">
  <mxGeometry x="10" y="20" width="120" height="60" as="geometry"/>
</mxCell>
<mxCell id="3" value="End" style="ellipse;fillColor=#f8cecc;" vertex="1" parent="1">
  <mxGeometry x="300" y="40" width="100" height="80" as="geometry"/>
</mxCell>
<mxCell id="4" value="go" style="edgeStyle=orthogonalEdgeStyle;dashed=1;strokeWidth=2;endArrow=classic;" edge="1" parent="1" source="2" target="3">
  <mxGeometry relative="1" as="geometry"/>
</mxCell>
</root></mxGraphModel>"#;

    fn percent_encode(input: &str) -> String {
        let mut out = String::new();
        for byte in input.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(byte as char);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    fn compress_diagram(xml: &str) -> String {
        let encoded = percent_encode(xml);
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(encoded.as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();
        B64.encode(compressed)
    }

    #[test]
    fn parses_simple_two_vertices_and_edge() {
        let diagram = parse_mxgraph(SIMPLE).expect("simple diagram parses");
        assert_eq!(diagram.vertices.len(), 2);
        assert_eq!(diagram.edges.len(), 1);

        let start = &diagram.vertices[0];
        assert_eq!(start.rect, Rect::from_min_size(pos2(10.0, 20.0), vec2(120.0, 60.0)));
        assert_eq!(start.label, "Start");
        assert!(start.rounded);
        assert!(start.wrap);
        assert_eq!(start.shape, VShape::Rect);
        assert_eq!(start.fill, Some(Color32::from_rgb(0xda, 0xe8, 0xfc)));
        assert_eq!(start.stroke, Some(Color32::from_rgb(0x6c, 0x8e, 0xbf)));
        assert_eq!(start.stroke_w, 1.0);
        assert_eq!(start.font_size, 12.0);
        assert_eq!(start.align, LabelAlign::Center);

        let end = &diagram.vertices[1];
        assert_eq!(end.shape, VShape::Ellipse);
        assert_eq!(end.label, "End");
        assert_eq!(end.fill, Some(Color32::from_rgb(0xf8, 0xce, 0xcc)));

        let edge = &diagram.edges[0];
        assert_eq!(edge.src, Anchor::Vertex(0));
        assert_eq!(edge.dst, Anchor::Vertex(1));
        assert_eq!(edge.label, "go");
        assert!(edge.orthogonal);
        assert!(edge.dashed);
        assert_eq!(edge.stroke_w, 2.0);
        assert!(edge.arrow_end);
        // drawio default: the source end carries no arrowhead.
        assert!(!edge.arrow_start);
    }

    #[test]
    fn label_colour_picks_dark_ink_on_light_fills_and_respects_font_color() {
        let yellow = Color32::from_rgb(0xff, 0xf2, 0xcc);
        let dark = vertex_label_color(None, Some(yellow));
        assert!(dark.r() < 128 && dark.g() < 128 && dark.b() < 128, "dark ink on pale fill");
        let explicit = Color32::from_rgb(255, 0, 0);
        assert_eq!(vertex_label_color(Some(explicit), Some(yellow)), explicit);
        let navy = Color32::from_rgb(0x1b, 0x2a, 0x4a);
        // Dark fill without explicit fontColor keeps the theme ink (light in dark theme).
        assert_eq!(vertex_label_color(None, Some(navy)), theme::ink());
        assert_eq!(vertex_label_color(None, None), theme::ink());
    }

    #[test]
    fn nested_parent_offsets_are_transitive() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="2" vertex="1" parent="1"><mxGeometry x="100" y="100" width="200" height="150" as="geometry"/></mxCell>
<mxCell id="3" vertex="1" parent="2"><mxGeometry x="10" y="20" width="50" height="30" as="geometry"/></mxCell>
<mxCell id="4" vertex="1" parent="3"><mxGeometry x="5" y="5" width="10" height="10" as="geometry"/></mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        assert_eq!(diagram.vertices.len(), 3);
        assert_eq!(diagram.vertices[1].rect.min, pos2(110.0, 120.0));
        assert_eq!(diagram.vertices[2].rect.min, pos2(115.0, 125.0));

        // Parent cycle must not hang.
        let cyclic = r#"<mxGraphModel><root>
<mxCell id="a" vertex="1" parent="b"><mxGeometry x="1" y="1" width="5" height="5"/></mxCell>
<mxCell id="b" vertex="1" parent="a"><mxGeometry x="2" y="2" width="5" height="5"/></mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(cyclic).unwrap();
        assert_eq!(diagram.vertices.len(), 2);
    }

    #[test]
    fn edge_waypoints_and_point_anchors() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="2" vertex="1" parent="1"><mxGeometry x="0" y="0" width="80" height="40" as="geometry"/></mxCell>
<mxCell id="3" vertex="1" parent="1"><mxGeometry x="240" y="0" width="80" height="40" as="geometry"/></mxCell>
<mxCell id="4" edge="1" parent="1" source="2" target="3" style="edgeStyle=elbowEdgeStyle;startArrow=classic;endArrow=none;">
  <mxGeometry relative="1" as="geometry">
    <Array as="points"><mxPoint x="120" y="10"/><mxPoint x="120" y="200"/></Array>
  </mxGeometry>
</mxCell>
<mxCell id="5" edge="1" parent="1" style="endArrow=none;">
  <mxGeometry relative="1" as="geometry">
    <mxPoint x="5" y="6" as="sourcePoint"/>
    <mxPoint x="70" y="80" as="targetPoint"/>
  </mxGeometry>
</mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        assert_eq!(diagram.edges.len(), 2);
        let edge = &diagram.edges[0];
        assert!(edge.orthogonal);
        assert!(edge.arrow_start);
        assert!(!edge.arrow_end);
        assert_eq!(edge.points, vec![pos2(120.0, 10.0), pos2(120.0, 200.0)]);
        let point_edge = &diagram.edges[1];
        assert_eq!(point_edge.src, Anchor::Point(pos2(5.0, 6.0)));
        assert_eq!(point_edge.dst, Anchor::Point(pos2(70.0, 80.0)));
        assert_eq!(point_edge.points.len(), 0);
    }

    #[test]
    fn group_wrapper_inherits_label_and_id() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<object label="Wrapped" id="2">
  <mxCell vertex="1" parent="1" style="rhombus;fillColor=#fff2cc;"><mxGeometry x="5" y="6" width="40" height="50" as="geometry"/></mxCell>
</object>
<UserObject label="Other" id="3">
  <mxCell vertex="1" parent="1" style="shape=ellipse;"><mxGeometry x="70" y="6" width="40" height="50" as="geometry"/></mxCell>
</UserObject>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        assert_eq!(diagram.vertices.len(), 2);
        assert_eq!(diagram.vertices[0].label, "Wrapped");
        assert_eq!(diagram.vertices[0].shape, VShape::Rhombus);
        assert_eq!(diagram.vertices[1].label, "Other");
        assert_eq!(diagram.vertices[1].shape, VShape::Ellipse);
    }

    #[test]
    fn html_labels_are_stripped_and_entities_decoded() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="2" value="&lt;b&gt;Hello&lt;/b&gt;&lt;br&gt;World &amp;amp; Co" vertex="1" parent="1"><mxGeometry x="0" y="0" width="50" height="30"/></mxCell>
<mxCell id="3" value="&lt;div&gt;One&lt;/div&gt;&lt;div&gt;Two&lt;/div&gt;" vertex="1" parent="1"><mxGeometry x="60" y="0" width="50" height="30"/></mxCell>
<mxCell id="4" value="A &amp;quot;B&amp;quot; &amp;#39;C&amp;#39; &amp;nbsp;D" vertex="1" parent="1"><mxGeometry x="120" y="0" width="50" height="30"/></mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        assert_eq!(diagram.vertices[0].label, "Hello\nWorld & Co");
        assert_eq!(diagram.vertices[1].label, "One\nTwo");
        assert_eq!(diagram.vertices[2].label, "A \"B\" 'C'  D");
    }

    #[test]
    fn color_parsing_variants() {
        assert_eq!(parse_color("#abc"), Some(Color32::from_rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_color("#112233"), Some(Color32::from_rgb(0x11, 0x22, 0x33)));
        assert_eq!(
            parse_color("#11223380"),
            Some(Color32::from_rgba_unmultiplied(0x11, 0x22, 0x33, 0x80))
        );
        assert_eq!(parse_color("none"), None);
        assert_eq!(parse_color("default"), None);
        assert_eq!(parse_color("not-a-color"), None);
        assert_eq!(parse_color(""), None);
    }

    #[test]
    fn color_parsing_rejects_non_ascii_without_panicking() {
        assert_eq!(parse_color("#€"), None);
        assert_eq!(parse_color("#€€"), None);
        assert_eq!(parse_color("#ффф"), None);
        assert_eq!(parse_color("#12345€"), None);
        assert_eq!(parse_color("#é"), None);
        // Valid ASCII forms keep working.
        assert_eq!(parse_color("#fff"), Some(Color32::from_rgb(255, 255, 255)));
        assert_eq!(parse_color("#000000"), Some(Color32::from_rgb(0, 0, 0)));
    }

    #[test]
    fn unescape_html_handles_multibyte_after_entities() {
        assert_eq!(unescape_html("&amp;фффффффф"), "&фффффффф");
        assert_eq!(unescape_html("&nbsp;привет мир"), " привет мир");
        assert_eq!(unescape_html("a &amp; б &lt; в"), "a & б < в");
        assert_eq!(
            unescape_html("&lt;яяяяяяяяяяяяяя&gt;"),
            "<яяяяяяяяяяяяяя>"
        );
        // Unterminated entity before multibyte text stays literal.
        assert_eq!(unescape_html("&ampфффффффф"), "&ampфффффффф");
        assert_eq!(unescape_html("&фффффффффффффф"), "&фффффффффффффф");
    }

    #[test]
    fn labels_with_entities_before_multibyte_text_parse() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="2" value="&amp;amp;фффффффф" vertex="1" parent="1"><mxGeometry x="0" y="0" width="80" height="40"/></mxCell>
<mxCell id="3" value="&amp;nbsp;привет мир" vertex="1" parent="1"><mxGeometry x="90" y="0" width="80" height="40"/></mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        assert_eq!(diagram.vertices.len(), 2);
        assert_eq!(diagram.vertices[0].label, "&фффффффф");
        // clean_label trims the decoded label, so the &nbsp; space is dropped.
        assert_eq!(diagram.vertices[1].label, "привет мир");
    }

    #[test]
    fn preview_prefix_is_char_boundary_safe_and_bounded() {
        let text = "€".repeat(XML_PREVIEW_CHARS + 100);
        let preview = preview_prefix(&text, XML_PREVIEW_CHARS);
        assert!(preview.chars().count() <= XML_PREVIEW_CHARS);
        assert_eq!(preview.chars().count(), XML_PREVIEW_CHARS);
        assert!(text.starts_with(&preview));
        assert!(preview.len() > XML_PREVIEW_CHARS); // multibyte: bytes > chars
        assert_eq!(preview_prefix("abc", 10), "abc");
        assert_eq!(preview_prefix("", 10), "");
    }

    #[test]
    fn style_parsing_covers_shapes_align_and_dashes() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="2" value="L" style="rhombus;dashed;rounded;align=left;fontSize=16;fontColor=#FF0000;strokeWidth=3;whiteSpace=wrap;" vertex="1" parent="1"><mxGeometry x="0" y="0" width="90" height="50"/></mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        let vertex = &diagram.vertices[0];
        assert_eq!(vertex.shape, VShape::Rhombus);
        assert!(vertex.dashed);
        assert!(vertex.rounded);
        assert_eq!(vertex.align, LabelAlign::Left);
        assert_eq!(vertex.font_size, 16.0);
        assert_eq!(vertex.font_color, Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(vertex.stroke_w, 3.0);
        assert!(vertex.wrap);
    }

    #[test]
    fn bounds_union_includes_edges_and_is_inflated() {
        let xml = r#"<mxGraphModel><root>
<mxCell id="0"/><mxCell id="1" parent="0"/>
<mxCell id="2" vertex="1" parent="1"><mxGeometry x="10" y="20" width="120" height="60"/></mxCell>
<mxCell id="3" vertex="1" parent="1"><mxGeometry x="300" y="40" width="100" height="80"/></mxCell>
<mxCell id="4" edge="1" parent="1" source="2" target="3" style="endArrow=none;">
  <mxGeometry relative="1" as="geometry">
    <Array as="points"><mxPoint x="500" y="-10"/></Array>
  </mxGeometry>
</mxCell>
</root></mxGraphModel>"#;
        let diagram = parse_mxgraph(xml).unwrap();
        assert!((diagram.bounds.min.x - (-6.0)).abs() < 1e-3);
        assert!((diagram.bounds.min.y - (-26.0)).abs() < 1e-3);
        assert!((diagram.bounds.max.x - 516.0).abs() < 1e-3);
        assert!((diagram.bounds.max.y - 136.0).abs() < 1e-3);
    }

    #[test]
    fn malformed_and_empty_inputs_error_without_panicking() {
        assert!(parse_mxgraph("").is_err());
        assert!(parse_mxgraph("   ").is_err());
        assert!(parse_mxgraph("<mxGraphModel><root>").is_err());
        assert!(parse_mxgraph("<mxfile><diagram id=\"x\">not base64</diagram></mxfile>").is_err());
        assert!(parse_mxgraph("<mxGraphModel><root><mxCell id=\"0\"/></root></mxGraphModel>").is_err());
    }

    #[test]
    fn decode_plain_and_compressed_drawio_files() {
        let plain = SIMPLE.as_bytes();
        let decoded = decode_drawio_file(plain).unwrap();
        assert_eq!(decoded, SIMPLE);

        let payload = compress_diagram(SIMPLE);
        let file = format!(
            r#"<mxfile host="app.diagrams.net"><diagram id="page-1" name="Page-1">{payload}</diagram></mxfile>"#
        );
        let decoded = decode_drawio_file(file.as_bytes()).unwrap();
        assert!(decoded.contains("<mxGraphModel"));
        assert_eq!(decoded.trim(), SIMPLE);

        // parse_mxgraph also handles the compressed mxfile wrapper directly.
        let diagram = parse_mxgraph(&file).unwrap();
        assert_eq!(diagram.vertices.len(), 2);
        assert_eq!(diagram.edges.len(), 1);

        assert!(decode_drawio_file(b"").is_err());
        assert!(decode_drawio_file(b"   \n").is_err());
        assert_eq!(decode_drawio_file(b"not xml").unwrap(), "not xml");
    }

    #[test]
    fn decode_rejects_oversized_input() {
        let huge = vec![b'a'; MAX_DRAWIO_BYTES + 1];
        assert!(decode_drawio_file(&huge).is_err());
    }

    static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn diagram_cache_hit_returns_same_arc() {
        let _guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let xml = format!("{SIMPLE}<!-- cache-{} -->", 42);
        let first = diagram_for(&xml).unwrap();
        let second = diagram_for(&xml).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        // Errors are cached as errors (not dropped, not mistaken for success).
        let bad = "<mxGraphModel><root><!-- cache-error -->";
        let err_a = diagram_for(bad).unwrap_err();
        let err_b = diagram_for(bad).unwrap_err();
        assert_eq!(err_a, err_b);
        assert!(!err_a.is_empty());
    }

    #[test]
    fn diagram_cache_evicts_oldest_entry_and_stays_capped() {
        let _guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut first_arc = None;
        let mut last_xml = String::new();
        let mut last_arc = None;
        for index in 0..(DIAGRAM_CACHE_CAP + 8) {
            let xml = format!("{SIMPLE}<!-- fifo-{index} -->");
            let arc = diagram_for(&xml).unwrap();
            if index == 0 {
                first_arc = Some(Arc::clone(&arc));
            }
            last_xml = xml;
            last_arc = Some(arc);
        }
        // The cap holds: inserting 40 diagrams never exceeds 32 entries and
        // never clears the whole map.
        assert!(diagram_cache_len() <= DIAGRAM_CACHE_CAP);
        assert_eq!(diagram_cache_len(), DIAGRAM_CACHE_CAP);
        // The newest entry is still a cache hit...
        let again = diagram_for(&last_xml).unwrap();
        assert!(Arc::ptr_eq(&again, last_arc.as_ref().unwrap()));
        // ...while the oldest was evicted FIFO, so it parses into a fresh Arc.
        let oldest_xml = format!("{SIMPLE}<!-- fifo-0 -->");
        let reread = diagram_for(&oldest_xml).unwrap();
        assert!(!Arc::ptr_eq(&reread, first_arc.as_ref().unwrap()));
        assert!(diagram_cache_len() <= DIAGRAM_CACHE_CAP);
    }

    #[test]
    fn oversized_block_shows_preview_and_keeps_content_untouched() {
        let big = format!(
            "<mxGraphModel><root><!-- {} --></root></mxGraphModel>",
            "ф".repeat(MAX_RENDER_BYTES) // 2 bytes per char → well over the cap
        );
        assert!(big.len() > MAX_RENDER_BYTES);
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 800.0))),
            ..Default::default()
        };
        let mut block = json!({
            "id": "blk-huge",
            "type": "drawio",
            "data": {"content": big.clone(), "zoom": 100, "caption": "", "source_name": "huge.drawio"}
        });
        let mut changed = true;
        let mut out = ctx.run_pass(raw, |ctx| {
            egui::Area::new(egui::Id::new("drawio-huge-test"))
                .fixed_pos(pos2(0.0, 0.0))
                .show(ctx, |ui| {
                    changed = draw_drawio_block(ui, &mut block, Locale::En);
                });
        });
        out.textures_delta.clear();
        assert!(!changed, "oversized preview is read-only");
        assert_eq!(
            block["data"]["content"].as_str(),
            Some(big.as_str()),
            "stored content must be untouched"
        );
    }

    #[test]
    fn block_renders_headlessly_in_empty_edit_and_paint_modes() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 800.0))),
            ..Default::default()
        };
        let mut out = ctx.run_pass(raw, |ctx| {
            egui::Area::new(egui::Id::new("drawio-test"))
                .fixed_pos(pos2(0.0, 0.0))
                .show(ctx, |ui| {
                    let mut empty = json!({
                        "id": "blk-empty",
                        "type": "drawio",
                        "data": {"content": "", "zoom": 100, "caption": "", "source_name": ""}
                    });
                    assert!(!draw_drawio_block(ui, &mut empty, Locale::En));

                    let mut painted = json!({
                        "id": "blk-painted",
                        "type": "drawio",
                        "data": {"content": SIMPLE, "zoom": 100, "caption": "", "source_name": "flow.drawio"}
                    });
                    assert!(!draw_drawio_block(ui, &mut painted, Locale::En));

                    let mut broken = json!({
                        "id": "blk-broken",
                        "type": "drawio",
                        "data": {"content": "<mxGraphModel><root>", "zoom": 100, "caption": "", "source_name": ""}
                    });
                    assert!(!draw_drawio_block(ui, &mut broken, Locale::En));
                });
        });
        out.textures_delta.clear();
    }
}
