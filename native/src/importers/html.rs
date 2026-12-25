//! HTML page → native Capsule blocks (issue #80, phase 2).
//!
//! A saved web page (`.html`/`.htm`) is expanded into ordinary native blocks
//! that the user can edit, reorder and export again. The reader is the same
//! small, offline tag reader the imported-email view uses
//! ([`crate::mail::html_to_blocks`]): it strips `<style>`, `<script>` and
//! comments, understands headings, paragraphs, quotes, lists, rules, inline
//! emphasis (`b/strong`, `i/em`, `code`) and safe links (`http`/`https`/
//! `mailto`), and decodes HTML entities. Nothing here touches the network.
//!
//! Mapping to native block JSON:
//!
//! - `h1`–`h6` → `heading` with `data.level` clamped to `1..=3`
//!   (`h4`–`h6` become level 3, matching the paste parser and the renderer).
//! - paragraphs / divs → `paragraph` whose text keeps inline formatting as
//!   Markdown (`**bold**`, `*italic*`, `***bold italic***`, `` `code` ``,
//!   `[label](url)`), so `links::inline_spans` renders it in the editor.
//! - `blockquote` → `callout` (`{title, content, icon: "quote", tone: "blue"}`).
//! - `ul`/`ol` items: consecutive items become one `paragraph` with `- ` lines;
//!   when every item carries a task marker (`<input type="checkbox">` or a
//!   literal `[ ]`/`[x]` prefix) the group becomes one `todo_list`
//!   (`{title, items: [{id, text, done, status}]}`).
//! - `hr` → `paragraph` with `---`.
//! - tables are flattened honestly through the tag reader: each cell's text
//!   becomes a paragraph (no CSS layout, images or merged cells are
//!   reconstructed). CSS, images and scripts are never emitted.
//!
//! Safety and limits: input is capped at [`MAX_HTML_CHARS`] characters on a
//! char boundary (prefix kept) and output at [`MAX_HTML_BLOCKS`] blocks; when
//! either cap trims the page a trailing paragraph notes the truncation.
//! Links are filtered by the tag reader to `http://`, `https://` and
//! `mailto:` only. An input with no readable text (empty, script/style only)
//! yields an empty vector, never a panic.
//!
//! The import is deliberately simplified: CSS, images, scripts, iframes and
//! complex table geometry are not reproduced. The UI prepends a localized
//! notice (`Key::HtmlPageImportNotice`) saying so.

use serde_json::{json, Value};

use crate::mail::{html_to_blocks as mail_html_to_blocks, MailBlock, Span};
use crate::mime::new_block_id;

/// Hard cap on the HTML input, counted in Unicode scalar values (chars).
pub const MAX_HTML_CHARS: usize = 500_000;
/// Hard cap on the number of native blocks produced from one page.
pub const MAX_HTML_BLOCKS: usize = 5000;
/// Marker paragraph appended when the input or the block list was trimmed.
pub const TRUNCATION_NOTICE: &str = "[… truncated: HTML page too large]";

