//! Office document importers (issue #77): Word `.docx` → native blocks and
//! Excel `.xlsx` → one `data_grid_view` block per sheet with inline `rows`.
//!
//! Pure functions, no UI: the shell appends the returned blocks/attachments
//! to the open page and keeps the original file untouched in
//! `capsule.attachments`. DOCX is walked with `zip` + `roxmltree` (both
//! already in the crate tree); XLSX is read with `calamine` (values, dates
//! and merged cells handled correctly).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::{Cursor, Read, Seek};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use calamine::{open_workbook_auto_from_rs, Data, Reader};
use chrono::Timelike;
use roxmltree::{Document, Node};
use serde_json::{json, Value};
use zip::result::ZipError;
use zip::ZipArchive;

use crate::mime::{new_block_id, Attachment};

/// What the "Import document…" picker routes a file to, by extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentKind {
    Pdf,
    Drawio,
    Docx,
    Xlsx,
    Csv,
    Markdown,
    Pptx,
    Odt,
    Html,
    Unknown,
}

/// Sniff the document kind from a file name (lowercased extension).
/// `.xls`/`.xlsb`/`.ods` route to the same spreadsheet path as `.xlsx` —
/// `calamine::open_workbook_auto_from_rs` reads all four formats.
pub fn document_kind(name: &str) -> DocumentKind {
    let lower = name.to_ascii_lowercase();
    match lower.rsplit('.').next().unwrap_or("") {
        "pdf" => DocumentKind::Pdf,
        "drawio" => DocumentKind::Drawio,
        "docx" => DocumentKind::Docx,
        "xlsx" | "xls" | "xlsb" | "ods" => DocumentKind::Xlsx,
        "csv" => DocumentKind::Csv,
        "md" | "markdown" => DocumentKind::Markdown,
        "pptx" => DocumentKind::Pptx,
        "odt" => DocumentKind::Odt,
        "html" | "htm" => DocumentKind::Html,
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

// ---------------------------------------------------------------------------
// XLSX (calamine)
// ---------------------------------------------------------------------------

/// Hard cap on rows imported from one worksheet.
const MAX_XLSX_ROWS: usize = 5000;
/// Hard cap on columns imported from one worksheet.
const MAX_XLSX_COLS: usize = 128;
/// Zip-bomb pre-check: refuse a workbook whose worksheet XML parts declare
/// more uncompressed bytes than this. calamine materialises whole sheets in
/// memory before the row/column caps above apply, so the caps alone do not
/// bound a tiny, highly-compressed file that expands to gigabytes.
const MAX_XLSX_SHEET_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
/// Ceiling on the summed uncompressed size of every worksheet part.
const MAX_XLSX_TOTAL_UNCOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

/// Refuse a workbook before calamine materialises it when any worksheet XML
/// part (`xl/worksheets/*.xml`) declares an uncompressed size above
/// `max_sheet_bytes`, or the sheets together exceed
/// `MAX_XLSX_TOTAL_UNCOMPRESSED_BYTES`. Reads only the zip directory sizes, so
/// nothing is inflated here.
fn check_xlsx_zip_bomb(bytes: &[u8], max_sheet_bytes: u64) -> Result<(), String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|err| {
        format!("could not read the spreadsheet (not a valid .xlsx/.ods workbook?): {err}")
    })?;
    let mut total: u64 = 0;
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(index) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.starts_with("xl/worksheets/") && lower.ends_with(".xml")) {
            continue;
        }
        let size = entry.size();
        if size > max_sheet_bytes {
            return Err(format!(
                "the spreadsheet is too large to import: worksheet `{name}` expands to {size} bytes (limit {max_sheet_bytes} bytes)"
            ));
        }
        total = total.saturating_add(size);
        if total > MAX_XLSX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(format!(
                "the spreadsheet is too large to import: its worksheets expand to more than {MAX_XLSX_TOTAL_UNCOMPRESSED_BYTES} bytes"
            ));
        }
    }
    Ok(())
}

/// Parse a `.xlsx` into one `data_grid_view` block per sheet (inline `rows`).
pub fn xlsx_to_blocks(bytes: &[u8], source_cid: &str) -> Result<OfficeImport, String> {
    check_xlsx_zip_bomb(bytes, MAX_XLSX_SHEET_UNCOMPRESSED_BYTES)?;
    let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|err| {
        format!("could not read the spreadsheet (not a valid .xlsx/.ods workbook?): {err}")
    })?;
    let sheet_names = workbook.sheet_names();
    let mut blocks: Vec<Value> = Vec::new();
    for (sheet_index, sheet_name) in sheet_names.iter().enumerate() {
        // Chart sheets, dialog sheets and other non-grid sheets error here:
        // skip them rather than failing the whole workbook.
        let Ok(range) = workbook.worksheet_range(sheet_name) else {
            continue;
        };
        let Some((start_row, start_col)) = range.start() else {
            continue; // completely empty sheet
        };
        let height = range.height();
        let width = range.width();
        if height == 0 || width == 0 {
            continue;
        }
        let take_rows = height.min(MAX_XLSX_ROWS);
        let take_cols = width.min(MAX_XLSX_COLS);
        let truncated = height > take_rows || width > take_cols;
        let mut rows: Vec<Vec<String>> = Vec::with_capacity(take_rows);
        for row_offset in 0..take_rows {
            let mut row: Vec<String> = Vec::with_capacity(take_cols);
            for col_offset in 0..take_cols {
                // Address cells by absolute (row, col) so sparse rows keep
                // their columns aligned instead of shifting left.
                let position = (
                    start_row.saturating_add(row_offset as u32),
                    start_col.saturating_add(col_offset as u32),
                );
                let text = range
                    .get_value(position)
                    .map(xlsx_cell_text)
                    .unwrap_or_default();
                row.push(text);
            }
            rows.push(row);
        }
        trim_grid(&mut rows);
        if rows.is_empty() {
            continue; // nothing but blank cells
        }
        blocks.push(json!({
            "id": new_block_id("data_grid_view"),
            "type": "data_grid_view",
            "data": {
                "source_cid": source_cid,
                "sheet": sheet_name,
                "sheet_index": sheet_index,
                "view": "table",
                "rows": rows,
                "truncated": truncated,
                "imported_from": "xlsx",
            }
        }));
    }
    Ok(OfficeImport {
        blocks,
        attachments: Vec::new(),
    })
}

