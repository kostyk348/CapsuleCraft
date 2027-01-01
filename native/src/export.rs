//! Markdown export for one page.
//!
//! The web app exports a standalone HTML dashboard; the native shell exports
//! plain Markdown so a capsule can be pasted into a README, a ticket or a
//! message without dragging the block model along. Unknown block types are
//! preserved as HTML comments instead of being dropped.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::mime::{block_type, Attachment, Capsule};

/// Render one page as Markdown.
pub fn page_markdown(capsule: &Capsule) -> String {
    let mut out = String::new();
    let title = if capsule.subject.trim().is_empty() {
        "Untitled"
    } else {
        capsule.subject.trim()
    };
    out.push_str("# ");
    out.push_str(title);
    out.push_str("\n\n");

    out.push_str(&format!("_{} · {}_", capsule.from, capsule.date));
    out.push_str("\n\n");

    if !capsule.tags.is_empty() {
        let tags: Vec<String> = capsule.tags.iter().map(|tag| format!("#{tag}")).collect();
        out.push_str(&tags.join(" "));
        out.push_str("\n\n");
    }

    for block in &capsule.blocks {
        render_block(block, &mut out);
    }

    if !capsule.attachments.is_empty() {
        out.push_str("## Attachments\n\n");
        for attachment in &capsule.attachments {
            out.push_str(&format!(
                "- `{}` — {} · {} bytes\n",
                attachment.name, attachment.mime_type, attachment.size_bytes
            ));
        }
        out.push('\n');
    }

    while out.ends_with("\n\n\n") {
        out.pop();
    }
    out
}

/// Render one page as a self-contained HTML document.
///
/// The output is a complete `<!DOCTYPE html>` document with an inline
/// stylesheet (neutral light/dark via `prefers-color-scheme`), no external
/// resources and UTF-8 metadata. Block text and attributes are HTML-escaped;
/// image attachments are embedded as `data:` URIs from `raw_b64`.
///
/// Math blocks are rendered as their escaped LaTeX source (`$…$` for inline,
/// `$$…$$` for display) — an honest fallback, not a typeset formula.
pub fn page_html(capsule: &Capsule) -> String {
    let title = if capsule.subject.trim().is_empty() {
        "Untitled"
    } else {
        capsule.subject.trim()
    };
    let title_html = html_escape(title);

    let mut body = String::new();
    for block in &capsule.blocks {
        render_html_block(block, &capsule.attachments, &mut body);
    }

    let header_html = render_page_header(capsule);
    let attachments_html = render_attachments_html(&capsule.attachments);

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title_html}</title>
<style>
{style}
</style>
</head>
<body>
<main class="page">
{header_html}{body}{attachments_html}</main>
</body>
</html>
"#,
        style = HTML_STYLE
    )
}

/// Render the shared page header (title, author/date meta, tags).
///
/// Used by both [`page_html`] and the static site generator so the two HTML
/// outputs never drift apart. Every field is HTML-escaped.
pub(crate) fn render_page_header(capsule: &Capsule) -> String {
    let title = if capsule.subject.trim().is_empty() {
        "Untitled"
    } else {
        capsule.subject.trim()
    };
    let title_html = html_escape(title);
    let from_html = html_escape(capsule.from.trim());
    let date_html = html_escape(capsule.date.trim());

    let mut tags_html = String::new();
    if !capsule.tags.is_empty() {
        tags_html.push_str("<p class=\"tags\">");
        for (index, tag) in capsule.tags.iter().enumerate() {
            if index > 0 {
                tags_html.push(' ');
            }
            tags_html.push_str("<span class=\"tag\">#");
            tags_html.push_str(&html_escape(tag));
            tags_html.push_str("</span>");
        }
        tags_html.push_str("</p>\n");
    }

    format!(
        "<header class=\"page-header\">\n<h1 class=\"doc-title\">{title_html}</h1>\n<p class=\"meta\"><span class=\"from\">{from_html}</span> · <span class=\"date\">{date_html}</span></p>\n{tags_html}</header>\n"
    )
}

/// Render the attachments section (image thumbnails as `data:` URIs, names,
/// MIME types and sizes). Returns an empty string when there are no
/// attachments. Shared by [`page_html`] and the static site generator.
pub(crate) fn render_attachments_html(attachments: &[Attachment]) -> String {
    let mut attachments_html = String::new();
    if attachments.is_empty() {
        return attachments_html;
    }
    attachments_html.push_str("<section class=\"attachments\">\n<h2>Attachments</h2>\n<ul>\n");
    for attachment in attachments {
        attachments_html.push_str("<li>");
        if attachment.mime_type.trim().to_ascii_lowercase().starts_with("image/") {
            if let Some(uri) = image_data_uri(attachment) {
                attachments_html.push_str(&format!(
                    "<img class=\"attachment-thumb\" src=\"{}\" alt=\"{}\"> ",
                    html_escape(&uri),
                    html_escape(&attachment.name)
                ));
            }
        }
        attachments_html.push_str(&format!(
            "<code>{}</code> — {} · {} bytes</li>\n",
            html_escape(&attachment.name),
            html_escape(attachment.mime_type.trim()),
            attachment.size_bytes
        ));
    }
    attachments_html.push_str("</ul>\n</section>\n");
    attachments_html
}