/// Convert HTML page source into native Capsule block JSON.
///
/// Pure and UI-free: no filesystem, no network, no locale. Returns blocks in
/// document order, or an empty vector when the page has no readable text.
pub fn html_to_blocks(html: &str) -> Vec<Value> {
    let (capped, input_truncated) = cap_html(html);
    let normalized = normalize_checkboxes(capped);
    let parsed = mail_html_to_blocks(&normalized);

    let mut blocks: Vec<Value> = Vec::new();
    let mut index = 0usize;
    let mut blocks_truncated = false;

    while index < parsed.len() {
        // Reserve one slot for the truncation marker so the final vector
        // never exceeds MAX_HTML_BLOCKS.
        if blocks.len() >= MAX_HTML_BLOCKS - 1 {
            blocks_truncated = true;
            break;
        }
        match &parsed[index] {
            MailBlock::Heading(level, spans) => {
                let text = spans_to_markdown(spans);
                let text = text.trim();
                if !text.is_empty() {
                    blocks.push(heading_block((*level).clamp(1, 3), text));
                }
                index += 1;
            }
            MailBlock::Paragraph(spans) => {
                let text = spans_to_markdown(spans);
                let text = text.trim();
                if !text.is_empty() {
                    blocks.push(paragraph_block(text));
                }
                index += 1;
            }
            MailBlock::Quote(spans) => {
                let text = spans_to_markdown(spans);
                let text = text.trim();
                if !text.is_empty() {
                    blocks.push(callout_block(text));
                }
                index += 1;
            }
            MailBlock::Rule => {
                blocks.push(paragraph_block("---"));
                index += 1;
            }
            MailBlock::Bullet(_) => {
                // Gather the whole run of consecutive list items into one block.
                let mut items: Vec<String> = Vec::new();
                while let Some(MailBlock::Bullet(spans)) = parsed.get(index) {
                    let text = spans_to_markdown(spans);
                    let text = text.trim();
                    if !text.is_empty() {
                        items.push(text.to_string());
                    }
                    index += 1;
                }
                if items.is_empty() {
                    continue;
                }
                if items.iter().all(|item| parse_task_marker(item).is_some()) {
                    let todo_items: Vec<Value> = items
                        .iter()
                        .enumerate()
                        .map(|(item_index, item)| {
                            let (done, text) =
                                parse_task_marker(item).unwrap_or((false, item.as_str()));
                            json!({
                                "id": format!("task_{item_index}"),
                                "text": text,
                                "done": done,
                                "status": if done { "done" } else { "todo" },
                            })
                        })
                        .collect();
                    blocks.push(json!({
                        "id": new_block_id("todo_list"),
                        "type": "todo_list",
                        "data": { "title": "", "items": todo_items }
                    }));
                } else {
                    let lines: Vec<String> =
                        items.iter().map(|item| format!("- {item}")).collect();
                    blocks.push(paragraph_block(&lines.join("\n")));
                }
            }
        }
    }

    if blocks.is_empty() {
        return blocks;
    }
    if blocks_truncated || input_truncated {
        blocks.push(paragraph_block(TRUNCATION_NOTICE));
    }
    blocks
}

/// Keep at most [`MAX_HTML_CHARS`] chars of the input on a char boundary.
fn cap_html(html: &str) -> (&str, bool) {
    if html.chars().count() <= MAX_HTML_CHARS {
        return (html, false);
    }
    match html.char_indices().nth(MAX_HTML_CHARS) {
        Some((byte_index, _)) => (&html[..byte_index], true),
        None => (html, false),
    }
}

/// Turn `<input type="checkbox" checked>` inside list items into a literal
/// `[x] ` / `[ ] ` prefix, so the tag reader keeps the task state instead of
/// silently dropping it. ASCII-lowercasing preserves byte offsets.
fn normalize_checkboxes(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(relative) = lower[cursor..].find("<input") {
        let start = cursor + relative;
        let Some(close_relative) = lower[start..].find('>') else {
            break;
        };
        let end = start + close_relative + 1;
        let tag_lower = &lower[start..end];
        let after_name = &lower[start + "<input".len()..end];
        let is_input_tag = after_name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_whitespace() || ch == '/' || ch == '>');
        if is_input_tag && tag_lower.contains("checkbox") {
            out.push_str(&html[cursor..start]);
            let checked = tag_lower.contains("checked");
            out.push_str(if checked { "[x] " } else { "[ ] " });
        } else {
            out.push_str(&html[cursor..end]);
        }
        cursor = end;
    }
    out.push_str(&html[cursor..]);
    out
}

/// Render mail spans as inline Markdown that `links::inline_spans` understands.
fn spans_to_markdown(spans: &[Span]) -> String {
    let mut out = String::new();
    for span in spans {
        let text = span.text.as_str();
        if text.is_empty() {
            continue;
        }
        if text.trim().is_empty() {
            out.push_str(text);
            continue;
        }
        // Keep boundary whitespace outside the markers: `**bold** word`.
        let lead_len = text.len() - text.trim_start().len();
        let trail_len = text.len() - text.trim_end().len();
        let lead = &text[..lead_len];
        let trail = &text[text.len() - trail_len..];
        let core = &text[lead_len..text.len() - trail_len];

        out.push_str(lead);
        let mut rendered = core.to_string();
        if span.code {
            if !rendered.contains('`') {
                rendered = format!("`{rendered}`");
            }
        } else if span.bold && span.italic {
            rendered = format!("***{rendered}***");
        } else if span.bold {
            rendered = format!("**{rendered}**");
        } else if span.italic {
            rendered = format!("*{rendered}*");
        }
        if let Some(url) = span.link.as_deref() {
            let scheme_ok = url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("mailto:");
            if scheme_ok && !core.is_empty() {
                let label_ok = !core.contains('[')
                    && !core.contains(']')
                    && !core.contains('\n')
                    && !core.contains('\r');
                let url_ok = !url.contains(')') && !url.contains('\n') && !url.contains('\r');
                if label_ok && url_ok {
                    rendered = format!("[{rendered}]({url})");
                } else {
                    rendered = format!("{rendered} ({url})");
                }
            }
        }
        out.push_str(&rendered);
        out.push_str(trail);
    }
    out
}