/// Format one spreadsheet cell the way a person expects to read it.
fn xlsx_cell_text(cell: &Data) -> String {
    match cell {
        Data::String(text) => text.clone(),
        Data::Int(value) => value.to_string(),
        Data::Float(value) => format_float(*value),
        Data::Bool(value) => {
            if *value {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        Data::DateTime(dt) => match dt.as_datetime() {
            // Excel serials are floating local time, no timezone attached.
            Some(value) => {
                if value.hour() == 0 && value.minute() == 0 && value.second() == 0 {
                    value.format("%Y-%m-%d").to_string()
                } else {
                    value.format("%Y-%m-%d %H:%M").to_string()
                }
            }
            None => format_float(dt.as_f64()),
        },
        Data::DateTimeIso(text) | Data::DurationIso(text) => text.clone(),
        Data::Error(err) => err.to_string(),
        Data::Empty => String::new(),
    }
}

/// Whole numbers print without a `.0`; other floats drop trailing zeros.
fn format_float(value: f64) -> String {
    if !value.is_finite() {
        return format!("{value}");
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let text = format!("{value}");
    if text.contains('.') && !text.contains('e') && !text.contains('E') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// Drop trailing blank rows and columns, then pad the rest to a rectangle.
fn trim_grid(rows: &mut Vec<Vec<String>>) {
    while rows
        .last()
        .is_some_and(|row| row.iter().all(|cell| cell.is_empty()))
    {
        rows.pop();
    }
    let width = rows
        .iter()
        .map(|row| {
            row.iter()
                .rposition(|cell| !cell.is_empty())
                .map(|index| index + 1)
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(0);
    if width == 0 {
        rows.clear();
        return;
    }
    for row in rows.iter_mut() {
        row.truncate(width);
        row.resize(width, String::new());
    }
}

// ---------------------------------------------------------------------------
// DOCX (zip + roxmltree)
// ---------------------------------------------------------------------------

/// Largest single XML part we are willing to inflate (zip-bomb guard).
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;
/// Largest auxiliary part (styles/numbering/rels) we are willing to inflate.
const MAX_AUX_BYTES: u64 = 16 * 1024 * 1024;
/// Largest embedded image we import.
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
/// Most embedded images we import from one document.
const MAX_MEDIA_FILES: usize = 64;
/// Total decoded bytes of embedded media we accept from one document.
const MAX_MEDIA_TOTAL_BYTES: usize = 64 * 1024 * 1024;
/// Hard cap on rows in one DOCX table.
const MAX_TABLE_ROWS: usize = 5000;
/// Hard cap on columns in one DOCX table.
const MAX_TABLE_COLS: usize = 128;

/// Parse a `.docx` into native blocks (headings, paragraphs, lists, tables as
/// inline-rows grid blocks, embedded images as image blocks + attachments).
pub fn docx_to_blocks(bytes: &[u8], source_cid: &str) -> Result<OfficeImport, String> {
    let mut archive = open_docx_archive(bytes)?;

    // Locate the main document part (`word/document.xml` in every normal
    // file; tolerate a different folder or casing from odd generators).
    let entry_names: Vec<String> = archive
        .file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .collect();
    let doc_path = pick_document_path(&entry_names).ok_or_else(|| {
        "not a Word document: word/document.xml is missing from the archive".to_string()
    })?;
    let doc_bytes = read_zip_entry(&mut archive, &doc_path, MAX_PART_BYTES)?
        .ok_or_else(|| "not a Word document: word/document.xml is missing".to_string())?;

    let (dir, file_name) = match doc_path.rfind('/') {
        Some(index) => (&doc_path[..index], &doc_path[index + 1..]),
        None => ("", doc_path.as_str()),
    };
    let part = |name: &str| {
        if dir.is_empty() {
            name.to_string()
        } else {
            format!("{dir}/{name}")
        }
    };
    let rels_path = if dir.is_empty() {
        format!("_rels/{file_name}.rels")
    } else {
        format!("{dir}/_rels/{file_name}.rels")
    };

    // Auxiliary parts are best-effort: a missing or broken one only costs
    // style/numbering/link/image resolution, never the document text.
    let styles = read_zip_entry(&mut archive, &part("styles.xml"), MAX_AUX_BYTES)
        .ok()
        .flatten()
        .map(|raw| parse_styles(&raw))
        .unwrap_or_default();
    let numbering = read_zip_entry(&mut archive, &part("numbering.xml"), MAX_AUX_BYTES)
        .ok()
        .flatten()
        .map(|raw| parse_numbering(&raw))
        .unwrap_or_default();
    let rels = read_zip_entry(&mut archive, &rels_path, MAX_AUX_BYTES)
        .ok()
        .flatten()
        .map(|raw| parse_rels(&raw))
        .unwrap_or_default();

    let text = std::str::from_utf8(&doc_bytes)
        .map_err(|_| "word/document.xml is not valid UTF-8".to_string())?;
    let text = text.trim_start_matches('\u{feff}');
    let doc = Document::parse(text)
        .map_err(|err| format!("could not parse word/document.xml: {err}"))?;
    let root = doc.root_element();
    let body = if root.tag_name().name() == "body" {
        root
    } else {
        child_elem(root, "body")
            .or_else(|| {
                doc.descendants()
                    .find(|node| node.is_element() && node.tag_name().name() == "body")
            })
            .ok_or_else(|| "the Word document has no body".to_string())?
    };

    let mut ctx = DocxCtx {
        archive,
        source_cid: source_cid.to_string(),
        media_scope: format!("media-{:016x}", source_hash(source_cid)),
        styles,
        numbering,
        rels,
        media_cids: HashMap::new(),
        media_bytes: 0,
        list_counters: HashMap::new(),
        blocks: Vec::new(),
        attachments: Vec::new(),
    };

    let mut top_level: Vec<Node<'_, '_>> = Vec::new();
    collect_block_children(body, &mut top_level);
    for node in top_level {
        match node.tag_name().name() {
            "p" => ctx.emit_paragraph(node),
            "tbl" => ctx.emit_table(node),
            _ => {} // sectPr, bookmarks, etc.
        }
    }

    Ok(OfficeImport {
        blocks: ctx.blocks,
        attachments: ctx.attachments,
    })
}

/// True for zip's "Password required to decrypt file" message, compared as
/// `&str` (the `Cow` has several `AsRef` impls in the tree).
fn is_password_required(message: &str) -> bool {
    message == ZipError::PASSWORD_REQUIRED
}

/// Open the .docx container, translating zip failures into readable errors
/// (corrupt files, legacy/encrypted containers, password-protected entries).
fn open_docx_archive(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, String> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|err| match &err {
        ZipError::UnsupportedArchive(message) if is_password_required(message) => {
            "the Word document is password-protected and cannot be imported".to_string()
        }
        ZipError::InvalidArchive(_) => {
            "the file is not a readable .docx (it may be password-protected, encrypted or corrupt)"
                .to_string()
        }
        other => format!("could not open the .docx archive: {other}"),
    })
}

/// Find the main document part: prefer `word/document.xml`, then any
/// `…/document.xml`, then a bare `document.xml`.
fn pick_document_path(names: &[String]) -> Option<String> {
    if let Some(exact) = names.iter().find(|name| *name == "word/document.xml") {
        return Some(exact.clone());
    }
    if let Some(cased) = names
        .iter()
        .find(|name| name.eq_ignore_ascii_case("word/document.xml"))
    {
        return Some(cased.clone());
    }
    names
        .iter()
        .find(|name| {
            name.ends_with("/document.xml") && !name.starts_with("_rels/")
                || name.eq_ignore_ascii_case("document.xml")
        })
        .cloned()
}

/// Read one zip entry, refusing entries whose declared or actual inflated
/// size exceeds `limit`. Returns `Ok(None)` when the entry does not exist.
fn read_zip_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, String> {
    let mut file = match archive.by_name(name) {
        Ok(file) => file,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(ZipError::UnsupportedArchive(message)) if is_password_required(message) => {
            return Err(format!(
                "`{name}` is encrypted (password-protected documents are not supported)"
            ));
        }
        Err(other) => {
            return Err(format!(
                "could not read `{name}` from the document: {other}"
            ));
        }
    };
    if file.encrypted() {
        return Err(format!(
            "`{name}` is encrypted (password-protected documents are not supported)"
        ));
    }
    let declared = file.size();
    if declared > limit {
        return Err(format!(
            "`{name}` is too large to import ({declared} bytes, limit {limit})"
        ));
    }
    let mut buffer = Vec::with_capacity(declared.min(1 << 20) as usize);
    // Read at most one byte past the limit so a lying header cannot inflate
    // an unbounded stream.
    let mut limited = (&mut file).take(limit.saturating_add(1));
    limited
        .read_to_end(&mut buffer)
        .map_err(|err| format!("could not decompress `{name}`: {err}"))?;
    if buffer.len() as u64 > limit {
        return Err(format!("`{name}` is too large to import"));
    }
    Ok(Some(buffer))
}

// ---- XML helpers ----------------------------------------------------------

fn child_elem<'a, 'input>(node: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == tag)
}

/// Collect the block-level children of a container (`w:body`, `w:tbl`,
/// `w:tr`, `w:tc`), unwrapping `w:sdt`/`w:sdtContent`, `w:customXml` and
/// `w:ins` wrappers iteratively (no recursion, so hostile nesting cannot
/// overflow the stack).
fn collect_block_children<'a, 'input>(
    container: Node<'a, 'input>,
    out: &mut Vec<Node<'a, 'input>>,
) {
    let mut stack: Vec<Node<'a, 'input>> = container
        .children()
        .filter(|node| node.is_element())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    while let Some(node) = stack.pop() {
        match node.tag_name().name() {
            "sdt" => {
                if let Some(content) = node.children().find(|child| {
                    child.is_element() && child.tag_name().name() == "sdtContent"
                }) {
                    let children: Vec<_> = content
                        .children()
                        .filter(|child| child.is_element())
                        .collect();
                    stack.extend(children.into_iter().rev());
                }
            }
            "customXml" | "ins" => {
                let children: Vec<_> = node
                    .children()
                    .filter(|child| child.is_element())
                    .collect();
                stack.extend(children.into_iter().rev());
            }
            _ => out.push(node),
        }
    }
}

/// Plain text of a run (`w:r`), honouring tabs and line breaks and ignoring
/// field codes, deleted text, ruby annotations and drawings.
fn collect_run_text<'a, 'input>(run: Node<'a, 'input>, out: &mut String) {
    for child in run.children().filter(|node| node.is_element()) {
        match child.tag_name().name() {
            "t" => {
                for text in child.children().filter_map(|node| node.text()) {
                    out.push_str(text);
                }
            }
            "tab" => out.push('\t'),
            "br" | "cr" => out.push('\n'),
            "noBreakHyphen" => out.push('-'),
            // w:delText, w:instrText, w:rPh, w:rPr, drawings, footnote refs …
            _ => {}
        }
    }
}

/// Concatenate the visible text of a paragraph (`w:p`), descending into
/// hyperlinks and tracked insertions, skipping deletions and field codes.
fn collect_paragraph_text<'a, 'input>(
    node: Node<'a, 'input>,
    rels: &HashMap<String, Rel>,
    out: &mut String,
    depth: u8,
) {
    if depth > 32 {
        return;
    }
    for child in node.children().filter(|node| node.is_element()) {
        match child.tag_name().name() {
            "r" => collect_run_text(child, out),
            "hyperlink" => {
                let before = out.len();
                collect_paragraph_text(child, rels, out, depth + 1);
                // Append the target of external links when it adds information.
                if let Some(id) = child.attribute("id") {
                    if let Some(rel) = rels.get(id) {
                        if rel.external && !rel.target.trim().is_empty() {
                            let already_visible = out[before..].trim() == rel.target.trim();
                            if !already_visible {
                                out.push_str(" (");
                                out.push_str(rel.target.trim());
                                out.push(')');
                            }
                        }
                    }
                }
            }
            "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" | "customXml" | "moveTo"
            | "bdo" | "dir" => collect_paragraph_text(child, rels, out, depth + 1),
            // w:pPr, w:del, w:moveFrom, bookmarks, proofing marks, nested w:p …
            _ => {}
        }
    }
}

/// Collect relationship ids of embedded pictures (DrawingML `a:blip` and
/// legacy VML `v:imagedata`) in document order, deduplicated per container so
/// `mc:AlternateContent` pairs (drawing + VML fallback of one picture) only
/// produce one image.
fn collect_image_rel_ids<'a, 'input>(root: Node<'a, 'input>, out: &mut Vec<String>) {
    for node in root.descendants().filter(|node| node.is_element()) {
        let id = match node.tag_name().name() {
            "blip" => node.attribute("embed"),
            "imagedata" => node.attribute("id"),
            _ => None,
        };
        if let Some(id) = id {
            let id = id.trim();
            if !id.is_empty() && !out.iter().any(|existing| existing == id) {
                out.push(id.to_string());
            }
        }
    }
}

// ---- styles / numbering / rels --------------------------------------------

#[derive(Clone, Debug, Default)]
struct StyleInfo {
    name: String,
    based_on: Option<String>,
    /// 0-based `w:outlineLvl` (9 means body text and is ignored later).
    outline_lvl: Option<u8>,
}

#[derive(Clone, Debug, Default)]
struct Numbering {
    /// abstractNumId → (ilvl → numFmt value, e.g. "bullet" / "decimal").
    abstracts: HashMap<String, HashMap<u8, String>>,
    /// numId → abstractNumId.
    nums: HashMap<String, String>,
}

impl Numbering {
    fn num_fmt(&self, num_id: &str, ilvl: u8) -> Option<&str> {
        let abstract_id = self.nums.get(num_id)?;
        let levels = self.abstracts.get(abstract_id)?;
        levels
            .get(&ilvl)
            .or_else(|| levels.get(&0))
            .map(String::as_str)
    }
}

#[derive(Clone, Debug, Default)]
struct Rel {
    target: String,
    external: bool,
    /// Relationship `Type` URI (e.g. `…/notesSlide`), used by PPTX import to
    /// tell slide notes apart from images and hyperlinks.
    kind: String,
}

fn parse_styles(bytes: &[u8]) -> HashMap<String, StyleInfo> {
    let mut styles = HashMap::new();
    let Ok(text) = std::str::from_utf8(bytes) else {
        return styles;
    };
    let Ok(doc) = Document::parse(text.trim_start_matches('\u{feff}')) else {
        return styles;
    };
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "style")
    {
        let Some(id) = node.attribute("styleId") else {
            continue;
        };
        let mut info = StyleInfo::default();
        if let Some(value) = child_elem(node, "name").and_then(|name| name.attribute("val")) {
            info.name = value.to_string();
        }
        if let Some(value) = child_elem(node, "basedOn").and_then(|base| base.attribute("val")) {
            info.based_on = Some(value.to_string());
        }
        let outline = child_elem(node, "pPr")
            .and_then(|ppr| child_elem(ppr, "outlineLvl"))
            .or_else(|| child_elem(node, "outlineLvl"));
        if let Some(value) = outline.and_then(|level| level.attribute("val")) {
            info.outline_lvl = value.trim().parse::<u8>().ok();
        }
        styles.insert(id.to_string(), info);
    }
    styles
}

fn parse_numbering(bytes: &[u8]) -> Numbering {
    let mut numbering = Numbering::default();
    let Ok(text) = std::str::from_utf8(bytes) else {
        return numbering;
    };
    let Ok(doc) = Document::parse(text.trim_start_matches('\u{feff}')) else {
        return numbering;
    };
    for node in doc.descendants().filter(|node| node.is_element()) {
        match node.tag_name().name() {
            "abstractNum" => {
                let Some(id) = node.attribute("abstractNumId") else {
                    continue;
                };
                let mut levels = HashMap::new();
                for level in node.children().filter(|child| {
                    child.is_element() && child.tag_name().name() == "lvl"
                }) {
                    let ilvl = level
                        .attribute("ilvl")
                        .and_then(|value| value.trim().parse::<u8>().ok())
                        .unwrap_or(0);
                    let format = child_elem(level, "numFmt")
                        .and_then(|fmt| fmt.attribute("val"))
                        .unwrap_or("bullet")
                        .to_string();
                    levels.insert(ilvl, format);
                }
                numbering.abstracts.insert(id.to_string(), levels);
            }
            "num" => {
                let Some(id) = node.attribute("numId") else {
                    continue;
                };
                if let Some(abstract_id) = child_elem(node, "abstractNumId")
                    .and_then(|abs| abs.attribute("val"))
                {
                    numbering
                        .nums
                        .insert(id.to_string(), abstract_id.to_string());
                }
            }
            _ => {}
        }
    }
    numbering
}

fn parse_rels(bytes: &[u8]) -> HashMap<String, Rel> {
    let mut rels = HashMap::new();
    let Ok(text) = std::str::from_utf8(bytes) else {
        return rels;
    };
    let Ok(doc) = Document::parse(text.trim_start_matches('\u{feff}')) else {
        return rels;
    };
    for node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
    {
        let Some(id) = node.attribute("Id").or_else(|| node.attribute("id")) else {
            continue;
        };
        let target = node
            .attribute("Target")
            .or_else(|| node.attribute("target"))
            .unwrap_or("")
            .to_string();
        let external = node
            .attribute("TargetMode")
            .is_some_and(|mode| mode.eq_ignore_ascii_case("External"));
        let kind = node.attribute("Type").unwrap_or("").to_string();
        rels.insert(
            id.to_string(),
            Rel {
                target,
                external,
                kind,
            },
        );
    }
    rels
}

// ---- heading / list detection ---------------------------------------------

/// Map a style name (or id) to a heading level, e.g. "heading 1", "Heading2",
/// "Title", "Subtitle", "Überschrift 2".
fn heading_level_from_name(name: &str) -> Option<u8> {
    let lower = name.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower == "title" {
        return Some(1);
    }
    if lower == "subtitle" {
        return Some(2);
    }
    let rest = if let Some(rest) = lower.strip_prefix("heading") {
        rest
    } else if let Some(rest) = lower.strip_prefix("berschrift") {
        rest
    } else if let Some(index) = lower.find("berschrift") {
        &lower[index + "berschrift".len()..]
    } else {
        return None;
    };
    let digits: String = rest
        .trim_start_matches(|ch: char| ch.is_whitespace() || ch == '-' || ch == '_' || ch == '.')
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    let level = digits.parse::<u8>().unwrap_or(1);
    Some(level.clamp(1, 3))
}

/// Media path of a relationship target, resolved relative to `word/`.
fn resolve_media_path(target: &str) -> Option<String> {
    let target = target.trim().replace('\\', "/");
    if target.is_empty() || target.contains("://") || target.starts_with("//") {
        return None;
    }
    let mut segments: Vec<&str> = if target.starts_with('/') || target.starts_with("word/") {
        Vec::new()
    } else {
        vec!["word"]
    };
    for segment in target.trim_start_matches('/').split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.last().is_some_and(|last| *last != "word") {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        None
    } else {
        Some(segments.join("/"))
    }
}

/// Decode `%XX` escapes used by some generators in relationship targets.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Cheap header sniff so the image block only points at files the app's
/// `image` crate can actually decode.
fn image_magic_ok(extension: &str, bytes: &[u8]) -> bool {
    match extension {
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => bytes.starts_with(&[0xFF, 0xD8]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => {
            bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
        }
        _ => false,
    }
}

// ---- document walking context ---------------------------------------------

/// Short, stable fingerprint of a source document cid, used to scope embedded
/// media cids: two different `.docx` files that both embed
/// `word/media/image1.png` must never collide (the second import would
/// otherwise show or overwrite the first document's picture), while
/// re-importing the SAME document still yields identical cids so the shell
/// replaces its attachments in place.
fn source_hash(source_cid: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    source_cid.hash(&mut hasher);
    hasher.finish()
}

struct DocxCtx<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    source_cid: String,
    /// `media-<16 hex digits of source_hash(source_cid)>`: prefix that scopes
    /// every embedded media cid to this document.
    media_scope: String,
    styles: HashMap<String, StyleInfo>,
    numbering: Numbering,
    rels: HashMap<String, Rel>,
    /// Zip media path → attachment cid, for dedupe across references.
    media_cids: HashMap<String, String>,
    media_bytes: usize,
    /// Running counters for numbered lists, keyed by (numId, ilvl).
    list_counters: HashMap<(String, u8), u32>,
    blocks: Vec<Value>,
    attachments: Vec<Attachment>,
}

impl<'a> DocxCtx<'a> {
    /// Resolve a style chain to a heading level (1..=3), if it is a heading.
    fn heading_level(&self, style_id: Option<&str>, direct_outline: Option<u8>) -> Option<u8> {
        if let Some(level) = direct_outline {
            if level < 9 {
                return Some(level.saturating_add(1).clamp(1, 3));
            }
        }
        let style_id = style_id?;
        let mut current = Some(style_id.to_string());
        let mut outline: Option<u8> = None;
        let mut named: Option<u8> = None;
        let mut hops = 0;
        while let Some(id) = current.take() {
            hops += 1;
            if hops > 6 {
                break;
            }
            match self.styles.get(&id) {
                Some(info) => {
                    if outline.is_none() {
                        if let Some(level) = info.outline_lvl {
                            if level < 9 {
                                outline = Some(level);
                            }
                        }
                    }
                    if named.is_none() {
                        named = heading_level_from_name(&info.name);
                    }
                    if named.is_none() {
                        named = heading_level_from_name(&id);
                    }
                    current = info.based_on.clone();
                }
                None => {
                    if named.is_none() {
                        named = heading_level_from_name(&id);
                    }
                }
            }
        }
        if let Some(level) = outline {
            return Some(level.saturating_add(1).clamp(1, 3));
        }
        named.map(|level| level.clamp(1, 3))
    }

    /// List marker for a numbered/bulleted paragraph (`w:numPr`), or `None`.
    fn list_prefix(&mut self, numbering_props: &Option<(String, u8)>) -> Option<String> {
        let (num_id, ilvl) = numbering_props.as_ref()?;
        if num_id.is_empty() || num_id == "0" {
            return None;
        }
        let ilvl = (*ilvl).min(8);
        let indent = "  ".repeat(ilvl as usize);
        let format = self
            .numbering
            .num_fmt(num_id, ilvl)
            .unwrap_or("bullet")
            .to_string();
        if format == "decimal" || format == "decimalZero" {
            let counter = self
                .list_counters
                .entry((num_id.clone(), ilvl))
                .or_insert(0);
            *counter += 1;
            Some(format!("{indent}{}. ", *counter))
        } else {
            // "bullet" and anything we do not model fall back to a bullet.
            Some(format!("{indent}• "))
        }
    }

    fn emit_images(&mut self, rel_ids: &[String]) {
        for rel_id in rel_ids {
            if let Some(cid) = self.import_media(rel_id) {
                self.blocks.push(json!({
                    "id": new_block_id("image"),
                    "type": "image",
                    "data": { "cid": format!("cid:{cid}"), "caption": "", "width": 100 }
                }));
            }
        }
    }

    /// Import one embedded picture as an attachment, returning its cid.
    /// Anything unsupported (emf/wmf/svg, too large, missing, not actually an
    /// image) is skipped silently.
    fn import_media(&mut self, rel_id: &str) -> Option<String> {
        let (target, external) = {
            let rel = self.rels.get(rel_id)?;
            (rel.target.clone(), rel.external)
        };
        if external {
            return None;
        }
        let path = resolve_media_path(&target)?;
        if let Some(cid) = self.media_cids.get(&path) {
            return Some(cid.clone());
        }
        if self.media_cids.len() >= MAX_MEDIA_FILES || self.media_bytes >= MAX_MEDIA_TOTAL_BYTES {
            return None;
        }
        let extension = path
            .rsplit('.')
            .next()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let mime = match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => return None,
        };
        let (actual, bytes) = match read_zip_entry(&mut self.archive, &path, MAX_IMAGE_BYTES) {
            Ok(Some(data)) => (path.clone(), data),
            _ => {
                let decoded = percent_decode(&path);
                if decoded == path {
                    return None;
                }
                match read_zip_entry(&mut self.archive, &decoded, MAX_IMAGE_BYTES) {
                    Ok(Some(data)) => (decoded, data),
                    _ => return None,
                }
            }
        };
        let size_bytes = bytes.len();
        if size_bytes == 0 || size_bytes > MAX_IMAGE_BYTES as usize {
            return None;
        }
        if self.media_bytes.saturating_add(size_bytes) > MAX_MEDIA_TOTAL_BYTES {
            return None;
        }
        if !image_magic_ok(&extension, &bytes) {
            return None;
        }
        let file_name = actual
            .rsplit('/')
            .next()
            .unwrap_or("image")
            .to_string();
        let ordinal = self.attachments.len() + 1;
        let cid = format!("{}-{ordinal}-{file_name}@capsuleos", self.media_scope);
        let encoded = BASE64.encode(&bytes);
        self.attachments.push(Attachment {
            name: file_name,
            cid: cid.clone(),
            mime_type: mime.to_string(),
            content: String::new(),
            size_bytes,
            raw_b64: Some(encoded),
        });
        self.media_bytes += size_bytes;
        self.media_cids.insert(path, cid.clone());
        Some(cid)
    }

    fn emit_paragraph<'p, 'input>(&mut self, paragraph: Node<'p, 'input>) {
        let mut text = String::new();
        collect_paragraph_text(paragraph, &self.rels, &mut text, 0);
        let text = text.trim().to_string();

        if !text.is_empty() {
            let props = child_elem(paragraph, "pPr");
            let style_id = props
                .and_then(|ppr| child_elem(ppr, "pStyle"))
                .and_then(|style| style.attribute("val"));
            let direct_outline = props
                .and_then(|ppr| child_elem(ppr, "outlineLvl"))
                .and_then(|level| level.attribute("val"))
                .and_then(|value| value.trim().parse::<u8>().ok());
            let numbering_props = props
                .and_then(|ppr| child_elem(ppr, "numPr"))
                .and_then(|num_pr| {
                    let num_id = child_elem(num_pr, "numId")
                        .and_then(|node| node.attribute("val"))
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if num_id.is_empty() {
                        return None;
                    }
                    let ilvl = child_elem(num_pr, "ilvl")
                        .and_then(|node| node.attribute("val"))
                        .and_then(|value| value.trim().parse::<u8>().ok())
                        .unwrap_or(0);
                    Some((num_id, ilvl))
                });

            if let Some(level) = self.heading_level(style_id, direct_outline) {
                self.blocks.push(json!({
                    "id": new_block_id("heading"),
                    "type": "heading",
                    "data": { "level": level, "text": text }
                }));
            } else {
                let prefix = self.list_prefix(&numbering_props).unwrap_or_default();
                self.blocks.push(json!({
                    "id": new_block_id("paragraph"),
                    "type": "paragraph",
                    "data": { "text": format!("{prefix}{text}") }
                }));
            }
        }

        let mut image_rel_ids: Vec<String> = Vec::new();
        collect_image_rel_ids(paragraph, &mut image_rel_ids);
        self.emit_images(&image_rel_ids);
    }

    fn emit_table<'p, 'input>(&mut self, table: Node<'p, 'input>) {
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut image_rel_ids: Vec<String> = Vec::new();

        let mut table_children = Vec::new();
        collect_block_children(table, &mut table_children);
        for row_node in table_children
            .iter()
            .copied()
            .filter(|node| node.tag_name().name() == "tr")
        {
            if rows.len() >= MAX_TABLE_ROWS {
                break;
            }
            let mut cells: Vec<String> = Vec::new();
            let mut row_children = Vec::new();
            collect_block_children(row_node, &mut row_children);
            for cell in row_children
                .iter()
                .copied()
                .filter(|node| node.tag_name().name() == "tc")
            {
                let props = child_elem(cell, "tcPr");
                let span = props
                    .and_then(|tcpr| child_elem(tcpr, "gridSpan"))
                    .and_then(|span| span.attribute("val"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, MAX_TABLE_COLS);
                // A vMerge cell without val="restart" continues the cell above.
                let merge_continue = props
                    .and_then(|tcpr| child_elem(tcpr, "vMerge"))
                    .is_some_and(|merge| merge.attribute("val") != Some("restart"));
                let text = if merge_continue {
                    String::new()
                } else {
                    self.cell_text(cell, 0)
                };
                collect_image_rel_ids(cell, &mut image_rel_ids);
                cells.push(text);
                for _ in 1..span {
                    cells.push(String::new());
                }
            }
            cells.truncate(MAX_TABLE_COLS);
            rows.push(cells);
        }

        let width = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .min(MAX_TABLE_COLS);
        if width == 0 {
            return;
        }
        for row in rows.iter_mut() {
            row.truncate(width);
            row.resize(width, String::new());
        }
        while rows
            .last()
            .is_some_and(|row| row.iter().all(|cell| cell.is_empty()))
        {
            rows.pop();
        }
        if rows.is_empty() || rows.iter().all(|row| row.iter().all(|cell| cell.trim().is_empty()))
        {
            return; // no text in this table
        }

        self.blocks.push(json!({
            "id": new_block_id("data_grid_view"),
            "type": "data_grid_view",
            "data": {
                "source_cid": self.source_cid,
                "view": "table",
                "rows": rows,
                "imported_from": "docx",
            }
        }));
        self.emit_images(&image_rel_ids);
    }

    /// Text of a table cell: its paragraphs joined with newlines, nested
    /// tables flattened into tab-separated lines.
    fn cell_text<'p, 'input>(&self, cell: Node<'p, 'input>, depth: u8) -> String {
        if depth > 6 {
            return String::new();
        }
        let mut parts: Vec<String> = Vec::new();
        let mut children = Vec::new();
        collect_block_children(cell, &mut children);
        for node in children {
            match node.tag_name().name() {
                "p" => {
                    let mut text = String::new();
                    collect_paragraph_text(node, &self.rels, &mut text, 0);
                    let text = text.trim().to_string();
                    if !text.is_empty() {
                        parts.push(text);
                    }
                }
                "tbl" => {
                    let nested = self.nested_table_text(node, depth + 1);
                    if !nested.is_empty() {
                        parts.push(nested);
                    }
                }
                _ => {}
            }
        }
        parts.join("\n")
    }

    fn nested_table_text<'p, 'input>(&self, table: Node<'p, 'input>, depth: u8) -> String {
        if depth > 6 {
            return String::new();
        }
        let mut lines: Vec<String> = Vec::new();
        let mut table_children = Vec::new();
        collect_block_children(table, &mut table_children);
        for row_node in table_children
            .iter()
            .copied()
            .filter(|node| node.tag_name().name() == "tr")
        {
            let mut cells: Vec<String> = Vec::new();
            let mut row_children = Vec::new();
            collect_block_children(row_node, &mut row_children);
            for cell in row_children
                .iter()
                .copied()
                .filter(|node| node.tag_name().name() == "tc")
            {
                cells.push(self.cell_text(cell, depth + 1).replace('\n', " "));
            }
            if cells.iter().any(|cell| !cell.trim().is_empty()) {
                lines.push(cells.join("\t"));
            }
        }
        lines.join("\n")
    }
}

// ---------------------------------------------------------------------------
// PPTX (zip + roxmltree)
// ---------------------------------------------------------------------------

/// Hard cap on slides read from one presentation.
const MAX_PPTX_SLIDES: usize = 2000;
/// Hard cap on text shapes inspected per slide.
const MAX_PPTX_SHAPES_PER_SLIDE: usize = 500;

/// Open a zip-backed office container, translating the common zip failures
/// (corrupt/legacy, encrypted entries) into readable errors for `extension`.
fn open_zip_container<'a>(
    bytes: &'a [u8],
    extension: &str,
    label: &str,
) -> Result<ZipArchive<Cursor<&'a [u8]>>, String> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|err| match &err {
        ZipError::UnsupportedArchive(message) if is_password_required(message) => {
            format!("the {label} is password-protected and cannot be imported")
        }
        ZipError::InvalidArchive(_) => format!(
            "the file is not a readable .{extension} (it may be password-protected, encrypted or corrupt)"
        ),
        other => format!("could not open the .{extension} archive: {other}"),
    })
}

