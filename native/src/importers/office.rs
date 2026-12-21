//! Office document importers (issue #77): Word `.docx` → native blocks and
//! Excel `.xlsx` → one `data_grid_view` block per sheet with inline `rows`.
//!
//! Pure functions, no UI: the shell appends the returned blocks/attachments
//! to the open page and keeps the original file untouched in
//! `capsule.attachments`. DOCX is walked with `zip` + `roxmltree` (both
//! already in the crate tree); XLSX is read with `calamine` (values, dates
//! and merged cells handled correctly).

use serde_json::Value;

use crate::mime::Attachment;

/// What the "Import document…" picker routes a file to, by extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Pdf,
    Drawio,
    Docx,
    Xlsx,
    Csv,
    Markdown,
    Unknown,
}

/// Sniff the document kind from a file name (lowercased extension).
pub fn document_kind(name: &str) -> DocumentKind {
    let lower = name.to_ascii_lowercase();
    match lower.rsplit('.').next().unwrap_or("") {
        "pdf" => DocumentKind::Pdf,
        "drawio" => DocumentKind::Drawio,
        "docx" => DocumentKind::Docx,
        "xlsx" => DocumentKind::Xlsx,
        "csv" => DocumentKind::Csv,
        "md" | "markdown" => DocumentKind::Markdown,
        _ => DocumentKind::Unknown,
    }
}

/// Result of an office import: native blocks to append in order, plus any new
/// binary attachments the document embedded (DOCX media).
#[derive(Debug, Default)]
pub struct OfficeImport {
    pub blocks: Vec<Value>,
    pub attachments: Vec<Attachment>,
}

/// Parse a `.docx` into native blocks (headings, paragraphs, lists, tables as
/// inline-rows grid blocks, embedded images as image blocks + attachments).
pub fn docx_to_blocks(_bytes: &[u8], _source_cid: &str) -> Result<OfficeImport, String> {
    Err("docx import not implemented yet".to_string())
}

/// Parse a `.xlsx` into one `data_grid_view` block per sheet (inline `rows`).
pub fn xlsx_to_blocks(_bytes: &[u8], _source_cid: &str) -> Result<OfficeImport, String> {
    Err("xlsx import not implemented yet".to_string())
}
