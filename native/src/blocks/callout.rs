//! Callout / quote block: clean reading preview + in-place editing.
//!
//! One click anywhere on the note switches it into edit mode (title, body,
//! tone dots) — no double click, no "convert from another format only".
//! Clicking outside returns to the clean preview. `data.icon == "quote"`
//! renders the same block as a book-style blockquote (italic, no title).

use egui::{
    vec2, Color32, CursorIcon, FontFamily, FontId, Frame, Margin, Rect, RichText, Sense, Stroke,
    TextEdit, Ui,
};
use serde_json::{json, Value};

use crate::i18n::{t, Key, Locale};
use crate::links;
use crate::mime::new_block_id;
use crate::theme;

const TONES: [(&str, Color32); 5] = [
    ("blue", Color32::from_rgb(125, 165, 255)),
    ("emerald", Color32::from_rgb(52, 211, 153)),
    ("amber", Color32::from_rgb(251, 191, 36)),
    ("purple", Color32::from_rgb(167, 139, 250)),
    ("rose", Color32::from_rgb(251, 113, 133)),
];

fn tone_color(tone: &str) -> Color32 {
    TONES
        .iter()
        .find(|(name, _)| *name == tone)
        .map(|(_, color)| *color)
        .unwrap_or_else(theme::accent)
}

fn block_id(block: &Value) -> String {
    block
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("blk")
        .to_string()
}

/// Toggle editing state in egui temp memory for this block.
fn set_editing(ui: &Ui, editing_id: egui::Id, editing: bool) {
    ui.data_mut(|d| d.insert_temp(editing_id, editing));
}

/// Draw the read-only callout body with book-like mini-markup:
/// `# `, `## `, `### ` headings, `1. ` numbered lines, `- `/`* ` bullets and
/// plain lines — markdown-lite through `links::layout_clean` (no raw tags).
fn draw_preview_body(
    ui: &mut Ui,
    content: &str,
    wrap_width: f32,
    tone_color: Color32,
    size: f32,
    italic: bool,
) {
    let layouter = |ui: &Ui, text: &str, width: f32, size: f32| -> std::sync::Arc<egui::Galley> {
        if italic {
            let mut job = links::layout_clean_job(text, size, width);
            for section in &mut job.sections {
                section.format.italics = true;
            }
            ui.painter().layout_job(job)
        } else {
            links::layout_clean(ui, text, size, width)
        }
    };

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            ui.add_space(4.0);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            ui.add_space(5.0);
            ui.label(
                RichText::new(rest)
                    .font(FontId::new(size + 0.5, theme::semibold()))
                    .color(theme::ink()),
            );
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            ui.add_space(7.0);
            ui.label(
                RichText::new(rest)
                    .font(FontId::new(size + 2.0, theme::semibold()))
                    .color(theme::ink()),
            );
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            ui.add_space(9.0);
            ui.label(
                RichText::new(rest)
                    .font(FontId::new(size + 4.0, theme::semibold()))
                    .color(theme::ink()),
            );
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "))
        {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("•")
                        .font(FontId::new(size, theme::semibold()))
                        .color(tone_color),
                );
                let galley = layouter(ui, rest.trim(), wrap_width - 20.0, size);
                ui.label(galley);
            });
        } else if let Some((num, rest)) = split_numbered(trimmed) {
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format!("{num}."))
                        .font(FontId::new(size - 1.5, theme::mono()))
                        .color(tone_color),
                );
                let galley = layouter(ui, rest, wrap_width - 24.0, size);
                ui.label(galley);
            });
        } else {
            let galley = layouter(ui, trimmed, wrap_width, size);
            ui.label(galley);
        }
    }
}

fn split_numbered(line: &str) -> Option<(String, &str)> {
    let (head, rest) = line.split_once(". ")?;
    if !head.is_empty() && head.len() <= 3 && head.chars().all(|c| c.is_ascii_digit()) {
        Some((head.to_string(), rest))
    } else {
        None
    }
}