fn zip_entry_names<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Vec<String> {
    archive
        .file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .collect()
}

fn parse_xml_part<'a>(raw: &'a [u8], label: &str) -> Result<Document<'a>, String> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| format!("{label} is not valid UTF-8"))?;
    Document::parse(text.trim_start_matches('\u{feff}'))
        .map_err(|err| format!("could not parse {label}: {err}"))
}

/// Directory part of a zip part path (`ppt/slides/slide1.xml` → `ppt/slides`).
fn part_dir(part: &str) -> &str {
    match part.rfind('/') {
        Some(index) => &part[..index],
        None => "",
    }
}

/// `.rels` path for a part (`ppt/slides/slide1.xml` →
/// `ppt/slides/_rels/slide1.xml.rels`).
fn rels_path_for(part: &str) -> String {
    match part.rfind('/') {
        Some(index) => format!("{}/_rels/{}.rels", &part[..index], &part[index + 1..]),
        None => format!("_rels/{part}.rels"),
    }
}

/// Resolve a relationship `Target` relative to `base_dir`, normalising `..`
/// and `.` segments and refusing absolute/URI targets.
fn resolve_part_path(base_dir: &str, target: &str) -> Option<String> {
    let target = target.trim().replace('\\', "/");
    if target.is_empty() || target.contains("://") || target.starts_with("//") {
        return None;
    }
    let mut segments: Vec<&str> = if target.starts_with('/') || base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect()
    };
    for segment in target.trim_start_matches('/').split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        None
    } else {
        Some(segments.join("/"))
    }
}

