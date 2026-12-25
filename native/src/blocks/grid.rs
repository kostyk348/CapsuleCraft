//! Data grid / table block renderer and CSV helpers.
//!
//! Roadmap item: `=…` formula cells evaluated by the same offline boa engine
//! as code blocks — `=SUM(A1:A5)`, `=AVG(B2:B9)`, `=MIN`, `=MAX`, `=COUNT`,
//! plain arithmetic and nested cell references. The raw formula is what gets
//! stored; the computed value is what you normally see.
//!
//! Issue #77: XLSX/DOCX importers emit `data_grid_view` blocks with the table
//! inline as `data.rows` (plus `data.sheet`, `data.sheet_index`,
//! `data.truncated`, `data.imported_from`, `data.source_cid`). Those blocks
//! render and edit even when the source attachment is not in the page; the
//! legacy CSV-attachment grid keeps reading/writing `attachments[i].content`.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use egui::{
    vec2, Align, Button, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit, Ui,
};
use serde_json::{json, Value};

use crate::i18n::{t, Key, Locale};
use crate::mime::Attachment;
use crate::theme;
use crate::{hud, js_engine, text_button};

/// Tables larger than this are virtualized: only rows intersecting the
/// scroll viewport are built each frame instead of `rows * columns` widgets
/// (a 5000x8 sheet otherwise creates 40 000 cells per frame ~300 ms).
const VIRTUAL_ROW_THRESHOLD: usize = 60;
/// Height cap for virtualized tables so they do not dominate the document;
/// the table header stays row 0 of the virtualized slice (first visible row).
const VIRTUAL_TABLE_MAX_HEIGHT: f32 = 420.0;
/// Fixed row pitch input for `ScrollArea::show_rows`: cell content height
/// plus the vertical item spacing (see `VIRTUAL_ROW_GAP`).
const VIRTUAL_ROW_CONTENT_HEIGHT: f32 = 22.0;
const VIRTUAL_ROW_GAP: f32 = 2.0;
/// Horizontal allowance taken from the grid's available width for padding /
/// scrollbar before splitting the rest among columns.
const GRID_ROW_PADDING: f32 = 24.0;
/// Below this column count columns use the roomy 6 px gap; imported Excel
/// sheets (typically 8-30 columns) switch to the tighter 4 px gap so more
/// columns fit on the page.
const GRID_TIGHT_GAP_COLUMNS: usize = 10;
const GRID_WIDE_CELL_GAP: f32 = 6.0;
const GRID_TIGHT_CELL_GAP: f32 = 4.0;
/// Smallest cell width. 40 px fits 20 columns on a 960 px page
/// (gap 4: (936 - 76) / 20 = 43 px) without forcing horizontal scroll; the
/// `ScrollArea::horizontal` wrapper still handles tables wider than that
/// (e.g. 30+ columns).
pub(crate) const GRID_MIN_CELL_WIDTH: f32 = 40.0;

/// Column gap for `columns` cells; matches the horizontal layout spacing used
/// while drawing rows so the computed total width equals the laid-out width.
pub(crate) fn grid_column_gap(columns: usize) -> f32 {
    if columns >= GRID_TIGHT_GAP_COLUMNS {
        GRID_TIGHT_CELL_GAP
    } else {
        GRID_WIDE_CELL_GAP
    }
}

/// Adaptive cell width: split the available page width (minus row padding and
/// inter-column gaps) evenly across all columns, clamped to
/// `GRID_MIN_CELL_WIDTH`. Never depends on a fixed 70 px floor, so imported
/// tables with 10-20 columns shrink to fit instead of overflowing.
pub(crate) fn grid_cell_width(available: f32, columns: usize) -> f32 {
    let columns = columns.max(1);
    let gap = grid_column_gap(columns);
    let available_for_cells = (available - GRID_ROW_PADDING).max(0.0);
    let width = (available_for_cells - gap * columns.saturating_sub(1) as f32) / columns as f32;
    width.max(GRID_MIN_CELL_WIDTH)
}

/// Full laid-out table width: `columns` cells plus the gaps between them.
/// Used by the draw path for the underline and the min-width declaration so
/// header and body rows share exactly the same geometry.
pub(crate) fn grid_total_width(available: f32, columns: usize) -> f32 {
    let columns = columns.max(1);
    grid_cell_width(available, columns) * columns as f32
        + grid_column_gap(columns) * columns.saturating_sub(1) as f32
}

