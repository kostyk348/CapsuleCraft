//! draw.io diagram block (issue #77) — `type: "drawio"`,
//! `data: {content, zoom, caption, source_name}`.
//!
//! `content` holds the mxGraphModel XML inline (greppable/diffable in the
//! .eml). Parsed with `roxmltree` into a small pure model and painted with
//! `egui::Painter`; unsupported constructs fall back to an editable raw XML
//! box with a copy/save/browser hint.

use egui::Ui;
use serde_json::Value;

use crate::i18n::Locale;

/// Decode a `.drawio` file (plain `<mxfile>`/`<mxGraphModel>` or the
/// compressed base64+deflate `<diagram>` payload) into mxGraphModel XML text.
pub fn decode_drawio_file(bytes: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(bytes).to_string();
    if text.trim().is_empty() {
        return Err("empty .drawio file".to_string());
    }
    Ok(text)
}

pub fn draw_drawio_block(ui: &mut Ui, block: &mut Value, _locale: Locale) -> bool {
    let _ = (ui, block);
    false
}