/// True when an attribute namespace is an OOXML relationships namespace
/// (transitional or strict).
fn is_rel_namespace(namespace: Option<&str>) -> bool {
    namespace.is_some_and(|namespace| namespace.ends_with("/relationships"))
}

/// Read an `r:id` / `r:embed`-style attribute, ignoring a same-named
/// unqualified attribute (e.g. `p:sldId/@id` vs `p:sldId/@r:id`).
fn rel_attr<'a>(node: Node<'a, '_>, local_name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| {
            attribute.name() == local_name && is_rel_namespace(attribute.namespace())
        })
        .map(|attribute| attribute.value())
}

/// Visible text of one DrawingML paragraph (`a:p`).
fn pptx_paragraph_text(para: Node<'_, '_>) -> String {
    let mut text = String::new();
    for node in para.descendants().filter(|node| node.is_element()) {
        match node.tag_name().name() {
            "t" => {
                for chunk in node.children().filter_map(|child| child.text()) {
                    text.push_str(chunk);
                }
            }
            "br" => text.push('\n'),
            "tab" => text.push('\t'),
            _ => {}
        }
    }
    text.trim().to_string()
}

struct PptxParagraph {
    level: u8,
    text: String,
    bullet: bool,
}

struct PptxShape {
    placeholder: String,
    paragraphs: Vec<PptxParagraph>,
}

fn parse_pptx_shape(shape: Node<'_, '_>) -> PptxShape {
    let placeholder = shape
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "ph")
        .map(|ph| ph.attribute("type").unwrap_or("body").to_string())
        .unwrap_or_default();
    let mut paragraphs = Vec::new();
    if let Some(text_body) = child_elem(shape, "txBody") {
        for para in text_body
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "p")
        {
            let text = pptx_paragraph_text(para);
            if text.is_empty() {
                continue;
            }
            let props = child_elem(para, "pPr");
            let level = props
                .and_then(|props| props.attribute("lvl"))
                .and_then(|value| value.trim().parse::<u8>().ok())
                .unwrap_or(0)
                .min(8);
            let bullet = props.map_or(true, |props| {
                !props
                    .children()
                    .any(|child| child.is_element() && child.tag_name().name() == "buNone")
            });
            paragraphs.push(PptxParagraph {
                level,
                text,
                bullet,
            });
        }
    }
    PptxShape {
        placeholder,
        paragraphs,
    }
}

fn collect_pptx_image_rel_ids(root: Node<'_, '_>, out: &mut Vec<String>) {
    for node in root.descendants().filter(|node| node.is_element()) {
        let id = match node.tag_name().name() {
            "blip" => rel_attr(node, "embed").or_else(|| rel_attr(node, "link")),
            "imagedata" => rel_attr(node, "id"),
            _ => None,
        };
        if let Some(id) = id {
            let id = id.trim();
            if !id.is_empty() && !out.iter().any(|existing| existing == id) {
                out.push(id.to_string());
            }
        }
    }
}

fn pptx_notes_text(root: Node<'_, '_>) -> String {
    let mut lines: Vec<String> = Vec::new();
    for shape in root
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "sp")
    {
        let placeholder = shape
            .descendants()
            .find(|node| node.is_element() && node.tag_name().name() == "ph")
            .and_then(|ph| ph.attribute("type"))
            .unwrap_or("");
        if matches!(placeholder, "sldNum" | "sldImg" | "dt" | "ftr" | "hdr") {
            continue;
        }
        let Some(text_body) = child_elem(shape, "txBody") else {
            continue;
        };
        for para in text_body
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "p")
        {
            let text = pptx_paragraph_text(para);
            if !text.is_empty() {
                lines.push(text);
            }
        }
    }
    lines.join("\n")
}

struct PptxContext<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    names: Vec<String>,
    media_scope: String,
    media_cids: HashMap<String, String>,
    media_bytes: usize,
    attachments: Vec<Attachment>,
    blocks: Vec<Value>,
}

impl<'a> PptxContext<'a> {
    fn read(&mut self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        read_zip_entry(&mut self.archive, path, limit)
    }

    fn read_optional(&mut self, path: &str, limit: u64) -> Option<Vec<u8>> {
        read_zip_entry(&mut self.archive, path, limit).ok().flatten()
    }

    fn rels_for(&mut self, part: &str) -> HashMap<String, Rel> {
        let path = rels_path_for(part);
        self.read_optional(&path, MAX_AUX_BYTES)
            .map(|raw| parse_rels(&raw))
            .unwrap_or_default()
    }