/// Inline stylesheet: neutral light/dark palette, readable prose, no external
/// URLs or `@import`.
const HTML_STYLE: &str = r##"
:root {
  color-scheme: light dark;
  --bg: #f4f5f7;
  --surface: #ffffff;
  --surface-2: #eef1f5;
  --ink: #1b2027;
  --muted: #5a6472;
  --faint: #8a94a3;
  --border: #dce1e8;
  --accent: #2f6fed;
  --accent-soft: #e8f0fe;
  --code-bg: #f0f2f6;
  --code-ink: #1b2027;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #0f1216;
    --surface: #171b21;
    --surface-2: #1e242c;
    --ink: #e6e9ee;
    --muted: #a8b2c0;
    --faint: #778291;
    --border: #2a323d;
    --accent: #7aa7ff;
    --accent-soft: #1b2740;
    --code-bg: #12171e;
    --code-ink: #dbe3ee;
  }
}
* { box-sizing: border-box; }
html { -webkit-text-size-adjust: 100%; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--ink);
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Noto Sans", sans-serif;
  font-size: 16px;
  line-height: 1.65;
}
.page {
  max-width: 840px;
  min-height: 100vh;
  margin: 0 auto;
  padding: 40px 28px 64px;
  background: var(--surface);
  border-left: 1px solid var(--border);
  border-right: 1px solid var(--border);
}
.page-header { margin-bottom: 28px; padding-bottom: 18px; border-bottom: 1px solid var(--border); }
.doc-title { margin: 0 0 10px; font-size: 2rem; line-height: 1.2; letter-spacing: -0.01em; }
.meta { margin: 0 0 8px; color: var(--muted); font-size: 0.9rem; }
.tags { margin: 0; display: flex; flex-wrap: wrap; gap: 6px; }
.tag {
  display: inline-block;
  padding: 1px 8px;
  border-radius: 999px;
  background: var(--accent-soft);
  color: var(--accent);
  font-size: 0.8rem;
  font-weight: 600;
}
h1, h2, h3 { margin: 1.6em 0 0.55em; line-height: 1.25; letter-spacing: -0.01em; }
h1 { font-size: 1.7rem; }
h2 { font-size: 1.4rem; }
h3 { font-size: 1.15rem; }
p { margin: 0.75em 0; }
a { color: var(--accent); }
code {
  padding: 0.1em 0.35em;
  border-radius: 4px;
  background: var(--code-bg);
  color: var(--code-ink);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  font-size: 0.9em;
}
pre {
  margin: 1em 0;
  padding: 14px 16px;
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--code-bg);
  line-height: 1.5;
}
pre code { padding: 0; background: transparent; font-size: 0.88rem; white-space: pre; }
.code-output { border-left: 3px solid var(--accent); }
.code-error { border-left: 3px solid #dc2626; color: #dc2626; }
.wikilink { color: var(--accent); text-decoration: underline; text-decoration-style: dotted; }
.task-title { margin-top: 1.2em; }
.task-list { margin: 0.6em 0 1.2em; padding: 0; list-style: none; }
.task-item { display: flex; flex-wrap: wrap; align-items: baseline; gap: 8px; margin: 0.3em 0; }
.task-item label { display: inline-flex; align-items: baseline; gap: 8px; }
.task-item input[type="checkbox"] { margin: 0; transform: translateY(1px); accent-color: var(--accent); }
.task-item.is-done .task-text { color: var(--muted); text-decoration: line-through; }
.task-meta { color: var(--faint); font-size: 0.82rem; }
blockquote {
  margin: 1em 0;
  padding: 12px 16px;
  border-left: 4px solid var(--accent);
  border-radius: 0 8px 8px 0;
  background: var(--accent-soft);
}
blockquote p { margin: 0.25em 0; }
blockquote.quote { border-left-color: var(--faint); background: transparent; font-style: italic; font-family: Georgia, "Iowan Old Style", "Palatino Linotype", serif; }
.callout-title { margin-top: 0; font-weight: 700; }
mark { background: #fde68a; color: #1b2027; padding: 0 2px; border-radius: 3px; }
u { text-decoration: underline; text-decoration-thickness: 1.5px; text-underline-offset: 2px; }
s, del { text-decoration-thickness: 1.5px; }
sup, sub { font-size: 0.72em; line-height: 0; }
hr.divider { margin: 2em auto; width: 60%; border: 0; border-top: 1px solid var(--border); position: relative; }
img.inline-img { max-width: 100%; height: auto; border-radius: 4px; vertical-align: middle; }
.callout-emerald { border-left-color: #10b981; }
.callout-amber { border-left-color: #f59e0b; }
.callout-purple { border-left-color: #a78bfa; }
.callout-rose { border-left-color: #fb7185; }
.math { font-family: "Cambria Math", "STIX Two Math", "Latin Modern Math", Georgia, serif; }
.math code { padding: 0; background: transparent; font-family: inherit; font-size: 1em; }
.math-display {
  margin: 1em 0;
  padding: 12px 16px;
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--surface-2);
  text-align: center;
}
.math-inline { display: inline; }
.table-meta { margin: 1.2em 0 0.4em; color: var(--muted); font-size: 0.88rem; }
.table-wrap { margin: 0.6em 0 1.2em; overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: 0.93rem; }
th, td { padding: 7px 10px; border: 1px solid var(--border); text-align: left; vertical-align: top; }
th { background: var(--surface-2); font-weight: 700; }
tbody tr:nth-child(even) td { background: var(--surface-2); }
.grid-missing { color: var(--muted); }
figure.image-block { max-width: 100%; margin: 1.2em 0; }
figure.image-block img { display: block; max-width: 100%; height: auto; border: 1px solid var(--border); border-radius: 6px; }
figcaption { margin-top: 6px; color: var(--muted); font-size: 0.88rem; }
.image-placeholder {
  padding: 14px 16px;
  border: 1px dashed var(--border);
  border-radius: 8px;
  background: var(--surface-2);
  color: var(--muted);
}
.pdf-embed, .audio-note, .canvas-embed, .ai-opponent, .diagram-embed { margin: 1em 0; }
.diagram-caption { margin-bottom: 0.4em; }
.canvas-elements { margin: 0.4em 0 1em; }
.element-kind { color: var(--muted); font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
.attachments { margin-top: 40px; padding-top: 16px; border-top: 1px solid var(--border); }
.attachments h2 { margin-top: 0; }
.attachments ul { padding-left: 1.2em; }
.attachment-thumb {
  max-width: 160px;
  max-height: 120px;
  margin-right: 6px;
  vertical-align: middle;
  border: 1px solid var(--border);
  border-radius: 4px;
}
@media (max-width: 640px) {
  .page { padding: 22px 16px 40px; border: 0; }
  .doc-title { font-size: 1.55rem; }
}
@media print {
  :root { color-scheme: light; }
  body { background: #fff; color: #111; }
  .page { max-width: none; padding: 0; border: 0; }
  pre, blockquote, table, figure { break-inside: avoid; }
}
"##;

/// Escape `&`, `<`, `>`, `"` and `'` for use in HTML text and attributes.
pub(crate) fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        push_html_escaped(&mut out, ch);
    }
    out
}

fn push_html_escaped(out: &mut String, ch: char) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        '\'' => out.push_str("&#39;"),
        other => out.push(other),
    }
}

fn data_str<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Minimal inline rich-text rendering: escapes everything first and turns
/// `[[wiki]]` into a visible wikilink span, `` `code` `` into `<code>`,
/// `**bold**` into `<strong>`, `_italic_`/`*italic*` into `<em>`,
/// `~~strike~~`/`<s>`/`<del>` into `<s>`, `==mark==`/`<mark>` into `<mark>`,
/// `++u++`/`<u>` into `<u>`, `^sup^`/`<sup>` into `<sup>`, `<sub>` into
/// `<sub>`, `<b>`/`<i>`/`<code>` into their HTML tags and `![alt](cid:…)`
/// into an inline `<img>`. Newlines become `<br>`. No other raw HTML from
/// the page ever passes through.
pub(crate) fn inline_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0usize;
    while i < text.len() {
        let tail = &text[i..];

        // Inline image: ![alt](target) — cid:, http(s) and data:image only.
        if tail.starts_with("![") {
            if let Some(end) = tail[2..].find("](") {
                let alt = &tail[2..2 + end];
                let after = &tail[2 + end + 2..];
                if let Some(close) = after.find(')') {
                    let target = &after[..close];
                    let lower = target.to_ascii_lowercase();
                    let safe = lower.starts_with("cid:")
                        || lower.starts_with("https://")
                        || lower.starts_with("http://")
                        || lower.starts_with("data:image/");
                    if safe && !alt.contains('\n') && !target.contains('\n') {
                        out.push_str("<img class=\"inline-img\" src=\"");
                        out.push_str(&html_escape(target.trim()));
                        out.push_str("\" alt=\"");
                        out.push_str(&html_escape(alt));
                        out.push_str("\">");
                        i += 2 + end + 2 + close + 1;
                        continue;
                    }
                }
            }
        }

        if tail.starts_with("[[") {
            if let Some(end) = tail[2..].find("]]") {
                let inner = &tail[2..2 + end];
                if !inner.trim().is_empty() && !inner.contains('[') && !inner.contains(']') {
                    out.push_str("<span class=\"wikilink\">[[");
                    out.push_str(&html_escape(inner));
                    out.push_str("]]</span>");
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        if tail.starts_with('`') {
            if let Some(end) = tail[1..].find('`') {
                let inner = &tail[1..1 + end];
                if !inner.is_empty() {
                    out.push_str("<code>");
                    out.push_str(&html_escape(inner));
                    out.push_str("</code>");
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        if tail.starts_with("**") {
            if let Some(end) = tail[2..].find("**") {
                let inner = &tail[2..2 + end];
                if !inner.is_empty() {
                    out.push_str("<strong>");
                    out.push_str(&inline_html(inner));
                    out.push_str("</strong>");
                    i += 2 + end + 2;
                    continue;
                }
            }
        }

        // Markdown extras: ~~strike~~, ==mark==, ++underline++.
        let extras: [(&str, &str); 3] = [("~~", "s"), ("==", "mark"), ("++", "u")];
        let mut handled_extra = false;
        for (open, tag) in extras {
            if tail.starts_with(open) {
                if let Some(end) = tail[open.len()..].find(open) {
                    let inner = &tail[open.len()..open.len() + end];
                    if !inner.is_empty() && !inner.contains('\n') {
                        out.push('<');
                        out.push_str(tag);
                        out.push('>');
                        out.push_str(&inline_html(inner));
                        out.push_str("</");
                        out.push_str(tag);
                        out.push('>');
                        i += open.len() * 2 + end;
                        handled_extra = true;
                        break;
                    }
                }
            }
        }
        if handled_extra {
            continue;
        }
        if tail.starts_with('^') {
            if let Some(end) = tail[1..].find('^') {
                let inner = &tail[1..1 + end];
                if !inner.is_empty()
                    && !inner.contains('\n')
                    && !inner.trim().is_empty()
                    && !inner.contains('^')
                {
                    out.push_str("<sup>");
                    out.push_str(&inline_html(inner));
                    out.push_str("</sup>");
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        // Safe inline HTML tags: <b>, <strong>, <i>, <em>, <u>, <s>, <del>,
        // <mark>, <code>, <sup>, <sub>. Unknown/unescaped `<` stays literal.
        let tags: [(&str, &str, &str); 11] = [
            ("<strong>", "</strong>", "strong"),
            ("<b>", "</b>", "b"),
            ("<em>", "</em>", "em"),
            ("<i>", "</i>", "i"),
            ("<u>", "</u>", "u"),
            ("<del>", "</del>", "del"),
            ("<s>", "</s>", "s"),
            ("<mark>", "</mark>", "mark"),
            ("<code>", "</code>", "code"),
            ("<sup>", "</sup>", "sup"),
            ("<sub>", "</sub>", "sub"),
        ];
        let mut handled_tag = false;
        for (open, close, tag) in tags {
            if tail.starts_with(open) {
                if let Some(end) = tail[open.len()..].find(close) {
                    let inner = &tail[open.len()..open.len() + end];
                    if !inner.is_empty() && !inner.contains('\n') {
                        out.push('<');
                        out.push_str(tag);
                        out.push('>');
                        if tag == "code" {
                            out.push_str(&html_escape(inner));
                        } else {
                            out.push_str(&inline_html(inner));
                        }
                        out.push_str("</");
                        out.push_str(tag);
                        out.push('>');
                        i += open.len() + end + close.len();
                        handled_tag = true;
                        break;
                    }
                }
            }
        }
        if handled_tag {
            continue;
        }

        let marker = tail.chars().next().unwrap_or('\0');
        if (marker == '_' || marker == '*')
            && !tail.starts_with("**")
            && text[..i]
                .chars()
                .next_back()
                .map_or(true, |prev| !prev.is_alphanumeric())
        {
            if let Some(end) = tail[1..].find(marker) {
                let inner = &tail[1..1 + end];
                let first_ws = inner.chars().next().is_some_and(char::is_whitespace);
                let last_ws = inner.chars().next_back().is_some_and(char::is_whitespace);
                if !inner.is_empty() && !first_ws && !last_ws && !inner.contains('\n') {
                    out.push_str("<em>");
                    out.push_str(&inline_html(inner));
                    out.push_str("</em>");
                    i += 1 + end + 1;
                    continue;
                }
            }
        }

        let ch = tail.chars().next().unwrap();
        if ch == '\n' {
            out.push_str("<br>\n");
        } else {
            push_html_escaped(&mut out, ch);
        }
        i += ch.len_utf8();
    }
    out
}


/// Resolve a block's `cid`/`source_cid` (with or without `cid:` / `<…>`) to
/// an attachment, matching the same tolerance as the grid and image blocks.
fn attachment_for_cid<'a>(attachments: &'a [Attachment], raw: &str) -> Option<&'a Attachment> {
    let trimmed = raw.trim();
    let clean = trimmed
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_start_matches("cid:")
        .trim();
    if clean.is_empty() {
        return None;
    }
    attachments.iter().find(|attachment| {
        let cid = attachment.cid.trim();
        cid == clean
            || cid.trim_start_matches("cid:") == clean
            || attachment.name == clean
            || attachment.name.eq_ignore_ascii_case(clean)
    })
}

/// Build a `data:` URI for an image attachment from its stored base64 bytes.
/// Returns `None` when no raw bytes are available (placeholder is used).
fn image_data_uri(attachment: &Attachment) -> Option<String> {
    let raw = attachment.raw_b64.as_deref()?;
    let compact: String = raw.chars().filter(|ch| !ch.is_ascii_whitespace()).collect();
    if compact.is_empty()
        || !compact
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '-' | '_'))
    {
        return None;
    }
    let lowered = attachment.mime_type.trim().to_ascii_lowercase();
    let mime = if lowered.starts_with("image/")
        && lowered
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '+' | '.' | '-'))
    {
        lowered
    } else {
        "image/png".to_string()
    };
    Some(format!("data:{mime};base64,{compact}"))
}

fn table_cell_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Render a `data_grid_view` table (inline rows or CSV attachment) as HTML.
fn html_table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return String::new();
    }
    let mut out = String::from("<div class=\"table-wrap\">\n<table>\n");
    for (row_index, row) in rows.iter().enumerate() {
        if row_index == 0 {
            out.push_str("<thead>\n");
        } else if row_index == 1 {
            out.push_str("<tbody>\n");
        }
        out.push_str("<tr>");
        for column in 0..columns {
            let raw = row.get(column).map(String::as_str).unwrap_or("");
            let normalized = raw.replace("\r\n", "\n").replace('\r', "");
            let escaped = html_escape(normalized.trim()).replace('\n', "<br>");
            if row_index == 0 {
                out.push_str("<th scope=\"col\">");
            } else {
                out.push_str("<td>");
            }
            out.push_str(&escaped);
            if row_index == 0 {
                out.push_str("</th>");
            } else {
                out.push_str("</td>");
            }
        }
        out.push_str("</tr>\n");
        if row_index == 0 {
            out.push_str("</thead>\n");
        }
    }
    if rows.len() > 1 {
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>\n</div>\n");
    out
}

pub(crate) fn render_html_block(block: &Value, attachments: &[Attachment], out: &mut String) {
    let kind = block_type(block).to_string();
    let data = block.get("data").cloned().unwrap_or(Value::Null);

    match kind.as_str() {
        "heading" => {
            let level = data
                .get("level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 3);
            let body = data_str(&data, "text").trim();
            out.push_str(&format!("<h{level}>{}</h{level}>\n", inline_html(body)));
        }
        "paragraph" => {
            let body = data_str(&data, "text").trim();
            if !body.is_empty() {
                out.push_str("<p>");
                out.push_str(&inline_html(body));
                out.push_str("</p>\n");
            }
        }
        "todo_list" => {
            let title = data_str(&data, "title").trim();
            if !title.is_empty() {
                out.push_str(&format!(
                    "<h3 class=\"task-title\">{}</h3>\n",
                    inline_html(title)
                ));
            }
            if let Some(items) = data.get("items").and_then(Value::as_array) {
                out.push_str("<ul class=\"task-list\">\n");
                for item in items {
                    let checked = item
                        .get("status")
                        .and_then(Value::as_str)
                        .map(|status| status == "done")
                        .or_else(|| item.get("done").and_then(Value::as_bool))
                        .unwrap_or(false);
                    let label = item.get("text").and_then(Value::as_str).unwrap_or("");
                    out.push_str("<li class=\"task-item");
                    if checked {
                        out.push_str(" is-done");
                    }
                    out.push_str("\"><label><input type=\"checkbox\" disabled");
                    if checked {
                        out.push_str(" checked");
                    }
                    out.push_str("> <span class=\"task-text\">");
                    out.push_str(&inline_html(label));
                    out.push_str("</span></label>");

                    let mut meta: Vec<String> = Vec::new();
                    if let Some(due) = item.get("due").and_then(Value::as_str) {
                        let due = due.trim();
                        if !due.is_empty() {
                            meta.push(format!("due {due}"));
                        }
                    }
                    if let Some(days) = item.get("remindDaysBefore").and_then(Value::as_i64) {
                        if days >= 0 {
                            meta.push(format!("remind {days}d before"));
                        }
                    }
                    if let Some(priority) = item.get("priority").and_then(Value::as_str) {
                        let priority = priority.trim();
                        if !priority.is_empty() && priority != "normal" {
                            meta.push(priority.to_string());
                        }
                    }
                    if !meta.is_empty() {
                        out.push_str(" <span class=\"task-meta\">(");
                        for (index, entry) in meta.iter().enumerate() {
                            if index > 0 {
                                out.push_str(", ");
                            }
                            out.push_str(&html_escape(entry));
                        }
                        out.push_str(")</span>");
                    }
                    out.push_str("</li>\n");
                }
                out.push_str("</ul>\n");
            }
        }
        "callout" => {
            let tone = match data_str(&data, "tone").trim() {
                "emerald" => "emerald",
                "amber" => "amber",
                "purple" => "purple",
                "rose" => "rose",
                _ => "blue",
            };
            let title = data_str(&data, "title").trim();
            let is_quote = data_str(&data, "icon").trim() == "quote";
            let mut content = data_str(&data, "content");
            if content.trim().is_empty() {
                content = data_str(&data, "text");
            }
            if is_quote {
                out.push_str("<blockquote class=\"quote\">\n");
            } else {
                out.push_str(&format!("<blockquote class=\"callout callout-{tone}\">\n"));
            }
            if !title.is_empty() {
                out.push_str(&format!(
                    "<p class=\"callout-title\">{}</p>\n",
                    inline_html(title)
                ));
            }
            if !content.trim().is_empty() {
                out.push_str(&format!("<p>{}</p>\n", inline_html(content.trim())));
            }
            out.push_str("</blockquote>\n");
        }
        "divider" => {
            out.push_str("<hr class=\"divider\">\n");
        }
        "code_repl" | "code" => {
            let language = data_str(&data, "language").trim();
            let code = data_str(&data, "code");
            out.push_str(&format!(
                "<pre class=\"code-block\" data-language=\"{}\"><code>{}</code></pre>\n",
                html_escape(language),
                html_escape(code)
            ));
            if let Some(output) = data.get("output").and_then(Value::as_str) {
                if !output.trim().is_empty() {
                    out.push_str(&format!(
                        "<pre class=\"code-output\"><code>{}</code></pre>\n",
                        html_escape(output)
                    ));
                }
            }
            if let Some(error) = data.get("error").and_then(Value::as_str) {
                if !error.trim().is_empty() {
                    out.push_str(&format!(
                        "<pre class=\"code-error\"><code>{}</code></pre>\n",
                        html_escape(error)
                    ));
                }
            }
        }
        "data_grid_view" => {
            let source = data_str(&data, "source_cid").trim();
            let sheet = data_str(&data, "sheet").trim();
            let truncated = data
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            out.push_str("<div class=\"table-meta\">📊 <strong>Data table</strong>");
            if !sheet.is_empty() {
                out.push_str(&format!(" — sheet: {}", html_escape(sheet)));
            }
            if !source.is_empty() {
                out.push_str(&format!(" · source: <code>{}</code>", html_escape(source)));
            }
            if truncated {
                out.push_str(" · <span class=\"truncated\">truncated</span>");
            }
            out.push_str("</div>\n");

            let inline_rows = data
                .get("rows")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|row| {
                            row.as_array()
                                .map(|cells| cells.iter().map(table_cell_text).collect::<Vec<_>>())
                                .unwrap_or_default()
                        })
                        .collect::<Vec<Vec<String>>>()
                })
                .filter(|rows| rows.iter().any(|row| !row.is_empty()));

            let csv_rows = if inline_rows.is_none() {
                attachment_for_cid(attachments, source).and_then(|attachment| {
                    let parsed = crate::blocks::parse_csv(&attachment.content);
                    if parsed.is_empty() {
                        None
                    } else {
                        Some(parsed)
                    }
                })
            } else {
                None
            };

            match inline_rows.or(csv_rows) {
                Some(rows) => out.push_str(&html_table(&rows)),
                None => {
                    let missing = if source.is_empty() { "none" } else { source };
                    out.push_str(&format!(
                        "<p class=\"grid-missing\">Data table — source attachment: <code>{}</code></p>\n",
                        html_escape(missing)
                    ));
                }
            }
        }
        "math" => {
            let body = data_str(&data, "content").trim();
            if body.is_empty() {
                return;
            }
            let display = data
                .get("display")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if display {
                out.push_str("<div class=\"math math-display\" role=\"math\"><code>$$");
                out.push_str(&html_escape(body));
                out.push_str("$$</code></div>\n");
            } else {
                out.push_str("<span class=\"math math-inline\" role=\"math\"><code>$");
                out.push_str(&html_escape(body));
                out.push_str("$</code></span>\n");
            }
        }
        "image" => {
            let raw_cid = data_str(&data, "cid");
            let caption = data_str(&data, "caption").trim();
            let width = data
                .get("width")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 100);
            let attachment = attachment_for_cid(attachments, raw_cid)
                .filter(|attachment| attachment.mime_type.trim().to_ascii_lowercase().starts_with("image/"));

            out.push_str(&format!("<figure class=\"image-block\" style=\"width: {width}%\">\n"));
            match attachment {
                Some(attachment) => {
                    let alt = if caption.is_empty() {
                        attachment.name.as_str()
                    } else {
                        caption
                    };
                    if let Some(uri) = image_data_uri(attachment) {
                        out.push_str(&format!(
                            "<img src=\"{}\" alt=\"{}\">\n",
                            html_escape(&uri),
                            html_escape(alt)
                        ));
                    } else {
                        out.push_str(&format!(
                            "<div class=\"image-placeholder\">🖼 <span>{}</span> — image data not available</div>\n",
                            html_escape(&attachment.name)
                        ));
                    }
                }
                None => {
                    let label = if raw_cid.trim().is_empty() {
                        "image"
                    } else {
                        raw_cid.trim()
                    };
                    out.push_str(&format!(
                        "<div class=\"image-placeholder\">🖼 <span>{}</span></div>\n",
                        html_escape(label)
                    ));
                }
            }
            if !caption.is_empty() {
                out.push_str(&format!("<figcaption>{}</figcaption>\n", inline_html(caption)));
            }
            out.push_str("</figure>\n");
        }
        "pdf_embed" => {
            let source = data_str(&data, "cid").trim();
            let page = data
                .get("page")
                .and_then(Value::as_u64)
                .map(|page| page.saturating_add(1))
                .unwrap_or(1);
            let caption = data_str(&data, "caption").trim();
            out.push_str("<aside class=\"pdf-embed\">\n<p>📄 <strong>PDF</strong> — attachment: <code>");
            out.push_str(&html_escape(if source.is_empty() { "none" } else { source }));
            out.push_str(&format!("</code> (p. {page})</p>\n"));
            if !caption.is_empty() {
                out.push_str(&format!("<p class=\"caption\">{}</p>\n", inline_html(caption)));
            }
            out.push_str("</aside>\n");
        }
        "drawio" => {
            let caption = data_str(&data, "caption").trim();
            if !caption.is_empty() {
                out.push_str(&format!(
                    "<h3 class=\"diagram-caption\">{}</h3>\n",
                    inline_html(caption)
                ));
            }
            out.push_str("<div class=\"diagram-embed\">\n<p>🧭 <strong>draw.io diagram</strong></p>\n<pre class=\"code-block\"><code class=\"language-xml\">");
            out.push_str(&html_escape(data_str(&data, "content")));
            out.push_str("</code></pre>\n</div>\n");
        }
        "audio_note" => {
            let duration = data_str(&data, "duration").trim();
            let transcript = data_str(&data, "transcript").trim();
            out.push_str("<aside class=\"audio-note callout\">\n<p>🎧 <strong>Audio note</strong>");
            if !duration.is_empty() {
                out.push_str(&format!(" ({})", html_escape(duration)));
            }
            out.push_str("</p>\n");
            if !transcript.is_empty() {
                out.push_str(&format!("<p>{}</p>\n", inline_html(transcript)));
            }
            out.push_str("</aside>\n");
        }
        "interactive_canvas" => {
            out.push_str("<section class=\"canvas-embed\">\n<p>🧩 <strong>Whiteboard</strong></p>\n");
            if let Some(elements) = data.get("elements").and_then(Value::as_array) {
                if !elements.is_empty() {
                    out.push_str("<ul class=\"canvas-elements\">\n");
                    for element in elements {
                        let element_kind = element
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("element");
                        let label = element.get("text").and_then(Value::as_str).unwrap_or("");
                        out.push_str(&format!(
                            "<li><span class=\"element-kind\">{}</span>: {}</li>\n",
                            html_escape(element_kind),
                            inline_html(label)
                        ));
                    }
                    out.push_str("</ul>\n");
                }
            }
            out.push_str("</section>\n");
        }
        "ai_opponent_block" => {
            let claim = data_str(&data, "sourceClaim").trim();
            let criticism = data_str(&data, "criticism").trim();
            out.push_str("<section class=\"ai-opponent\">\n");
            if !claim.is_empty() {
                out.push_str(&format!(
                    "<p class=\"claim\"><strong>Claim:</strong> {}</p>\n",
                    inline_html(claim)
                ));
            }
            if !criticism.is_empty() {
                out.push_str(&format!(
                    "<blockquote class=\"criticism\">{}</blockquote>\n",
                    inline_html(criticism)
                ));
            }
            out.push_str("</section>\n");
        }
        other => {
            // Preserve unknown blocks as an HTML comment, like the Markdown
            // exporter does; `--` cannot appear inside an HTML comment.
            let safe_kind = html_escape(&other.replace("--", "- -"));
            out.push_str(&format!("<!-- preserved block: {safe_kind} -->\n"));
        }
    }
}

/// Outcome of exporting a whole vault to a Markdown folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MarkdownExportSummary {
    pub exported_pages: usize,
    pub errors: Vec<String>,
}

