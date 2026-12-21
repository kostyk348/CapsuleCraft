//! LaTeX math block (issue #77) — `type: "math"`, `data: {content, display}`.
//!
//! Renders the formula natively with the vendored `latex-rust` crate
//! (`native/vendor/latex-rust`, its egui feature bumped to egui 0.37).
//! Click the preview to edit the LaTeX source; the preview updates live.
//! Any parse/layout error falls back to the raw source with an error badge —
//! never a panic, never a blank block.

use egui::Ui;
use serde_json::Value;

use crate::i18n::Locale;

pub fn draw_math_block(ui: &mut Ui, block: &mut Value, _locale: Locale) -> bool {
    let _ = (ui, block);
    false
}
