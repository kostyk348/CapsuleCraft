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
use std::sync::{Mutex, OnceLock};

use egui::{
    vec2, Align, Button, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit, Ui,
};
use serde_json::{json, Value};

use crate::i18n::{t, Key, Locale};
use crate::mime::Attachment;
use crate::theme;
use crate::{hud, js_engine, text_button};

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

/// Split CSV into rows. Deliberately simple: no quoted fields, no embedded
/// commas — the same limitation the web grid has.
pub fn parse_csv(raw: &str) -> Vec<Vec<String>> {
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.split(',')
                .map(|cell| cell.trim().to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn to_csv(table: &[Vec<String>]) -> String {
    table
        .iter()
        .map(|row| row.join(","))
        .collect::<Vec<_>>()
        .join("\n")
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

/// Parsed-inline-rows cache: same pattern as [`CSV_CACHE`], keyed by block id
/// and a hash of the serialized `data.rows` value. Every frame we hash the
/// rows value (O(cells) bytes, no String allocation thanks to the [`HashSink`]
/// writer), and only re-parse the JSON into the string table when the hash
/// changes. The cached table is still cloned once per frame for in-place cell
/// editing; the snapshot clone is skipped unless the table has formulas.
const INLINE_CACHE_CAP: usize = 8;

struct InlineRowsEntry {
    hash: u64,
    rows: Vec<Vec<String>>,
    hits: u32,
}

type InlineCache = HashMap<String, InlineRowsEntry>;

static INLINE_CACHE: OnceLock<Mutex<InlineCache>> = OnceLock::new();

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
/// hash are unchanged. Returns an owned table because cells are edited in
/// place; only the JSON → string table parse is skipped on a hit.
fn cached_inline_rows(block: &Value) -> Option<Vec<Vec<String>>> {
    let rows_value = block.get("data")?.get("rows")?;
    let rows = rows_value.as_array()?;
    let block_id = block.get("id").and_then(Value::as_str).unwrap_or("");
    let hash = rows_hash(rows_value);
    if let Ok(mut guard) = inline_cache().lock() {
        if let Some(entry) = guard.get_mut(block_id) {
            if entry.hash == hash {
                entry.hits += 1;
                return Some(entry.rows.clone());
            }
        }
    }
    let table = parse_inline_rows(rows);
    store_inline_cache(block_id, hash, &table);
    Some(table)
}

/// Insert or refresh the cache entry. At capacity, drop one existing entry
/// (arbitrary key — HashMap order) instead of clearing the whole map.
fn store_inline_cache(block_id: &str, hash: u64, table: &[Vec<String>]) {
    if let Ok(mut guard) = inline_cache().lock() {
        if guard.len() >= INLINE_CACHE_CAP && !guard.contains_key(block_id) {
            if let Some(oldest) = guard.keys().next().cloned() {
                guard.remove(&oldest);
            }
        }
        guard.insert(
            block_id.to_string(),
            InlineRowsEntry {
                hash,
                rows: table.to_vec(),
                hits: 0,
            },
        );
    }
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

    let inline = cached_inline_rows(block).filter(|rows| !rows.is_empty());
    let has_rows = inline.is_some();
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

            let mut table = match inline {
                Some(rows) => rows,
                None => cached_csv_table(&attachments[found.expect("source_missing checked")]),
            };
            if table.is_empty() {
                table.push(vec![t(locale, Key::RenameField).to_string()]);
                table.push(vec![String::new()]);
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
            // Imported rows may be ragged: pad every row to the widest one so
            // add-row/add-column and save-back keep a rectangular table.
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

            let columns = table.iter().map(Vec::len).max().unwrap_or(0).max(1);
            let cell_width = ((ui.available_width() - 24.0) / columns as f32 - 8.0).max(70.0);
            let mut table_changed = false;
            let block_id = block
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            // Immutable copy for formula resolution: a formula may reference
            // cells edited in this very frame; they resolve next frame. Only
            // clone when a formula cell exists (row 0 is the header and is
            // never evaluated) — plain tables skip this copy entirely.
            let has_formulas = table.iter().skip(1).any(|row| {
                row.iter().any(|cell| cell.trim_start().starts_with('='))
            });
            let snapshot = has_formulas.then(|| table.clone());

            ScrollArea::horizontal()
                .id_salt((
                    "grid-scroll",
                    block.get("id").and_then(Value::as_str).unwrap_or(""),
                ))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (row_index, row) in table.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for column in 0..columns {
                                if row.len() <= column {
                                    row.push(String::new());
                                }
                                let raw = row[column].clone();
                                let is_formula_cell =
                                    row_index > 0 && raw.trim_start().starts_with('=');
                                let editing = editing_cell().is_some_and(|edit| {
                                    edit.block_id == block_id
                                        && edit.row == row_index
                                        && edit.col == column
                                });

                                if is_formula_cell && !editing {
                                    // Computed display; click to edit the raw formula.
                                    let expr = raw.trim_start()[1..].trim().to_string();
                                    let computed = if expr.is_empty() {
                                        None
                                    } else {
                                        let snapshot = snapshot
                                            .as_deref()
                                            .expect("formula scan saw a formula cell");
                                        js_engine::eval_formula(&expr, snapshot, 0)
                                    };
                                    let text = computed.clone().unwrap_or_else(|| "#ERR".into());
                                    let failed = computed.is_none();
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
                                    let response = if failed {
                                        response.on_hover_text(t(locale, Key::FormulaHint))
                                    } else {
                                        response.on_hover_text(&raw)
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

                                let mut cell = raw;
                                let font = if row_index == 0 {
                                    FontId::new(11.0, theme::mono_bold())
                                } else {
                                    FontId::new(11.5, theme::mono())
                                };
                                let response = ui.add_sized(
                                    vec2(cell_width, 22.0),
                                    TextEdit::singleline(&mut cell)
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
                                    row[column] = cell;
                                    table_changed = true;
                                }
                            }
                        });
                        let line_y = ui.cursor().min.y;
                        let line_x = ui.cursor().min.x;
                        ui.painter().hline(
                            egui::Rangef::new(line_x, line_x + cell_width * columns as f32),
                            line_y,
                            Stroke::new(1.0, theme::fade(theme::line(), 0.55)),
                        );
                        ui.add_space(2.0);
                    }
                });

            ui.add_space(8.0);
            let _ = hud(ui, t(locale, Key::FormulaHint), theme::faint());

            if table_changed || add_row || add_col {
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
            .and_then(|guard| guard.get(block_id).map(|entry| entry.hits))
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
}
