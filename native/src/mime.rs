//! Minimal, dependency-light MIME layer for the native prototype.
//!
//! The web app remains the source of truth for the `.eml` layout. This module
//! writes the same shape: RFC 5322 headers, a `multipart/mixed` root, a
//! `canvas_state.json` payload and optional attachment parts. Parsing is
//! intentionally focused on CapsuleCraft capsules; arbitrary HTML newsletters are
//! reported as non-native and opened read-only instead of being silently
//! rewritten with a lossy HTML-to-text conversion.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default)]
pub struct Attachment {
    pub name: String,
    pub cid: String,
    pub mime_type: String,
    /// Decoded text. Binary parts are lossy here; `raw_b64` is what we write back.
    pub content: String,
    pub size_bytes: usize,
    pub raw_b64: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Capsule {
    pub message_id: String,
    pub subject: String,
    pub from: String,
    pub to: String,
    pub date: String,
    pub timestamp: i64,
    pub in_reply_to: Option<String>,
    pub parent_id: Option<String>,
    pub references: Vec<String>,
    pub tags: Vec<String>,
    pub status: String,
    pub file_name: String,
    pub blocks: Vec<Value>,
    /// Full-page canvas ("Страница | Канвас"): `{"elements":[…],"view":{…}}`
    /// stored as the `page-canvas.json` part; `None` on every ordinary page.
    pub page_canvas: Option<Value>,
    pub attachments: Vec<Attachment>,
    /// True when this file carried a CapsuleCraft canvas payload and can be saved
    /// back without destroying unknown blocks.
    pub native: bool,
    pub parse_note: Option<String>,
    /// Decoded `text/plain` part of an imported email (read-only pages only).
    pub plain_body: Option<String>,
    /// Raw `text/html` part of an imported email (read-only pages only).
    pub html_body: Option<String>,
    /// The exact bytes this page was parsed from, so an imported email can be
    /// exported without a lossy re-assembly. Native pages regenerate instead.
    pub raw_eml: Option<String>,
}

impl Capsule {
    pub fn blank(message_id: String, file_name: String, subject: String) -> Self {
        let now = Utc::now();
        Self {
            message_id,
            subject,
            from: "Local user <user@capsuleos.local>".to_string(),
            to: "CapsuleCraft Vault <vault@capsuleos.local>".to_string(),
            date: now.to_rfc2822(),
            timestamp: now.timestamp_millis(),
            in_reply_to: None,
            parent_id: None,
            references: Vec::new(),
            tags: Vec::new(),
            status: "Active".to_string(),
            file_name,
            blocks: vec![json!({
                "id": new_block_id("paragraph"),
                "type": "paragraph",
                "data": { "text": "" }
            })],
            page_canvas: None,
            attachments: Vec::new(),
            native: true,
            parse_note: None,
            plain_body: None,
            html_body: None,
            raw_eml: None,
        }
    }
}

impl Capsule {
    /// Bytes to write when the user exports or opens this page as MIME.
    /// Native pages are regenerated so edits are never stale; imported emails
    /// are returned byte-for-byte because they are never rewritten.
    pub fn export_eml(&self) -> String {
        if self.native {
            assemble_eml(self)
        } else {
            self.raw_eml.clone().unwrap_or_else(|| assemble_eml(self))
        }
    }
}

pub fn new_block_id(kind: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("blk_native_{kind}_{nanos}")
}

pub fn block_type(block: &Value) -> &str {
    block
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
}

pub fn block_data_text(block: &Value) -> String {
    block
        .get("data")
        .and_then(|d| d.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn set_block_text(block: &mut Value, text: String) {
    if !block.get("data").is_some_and(Value::is_object) {
        block["data"] = json!({});
    }
    block["data"]["text"] = Value::String(text);
}

pub fn parse_eml(raw: &str, file_name: &str, fallback_timestamp: i64) -> Capsule {
    let (raw_headers, raw_body) = split_headers_body(raw);
    let headers = parse_headers(raw_headers);

    let message_id = headers
        .get("message-id")
        .cloned()
        .unwrap_or_else(|| format!("<{}@vault.local>", file_name.replace('.', "-")));
    let subject = decode_rfc2047(
        headers
            .get("subject")
            .map(String::as_str)
            .unwrap_or("Untitled Capsule"),
    );
    let from = decode_rfc2047(
        headers
            .get("from")
            .map(String::as_str)
            .unwrap_or("Unknown <unknown@local>"),
    );
    let to = decode_rfc2047(
        headers
            .get("to")
            .map(String::as_str)
            .unwrap_or("CapsuleCraft Vault <vault@local>"),
    );
    let date = headers
        .get("date")
        .cloned()
        .unwrap_or_else(|| Utc::now().to_rfc2822());
    let timestamp = DateTime::parse_from_rfc2822(&date)
        .map(|d| d.timestamp_millis())
        .unwrap_or(fallback_timestamp);

    let in_reply_to = headers.get("in-reply-to").cloned();
    let parent_id = headers
        .get("x-capsule-page-parent")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let references = headers
        .get("references")
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let tags = headers
        .get("x-capsule-tags")
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let status = headers
        .get("x-capsule-status")
        .cloned()
        .unwrap_or_else(|| "Active".to_string());

    let boundary = headers
        .get("content-type")
        .and_then(|ct| header_param(ct, "boundary"));

    let mut blocks: Vec<Value> = Vec::new();
    let mut native = false;
    let mut parse_note = None;
    // Page-mode canvas ("Страница | Канвас"): a full-page diagram stored
    // beside the block payload; absent on every ordinary page.
    let page_canvas: Option<Value> = extract_json_part(raw_body, "page-canvas.json")
        .and_then(|json| serde_json::from_str::<Value>(&json).ok());
    if let Some(canvas) = extract_canvas_json(raw_body) {
        match serde_json::from_str::<Value>(&canvas) {
            Ok(value) => match value.get("blocks").and_then(Value::as_array) {
                Some(list) => {
                    blocks = list.clone();
                    native = true;
                }
                None => {
                    parse_note =
                        Some("canvas_state.json has no blocks array; opened read-only".to_string());
                }
            },
            Err(err) => {
                parse_note = Some(format!("canvas_state.json is not valid JSON: {err}"));
            }
        }
    } else {
        parse_note = Some(
            "No CapsuleCraft canvas payload. This imported email is rendered as text and never rewritten."
                .to_string(),
        );
    }

    let attachments = if native {
        parse_attachments(boundary.as_deref(), raw_body)
    } else {
        // Imported emails keep their parts visible, but the page itself stays
        // read-only: nothing here is ever written back.
        parse_attachments(boundary.as_deref(), raw_body)
    };

    let (plain_body, html_body) = if native {
        (None, None)
    } else {
        let body = external_body(raw);
        (body.plain, body.html)
    };

    Capsule {
        message_id,
        subject,
        from,
        to,
        date,
        timestamp,
        in_reply_to,
        parent_id,
        references,
        tags,
        page_canvas,
        status,
        file_name: file_name.to_string(),
        blocks,
        attachments,
        native,
        parse_note,
        plain_body,
        html_body,
        raw_eml: Some(raw.to_string()),
    }
}

/// The readable parts of an imported email.
#[derive(Clone, Debug, Default)]
pub struct ExternalBody {
    pub plain: Option<String>,
    pub html: Option<String>,
}

/// Walk `multipart/*` up to a sane depth and return the first `text/plain` and
/// `text/html` parts. Quoted-printable and base64 are decoded; charset is
/// respected when it is one of the encodings `encoding_rs`-free decoding can
/// handle (UTF-8, Latin-1, Windows-1251 subset).
pub fn external_body(raw: &str) -> ExternalBody {
    let (raw_headers, raw_body) = split_headers_body(raw);
    let headers = parse_headers(raw_headers);
    let content_type = headers
        .get("content-type")
        .cloned()
        .unwrap_or_else(|| "text/plain".to_string());
    let boundary = header_param(&content_type, "boundary");
    let mut body = ExternalBody::default();
    collect_text_parts(
        boundary.as_deref(),
        raw_body,
        0,
        headers.get("content-transfer-encoding"),
        Some(content_type.as_str()),
        &mut body,
    );
    body
}

fn collect_text_parts(
    boundary: Option<&str>,
    body: &str,
    depth: usize,
    top_encoding: Option<&String>,
    top_type: Option<&str>,
    out: &mut ExternalBody,
) {
    if depth > 4 {
        return;
    }
    let Some(boundary) = boundary else {
        let mime = top_type
            .unwrap_or("text/plain")
            .split(';')
            .next()
            .unwrap_or("text/plain")
            .trim()
            .to_ascii_lowercase();
        if !mime.starts_with("text/") {
            return;
        }
        let decoded = decode_part(
            body,
            top_encoding.map(String::as_str).unwrap_or(""),
            top_type.unwrap_or("text/plain"),
        );
        if mime == "text/html" {
            if out.html.is_none() {
                out.html = Some(decoded);
            }
        } else if out.plain.is_none() {
            out.plain = Some(decoded);
        }
        return;
    };

    let delimiter = format!("--{boundary}");
    for raw_part in body.split(&delimiter) {
        let part = raw_part.trim_start_matches("\r\n").trim_start_matches('\n');
        if part.is_empty() || part.starts_with("--") {
            continue;
        }
        let (raw_headers, raw_body) = split_headers_body(part);
        let headers = parse_headers(raw_headers);
        let content_type = headers
            .get("content-type")
            .cloned()
            .unwrap_or_else(|| "text/plain".to_string());
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or("text/plain")
            .trim()
            .to_ascii_lowercase();
        let nested = header_param(&content_type, "boundary");
        if mime.starts_with("multipart/") {
            collect_text_parts(nested.as_deref(), raw_body, depth + 1, None, None, out);
            continue;
        }
        let is_attachment = headers
            .get("content-disposition")
            .map(|value| value.to_ascii_lowercase().contains("attachment"))
            .unwrap_or(false);
        if is_attachment {
            continue;
        }
        let raw_body = raw_body
            .strip_suffix("\r\n")
            .or_else(|| raw_body.strip_suffix('\n'))
            .unwrap_or(raw_body);
        let decoded = decode_part(
            raw_body,
            headers
                .get("content-transfer-encoding")
                .map(String::as_str)
                .unwrap_or(""),
            &content_type,
        );
        if mime == "text/html" && out.html.is_none() {
            out.html = Some(decoded);
        } else if mime == "text/plain" && out.plain.is_none() {
            out.plain = Some(decoded);
        }
    }
}

fn decode_part(body: &str, encoding: &str, content_type: &str) -> String {
    let charset = header_param(content_type, "charset").unwrap_or_else(|| "utf-8".to_string());
    let encoding = encoding.trim().to_ascii_lowercase();
    let bytes = match encoding.as_str() {
        "base64" => {
            let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            BASE64
                .decode(compact)
                .unwrap_or_else(|_| body.as_bytes().to_vec())
        }
        "quoted-printable" => decode_q_encoding(body),
        _ => body.as_bytes().to_vec(),
    };
    decode_charset(&bytes, &charset)
}

#[derive(Serialize)]
struct CanvasState<'a> {
    version: &'static str,
    generator: &'static str,
    #[serde(rename = "messageId")]
    message_id: &'a str,
    subject: &'a str,
    tags: &'a [String],
    blocks: &'a [Value],
}

pub fn assemble_eml(capsule: &Capsule) -> String {
    let seed = format!(
        "{}|{}|{}|{}",
        capsule.message_id,
        capsule.subject,
        capsule.blocks.len(),
        capsule.attachments.len()
    );
    let root_boundary = format!("BOUNDARY_ROOT_{}", stable_hash(&seed));
    let payload_boundary = format!(
        "BOUNDARY_PAYLOAD_{}",
        stable_hash(&format!("{seed}|payload"))
    );

    let mut headers: Vec<String> = vec![
        format!("From: {}", clean_header(&capsule.from)),
        format!("To: {}", clean_header(&capsule.to)),
        format!("Subject: {}", clean_header(&capsule.subject)),
        format!("Date: {}", clean_header(&capsule.date)),
        format!("Message-ID: {}", clean_header(&capsule.message_id)),
    ];

    if let Some(parent) = &capsule.in_reply_to {
        headers.push(format!("In-Reply-To: {}", clean_header(parent)));
    }
    if let Some(parent) = &capsule.parent_id {
        headers.push(format!("X-Capsule-Page-Parent: {}", clean_header(parent)));
    }
    if !capsule.references.is_empty() {
        let refs = capsule
            .references
            .iter()
            .map(|s| clean_header(s))
            .collect::<Vec<_>>()
            .join(" ");
        headers.push(format!("References: {refs}"));
    }
    if !capsule.tags.is_empty() {
        let tags = capsule
            .tags
            .iter()
            .map(|s| clean_header(s))
            .collect::<Vec<_>>()
            .join(", ");
        headers.push(format!("X-Capsule-Tags: {tags}"));
    }
    headers.push(format!(
        "X-Capsule-Status: {}",
        clean_header(&capsule.status)
    ));
    headers.push("MIME-Version: 1.0".to_string());
    headers.push(format!(
        "Content-Type: multipart/mixed; boundary=\"{root_boundary}\""
    ));

    let canvas = CanvasState {
        version: "1.0",
        generator: "CapsuleCraft Native egui prototype (Zero-DB Pure-MIME)",
        message_id: &capsule.message_id,
        subject: &capsule.subject,
        tags: &capsule.tags,
        blocks: &capsule.blocks,
    };
    let canvas_json = serde_json::to_string_pretty(&canvas).unwrap_or_else(|_| "{}".to_string());
    let html = generate_html(capsule);
    // Pictures referenced by the note ship inline inside a multipart/related
    // HTML part (Content-ID + cid: URLs): the letter opens with its images in
    // place, and the loose attachment list keeps only the non-inline files.
    let inline_images = collect_inline_images(capsule);
    let related_boundary = format!(
        "BOUNDARY_RELATED_{}",
        stable_hash(&format!("{seed}|related"))
    );
    let html_part = if inline_images.is_empty() {
        format!(
            "--{payload_boundary}\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Disposition: inline\r\n\r\n{html}"
        )
    } else {
        let mut related = format!(
            "--{related_boundary}\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Disposition: inline\r\n\r\n{html}"
        );
        for image in &inline_images {
            let (encoding, payload) = attachment_payload(image.attachment);
            related.push_str(&format!(
                "\r\n--{related_boundary}\r\nContent-Type: {}; name=\"{}\"\r\nContent-ID: <{}>\r\nContent-Disposition: inline; filename=\"{}\"\r\nContent-Transfer-Encoding: {}\r\n\r\n{}",
                clean_header(&image.attachment.mime_type),
                clean_header(&image.attachment.name),
                clean_header(&image.cid),
                clean_header(&image.attachment.name),
                encoding,
                payload
            ));
        }
        related.push_str(&format!("\r\n--{related_boundary}--"));
        format!(
            "--{payload_boundary}\r\nContent-Type: multipart/related; boundary=\"{related_boundary}\"; type=\"text/html\"\r\n\r\n{related}"
        )
    };

    let alternative = [
        format!("--{root_boundary}"),
        format!("Content-Type: multipart/alternative; boundary=\"{payload_boundary}\""),
        String::new(),
        format!("--{payload_boundary}"),
        "Content-Type: application/json; name=\"canvas_state.json\"".to_string(),
        "Content-Disposition: inline; filename=\"canvas_state.json\"".to_string(),
        String::new(),
        canvas_json,
        String::new(),
        html_part,
        String::new(),
        format!("--{payload_boundary}--"),
    ]
    .join("\r\n");

    let mut parts = vec![alternative];

    // Page-mode canvas: a full-page diagram, stored as its own JSON part so
    // the .eml stays a plain flat file every editor can open.
    if let Some(page_canvas) = &capsule.page_canvas {
        let page_json =
            serde_json::to_string_pretty(page_canvas).unwrap_or_else(|_| "{}".to_string());
        parts.push(
            [
                format!("--{root_boundary}"),
                "Content-Type: application/json; name=\"page-canvas.json\"".to_string(),
                "Content-Disposition: inline; filename=\"page-canvas.json\"".to_string(),
                String::new(),
                page_json,
            ]
            .join("\r\n"),
        );
    }

    let inlined_cids: Vec<String> = inline_images.iter().map(|img| img.cid.clone()).collect();
    for attachment in &capsule.attachments {
        let cid = clean_cid(&attachment.cid);
        if inlined_cids.iter().any(|inlined| inlined == &cid) {
            // Already embedded inline in the HTML part above.
            continue;
        }
        let (encoding, payload) = attachment_payload(attachment);
        parts.push(
            [
                format!("--{root_boundary}"),
                format!(
                    "Content-Type: {}; name=\"{}\"",
                    clean_header(&attachment.mime_type),
                    clean_header(&attachment.name)
                ),
                format!("Content-ID: <{}>", clean_header(&cid)),
                format!(
                    "Content-Disposition: attachment; filename=\"{}\"",
                    clean_header(&attachment.name)
                ),
                format!("Content-Transfer-Encoding: {encoding}"),
                String::new(),
                payload,
            ]
            .join("\r\n"),
        );
    }

    parts.push(format!("--{root_boundary}--"));
    format!("{}\r\n\r\n{}", headers.join("\r\n"), parts.join("\r\n"))
}

/// Transfer encoding + payload text for one attachment part.
fn attachment_payload(attachment: &Attachment) -> (String, String) {
    match &attachment.raw_b64 {
        Some(raw) => ("base64".to_string(), raw.trim().to_string()),
        None if needs_base64(&attachment.content) => (
            "base64".to_string(),
            BASE64.encode(attachment.content.as_bytes()),
        ),
        None => ("8bit".to_string(), attachment.content.clone()),
    }
}

/// One image the note embeds. It ships inline inside the HTML part
/// (`multipart/related` + `Content-ID` + `cid:` URL) instead of as a loose
/// attachment, so a mail client shows the picture in place.
struct InlineImage<'a> {
    attachment: &'a Attachment,
    cid: String,
    caption: String,
    width: Option<u32>,
}

fn clean_cid(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_start_matches("cid:")
        .trim()
        .to_string()
}

/// Scan `![alt](target)` tokens in a text.
fn markdown_images(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(open) = text[cursor..].find("![") {
        let start = cursor + open + 2;
        let Some(mid) = text[start..].find("](") else {
            break;
        };
        let alt_end = start + mid;
        let target_start = alt_end + 2;
        let Some(close) = text[target_start..].find(')') else {
            break;
        };
        let target_end = target_start + close;
        let alt = &text[start..alt_end];
        let target = &text[target_start..target_end];
        if !alt.contains('\n') && !target.contains('\n') && !target.trim().is_empty() {
            out.push((alt.to_string(), target.trim().to_string()));
        }
        cursor = target_end + 1;
        if cursor >= text.len() {
            break;
        }
    }
    out
}

/// Images the note embeds: image blocks plus inline `![alt](cid:…)` mentions
/// in any text. Only attachments that actually exist are returned.
fn collect_inline_images(capsule: &Capsule) -> Vec<InlineImage<'_>> {
    let mut out: Vec<InlineImage<'_>> = Vec::new();
    let mut add = |raw_cid: &str, caption: &str, width: Option<u32>| {
        let clean = clean_cid(raw_cid);
        if clean.is_empty() || out.iter().any(|img| img.cid == clean) {
            return;
        }
        let Some(attachment) = capsule.attachments.iter().find(|att| {
            clean_cid(&att.cid) == clean || att.name.eq_ignore_ascii_case(&clean)
        }) else {
            return;
        };
        out.push(InlineImage {
            attachment,
            cid: clean,
            caption: caption.to_string(),
            width,
        });
    };