    /// Import one media relationship as an attachment and return its cid.
    /// Unsupported formats, missing files, external links and oversized
    /// media are skipped (never an error, never a panic).
    fn import_media(
        &mut self,
        base_dir: &str,
        rels: &HashMap<String, Rel>,
        rel_id: &str,
    ) -> Option<String> {
        let rel = rels.get(rel_id)?;
        if rel.external {
            return None;
        }
        let target = rel.target.clone();
        let path = resolve_part_path(base_dir, &target)?;
        if let Some(cid) = self.media_cids.get(&path) {
            return Some(cid.clone());
        }
        if self.media_cids.len() >= MAX_MEDIA_FILES || self.media_bytes >= MAX_MEDIA_TOTAL_BYTES {
            return None;
        }
        let extension = path
            .rsplit('.')
            .next()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let mime = match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => return None,
        };
        let (actual, bytes) = match self.read(&path, MAX_IMAGE_BYTES) {
            Ok(Some(data)) => (path.clone(), data),
            _ => {
                let decoded = percent_decode(&path);
                if decoded == path {
                    return None;
                }
                match self.read(&decoded, MAX_IMAGE_BYTES) {
                    Ok(Some(data)) => (decoded, data),
                    _ => return None,
                }
            }
        };
        let size_bytes = bytes.len();
        if size_bytes == 0 || size_bytes > MAX_IMAGE_BYTES as usize {
            return None;
        }
        if self.media_bytes.saturating_add(size_bytes) > MAX_MEDIA_TOTAL_BYTES {
            return None;
        }
        if !image_magic_ok(&extension, &bytes) {
            return None;
        }
        let file_name = actual
            .rsplit('/')
            .next()
            .unwrap_or("image")
            .to_string();
        let ordinal = self.attachments.len() + 1;
        let cid = format!("{}-{ordinal}-{file_name}@capsuleos", self.media_scope);
        let encoded = BASE64.encode(&bytes);
        self.attachments.push(Attachment {
            name: file_name,
            cid: cid.clone(),
            mime_type: mime.to_string(),
            content: String::new(),
            size_bytes,
            raw_b64: Some(encoded),
        });
        self.media_bytes += size_bytes;
        self.media_cids.insert(path, cid.clone());
        Some(cid)
    }

    fn emit_image(&mut self, base_dir: &str, rels: &HashMap<String, Rel>, rel_id: &str) {
        if let Some(cid) = self.import_media(base_dir, rels, rel_id) {
            self.blocks.push(json!({
                "id": new_block_id("image"),
                "type": "image",
                "data": { "cid": format!("cid:{cid}"), "caption": "", "width": 100 }
            }));
        }
    }

    fn emit_slide(&mut self, slide_path: &str, slide_raw: &[u8]) -> Result<(), String> {
        let doc = parse_xml_part(slide_raw, slide_path)?;
        let root = doc.root_element();
        let base_dir = part_dir(slide_path);
        let slide_rels = self.rels_for(slide_path);

        let mut shapes: Vec<PptxShape> = Vec::new();
        for shape in root
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "sp")
            .take(MAX_PPTX_SHAPES_PER_SLIDE)
        {
            let parsed = parse_pptx_shape(shape);
            if !parsed.paragraphs.is_empty() {
                shapes.push(parsed);
            }
        }

        // Title: a `title`/`ctrTitle` placeholder, else the first text shape.
        let mut title_at: Option<(usize, usize)> = None;
        for (shape_index, shape) in shapes.iter().enumerate() {
            if matches!(shape.placeholder.as_str(), "title" | "ctrTitle")
                && !shape.paragraphs.is_empty()
            {
                title_at = Some((shape_index, 0));
                break;
            }
        }
        if title_at.is_none() {
            if let Some(shape_index) = shapes.iter().position(|shape| !shape.paragraphs.is_empty())
            {
                title_at = Some((shape_index, 0));
            }
        }

        if let Some((shape_index, para_index)) = title_at {
            let text = shapes[shape_index].paragraphs[para_index].text.clone();
            self.blocks.push(json!({
                "id": new_block_id("heading"),
                "type": "heading",
                "data": { "level": 1, "text": text }
            }));
        }

        for (shape_index, shape) in shapes.iter().enumerate() {
            for (para_index, para) in shape.paragraphs.iter().enumerate() {
                if title_at == Some((shape_index, para_index)) {
                    continue;
                }
                let indent = "  ".repeat(para.level as usize);
                let body = if para.bullet {
                    format!("{indent}• {}", para.text)
                } else {
                    format!("{indent}{}", para.text)
                };
                self.blocks.push(json!({
                    "id": new_block_id("paragraph"),
                    "type": "paragraph",
                    "data": { "text": body }
                }));
            }
        }

        let mut image_rel_ids: Vec<String> = Vec::new();
        collect_pptx_image_rel_ids(root, &mut image_rel_ids);
        for rel_id in image_rel_ids {
            self.emit_image(base_dir, &slide_rels, &rel_id);
        }

        // Speaker notes: via the slide's notesSlide relationship, or by the
        // conventional `notesSlideN.xml` name matching the slide number.
        let mut notes_path: Option<String> = slide_rels
            .values()
            .find(|rel| !rel.external && rel.kind.ends_with("/notesSlide"))
            .and_then(|rel| resolve_part_path(base_dir, &rel.target));
        if notes_path.is_none() {
            if let Some(number) = pptx_part_number(slide_path) {
                let candidate = format!("ppt/notesSlides/notesSlide{number}.xml");
                if self
                    .names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&candidate))
                {
                    notes_path = Some(candidate);
                }
            }
        }
        if let Some(notes_path) = notes_path {
            if let Some(notes_raw) = self.read_optional(&notes_path, MAX_PART_BYTES) {
                if let Ok(notes_doc) = parse_xml_part(&notes_raw, &notes_path) {
                    let notes = pptx_notes_text(notes_doc.root_element());
                    if !notes.is_empty() {
                        self.blocks.push(json!({
                            "id": new_block_id("callout"),
                            "type": "callout",
                            "data": {
                                "title": "Notes",
                                "content": notes,
                                "icon": "info",
                                "tone": "blue"
                            }
                        }));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Trailing number of a slide/notes part name (`slide12.xml` → `12`).
fn pptx_part_number(part: &str) -> Option<u32> {
    let stem = part.rsplit('/').next().unwrap_or(part);
    let digits: String = stem
        .chars()
        .skip_while(|ch| !ch.is_ascii_digit())
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

fn pptx_slide_sort_key(name: &str) -> (u32, String) {
    (
        pptx_part_number(name).unwrap_or(u32::MAX),
        name.to_ascii_lowercase(),
    )
}

fn pptx_slide_paths(ctx: &mut PptxContext) -> Result<Vec<String>, String> {
    let presentation_path = "ppt/presentation.xml";
    let presentation_raw = ctx.read(presentation_path, MAX_PART_BYTES)?;
    let presentation_rels = if presentation_raw.is_some() {
        ctx.rels_for(presentation_path)
    } else {
        HashMap::new()
    };
    let had_presentation = presentation_raw.is_some();

    let mut ordered: Vec<String> = Vec::new();
    if let Some(raw) = presentation_raw {
        let doc = parse_xml_part(&raw, presentation_path)?;
        for slide_id in doc
            .root_element()
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "sldId")
        {
            let Some(rel_id) = rel_attr(slide_id, "id") else {
                continue;
            };
            let Some(rel) = presentation_rels.get(rel_id) else {
                continue;
            };
            if rel.external {
                continue;
            }
            if let Some(path) = resolve_part_path("ppt", &rel.target) {
                if !ordered.contains(&path) {
                    ordered.push(path);
                }
            }
        }
    }

    // Fallback (missing presentation.xml or unlisted slides): enumerate
    // `ppt/slides/slideN.xml` sorted by N.
    let mut remaining: Vec<String> = ctx
        .names
        .iter()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.starts_with("ppt/slides/")
                && lower.ends_with(".xml")
                && !lower.contains("/_rels/")
        })
        .filter(|name| !ordered.iter().any(|path| path.eq_ignore_ascii_case(name)))
        .cloned()
        .collect();
    remaining.sort_by(|left, right| pptx_slide_sort_key(left).cmp(&pptx_slide_sort_key(right)));
    for path in remaining {
        if !ordered.contains(&path) {
            ordered.push(path);
        }
    }

    if !had_presentation && ordered.is_empty() {
        return Err(
            "not a PowerPoint presentation: ppt/presentation.xml is missing from the archive"
                .to_string(),
        );
    }
    ordered.truncate(MAX_PPTX_SLIDES);
    Ok(ordered)
}

/// Parse a `.pptx` into native blocks: one heading + bullet paragraphs per
/// slide, speaker notes as a callout, pictures as attachments + image blocks.
pub fn pptx_to_blocks(bytes: &[u8], source_cid: &str) -> Result<OfficeImport, String> {
    let archive = open_zip_container(bytes, "pptx", "PowerPoint presentation")?;
    let mut ctx = PptxContext {
        archive,
        names: Vec::new(),
        media_scope: format!("media-{:016x}", source_hash(source_cid)),
        media_cids: HashMap::new(),
        media_bytes: 0,
        attachments: Vec::new(),
        blocks: Vec::new(),
    };
    ctx.names = zip_entry_names(&mut ctx.archive);
    let slides = pptx_slide_paths(&mut ctx)?;
    for slide_path in slides {
        let Some(slide_raw) = ctx.read(&slide_path, MAX_PART_BYTES)? else {
            continue;
        };
        ctx.emit_slide(&slide_path, &slide_raw)?;
    }
    Ok(OfficeImport {
        blocks: ctx.blocks,
        attachments: ctx.attachments,
    })
}

// ---------------------------------------------------------------------------
// ODT (zip + roxmltree, content.xml)
// ---------------------------------------------------------------------------

/// Collect the visible text of an ODF element (`text:p`, `text:h`, …).
fn odt_collect_text(node: Node<'_, '_>, out: &mut String, depth: u8) {
    if depth > 32 {
        return;
    }
    for child in node.children() {
        if let Some(text) = child.text() {
            out.push_str(text);
            continue;
        }
        if !child.is_element() {
            continue;
        }
        match child.tag_name().name() {
            "s" => {
                let count = child
                    .attribute("c")
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 64);
                out.extend(std::iter::repeat(' ').take(count));
            }
            "tab" => out.push('\t'),
            "line-break" => out.push('\n'),
            // Comments, footnotes/endnotes and tracked changes are metadata.
            "annotation" | "annotation-end" | "note" | "tracked-changes" => {}
            _ => odt_collect_text(child, out, depth + 1),
        }
    }
}

fn odt_collect_cell_parts(node: Node<'_, '_>, parts: &mut Vec<String>, depth: u8) {
    if depth > 24 {
        return;
    }
    for child in node.children().filter(|child| child.is_element()) {
        match child.tag_name().name() {
            // Nested tables are flattened away in a cell's text.
            "table" => {}
            "p" | "h" => {
                let mut text = String::new();
                odt_collect_text(child, &mut text, 0);
                let text = text.trim().to_string();
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            _ => odt_collect_cell_parts(child, parts, depth + 1),
        }
    }
}

fn odt_cell_text(cell: Node<'_, '_>) -> String {
    let mut parts: Vec<String> = Vec::new();
    odt_collect_cell_parts(cell, &mut parts, 0);
    parts.join("\n")
}

fn odt_collect_table_rows(
    node: Node<'_, '_>,
    rows: &mut Vec<Vec<String>>,
    depth: u8,
) {
    if depth > 32 || rows.len() >= MAX_TABLE_ROWS {
        return;
    }
    for child in node.children().filter(|child| child.is_element()) {
        if rows.len() >= MAX_TABLE_ROWS {
            break;
        }
        match child.tag_name().name() {
            "table-row" => {
                let mut cells: Vec<String> = Vec::new();
                for cell in child.children().filter(|child| child.is_element()) {
                    if cells.len() >= MAX_TABLE_COLS {
                        break;
                    }
                    match cell.tag_name().name() {
                        "covered-table-cell" => {
                            // Placeholder for a column already emitted by a
                            // preceding `number-columns-spanned` cell.
                        }
                        "table-cell" => {
                            if cells.len() >= MAX_TABLE_COLS {
                                break;
                            }
                            let text = odt_cell_text(cell);
                            let span = cell
                                .attribute("number-columns-spanned")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .unwrap_or(1)
                                .clamp(1, MAX_TABLE_COLS);
                            cells.push(text);
                            for _ in 1..span {
                                if cells.len() >= MAX_TABLE_COLS {
                                    break;
                                }
                                cells.push(String::new());
                            }
                        }
                        _ => {}
                    }
                }
                rows.push(cells);
            }
            "table-header-rows" | "table-rows" | "table-row-group" => {
                odt_collect_table_rows(child, rows, depth + 1);
            }
            _ => {}
        }
    }
}

struct OdtContext {
    source_cid: String,
    blocks: Vec<Value>,
}

impl OdtContext {
    fn emit_paragraph(&mut self, text: &str, prefix: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.blocks.push(json!({
            "id": new_block_id("paragraph"),
            "type": "paragraph",
            "data": { "text": format!("{prefix}{text}") }
        }));
    }

    fn emit_heading(&mut self, level: u8, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.blocks.push(json!({
            "id": new_block_id("heading"),
            "type": "heading",
            "data": { "level": level.clamp(1, 3), "text": text }
        }));
    }

    fn emit_table(&mut self, table: Node<'_, '_>) {
        let mut rows: Vec<Vec<String>> = Vec::new();
        odt_collect_table_rows(table, &mut rows, 0);
        if rows.is_empty() {
            return;
        }
        for row in rows.iter_mut() {
            row.truncate(MAX_TABLE_COLS);
        }
        let width = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .min(MAX_TABLE_COLS);
        if width == 0 {
            return;
        }
        for row in rows.iter_mut() {
            row.truncate(width);
            row.resize(width, String::new());
        }
        trim_grid(&mut rows);
        if rows.is_empty() {
            return;
        }
        let source_cid = self.source_cid.clone();
        self.blocks.push(json!({
            "id": new_block_id("data_grid_view"),
            "type": "data_grid_view",
            "data": {
                "source_cid": source_cid,
                "view": "table",
                "rows": rows,
                "imported_from": "odt",
            }
        }));
    }

    fn walk_list(&mut self, list: Node<'_, '_>, list_depth: usize, recursion: u8) {
        if recursion > 32 || list_depth > 8 {
            return;
        }
        let indent = "  ".repeat(list_depth);
        for item in list.children().filter(|child| child.is_element()) {
            match item.tag_name().name() {
                "list-item" => {
                    for child in item.children().filter(|child| child.is_element()) {
                        match child.tag_name().name() {
                            "p" | "h" => {
                                let mut text = String::new();
                                odt_collect_text(child, &mut text, 0);
                                self.emit_paragraph(&text, &format!("{indent}• "));
                            }
                            "list" => self.walk_list(child, list_depth + 1, recursion + 1),
                            _ => {}
                        }
                    }
                }
                "list" => self.walk_list(item, list_depth + 1, recursion + 1),
                "list-header" => {
                    for child in item.children().filter(|child| child.is_element()) {
                        if matches!(child.tag_name().name(), "p" | "h") {
                            let mut text = String::new();
                            odt_collect_text(child, &mut text, 0);
                            self.emit_paragraph(&text, &format!("{indent}• "));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn walk_blocks(&mut self, container: Node<'_, '_>, depth: u8) {
        if depth > 32 {
            return;
        }
        for child in container.children().filter(|child| child.is_element()) {
            match child.tag_name().name() {
                "h" => {
                    let level = child
                        .attribute("outline-level")
                        .and_then(|value| value.trim().parse::<u8>().ok())
                        .unwrap_or(1);
                    let mut text = String::new();
                    odt_collect_text(child, &mut text, 0);
                    self.emit_heading(level, &text);
                }
                "p" => {
                    let mut text = String::new();
                    odt_collect_text(child, &mut text, 0);
                    self.emit_paragraph(&text, "");
                }
                "list" => self.walk_list(child, 0, depth + 1),
                "table" => self.emit_table(child),
                "section" => self.walk_blocks(child, depth + 1),
                _ => {}
            }
        }
    }
}

/// Parse an `.odt` `content.xml` into native blocks: headings, paragraphs,
/// list items as bullets, tables as inline-rows grids.
pub fn odt_to_blocks(bytes: &[u8], source_cid: &str) -> Result<OfficeImport, String> {
    let mut archive = open_zip_container(bytes, "odt", "OpenDocument text")?;
    let content = read_zip_entry(&mut archive, "content.xml", MAX_PART_BYTES)?
        .ok_or_else(|| "not an OpenDocument text: content.xml is missing from the archive".to_string())?;
    let doc = parse_xml_part(&content, "content.xml")?;
    let root = doc.root_element();
    let body = if root.tag_name().name() == "text" {
        root
    } else {
        child_elem(root, "body")
            .and_then(|body| child_elem(body, "text"))
            .or_else(|| {
                doc.descendants()
                    .find(|node| node.is_element() && node.tag_name().name() == "text")
            })
            .ok_or_else(|| "the OpenDocument has no text body".to_string())?
    };
    let mut ctx = OdtContext {
        source_cid: source_cid.to_string(),
        blocks: Vec::new(),
    };
    ctx.walk_blocks(body, 0);
    Ok(OfficeImport {
        blocks: ctx.blocks,
        attachments: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    /// Build a zip archive in memory (stored by default; real Office files
    /// use deflate, which `docx_reads_deflated_entries` covers).
    fn build_zip_with(method: CompressionMethod, entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(method);
        for (name, data) in entries {
            writer.start_file(*name, options).expect("start zip entry");
            writer.write_all(data).expect("write zip entry");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        build_zip_with(CompressionMethod::Stored, entries)
    }

    fn block_text(block: &Value) -> &str {
        block
            .get("data")
            .and_then(|data| data.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    fn block_type(block: &Value) -> &str {
        block.get("type").and_then(Value::as_str).unwrap_or("")
    }

    /// The media cid the DOCX importer assigns to an embedded file of
    /// `source_cid`: scoped by a short hash of the source document so two
    /// documents never collide, but stable across re-imports of the same one.
    fn media_cid(source_cid: &str, ordinal: usize, file: &str) -> String {
        format!(
            "media-{:016x}-{ordinal}-{file}@capsuleos",
            source_hash(source_cid)
        )
    }

    // ---- DOCX fixtures ---------------------------------------------------

    const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    fn tiny_png() -> Vec<u8> {
        BASE64.decode(TINY_PNG_B64).expect("valid base64 png")
    }

    const DOCX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
  <w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="MyOutline"><w:name w:val="Custom Heading"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
  <w:style w:type="paragraph" w:styleId="SubOutline"><w:name w:val="Sub"/><w:basedOn w:val="MyOutline"/></w:style>
</w:styles>"#;

    const DOCX_NUMBERING: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl>
    <w:lvl w:ilvl="1"><w:numFmt w:val="decimal"/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;

    const DOCX_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>
  <Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image2.emf"/>
  <Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/>
</Relationships>"#;

    const DOCX_DOCUMENT: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document
  xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:v="urn:schemas-microsoft-com:vml">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Hello World</w:t></w:r></w:p>
    <w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:t>text</w:t></w:r><w:del><w:r><w:delText>hidden</w:delText></w:r></w:del><w:r><w:instrText>PAGE</w:instrText></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet item</w:t></w:r></w:p>
    <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Nested numeric</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Doc Title</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="MyOutline"/></w:pPr><w:r><w:t>Custom heading</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Unstyled heading</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="SubOutline"/></w:pPr><w:r><w:t>Via chain</w:t></w:r></w:p>
    <w:p><w:hyperlink r:id="rId9"><w:r><w:t>Open site</w:t></w:r></w:hyperlink></w:p>
    <w:sdt><w:sdtContent><w:p><w:r><w:t>In content control</w:t></w:r></w:p></w:sdtContent></w:sdt>
    <w:p/>
    <w:tbl>
      <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>X</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Y</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Z</w:t></w:r></w:p></w:tc></w:tr>
      <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>P</w:t></w:r></w:p></w:tc></w:tr>
    </w:tbl>
    <w:p><w:r><w:t>Picture:</w:t></w:r><w:r><w:drawing><a:blip r:embed="rId5"/></w:drawing></w:r></w:p>
    <w:p><w:r><w:drawing><a:blip r:embed="rId5"/></w:drawing></w:r></w:p>
    <w:p><w:r><w:drawing><a:blip r:embed="rId6"/></w:drawing></w:r></w:p>
  </w:body>
</w:document>"#;

    fn sample_docx_with(method: CompressionMethod) -> Vec<u8> {
        let png = tiny_png();
        let emf = b"\x01\x00\x00\x00fake emf payload";
        build_zip_with(
            method,
            &[
                ("[Content_Types].xml", b"<Types/>"),
                ("word/document.xml", DOCX_DOCUMENT.as_bytes()),
                ("word/styles.xml", DOCX_STYLES.as_bytes()),
                ("word/numbering.xml", DOCX_NUMBERING.as_bytes()),
                ("word/_rels/document.xml.rels", DOCX_RELS.as_bytes()),
                ("word/media/image1.png", png.as_slice()),
                ("word/media/image2.emf", emf.as_slice()),
            ],
        )
    }

    fn sample_docx() -> Vec<u8> {
        sample_docx_with(CompressionMethod::Stored)
    }

    #[test]
    fn docx_reads_deflated_entries() {
        // Real Office files compress every part; make sure the reader inflates
        // them (the stored fixtures above never exercise the deflate path).
        let bytes = sample_docx_with(CompressionMethod::Deflated);
        let imported = docx_to_blocks(&bytes, "cid-deflate").expect("deflated docx");
        assert_eq!(imported.blocks.len(), 14);
        assert_eq!(block_text(&imported.blocks[0]), "Hello World");
        assert_eq!(imported.attachments.len(), 1);
        assert_eq!(
            imported.attachments[0].cid,
            media_cid("cid-deflate", 1, "image1.png")
        );
    }

    #[test]
    fn docx_headings_paragraphs_lists_tables_and_images() {
        let bytes = sample_docx();
        let imported = docx_to_blocks(&bytes, "src-cid-1").expect("docx import");
        let blocks = &imported.blocks;

        let types: Vec<&str> = blocks.iter().map(block_type).collect();
        assert_eq!(
            types,
            vec![
                "heading",      // 0 Hello World (Heading1 style)
                "paragraph",    // 1 Plain text
                "paragraph",    // 2 bullet
                "paragraph",    // 3 nested decimal
                "heading",      // 4 Doc Title
                "heading",      // 5 Custom heading (outlineLvl)
                "heading",      // 6 Unstyled heading (style id only)
                "heading",      // 7 Via chain (basedOn)
                "paragraph",    // 8 hyperlink
                "paragraph",    // 9 content control
                "data_grid_view", // 10 table
                "paragraph",    // 11 Picture:
                "image",        // 12 image1.png
                "image",        // 13 same image referenced twice
            ],
            "unexpected block sequence: {types:?}"
        );

        // Heading text and levels.
        assert_eq!(block_text(&blocks[0]), "Hello World");
        assert_eq!(blocks[0]["data"]["level"], 1);
        assert_eq!(block_text(&blocks[4]), "Doc Title");
        assert_eq!(blocks[4]["data"]["level"], 1);
        assert_eq!(block_text(&blocks[5]), "Custom heading");
        assert_eq!(blocks[5]["data"]["level"], 2);
        assert_eq!(block_text(&blocks[6]), "Unstyled heading");
        assert_eq!(blocks[6]["data"]["level"], 2);
        assert_eq!(block_text(&blocks[7]), "Via chain");
        assert_eq!(blocks[7]["data"]["level"], 2);

        // Paragraph text: deleted text and field codes are dropped.
        assert_eq!(block_text(&blocks[1]), "Plain text");
        // Bullet list.
        assert_eq!(block_text(&blocks[2]), "• Bullet item");
        // Nested decimal list: two spaces of indent + counter.
        assert_eq!(block_text(&blocks[3]), "  1. Nested numeric");
        // Hyperlink keeps its text and appends the external target.
        assert_eq!(block_text(&blocks[8]), "Open site (https://example.com)");
        // Content control (w:sdt) is unwrapped.
        assert_eq!(block_text(&blocks[9]), "In content control");

        // Table: gridSpan pads, vMerge continue blanks, rows are rectangular.
        let table = &blocks[10];
        assert_eq!(table["data"]["imported_from"], "docx");
        assert_eq!(table["data"]["source_cid"], "src-cid-1");
        assert_eq!(table["data"]["view"], "table");
        assert_eq!(
            table["data"]["rows"],
            json!([
                ["A1", "", "B1"],
                ["X", "Y", "Z"],
                ["", "P", ""],
            ])
        );
        // The EMF-only paragraph at the end produced no block.
        assert_eq!(blocks.len(), 14);

        // Images: one attachment (deduped), image blocks point at its cid.
        assert_eq!(imported.attachments.len(), 1);
        let attachment = &imported.attachments[0];
        assert_eq!(attachment.name, "image1.png");
        assert_eq!(attachment.cid, media_cid("src-cid-1", 1, "image1.png"));
        assert_eq!(attachment.mime_type, "image/png");
        assert_eq!(attachment.size_bytes, tiny_png().len());
        assert!(attachment.content.is_empty());
        let raw = attachment.raw_b64.as_deref().expect("raw_b64 present");
        assert_eq!(BASE64.decode(raw).expect("valid base64"), tiny_png());

        // Image blocks reference the attachment cid as "cid:" followed by the
        // attachment cid — no angle brackets (blocks/image.rs trims only the
        // "cid:" prefix, so brackets made the lookup fail and the picture
        // render as empty).
        let expected_cid = format!("cid:{}", media_cid("src-cid-1", 1, "image1.png"));
        assert_eq!(blocks[12]["data"]["cid"], expected_cid.as_str());
        assert_eq!(blocks[13]["data"]["cid"], expected_cid.as_str());
        assert!(
            !expected_cid.contains('<') && !expected_cid.contains('>'),
            "image cid must not carry angle brackets: {expected_cid}"
        );
        assert_eq!(blocks[12]["data"]["caption"], "");
        assert_eq!(blocks[12]["data"]["width"], 100);
    }

    #[test]
    fn docx_embedded_media_cids_are_scoped_to_the_source_document() {
        let bytes = sample_docx();

        // Two different documents that both embed word/media/image1.png must
        // get different cids, or the second import would show (and overwrite)
        // the first document's picture.
        let first = docx_to_blocks(&bytes, "first.docx@capsuleos").expect("first docx");
        let second = docx_to_blocks(&bytes, "second.docx@capsuleos").expect("second docx");
        assert_eq!(first.attachments.len(), 1);
        assert_eq!(second.attachments.len(), 1);
        let first_cid = first.attachments[0].cid.clone();
        let second_cid = second.attachments[0].cid.clone();
        assert_ne!(
            first_cid, second_cid,
            "media cids must not collide across source documents"
        );
        assert_eq!(first_cid, media_cid("first.docx@capsuleos", 1, "image1.png"));
        assert_eq!(
            second_cid,
            media_cid("second.docx@capsuleos", 1, "image1.png")
        );
        for cid in [&first_cid, &second_cid] {
            assert!(cid.starts_with("media-"), "unexpected cid prefix: {cid}");
            assert!(
                cid.ends_with("-1-image1.png@capsuleos"),
                "unexpected cid suffix: {cid}"
            );
        }

        // Re-importing the SAME document yields identical cids (and image-block
        // references), so the shell's replace-in-place updates the same
        // attachment instead of accumulating copies.
        let again = docx_to_blocks(&bytes, "first.docx@capsuleos").expect("re-import");
        assert_eq!(again.attachments.len(), 1);
        assert_eq!(again.attachments[0].cid, first_cid);
        let image_cids = |imported: &OfficeImport| -> Vec<String> {
            imported
                .blocks
                .iter()
                .filter(|block| block_type(block) == "image")
                .map(|block| {
                    block["data"]["cid"]
                        .as_str()
                        .unwrap_or("")
                        .to_string()
                })
                .collect()
        };
        let expected_image_cid = format!("cid:{first_cid}");
        assert_eq!(
            image_cids(&first),
            vec![expected_image_cid.clone(), expected_image_cid.clone()]
        );
        assert_eq!(image_cids(&again), image_cids(&first));
        // The image block's cid is literally "cid:" + the attachment cid.
        assert_eq!(first.blocks[12]["data"]["cid"], expected_image_cid.as_str());
        assert_eq!(second.blocks[12]["data"]["cid"], format!("cid:{second_cid}"));
    }

    #[test]
    fn docx_missing_document_part_is_a_clear_error() {
        let bytes = build_zip(&[("word/styles.xml", DOCX_STYLES.as_bytes())]);
        let err = docx_to_blocks(&bytes, "cid").expect_err("must reject");
        assert!(
            err.contains("document.xml"),
            "error should name the missing part: {err}"
        );
    }

    #[test]
    fn docx_rejects_non_zip_and_corrupt_input() {
        let err = docx_to_blocks(b"definitely not a zip archive", "cid").expect_err("must reject");
        let lower = err.to_lowercase();
        assert!(
            lower.contains("docx") || lower.contains("zip"),
            "error should explain the container is unreadable: {err}"
        );

        // Truncated archive header.
        let mut corrupt = sample_docx();
        corrupt.truncate(24);
        let err = docx_to_blocks(&corrupt, "cid").expect_err("must reject");
        assert!(!err.is_empty());
    }

    #[test]
    fn docx_malformed_document_xml_is_an_error_not_a_panic() {
        let bytes = build_zip(&[("word/document.xml", b"<w:document><w:body")]);
        let err = docx_to_blocks(&bytes, "cid").expect_err("must reject");
        assert!(
            err.contains("document.xml"),
            "error should mention the broken part: {err}"
        );
    }

    #[test]
    fn docx_empty_document_yields_no_blocks() {
        let xml = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/><w:tbl><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#;
        let bytes = build_zip(&[("word/document.xml", xml.as_slice())]);
        let imported = docx_to_blocks(&bytes, "cid").expect("empty docx import");
        assert!(imported.blocks.is_empty(), "no blocks expected: {:?}", imported.blocks);
        assert!(imported.attachments.is_empty());
    }

    // ---- XLSX fixtures ---------------------------------------------------

    const XLSX_CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet3.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>"#;

    const XLSX_ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

    const XLSX_WORKBOOK: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Data" sheetId="1" r:id="rId1"/>
    <sheet name="Second" sheetId="2" r:id="rId2"/>
    <sheet name="Empty" sheetId="3" r:id="rId3"/>
  </sheets>
</workbook>"#;

    const XLSX_WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

    // cellXfs[0] = General, cellXfs[1] = builtin date format 14 (m/d/yyyy).
    const XLSX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>
  <fills count="1"><fill><patternFill patternType="none"/></fill></fills>
  <borders count="1"><border/></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="2">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
  </cellXfs>
</styleSheet>"#;

    const XLSX_SHEET1: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Name</t></is></c>
      <c r="B1" t="inlineStr"><is><t>Qty</t></is></c>
      <c r="C1" t="inlineStr"><is><t>When</t></is></c>
      <c r="D1" t="inlineStr"><is><t>At</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Widget</t></is></c>
      <c r="B2"><v>42</v></c>
      <c r="C2" s="1"><v>45292</v></c>
      <c r="D2" s="1"><v>45292.5</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>Gadget</t></is></c>
      <c r="B3"><v>3.25</v></c>
    </row>
    <row r="4">
      <c r="B4" t="b"><v>1</v></c>
      <c r="D4"><v>2</v></c>
    </row>
  </sheetData>
</worksheet>"#;

    const XLSX_SHEET2: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Only</t></is></c></row>
    <row r="3"><c r="B3" t="inlineStr"><is><t>Shifted</t></is></c></row>
  </sheetData>
</worksheet>"#;

    const XLSX_SHEET3_EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
</worksheet>"#;

    fn sample_xlsx() -> Vec<u8> {
        build_zip(&[
            ("[Content_Types].xml", XLSX_CONTENT_TYPES.as_bytes()),
            ("_rels/.rels", XLSX_ROOT_RELS.as_bytes()),
            ("xl/workbook.xml", XLSX_WORKBOOK.as_bytes()),
            ("xl/_rels/workbook.xml.rels", XLSX_WORKBOOK_RELS.as_bytes()),
            ("xl/styles.xml", XLSX_STYLES.as_bytes()),
            ("xl/worksheets/sheet1.xml", XLSX_SHEET1.as_bytes()),
            ("xl/worksheets/sheet2.xml", XLSX_SHEET2.as_bytes()),
            ("xl/worksheets/sheet3.xml", XLSX_SHEET3_EMPTY.as_bytes()),
        ])
    }

    #[test]
    fn xlsx_multi_sheet_rows_sparse_cells_and_dates() {
        let bytes = sample_xlsx();
        let imported = xlsx_to_blocks(&bytes, "src-cid-2").expect("xlsx import");

        // Three sheets in the workbook, the empty one is skipped.
        assert_eq!(imported.blocks.len(), 2);
        assert!(imported.attachments.is_empty());

        let first = &imported.blocks[0];
        assert_eq!(block_type(first), "data_grid_view");
        assert_eq!(first["data"]["sheet"], "Data");
        assert_eq!(first["data"]["sheet_index"], 0);
        assert_eq!(first["data"]["view"], "table");
        assert_eq!(first["data"]["source_cid"], "src-cid-2");
        assert_eq!(first["data"]["imported_from"], "xlsx");
        assert_eq!(first["data"]["truncated"], false);
        assert_eq!(
            first["data"]["rows"],
            json!([
                ["Name", "Qty", "When", "At"],
                ["Widget", "42", "2024-01-01", "2024-01-01 12:00"],
                ["Gadget", "3.25", "", ""],
                ["", "TRUE", "", "2"],
            ])
        );

        let second = &imported.blocks[1];
        assert_eq!(second["data"]["sheet"], "Second");
        assert_eq!(second["data"]["sheet_index"], 1);
        // Sparse row: the gap row stays empty and B3 lands in column 1.
        assert_eq!(
            second["data"]["rows"],
            json!([
                ["Only", ""],
                ["", ""],
                ["", "Shifted"],
            ])
        );
    }

    #[test]
    fn xlsx_truncates_oversized_sheet() {
        let mut sheet = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );
        for row in 1..=5002u32 {
            sheet.push_str(&format!(
                r#"<row r="{row}"><c r="A{row}"><v>{row}</v></c></row>"#
            ));
        }
        sheet.push_str("</sheetData></worksheet>");

        let workbook = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Big" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
        let workbook_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;

        let bytes = build_zip(&[
            ("_rels/.rels", XLSX_ROOT_RELS.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ]);
        let imported = xlsx_to_blocks(&bytes, "cid").expect("xlsx import");
        assert_eq!(imported.blocks.len(), 1);
        let block = &imported.blocks[0];
        assert_eq!(block["data"]["truncated"], true);
        let rows = block["data"]["rows"].as_array().expect("rows array");
        assert_eq!(rows.len(), MAX_XLSX_ROWS);
        assert_eq!(rows[0], json!(["1"]));
        assert_eq!(rows[MAX_XLSX_ROWS - 1], json!(["5000"]));
    }

    /// Patch the declared uncompressed size of one zip entry in both the local
    /// file header and the central directory header — lets a test simulate a
    /// zip bomb (tiny archive, huge declared expansion) without generating
    /// 64 MB of real data. Returns false if the entry was not found.
    fn bump_declared_uncompressed_size(archive: &mut [u8], entry: &str, size: u32) -> bool {
        let mut patched = false;
        let mut offset = 0;
        while offset + 4 <= archive.len() {
            let sig = &archive[offset..offset + 4];
            // (name-len field, extra-len field, size field, name start)
            let (name_len_at, extra_len_at, size_at, name_at) = if sig == b"PK\x03\x04" {
                if offset + 30 > archive.len() {
                    break;
                }
                (offset + 26, offset + 28, offset + 22, offset + 30)
            } else if sig == b"PK\x01\x02" {
                if offset + 46 > archive.len() {
                    break;
                }
                (offset + 28, offset + 30, offset + 24, offset + 46)
            } else {
                offset += 1;
                continue;
            };
            let name_len = u16::from_le_bytes([archive[name_len_at], archive[name_len_at + 1]]) as usize;
            let extra_len = u16::from_le_bytes([archive[extra_len_at], archive[extra_len_at + 1]]) as usize;
            if name_at + name_len <= archive.len()
                && &archive[name_at..name_at + name_len] == entry.as_bytes()
            {
                archive[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
                patched = true;
                offset = name_at + name_len + extra_len;
            } else {
                offset += 4;
            }
        }
        patched
    }

    #[test]
    fn xlsx_zip_bomb_sheets_are_refused_before_materialising() {
        // A normal workbook passes the production pre-check.
        let bytes = sample_xlsx();
        assert!(
            check_xlsx_zip_bomb(&bytes, MAX_XLSX_SHEET_UNCOMPRESSED_BYTES).is_ok(),
            "a normal workbook must pass the zip-bomb pre-check"
        );

        // A sheet over the cap is refused with a clear, named error (a tiny
        // cap lets the real fixture exercise the rejection path).
        let err = check_xlsx_zip_bomb(&bytes, 8).expect_err("oversized sheet must be refused");
        let lower = err.to_lowercase();
        assert!(
            lower.contains("too large") && err.contains("worksheet"),
            "error should name the worksheet and say it is too large: {err}"
        );

        // Zip bomb: a tiny archive whose worksheet entry CLAIMS to expand past
        // the 64 MB cap. xlsx_to_blocks must refuse it from the zip metadata
        // alone, before calamine inflates anything.
        let mut bomb = sample_xlsx();
        assert!(
            bump_declared_uncompressed_size(
                &mut bomb,
                "xl/worksheets/sheet1.xml",
                (MAX_XLSX_SHEET_UNCOMPRESSED_BYTES + 1) as u32
            ),
            "fixture should contain the sheet entry"
        );
        let err = xlsx_to_blocks(&bomb, "cid-bomb").expect_err("zip bomb must be refused");
        assert!(
            err.to_lowercase().contains("too large")
                && err.contains("xl/worksheets/sheet1.xml"),
            "error should name the oversized worksheet: {err}"
        );
    }

    #[test]
    fn xlsx_rejects_garbage() {
        let err = xlsx_to_blocks(b"not a spreadsheet at all", "cid").expect_err("must reject");
        assert!(
            err.contains("spreadsheet") || err.contains("workbook"),
            "error should explain the failure: {err}"
        );
    }

    // ---- PPTX fixtures ---------------------------------------------------

    const PPTX_PRESENTATION: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId2"/>
    <p:sldId id="257" r:id="rId1"/>
  </p:sldIdLst>
</p:presentation>"#;

    const PPTX_PRESENTATION_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
</Relationships>"#;

    const PPTX_SLIDE1: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
        <p:spPr/>
        <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Quarterly Plan</a:t></a:r></a:p></p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="Body"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr>
        <p:spPr/>
        <p:txBody>
          <a:bodyPr/><a:lstStyle/>
          <a:p><a:pPr lvl="0"/><a:r><a:t>Revenue up</a:t></a:r></a:p>
          <a:p><a:pPr lvl="1"/><a:r><a:t>Costs down</a:t></a:r></a:p>
          <a:p><a:pPr lvl="0"><a:buNone/></a:pPr><a:r><a:t>Plain subline</a:t></a:r></a:p>
          <a:p><a:endParaRPr/></a:p>
        </p:txBody>
      </p:sp>
      <p:pic>
        <p:nvPicPr><p:cNvPr id="4" name="Picture 1"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>
        <p:blipFill><a:blip r:embed="rId3"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>
        <p:spPr/>
      </p:pic>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

    const PPTX_SLIDE1_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/>
</Relationships>"#;

    const PPTX_NOTES1: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Slide Image"/><p:cNvSpPr/><p:nvPr><p:ph type="sldImg"/></p:nvPr></p:nvSpPr>
        <p:spPr/>
        <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>ignore this</a:t></a:r></a:p></p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="3" name="Notes"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr>
        <p:spPr/>
        <p:txBody>
          <a:bodyPr/><a:lstStyle/>
          <a:p><a:r><a:t>Remember to mention Q4</a:t></a:r></a:p>
          <a:p><a:r><a:t>Second note line</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:notes>"#;

    const PPTX_SLIDE2: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="TextBox 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
        <p:spPr/>
        <p:txBody>
          <a:bodyPr/><a:lstStyle/>
          <a:p><a:r><a:t>Fallback Title</a:t></a:r></a:p>
          <a:p><a:r><a:t>Bullet one</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>"#;

    fn sample_pptx() -> Vec<u8> {
        let png = tiny_png();
        build_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("ppt/presentation.xml", PPTX_PRESENTATION.as_bytes()),
            (
                "ppt/_rels/presentation.xml.rels",
                PPTX_PRESENTATION_RELS.as_bytes(),
            ),
            ("ppt/slides/slide1.xml", PPTX_SLIDE1.as_bytes()),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                PPTX_SLIDE1_RELS.as_bytes(),
            ),
            ("ppt/slides/slide2.xml", PPTX_SLIDE2.as_bytes()),
            ("ppt/notesSlides/notesSlide1.xml", PPTX_NOTES1.as_bytes()),
            ("ppt/media/image1.png", png.as_slice()),
        ])
    }

    #[test]
    fn document_kind_routes_pptx_and_odt() {
        assert_eq!(document_kind("Deck.PPTX"), DocumentKind::Pptx);
        assert_eq!(document_kind("notes.odt"), DocumentKind::Odt);
        assert_eq!(document_kind("page.html"), DocumentKind::Html);
        assert_eq!(document_kind("INDEX.HTM"), DocumentKind::Html);
        assert_eq!(document_kind("legacy.ppt"), DocumentKind::Unknown);
        assert_eq!(document_kind("mystery.bin"), DocumentKind::Unknown);
        // Existing routes stay intact.
        assert_eq!(document_kind("a.docx"), DocumentKind::Docx);
        assert_eq!(document_kind("a.ods"), DocumentKind::Xlsx);
    }

    #[test]
    fn pptx_slides_titles_bullets_notes_and_images() {
        let bytes = sample_pptx();
        let imported = pptx_to_blocks(&bytes, "deck-cid").expect("pptx import");
        let blocks = &imported.blocks;

        let types: Vec<&str> = blocks.iter().map(block_type).collect();
        assert_eq!(
            types,
            vec![
                "heading",   // slide2 (presentation order: rId2 first)
                "paragraph", // "• Bullet one"
                "heading",   // slide1 title placeholder
                "paragraph", // "• Revenue up"
                "paragraph", // "  • Costs down"
                "paragraph", // "Plain subline" (buNone)
                "image",
                "callout", // speaker notes
            ],
            "unexpected block sequence: {types:?}"
        );

        // Slide order follows presentation.xml (slide2 before slide1).
        assert_eq!(block_text(&blocks[0]), "Fallback Title");
        assert_eq!(blocks[0]["data"]["level"], 1);
        assert_eq!(block_text(&blocks[1]), "• Bullet one");

        assert_eq!(block_text(&blocks[2]), "Quarterly Plan");
        assert_eq!(blocks[2]["data"]["level"], 1);
        assert_eq!(block_text(&blocks[3]), "• Revenue up");
        assert_eq!(block_text(&blocks[4]), "  • Costs down");
        assert_eq!(block_text(&blocks[5]), "Plain subline");

        // Image attachment follows the same scoped-cid convention as DOCX.
        assert_eq!(imported.attachments.len(), 1);
        let attachment = &imported.attachments[0];
        assert_eq!(attachment.name, "image1.png");
        assert_eq!(attachment.mime_type, "image/png");
        assert_eq!(attachment.cid, media_cid("deck-cid", 1, "image1.png"));
        assert_eq!(blocks[6]["data"]["cid"], format!("cid:{}", media_cid("deck-cid", 1, "image1.png")));

        // Speaker notes become a callout; slide-image placeholder is ignored.
        assert_eq!(blocks[7]["data"]["title"], "Notes");
        assert_eq!(
            blocks[7]["data"]["content"],
            "Remember to mention Q4\nSecond note line"
        );
    }

    #[test]
    fn pptx_rejects_garbage_and_missing_presentation() {
        let err = pptx_to_blocks(b"not a zip archive", "cid").expect_err("must reject");
        let lower = err.to_lowercase();
        assert!(
            lower.contains("pptx") || lower.contains("zip"),
            "error should explain the container is unreadable: {err}"
        );

        let bytes = build_zip(&[("readme.txt", b"hello".as_slice())]);
        let err = pptx_to_blocks(&bytes, "cid").expect_err("must reject");
        assert!(
            err.contains("presentation.xml"),
            "error should name the missing part: {err}"
        );
    }

    // ---- ODT fixtures ----------------------------------------------------

    const ODT_CONTENT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content
  xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
  xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
  xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
  office:version="1.3">
  <office:body>
    <office:text>
      <text:h text:outline-level="1">Project Notes</text:h>
      <text:p>Intro <text:span>with span</text:span> and<text:s text:c="2"/>spacing</text:p>
      <text:p/>
      <text:h text:outline-level="5">Deep Heading</text:h>
      <text:list>
        <text:list-item><text:p>First item</text:p></text:list-item>
        <text:list-item>
          <text:p>Second item</text:p>
          <text:list>
            <text:list-item><text:p>Nested item</text:p></text:list-item>
          </text:list>
        </text:list-item>
      </text:list>
      <table:table>
        <table:table-header-rows>
          <table:table-row>
            <table:table-cell><text:p>Name</text:p></table:table-cell>
            <table:table-cell><text:p>Qty</text:p></table:table-cell>
          </table:table-row>
        </table:table-header-rows>
        <table:table-row>
          <table:table-cell><text:p>Widget</text:p></table:table-cell>
          <table:table-cell><text:p>3</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell table:number-columns-spanned="2"><text:p>Wide</text:p></table:table-cell>
          <table:covered-table-cell/>
        </table:table-row>
      </table:table>
    </office:text>
  </office:body>
</office:document-content>"#;

    fn sample_odt() -> Vec<u8> {
        build_zip(&[
            (
                "mimetype",
                b"application/vnd.oasis.opendocument.text".as_slice(),
            ),
            ("content.xml", ODT_CONTENT.as_bytes()),
        ])
    }

    #[test]
    fn odt_content_headings_paragraphs_lists_and_tables() {
        let bytes = sample_odt();
        let imported = odt_to_blocks(&bytes, "odt-cid").expect("odt import");
        let blocks = &imported.blocks;
        assert!(imported.attachments.is_empty());

        let types: Vec<&str> = blocks.iter().map(block_type).collect();
        assert_eq!(
            types,
            vec![
                "heading",
                "paragraph",
                "heading",
                "paragraph",
                "paragraph",
                "paragraph",
                "data_grid_view",
            ],
            "unexpected block sequence: {types:?}"
        );

        assert_eq!(block_text(&blocks[0]), "Project Notes");
        assert_eq!(blocks[0]["data"]["level"], 1);
        assert_eq!(block_text(&blocks[1]), "Intro with span and  spacing");
        // outline-level 5 clamps to the supported heading depth.
        assert_eq!(block_text(&blocks[2]), "Deep Heading");
        assert_eq!(blocks[2]["data"]["level"], 3);
        assert_eq!(block_text(&blocks[3]), "• First item");
        assert_eq!(block_text(&blocks[4]), "• Second item");
        assert_eq!(block_text(&blocks[5]), "  • Nested item");

        let table = &blocks[6];
        assert_eq!(table["data"]["imported_from"], "odt");
        assert_eq!(table["data"]["source_cid"], "odt-cid");
        assert_eq!(table["data"]["view"], "table");
        assert_eq!(
            table["data"]["rows"],
            json!([
                ["Name", "Qty"],
                ["Widget", "3"],
                ["Wide", ""],
            ])
        );
    }

    #[test]
    fn odt_rejects_garbage_missing_and_malformed_content() {
        let err = odt_to_blocks(b"not a zip archive", "cid").expect_err("must reject");
        let lower = err.to_lowercase();
        assert!(
            lower.contains("odt") || lower.contains("zip"),
            "error should explain the container is unreadable: {err}"
        );

        let bytes = build_zip(&[("styles.xml", b"<x/>".as_slice())]);
        let err = odt_to_blocks(&bytes, "cid").expect_err("must reject");
        assert!(
            err.contains("content.xml"),
            "error should name the missing part: {err}"
        );

        let bytes = build_zip(&[("content.xml", b"<office:document-content".as_slice())]);
        let err = odt_to_blocks(&bytes, "cid").expect_err("must reject");
        assert!(
            err.contains("content.xml"),
            "parse error should name the broken part: {err}"
        );
    }
}
