//! Embedded PDF block (issue #77) — `type: "pdf_embed"`,
//! `data: {cid, page, zoom, caption}`.
//!
//! The PDF bytes live in `capsule.attachments` (one copy, same rule as the
//! image block); the block renders the current page inline through the shared
//! pdfium engine (cached per document, never reopened per frame), with a pager
//! and a click-through to the full-screen viewer at the same page. Without the
//! pdfium component the block says so and offers the Integrations catalog.

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use egui::{
    vec2, Align, Color32, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense, TextEdit, Ui,
};
use serde_json::{json, Value};

use super::BlockOp;
use crate::i18n::{t, Key, Locale};
use crate::icons::{self, Icon};
use crate::mime::Attachment;
use crate::theme;
use crate::{hud, human_bytes, icon_button, text_button};

/// Zoom presets as percent of the base card width. 100 % is the default.
const ZOOM_PRESETS: [u64; 3] = [50, 75, 100];

/// Base card width: 80 % of the column, capped so one document does not
/// swallow the window on a wide monitor.
const CARD_CAP: f32 = 560.0;

/// Height at which the inline page starts scrolling instead of stretching the
/// block (and the rest of the note) down the window.
const PAGE_VIEWPORT_HEIGHT: f32 = 520.0;

/// The current page clamped onto a document of `count` pages.
fn clamp_page(page: usize, count: usize) -> usize {
    if count == 0 {
        0
    } else {
        page.min(count - 1)
    }
}

/// Render width bucket in pixels: 80 % of the column (capped), scaled by zoom
/// and floored to 64 px steps so a resize does not re-render per pixel, never
/// below 320 px (pdfium's floor).
fn page_bucket(available: f32, zoom_percent: f32) -> u32 {
    let target = (available * 0.8).min(CARD_CAP) * zoom_percent / 100.0;
    ((target / 64.0).floor() * 64.0).max(320.0) as u32
}