/// Export every capsule as a `.md` file under `out_dir`, preserving the
/// vault's relative folder structure (`notes/a.eml` → `notes/a.md`).
///
/// This is the exit door that mirrors the Obsidian importer: a vault can
/// leave CapsuleCraft as a plain Markdown folder (Obsidian, git, grep)
/// without opening the GUI. Attachments stay listed in each page, as in
/// the single-page export; the `.eml` files remain the full-fidelity copy.
/// Existing files are overwritten, but two capsules never overwrite each
/// other — name collisions get a `-2`, `-3`, … suffix.
pub fn export_vault_markdown(
    capsules: &[Capsule],
    out_dir: &Path,
) -> Result<MarkdownExportSummary, String> {
    fs::create_dir_all(out_dir)
        .map_err(|err| format!("Cannot create export folder {}: {err}", out_dir.display()))?;

    let mut summary = MarkdownExportSummary::default();
    let mut used: HashSet<String> = HashSet::new();

    for (index, capsule) in capsules.iter().enumerate() {
        let relative = markdown_relative_path(capsule, index, &mut used);
        let destination = out_dir.join(&relative);
        let write = (|| -> Result<(), String> {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("Cannot create {}: {err}", parent.display()))?;
            }
            let mut markdown = page_markdown(capsule);
            if !markdown.ends_with('\n') {
                markdown.push('\n');
            }
            fs::write(&destination, markdown)
                .map_err(|err| format!("Cannot write {}: {err}", destination.display()))
        })();
        match write {
            Ok(()) => summary.exported_pages += 1,
            Err(err) => summary.errors.push(err),
        }
    }

    Ok(summary)
}

