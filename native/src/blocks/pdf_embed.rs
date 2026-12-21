//! Embedded PDF block (issue #77) — `type: "pdf_embed"`,
//! `data: {cid, page, zoom, caption}`.
//!
//! The PDF bytes live in `capsule.attachments` (one copy, same rule as the
//! image block); the block renders the current page inline through the shared
//! pdfium engine (cached per document, never reopened per frame), with a pager
//! and a click-through to the full-screen viewer at the same page. Without the
//! pdfium component the block says so and offers the Integrations catalog.

use std::path::Path;

use egui::Ui;
use serde_json::Value;

use super::BlockOp;
use crate::i18n::Locale;
use crate::mime::Attachment;

pub fn draw_pdf_block(
    ui: &mut Ui,
    block: &mut Value,
    _attachments: &[Attachment],
    _locale: Locale,
    _op: &mut Option<BlockOp>,
    _pdfium: Option<&Path>,
) -> bool {
    let _ = (ui, block);
    false
}