/// The clean attachment cid stored under `data.cid` (the JSON carries the
/// `cid:` URI prefix; attachments do not).
fn clean_cid(block: &Value) -> String {
    block
        .get("data")
        .and_then(|data| data.get("cid"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_start_matches("cid:")
        .to_string()
}

/// What the block is showing for this frame.
enum PageState {
    /// pdfium is not installed: the card offers the Integrations catalog.
    EngineMissing,
    /// The rendered page texture plus the document's total page count.
    Ready {
        handle: egui::TextureHandle,
        pages: usize,
    },
    /// The page could not be rendered (bad PDF, empty bytes, …).
    Failed(String),
}

/// File dialog → `(name, cid, base64, size)` for a PDF. `None` when the
/// dialog was cancelled or the file could not be read.
fn pick_pdf(locale: Locale) -> Option<(String, String, String, usize)> {
    let path = crate::util::dialog::FileDialog::new()
        .set_title(t(locale, Key::PdfChoose))
        .add_filter(t(locale, Key::BlockPdf), &["pdf"])
        .pick_file()?;
    let bytes = std::fs::read(&path).ok()?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("document.pdf")
        .to_string();
    // Same cid scheme as the image block: derived from the sanitized name plus
    // the capsule suffix, so replacing a PDF with the same name rewrites its
    // single attachment copy instead of piling up duplicates.
    let cid = format!(
        "{}@capsuleos",
        crate::views::document_view::sanitize_cid(&name)
    );
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let size = bytes.len();
    Some((name, cid, b64, size))
}

/// The rendered page texture and page count for `(cid, size, page, bucket)`.
/// The texture and the decoded bytes live in egui's temp store, so the
/// per-frame path is a hash lookup: base64 is decoded once per attachment and
/// pdfium only runs on a texture-cache miss (and even then the parsed document
/// comes from `crate::pdf`'s LRU).
fn page_texture(
    ui: &Ui,
    cid: &str,
    attachment: &Attachment,
    lib: &Path,
    page: usize,
    bucket: u32,
) -> Result<(egui::TextureHandle, usize), String> {
    let size = attachment.size_bytes;
    let tex_id = egui::Id::new(("pdf-embed-tex", cid, size, page, bucket));
    let pages_id = egui::Id::new(("pdf-embed-pages", cid, size));
    if let Some(handle) = ui.data(|data| data.get_temp::<egui::TextureHandle>(tex_id)) {
        if let Some(pages) = ui.data(|data| data.get_temp::<usize>(pages_id)) {
            return Ok((handle, pages));
        }
        // Texture without its page count (the temp store evicted one and not
        // the other): fall through and render again — the new texture
        // replaces the orphaned entry below.
        drop(handle);
    }

    let bytes_id = egui::Id::new(("pdf-embed-bytes", cid, size));
    let bytes: Arc<Vec<u8>> = match ui.data(|data| data.get_temp::<Arc<Vec<u8>>>(bytes_id)) {
        Some(bytes) => bytes,
        None => {
            let raw = attachment.raw_b64.as_deref().unwrap_or("");
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(raw)
                .map_err(|error| format!("pdf decode: {error}"))?;
            if decoded.is_empty() {
                return Err("pdf: attachment has no bytes".to_string());
            }
            let bytes = Arc::new(decoded);
            ui.data_mut(|data| data.insert_temp(bytes_id, bytes.clone()));
            bytes
        }
    };

    let key = crate::pdf::cache_key(cid, size);
    let (image, pages) =
        crate::pdf::render_page_cached(&key, lib, bytes.as_slice(), page, bucket as f32)?;
    let handle = ui.ctx().load_texture(
        format!("pdf-embed-{cid}-{page}-{bucket}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    ui.data_mut(|data| {
        data.insert_temp(tex_id, handle.clone());
        data.insert_temp(pages_id, pages);
    });
    Ok((handle, pages))
}

/// Single-line caption field bound to `data.caption`.
fn draw_caption(ui: &mut Ui, block: &mut Value, locale: Locale, changed: &mut bool) {
    let mut caption = block
        .get("data")
        .and_then(|data| data.get("caption"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let response = ui.add(
        TextEdit::singleline(&mut caption)
            .font(egui::FontId::new(12.0, egui::FontFamily::Proportional))
            .text_color(theme::muted())
            .frame(Frame::NONE)
            .margin(Margin::same(0))
            .desired_width(f32::INFINITY)
            .hint_text(t(locale, Key::ImageCaption)),
    );
    if response.changed() {
        block["data"]["caption"] = json!(caption);
        *changed = true;
    }
}

/// A choose-picker hit fills the block and asks the shell to store the bytes.
fn accept_pick(
    block: &mut Value,
    locale: Locale,
    op: &mut Option<BlockOp>,
    changed: &mut bool,
) {
    if let Some((name, cid, b64, size)) = pick_pdf(locale) {
        block["data"]["cid"] = json!(format!("cid:{cid}"));
        block["data"]["page"] = json!(0);
        if block["data"].get("zoom").is_none() {
            block["data"]["zoom"] = json!(100);
        }
        if block["data"].get("caption").is_none() {
            block["data"]["caption"] = json!("");
        }
        *op = Some(BlockOp::AttachFile {
            name,
            cid,
            mime: "application/pdf".into(),
            b64,
            size,
        });
        *changed = true;
    }
}

pub fn draw_pdf_block(
    ui: &mut Ui,
    block: &mut Value,
    attachments: &[Attachment],
    locale: Locale,
    op: &mut Option<BlockOp>,
    pdfium: Option<&Path>,
) -> bool {
    let mut changed = false;
    let cid = clean_cid(block);
    let file = if cid.is_empty() {
        None
    } else {
        attachments.iter().find(|attachment| attachment.cid == cid)
    };

    Frame::new()
        .fill(theme::sunken())
        .corner_radius(theme::RADIUS)
        .stroke(theme::hairline())
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 12,
            bottom: 12,
        })
        .show(ui, |ui| {
            let Some(attachment) = file else {
                // ── Empty state: placeholder frame + one obvious button ──
                let available = ui.available_width();
                let height = 74.0_f32.min(available * 0.3);
                let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
                ui.painter().rect_stroke(
                    rect,
                    theme::RADIUS,
                    egui::Stroke::new(1.0, theme::hairline().color),
                    egui::StrokeKind::Inside,
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink(10.0))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                icons::paint(
                    child.painter(),
                    Rect::from_min_size(
                        child.cursor().min + vec2(0.0, 2.0),
                        vec2(14.0, 14.0),
                    ),
                    Icon::Doc,
                    theme::accent_ink(),
                );
                child.add_space(20.0);
                let _ = hud(&mut child, t(locale, Key::PdfNoFile), theme::faint());
                child.add_space(8.0);
                if text_button(
                    &mut child,
                    Some(Icon::Plus),
                    t(locale, Key::PdfChoose),
                    false,
                )
                .clicked()
                {
                    accept_pick(block, locale, op, &mut changed);
                }
                ui.add_space(8.0);
                draw_caption(ui, block, locale, &mut changed);
                return;
            };

            let available = ui.available_width();
            let zoom_value = block
                .get("data")
                .and_then(|data| data.get("zoom"))
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(25, 400);
            let zoom_percent = zoom_value as f32;
            let mut page = block
                .get("data")
                .and_then(|data| data.get("page"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let bucket = page_bucket(available, zoom_percent);

            // Resolve the page *before* the header so the header can print the
            // page count it came back with. Both lookups are temp-store hits
            // after the first frame; pdfium only runs on a miss.
            let state = match pdfium {
                // Never touch pdf.rs without a bound library path.
                None => PageState::EngineMissing,
                Some(lib) => match page_texture(ui, &cid, attachment, lib, page, bucket) {
                    Ok((handle, pages)) => {
                        let clamped = clamp_page(page, pages);
                        if clamped != page {
                            page = clamped;
                            block["data"]["page"] = json!(page);
                            changed = true;
                            match page_texture(ui, &cid, attachment, lib, page, bucket) {
                                Ok((handle, pages)) => PageState::Ready { handle, pages },
                                Err(message) => PageState::Failed(message),
                            }
                        } else {
                            PageState::Ready { handle, pages }
                        }
                    }
                    Err(message) => {
                        // The saved page can be stale (the document was
                        // replaced with a shorter one): probe page 0 for the
                        // count and clamp instead of erroring forever.
                        match page_texture(ui, &cid, attachment, lib, 0, bucket) {
                            Ok((_, pages)) if clamp_page(page, pages) != page => {
                                page = clamp_page(page, pages);
                                block["data"]["page"] = json!(page);
                                changed = true;
                                match page_texture(ui, &cid, attachment, lib, page, bucket) {
                                    Ok((handle, pages)) => PageState::Ready { handle, pages },
                                    Err(message) => PageState::Failed(message),
                                }
                            }
                            _ => PageState::Failed(message),
                        }
                    }
                },
            };

            // ── Header: name, size, page count, open / replace ──────────
            let pages_known = match &state {
                PageState::Ready { pages, .. } => Some(*pages),
                _ => None,
            };
            ui.horizontal(|ui| {
                icons::paint(
                    ui.painter(),
                    Rect::from_min_size(ui.cursor().min + vec2(0.0, 2.0), vec2(14.0, 14.0)),
                    Icon::Doc,
                    theme::accent_ink(),
                );
                ui.add_space(20.0);
                ui.label(
                    RichText::new(crate::util::truncate_chars(&attachment.name, 48))
                        .size(12.0)
                        .color(theme::ink()),
                );
                ui.add_space(6.0);
                let _ = hud(ui, &human_bytes(attachment.size_bytes), theme::faint());
                if let Some(pages) = pages_known {
                    ui.add_space(6.0);
                    let _ = hud(
                        ui,
                        &format!("{} {}", pages, t(locale, Key::BlockPdfPages)),
                        theme::faint(),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if text_button(ui, Some(Icon::Reload), t(locale, Key::PdfReplace), false)
                        .clicked()
                    {
                        accept_pick(block, locale, op, &mut changed);
                    }
                    if text_button(ui, Some(Icon::Eye), t(locale, Key::PdfOpen), false).clicked() {
                        *op = Some(BlockOp::OpenViewerAt {
                            cid: cid.clone(),
                            page,
                        });
                    }
                });
            });

            ui.add_space(10.0);

            // ── Page card / engine card / error card ────────────────────
            match state {
                PageState::EngineMissing => {
                    Frame::new()
                        .fill(theme::wash())
                        .corner_radius(theme::RADIUS)
                        .stroke(theme::hairline())
                        .inner_margin(Margin {
                            left: 12,
                            right: 12,
                            top: 10,
                            bottom: 10,
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                icons::paint(
                                    ui.painter(),
                                    Rect::from_min_size(
                                        ui.cursor().min + vec2(0.0, 2.0),
                                        vec2(14.0, 14.0),
                                    ),
                                    Icon::Info,
                                    theme::accent_ink(),
                                );
                                ui.add_space(20.0);
                                ui.label(
                                    RichText::new(t(locale, Key::PdfEngineMissing))
                                        .size(12.0)
                                        .color(theme::muted()),
                                );
                                // Not a dead end: the button opens the catalog
                                // where the engine component is installed.
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if text_button(
                                        ui,
                                        Some(Icon::Plus),
                                        t(locale, Key::PdfEngineInstall),
                                        false,
                                    )
                                    .clicked()
                                    {
                                        *op = Some(BlockOp::OpenIntegrations);
                                    }
                                });
                            });
                        });
                }
                PageState::Failed(message) => {
                    Frame::new()
                        .fill(Color32::WHITE)
                        .corner_radius(4.0)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_min_height(56.0);
                            ui.set_min_width(ui.available_width());
                            let text = format!("{}: {message}", t(locale, Key::PdfRenderFailed));
                            let _ = hud(ui, &text, theme::bad());
                        });
                }
                PageState::Ready { handle, pages } => {
                    // The page is a fixed-size card: width = 80 % of the
                    // column (capped), scaled by zoom; a page taller than the
                    // viewport cap is shrunk to fit whole (never cropped and
                    // never a nested scroll area — a nested ScrollArea inside
                    // the document scroll collapsed the card to a thin strip
                    // in the real window).
                    let natural = handle.size_vec2();
                    let want_w = ((available * 0.8).min(CARD_CAP) * zoom_percent / 100.0).max(64.0);
                    let mut display = if natural.x > 0.0 {
                        natural * (want_w / natural.x)
                    } else {
                        natural
                    };
                    if display.y > PAGE_VIEWPORT_HEIGHT {
                        let fit = PAGE_VIEWPORT_HEIGHT / display.y.max(1.0);
                        display *= fit;
                    }
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    Frame::new()
                        .fill(Color32::WHITE)
                        .corner_radius(4.0)
                        .inner_margin(Margin::same(0))
                        .show(ui, |ui| {
                            let response = ui.add(
                                egui::Image::new((handle.id(), display))
                                    .fit_to_exact_size(display)
                                    .sense(Sense::click()),
                            );
                            let response = response
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(t(locale, Key::PdfOpen));
                            if response.clicked() {
                                *op = Some(BlockOp::OpenViewerAt {
                                    cid: cid.clone(),
                                    page,
                                });
                            }
                        });
                    });

                    // ── Pager + zoom presets ────────────────────────────
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if icon_button(
                            ui,
                            Icon::ChevronLeft,
                            t(locale, Key::ViewerPage),
                            page > 0,
                            false,
                        )
                        .clicked()
                            && page > 0
                        {
                            block["data"]["page"] = json!(page - 1);
                            changed = true;
                        }
                        let _ = hud(ui, &format!("{} / {}", page + 1, pages), theme::faint());
                        if icon_button(
                            ui,
                            Icon::ChevronRight,
                            t(locale, Key::ViewerPage),
                            page + 1 < pages,
                            false,
                        )
                        .clicked()
                            && page + 1 < pages
                        {
                            block["data"]["page"] = json!(page + 1);
                            changed = true;
                        }
                        ui.add_space(10.0);
                        for preset in ZOOM_PRESETS {
                            if text_button(ui, None, &format!("{preset}%"), preset == zoom_value)
                                .clicked()
                            {
                                block["data"]["zoom"] = json!(preset);
                                changed = true;
                            }
                        }
                    });
                }
            }

            ui.add_space(8.0);
            draw_caption(ui, block, locale, &mut changed);
        });

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::Attachment;

    fn pdf_attachment(cid: &str, size: usize) -> Attachment {
        Attachment {
            name: "scan.pdf".to_string(),
            cid: cid.to_string(),
            mime_type: "application/pdf".to_string(),
            content: String::new(),
            size_bytes: size,
            raw_b64: Some(base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.4")),
        }
    }

    fn draw_block(
        block: &mut Value,
        attachments: &[Attachment],
        pdfium: Option<&Path>,
        locale: Locale,
    ) -> (bool, Option<BlockOp>) {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut changed = false;
        let mut op: Option<BlockOp> = None;
        let mut out = ctx.run_pass(raw, |ctx| {
            egui::Area::new(egui::Id::new("pdf-embed-test"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ctx, |ui| {
                    ui.vertical(|ui| {
                        changed = draw_pdf_block(ui, block, attachments, locale, &mut op, pdfium);
                    });
                });
        });
        // Headless: drop the texture uploads instead of painting them.
        out.textures_delta.clear();
        (changed, op)
    }

    #[test]
    fn clamp_page_keeps_pages_in_range() {
        assert_eq!(clamp_page(0, 3), 0);
        assert_eq!(clamp_page(2, 3), 2);
        assert_eq!(clamp_page(3, 3), 2);
        assert_eq!(clamp_page(99, 1), 0);
        assert_eq!(clamp_page(5, 0), 0);
    }

    #[test]
    fn bucket_steps_with_zoom_and_never_drops_below_320() {
        // 800 px column → 560 px cap → floor(560 / 64) * 64 = 512.
        assert_eq!(page_bucket(800.0, 100.0), 512);
        // Half zoom falls under the 320 px floor.
        assert_eq!(page_bucket(800.0, 50.0), 320);
        // Double zoom grows the bucket.
        assert_eq!(page_bucket(800.0, 200.0), 1088);
        // A narrow column still floors at 320.
        assert_eq!(page_bucket(200.0, 100.0), 320);
    }

    #[test]
    fn empty_state_draws_without_touching_the_block() {
        let mut block = json!({
            "id": "blk-pdf",
            "type": "pdf_embed",
            "data": { "cid": "", "page": 0, "zoom": 100, "caption": "" }
        });
        let before = block.clone();
        let (changed, op) = draw_block(&mut block, &[], None, Locale::En);
        assert!(!changed);
        assert!(op.is_none());
        assert_eq!(block, before);
    }

    #[test]
    fn missing_attachment_behaves_like_the_empty_state() {
        let mut block = json!({
            "id": "blk-pdf",
            "type": "pdf_embed",
            "data": { "cid": "cid:gone.pdf@capsuleos", "page": 2, "zoom": 100, "caption": "" }
        });
        let before = block.clone();
        let (changed, op) = draw_block(
            &mut block,
            &[pdf_attachment("other.pdf@capsuleos", 8)],
            None,
            Locale::En,
        );
        assert!(!changed);
        assert!(op.is_none());
        assert_eq!(block, before);
    }

    #[test]
    fn no_engine_draws_the_engine_card_and_keeps_json() {
        let attachment = pdf_attachment("scan.pdf@capsuleos", 8);
        let mut block = json!({
            "id": "blk-pdf",
            "type": "pdf_embed",
            "data": { "cid": "cid:scan.pdf@capsuleos", "page": 0, "zoom": 100, "caption": "" }
        });
        let before = block.clone();
        let (changed, op) = draw_block(
            &mut block,
            std::slice::from_ref(&attachment),
            None,
            Locale::En,
        );
        assert!(!changed, "without pdfium the block must not touch its data");
        assert!(op.is_none());
        assert_eq!(block, before);
        // Same in the Russian locale (longer labels, same layout contract).
        let mut ru_block = before.clone();
        let (changed, op) = draw_block(&mut ru_block, &[attachment], None, Locale::Ru);
        assert!(!changed);
        assert!(op.is_none());
        assert_eq!(ru_block, before);
    }

    #[test]
    fn a_broken_engine_path_draws_the_error_card_without_mutating_json() {
        // Binding fails inside pdf.rs, so the block must degrade to its error
        // card headlessly — no panic, no data rewrite.
        let attachment = pdf_attachment("scan.pdf@capsuleos", 8);
        let mut block = json!({
            "id": "blk-pdf",
            "type": "pdf_embed",
            "data": { "cid": "cid:scan.pdf@capsuleos", "page": 0, "zoom": 100, "caption": "" }
        });
        let before = block.clone();
        let broken = Path::new("/definitely/not/here/pdfium.so");
        let (changed, op) = draw_block(
            &mut block,
            std::slice::from_ref(&attachment),
            Some(broken),
            Locale::En,
        );
        assert!(!changed);
        assert!(op.is_none());
        assert_eq!(block, before);
    }
}

