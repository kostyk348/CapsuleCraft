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

use crate::mime::{block_type, Capsule};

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
}