/// Map a capsule's vault-relative `.eml` name to a safe `.md` path.
/// Path traversal and absolute components are dropped, never followed.
fn markdown_relative_path(capsule: &Capsule, index: usize, used: &mut HashSet<String>) -> PathBuf {
    let mut parts: Vec<String> = capsule
        .file_name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .map(str::to_string)
        .collect();

    let stem = match parts.pop() {
        Some(name) => name
            .strip_suffix(".eml")
            .or_else(|| name.strip_suffix(".EML"))
            .unwrap_or(&name)
            .to_string(),
        None => format!("untitled-{}", index + 1),
    };
    let stem = if stem.trim().is_empty() {
        format!("untitled-{}", index + 1)
    } else {
        stem
    };

    let mut candidate = PathBuf::new();
    for part in &parts {
        candidate.push(part);
    }
    candidate.push(format!("{stem}.md"));

    let mut counter = 2;
    while !used.insert(candidate.to_string_lossy().to_lowercase()) {
        let mut deduped = PathBuf::new();
        for part in &parts {
            deduped.push(part);
        }
        deduped.push(format!("{stem}-{counter}.md"));
        candidate = deduped;
        counter += 1;
    }
    candidate
}

/// Render inline grid `rows` (issue #77 — XLSX/DOCX tables stored as strings
/// inside the block) as a GitHub-flavoured Markdown table.
fn markdown_table(rows: &[Value]) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            row.as_array()
                .map(|cells| {
                    cells
                        .iter()
                        .map(|cell| {
                            let raw = match cell {
                                Value::String(s) => s.clone(),
                                Value::Null => String::new(),
                                other => other.to_string(),
                            };
                            raw.replace('|', "\\|")
                                .replace('\r', "")
                                .replace('\n', "<br>")
                                .trim()
                                .to_string()
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let columns = cells.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return String::new();
    }
    let mut out = String::new();
    for (index, row) in cells.iter().enumerate() {
        out.push('|');
        for column in 0..columns {
            out.push(' ');
            out.push_str(row.get(column).map(String::as_str).unwrap_or(""));
            out.push_str(" |");
        }
        out.push('\n');
        if index == 0 {
            out.push('|');
            for _ in 0..columns {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out
}

fn render_block(block: &Value, out: &mut String) {
    let kind = block_type(block).to_string();
    let data = block.get("data").cloned().unwrap_or(Value::Null);
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };

    match kind.as_str() {
        "heading" => {
            let level = data
                .get("level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 3);
            out.push_str(&"#".repeat(level as usize + 1));
            out.push(' ');
            out.push_str(&text("text"));
            out.push_str("\n\n");
        }
        "paragraph" => {
            let body = text("text");
            if !body.is_empty() {
                out.push_str(&body);
                out.push_str("\n\n");
            }
        }
        "todo_list" => {
            let title = text("title");
            if !title.is_empty() {
                out.push_str(&format!("**{title}**\n\n"));
            }
            if let Some(items) = data.get("items").and_then(Value::as_array) {
                for item in items {
                    let checked = item
                        .get("status")
                        .and_then(Value::as_str)
                        .map(|status| status == "done")
                        .or_else(|| item.get("done").and_then(Value::as_bool))
                        .unwrap_or(false);
                    let label = item.get("text").and_then(Value::as_str).unwrap_or("");
                    let mut line = format!("- [{}] {}", if checked { "x" } else { " " }, label);
                    let mut meta = Vec::new();
                    if let Some(due) = item.get("due").and_then(Value::as_str) {
                        meta.push(format!("due {due}"));
                    }
                    if let Some(days) = item.get("remindDaysBefore").and_then(Value::as_i64) {
                        if days >= 0 {
                            meta.push(format!("remind {days}d before"));
                        }
                    }
                    if let Some(priority) = item.get("priority").and_then(Value::as_str) {
                        if !priority.is_empty() && priority != "normal" {
                            meta.push(priority.to_string());
                        }
                    }
                    if !meta.is_empty() {
                        line.push_str(&format!(" _({})_", meta.join(", ")));
                    }
                    out.push_str(&line);
                    out.push('\n');
                }
                out.push('\n');
            }
        }
        "callout" => {
            let title = text("title");
            if !title.is_empty() {
                out.push_str(&format!("> **{title}**\n>\n"));
            }
            for line in text("content").lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        "code_repl" => {
            let language = text("language");
            out.push_str("```");
            out.push_str(if language.is_empty() {
                "text"
            } else {
                &language
            });
            out.push('\n');
            out.push_str(&text("code"));
            out.push_str("\n```\n\n");
        }
        "data_grid_view" => {
            let source = text("source_cid");
            let sheet = text("sheet");
            let header = if sheet.is_empty() {
                "> 📊 **Data table**".to_string()
            } else {
                format!("> 📊 **Data table** — sheet: {sheet}")
            };
            let has_rows = data
                .get("rows")
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty());
            if has_rows {
                out.push_str(&header);
                if !source.is_empty() {
                    out.push_str(&format!(" · source: `{source}`"));
                }
                out.push_str("\n\n");
                out.push_str(&markdown_table(
                    data.get("rows").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]),
                ));
                out.push('\n');
            } else {
                out.push_str(&format!(
                    "{header} — source attachment: `{}`\n\n",
                    if source.is_empty() { "none" } else { &source }
                ));
            }
        }
        "pdf_embed" => {
            let source = text("cid");
            let page = data
                .get("page")
                .and_then(Value::as_u64)
                .map(|p| p.saturating_add(1))
                .unwrap_or(1);
            out.push_str(&format!(
                "> 📄 **PDF** — attachment: `{}` (p. {page})\n\n",
                if source.is_empty() { "none" } else { &source }
            ));
        }
        "drawio" => {
            let caption = text("caption");
            if !caption.is_empty() {
                out.push_str(&format!("**{caption}**\n\n"));
            }
            out.push_str("> 🧭 **draw.io diagram**\n\n```xml\n");
            out.push_str(&text("content"));
            out.push_str("\n```\n\n");
        }
        "math" => {
            let body = text("content");
            if body.is_empty() {
                return;
            }
            if data.get("display").and_then(Value::as_bool).unwrap_or(true) {
                out.push_str(&format!("$$\n{body}\n$$\n\n"));
            } else {
                out.push_str(&format!("${body}$\n\n"));
            }
        }
        "audio_note" => {
            let duration = text("duration");
            let transcript = text("transcript");
            out.push_str(&format!(
                "> 🎧 **Audio note** ({duration})\n>\n> {transcript}\n\n"
            ));
        }
        "interactive_canvas" => {
            out.push_str("> 🧩 **Whiteboard**\n\n");
            if let Some(elements) = data.get("elements").and_then(Value::as_array) {
                for element in elements {
                    let kind = element
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("element");
                    let label = element.get("text").and_then(Value::as_str).unwrap_or("");
                    out.push_str(&format!("- {kind}: {label}\n"));
                }
                out.push('\n');
            }
        }
        "ai_opponent_block" => {
            let claim = text("sourceClaim");
            if !claim.is_empty() {
                out.push_str(&format!("**Claim:** {claim}\n\n"));
            }
            for line in text("criticism").lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push('\n');
        }
        other => {
            out.push_str(&format!("<!-- preserved block: {other} -->\n\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capsule(blocks: Vec<Value>) -> Capsule {
        let mut capsule = Capsule::blank("<a@v>".into(), "a.eml".into(), "Notes".into());
        capsule.from = "you@vault.local".into();
        capsule.date = "Fri, 23 Oct 2026 12:00:00 +0300".into();
        capsule.tags = vec!["architecture".into()];
        capsule.blocks = blocks;
        capsule
    }

    #[test]
    fn starts_with_the_title_and_metadata() {
        let markdown = page_markdown(&capsule(vec![]));
        assert!(markdown.starts_with("# Notes\n\n"));
        assert!(markdown.contains("_you@vault.local"));
        assert!(markdown.contains("#architecture"));
    }

    #[test]
    fn headings_map_to_markdown_levels() {
        let markdown = page_markdown(&capsule(vec![
            json!({"id": "h1", "type": "heading", "data": {"level": 1, "text": "One"}}),
            json!({"id": "h3", "type": "heading", "data": {"level": 3, "text": "Three"}}),
        ]));
        assert!(markdown.contains("## One"));
        assert!(markdown.contains("#### Three"));
    }

    #[test]
    fn tasks_render_checkboxes_and_metadata() {
        let markdown = page_markdown(&capsule(vec![json!({
            "id": "t",
            "type": "todo_list",
            "data": {
                "title": "Work",
                "items": [
                    {"id": "1", "text": "Ship", "status": "done", "due": "2026-10-23"},
                    {"id": "2", "text": "Review", "status": "todo", "priority": "high"}
                ]
            }
        })]));
        assert!(markdown.contains("**Work**"));
        assert!(markdown.contains("- [x] Ship _(due 2026-10-23)_"));
        assert!(markdown.contains("- [ ] Review _(high)_"));
    }

    #[test]
    fn code_and_callouts_keep_their_shape() {
        let markdown = page_markdown(&capsule(vec![
            json!({"id": "c", "type": "code_repl", "data": {"language": "rust", "code": "fn main() {}"}}),
            json!({"id": "q", "type": "callout", "data": {"title": "Careful", "content": "Line one\nLine two"}}),
        ]));
        assert!(markdown.contains("```rust\nfn main() {}\n```"));
        assert!(markdown.contains("> **Careful**"));
        assert!(markdown.contains("> Line one\n> Line two"));
    }

    #[test]
    fn unknown_blocks_are_preserved_as_comments() {
        let markdown = page_markdown(&capsule(vec![
            json!({"id": "x", "type": "mystery_block", "data": {"text": "keep"}}),
        ]));
        assert!(markdown.contains("<!-- preserved block: mystery_block -->"));
    }

    #[test]
    fn attachments_are_listed() {
        let mut capsule = capsule(vec![]);
        capsule.attachments = vec![crate::mime::Attachment {
            name: "data.csv".into(),
            mime_type: "text/csv".into(),
            cid: "data.csv".into(),
            content: "a,b\n1,2".into(),
            raw_b64: None,
            size_bytes: 7,
        }];
        let markdown = page_markdown(&capsule);
        assert!(markdown.contains("## Attachments"));
        assert!(markdown.contains("`data.csv` — text/csv · 7 bytes"));
    }

    #[test]
    fn vault_export_preserves_folders_and_dedupes_names() {
        let out = std::env::temp_dir().join(format!(
            "capsulecraft-md-export-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out);

        let mut nested = capsule(vec![]);
        nested.file_name = "notes/deep/idea.eml".into();
        let mut first = capsule(vec![]);
        first.file_name = "same.eml".into();
        let mut second = capsule(vec![]);
        second.file_name = "same.EML".into();
        second.subject = "Second".into();

        let summary = export_vault_markdown(&[nested, first, second], &out).expect("export ok");
        assert_eq!(summary.exported_pages, 3);
        assert!(summary.errors.is_empty());
        assert!(out.join("notes/deep/idea.md").is_file());
        assert!(out.join("same.md").is_file());
        let deduped = fs::read_to_string(out.join("same-2.md")).expect("deduped file");
        assert!(deduped.starts_with("# Second"));

        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn vault_export_never_follows_path_traversal() {
        let mut capsule = capsule(vec![]);
        capsule.file_name = "../../etc/evil.eml".into();
        let mut used = HashSet::new();
        let relative = markdown_relative_path(&capsule, 0, &mut used);
        assert_eq!(relative, PathBuf::from("etc/evil.md"));
    }

    #[test]
    fn issue77_pdf_drawio_math_export() {
        let markdown = page_markdown(&capsule(vec![
            json!({"id": "p1", "type": "pdf_embed", "data": {"cid": "cid:scan.pdf", "page": 2}}),
            json!({"id": "d1", "type": "drawio", "data": {"content": "<mxGraphModel/>", "caption": "Flow"}}),
            json!({"id": "m1", "type": "math", "data": {"content": "\\frac{a}{b}", "display": true}}),
            json!({"id": "m2", "type": "math", "data": {"content": "x^2", "display": false}}),
        ]));
        assert!(markdown.contains("> 📄 **PDF** — attachment: `cid:scan.pdf` (p. 3)"));
        assert!(markdown.contains("**Flow**"));
        assert!(markdown.contains("```xml\n<mxGraphModel/>\n```"));
        assert!(markdown.contains("$$\n\\frac{a}{b}\n$$"));
        assert!(markdown.contains("$x^2$"));
    }

    #[test]
    fn issue77_inline_grid_rows_export_as_markdown_table() {
        let markdown = page_markdown(&capsule(vec![json!({
            "id": "g1",
            "type": "data_grid_view",
            "data": {
                "source_cid": "budget.xlsx@capsuleos",
                "sheet": "Q4",
                "rows": [["Item", "Amount"], ["Rent", "1200"], ["a|b", "x\ny"]]
            }
        })]));
        assert!(markdown.contains("sheet: Q4"));
        assert!(markdown.contains("| Item | Amount |\n| --- | --- |"));
        assert!(markdown.contains("| Rent | 1200 |"));
        // Pipes escaped, newlines mapped to <br>.
        assert!(markdown.contains("a\\|b"));
        assert!(markdown.contains("x<br>y"));
    }

    #[test]
    fn html_document_shell_has_charset_inline_style_and_metadata() {
        let mut page = capsule(vec![json!({
            "id": "p",
            "type": "paragraph",
            "data": {"text": "Привет, мир"}
        })]);
        page.subject = "Заметка".into();
        let html = page_html(&page);
        assert!(html.starts_with("<!DOCTYPE html>\n"));
        assert!(html.contains("<meta charset=\"utf-8\">"));
        assert!(html.contains("<title>Заметка</title>"));
        assert!(html.contains("<h1 class=\"doc-title\">Заметка</h1>"));
        assert!(html.contains("<span class=\"from\">you@vault.local</span>"));
        assert!(html.contains("<span class=\"tag\">#architecture</span>"));
        assert!(html.contains("<p>Привет, мир</p>"));
        assert!(html.contains("<style>"));
        assert!(html.contains("color-scheme: light dark"));
        assert!(html.contains("prefers-color-scheme: dark"));
        assert!(!html.contains("<link "));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
    }

    #[test]
    fn html_escapes_script_in_title_heading_and_paragraph() {
        let mut page = capsule(vec![
            json!({"id": "h", "type": "heading", "data": {"level": 1, "text": "Heading <script>alert(1)</script>"}}),
            json!({"id": "p", "type": "paragraph", "data": {"text": "Body <script>alert('x')</script> & \"quoted\""}}),
        ]);
        page.subject = "Title <script>t</script>".into();
        let html = page_html(&page);
        assert!(html.contains("<title>Title &lt;script&gt;t&lt;/script&gt;</title>"));
        assert!(html.contains("<h1>Heading &lt;script&gt;alert(1)&lt;/script&gt;</h1>"));
        assert!(html.contains(
            "<p>Body &lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &amp; &quot;quoted&quot;</p>"
        ));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn html_headings_map_to_h1_h2_h3() {
        let html = page_html(&capsule(vec![
            json!({"id": "h1", "type": "heading", "data": {"level": 1, "text": "One"}}),
            json!({"id": "h2", "type": "heading", "data": {"level": 2, "text": "Two"}}),
            json!({"id": "h3", "type": "heading", "data": {"level": 3, "text": "Three"}}),
            json!({"id": "h9", "type": "heading", "data": {"level": 9, "text": "Clamped"}}),
        ]));
        assert!(html.contains("<h1>One</h1>"));
        assert!(html.contains("<h2>Two</h2>"));
        assert!(html.contains("<h3>Three</h3>"));
        assert!(html.contains("<h3>Clamped</h3>"));
    }

    #[test]
    fn html_inline_formatting_and_wikilinks() {
        let html = page_html(&capsule(vec![json!({
            "id": "p",
            "type": "paragraph",
            "data": {"text": "**bold** and _italic_ and `code` and [[Wiki]]"}
        })]));
        assert!(html.contains(
            "<p><strong>bold</strong> and <em>italic</em> and <code>code</code> and <span class=\"wikilink\">[[Wiki]]</span></p>"
        ));
    }

    #[test]
    fn html_task_list_renders_checkboxes_and_metadata() {
        let html = page_html(&capsule(vec![json!({
            "id": "t",
            "type": "todo_list",
            "data": {
                "title": "Work <now>",
                "items": [
                    {"id": "1", "text": "Ship [[Release]]", "status": "done", "due": "2026-10-23", "priority": "normal"},
                    {"id": "2", "text": "Review <b>", "status": "todo", "priority": "high", "remindDaysBefore": 2},
                    {"id": "3", "text": "Legacy done", "done": true}
                ]
            }
        })]));
        assert!(html.contains("<h3 class=\"task-title\">Work &lt;now&gt;</h3>"));
        assert!(html.contains("<ul class=\"task-list\">"));
        assert!(html.contains(
            "<li class=\"task-item is-done\"><label><input type=\"checkbox\" disabled checked> <span class=\"task-text\">Ship <span class=\"wikilink\">[[Release]]</span></span></label> <span class=\"task-meta\">(due 2026-10-23)</span></li>"
        ));
        assert!(html.contains(
            "<li class=\"task-item\"><label><input type=\"checkbox\" disabled> <span class=\"task-text\">Review &lt;b&gt;</span></label> <span class=\"task-meta\">(remind 2d before, high)</span></li>"
        ));
        assert!(html.contains(
            "<input type=\"checkbox\" disabled checked> <span class=\"task-text\">Legacy done</span>"
        ));
    }

    #[test]
    fn html_callout_wiki_link_and_unknown_block_fallback() {
        let html = page_html(&capsule(vec![
            json!({
                "id": "c",
                "type": "callout",
                "data": {"tone": "amber", "title": "Careful <x>", "content": "Line one\nSee [[Roadmap & more]]"}
            }),
            json!({"id": "m", "type": "mystery_block", "data": {"text": "keep"}}),
        ]));
        assert!(html.contains("<blockquote class=\"callout callout-amber\">"));
        assert!(html.contains("<p class=\"callout-title\">Careful &lt;x&gt;</p>"));
        assert!(html.contains(
            "<p>Line one<br>\nSee <span class=\"wikilink\">[[Roadmap &amp; more]]</span></p>"
        ));
        assert!(html.contains("<!-- preserved block: mystery_block -->"));
    }

    #[test]
    fn html_code_block_escapes_source_and_output() {
        let html = page_html(&capsule(vec![json!({
            "id": "c",
            "type": "code_repl",
            "data": {
                "language": "rust",
                "code": "fn main() { println!(\"<hi>\"); }",
                "output": "<ok>"
            }
        })]));
        assert!(html.contains(
            "<pre class=\"code-block\" data-language=\"rust\"><code>fn main() { println!(&quot;&lt;hi&gt;&quot;); }</code></pre>"
        ));
        assert!(html.contains("<pre class=\"code-output\"><code>&lt;ok&gt;</code></pre>"));
        assert!(!html.contains("<hi>"));
        assert!(!html.contains("<ok>"));
    }

    #[test]
    fn html_inline_grid_rows_render_as_table() {
        let html = page_html(&capsule(vec![json!({
            "id": "g",
            "type": "data_grid_view",
            "data": {
                "source_cid": "budget.xlsx@capsuleos",
                "sheet": "Q4",
                "truncated": true,
                "rows": [["Item", "Amount"], ["Rent", 1200], ["a<b", "x\ny"], [null]]
            }
        })]));
        assert!(html.contains(
            "<div class=\"table-meta\">📊 <strong>Data table</strong> — sheet: Q4 · source: <code>budget.xlsx@capsuleos</code> · <span class=\"truncated\">truncated</span></div>"
        ));
        assert!(html.contains(
            "<thead>\n<tr><th scope=\"col\">Item</th><th scope=\"col\">Amount</th></tr>\n</thead>"
        ));
        assert!(html.contains("<td>Rent</td><td>1200</td>"));
        assert!(html.contains("<td>a&lt;b</td><td>x<br>y</td>"));
        assert!(html.contains("<tr><td></td><td></td></tr>"));
        assert!(html.contains("<table>"));
        assert!(html.contains("</table>"));
    }

    #[test]
    fn html_csv_attachment_renders_as_table_and_lists_attachment() {
        let mut page = capsule(vec![json!({
            "id": "g",
            "type": "data_grid_view",
            "data": {"source_cid": "cid:csv-1", "sheet": "Sheet 1"}
        })]);
        page.attachments = vec![Attachment {
            name: "data.csv".into(),
            cid: "csv-1".into(),
            mime_type: "text/csv".into(),
            content: "Name,Qty\nBolt,12".into(),
            raw_b64: None,
            size_bytes: 16,
        }];
        let html = page_html(&page);
        assert!(html.contains("<th scope=\"col\">Name</th><th scope=\"col\">Qty</th>"));
        assert!(html.contains("<td>Bolt</td><td>12</td>"));
        assert!(html.contains("<section class=\"attachments\">"));
        assert!(html.contains("<code>data.csv</code> — text/csv · 16 bytes"));

        let missing = page_html(&capsule(vec![json!({
            "id": "g",
            "type": "data_grid_view",
            "data": {"source_cid": "cid:gone"}
        })]));
        assert!(missing.contains(
            "<p class=\"grid-missing\">Data table — source attachment: <code>cid:gone</code></p>"
        ));
    }

    #[test]
    fn html_math_blocks_fall_back_to_escaped_tex_source() {
        let html = page_html(&capsule(vec![
            json!({"id": "m1", "type": "math", "data": {"content": "\\frac{a}{b}", "display": true}}),
            json!({"id": "m2", "type": "math", "data": {"content": "x^2 < y", "display": false}}),
        ]));
        assert!(html.contains(
            "<div class=\"math math-display\" role=\"math\"><code>$$\\frac{a}{b}$$</code></div>"
        ));
        assert!(html.contains(
            "<span class=\"math math-inline\" role=\"math\"><code>$x^2 &lt; y$</code></span>"
        ));
    }

    #[test]
    fn html_image_attachment_embeds_as_data_uri() {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nfake");
        let mut page = capsule(vec![json!({
            "id": "img",
            "type": "image",
            "data": {"cid": "cid:image-pic_png", "caption": "Diagram \"A\" <x>", "width": 50}
        })]);
        page.attachments = vec![Attachment {
            name: "pic.png".into(),
            cid: "image-pic_png".into(),
            mime_type: "image/png".into(),
            content: String::new(),
            raw_b64: Some(b64.clone()),
            size_bytes: 12,
        }];
        let html = page_html(&page);
        assert!(html.contains("<figure class=\"image-block\" style=\"width: 50%\">"));
        assert!(html.contains(&format!(
            "<img src=\"data:image/png;base64,{b64}\" alt=\"Diagram &quot;A&quot; &lt;x&gt;\">"
        )));
        assert!(html.contains(
            "<figcaption>Diagram &quot;A&quot; &lt;x&gt;</figcaption>"
        ));
        assert!(html.contains(&format!(
            "<img class=\"attachment-thumb\" src=\"data:image/png;base64,{b64}\" alt=\"pic.png\">"
        )));
        assert!(!html.contains("<x>"));
    }

    #[test]
    fn html_missing_image_or_bytes_uses_placeholder() {
        let html = page_html(&capsule(vec![json!({
            "id": "img",
            "type": "image",
            "data": {"cid": "cid:missing_png", "caption": "Gone"}
        })]));
        assert!(html.contains(
            "<div class=\"image-placeholder\">🖼 <span>cid:missing_png</span></div>"
        ));
        assert!(html.contains("<figcaption>Gone</figcaption>"));

        let mut page = capsule(vec![json!({
            "id": "img",
            "type": "image",
            "data": {"cid": "cid:image-no_bytes"}
        })]);
        page.attachments = vec![Attachment {
            name: "no.png".into(),
            cid: "image-no_bytes".into(),
            mime_type: "image/png".into(),
            content: String::new(),
            raw_b64: None,
            size_bytes: 0,
        }];
        let html = page_html(&page);
        assert!(html.contains(
            "<div class=\"image-placeholder\">🖼 <span>no.png</span> — image data not available</div>"
        ));
    }

    #[test]
    fn html_other_blocks_keep_readable_escaped_fallbacks() {
        let html = page_html(&capsule(vec![
            json!({"id": "p1", "type": "pdf_embed", "data": {"cid": "cid:scan.pdf", "page": 2, "caption": "Scan <1>"}}),
            json!({"id": "d1", "type": "drawio", "data": {"content": "<mxGraphModel/>", "caption": "Flow"}}),
            json!({"id": "a1", "type": "audio_note", "data": {"duration": "0:42", "transcript": "Hello <b>"}}),
            json!({"id": "c1", "type": "interactive_canvas", "data": {"elements": [{"type": "sticky", "text": "Note <x>"}]}}),
            json!({"id": "o1", "type": "ai_opponent_block", "data": {"sourceClaim": "Claim <x>", "criticism": "Weak <y>"}}),
        ]));
        assert!(html.contains(
            "<p>📄 <strong>PDF</strong> — attachment: <code>cid:scan.pdf</code> (p. 3)</p>"
        ));
        assert!(html.contains("<p class=\"caption\">Scan &lt;1&gt;</p>"));
        assert!(html.contains("<h3 class=\"diagram-caption\">Flow</h3>"));
        assert!(html.contains("<code class=\"language-xml\">&lt;mxGraphModel/&gt;</code>"));
        assert!(html.contains("<p>🎧 <strong>Audio note</strong> (0:42)</p>"));
        assert!(html.contains("<p>Hello &lt;b&gt;</p>"));
        assert!(html.contains("<span class=\"element-kind\">sticky</span>: Note &lt;x&gt;"));
        assert!(html.contains("<p class=\"claim\"><strong>Claim:</strong> Claim &lt;x&gt;</p>"));
        assert!(html.contains("<blockquote class=\"criticism\">Weak &lt;y&gt;</blockquote>"));
    }

    #[test]
    fn inline_html_renders_new_marks_and_safe_tags() {
        assert_eq!(
            inline_html("~~old~~ ==new== ++u++ H^2^ <u>x</u> <mark>m</mark> <sub>i</sub> <sup>p</sup> <b>b</b>"),
            "<s>old</s> <mark>new</mark> <u>u</u> H<sup>2</sup> <u>x</u> <mark>m</mark> <sub>i</sub> <sup>p</sup> <b>b</b>"
        );
        // Unsupported raw HTML stays escaped.
        assert_eq!(inline_html("<script>alert(1)</script>"), "&lt;script&gt;alert(1)&lt;/script&gt;");
        // Inline markdown image with a cid / https target becomes an <img>.
        assert_eq!(
            inline_html("![dot](cid:pic)"),
            "<img class=\"inline-img\" src=\"cid:pic\" alt=\"dot\">"
        );
        assert_eq!(
            inline_html("![x](javascript:alert(1))"),
            "![x](javascript:alert(1))"
        );
    }

    #[test]
    fn page_html_renders_divider_and_quote_block() {
        let page = capsule(vec![
            json!({"id":"q","type":"callout","data":{"title":"","content":"Deep truth","icon":"quote","tone":"blue"}}),
            json!({"id":"d","type":"divider","data":{}}),
        ]);
        let html = page_html(&page);
        assert!(html.contains("<blockquote class=\"quote\">"));
        assert!(html.contains("<p>Deep truth</p>"));
        assert!(html.contains("<hr class=\"divider\">"));
    }
}