/// Handle Ctrl+B/I/U/E/K / Ctrl+Shift+X/H inside the callout body before the
/// TextEdit runs, so the selection survives the wrap.
fn callout_inline_shortcuts(ui: &Ui, text: &mut String, editor_id: egui::Id) -> bool {
    let ctx = ui.ctx().clone();
    if !ui.memory(|m| m.has_focus(editor_id)) {
        return false;
    }
    let Some((cmin, cmax)) = cursor_chars(&ctx, editor_id) else {
        return false;
    };
    if cmin == cmax {
        return false;
    }
    let (bs, be) = crate::rich_text::char_range_to_byte_range(text, cmin, cmax);
    let shift_cmd = egui::Modifiers {
        command: true,
        shift: true,
        ..Default::default()
    };
    let shortcuts: [(egui::Modifiers, egui::Key, &'static str, &'static str); 7] = [
        (egui::Modifiers::COMMAND, egui::Key::B, "**", "**"),
        (egui::Modifiers::COMMAND, egui::Key::I, "_", "_"),
        (egui::Modifiers::COMMAND, egui::Key::U, "++", "++"),
        (shift_cmd, egui::Key::X, "~~", "~~"),
        (shift_cmd, egui::Key::H, "==", "=="),
        (egui::Modifiers::COMMAND, egui::Key::E, "`", "`"),
        (egui::Modifiers::COMMAND, egui::Key::K, "[[", "]]"),
    ];
    for (mods, key, prefix, suffix) in shortcuts {
        let allowed = ui.input(|i| !i.modifiers.alt && (mods.shift || !i.modifiers.shift));
        if !allowed {
            continue;
        }
        if ui.input_mut(|i| i.consume_key(mods, key)) {
            let (s, e) = crate::rich_text::toggle_wrap(text, bs, be, prefix, suffix);
            let (is0, is1) = if text.get(s..e).is_some_and(|chunk| {
                chunk.len() >= prefix.len() + suffix.len()
                    && chunk.starts_with(prefix)
                    && chunk.ends_with(suffix)
            }) {
                (s + prefix.len(), e - suffix.len())
            } else {
                (s, e)
            };
            let c0 = text[..is0.min(text.len())].chars().count();
            let c1 = text[..is1.min(text.len())].chars().count();
            let mut state = egui::text_edit::TextEditState::load(&ctx, editor_id)
                .unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(c0),
                egui::text::CCursor::new(c1),
            )));
            state.store(&ctx, editor_id);
            return true;
        }
    }
    false
}

fn cursor_chars(ctx: &egui::Context, id: egui::Id) -> Option<(usize, usize)> {
    let state = egui::text_edit::TextEditState::load(ctx, id)?;
    let range = state.cursor.char_range()?;
    let a = usize::from(range.primary.index).min(usize::from(range.secondary.index));
    let b = usize::from(range.primary.index).max(usize::from(range.secondary.index));
    Some((a, b))
}

