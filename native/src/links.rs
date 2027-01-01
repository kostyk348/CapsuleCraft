//! `[[Wiki links]]`: parsing, resolution, backlinks and the ranges the editor
//! uses to paint links differently from prose.
//!
//! The syntax is deliberately tiny and lives in the page text itself — no extra
//! header, no side table — so a link survives any editor that keeps the body
//! text intact. A link target is the page *subject* (case-insensitive, trimmed)
//! or, when the author needs to be exact, the Message-ID in angle brackets:
//! `[[<alpha@vault.local>]]`.

use serde_json::Value;

use crate::mime::Capsule;
use crate::theme;

/// One `[[…]]` occurrence: byte range of the whole marker plus its target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    pub start: usize,
    pub end: usize,
    pub target: String,
}

/// Rich inline markdown token kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineKind {
    BoldItalic,
    Bold,
    Italic,
    Code,
    WikiLink,
    ExternalLink { label_len: usize },
    /// `~~text~~` or `<s>`/`<del>` — strikethrough.
    Strike,
    /// `==text==` or `<mark>` — highlighter marker.
    Highlight,
    /// `++text++` or `<u>` — underline.
    Underline,
    /// `^text^` or `<sup>` — superscript.
    Superscript,
    /// `<sub>` — subscript.
    Subscript,
    /// `![alt](cid:…)` — inline image (alt text is shown, HTML renderers get
    /// the real `<img>`).
    Image { alt_len: usize },
}

/// HTML-like inline tags the editor understands on top of Markdown tokens.
/// Each entry is `(open, close, kind)`; the inner text may nest other styles.
const INLINE_TAGS: [(&str, &str, InlineKind); 11] = [
    ("<strong>", "</strong>", InlineKind::Bold),
    ("<b>", "</b>", InlineKind::Bold),
    ("<em>", "</em>", InlineKind::Italic),
    ("<i>", "</i>", InlineKind::Italic),
    ("<u>", "</u>", InlineKind::Underline),
    ("<del>", "</del>", InlineKind::Strike),
    ("<s>", "</s>", InlineKind::Strike),
    ("<mark>", "</mark>", InlineKind::Highlight),
    ("<code>", "</code>", InlineKind::Code),
    ("<sup>", "</sup>", InlineKind::Superscript),
    ("<sub>", "</sub>", InlineKind::Subscript),
];

/// One parsed inline formatting token: byte range, delimiter lengths, and token kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSpan {
    pub start: usize,
    pub end: usize,
    pub delim_start_len: usize,
    pub delim_end_len: usize,
    pub kind: InlineKind,
}