    for block in &capsule.blocks {
        let kind = block_type(block);
        let Some(data) = block.get("data") else {
            continue;
        };
        if kind == "image" {
            let cid = data.get("cid").and_then(Value::as_str).unwrap_or("");
            let caption = data.get("caption").and_then(Value::as_str).unwrap_or("");
            let width = data
                .get("width")
                .and_then(Value::as_u64)
                .filter(|w| (1..100).contains(w))
                .map(|w| w as u32);
            add(cid, caption, width);
        }
        for key in ["text", "content", "code", "caption", "transcript"] {
            if let Some(text) = data.get(key).and_then(Value::as_str) {
                for (alt, target) in markdown_images(text) {
                    add(&target, &alt, None);
                }
            }
        }
        if let Some(items) = data.get("items").and_then(Value::as_array) {
            for item in items {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    for (alt, target) in markdown_images(text) {
                        add(&target, &alt, None);
                    }
                }
            }
        }
    }
    out
}

const LETTER_STYLE: &str = r#"
:root { color-scheme: light dark; --bg:#f6f2ea; --paper:#fffdf8; --ink:#23201c; --muted:#7a7266; --rule:#e4dccd; --accent:#1f6feb; --code:#f1ede4; }
@media (prefers-color-scheme: dark) {
  :root { --bg:#14161a; --paper:#1b1e24; --ink:#e9e5dc; --muted:#9a948a; --rule:#2c313a; --accent:#8ab4ff; --code:#232830; }
}
body { margin:0; background:var(--bg); color:var(--ink); font-family: Georgia, "Iowan Old Style", "Palatino Linotype", "Book Antiqua", serif; font-size:17px; line-height:1.65; }
.letter { max-width: 720px; margin: 0 auto; padding: 48px 40px 64px; background: var(--paper); border-left: 1px solid var(--rule); border-right: 1px solid var(--rule); }
h1.title { font-size: 2.1em; line-height: 1.18; margin: 0 0 6px; letter-spacing: -0.01em; }
.meta { color: var(--muted); font-size: 0.82em; margin: 0 0 28px; font-family: -apple-system, "Segoe UI", Roboto, sans-serif; }
h1,h2,h3 { line-height: 1.25; margin: 1.5em 0 0.5em; letter-spacing: -0.01em; }
h1 { font-size: 1.65em; } h2 { font-size: 1.35em; } h3 { font-size: 1.12em; }
p { margin: 0.7em 0; }
a { color: var(--accent); }
.wikilink { color: var(--accent); text-decoration: underline; text-decoration-style: dotted; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.86em; background: var(--code); padding: 1px 4px; border-radius: 4px; }
pre { background: var(--code); border: 1px solid var(--rule); border-radius: 8px; padding: 14px 16px; overflow-x: auto; line-height: 1.5; }
pre code { background: transparent; padding: 0; }
blockquote { margin: 1.1em 0; padding: 10px 16px; border-left: 4px solid var(--accent); background: color-mix(in srgb, var(--accent) 8%, transparent); border-radius: 0 8px 8px 0; }
blockquote p { margin: 0.25em 0; }
.callout-title { font-weight: 700; }
.callout-emerald { border-left-color: #10b981; } .callout-amber { border-left-color: #f59e0b; }
.callout-purple { border-left-color: #a78bfa; } .callout-rose { border-left-color: #fb7185; }
blockquote.quote { border-left-color: var(--muted); background: transparent; font-style: italic; font-size: 1.05em; }
hr.divider { border: 0; border-top: 1px solid var(--rule); width: 55%; margin: 2.2em auto; }
mark { background: #fde68a; color: #23201c; padding: 0 2px; border-radius: 3px; }
figure { margin: 1.4em 0; text-align: center; }
figure img { max-width: 100%; height: auto; border-radius: 6px; border: 1px solid var(--rule); }
figcaption { color: var(--muted); font-size: 0.85em; margin-top: 6px; font-style: italic; }
ul.tasks { list-style: none; padding-left: 0.2em; }
ul.tasks li { margin: 0.3em 0; }
table { border-collapse: collapse; width: 100%; font-size: 0.92em; margin: 1em 0; }
th, td { border: 1px solid var(--rule); padding: 6px 9px; text-align: left; }
th { background: var(--code); }
.math-block { text-align: center; font-family: "Cambria Math", "STIX Two Math", Georgia, serif; font-size: 1.15em; margin: 1em 0; }
.embed-note { color: var(--muted); font-size: 0.86em; }
footer { color: var(--muted); font-size: 0.78em; margin-top: 36px; border-top: 1px solid var(--rule); padding-top: 10px; font-family: -apple-system, "Segoe UI", Roboto, sans-serif; }
"#;

/// The letter as a self-contained book-like HTML page: headings, formatted
/// prose, callouts/quotes, dividers, tasks, code, tables, math source and
/// inline images (`cid:` references resolved by the MIME structure).
fn generate_html(capsule: &Capsule) -> String {
    let mut body = String::new();
    let inline_images = collect_inline_images(capsule);

    for block in &capsule.blocks {
        let kind = block_type(block);
        let data = block.get("data").cloned().unwrap_or(Value::Null);
        let data_str = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or("");
        match kind {
            "heading" => {
                let level = data
                    .get("level")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 3);
                body.push_str(&format!(
                    "<h{level}>{}</h{level}>\n",
                    crate::export::inline_html(data_str("text").trim())
                ));
            }
            "paragraph" => {
                let text = data_str("text").trim();
                if !text.is_empty() {
                    body.push_str(&format!(
                        "<p>{}</p>\n",
                        crate::export::inline_html(text)
                    ));
                }
            }
            "callout" => {
                let tone = match data_str("tone").trim() {
                    "emerald" => "emerald",
                    "amber" => "amber",
                    "purple" => "purple",
                    "rose" => "rose",
                    _ => "blue",
                };
                let is_quote = data_str("icon").trim() == "quote";
                let title = data_str("title").trim();
                let mut content = data_str("content");
                if content.trim().is_empty() {
                    content = data_str("text");
                }
                if is_quote {
                    body.push_str("<blockquote class=\"quote\">\n");
                } else {
                    body.push_str(&format!("<blockquote class=\"callout callout-{tone}\">\n"));
                }
                if !title.is_empty() {
                    body.push_str(&format!(
                        "<p class=\"callout-title\">{}</p>\n",
                        crate::export::inline_html(title)
                    ));
                }
                for para in content.trim().split("\n\n") {
                    let para = para.trim();
                    if !para.is_empty() {
                        body.push_str(&format!(
                            "<p>{}</p>\n",
                            crate::export::inline_html(para).replace('\n', "<br>\n")
                        ));
                    }
                }
                body.push_str("</blockquote>\n");
            }
            "divider" => body.push_str("<hr class=\"divider\">\n"),
            "todo_list" => {
                let title = data_str("title").trim();
                if !title.is_empty() {
                    body.push_str(&format!(
                        "<h3>{}</h3>\n",
                        crate::export::inline_html(title)
                    ));
                }
                body.push_str("<ul class=\"tasks\">\n");
                if let Some(items) = data.get("items").and_then(Value::as_array) {
                    for item in items {
                        let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                        let done = item
                            .get("status")
                            .and_then(Value::as_str)
                            .map(|status| status == "done")
                            .or_else(|| item.get("done").and_then(Value::as_bool))
                            .unwrap_or(false);
                        body.push_str(&format!(
                            "<li>{} {}</li>\n",
                            if done { "☑" } else { "☐" },
                            crate::export::inline_html(text)
                        ));
                    }
                }
                body.push_str("</ul>\n");
            }
            "code_repl" | "code" => {
                let language = data_str("language").trim();
                body.push_str(&format!(
                    "<pre><code class=\"language-{}\">{}</code></pre>\n",
                    escape_html(language),
                    escape_html(data_str("code"))
                ));
            }
            "data_grid_view" => {
                if let Some(rows) = data.get("rows").and_then(Value::as_array) {
                    if !rows.is_empty() {
                        body.push_str("<table>\n");
                        for (row_index, row) in rows.iter().enumerate() {
                            let cells = row.as_array().cloned().unwrap_or_default();
                            if cells.is_empty() {
                                continue;
                            }
                            body.push_str("<tr>");
                            for cell in cells {
                                let text = match cell {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                };
                                let tag = if row_index == 0 { "th" } else { "td" };
                                body.push_str(&format!(
                                    "<{tag}>{}</{tag}>",
                                    escape_html(text.as_str())
                                ));
                            }
                            body.push_str("</tr>\n");
                        }
                        body.push_str("</table>\n");
                    }
                }
            }
            "math" => {
                let source = data_str("content").trim();
                if !source.is_empty() {
                    body.push_str(&format!(
                        "<p class=\"math-block\"><code>{}</code></p>\n",
                        escape_html(source)
                    ));
                }
            }
            "image" => {
                let cid = clean_cid(data_str("cid"));
                let caption = data_str("caption").trim();
                let known = !cid.is_empty()
                    && capsule.attachments.iter().any(|att| {
                        clean_cid(&att.cid) == cid || att.name.eq_ignore_ascii_case(&cid)
                    });
                if known {
                    let width = data
                        .get("width")
                        .and_then(Value::as_u64)
                        .filter(|w| (1..100).contains(w))
                        .map(|w| format!(" width=\"{w}%\""))
                        .unwrap_or_default();
                    body.push_str(&format!(
                        "<figure><img src=\"cid:{}\" alt=\"{}\"{}>",
                        escape_html(&cid),
                        escape_html(caption),
                        width
                    ));
                    if !caption.is_empty() {
                        body.push_str(&format!(
                            "<figcaption>{}</figcaption>",
                            crate::export::inline_html(caption)
                        ));
                    }
                    body.push_str("</figure>\n");
                } else {
                    body.push_str(
                        "<p class=\"embed-note\">[image block — no attachment]</p>\n",
                    );
                }
            }
            "audio_note" => {
                let transcript = data_str("transcript").trim();
                body.push_str("<p class=\"embed-note\">🎧 Audio note</p>\n");
                if !transcript.is_empty() {
                    body.push_str(&format!(
                        "<p>{}</p>\n",
                        crate::export::inline_html(transcript)
                    ));
                }
            }
            "pdf_embed" => {
                body.push_str(&format!(
                    "<p class=\"embed-note\">📄 PDF: {}</p>\n",
                    escape_html(data_str("caption").trim())
                ));
            }
            "drawio" => {
                body.push_str(&format!(
                    "<p class=\"embed-note\">◇ Diagram: {}</p>\n",
                    escape_html(data_str("caption").trim())
                ));
            }
            other => {
                body.push_str(&format!(
                    "<p class=\"embed-note\">[{other} block]</p>\n"
                ));
            }
        }
    }

    let _ = inline_images;
    let meta = format!(
        "<p class=\"meta\">{} · {}</p>",
        escape_html(capsule.from.trim()),
        escape_html(capsule.date.trim())
    );
    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><meta name=\"generator\" content=\"CapsuleCraft Native\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title><style>{LETTER_STYLE}</style></head>\n<body><div class=\"letter\"><h1 class=\"title\">{}</h1>{meta}{body}<footer>Exported from CapsuleCraft Native · {}</footer></div></body></html>",
        escape_html(capsule.subject.trim()),
        escape_html(capsule.subject.trim()),
        escape_html(&capsule.message_id)
    )
}

// ── parsing helpers ──────────────────────────────────────────────────────────

fn split_headers_body(raw: &str) -> (&str, &str) {
    if let Some(pos) = raw.find("\r\n\r\n") {
        (&raw[..pos], &raw[pos + 4..])
    } else if let Some(pos) = raw.find("\n\n") {
        (&raw[..pos], &raw[pos + 2..])
    } else {
        (raw, "")
    }
}

fn parse_headers(raw: &str) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut last_key: Option<String> = None;

    for line in raw.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(key) = &last_key {
                if let Some(value) = map.get_mut(key) {
                    value.push(' ');
                    value.push_str(line.trim());
                }
            }
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim().to_ascii_lowercase();
            map.insert(key.clone(), value.trim().to_string());
            last_key = Some(key);
        }
    }

    map
}