#[cfg(test)]
thread_local! {
    static RENDERED_ROWS: std::cell::Cell<usize> = std::cell::Cell::new(0);
    static RENDERED_MIN_ROW: std::cell::Cell<usize> = std::cell::Cell::new(usize::MAX);
    static RENDERED_MAX_ROW: std::cell::Cell<usize> = std::cell::Cell::new(0);
    static RENDERED_CELL_WIDTHS: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Test-only probe: records the actual width of every rendered cell so tests
/// can verify header/body cells share the adaptive width.
fn note_rendered_cell_width(width: f32) {
    #[cfg(test)]
    {
        RENDERED_CELL_WIDTHS.with(|cell| cell.borrow_mut().push(width));
    }
    #[cfg(not(test))]
    {
        let _ = width;
    }
}

/// Test-only probe: counts every table row the renderer actually builds this
/// thread/frame (`show_rows` must keep this to the visible slice).
fn note_rendered_row(row_index: usize) {
    #[cfg(test)]
    {
        RENDERED_ROWS.with(|cell| cell.set(cell.get() + 1));
        RENDERED_MIN_ROW.with(|cell| cell.set(cell.get().min(row_index)));
        RENDERED_MAX_ROW.with(|cell| cell.set(cell.get().max(row_index)));
    }
    #[cfg(not(test))]
    {
        let _ = row_index;
    }
}

/// The formula cell currently being edited, across frames.
/// `just` marks the frame right after entering, to request focus once.
static EDIT_CELL: OnceLock<Mutex<Option<EditCell>>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditCell {
    block_id: String,
    row: usize,
    col: usize,
    just_entered: bool,
}

fn editing_cell() -> Option<EditCell> {
    EDIT_CELL
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()?
        .clone()
}

fn set_editing(cell: Option<EditCell>) {
    if let Ok(mut slot) = EDIT_CELL.get_or_init(|| Mutex::new(None)).lock() {
        *slot = cell;
    }
}

/// Parsed-CSV cache for the legacy attachment-backed grid: keyed by
/// attachment cid and content hash, so the every-frame draw does not
/// re-parse the CSV. Hash (not length) catches same-length edits.
const CSV_CACHE_CAP: usize = 8;

type CsvCache = HashMap<String, (u64, Vec<Vec<String>>)>;

static CSV_CACHE: OnceLock<Mutex<CsvCache>> = OnceLock::new();

fn csv_cache() -> &'static Mutex<CsvCache> {
    CSV_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn content_hash(content: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

/// Parsed table for a CSV attachment, reused while its content is unchanged.
fn cached_csv_table(attachment: &Attachment) -> Vec<Vec<String>> {
    let hash = content_hash(&attachment.content);
    if let Ok(guard) = csv_cache().lock() {
        if let Some((cached_hash, table)) = guard.get(&attachment.cid) {
            if *cached_hash == hash {
                return table.clone();
            }
        }
    }
    let table = parse_csv(&attachment.content);
    if let Ok(mut guard) = csv_cache().lock() {
        if guard.len() >= CSV_CACHE_CAP && !guard.contains_key(&attachment.cid) {
            guard.clear();
        }
        guard.insert(attachment.cid.clone(), (hash, table.clone()));
    }
    table
}

/// Keep the cache in step with a write-back from a cell edit / add row / add
/// column so the next frame does not re-parse what we just serialised.
fn store_csv_cache(cid: &str, content: &str, table: &[Vec<String>]) {
    if let Ok(mut guard) = csv_cache().lock() {
        if guard.len() >= CSV_CACHE_CAP && !guard.contains_key(cid) {
            guard.clear();
        }
        guard.insert(cid.to_string(), (content_hash(content), table.to_vec()));
    }
}

/// Split CSV into rows (RFC 4180-style quoting for legacy attachments).
///
/// - Quoted fields: `"a,b"`, doubled quotes `""` decode to a literal `"`,
///   embedded `\n` / `\r\n` stay inside the cell; quotes only open a field
///   at its start, so `a"b` is a plain cell.
/// - Line endings: `\r\n`, `\n` and legacy `\r` (old `.lines()` missed CR).
/// - Unquoted cells keep the historical whitespace trimming; quoted cells
///   are preserved verbatim. Blank records (whitespace-only, no quotes) are
///   skipped as before, so a trailing newline adds no empty row.
/// - Unterminated quotes never panic: the remainder becomes the last cell.
/// - Single linear pass, no extra dependencies.
pub fn parse_csv(raw: &str) -> Vec<Vec<String>> {
    fn push_field(row: &mut Vec<String>, field: &mut String, quoted: bool) {
        let value = if quoted {
            std::mem::take(field)
        } else {
            let trimmed = field.trim().to_string();
            field.clear();
            trimmed
        };
        row.push(value);
    }

    fn end_record(
        rows: &mut Vec<Vec<String>>,
        row: &mut Vec<String>,
        field: &mut String,
        quoted: bool,
        record_has_quotes: bool,
    ) {
        push_field(row, field, quoted);
        let blank = !record_has_quotes && row.len() == 1 && row[0].is_empty();
        if blank {
            row.clear();
        } else {
            rows.push(std::mem::take(row));
        }
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = raw.chars().peekable();
    let mut in_quotes = false;
    // A quoted field just closed; the next delimiter/whitespace is consumed.
    let mut after_quote = false;
    // Current field opened with a quote (so it is not trimmed).
    let mut field_quoted = false;
    // Any character (incl. quotes/commas) seen in the current field.
    let mut field_started = false;
    // Any character (incl. commas/quotes) seen in the current record.
    let mut record_started = false;
    let mut record_has_quotes = false;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                    after_quote = true;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if after_quote {
            if ch == ',' {
                push_field(&mut row, &mut field, true);
                field_quoted = false;
                field_started = false;
                after_quote = false;
                continue;
            }
            if ch == '\r' || ch == '\n' {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                end_record(&mut rows, &mut row, &mut field, true, record_has_quotes);
                field_quoted = false;
                field_started = false;
                after_quote = false;
                record_started = false;
                record_has_quotes = false;
                continue;
            }
            if ch.is_whitespace() {
                // Spaces between a closing quote and the delimiter are ignored.
                continue;
            }
            // Stray text after a closing quote: keep it literally.
            after_quote = false;
            field.push(ch);
            continue;
        }
        match ch {
            ',' => {
                push_field(&mut row, &mut field, field_quoted);
                field_quoted = false;
                field_started = false;
                record_started = true;
            }
            '\r' | '\n' => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if record_started {
                    end_record(
                        &mut rows,
                        &mut row,
                        &mut field,
                        field_quoted,
                        record_has_quotes,
                    );
                } else {
                    field.clear();
                }
                field_quoted = false;
                field_started = false;
                record_started = false;
                record_has_quotes = false;
            }
            '"' if !field_started => {
                in_quotes = true;
                field_quoted = true;
                field_started = true;
                record_started = true;
                record_has_quotes = true;
            }
            _ => {
                field.push(ch);
                field_started = true;
                record_started = true;
            }
        }
    }

    // Flush the last record when the input did not end with a newline
    // (including an unterminated quote: the remainder is the last cell).
    if in_quotes || after_quote || record_started || field_started || !field.is_empty() {
        end_record(
            &mut rows,
            &mut row,
            &mut field,
            field_quoted || after_quote,
            record_has_quotes,
        );
    }
    rows
}

/// True when a cell must be wrapped in quotes on write: it contains a
/// delimiter (`comma`), a double quote, any line break, or leading/trailing
/// whitespace that an unquoted roundtrip would trim away.
fn csv_field_needs_quotes(field: &str) -> bool {
    field.starts_with(char::is_whitespace)
        || field.ends_with(char::is_whitespace)
        || field
            .bytes()
            .any(|byte| matches!(byte, b',' | b'"' | b'\r' | b'\n'))
}

/// Serialise a table to CSV. Fields are quoted only when needed (comma,
/// quote, CR/LF, or surrounding whitespace), internal quotes are doubled;
/// plain fields are emitted unchanged. Rows are joined with `\n`.
pub fn to_csv(table: &[Vec<String>]) -> String {
    let estimated: usize = table
        .iter()
        .map(|row| row.iter().map(String::len).sum::<usize>() + row.len() + 1)
        .sum();
    let mut out = String::with_capacity(estimated);
    for (row_index, row) in table.iter().enumerate() {
        if row_index > 0 {
            out.push('\n');
        }
        for (column_index, field) in row.iter().enumerate() {
            if column_index > 0 {
                out.push(',');
            }
            if csv_field_needs_quotes(field) {
                out.push('"');
                for ch in field.chars() {
                    if ch == '"' {
                        out.push('"');
                    }
                    out.push(ch);
                }
                out.push('"');
            } else {
                out.push_str(field);
            }
        }
    }
    out
}

/// One cell of an imported `data.rows` table as text: JSON strings stay as
/// they are, numbers/bools become their plain text, null/objects degrade to
/// empty/JSON text rather than panicking.
fn cell_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

/// Parsed + formula-evaluated inline-rows cache: same pattern as
/// [`CSV_CACHE`], keyed by block id plus a hash of the serialized `data.rows`
/// value. Every frame we hash the rows value (O(cells) bytes, no String
/// allocation thanks to the [`HashSink`] writer), and only re-parse the JSON
/// and evaluate `=…` formula cells with boa when the hash changes. A hit
/// returns a shared `Arc` table, so idle frames clone no table at all.
const INLINE_CACHE_CAP: usize = 8;

struct InlineTable {
    /// Parsed string rows, padded to a rectangle once at cache-fill time so
    /// the render path can borrow them read-only.
    rows: Vec<Vec<String>>,
    /// Computed display text for every formula cell (`(row, col)` with
    /// `row > 0`), including `None` for empty/invalid formulas. Evaluated once
    /// per rows hash instead of once per formula cell per frame.
    computed: HashMap<(usize, usize), Option<String>>,
}

impl InlineTable {
    fn from_rows(mut rows: Vec<Vec<String>>) -> Self {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
        for row in rows.iter_mut() {
            if row.len() < width {
                row.resize(width, String::new());
            }
        }
        let computed = compute_formulas(&rows);
        Self { rows, computed }
    }
}

/// Evaluate every formula cell (`row > 0`, leading `=`) against the parsed
/// table once, keyed by cell position for O(1) lookup while drawing.
fn compute_formulas(rows: &[Vec<String>]) -> HashMap<(usize, usize), Option<String>> {
    let mut computed = HashMap::new();
    for (row_index, row) in rows.iter().enumerate().skip(1) {
        for (column, raw) in row.iter().enumerate() {
            let trimmed = raw.trim_start();
            if let Some(rest) = trimmed.strip_prefix('=') {
                let expr = rest.trim();
                let value = if expr.is_empty() {
                    None
                } else {
                    js_engine::eval_formula(expr, rows, 0)
                };
                computed.insert((row_index, column), value);
            }
        }
    }
    computed
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct InlineKey {
    block_id: String,
    hash: u64,
}

struct InlineRowsEntry {
    block_id: String,
    hash: u64,
    table: Arc<InlineTable>,
    hits: u32,
    order: u64,
}

type InlineCache = HashMap<InlineKey, InlineRowsEntry>;

static INLINE_CACHE: OnceLock<Mutex<InlineCache>> = OnceLock::new();
static INLINE_CACHE_SEQ: AtomicU64 = AtomicU64::new(0);

fn inline_cache() -> &'static Mutex<InlineCache> {
    INLINE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `std::io::Write` adapter that feeds bytes straight into a `Hasher`, so
/// `serde_json::to_writer` hashes a JSON value without first building the
/// serialized String (which would allocate the whole table every frame).
struct HashSink(std::collections::hash_map::DefaultHasher);

impl std::io::Write for HashSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Hasher::write(&mut self.0, buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Content hash of a JSON rows value. `DefaultHasher` is deterministic within
/// the process, which is all an in-process cache needs.
fn rows_hash(rows: &Value) -> u64 {
    let mut sink = HashSink(std::collections::hash_map::DefaultHasher::new());
    // Serializing failures (e.g. non-string map keys) are practically
    // impossible for `data.rows`; whatever was written still feeds the hash.
    let _ = serde_json::to_writer(&mut sink, rows);
    sink.0.finish()
}

fn parse_inline_rows(rows: &[Value]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| {
            row.as_array()
                .map(|cells| cells.iter().map(cell_text).collect())
                .unwrap_or_default()
        })
        .collect()
}

/// `data.rows` from an XLSX/DOCX import as a string table, when present.
#[cfg(test)]
fn inline_rows(block: &Value) -> Option<Vec<Vec<String>>> {
    let rows = block.get("data")?.get("rows")?.as_array()?;
    Some(parse_inline_rows(rows))
}

/// `data.rows` for drawing, served from the cache while the block id and rows
/// hash are unchanged. Returns the shared table; callers only clone it when
/// they actually mutate it.
fn cached_inline_table(block: &Value) -> Option<Arc<InlineTable>> {
    let rows_value = block.get("data")?.get("rows")?;
    let rows = rows_value.as_array()?;
    let block_id = block.get("id").and_then(Value::as_str).unwrap_or("");
    let hash = rows_hash(rows_value);
    let key = InlineKey {
        block_id: block_id.to_string(),
        hash,
    };
    if let Ok(mut guard) = inline_cache().lock() {
        if let Some(entry) = guard.get_mut(&key) {
            if entry.hash == hash {
                entry.hits += 1;
                return Some(Arc::clone(&entry.table));
            }
        }
    }
    let table = Arc::new(InlineTable::from_rows(parse_inline_rows(rows)));
    insert_inline_table(block_id, hash, Arc::clone(&table));
    Some(table)
}

/// Test-facing owned snapshot of [`cached_inline_table`].
#[cfg(test)]
fn cached_inline_rows(block: &Value) -> Option<Vec<Vec<String>>> {
    cached_inline_table(block).map(|table| table.rows.clone())
}

/// Insert a freshly parsed table. Evicts the oldest entry (FIFO) at capacity
/// and drops stale hashes for the same block id.
fn insert_inline_table(block_id: &str, hash: u64, table: Arc<InlineTable>) {
    let key = InlineKey {
        block_id: block_id.to_string(),
        hash,
    };
    if let Ok(mut guard) = inline_cache().lock() {
        if !block_id.is_empty() {
            guard.retain(|existing, _| existing.block_id != block_id);
        }
        if guard.len() >= INLINE_CACHE_CAP && !guard.contains_key(&key) {
            if let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, entry)| entry.order)
                .map(|(key, _)| key.clone())
            {
                guard.remove(&oldest);
            }
        }
        let order = INLINE_CACHE_SEQ.fetch_add(1, Ordering::Relaxed);
        guard.insert(
            key,
            InlineRowsEntry {
                block_id: block_id.to_string(),
                hash,
                table,
                hits: 0,
                order,
            },
        );
    }
}