/// Find every rich inline formatting span in `text` (bold+italic, bold, italic, code, wikilinks, urls).
pub fn inline_spans(text: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let tail = &text[i..];

        // 0. Inline image: ![alt](target) — the alt text is styled, the raw
        // syntax stays ghosted in the editor / stripped in the clean view.
        if bytes[i] == b'!' && text[i..].starts_with("![") {
            if let Some(mid) = text[i + 2..].find("](") {
                let alt_len = mid;
                let close_start = i + 2 + mid + 2;
                if let Some(close) = text[close_start..].find(')') {
                    let end = close_start + close + 1;
                    let alt = &text[i + 2..i + 2 + alt_len];
                    let target = &text[close_start..end - 1];
                    if !alt.is_empty()
                        && !alt.contains('\n')
                        && !target.trim().is_empty()
                        && !target.contains('\n')
                    {
                        spans.push(InlineSpan {
                            start: i,
                            end,
                            delim_start_len: 2,
                            delim_end_len: end - (i + 2 + alt_len),
                            kind: InlineKind::Image { alt_len },
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }

        // 1. Wikilink: [[...]]
        if tail.starts_with("[[") {
            if let Some(close) = text[i + 2..].find("]]") {
                let end = i + 2 + close + 2;
                let raw = &text[i + 2..i + 2 + close];
                if !raw.contains('[') && !raw.contains(']') && !raw.trim().is_empty() {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 2,
                        delim_end_len: 2,
                        kind: InlineKind::WikiLink,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 1b. HTML-like tags: <b>, <i>, <u>, <s>/<del>, <mark>, <code>, <sup>, <sub>.
        if bytes[i] == b'<' {
            if let Some((open, close, kind)) = INLINE_TAGS
                .iter()
                .find(|(open, _, _)| tail.starts_with(open))
            {
                let inner_start = i + open.len();
                if let Some(rel) = text[inner_start..].find(close) {
                    let inner_end = inner_start + rel;
                    let end = inner_end + close.len();
                    let inner = &text[inner_start..inner_end];
                    if !inner.is_empty() && !inner.contains('\n') {
                        spans.push(InlineSpan {
                            start: i,
                            end,
                            delim_start_len: open.len(),
                            delim_end_len: close.len(),
                            kind: kind.clone(),
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }

        // 2. Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(close) = text[i + 1..].find('`') {
                let end = i + 1 + close + 1;
                let raw = &text[i + 1..i + 1 + close];
                if !raw.is_empty() && !raw.contains('\n') {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 1,
                        delim_end_len: 1,
                        kind: InlineKind::Code,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 3. External link: [label](url)
        if bytes[i] == b'[' {
            if let Some(close_bracket) = text[i + 1..].find(']') {
                let bracket_end = i + 1 + close_bracket;
                if bracket_end + 1 < len && bytes[bracket_end + 1] == b'(' {
                    if let Some(close_paren) = text[bracket_end + 2..].find(')') {
                        let end = bracket_end + 2 + close_paren + 1;
                        let label = &text[i + 1..bracket_end];
                        let url = &text[bracket_end + 2..end - 1];
                        if !label.is_empty() && !url.contains('\n') && !label.contains('\n') {
                            spans.push(InlineSpan {
                                start: i,
                                end,
                                delim_start_len: 1,
                                delim_end_len: end - bracket_end, // covers `](url)`
                                kind: InlineKind::ExternalLink {
                                    label_len: label.len(),
                                },
                            });
                            i = end;
                            continue;
                        }
                    }
                }
            }
        }

        // 4. Bold + Italic combined: **_..._** or _**...**_ or ***...***
        let (is_bi, close_pat) = if tail.starts_with("**_") {
            (true, "_**")
        } else if tail.starts_with("_**") {
            (true, "**_")
        } else if tail.starts_with("***") {
            (true, "***")
        } else {
            (false, "")
        };

        if is_bi {
            if let Some(close) = text[i + 3..].find(close_pat) {
                let end = i + 3 + close + 3;
                let inner = &text[i + 3..i + 3 + close];
                if !inner.is_empty() && !inner.trim().is_empty() && !inner.contains('\n') {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 3,
                        delim_end_len: 3,
                        kind: InlineKind::BoldItalic,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 5. Bold: **...**
        if tail.starts_with("**") {
            if let Some(close) = text[i + 2..].find("**") {
                let end = i + 2 + close + 2;
                let inner = &text[i + 2..i + 2 + close];
                if !inner.is_empty() && !inner.trim().is_empty() && !inner.contains('\n') {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 2,
                        delim_end_len: 2,
                        kind: InlineKind::Bold,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 5b. Strikethrough: ~~...~~
        if tail.starts_with("~~") {
            if let Some(close) = text[i + 2..].find("~~") {
                let end = i + 2 + close + 2;
                let inner = &text[i + 2..i + 2 + close];
                if !inner.is_empty() && !inner.trim().is_empty() && !inner.contains('\n') {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 2,
                        delim_end_len: 2,
                        kind: InlineKind::Strike,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 5c. Highlight: ==...==
        if tail.starts_with("==") {
            if let Some(close) = text[i + 2..].find("==") {
                let end = i + 2 + close + 2;
                let inner = &text[i + 2..i + 2 + close];
                if !inner.is_empty() && !inner.trim().is_empty() && !inner.contains('\n') {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 2,
                        delim_end_len: 2,
                        kind: InlineKind::Highlight,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 5d. Underline: ++...++
        if tail.starts_with("++") {
            if let Some(close) = text[i + 2..].find("++") {
                let end = i + 2 + close + 2;
                let inner = &text[i + 2..i + 2 + close];
                if !inner.is_empty() && !inner.trim().is_empty() && !inner.contains('\n') {
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        delim_start_len: 2,
                        delim_end_len: 2,
                        kind: InlineKind::Underline,
                    });
                    i = end;
                    continue;
                }
            }
        }

        // 5e. Superscript: ^...^ (tight, single line, no caret inside).
        if bytes[i] == b'^' {
            if i + 1 < len
                && bytes[i + 1] != b' '
                && bytes[i + 1] != b'^'
                && !tail.starts_with("^^")
            {
                if let Some(close) = text[i + 1..].find('^') {
                    let end = i + 1 + close + 1;
                    let inner = &text[i + 1..i + 1 + close];
                    if !inner.is_empty()
                        && !inner.ends_with(' ')
                        && !inner.contains('\n')
                        && !inner.contains('^')
                    {
                        spans.push(InlineSpan {
                            start: i,
                            end,
                            delim_start_len: 1,
                            delim_end_len: 1,
                            kind: InlineKind::Superscript,
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }

        // 6. Italic: _..._ or *...*
        if bytes[i] == b'_' || bytes[i] == b'*' {
            let marker_char = bytes[i] as char;
            if i + 1 < len
                && bytes[i + 1] != b' '
                && bytes[i + 1] != b'\t'
                && bytes[i + 1] != bytes[i]
            {
                if let Some(close) = text[i + 1..].find(marker_char) {
                    let end = i + 1 + close + 1;
                    let inner = &text[i + 1..i + 1 + close];
                    if !inner.is_empty()
                        && !inner.ends_with(' ')
                        && !inner.contains('\n')
                        && !inner.contains(marker_char)
                    {
                        spans.push(InlineSpan {
                            start: i,
                            end,
                            delim_start_len: 1,
                            delim_end_len: 1,
                            kind: InlineKind::Italic,
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }

        // Advance to next UTF-8 character boundary
        let char_len = text[i..].chars().next().map_or(1, |c| c.len_utf8());
        i += char_len;
    }

    spans
}

/// Find every `[[target]]` span in `text`.
///
/// Unclosed `[[`, empty `[[ ]]` and nested brackets are ignored: a half-typed
/// link must not make the editor highlight everything after it.
pub fn spans(text: &str) -> Vec<LinkSpan> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(open) = text[cursor..].find("[[") {
        let start = cursor + open;
        let inner_start = start + 2;
        let Some(close) = text[inner_start..].find("]]") else {
            break;
        };
        let end = inner_start + close + 2;
        let raw = &text[inner_start..inner_start + close];
        if !raw.contains('[') && !raw.contains(']') {
            let target = raw.trim();
            if !target.is_empty() {
                out.push(LinkSpan {
                    start,
                    end,
                    target: target.to_string(),
                });
            }
        }
        cursor = end;
        if cursor >= bytes.len() {
            break;
        }
    }
    out
}

/// Unique targets in order of first appearance.
pub fn targets(text: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for span in spans(text) {
        if !seen
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&span.target))
        {
            seen.push(span.target);
        }
    }
    seen
}

/// Everything a page says, as one string, for link scanning.
///
/// Structural keys (`id`, `type`) are skipped; every other string in a block's
/// `data` counts, including todo item text and callout bodies. Keeping this in
/// one place means a new block type is link-aware without touching the parser.
pub fn page_text(capsule: &Capsule) -> String {
    let mut text = String::new();
    text.push_str(&capsule.subject);
    text.push('\n');
    for block in &capsule.blocks {
        if let Some(data) = block.get("data") {
            collect_strings(data, &mut text);
        }
    }
    text
}

/// Approximate body word count of a page (the subject is excluded): every
/// whitespace-separated token across all block data strings. Drives the
/// «N слов» indicator next to the block count in the page meta line.
pub fn word_count(capsule: &Capsule) -> usize {
    let mut text = String::new();
    for block in &capsule.blocks {
        if let Some(data) = block.get("data") {
            collect_prose(data, &mut text);
        }
    }
    text.split_whitespace().count()
}

/// Block keys that carry structure, not prose — skipped by [`word_count`]
/// so a code block's `"language":"rust"` or a todo item's `"id"` don't
/// inflate the counter.
const NON_PROSE_KEYS: [&str; 5] = ["id", "language", "url", "src", "cid"];

fn collect_prose(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push_str(text);
            out.push('\n');
        }
        Value::Array(items) => {
            for item in items {
                collect_prose(item, out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                if NON_PROSE_KEYS.contains(&key.as_str()) {
                    continue;
                }
                collect_prose(item, out);
            }
        }
        _ => {}
    }
}

fn collect_strings(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push_str(text);
            out.push('\n');
        }
        Value::Array(items) => {
            for item in items {
                collect_strings(item, out);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                if key == "id" || key == "type" {
                    continue;
                }
                collect_strings(value, out);
            }
        }
        _ => {}
    }
}

/// Links written on a page, in document order.
pub fn page_targets(capsule: &Capsule) -> Vec<String> {
    targets(&page_text(capsule))
}

/// Compare titles the way a human would: case- and whitespace-insensitive.
pub fn normalise(title: &str) -> String {
    title
        .trim()
        .trim_matches(|ch| ch == '<' || ch == '>')
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Resolve a link target to a page index. Message-ID links win over titles,
/// because a title can be renamed while the id cannot.
pub fn resolve(target: &str, capsules: &[Capsule]) -> Option<usize> {
    let wanted = normalise(target);
    if wanted.is_empty() {
        return None;
    }
    if let Some(index) = capsules
        .iter()
        .position(|capsule| normalise(&capsule.message_id) == wanted)
    {
        return Some(index);
    }
    capsules
        .iter()
        .position(|capsule| normalise(&capsule.subject) == wanted)
}

/// Pages that link to `index`, excluding the page itself. Sorted by subject so
/// the list does not shuffle when a page is edited.
pub fn backlinks(capsules: &[Capsule], index: usize) -> Vec<usize> {
    let Some(target) = capsules.get(index) else {
        return Vec::new();
    };
    let subject = normalise(&target.subject);
    let id = normalise(&target.message_id);
    let mut found: Vec<usize> = capsules
        .iter()
        .enumerate()
        .filter(|(other, capsule)| {
            *other != index
                && page_targets(capsule)
                    .iter()
                    .any(|link| normalise(link) == subject || normalise(link) == id)
        })
        .map(|(other, _)| other)
        .collect();
    found.sort_by(|a, b| {
        capsules[*a]
            .subject
            .to_lowercase()
            .cmp(&capsules[*b].subject.to_lowercase())
    });
    found
}

/// Inline style accumulated while walking (possibly nested) spans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    highlight: bool,
    underline: bool,
    sup: bool,
    sub: bool,
}

impl InlineStyle {
    fn apply(self, kind: &InlineKind) -> InlineStyle {
        let mut next = self;
        match kind {
            InlineKind::Bold => next.bold = true,
            InlineKind::Italic => next.italic = true,
            InlineKind::BoldItalic => {
                next.bold = true;
                next.italic = true;
            }
            InlineKind::Code => next.code = true,
            InlineKind::Strike => next.strike = true,
            InlineKind::Highlight => next.highlight = true,
            InlineKind::Underline => next.underline = true,
            InlineKind::Superscript => next.sup = true,
            InlineKind::Subscript => next.sub = true,
            InlineKind::WikiLink
            | InlineKind::ExternalLink { .. }
            | InlineKind::Image { .. } => {}
        }
        next
    }
}

/// Background for `==highlight==` / `<mark>`. Tinted warmly in both themes so
/// the marked words read as a highlighter pass, not as selection.
fn highlight_fill() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(250, 204, 21, 72)
}

fn styled_format(size: f32, style: InlineStyle) -> egui::TextFormat {
    let mut font_size = size;
    if style.sup || style.sub {
        font_size = size * 0.78;
    }
    let font = if style.code {
        egui::FontId::new(font_size * 0.9, theme::mono())
    } else if style.bold {
        egui::FontId::new(font_size, theme::semibold())
    } else {
        egui::FontId::new(font_size, egui::FontFamily::Proportional)
    };
    let color = if style.code {
        theme::accent_ink()
    } else {
        theme::ink()
    };
    let mut format = egui::TextFormat {
        font_id: font,
        color,
        ..Default::default()
    };
    format.italics = style.italic;
    if style.code {
        format.background = theme::sunken();
    }
    if style.highlight {
        format.background = highlight_fill();
    }
    if style.underline {
        format.underline = egui::Stroke::new(1.2, color);
    }
    if style.strike {
        format.strikethrough = egui::Stroke::new(1.2, color);
    }
    if style.sup {
        // Raised text: a smaller font aligned to the top of the row.
        format.valign = egui::Align::TOP;
    } else if style.sub {
        format.valign = egui::Align::BOTTOM;
    }
    format
}

fn link_format(size: f32) -> egui::TextFormat {
    egui::TextFormat {
        font_id: egui::FontId::new(size, egui::FontFamily::Proportional),
        color: theme::accent_ink(),
        underline: egui::Stroke::new(1.0, theme::accent()),
        ..Default::default()
    }
}

fn ghost_format(size: f32, color: egui::Color32) -> egui::TextFormat {
    egui::TextFormat {
        font_id: egui::FontId::new(size * 0.86, theme::mono()),
        color,
        ..Default::default()
    }
}

/// Append `text` to `job`, styled by `style`, scanning nested inline markers.
/// With `ghost == true` every delimiter is emitted verbatim (the editor's
/// Typora-style view: total characters == input bytes); with `ghost == false`
/// delimiters vanish and only styled content remains.
fn append_inline(
    job: &mut egui::text::LayoutJob,
    text: &str,
    size: f32,
    style: InlineStyle,
    ghost: bool,
) {
    let ghost_color = theme::fade(theme::faint(), 0.25);
    let link_ghost = theme::fade(theme::accent(), 0.25);
    let url_ghost = theme::fade(theme::faint(), 0.3);
    let mut cursor = 0usize;

    for span in inline_spans(text) {
        if span.start > cursor {
            job.append(&text[cursor..span.start], 0.0, styled_format(size, style));
        }
        let open = &text[span.start..span.start + span.delim_start_len];
        let inner = &text[span.start + span.delim_start_len..span.end - span.delim_end_len];
        let close = &text[span.end - span.delim_end_len..span.end];

        match &span.kind {
            InlineKind::WikiLink => {
                if ghost {
                    job.append(open, 0.0, ghost_format(size, link_ghost));
                }
                job.append(inner, 0.0, link_format(size));
                if ghost {
                    job.append(close, 0.0, ghost_format(size, link_ghost));
                }
            }
            InlineKind::ExternalLink { .. } => {
                if ghost {
                    job.append(open, 0.0, ghost_format(size, ghost_color));
                }
                job.append(inner, 0.0, link_format(size));
                if ghost {
                    // `](url)` stays as one quiet mono chunk.
                    job.append(close, 0.0, ghost_format(size, url_ghost));
                }
            }
            InlineKind::Code => {
                let inner_style = style.apply(&span.kind);
                if ghost {
                    job.append(open, 0.0, ghost_format(size, ghost_color));
                }
                job.append(inner, 0.0, styled_format(size, inner_style));
                if ghost {
                    job.append(close, 0.0, ghost_format(size, ghost_color));
                }
            }
            InlineKind::Image { .. } => {
                if ghost {
                    job.append(open, 0.0, ghost_format(size, ghost_color));
                    job.append(inner, 0.0, link_format(size));
                    job.append(close, 0.0, ghost_format(size, url_ghost));
                } else {
                    job.append("🖼 ", 0.0, styled_format(size, style));
                    job.append(inner, 0.0, link_format(size));
                }
            }
            _ => {
                let inner_style = style.apply(&span.kind);
                if ghost {
                    job.append(open, 0.0, ghost_format(size, ghost_color));
                }
                // Inner text can hold nested styles (`**bold _italic_**`).
                append_inline(job, inner, size, inner_style, ghost);
                if ghost {
                    job.append(close, 0.0, ghost_format(size, ghost_color));
                }
            }
        }
        cursor = span.end;
    }
    if cursor < text.len() || text.is_empty() {
        job.append(&text[cursor..], 0.0, styled_format(size, style));
    }
}

/// Create a LayoutJob with inline formatting tokens (bold, italic, code,
/// wikilinks, urls, strike, highlight, underline, ^sup^, `<sub>` and the
/// HTML-like tags) formatted in place with ghosted delimiters. The total job
/// text always equals `text` byte-for-byte, so the `TextEdit` cursor mapping
/// stays exact.
pub fn layout_job(text: &str, size: f32, wrap: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    append_inline(&mut job, text, size, InlineStyle::default(), true);
    job
}

/// Lay out paragraph text with inline formatting tokens formatted in place.
/// Used as the `TextEdit` layouter: delimiters are styled in a quiet ghost
/// color, while formatted content is styled visually (Typora-style preview).
pub fn layout(ui: &egui::Ui, text: &str, size: f32, wrap: f32) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_job(layout_job(text, size, wrap))
}

/// Create a clean LayoutJob with 0% raw delimiters: `**bold**`, `_italic_`,
/// `` `code` ``, `[[wiki]]`, `[label](url)`, `~~strike~~`, `==mark==`,
/// `++underline++`, `^sup^` and `<u>…</u>`-style tags are stripped entirely,
/// leaving only the formatted content for emails, callouts and read-only views.
pub fn layout_clean_job(text: &str, size: f32, wrap: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    append_inline(&mut job, text, size, InlineStyle::default(), false);
    job
}

/// Clean reading/viewing layout with 0% raw delimiters.
pub fn layout_clean(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    wrap: f32,
) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_job(layout_clean_job(text, size, wrap))
}


fn plain(font: &egui::FontId) -> egui::TextFormat {
    egui::TextFormat {
        font_id: font.clone(),
        color: theme::ink(),
        ..Default::default()
    }
}

/// Rewrite every `[[old title]]` in these blocks to `[[new title]]`.
///
/// Renaming a page must not silently break the links that point at it. The
/// match is the same case/whitespace-insensitive comparison used for
/// resolution; the replacement keeps the author's brackets and nothing else.
/// Returns the number of links rewritten.
pub fn rewrite_targets(blocks: &mut [Value], old: &str, new: &str) -> usize {
    let old_norm = normalise(old);
    if old_norm.is_empty() || normalise(new).is_empty() || normalise(new) == old_norm {
        return 0;
    }
    let mut count = 0;
    for block in blocks.iter_mut() {
        if let Some(data) = block.get_mut("data") {
            count += rewrite_value(data, &old_norm, new);
        }
    }
    count
}

fn rewrite_value(value: &mut Value, old_norm: &str, new: &str) -> usize {
    match value {
        Value::String(text) => {
            let (rewritten, count) = rewrite_text(text, old_norm, new);
            if count > 0 {
                *text = rewritten;
            }
            count
        }
        Value::Array(items) => items
            .iter_mut()
            .map(|item| rewrite_value(item, old_norm, new))
            .sum(),
        Value::Object(map) => map
            .iter_mut()
            .filter(|(key, _)| key.as_str() != "id" && key.as_str() != "type")
            .map(|(_, value)| rewrite_value(value, old_norm, new))
            .sum(),
        _ => 0,
    }
}

fn rewrite_text(text: &str, old_norm: &str, new: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut count = 0usize;
    for span in spans(text) {
        if normalise(&span.target) != old_norm {
            continue;
        }
        out.push_str(&text[cursor..span.start]);
        out.push_str("[[");
        out.push_str(new);
        out.push_str("]]");
        cursor = span.end;
        count += 1;
    }
    if count == 0 {
        return (text.to_string(), 0);
    }
    out.push_str(&text[cursor..]);
    (out, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_count_ignores_subject_and_counts_block_text() {
        let capsule = Capsule {
            message_id: "<w@vault.local>".into(),
            subject: "Tiny page".into(),
            from: String::new(),
            to: String::new(),
            date: String::new(),
            timestamp: 0,
            in_reply_to: None,
            parent_id: None,
            references: Vec::new(),
            tags: Vec::new(),
            status: "Active".into(),
            file_name: "tiny.eml".into(),
            blocks: serde_json::json!([
                {"id":"b1","type":"paragraph","data":{"text":"one two three"}},
                {"id":"b2","type":"todo_list","data":{"items":[
                    {"id":"t1","text":"four five","done":false}
                ]}},
                {"id":"b3","type":"code","data":{"language":"rust","code":"let x = 1;"}}
            ])
            .as_array()
            .cloned()
            .unwrap_or_default(),
            page_canvas: None,
            attachments: Vec::new(),
            native: true,
            parse_note: None,
            plain_body: None,
            html_body: None,
            raw_eml: None,
        };
        // 3 (paragraph) + 2 (todo item) + 4 code tokens; the subject "Tiny
        // page", the item ids and the code `language` must not leak in.
        assert_eq!(word_count(&capsule), 9);
    }

    #[test]
    fn word_count_of_empty_page_is_zero() {
        let capsule = Capsule {
            message_id: "<e@vault.local>".into(),
            subject: "Empty".into(),
            from: String::new(),
            to: String::new(),
            date: String::new(),
            timestamp: 0,
            in_reply_to: None,
            parent_id: None,
            references: Vec::new(),
            tags: Vec::new(),
            status: "Active".into(),
            file_name: "empty.eml".into(),
            blocks: Vec::new(),
            page_canvas: None,
            attachments: Vec::new(),
            native: true,
            parse_note: None,
            plain_body: None,
            html_body: None,
            raw_eml: None,
        };
        assert_eq!(word_count(&capsule), 0);
    }

    #[test]
    fn finds_simple_spans() {
        let found = spans("see [[Alpha]] and [[ Beta ]].");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].target, "Alpha");
        assert_eq!(found[1].target, "Beta");
        assert_eq!(
            &"see [[Alpha]] and [[ Beta ]]."[found[1].start..found[1].end],
            "[[ Beta ]]"
        );
    }

    #[test]
    fn ignores_unfinished_and_empty_links() {
        assert!(spans("[[ unclosed").is_empty());
        assert!(spans("[[   ]]").is_empty());
        assert!(spans("[[a[b]]").is_empty());
        assert_eq!(spans("[[ok]] [[x]]").len(), 2);
    }

    #[test]
    fn targets_are_unique_and_ordered() {
        assert_eq!(
            targets("[[b]] then [[A]] then [[b]]"),
            vec!["b".to_string(), "A".to_string()]
        );
    }

    fn capsule(id: &str, subject: &str, body: &str) -> Capsule {
        let mut capsule = Capsule::blank(id.to_string(), format!("{id}.eml"), subject.to_string());
        capsule.blocks = vec![serde_json::json!({
            "id": "paragraph-1",
            "type": "paragraph",
            "data": { "text": body }
        })];
        capsule
    }

    #[test]
    fn resolves_titles_case_insensitively() {
        let capsules = vec![
            capsule("<a@v>", "Memory map", ""),
            capsule("<b@v>", "Zero DB", ""),
        ];
        assert_eq!(resolve("  memory MAP ", &capsules), Some(0));
        assert_eq!(resolve("zero db", &capsules), Some(1));
        assert_eq!(resolve("missing", &capsules), None);
    }

    #[test]
    fn resolves_message_ids_exactly() {
        let capsules = vec![capsule("<a@v>", "Renamed page", "")];
        assert_eq!(resolve("<a@v>", &capsules), Some(0));
        assert_eq!(resolve("a@v", &capsules), Some(0));
    }

    #[test]
    fn backlinks_point_at_the_linking_pages() {
        let capsules = vec![
            capsule("<a@v>", "Alpha", "links to [[Gamma]]"),
            capsule("<b@v>", "Beta", "also [[gamma]] and [[Alpha]]"),
            capsule("<c@v>", "Gamma", "self [[Gamma]]"),
        ];
        // Alpha is linked from Beta only; Gamma is linked from Alpha, Beta and
        // never from itself.
        assert_eq!(backlinks(&capsules, 0), vec![1]);
        assert_eq!(backlinks(&capsules, 2), vec![0, 1]);
    }

    #[test]
    fn page_text_covers_nested_block_data() {
        let mut capsule = Capsule::blank("<x@v>".into(), "x.eml".into(), "Notes".into());
        capsule.blocks = vec![serde_json::json!({
            "id": "todo-1",
            "type": "todo_list",
            "data": {
                "title": "Work",
                "items": [{ "id": "item-1", "text": "read [[Alpha]]" }]
            }
        })];
        assert_eq!(page_targets(&capsule), vec!["Alpha".to_string()]);
    }

    fn paragraph(text: &str) -> Value {
        serde_json::json!({
            "id": "paragraph-1",
            "type": "paragraph",
            "data": { "text": text }
        })
    }

    #[test]
    fn rewrite_updates_matching_links_only() {
        let mut blocks = vec![
            paragraph("see [[Old Title]] and [[Other]] and [[old title]]"),
            serde_json::json!({
                "id": "todo-1",
                "type": "todo_list",
                "data": { "items": [{ "id": "i", "text": "finish [[OLD TITLE]]" }] }
            }),
        ];
        let count = rewrite_targets(&mut blocks, "old title", "New Title");
        assert_eq!(count, 3);
        assert_eq!(
            blocks[0]["data"]["text"].as_str().unwrap(),
            "see [[New Title]] and [[Other]] and [[New Title]]"
        );
        assert_eq!(
            blocks[1]["data"]["items"][0]["text"].as_str().unwrap(),
            "finish [[New Title]]"
        );
    }

    #[test]
    fn rewrite_ignores_same_or_empty_titles() {
        let mut blocks = vec![paragraph("[[Alpha]]")];
        assert_eq!(rewrite_targets(&mut blocks, "Alpha", " alpha "), 0);
        assert_eq!(rewrite_targets(&mut blocks, "Alpha", "   "), 0);
        assert_eq!(blocks[0]["data"]["text"].as_str().unwrap(), "[[Alpha]]");
    }

    #[test]
    fn rewrite_keeps_surrounding_prose() {
        let mut blocks = vec![paragraph("before [[A]] after [[B]] tail")];
        assert_eq!(rewrite_targets(&mut blocks, "A", "C"), 1);
        assert_eq!(
            blocks[0]["data"]["text"].as_str().unwrap(),
            "before [[C]] after [[B]] tail"
        );
    }

    #[test]
    fn renaming_keeps_backlinks_alive() {
        let mut capsules = vec![
            capsule("<a@v>", "Old", ""),
            capsule("<b@v>", "Other", "points at [[Old]]"),
        ];
        assert_eq!(backlinks(&capsules, 0), vec![1]);
        // Rename the page, then rewrite the links that pointed at the old title.
        capsules[0].subject = "Fresh".to_string();
        assert_eq!(rewrite_targets(&mut capsules[1].blocks, "Old", "Fresh"), 1);
        assert_eq!(page_targets(&capsules[1]), vec!["Fresh".to_string()]);
        assert_eq!(backlinks(&capsules, 0), vec![1]);
        assert_eq!(resolve("fresh", &capsules), Some(0));
        assert_eq!(resolve("old", &capsules), None);
    }

    #[test]
    fn test_inline_spans_detection() {
        let text = "Text with **bold**, _italic_, `code`, [[wiki]] and [site](https://test.com).";
        let spans = inline_spans(text);
        assert_eq!(spans.len(), 5);

        assert_eq!(spans[0].kind, InlineKind::Bold);
        assert_eq!(&text[spans[0].start..spans[0].end], "**bold**");

        assert_eq!(spans[1].kind, InlineKind::Italic);
        assert_eq!(&text[spans[1].start..spans[1].end], "_italic_");

        assert_eq!(spans[2].kind, InlineKind::Code);
        assert_eq!(&text[spans[2].start..spans[2].end], "`code`");

        assert_eq!(spans[3].kind, InlineKind::WikiLink);
        assert_eq!(&text[spans[3].start..spans[3].end], "[[wiki]]");

        assert!(matches!(spans[4].kind, InlineKind::ExternalLink { .. }));
        assert_eq!(
            &text[spans[4].start..spans[4].end],
            "[site](https://test.com)"
        );
    }

    #[test]
    fn test_inline_spans_combined_bold_italic() {
        let text = "Combo: **_bold italic_** and _**italic bold**_ and ***three***.";
        let spans = inline_spans(text);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].kind, InlineKind::BoldItalic);
        assert_eq!(&text[spans[0].start..spans[0].end], "**_bold italic_**");

        assert_eq!(spans[1].kind, InlineKind::BoldItalic);
        assert_eq!(&text[spans[1].start..spans[1].end], "_**italic bold**_");

        assert_eq!(spans[2].kind, InlineKind::BoldItalic);
        assert_eq!(&text[spans[2].start..spans[2].end], "***three***");
    }

    #[test]
    fn test_inline_spans_cyrillic() {
        let text = "Пишите **жирный** текст, _курсив_ и `код`.";
        let spans = inline_spans(text);
        assert_eq!(spans.len(), 3);
        assert_eq!(&text[spans[0].start..spans[0].end], "**жирный**");
        assert_eq!(&text[spans[1].start..spans[1].end], "_курсив_");
        assert_eq!(&text[spans[2].start..spans[2].end], "`код`");
    }

    #[test]
    fn test_layout_clean_no_raw_tags() {
        let text =
            "Hello **bold** and _italic_ and `code` and [[WikiLink]] and [link](https://test.com)!";
        let job = layout_clean_job(text, 14.0, 500.0);
        let rendered = &job.text;
        assert_eq!(
            rendered,
            "Hello bold and italic and code and WikiLink and link!"
        );
        assert!(!rendered.contains("**"));
        assert!(!rendered.contains('`'));
        assert!(!rendered.contains("[["));
        assert!(!rendered.contains("]]"));
        assert!(!rendered.contains("https://"));
    }

    #[test]
    fn new_markup_kinds_and_html_like_tags_are_detected() {
        let text = "~~old~~ ==mark== ++under++ x^2^ <u>u</u> <mark>m</mark> <sub>i</sub> <sup>p</sup> <b>b</b>";
        let spans = inline_spans(text);
        let kinds: Vec<InlineKind> = spans.iter().map(|s| s.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                InlineKind::Strike,
                InlineKind::Highlight,
                InlineKind::Underline,
                InlineKind::Superscript,
                InlineKind::Underline,
                InlineKind::Highlight,
                InlineKind::Subscript,
                InlineKind::Superscript,
                InlineKind::Bold,
            ]
        );
        let strike = &spans[0];
        assert_eq!(&text[strike.start..strike.end], "~~old~~");
        assert_eq!(strike.delim_start_len, 2);
        let html_u = &spans[4];
        assert_eq!(&text[html_u.start..html_u.end], "<u>u</u>");
        assert_eq!(html_u.delim_start_len, 3);
        assert_eq!(html_u.delim_end_len, 4);
    }

    #[test]
    fn clean_layout_strips_new_markers_and_tags() {
        let text = "a ~~old~~ ==new== ++u++ H^2^ <u>x</u> <sub>i</sub> <mark>m</mark> <b>b</b>";
        let job = layout_clean_job(text, 14.0, 500.0);
        assert_eq!(job.text, "a old new u H2 x i m b");
        for marker in ["~~", "==", "++", "<u>", "</u>", "<mark>", "<b>", "^"] {
            assert!(!job.text.contains(marker), "clean text leaked {marker}");
        }
    }

    #[test]
    fn editor_layout_keeps_every_byte_for_cursor_mapping() {
        for text in [
            "plain paragraph",
            "**bold _nested italic_** tail",
            "~~strike~~ ==mark== ++under++ H^2^",
            "<u>tag</u> <b>bold</b> [[Wiki]] [l](https://x.test)",
            "",
        ] {
            let job = layout_job(text, 14.0, 400.0);
            assert_eq!(job.text, text, "layout_job must not drop or add characters");
        }
    }

    #[test]
    fn nested_span_inside_bold_is_styled_bold_italic() {
        let job = layout_clean_job("**bold _and italic_**", 14.0, 500.0);
        assert_eq!(job.text, "bold and italic");
        // The inner "_and italic_" section is both italic and semibold.
        let section_text = |s: &egui::text::LayoutSection| {
            &job.text[s.byte_range.start.0..s.byte_range.end.0]
        };
        let italic_section = job
            .sections
            .iter()
            .find(|s| section_text(s) == "and italic")
            .expect("inner italic section");
        assert!(italic_section.format.italics);
        assert_eq!(italic_section.format.font_id.family, theme::semibold());
    }

    #[test]
    fn highlight_strike_and_underline_formats_have_visual_strokes() {
        let job = layout_clean_job("~~s~~ ==h== ++u++ ^p^", 14.0, 500.0);
        assert_eq!(job.text, "s h u p");
        let section_text = |s: &egui::text::LayoutSection| {
            &job.text[s.byte_range.start.0..s.byte_range.end.0]
        };
        let section = |needle: &str| {
            job.sections
                .iter()
                .find(|s| section_text(s) == needle)
                .unwrap()
        };
        assert_ne!(section("h").format.background, egui::Color32::TRANSPARENT);
        assert_ne!(section("s").format.strikethrough.width, 0.0);
        assert_ne!(section("u").format.underline.width, 0.0);
        assert_eq!(section("p").format.valign, egui::Align::TOP);
        assert!(section("p").format.font_id.size < 14.0);
    }

    #[test]
    fn inline_markdown_image_is_one_span_and_clean_text_keeps_alt() {
        let text = "see ![dot](cid:pic) here";
        let spans = inline_spans(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, InlineKind::Image { alt_len: 3 });
        assert_eq!(&text[spans[0].start..spans[0].end], "![dot](cid:pic)");
        assert_eq!(layout_job(text, 14.0, 400.0).text, text);
        assert_eq!(layout_clean_job(text, 14.0, 400.0).text, "see 🖼 dot here");
    }
}