fn extract_canvas_json(body: &str) -> Option<String> {
    extract_json_part(body, "canvas_state.json")
}

/// Raw JSON payload of a named `application/json` part (used for
/// `canvas_state.json` and the page-mode `page-canvas.json`).
fn extract_json_part(body: &str, filename: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let marker = filename;
    let marker_pos = lower.find(marker)?;
    let after_marker = &body[marker_pos + marker.len()..];

    let content_start = after_marker
        .find("\r\n\r\n")
        .map(|p| p + 4)
        .or_else(|| after_marker.find("\n\n").map(|p| p + 2))?;
    let content = &after_marker[content_start..];

    let end = ["\r\n--", "\n--"]
        .iter()
        .filter_map(|needle| content.find(needle))
        .min()?;
    let json = content[..end].trim();
    if json.is_empty() {
        None
    } else {
        Some(json.to_string())
    }
}

fn parse_attachments(boundary: Option<&str>, body: &str) -> Vec<Attachment> {
    parse_attachments_depth(boundary, body, 0)
}

/// Nested multiparts (multipart/related for inline images, alternative for
/// the HTML + canvas payload) are walked recursively: attachments inside them
/// are the same attachments.
fn parse_attachments_depth(boundary: Option<&str>, body: &str, depth: usize) -> Vec<Attachment> {
    let Some(boundary) = boundary else {
        return Vec::new();
    };
    if depth > 8 {
        return Vec::new();
    }
    let delimiter = format!("--{boundary}");
    let mut result = Vec::new();

    for raw_part in body.split(&delimiter) {
        let part = raw_part.trim_start_matches("\r\n").trim_start_matches('\n');
        if part.is_empty() || part.starts_with("--") {
            continue;
        }
        let (raw_headers, raw_body) = split_headers_body(part);
        let headers = parse_headers(raw_headers);
        let content_type = headers
            .get("content-type")
            .cloned()
            .unwrap_or_else(|| "text/plain".to_string());
        if content_type.to_ascii_lowercase().contains("multipart/") {
            if let Some(inner) = header_param(&content_type, "boundary") {
                result.extend(parse_attachments_depth(Some(&inner), raw_body, depth + 1));
            }
            continue;
        }

        let name = header_param(&content_type, "name")
            .or_else(|| {
                headers
                    .get("content-disposition")
                    .and_then(|value| header_param(value, "filename"))
            })
            .or_else(|| {
                headers
                    .get("content-disposition")
                    .and_then(|value| header_param(value, "name"))
            });
        let Some(name) = name else { continue };
        if name.eq_ignore_ascii_case("canvas_state.json")
            || name.eq_ignore_ascii_case("page-canvas.json")
        {
            continue;
        }

        let cid = headers
            .get("content-id")
            .map(|s| {
                s.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string()
            })
            .unwrap_or_else(|| name.replace(|c: char| !c.is_ascii_alphanumeric(), "_"));
        let mime_type = content_type
            .split(';')
            .next()
            .unwrap_or("text/plain")
            .trim()
            .to_string();
        let encoding = headers
            .get("content-transfer-encoding")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();

        // The CRLF immediately before the next boundary is transport framing,
        // not necessarily part of the attachment. Strip exactly one.
        let raw = raw_body
            .strip_suffix("\r\n")
            .or_else(|| raw_body.strip_suffix('\n'))
            .unwrap_or(raw_body);
        let (content, size_bytes, raw_b64) = if encoding == "base64" {
            let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
            match BASE64.decode(&compact) {
                Ok(bytes) => (
                    String::from_utf8_lossy(&bytes).to_string(),
                    bytes.len(),
                    Some(compact),
                ),
                Err(_) => (raw.to_string(), raw.len(), None),
            }
        } else {
            (raw.to_string(), raw.len(), None)
        };

        result.push(Attachment {
            name,
            cid,
            mime_type,
            content,
            size_bytes,
            raw_b64,
        });
    }

    result
}