/// Rebuild the cache entry from a written-back table (cell edit / add row /
/// add column), including freshly evaluated formula cells.
fn store_inline_cache(block_id: &str, hash: u64, table: &[Vec<String>]) {
    let cached = Arc::new(InlineTable::from_rows(table.to_vec()));
    insert_inline_table(block_id, hash, cached);
}

/// True when the block reads its table from inline `data.rows`.
#[cfg(test)]
fn uses_inline_rows(block: &Value) -> bool {
    inline_rows(block).is_some_and(|rows| !rows.is_empty())
}

/// The missing-source notice is right only when there are neither inline
/// rows nor a matching attachment. Inline-row blocks render without one.
fn source_missing(has_inline_rows: bool, found: Option<usize>) -> bool {
    !has_inline_rows && found.is_none()
}

/// Write an edited table back to wherever the block reads it from: inline
/// `data.rows` for imports, or the CSV attachment for legacy blocks. Returns
/// whether anything was written.
fn save_table(
    block: &mut Value,
    attachments: &mut [Attachment],
    found: Option<usize>,
    inline: bool,
    table: &[Vec<String>],
) -> bool {
    if inline {
        let block_id = block
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(data) = block.get_mut("data").and_then(Value::as_object_mut) else {
            return false;
        };
        let rows_value = json!(table);
        let hash = rows_hash(&rows_value);
        data.insert("rows".to_string(), rows_value);
        // Refresh the parse cache so the next frame's hash matches and the
        // freshly edited table is served without re-parsing.
        store_inline_cache(&block_id, hash, table);
        return true;
    }
    let Some(index) = found else {
        return false;
    };
    let cid = attachments[index].cid.clone();
    attachments[index].content = to_csv(table);
    attachments[index].size_bytes = attachments[index].content.len();
    store_csv_cache(&cid, &attachments[index].content, table);
    true
}