pub fn draw_callout_block(ui: &mut Ui, block: &mut Value, locale: Locale) -> bool {
    let mut changed = false;
    let id = block_id(block);
    let editing_id = egui::Id::new(("callout-editing", id.as_str()));
    let content_id = egui::Id::new(("block-editor", id.as_str()));
    let title_id = egui::Id::new(("callout-title", id.as_str()));
    let mut is_editing: bool = ui.data(|d| d.get_temp(editing_id).unwrap_or(false));

    let tone = block
        .get("data")
        .and_then(|data| data.get("tone"))
        .and_then(Value::as_str)
        .unwrap_or("blue")
        .to_string();
    let is_quote = block
        .get("data")
        .and_then(|data| data.get("icon"))
        .and_then(Value::as_str)
        .is_some_and(|icon| icon == "quote");
    let tone_color = tone_color(&tone);

    // A pending focus request from text-block transforms (paragraph → callout
    // via `> ` / "Turn into") lands on the content editor.
    if let Some(caret) = crate::blocks::take_block_focus_request_for(ui, &id) {
        let text_len = block_content(block).chars().count();
        crate::blocks::request_editor_focus(
            ui.ctx(),
            content_id,
            caret.unwrap_or(text_len),
        );
        is_editing = true;
        set_editing(ui, editing_id, true);
    }

    let mut content = block_content(block);
    if is_editing {
        if callout_inline_shortcuts(ui, &mut content, content_id) {
            block["data"]["content"] = json!(content);
            block["data"].as_object_mut().map(|o| o.remove("text"));
            changed = true;
        }
    }

    let wrap_width = ui.available_width() - 30.0;
    let mut focus_requested = false;
    let frame = Frame::new()
        .fill(theme::wash())
        .corner_radius(theme::RADIUS)
        .inner_margin(Margin {
            left: 16,
            right: 14,
            top: 11,
            bottom: 11,
        })
        .show(ui, |ui| {
            let mut title = block
                .get("data")
                .and_then(|data| data.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();

            if is_editing && !is_quote {
                ui.horizontal(|ui| {
                    let title_response = ui.add(
                        TextEdit::singleline(&mut title)
                            .id(title_id)
                            .font(FontId::new(13.5, theme::semibold()))
                            .text_color(tone_color)
                            .frame(Frame::NONE)
                            .margin(Margin::same(0))
                            .desired_width((ui.available_width() - 96.0).max(80.0))
                            .hint_text(t(locale, Key::CalloutTitlePlaceholder)),
                    );
                    if title_response.changed() {
                        block["data"]["title"] = json!(title);
                        changed = true;
                    }
                });
                ui.add_space(4.0);
            } else if !is_quote && !title.is_empty() {
                ui.label(
                    RichText::new(&title)
                        .font(FontId::new(13.5, theme::semibold()))
                        .color(tone_color),
                );
                ui.add_space(4.0);
            }

            if is_editing {
                let rows = content.lines().count().max(2);
                let size = if is_quote { 15.0 } else { 13.5 };
                let italic = is_quote;
                let mut layouter = move |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap: f32| {
                    if italic {
                        let mut job = links::layout_job(buffer.as_str(), size, wrap);
                        // Quote text is italic, delimiters stay quiet.
                        for section in &mut job.sections {
                            let faint = theme::fade(theme::faint(), 0.45);
                            if section.format.color != faint {
                                section.format.italics = true;
                            }
                        }
                        ui.painter().layout_job(job)
                    } else {
                        links::layout(ui, buffer.as_str(), size, wrap)
                    }
                };
                let content_response = ui.add(
                    TextEdit::multiline(&mut content)
                        .id(content_id)
                        .font(FontId::new(size, if is_quote {
                            FontFamily::Proportional
                        } else {
                            FontFamily::Proportional
                        }))
                        .text_color(if is_quote { theme::ink() } else { theme::muted() })
                        .frame(Frame::NONE)
                        .margin(Margin::same(0))
                        .desired_width(f32::INFINITY)
                        .desired_rows(rows)
                        .layouter(&mut layouter)
                        .hint_text(t(locale, Key::CalloutPlaceholder)),
                );
                if content_response.changed() {
                    block["data"]["content"] = json!(content);
                    block["data"].as_object_mut().map(|o| o.remove("text"));
                    changed = true;
                }
            } else {
                // Clean reading view. Empty callouts stay discoverable.
                if content.trim().is_empty() {
                    ui.label(
                        RichText::new(t(locale, Key::CalloutEmpty))
                            .size(12.0)
                            .color(theme::faint()),
                    );
                } else {
                    draw_preview_body(
                        ui,
                        &content,
                        wrap_width,
                        tone_color,
                        if is_quote { 15.0 } else { 13.0 },
                        is_quote,
                    );
                }
            }

            // Tone palette: five colour dots, always one click away while
            // editing, and on hover in reading mode the current tone is
            // visible as the left bar only.
            if is_editing {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(locale, Key::CalloutToneHint))
                            .size(10.5)
                            .color(theme::faint()),
                    );
                    ui.add_space(4.0);
                    for (name, color) in TONES {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
                        let response = response.on_hover_cursor(CursorIcon::PointingHand);
                        let center = rect.center();
                        if name == tone {
                            ui.painter().circle_stroke(
                                center,
                                rect.width() * 0.5,
                                Stroke::new(1.5, color),
                            );
                        }
                        ui.painter().circle_filled(center, rect.width() * 0.3, color);
                        if response.clicked() {
                            block["data"]["tone"] = json!(name);
                            changed = true;
                        }
                    }
                });
            }
        });

    // One click anywhere on the note (text, title, padding) enters edit mode;
    // the caret goes to the end of the body.
    if !is_editing || focus_requested {
        let click_resp = ui.interact(
            frame.response.rect,
            egui::Id::new(("callout-click", id.as_str())),
            Sense::click(),
        );
        if click_resp.clicked() || click_resp.double_clicked() {
            focus_requested = true;
        }
    }
    if focus_requested {
        set_editing(ui, editing_id, true);
        let len = content.chars().count();
        crate::blocks::request_editor_focus(ui.ctx(), content_id, len);
    }

    // Clicking outside while editing returns to the clean preview.
    if is_editing {
        let rect = frame.response.rect;
        let click_outside = ui
            .input(|i| i.pointer.any_click().then(|| i.pointer.interact_pos()).flatten())
            .is_some_and(|pos| !rect.contains(pos));
        let still_focused =
            ui.memory(|m| m.has_focus(content_id) || m.has_focus(title_id));
        if click_outside && !still_focused {
            set_editing(ui, editing_id, false);
        }
    }

    ui.painter().rect_filled(
        Rect::from_min_size(
            frame.response.rect.min,
            vec2(3.0, frame.response.rect.height().max(20.0)),
        ),
        2.0,
        tone_color,
    );
    changed
}

fn block_content(block: &Value) -> String {
    let data = block.get("data");
    if let Some(data) = data {
        if let Some(content) = data.get("content").and_then(Value::as_str) {
            return content.to_string();
        }
        if let Some(text) = data.get("text").and_then(Value::as_str) {
            return text.to_string();
        }
    }
    String::new()
}

/// Callout with an explicit id (used by the shell's "New callout" flows).
#[allow(dead_code)]
pub fn new_callout(title: &str, content: &str, tone: &str) -> Value {
    json!({
        "id": new_block_id("callout"),
        "type": "callout",
        "data": { "title": title, "content": content, "icon": "info", "tone": tone }
    })
}