/// `[ ] text` / `[x] text` → `(done, text)`. Markers without the space are
/// ordinary text (so `[x]yz` stays verbatim).
fn parse_task_marker(text: &str) -> Option<(bool, &str)> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('[')?;
    let (done, after) = if let Some(after) = rest.strip_prefix(' ') {
        (false, after)
    } else if let Some(after) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
        (true, after)
    } else {
        return None;
    };
    let after = after.strip_prefix(']')?;
    if !(after.is_empty() || after.starts_with(' ') || after.starts_with('\t')) {
        return None;
    }
    Some((done, after.trim()))
}

fn heading_block(level: u8, text: &str) -> Value {
    json!({
        "id": new_block_id("heading"),
        "type": "heading",
        "data": { "level": level, "text": text }
    })
}

fn paragraph_block(text: &str) -> Value {
    json!({
        "id": new_block_id("paragraph"),
        "type": "paragraph",
        "data": { "text": text }
    })
}

fn callout_block(content: &str) -> Value {
    json!({
        "id": new_block_id("callout"),
        "type": "callout",
        "data": { "title": "", "content": content, "icon": "quote", "tone": "blue" }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::{inline_spans, InlineKind};

    fn types(blocks: &[Value]) -> Vec<&str> {
        blocks
            .iter()
            .map(|block| block["type"].as_str().expect("block type"))
            .collect()
    }

    fn text_of(block: &Value) -> &str {
        block["data"]["text"].as_str().unwrap_or("")
    }

    #[test]
    fn headings_clamp_to_three_levels() {
        let blocks = html_to_blocks(
            "<h1>One</h1><h2>Two</h2><h3>Three</h3><h4>Four</h4><h6>Six</h6>",
        );
        assert_eq!(
            types(&blocks),
            vec!["heading", "heading", "heading", "heading", "heading"]
        );
        let levels: Vec<u64> = blocks
            .iter()
            .map(|block| block["data"]["level"].as_u64().unwrap())
            .collect();
        assert_eq!(levels, vec![1, 2, 3, 3, 3]);
        assert_eq!(text_of(&blocks[0]), "One");
        assert_eq!(text_of(&blocks[4]), "Six");
        for block in &blocks {
            let id = block["id"].as_str().unwrap();
            assert!(id.starts_with("blk_native_heading_"), "unexpected id {id}");
        }
    }

    #[test]
    fn paragraphs_keep_inline_markdown_for_links_renderer() {
        let blocks = html_to_blocks(
            "<p>Hello <b>bold</b> and <i>ital</i> and <code>x()</code> and \
             <a href=\"https://example.com/a\">site</a>.</p>",
        );
        assert_eq!(types(&blocks), vec!["paragraph"]);
        let text = text_of(&blocks[0]);
        assert_eq!(
            text,
            "Hello **bold** and *ital* and `x()` and [site](https://example.com/a)."
        );
        let kinds: Vec<InlineKind> = inline_spans(text).into_iter().map(|s| s.kind).collect();
        assert!(kinds.iter().any(|k| matches!(k, InlineKind::Bold)));
        assert!(kinds.iter().any(|k| matches!(k, InlineKind::Italic)));
        assert!(kinds.iter().any(|k| matches!(k, InlineKind::Code)));
        assert!(kinds
            .iter()
            .any(|k| matches!(k, InlineKind::ExternalLink { .. })));

        // Bold + italic together uses the *** form inline_spans parses.
        let blocks = html_to_blocks("<p><strong><em>both</em></strong></p>");
        assert_eq!(text_of(&blocks[0]), "***both***");
        assert!(inline_spans(text_of(&blocks[0]))
            .iter()
            .any(|s| matches!(s.kind, InlineKind::BoldItalic)));
    }

    #[test]
    fn bold_keeps_surrounding_spaces_outside_markers() {
        let blocks = html_to_blocks("<p>Total: <strong>42 €</strong> due.</p>");
        assert_eq!(text_of(&blocks[0]), "Total: **42 €** due.");
    }

    #[test]
    fn links_are_limited_to_safe_schemes() {
        let blocks = html_to_blocks(
            "<p><a href=\"https://example.com\">site</a> \
             <a href=\"mailto:a@b.c\">mail</a> \
             <a href=\"javascript:alert(1)\">bad</a> \
             <a href=\"data:text/html,evil\">data</a></p>",
        );
        let text = text_of(&blocks[0]);
        assert!(text.contains("[site](https://example.com)"));
        assert!(text.contains("[mail](mailto:a@b.c)"));
        assert!(text.contains("bad"));
        assert!(!text.contains("javascript:"));
        assert!(!text.contains("data:text"));
        assert!(!text.contains("](javascript"));
    }

    #[test]
    fn script_style_and_comments_are_stripped() {
        let html = "<!doctype html><html><head><style>p{color:red}</style>\
                    <script>alert('secret')</script></head><body>\
                    <!-- hidden comment --><p>Visible</p>\
                    <script type=\"module\">let x = 1 < 2;</script></body></html>";
        let blocks = html_to_blocks(html);
        let all: String = blocks
            .iter()
            .map(|b| {
                format!(
                    "{} {}",
                    text_of(b),
                    b["data"]["content"].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all.contains("Visible"));
        for forbidden in ["alert", "color:red", "hidden comment", "let x"] {
            assert!(!all.contains(forbidden), "leaked {forbidden:?}: {all:?}");
        }
    }

    #[test]
    fn entities_are_decoded() {
        let blocks = html_to_blocks(
            "<p>Tom &amp; Jerry &mdash; &laquo;ok&raquo; &#8212; &#x2713; &lt;tag&gt;</p>",
        );
        assert_eq!(types(&blocks), vec!["paragraph"]);
        let text = text_of(&blocks[0]);
        assert!(text.contains("Tom & Jerry — «ok» — ✓ <tag>"), "{text:?}");
        assert!(!text.contains("&amp;"));
        assert!(!text.contains("&mdash;"));
    }

    #[test]
    fn blockquote_becomes_callout() {
        let blocks = html_to_blocks("<blockquote>Quoted <b>text</b></blockquote>");
        assert_eq!(types(&blocks), vec!["callout"]);
        assert_eq!(blocks[0]["data"]["content"], "Quoted **text**");
        assert_eq!(blocks[0]["data"]["title"], "");
        assert_eq!(blocks[0]["data"]["tone"], "blue");
        assert_eq!(blocks[0]["data"]["icon"], "quote");
        assert!(blocks[0]["id"]
            .as_str()
            .unwrap()
            .starts_with("blk_native_callout_"));
    }

    #[test]
    fn lists_become_bullet_paragraphs() {
        let blocks =
            html_to_blocks("<p>Before</p><ul><li>one</li><li><b>two</b></li></ul><p>After</p>");
        assert_eq!(types(&blocks), vec!["paragraph", "paragraph", "paragraph"]);
        assert_eq!(text_of(&blocks[0]), "Before");
        assert_eq!(text_of(&blocks[1]), "- one\n- **two**");
        assert_eq!(text_of(&blocks[2]), "After");

        // Ordered lists flatten to the same bullet lines (numbers not kept).
        let ordered = html_to_blocks("<ol><li>first</li><li>second</li></ol>");
        assert_eq!(types(&ordered), vec!["paragraph"]);
        assert_eq!(text_of(&ordered[0]), "- first\n- second");
    }

    #[test]
    fn checkbox_lists_become_todo_list() {
        let blocks = html_to_blocks(
            "<ul><li><input type=\"checkbox\" checked> done task</li>\
             <li><input type=\"checkbox\"> open task</li></ul>",
        );
        assert_eq!(types(&blocks), vec!["todo_list"]);
        assert_eq!(blocks[0]["data"]["title"], "");
        let items = blocks[0]["data"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "task_0");
        assert_eq!(items[0]["text"], "done task");
        assert_eq!(items[0]["done"], true);
        assert_eq!(items[0]["status"], "done");
        assert_eq!(items[1]["id"], "task_1");
        assert_eq!(items[1]["text"], "open task");
        assert_eq!(items[1]["done"], false);
        assert_eq!(items[1]["status"], "todo");

        // Literal markers work too, and mixed lists stay a plain bullet list.
        let literal = html_to_blocks("<ul><li>[ ] alpha</li><li>[x] beta</li></ul>");
        assert_eq!(types(&literal), vec!["todo_list"]);
        assert_eq!(literal[0]["data"]["items"][1]["text"], "beta");
        let mixed = html_to_blocks("<ul><li>[ ] alpha</li><li>plain</li></ul>");
        assert_eq!(types(&mixed), vec!["paragraph"]);
        assert_eq!(text_of(&mixed[0]), "- [ ] alpha\n- plain");
    }

    #[test]
    fn horizontal_rule_becomes_rule_paragraph() {
        let blocks = html_to_blocks("<p>a</p><hr><p>b</p>");
        assert_eq!(types(&blocks), vec!["paragraph", "paragraph", "paragraph"]);
        assert_eq!(text_of(&blocks[1]), "---");
    }

    #[test]
    fn tables_flatten_honestly_into_paragraphs() {
        let blocks = html_to_blocks(
            "<table><tr><td>Name</td><td>Qty</td></tr>\
             <tr><td>Bolt</td><td>12</td></tr></table><p>After</p>",
        );
        // No data_grid_view claim: cells are read as plain paragraphs in order.
        assert_eq!(
            types(&blocks),
            vec![
                "paragraph",
                "paragraph",
                "paragraph",
                "paragraph",
                "paragraph"
            ]
        );
        let texts: Vec<&str> = blocks.iter().map(text_of).collect();
        assert_eq!(texts, vec!["Name", "Qty", "Bolt", "12", "After"]);
    }

    #[test]
    fn cyrillic_text_after_ampersand_imports_without_panicking() {
        let html = "<h1>Отчёт R&D</h1><p>Ссылка: <a href=\"/x?a=1&b=Привет\">поиск</a></p>\
                    <p>Цена &amp; срок: &laquo;завтра&raquo; — R&D Привет</p>";
        let blocks = html_to_blocks(html);
        assert!(!blocks.is_empty());
        let dump = serde_json::to_string(&blocks).unwrap();
        assert!(dump.contains("Отчёт R&amp;D") || dump.contains("Отчёт R&D"));
        assert!(dump.contains("R&D Привет"));
    }

    #[test]
    fn empty_or_script_only_html_yields_no_blocks_and_never_panics() {
        assert!(html_to_blocks("").is_empty());
        assert!(html_to_blocks("   \n\t  ").is_empty());
        assert!(html_to_blocks("<script>alert(1)</script>").is_empty());
        assert!(html_to_blocks("<style>p{}</style><!-- x -->").is_empty());
        assert!(html_to_blocks("<html><body></body></html>").is_empty());
        // Odd, unclosed markup still produces readable text rather than panicking.
        let odd = html_to_blocks("<p>unclosed <b>bold</p><div>text");
        assert!(!odd.is_empty());
        assert!(odd.iter().any(|b| text_of(b).contains("unclosed")));
    }

    #[test]
    fn plain_text_without_tags_becomes_a_paragraph() {
        let blocks = html_to_blocks("just some text &amp; more");
        assert_eq!(types(&blocks), vec!["paragraph"]);
        assert_eq!(text_of(&blocks[0]), "just some text & more");
    }

    #[test]
    fn block_count_is_capped_at_5000() {
        let mut html = String::new();
        for index in 0..(MAX_HTML_BLOCKS + 25) {
            html.push_str(&format!("<p>p{index}</p>"));
        }
        let blocks = html_to_blocks(&html);
        assert_eq!(blocks.len(), MAX_HTML_BLOCKS);
        assert_eq!(blocks[0]["type"], "paragraph");
        assert_eq!(text_of(&blocks[0]), "p0");
        assert_eq!(text_of(&blocks[MAX_HTML_BLOCKS - 1]), TRUNCATION_NOTICE);
        // Every block still has a unique id.
        let mut ids = std::collections::HashSet::new();
        for block in &blocks {
            assert!(ids.insert(block["id"].as_str().unwrap().to_string()));
        }
    }

    #[test]
    fn input_is_capped_at_500k_chars_on_a_char_boundary() {
        let prefix = "<p>";
        let mut html = String::from(prefix);
        html.push_str(&"é".repeat(MAX_HTML_CHARS + 2_000));
        html.push_str("</p>");
        let blocks = html_to_blocks(&html);
        assert_eq!(types(&blocks), vec!["paragraph", "paragraph"]);
        let text = text_of(&blocks[0]);
        assert_eq!(text.chars().count(), MAX_HTML_CHARS - prefix.chars().count());
        assert!(text.chars().all(|ch| ch == 'é'));
        assert_eq!(text_of(&blocks[1]), TRUNCATION_NOTICE);
    }
}