fn header_param(header: &str, param: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{param}=");
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let idx = search_from + rel;
        let before_ok = idx == 0
            || !lower.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && lower.as_bytes()[idx - 1] != b'-';
        if !before_ok {
            search_from = idx + needle.len();
            continue;
        }
        let rest = header[idx + needle.len()..].trim_start();
        if let Some(stripped) = rest.strip_prefix('"') {
            if let Some(end) = stripped.find('"') {
                return Some(stripped[..end].to_string());
            }
            return None;
        }
        let value = rest
            .split([';', ' ', '\r', '\n'])
            .next()
            .unwrap_or("")
            .trim();
        if value.is_empty() {
            return None;
        }
        return Some(value.to_string());
    }
    None
}

fn decode_rfc2047(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;

    while let Some(start) = rest.find("=?") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 2..];
        let Some(end) = after_start.find("?=") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let token = &after_start[..end];
        let token_end = start + 2 + end + 2;
        let fields: Vec<&str> = token.splitn(3, '?').collect();

        let decoded = if fields.len() == 3 {
            let charset = fields[0];
            let encoding = fields[1].to_ascii_uppercase();
            let text = fields[2];
            let bytes = match encoding.as_str() {
                "B" => BASE64.decode(text).ok(),
                "Q" => Some(decode_q_encoding(text)),
                _ => None,
            };
            bytes.map(|bytes| decode_charset(&bytes, charset))
        } else {
            None
        };

        match decoded {
            Some(value) => {
                out.push_str(&value);
                rest = &rest[token_end..];
                // RFC 2047 §6.2: whitespace between adjacent encoded words is ignored.
                if rest.starts_with(' ') && rest[1..].starts_with("=?") {
                    rest = &rest[1..];
                }
            }
            None => {
                out.push_str(&rest[start..start + 2]);
                rest = &rest[start + 2..];
            }
        }
    }

    out.push_str(rest);
    out
}