pub fn draw_grid_block(
    ui: &mut Ui,
    block: &mut Value,
    attachments: &mut [Attachment],
    locale: Locale,
) -> bool {
    let source = block
        .get("data")
        .and_then(|data| data.get("source_cid"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let clean = source
        .trim_start_matches("cid:")
        .trim_matches(|ch| ch == '<' || ch == '>')
        .to_string();
    let found = attachments.iter().position(|attachment| {
        attachment.cid == clean
            || format!("cid:{}", attachment.cid) == source
            || attachment.name == clean
    });

    let inline_table = cached_inline_table(block).filter(|table| !table.rows.is_empty());
    let has_rows = inline_table.is_some();
    let sheet = block
        .get("data")
        .and_then(|data| data.get("sheet"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let truncated = block
        .get("data")
        .and_then(|data| data.get("truncated"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut changed = false;
    Frame::new()
        .fill(theme::sunken())
        .corner_radius(theme::RADIUS)
        .stroke(theme::hairline())
        .inner_margin(Margin {
            left: 12,
            right: 12,
            top: 10,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let base = found
                    .map(|index| attachments[index].name.clone())
                    .unwrap_or_else(|| t(locale, Key::BlockGrid).to_string());
                let name = if sheet.is_empty() {
                    base
                } else if found.is_some() {
                    format!("{base} · {sheet}")
                } else {
                    format!("* {sheet}")
                };
                let _ = hud(ui, &name, theme::faint());
                if truncated {
                    let _ = hud(ui, t(locale, Key::GridTruncated), theme::faint());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if has_rows || found.is_some() {
                        if text_button(ui, None, t(locale, Key::AddRow), false).clicked() {
                            block["data"]["__add_row"] = json!(true);
                        }
                        if text_button(ui, None, t(locale, Key::AddColumn), false).clicked() {
                            block["data"]["__add_col"] = json!(true);
                        }
                    }
                });
            });
            ui.add_space(8.0);

            if source_missing(has_rows, found) {
                let _ = hud(ui, t(locale, Key::DataGridMissing), theme::muted());
                return;
            }

            // Inline rows are borrowed from the shared cache; they are cloned
            // only when this frame actually mutates the table (edit/add row/
            // add column). Legacy CSV tables are owned parsed copies.
            let mut owned_table: Option<Vec<Vec<String>>> = if inline_table.is_some() {
                None
            } else {
                Some(cached_csv_table(
                    &attachments[found.expect("source_missing checked")],
                ))
            };
            if let Some(table) = owned_table.as_mut() {
                if table.is_empty() {
                    table.push(vec![t(locale, Key::RenameField).to_string()]);
                    table.push(vec![String::new()]);
                }
            }
            let add_row = block["data"]
                .get("__add_row")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let add_col = block["data"]
                .get("__add_col")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(data) = block.get_mut("data").and_then(Value::as_object_mut) {
                data.remove("__add_row");
                data.remove("__add_col");
            }
            if add_row || add_col {
                if owned_table.is_none() {
                    owned_table = inline_table
                        .as_ref()
                        .map(|cached| cached.rows.clone());
                }
            }
            if let Some(table) = owned_table.as_mut() {
                // Imported rows may be ragged: pad every row to the widest one
                // so add-row/add-column and save-back keep a rectangular table.
                // (Cached inline tables are already padded once on insert.)
                let width = table.iter().map(Vec::len).max().unwrap_or(0).max(1);
                for row in table.iter_mut() {
                    if row.len() < width {
                        row.resize(width, String::new());
                    }
                }
                if add_row {
                    table.push(vec![String::new(); width]);
                }
                if add_col {
                    for row in table.iter_mut() {
                        row.push(String::new());
                    }
                }
            }

            let rows: &[Vec<String>] = match &owned_table {
                Some(table) => table,
                None => &inline_table
                    .as_ref()
                    .expect("inline table when no owned copy")
                    .rows,
            };
            let columns = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
            // Computed outside the horizontal scroll area so `available_width`
            // is the page width, not the (possibly widened) content width.
            let available_width = ui.available_width();
            let cell_width = grid_cell_width(available_width, columns);
            let column_gap = grid_column_gap(columns);
            let mut table_changed = false;
            let mut pending_edits: Vec<(usize, usize, String)> = Vec::new();
            let block_id = block
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            // Formula cells come straight from the cached computed map when
            // the inline table is unmodified this frame. After add-row/
            // add-column (or for legacy CSV tables) evaluate against the
            // current rows; the render loop never mutates `rows` in place, so
            // it doubles as the immutable formula snapshot.
            let use_cached_formulas = owned_table.is_none();

            // Must match `grid_column_gap`: total width = cells + gaps.
            let total_width = grid_total_width(available_width, columns);
            // One row's cells, independent of row index source: virtualized
            // `show_rows` ranges pass real table indices, so edits/formulas
            // keep addressing `rows[row_index]` (and `pending_edits` rows are
            // absolute, never viewport-relative).
            let mut draw_row = |ui: &mut Ui, row_index: usize, row: &[String]| -> egui::Rect {
                note_rendered_row(row_index);
                let mut scratch = String::new();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = column_gap;
                    for column in 0..columns {
                        let raw = row.get(column).map(String::as_str).unwrap_or("");
                        let is_formula_cell =
                            row_index > 0 && raw.trim_start().starts_with('=');
                        let editing = editing_cell().is_some_and(|edit| {
                            edit.block_id == block_id
                                && edit.row == row_index
                                && edit.col == column
                        });

                        if is_formula_cell && !editing {
                            // Computed display; click to edit the raw formula.
                            let computed: Option<String> = if use_cached_formulas {
                                inline_table.as_ref().and_then(|cached| {
                                    cached.computed.get(&(row_index, column)).cloned().flatten()
                                })
                            } else {
                                let expr = raw.trim_start()[1..].trim();
                                if expr.is_empty() {
                                    None
                                } else {
                                    js_engine::eval_formula(expr, rows, 0)
                                }
                            };
                            let failed = computed.is_none();
                            let text = computed.unwrap_or_else(|| "#ERR".into());
                            let font = FontId::new(11.5, theme::mono());
                            let color = if failed {
                                theme::bad()
                            } else {
                                theme::accent_ink()
                            };
                            let response = ui.add_sized(
                                vec2(cell_width, 22.0),
                                Button::new(RichText::new(text).font(font).color(color))
                                    .fill(theme::wash())
                                    .corner_radius(theme::RADIUS),
                            );
                            note_rendered_cell_width(response.rect.width());
                            let response = if failed {
                                response.on_hover_text(t(locale, Key::FormulaHint))
                            } else {
                                response.on_hover_text(raw)
                            };
                            if response.clicked() {
                                set_editing(Some(EditCell {
                                    block_id: block_id.clone(),
                                    row: row_index,
                                    col: column,
                                    just_entered: true,
                                }));
                            }
                            continue;
                        }

                        scratch.clear();
                        scratch.push_str(raw);
                        let font = if row_index == 0 {
                            FontId::new(11.0, theme::mono_bold())
                        } else {
                            FontId::new(11.5, theme::mono())
                        };
                        let response = ui.add_sized(
                            vec2(cell_width, 22.0),
                            TextEdit::singleline(&mut scratch)
                                .font(font)
                                .text_color(if row_index == 0 {
                                    theme::muted()
                                } else {
                                    theme::ink()
                                })
                                .frame(Frame::NONE)
                                .margin(Margin::symmetric(4, 2))
                                .desired_width(cell_width),
                        );
                        note_rendered_cell_width(response.rect.width());
                        if editing {
                            let mut edit = editing_cell().expect("checked above");
                            if edit.just_entered {
                                response.request_focus();
                                edit.just_entered = false;
                                set_editing(Some(edit));
                            }
                            if response.lost_focus() {
                                set_editing(None);
                            }
                        }
                        if response.changed() {
                            pending_edits.push((row_index, column, scratch.clone()));
                            table_changed = true;
                        }
                    }
                })
                .response
                .rect
            };

            ScrollArea::horizontal()
                .id_salt((
                    "grid-scroll",
                    block.get("id").and_then(Value::as_str).unwrap_or(""),
                ))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if rows.len() > VIRTUAL_ROW_THRESHOLD {
                        // Virtualized path: a nested vertical `ScrollArea`
                        // capped at `VIRTUAL_TABLE_MAX_HEIGHT` calls `show_rows`
                        // with a fixed row pitch (22 px cell + 2 px gap), so
                        // egui builds only ~visible rows (+overscan) and adds
                        // blank space for the rest. Row 0 (header) is part of
                        // the range, keeping header rendering untouched.
                        ui.spacing_mut().item_spacing.y = VIRTUAL_ROW_GAP;
                        ScrollArea::vertical()
                            .id_salt((
                                "grid-vscroll",
                                block.get("id").and_then(Value::as_str).unwrap_or(""),
                            ))
                            .max_height(VIRTUAL_TABLE_MAX_HEIGHT)
                            .auto_shrink([false, false])
                            .show_rows(
                                ui,
                                VIRTUAL_ROW_CONTENT_HEIGHT,
                                rows.len(),
                                |ui, range| {
                                    for row_index in range {
                                        let row_rect =
                                            draw_row(ui, row_index, &rows[row_index]);
                                        ui.painter().hline(
                                            egui::Rangef::new(
                                                row_rect.left(),
                                                row_rect.left() + total_width,
                                            ),
                                            row_rect.bottom(),
                                            Stroke::new(
                                                1.0,
                                                theme::fade(theme::line(), 0.55),
                                            ),
                                        );
                                    }
                                },
                            );
                        // Wide virtualized tables still get horizontal scroll:
                        // the vertical scroll's outer rect is viewport-wide,
                        // so declare the full table width to the outer area.
                        ui.set_min_width(total_width);
                    } else {
                        for (row_index, row) in rows.iter().enumerate() {
                            draw_row(ui, row_index, row);
                            let line_y = ui.cursor().min.y;
                            let line_x = ui.cursor().min.x;
                            ui.painter().hline(
                                egui::Rangef::new(line_x, line_x + total_width),
                                line_y,
                                Stroke::new(1.0, theme::fade(theme::line(), 0.55)),
                            );
                            ui.add_space(2.0);
                        }
                    }
                });

            ui.add_space(8.0);
            let _ = hud(ui, t(locale, Key::FormulaHint), theme::faint());

            if table_changed || add_row || add_col {
                let mut table = match owned_table {
                    Some(table) => table,
                    None => inline_table
                        .as_ref()
                        .expect("inline table without owned copy")
                        .rows
                        .clone(),
                };
                for (row, column, value) in pending_edits {
                    if let Some(target) = table.get_mut(row) {
                        if target.len() <= column {
                            target.resize(column + 1, String::new());
                        }
                        target[column] = value;
                    }
                }
                changed = save_table(block, attachments, found, has_rows, &table);
            }
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid_block(data: Value) -> Value {
        json!({"id": "grid-1", "type": "data_grid_view", "data": data})
    }

    fn csv_attachment(name: &str, cid: &str, content: &str) -> Attachment {
        Attachment {
            name: name.to_string(),
            cid: cid.to_string(),
            mime_type: "text/csv".to_string(),
            content: content.to_string(),
            size_bytes: content.len(),
            raw_b64: None,
        }
    }

    /// One real egui pass over the block; returns `changed` from the draw.
    fn draw_headless(block: &mut Value, attachments: &mut [Attachment]) -> bool {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        let mut changed = false;
        let mut out = ctx.run_pass(raw, |ctx| {
            egui::Area::new(egui::Id::new("grid-test-harness"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ctx, |ui| {
                    changed = draw_grid_block(ui, block, attachments, Locale::En);
                });
        });
        out.textures_delta.clear();
        changed
    }

    #[test]
    fn test_csv_parse_and_serialize() {
        let raw = "a, b, c\n1, 2, 3";
        let table = parse_csv(raw);
        assert_eq!(table.len(), 2);
        assert_eq!(table[0], vec!["a", "b", "c"]);
        assert_eq!(table[1], vec!["1", "2", "3"]);
        let serialized = to_csv(&table);
        assert_eq!(serialized, "a,b,c\n1,2,3");
    }

    #[test]
    fn csv_quoted_field_with_comma() {
        let table = parse_csv("name,\"city, state\",age\nAnn,\"Paris, TX\",31");
        assert_eq!(
            table,
            vec![
                vec!["name".to_string(), "city, state".to_string(), "age".to_string()],
                vec!["Ann".to_string(), "Paris, TX".to_string(), "31".to_string()],
            ]
        );
    }

    #[test]
    fn csv_escaped_quotes_decode_to_literal_quote() {
        let table = parse_csv("\"say \"\"hi\"\"\",plain\n\"\"\"quoted\"\"\",x");
        assert_eq!(table[0], vec!["say \"hi\"".to_string(), "plain".to_string()]);
        assert_eq!(table[1], vec!["\"quoted\"".to_string(), "x".to_string()]);
        // A quote inside an unquoted field stays literal.
        assert_eq!(parse_csv("a\"b,c")[0], vec!["a\"b".to_string(), "c".to_string()]);
    }

    #[test]
    fn csv_newline_inside_quoted_cell() {
        let raw = "\"line1\nline2\",b\nc,d";
        let table = parse_csv(raw);
        assert_eq!(table.len(), 2);
        assert_eq!(table[0], vec!["line1\nline2".to_string(), "b".to_string()]);
        assert_eq!(table[1], vec!["c".to_string(), "d".to_string()]);

        // CRLF inside quotes is preserved verbatim and does not split rows.
        let table = parse_csv("\"a\r\nb\",c");
        assert_eq!(table, vec![vec!["a\r\nb".to_string(), "c".to_string()]]);
    }

    #[test]
    fn csv_handles_crlf_lf_and_cr_line_endings_and_trailing_newline() {
        for raw in [
            "a,b\r\n1,2\r\n",
            "a,b\n1,2\n",
            "a,b\r1,2\r",
            "a,b\r\n1,2",
            "a,b\n1,2",
            "a,b\r1,2",
        ] {
            let table = parse_csv(raw);
            assert_eq!(
                table,
                vec![
                    vec!["a".to_string(), "b".to_string()],
                    vec!["1".to_string(), "2".to_string()],
                ],
                "input {raw:?}"
            );
        }
        // Legacy blank-line skipping still applies; empty input stays empty.
        assert!(parse_csv("").is_empty());
        assert!(parse_csv("   \r\n\t\n").is_empty());
        assert_eq!(parse_csv("a,b\n\n   \n1,2"), parse_csv("a,b\n1,2"));
    }

    #[test]
    fn csv_empty_fields_and_ragged_rows() {
        assert_eq!(
            parse_csv("a,,c\n,,"),
            vec![
                vec!["a".to_string(), String::new(), "c".to_string()],
                vec![String::new(), String::new(), String::new()],
            ]
        );
        assert_eq!(
            parse_csv("a,\n,b"),
            vec![
                vec!["a".to_string(), String::new()],
                vec![String::new(), "b".to_string()],
            ]
        );
        // A quoted empty string is a real signal cell, kept as one empty cell.
        assert_eq!(parse_csv("\"\"\nx,y"), vec![vec![String::new()], vec!["x".to_string(), "y".to_string()]]);
    }

    #[test]
    fn csv_unterminated_quote_takes_remainder() {
        assert_eq!(
            parse_csv("a,\"unterminated, value"),
            vec![vec!["a".to_string(), "unterminated, value".to_string()]]
        );
        assert_eq!(
            parse_csv("\"only, field"),
            vec![vec!["only, field".to_string()]]
        );
        assert_eq!(
            parse_csv("\"a\"\"b"),
            vec![vec!["a\"b".to_string()]]
        );
    }

    #[test]
    fn csv_to_csv_quotes_only_when_needed() {
        let row = vec![
            "plain".to_string(),
            "with,comma".to_string(),
            "with \"quote\"".to_string(),
            "with\nnewline".to_string(),
            " leading".to_string(),
            "trailing ".to_string(),
            String::new(),
        ];
        assert_eq!(
            to_csv(&[row]),
            "plain,\"with,comma\",\"with \"\"quote\"\"\",\"with\nnewline\",\" leading\",\"trailing \","
        );
        // Plain fields and row joining are unchanged.
        let rows = vec![
            vec!["Item".to_string(), "Qty".to_string()],
            vec!["Bolt".to_string(), "12".to_string()],
        ];
        assert_eq!(to_csv(&rows), "Item,Qty\nBolt,12");
        assert_eq!(to_csv(&[]), "");
    }

    #[test]
    fn csv_roundtrip_with_tricky_cells() {
        let rows = vec![
            vec![
                "comma,cell".to_string(),
                "quote \"here\"".to_string(),
                "multi\nline".to_string(),
                "crlf\r\ncell".to_string(),
            ],
            vec![
                "  padded  ".to_string(),
                String::new(),
                "plain".to_string(),
                "\"full\"".to_string(),
            ],
            vec!["a,b".to_string(), "c\"d".to_string(), "e f".to_string(), "g".to_string()],
        ];
        let csv = to_csv(&rows);
        assert_eq!(parse_csv(&csv), rows);
        // And a second roundtrip is byte-identical (stable serialisation).
        assert_eq!(to_csv(&parse_csv(&csv)), csv);
    }

    #[test]
    fn formulas_resolve_over_csv_table() {
        let table = parse_csv("Price,Qty\n10,2\n30,4");
        assert_eq!(
            js_engine::eval_formula("SUM(A2:A3)", &table, 0),
            Some("40".into())
        );
        assert_eq!(
            js_engine::eval_formula("A2*B2 + A3*B3", &table, 0),
            Some("140".into())
        );
        assert_eq!(
            js_engine::eval_formula("COUNT(A2:A3)", &table, 0),
            Some("2".into())
        );
    }

    /// `data.rows` accepts strings and numbers; formulas still evaluate over
    /// the resulting string table.
    #[test]
    fn inline_rows_convert_and_resolve_formulas() {
        let block = grid_block(json!({
            "rows": [
                ["Price", "Qty"],
                ["10", 2],
                [30, 4.5],
                ["=SUM(A2:A3)", ""]
            ],
            "sheet": "Inventory"
        }));
        let table = inline_rows(&block).expect("rows parsed");
        assert_eq!(table[1], vec!["10", "2"]);
        assert_eq!(table[2], vec!["30", "4.5"]);
        assert_eq!(js_engine::eval_formula("SUM(A2:A3)", &table, 0), Some("40".into()));
        assert!(uses_inline_rows(&block));
    }

    #[test]
    fn inline_rows_render_headlessly_without_attachment() {
        let mut block = grid_block(json!({
            "rows": [["Name", "Qty"], ["Bolt", 12], ["Nut", 4.5]],
            "sheet": "Inventory",
            "sheet_index": 2,
            "truncated": true,
            "imported_from": "parts.xlsx",
            "source_cid": "cid:parts-xlsx-missing"
        }));
        let before = block.clone();
        let mut attachments: Vec<Attachment> = Vec::new();
        let changed = draw_headless(&mut block, &mut attachments);
        assert!(!changed);
        assert_eq!(block, before, "a plain render must not mutate the block");
        assert!(uses_inline_rows(&block));
        assert!(!source_missing(true, None), "inline rows suppress DataGridMissing");
        assert!(source_missing(false, None));
    }

    /// Inline rows win over an attachment even when `source_cid` resolves;
    /// the attachment content is left alone and the block still renders.
    #[test]
    fn inline_rows_render_even_with_attachment_present() {
        let mut block = grid_block(json!({
            "rows": [["h1", "h2"], ["a", "b"]],
            "sheet": "Sheet1",
            "source_cid": "cid:book-xlsx"
        }));
        let mut attachments = vec![csv_attachment("book.xlsx", "book-xlsx", "unused,binary\ndata,here")];
        let changed = draw_headless(&mut block, &mut attachments);
        assert!(!changed);
        assert_eq!(attachments[0].content, "unused,binary\ndata,here");
        assert_eq!(block["data"]["rows"][1][0], json!("a"));
    }

    #[test]
    fn save_table_inline_writes_rows_and_keeps_metadata() {
        let mut block = grid_block(json!({
            "rows": [["A", "B"], ["1", "2"]],
            "sheet": "S",
            "truncated": true,
            "imported_from": "f.xlsx",
            "source_cid": "cid:gone"
        }));
        let mut attachments: Vec<Attachment> = Vec::new();
        let table = vec![
            vec!["A".to_string(), "B".to_string()],
            vec!["1".to_string(), "3".to_string()],
        ];
        assert!(save_table(&mut block, &mut attachments, None, true, &table));
        assert_eq!(block["data"]["rows"], json!(table));
        assert_eq!(block["data"]["sheet"], json!("S"));
        assert_eq!(block["data"]["truncated"], json!(true));
        assert_eq!(block["data"]["imported_from"], json!("f.xlsx"));
        assert_eq!(block["data"]["source_cid"], json!("cid:gone"));
    }

    #[test]
    fn save_table_legacy_writes_csv_attachment_and_cache() {
        let mut block = grid_block(json!({"source_cid": "cid:sheet-1"}));
        let mut attachments = vec![csv_attachment("t.csv", "sheet-1", "A,B\n1,2")];
        let table = vec![
            vec!["A".to_string(), "B".to_string()],
            vec!["1".to_string(), "9".to_string()],
        ];
        assert!(save_table(&mut block, &mut attachments, Some(0), false, &table));
        assert_eq!(attachments[0].content, "A,B\n1,9");
        assert_eq!(attachments[0].size_bytes, "A,B\n1,9".len());
        assert!(block["data"].get("rows").is_none(), "legacy never grows inline rows");
        // The cache now serves the freshly saved table for this attachment.
        assert_eq!(cached_csv_table(&attachments[0]), table);
    }

    #[test]
    fn legacy_csv_grid_renders_headlessly() {
        let mut block = grid_block(json!({"source_cid": "cid:csv-legacy"}));
        let mut attachments = vec![csv_attachment("in.csv", "csv-legacy", "Name,Qty\nBolt,12")];
        let before = block.clone();
        let changed = draw_headless(&mut block, &mut attachments);
        assert!(!changed);
        assert_eq!(block, before);
        assert_eq!(attachments[0].content, "Name,Qty\nBolt,12");
        assert!(!source_missing(false, Some(0)));
    }

    /// Same length, different content: the hash (not length) invalidates the
    /// parse cache, and an explicit store refreshes it.
    #[test]
    fn csv_parse_cache_reuses_and_refreshes() {
        let base = csv_attachment("cache.csv", "cid:grid-cache-test", "A,B\n1,2");
        assert_eq!(cached_csv_table(&base), parse_csv("A,B\n1,2"));
        let mut updated = base.clone();
        updated.content = "A,B\n1,3".to_string(); // same length as base
        assert_eq!(cached_csv_table(&updated), parse_csv("A,B\n1,3"));
        store_csv_cache(&base.cid, "A,B\n9,9", &parse_csv("A,B\n9,9"));
        assert_eq!(cached_csv_table(&base), parse_csv("A,B\n1,2"));
    }

    /// Hit counter for the inline-rows cache entry owned by `block_id`; a new
    /// entry (first parse or hash change) starts back at zero.
    fn inline_cache_hits(block_id: &str) -> u32 {
        inline_cache()
            .lock()
            .ok()
            .and_then(|guard| {
                guard
                    .values()
                    .find(|entry| entry.block_id == block_id)
                    .map(|entry| entry.hits)
            })
            .unwrap_or(0)
    }

    /// Identical rows reuse the cached string table; editing a cell changes
    /// the rows hash and forces a re-parse.
    #[test]
    fn inline_rows_cache_reuses_and_invalidates_on_edit() {
        let mut block = grid_block(json!({
            "rows": [["A", "B"], ["1", "2"]],
            "sheet": "S"
        }));
        block["id"] = json!("grid-inline-cache-unit");

        let first = cached_inline_rows(&block).expect("rows parsed");
        assert_eq!(first[1], vec!["1", "2"]);
        assert_eq!(inline_cache_hits("grid-inline-cache-unit"), 0, "first parse is a miss");

        let second = cached_inline_rows(&block).expect("rows served from cache");
        assert_eq!(second, first);
        assert_eq!(inline_cache_hits("grid-inline-cache-unit"), 1, "identical rows must hit the cache");

        block["data"]["rows"][1][1] = json!("3");
        let edited = cached_inline_rows(&block).expect("rows re-parsed");
        assert_eq!(edited[1], vec!["1", "3"]);
        assert_eq!(
            inline_cache_hits("grid-inline-cache-unit"),
            0,
            "changed rows must miss (fresh entry)"
        );
    }

    /// Two consecutive draws of the same untouched inline-rows block: the
    /// first parses, the second hits the cache; editing `data.rows` invalidates.
    #[test]
    fn consecutive_frames_reuse_inline_rows_cache() {
        let mut block = grid_block(json!({
            "rows": [["H1", "H2"], ["a", "b"], ["c", "d"]]
        }));
        block["id"] = json!("grid-frame-cache-test");
        let mut attachments: Vec<Attachment> = Vec::new();
        let before = block.clone();

        assert!(!draw_headless(&mut block, &mut attachments));
        assert_eq!(inline_cache_hits("grid-frame-cache-test"), 0, "frame 1 parses");
        assert!(!draw_headless(&mut block, &mut attachments));
        assert_eq!(inline_cache_hits("grid-frame-cache-test"), 1, "frame 2 reuses cache");
        assert_eq!(block, before, "idle frames never mutate the block");

        // A cell edit lands in `data.rows`; the changed hash must not hit.
        block["data"]["rows"][1][0] = json!("z");
        assert!(!draw_headless(&mut block, &mut attachments));
        assert_eq!(inline_cache_hits("grid-frame-cache-test"), 0, "edited rows re-parse");
    }

    /// Formula grids take the snapshot path; plain grids skip it. Both render
    /// headlessly without mutating the block.
    #[test]
    fn formula_grid_renders_headlessly() {
        let mut block = grid_block(json!({
            "rows": [["Price", "Qty"], ["10", 2], ["30", 4], ["=SUM(A2:A3)", ""]]
        }));
        let before = block.clone();
        let mut attachments: Vec<Attachment> = Vec::new();
        assert!(!draw_headless(&mut block, &mut attachments));
        assert_eq!(block, before);
    }

    /// Cache hit shares the same `Arc` table (parsed rows + computed formula
    /// map), so neither JSON parsing nor boa re-runs between frames.
    #[test]
    fn inline_formula_cache_hit_shares_table_and_skips_evaluation() {
        let mut block = grid_block(json!({
            "rows": [
                ["Price", "Qty"],
                ["10", 2],
                [30, 4],
                ["=SUM(A2:A3)", ""]
            ],
            "sheet": "Inventory"
        }));
        let id = "grid-inline-formula-cache-hit";
        block["id"] = json!(id);

        let first = cached_inline_table(&block).expect("inline table parsed");
        assert_eq!(first.rows[1], vec!["10", "2"]);
        assert_eq!(
            first.computed.get(&(3, 0)),
            Some(&Some("40".to_string())),
            "formula evaluated while filling the cache"
        );
        assert_eq!(inline_cache_hits(id), 0, "first call fills the cache");

        let second = cached_inline_table(&block).expect("inline table from cache");
        assert!(
            Arc::ptr_eq(&first, &second),
            "cache hit shares table and computed map"
        );
        assert_eq!(
            inline_cache_hits(id),
            1,
            "second call hits without JSON parse/boa"
        );

        let mut attachments: Vec<Attachment> = Vec::new();
        let before = block.clone();
        assert!(!draw_headless(&mut block, &mut attachments));
        assert_eq!(block, before);
        assert_eq!(inline_cache_hits(id), 2, "draw frame reuses cached formulas");
        let after_draw = cached_inline_table(&block).expect("still cached after draw");
        assert!(Arc::ptr_eq(&first, &after_draw));
    }

    /// Editing a referenced cell changes the rows hash: new table, fresh
    /// formula evaluation, old `Arc` untouched.
    #[test]
    fn inline_formula_cache_invalidates_and_recomputes_after_cell_edit() {
        let mut block = grid_block(json!({
            "rows": [
                ["Price", "Qty"],
                ["10", 2],
                [30, 4],
                ["=SUM(A2:A3)", ""]
            ]
        }));
        let id = "grid-inline-formula-cache-edit";
        block["id"] = json!(id);

        let first = cached_inline_table(&block).expect("initial table");
        assert_eq!(
            first.computed.get(&(3, 0)),
            Some(&Some("40".to_string()))
        );

        block["data"]["rows"][1][0] = json!(30);
        let edited = cached_inline_table(&block).expect("recomputed table");
        assert!(
            !Arc::ptr_eq(&first, &edited),
            "rows hash changed -> new shared table"
        );
        assert_eq!(
            inline_cache_hits(id),
            0,
            "edited rows miss and rebuild the entry"
        );
        assert_eq!(
            edited.rows[1][0], "30",
            "edited cell is visible in the new table"
        );
        assert_eq!(
            edited.computed.get(&(3, 0)),
            Some(&Some("60".to_string())),
            "formula re-evaluated against the edited cell"
        );
        assert_eq!(
            first.computed.get(&(3, 0)),
            Some(&Some("40".to_string())),
            "old cached Arc keeps its old computed value"
        );
    }

    fn reset_rendered_rows() {
        RENDERED_ROWS.with(|cell| cell.set(0));
        RENDERED_MIN_ROW.with(|cell| cell.set(usize::MAX));
        RENDERED_MAX_ROW.with(|cell| cell.set(0));
    }

    fn rendered_rows() -> (usize, usize, usize) {
        (
            RENDERED_ROWS.with(|cell| cell.get()),
            RENDERED_MIN_ROW.with(|cell| cell.get()),
            RENDERED_MAX_ROW.with(|cell| cell.get()),
        )
    }

    /// A 5000-row table is virtualized: `show_rows` builds only the visible
    /// slice (bounded by the 420 px cap + overscan), with absolute row indices,
    /// while formulas still resolve across the whole cached table.
    #[test]
    fn large_table_renders_only_visible_rows() {
        let mut rows = Vec::with_capacity(5000);
        let mut header = vec![String::new(); 8];
        for (column, cell) in header.iter_mut().enumerate() {
            *cell = format!("H{column}");
        }
        rows.push(header);
        for index in 1..5000 {
            let mut row = vec![String::new(); 8];
            row[0] = (index % 97).to_string();
            row[1] = format!("r{index}");
            rows.push(row);
        }
        // Formulas at the top and the very bottom evaluate for the full table.
        rows[1][7] = "=A2*2".to_string();
        rows[4999][7] = "=SUM(A2:A3)".to_string();
        let mut block = grid_block(json!({
            "rows": rows,
            "sheet": "Big"
        }));
        block["id"] = json!("grid-large-virtualized");
        let before = block.clone();
        let mut attachments: Vec<Attachment> = Vec::new();

        reset_rendered_rows();
        let changed = draw_headless(&mut block, &mut attachments);
        let (count, min_row, max_row) = rendered_rows();
        assert!(!changed);
        assert_eq!(block, before, "plain large render must not mutate the block");
        assert!(count > 0, "visible rows are still drawn");
        assert!(
            count <= 200,
            "but only the virtualized slice, not all 5000 rows (got {count})"
        );
        assert_eq!(min_row, 0, "row indices are absolute (header is row 0)");
        assert!(
            max_row < 200,
            "first viewport starts at the top with absolute indices (max {max_row})"
        );

        let cached = cached_inline_table(&block).expect("large inline table cached");
        assert_eq!(
            cached.computed.get(&(1, 7)),
            Some(&Some("2".to_string())),
            "formula near the top resolves over the large table"
        );
        assert_eq!(
            cached.computed.get(&(4999, 7)),
            Some(&Some("3".to_string())),
            "formula in the last row resolves even though it is not drawn"
        );
    }

    /// Adaptive width: 5- and 12-column tables fit 600/804/960 px pages,
    /// 20 columns fit a 960 px page with the 40 px floor, and 30 columns keep
    /// their 40 px minimum and stay horizontally scrollable.
    #[test]
    fn grid_cell_width_adapts_to_page_width() {
        for &available in &[600.0_f32, 804.0, 960.0] {
            // A single column stretches to the full content width (no gap).
            let single = grid_cell_width(available, 1);
            assert!(
                (single - (available - 24.0)).abs() < 0.01,
                "1 col at {available}: got {single}"
            );
            assert!((grid_total_width(available, 1) - (available - 24.0)).abs() < 0.01);
            // Wider tables get narrower cells.
            assert!(single > grid_cell_width(available, 5));
            assert!(grid_cell_width(available, 5) > grid_cell_width(available, 12));

            for &(columns, fits) in &[
                (1usize, true),
                (5, true),
                (12, true),
                (20, available >= 960.0),
                (30, false),
            ] {
                let width = grid_cell_width(available, columns);
                let total = grid_total_width(available, columns);
                assert!(
                    width >= GRID_MIN_CELL_WIDTH,
                    "{columns} cols at {available}: width {width} below floor"
                );
                if fits {
                    assert!(
                        total <= available + 0.01,
                        "{columns} cols at {available}: total {total} must fit"
                    );
                } else {
                    assert!(
                        total > available,
                        "{columns} cols at {available}: total {total} should scroll"
                    );
                }
            }

            // 30 columns hit the 40 px floor: 40*30 + 4*29 = 1316 px.
            assert_eq!(grid_cell_width(available, 30), GRID_MIN_CELL_WIDTH);
            let total30 = grid_total_width(available, 30);
            assert!((total30 - (40.0 * 30.0 + 4.0 * 29.0)).abs() < 0.01);
            assert!(total30 > available, "30 columns remain horizontally scrollable");
        }

        // 20 columns on a 960 px page: (936 - 76) / 20 = 43 px, fits.
        assert!((grid_cell_width(960.0, 20) - 43.0).abs() < 0.01);
        assert!((grid_total_width(960.0, 20) - 936.0).abs() < 0.01);
        // 12 columns use the tight 4 px gap, 5 columns the roomy 6 px gap.
        assert_eq!(grid_column_gap(5), 6.0);
        assert_eq!(grid_column_gap(9), 6.0);
        assert_eq!(grid_column_gap(10), 4.0);
        assert_eq!(grid_column_gap(12), 4.0);
        // Zero/one column never divides by zero and behaves as one column.
        assert_eq!(grid_cell_width(600.0, 0), grid_cell_width(600.0, 1));
        // Degenerate width still clamps to the floor.
        assert_eq!(grid_cell_width(0.0, 5), GRID_MIN_CELL_WIDTH);
    }

    /// Header, body and formula cells all render at the same adaptive width
    /// (the draw path uses one `cell_width`/gap pair for every row).
    #[test]
    fn grid_header_and_body_cells_share_adaptive_width() {
        let header: Vec<String> = (0..12).map(|i| format!("H{i}")).collect();
        let body: Vec<String> = (0..12).map(|i| format!("v{i}")).collect();
        let mut formula = vec![String::new(); 12];
        formula[0] = "=1+2".to_string();
        let mut block = grid_block(json!({
            "rows": [header, body.clone(), body, formula],
            "sheet": "Wide"
        }));
        block["id"] = json!("grid-adaptive-width-headless");
        let mut attachments: Vec<Attachment> = Vec::new();

        reset_rendered_cell_widths();
        assert!(!draw_headless(&mut block, &mut attachments));
        let widths = rendered_cell_widths();
        assert_eq!(widths.len(), 4 * 12, "all header/body/formula cells drawn");
        assert!(widths.iter().all(|width| *width > 0.0));
        let first = widths[0];
        for width in &widths {
            assert!(
                (width - first).abs() < 0.01,
                "header/body cell widths must match: {first} vs {width}"
            );
        }
        assert!(
            first >= GRID_MIN_CELL_WIDTH,
            "adaptive width respects the 40 px floor (got {first})"
        );
    }

    fn reset_rendered_cell_widths() {
        RENDERED_CELL_WIDTHS.with(|cell| cell.borrow_mut().clear());
    }

    fn rendered_cell_widths() -> Vec<f32> {
        RENDERED_CELL_WIDTHS.with(|cell| cell.borrow().clone())
    }

    /// Below the virtualization threshold every row is drawn exactly as before.
    #[test]
    fn small_table_renders_all_rows() {
        let mut rows = vec![vec!["H1".to_string(), "H2".to_string()]];
        for index in 0..11 {
            rows.push(vec![format!("a{index}"), format!("b{index}")]);
        }
        let mut block = grid_block(json!({ "rows": rows }));
        block["id"] = json!("grid-small-virtualized");
        let mut attachments: Vec<Attachment> = Vec::new();

        reset_rendered_rows();
        assert!(!draw_headless(&mut block, &mut attachments));
        let (count, min_row, max_row) = rendered_rows();
        assert_eq!(count, 12, "all compact-table rows are rendered");
        assert_eq!(min_row, 0);
        assert_eq!(max_row, 11);
    }
}