fn decode_q_encoding(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'_' => {
                out.push(b' ');
                i += 1;
            }
            b'=' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    i += 3;
                } else {
                    out.push(b'=');
                    i += 1;
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    out
}

fn decode_charset(bytes: &[u8], charset: &str) -> String {
    match charset.to_ascii_lowercase().as_str() {
        "iso-8859-1" | "latin1" | "windows-1252" => bytes.iter().map(|b| *b as char).collect(),
        _ => String::from_utf8_lossy(bytes).to_string(),
    }
}

// ── assembly helpers ─────────────────────────────────────────────────────────

fn clean_header(value: &str) -> String {
    value.replace(['\r', '\n'], " ")
}

fn needs_base64(content: &str) -> bool {
    content.chars().any(|c| (c as u32) > 0x7f)
        || content
            .lines()
            .any(|line| line.starts_with("--") && line.len() > 2)
}

/// Quick HTML → plain text for read-only rendering on the Page tab: drops
/// `style`/`script` blocks and tags, unescapes the common entities and
/// collapses blank runs. Not a parser — imported letters are never rewritten.
pub fn html_to_plain_text(html: &str) -> String {
    let lower = html.to_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    let mut skip_until: Option<String> = None;
    while i < lower.len() {
        if let Some(open_tag) = &skip_until {
            let close_tag = open_tag.replace('<', "</");
            match lower[i..].find(&close_tag) {
                Some(off) => match lower[i + off..].find('>') {
                    Some(end) => i += off + end + 1,
                    None => break,
                },
                None => break,
            }
            skip_until = None;
            continue;
        }
        match lower[i..].find('<') {
            Some(tag_start) => {
                // Copy the plain text run between tags verbatim (UTF-8 safe).
                out.push_str(&html[i..i + tag_start]);
                let after = &lower[i + tag_start..];
                let tag_end = match after.find('>') {
                    Some(end) => i + tag_start + end,
                    None => break,
                };
                let tag = &lower[i + tag_start..=tag_end];
                for opener in ["<style", "<script"] {
                    if tag.starts_with(opener) {
                        skip_until = Some(opener.to_string());
                        break;
                    }
                }
                if skip_until.is_none() {
                    // Block-level tags turn into line breaks.
                    let block = [
                        "p",
                        "div",
                        "tr",
                        "li",
                        "h1",
                        "h2",
                        "h3",
                        "h4",
                        "table",
                        "blockquote",
                    ];
                    let bare = tag.trim_end_matches('>');
                    if bare.starts_with("<br")
                        || block.iter().any(|name| {
                            bare.starts_with(&format!("<{name}"))
                                && bare[name.len() + 1..]
                                    .chars()
                                    .next()
                                    .map(|c| c.is_whitespace() || c == '>')
                                    .unwrap_or(true)
                        })
                    {
                        out.push('\n');
                    }
                }
                i = tag_end + 1;
            }
            None => {
                out.push_str(&html[i..]);
                break;
            }
        }
    }
    let mut text = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    text.trim().to_string()
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn stable_hash(input: &str) -> String {
    let mut h1: u32 = 0x811c_9dc5;
    let mut h2: u32 = 0x0100_0193;
    for (i, code) in input.encode_utf16().enumerate() {
        let c = code as u32;
        h1 = (h1 ^ c).wrapping_mul(16_777_619);
        h2 = h2.wrapping_add(c.wrapping_mul(i as u32 + 7));
    }
    let raw = format!("{}{}", base36(h1), base36(h2)).to_ascii_uppercase();
    let mut value: String = raw.chars().take(10).collect();
    while value.len() < 8 {
        value.push('0');
    }
    value
}

fn base36(mut value: u32) -> String {
    if value == 0 {
        return "0".to_string();
    }
    let mut out = Vec::new();
    while value > 0 {
        let digit = (value % 36) as u8;
        out.push(match digit {
            0..=9 => (b'0' + digit) as char,
            _ => (b'a' + digit - 10) as char,
        });
        value /= 36;
    }
    out.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn html_to_plain_keeps_cyrillic_and_drops_style() {
        let text =
            crate::mime::html_to_plain_text("<div>Привет <b>мир</b></div><style>p{}</style>");
        assert_eq!(text, "Привет мир");
    }

    /// Maintainer tool: writes a populated demo vault for screenshots.
    /// Run: cargo test generate_demo_vault -- --ignored --nocapture
    #[test]
    #[ignore = "writes a demo vault; run explicitly when regenerating screenshots"]
    fn generate_demo_vault() {
        use serde_json::json;

        let dir = std::path::Path::new("/tmp/capsule-demo-vault");
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();

        let block = |kind: &str, data: serde_json::Value| json!({ "id": new_block_id(kind), "type": kind, "data": data });
        let para = |text: &str| block("paragraph", json!({ "text": text }));
        let heading = |text: &str| block("heading", json!({ "text": text, "level": 2 }));
        let todos = |items: Vec<(&str, &str, Option<&str>)>| {
            let arr: Vec<serde_json::Value> = items
                .iter()
                .enumerate()
                .map(|(index, (text, status, due))| {
                    let mut item = json!({
                        "id": format!("item-{}", index + 1),
                        "text": text,
                        "status": status,
                    });
                    if let Some(d) = due {
                        item["due"] = json!(d);
                    }
                    item
                })
                .collect();
            block("todo_list", json!({ "items": arr }))
        };
        struct Page<'a> {
            id: &'a str,
            subject: &'a str,
            tags: Vec<&'a str>,
            parent: Option<&'a str>,
            blocks: Vec<serde_json::Value>,
        }

        let pages = [
            Page {
                id: "welcome",
                subject: "Welcome to CapsuleCraft",
                tags: vec!["start", "capsulecraft"],
                parent: None,
                blocks: vec![
                    para("Every page here is a real .eml file on your disk — open the vault folder in any mail client and the notes are simply emails. No database, no cloud, no accounts."),
                    para("This demo vault exercises every view — pages, planning, search, threads and the link graph. Generate it yourself with: cargo test generate_demo_vault -- --ignored."),
                    heading("Where to look first"),
                    todos(vec![
                        ("Skim the FAQ (F1) — storage and search explained", "todo", None),
                        ("Press Ctrl+K and browse the command palette", "done", None),
                        ("Open the graph view and follow a few links", "todo", None),
                    ]),
                    para("\"/\" in an empty paragraph inserts any block — a spreadsheet grid, a runnable snippet, a callout, an audio recorder or a PDF."),
                ],
            },
            Page {
                id: "roadmap-q4",
                subject: "Roadmap Q4 — release train",
                tags: vec!["planning"],
                parent: Some("welcome"),
                blocks: vec![
                    para("The Q4 release train: three cuts, each with a theme. Everything below is tracked in the planning view (agenda, kanban and Gantt share the same .eml tasks)."),
                    heading("Milestones"),
                    todos(vec![
                        ("Freeze the .eml schema and document it", "done", None),
                        ("Ship the Obsidian importer to beta users", "done", Some("2026-10-20")),
                        ("Land the Project Knowledge Engine v2", "todo", Some("2026-11-18")),
                        ("Publish v2.2.0 with themes and onboarding", "todo", Some("2026-11-30")),
                        ("Audit IMAP sync against Dovecot", "todo", Some("2026-12-09")),
                    ]),
                    para("See also [[Project Knowledge Engine]] and [[Meeting notes — vault sync]] for the two workstreams feeding this roadmap."),
                ],
            },
            Page {
                id: "pke",
                subject: "Project Knowledge Engine",
                tags: vec!["pkm", "ai"],
                parent: Some("roadmap-q4"),
                blocks: vec![
                    para("The engine turns a code repository into a knowledge base: it parses signatures and docstrings from eight languages, caches file state with FNV-1a + mtime, and writes .eml capsules into .capsule/ that agents can read over MCP."),
                    heading("Pipeline"),
                    para("source tree -> incremental filter -> signature parser -> bidirectional merge -> .capsule/ capsules -> AI skills + MCP injection"),
                    para("Rescanning 500+ unchanged files takes under 30 ms, and orphaned capsules are cleaned automatically when a source file is renamed or deleted."),
                    para("The whole engine was contributed by kobaltGIT — parser, cache, skills scaffolding and the folder-folding controls."),
                ],
            },
            Page {
                id: "meeting-vault-sync",
                subject: "Meeting notes — vault sync",
                tags: vec!["meeting"],
                parent: Some("roadmap-q4"),
                blocks: vec![
                    para("Weekly sync about [[Roadmap Q4 — release train]]. Decisions and follow-ups below; the notes thread with the previous meeting via In-Reply-To, so the threads view shows the whole discussion."),
                    todos(vec![
                        ("Rotate the IMAP app password before the audit", "todo", Some("2026-11-12")),
                        ("Draft the data-migration chapter for the FAQ", "todo", None),
                    ]),
                    para("Action items from last week are all done except the Dovecot audit — that one slipped into December."),
                ],
            },
            Page {
                id: "themes",
                subject: "Themes and appearance",
                tags: vec!["design"],
                parent: Some("welcome"),
                blocks: vec![
                    para("Eight presets ship with the app: Graphite (the original dark), Paper, Nord, Gruvbox, Catppuccin, Solarized, Everforest and Rosé Pine. Any preset accepts a personal accent colour and an interface scale from 80% to 140%."),
                    para("Everything is stored in native-appearance.json next to the locale setting, so a fresh machine restores the look in one file copy."),
                ],
            },
            Page {
                id: "recipes",
                subject: "Recipes — search and snippets",
                tags: vec!["cooking", "fun"],
                parent: None,
                blocks: vec![
                    para("A page that only exists to make search look alive: it mentions mmap headers, BM25 ranking, sourdough hydration and the exact grind size for aeropress."),
                    para("hydration 78% / 200 g flour / 4 g salt / 2 g starter"),
                ],
            },
        ];

        for page in pages {
            let mut capsule = Capsule::blank(
                format!("<{}@capsuleos.local>", page.id),
                format!("{}.eml", page.id),
                page.subject.to_string(),
            );
            capsule.tags = page.tags.iter().map(|t| t.to_string()).collect();
            if let Some(parent) = page.parent {
                capsule.parent_id = Some(format!("<{}@capsuleos.local>", parent));
            }
            capsule.blocks = page.blocks;
            let raw = assemble_eml(&capsule);
            std::fs::write(dir.join(&capsule.file_name), raw).unwrap();
        }

        println!("demo vault written to {}", dir.display());
    }

    use super::*;

    fn sample() -> Capsule {
        let mut capsule = Capsule::blank(
            "<capsule-native-test@vault.local>".to_string(),
            "test.eml".to_string(),
            "Проект Alpha / design".to_string(),
        );
        capsule.tags = vec!["#work".to_string(), "#проект".to_string()];
        capsule.parent_id = Some("<parent@vault.local>".to_string());
        capsule.blocks = vec![
            json!({"id":"h1","type":"heading","data":{"level":1,"text":"Заголовок"}}),
            json!({"id":"p1","type":"paragraph","data":{"text":"Привет, мир!"}}),
            json!({"id":"t1","type":"todo_list","data":{"title":"Tasks","items":[
                {"id":"i1","text":"Write spec","done":false,"status":"todo","priority":"high"}
            ]}}),
        ];
        capsule.attachments = vec![Attachment {
            name: "data.csv".to_string(),
            cid: "data_csv".to_string(),
            mime_type: "text/csv".to_string(),
            content: "Region,Sales\nNorth,120\n".to_string(),
            size_bytes: 24,
            raw_b64: None,
        }];
        capsule
    }

    #[test]
    fn page_canvas_round_trips_and_stays_invisible() {
        let mut capsule = sample();
        capsule.page_canvas = Some(json!({
            "elements": [
                {"id":"pg1","type":"page","x":40.0,"y":40.0,"width":170.0,"height":52.0,
                 "text":"Архитектура","color":""}
            ],
            "snap": true
        }));

        let raw = assemble_eml(&capsule);
        assert!(raw.contains("page-canvas.json"));
        let parsed = parse_eml(&raw, "test.eml", 0);
        let canvas = parsed
            .page_canvas
            .expect("page canvas survived the round trip");
        assert_eq!(
            canvas
                .get("elements")
                .and_then(|e| e.get(0))
                .and_then(|e| e.get("text"))
                .and_then(Value::as_str),
            Some("Архитектура")
        );
        assert!(canvas.get("snap").and_then(Value::as_bool).unwrap_or(false));
        // The diagram is page state, not a user-visible attachment.
        assert!(parsed
            .attachments
            .iter()
            .all(|att| !att.name.eq_ignore_ascii_case("page-canvas.json")));
        // Pages without a canvas keep parsing exactly as before.
        let plain = parse_eml(&assemble_eml(&sample()), "plain.eml", 0);
        assert!(plain.page_canvas.is_none());
    }

    fn round_trips_native_capsule() {
        let capsule = sample();
        let raw = assemble_eml(&capsule);
        let parsed = parse_eml(&raw, "test.eml", 0);

        assert!(parsed.native, "{:?}", parsed.parse_note);
        assert_eq!(parsed.message_id, capsule.message_id);
        assert_eq!(parsed.subject, capsule.subject);
        assert_eq!(parsed.tags, capsule.tags);
        assert_eq!(parsed.parent_id, capsule.parent_id);
        assert_eq!(parsed.status, capsule.status);
        assert_eq!(parsed.blocks, capsule.blocks);
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].name, "data.csv");
        assert_eq!(
            parsed.attachments[0].content,
            capsule.attachments[0].content
        );
    }

    #[test]
    fn keeps_independent_page_parent_header() {
        let raw = assemble_eml(&sample());
        assert!(raw.contains("X-Capsule-Page-Parent: <parent@vault.local>"));
        assert!(!raw.contains("In-Reply-To: <parent@vault.local>"));
    }

    #[test]
    fn external_email_is_read_only() {
        let raw = "From: x@y\r\nSubject: =?UTF-8?B?0J/RgNC40LLQtdGC?=\r\n\r\n<html><body>Hello</body></html>";
        let parsed = parse_eml(raw, "external.eml", 1_700_000_000_000);
        assert!(!parsed.native);
        assert_eq!(parsed.subject, "Привет");
        assert!(parsed.parse_note.is_some());
        assert!(parsed.blocks.is_empty());
    }

    #[test]
    fn attachment_round_trip_keeps_bytes() {
        let mut capsule = sample();
        capsule.attachments[0].content = "Привет".to_string();
        capsule.attachments[0].raw_b64 = None;
        let parsed = parse_eml(&assemble_eml(&capsule), "test.eml", 0);
        assert_eq!(parsed.attachments[0].content, "Привет");
        assert!(parsed.attachments[0].raw_b64.is_some());
    }

    fn png_attachment() -> Attachment {
        // 1×1 transparent PNG.
        let raw = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        Attachment {
            name: "inline.png".to_string(),
            cid: "cid:inline-pic".to_string(),
            mime_type: "image/png".to_string(),
            content: String::new(),
            size_bytes: 70,
            raw_b64: Some(raw.to_string()),
        }
    }

    #[test]
    fn image_blocks_ship_inline_in_the_eml_html_part() {
        let mut capsule = sample();
        capsule.attachments.push(png_attachment());
        capsule.blocks.push(json!({
            "id": "img1",
            "type": "image",
            "data": { "cid": "cid:inline-pic", "caption": "A tiny dot", "width": 60 }
        }));
        let raw = assemble_eml(&capsule);

        // HTML body references the picture by cid: and shows the caption.
        assert!(raw.contains("multipart/related; boundary=\""), "related part missing");
        assert!(raw.contains("<img src=\"cid:inline-pic\" alt=\"A tiny dot\""), "inline img missing");
        assert!(raw.contains("<figcaption>A tiny dot</figcaption>"));
        // One inline MIME part with Content-ID, Content-Disposition: inline,
        // base64 payload; NOT duplicated as a loose attachment.
        assert_eq!(raw.matches("Content-ID: <inline-pic>").count(), 1);
        assert!(raw.contains("Content-Disposition: inline; filename=\"inline.png\""));
        assert!(raw.contains("Content-Transfer-Encoding: base64"));
        assert!(!raw.contains("Content-Disposition: attachment; filename=\"inline.png\""));

        // Round-trip: the parser walks the nested multipart/related and gets
        // the attachment (and its bytes) back.
        let parsed = parse_eml(&raw, "test.eml", 0);
        let image = parsed
            .attachments
            .iter()
            .find(|att| att.name == "inline.png")
            .expect("inline image attachment must survive the round trip");
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.cid, "inline-pic");
        assert!(image.raw_b64.as_deref().is_some_and(|b| !b.is_empty()));
    }

    #[test]
    fn markdown_images_in_text_are_inlined_too() {
        let mut capsule = sample();
        capsule.attachments.push(png_attachment());
        capsule.blocks.push(json!({
            "id": "p-img",
            "type": "paragraph",
            "data": { "text": "Look: ![dot](cid:inline-pic) and **bold** text" }
        }));
        let raw = assemble_eml(&capsule);
        assert!(raw.contains("Content-ID: <inline-pic>"));
        assert!(raw.contains("<img class=\"inline-img\" src=\"cid:inline-pic\" alt=\"dot\">"));
        assert!(raw.contains("<strong>bold</strong>"));
    }

    /// Writes a demo vault page exercising the book formatting for
    /// `--snapshot` verification:
    ///   cargo test --lib write_book_demo_vault -- --ignored --nocapture
    #[test]
    #[ignore]
    fn write_book_demo_vault() {
        let mut capsule = Capsule::blank(
            "<book-demo@vault.local>".to_string(),
            "book.eml".to_string(),
            "Книга перемен — глава первая".to_string(),
        );
        capsule.from = "Автор <author@local>".to_string();
        capsule.to = "Читатель <reader@local>".to_string();
        capsule.date = "Fri, 01 Jan 2027 12:00:00 +0300".to_string();
        capsule.attachments.push(png_attachment());
        capsule.blocks = vec![
            json!({"id":"h1","type":"heading","data":{"level":1,"text":"Глава первая. **Тени**"}}),
            json!({"id":"p1","type":"paragraph","data":{"text":"Он открыл письмо и увидел ==выделение==, ~~зачёркнутый~~ текст, ++подчёркнутое++ и H^2^O, а ещё `код` и [ссылку](https://example.org)."}}),
            json!({"id":"p2","type":"paragraph","data":{"text":"Второй абзац с **жирным _наклонным_** и картинкой: ![крошечная точка](cid:inline-pic)"}}),
            json!({"id":"q1","type":"callout","data":{"title":"","content":"Цитата главы — глубокая мысль, выделенная в книге курсивом.","icon":"quote","tone":"blue"}}),
            json!({"id":"h2","type":"heading","data":{"level":2,"text":"Заметки на полях"}}),
            json!({"id":"c1","type":"callout","data":{"title":"Врезка","content":"**Важно:** врезку теперь можно редактировать одним кликом.\n- пункт первый\n- пункт второй","tone":"emerald","icon":"info"}}),
            json!({"id":"d1","type":"divider","data":{}}),
            json!({"id":"t1","type":"todo_list","data":{"title":"Задачи главы","items":[{"id":"i1","text":"Дописать сцену","done":true,"status":"done"},{"id":"i2","text":"Сверить цитаты","done":false,"status":"todo"}]}}),
            json!({"id":"k1","type":"code_repl","data":{"language":"rust","code":"fn main() {\n    println!(\"hello, book\");\n}"}}),
            json!({"id":"img1","type":"image","data":{"cid":"cid:inline-pic","caption":"Крошечная точка","width":40}}),
        ];
        let dir = std::path::PathBuf::from("/tmp/cc-book-vault");
        std::fs::create_dir_all(&dir).unwrap();
        let raw = assemble_eml(&capsule);
        std::fs::write(dir.join("book.eml"), &raw).unwrap();
        println!("wrote {}", dir.join("book.eml").display());
        assert!(raw.contains("multipart/related"));
    }

    #[test]
    fn letter_html_is_book_formatted_without_inline_images() {
        let mut capsule = sample();
        capsule.blocks = vec![
            json!({"id":"h","type":"heading","data":{"level":2,"text":"Chapter **One**"}}),
            json!({"id":"p","type":"paragraph","data":{"text":"It was ==bright== and ~~cold~~."}}),
            json!({"id":"c","type":"callout","data":{"title":"Careful","content":"Note *this*","tone":"amber"}}),
            json!({"id":"q","type":"callout","data":{"title":"","content":"Quoted line","icon":"quote","tone":"blue"}}),
            json!({"id":"d","type":"divider","data":{}}),
        ];
        let raw = assemble_eml(&capsule);
        assert!(!raw.contains("multipart/related"), "no inline images → plain html part");
        assert!(raw.contains("<h2>Chapter <strong>One</strong></h2>"));
        assert!(raw.contains("<mark>bright</mark>"));
        assert!(raw.contains("<s>cold</s>"));
        assert!(raw.contains("class=\"callout callout-amber\""));
        assert!(raw.contains("class=\"quote\""));
        assert!(raw.contains("<hr class=\"divider\">"));
        assert!(raw.contains("font-family: Georgia"), "book typography style");
        assert!(raw.contains("Exported from CapsuleCraft Native"));
    }
}
