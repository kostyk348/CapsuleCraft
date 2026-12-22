//! Full-screen attachment viewer: images and PDF pages, drawn natively.
//!
//! Images decode once via the `image` crate; PDF pages render on demand
//! through pdfium (the shared library arrives as a downloadable component —
//! `Pdfium::bind_to_library` loads it from the components directory).
//!
//! Interaction contract (v1.12.3): the overlay closes only through the ✕
//! button or `Escape` — clicks inside the page never close it — the content
//! scrolls in both axes, pages flip with the arrows / ← → keys, zoom works
//! with the toolbar or +/− keys, and an image can be sent straight to OCR.

use std::path::Path;
use std::sync::Arc;

use egui::{vec2, Align, Color32, Frame, Label, Layout, Margin, Rect, RichText, ScrollArea, Sense};

use crate::i18n::{t, Key, Locale};
use crate::icons::{self, Icon};
use crate::theme;
use crate::{hud, secondary_button};

/// Stable widget id of the PDF search input; keyboard navigation checks its
/// focus so typing `+`/`-`/arrows in the query never flips pages or zooms.
const SEARCH_INPUT_ID: &str = "viewer-pdf-search-input";

/// One case-insensitive match inside a PDF, in character offsets of the
/// page's text stream (the same index space `FPDFText_CountRects` expects).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchMatch {
    pub page: usize,
    pub start: usize,
    pub len: usize,
}

/// One highlight rectangle in PDF user-space points, with the origin moved
/// to the top-left corner so it maps linearly onto the rendered page image.
#[derive(Debug, Clone)]
pub(crate) struct HighlightRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Everything needed to paint the active match on the rendered page.
#[derive(Debug, Clone)]
pub(crate) struct PageHighlights {
    pub page_width: f32,
    pub page_height: f32,
    pub rects: Vec<HighlightRect>,
}

/// Case-insensitive (Unicode lowercase) substring search over a page's text.
/// Returns `(start_char_index, char_count)` pairs in the original string's
/// character space, matching non-overlapping from left to right. Lowercasing
/// per character while keeping a map back to the source index means even
/// expansions like `İ` (one char → two lowercase chars) keep exact offsets.
pub(crate) fn find_matches(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    let needle_chars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_chars.is_empty() {
        return Vec::new();
    }
    let mut lowered: Vec<char> = Vec::new();
    let mut origin: Vec<usize> = Vec::new();
    for (index, ch) in haystack.chars().enumerate() {
        for folded in ch.to_lowercase() {
            lowered.push(folded);
            origin.push(index);
        }
    }
    let mut matches = Vec::new();
    if lowered.len() < needle_chars.len() {
        return matches;
    }
    let mut at = 0;
    while at + needle_chars.len() <= lowered.len() {
        if lowered[at..at + needle_chars.len()] == needle_chars[..] {
            let start = origin[at];
            let last = origin[at + needle_chars.len() - 1];
            matches.push((start, last - start + 1));
            at += needle_chars.len();
        } else {
            at += 1;
        }
    }
    matches
}

/// Search every page's text, numbering pages from zero.
pub(crate) fn search_pages(texts: &[String], needle: &str) -> Vec<SearchMatch> {
    let mut hits = Vec::new();
    for (page, text) in texts.iter().enumerate() {
        for (start, len) in find_matches(text, needle) {
            hits.push(SearchMatch { page, start, len });
        }
    }
    hits
}

/// How many matches fall on `page`.
pub(crate) fn matches_on_page(hits: &[SearchMatch], page: usize) -> usize {
    hits.iter().filter(|hit| hit.page == page).count()
}

/// The status line shown in the search bar:
/// «найдено N на странице M / всего K» plus the active match position.
pub(crate) fn search_status(
    locale: Locale,
    hits: &[SearchMatch],
    active: Option<usize>,
    page: usize,
) -> String {
    if hits.is_empty() {
        return match locale {
            Locale::Ru => "не найдено".to_string(),
            Locale::En => "No matches".to_string(),
        };
    }
    let total = hits.len();
    let current = active.map(|index| index + 1).unwrap_or(0).min(total);
    let on_page = matches_on_page(hits, page);
    match locale {
        Locale::Ru => format!(
            "найдено {} на странице {} / всего {} · {}/{}",
            on_page,
            page + 1,
            total,
            current,
            total
        ),
        Locale::En => format!(
            "found {} on page {} / {} total · {}/{}",
            on_page,
            page + 1,
            total,
            current,
            total
        ),
    }
}

fn search_hint(locale: Locale) -> &'static str {
    match locale {
        Locale::Ru => "Найти в документе…",
        Locale::En => "Find in document…",
    }
}

/// An open viewer overlay; `None` in the shell means closed.
pub struct ViewerState {
    pub name: String,
    /// The exact attachment bytes for images — kept so the viewer can offer
    /// "send to OCR" without going back through the page.
    raw_image: Option<Vec<u8>>,
    image: Option<Arc<egui::ColorImage>>,
    pdf: Option<PdfDoc>,
    pub page: usize,
    pub zoom: f32,
    /// Cached texture keyed by (page, zoom, width bucket) for PDFs.
    texture: Option<(u64, egui::TextureHandle)>,
    pub error: Option<String>,
    /// Requested render width from the last frame.
    last_width: f32,
    /// PDF text search open (Ctrl+F) with its query and match state.
    search_open: bool,
    search_query: String,
    /// Request focus for the query field on the next frame.
    search_focus: bool,
    search_hits: Vec<SearchMatch>,
    /// Index into `search_hits` of the active match.
    search_active: Option<usize>,
    search_error: Option<String>,
    /// Cache key `(page, start, len)` the highlight rects were computed for.
    highlight_key: Option<(usize, usize, usize)>,
    highlight: Option<PageHighlights>,
}

/// A parsed PDF document wrapping one pdfium handle. Shared with the inline
/// PDF block cache (`crate::pdf::render_page_cached`), which keeps up to four
/// of these alive per UI thread instead of reopening the file every frame.
pub(crate) struct PdfDoc {
    document: pdfium_render::prelude::PdfDocument<'static>,
}

/// What the overlay asked the shell to do this frame.
#[derive(Default)]
pub struct ViewerOutcome {
    /// Send the open image to the OCR engine: `(file name, bytes)`.
    pub ocr: Option<(String, Vec<u8>)>,
}

impl ViewerState {
    pub fn new_image(name: &str, bytes: &[u8]) -> Self {
        let (image, error) = match image::load_from_memory(bytes) {
            Ok(decoded) => {
                let rgba = decoded.to_rgba8();
                let (width, height) = rgba.dimensions();
                (
                    Some(Arc::new(egui::ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        rgba.as_raw(),
                    ))),
                    None,
                )
            }
            Err(error) => (None, Some(error.to_string())),
        };
        Self {
            name: name.to_string(),
            raw_image: Some(bytes.to_vec()),
            image,
            pdf: None,
            page: 0,
            zoom: 1.0,
            texture: None,
            error,
            last_width: 0.0,
            search_open: false,
            search_query: String::new(),
            search_focus: false,
            search_hits: Vec::new(),
            search_active: None,
            search_error: None,
            highlight_key: None,
            highlight: None,
        }
    }

    pub fn new_pdf(name: &str, bytes: Vec<u8>, pdfium_lib: &Path) -> Self {
        match PdfDoc::open(pdfium_lib, bytes) {
            Ok(pdf) => Self {
                name: name.to_string(),
                raw_image: None,
                image: None,
                pdf: Some(pdf),
                page: 0,
                zoom: 1.0,
                texture: None,
                error: None,
                last_width: 0.0,
                search_open: false,
                search_query: String::new(),
                search_focus: false,
                search_hits: Vec::new(),
                search_active: None,
                search_error: None,
                highlight_key: None,
                highlight: None,
            },
            Err(error) => Self {
                name: name.to_string(),
                raw_image: None,
                image: None,
                pdf: None,
                page: 0,
                zoom: 1.0,
                texture: None,
                error: Some(error),
                last_width: 0.0,
                search_open: false,
                search_query: String::new(),
                search_focus: false,
                search_hits: Vec::new(),
                search_active: None,
                search_error: None,
                highlight_key: None,
                highlight: None,
            },
        }
    }

    pub fn page_count(&self) -> usize {
        self.pdf.as_ref().map(|pdf| pdf.page_count()).unwrap_or(1)
    }

    pub fn is_pdf(&self) -> bool {
        self.pdf.is_some()
    }

    /// Raster bytes of what the viewer is showing, for the OCR engine: the
    /// attachment itself for images, a fresh high-resolution render of the
    /// current page for PDFs (an OCR engine can only read pixels — the v2.1.0
    /// request was that a scanned page be readable straight from the viewer).
    pub fn ocr_payload(&self) -> Result<Vec<u8>, String> {
        if let Some(bytes) = &self.raw_image {
            return Ok(bytes.clone());
        }
        let pdf = self
            .pdf
            .as_ref()
            .ok_or_else(|| "nothing to recognize".to_string())?;
        // 2000 px keeps small print legible; the visible texture can be much
        // smaller at zoom 1.0 and OCR quality tracks resolution.
        let page = pdf.render_page(self.page, 2000.0)?;
        crate::snapshot::encode_png(&page)
    }
}

impl PdfDoc {
    pub(crate) fn open(lib_path: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        // Binding is process-wide and idempotent (`crate::pdf`): the inline
        // preview and this viewer share one engine. Binding per document was
        // the v2.0.0 bug — the second bind failed with "already initialised".
        let pdfium = crate::pdf::engine(lib_path)?;
        let document = pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| format!("pdf open: {e}"))?;
        Ok(Self { document })
    }

    pub(crate) fn page_count(&self) -> usize {
        self.document.pages().len() as usize
    }

    pub(crate) fn render_page(&self, index: usize, width: f32) -> Result<egui::ColorImage, String> {
        use pdfium_render::prelude::*;
        let page = self
            .document
            .pages()
            .get(index as PdfPageIndex)
            .map_err(|e| format!("page {}: {e}", index + 1))?;
        let target_width = (width.max(320.0) as i32).min(4000);
        let config = PdfRenderConfig::new()
            .set_target_width(target_width)
            .set_maximum_height(8000);
        let dynamic = page
            .render_with_config(&config)
            .map_err(|e| format!("render: {e}"))?
            .as_image()
            .map_err(|e| format!("bitmap: {e}"))?;
        let rgba = dynamic.to_rgba8();
        let (w, h) = rgba.dimensions();
        Ok(egui::ColorImage::from_rgba_unmultiplied(
            [w as usize, h as usize],
            rgba.as_raw(),
        ))
    }

    /// Extracted Unicode text of one page, one char per pdfium character
    /// index, so a string char offset is also the `FPDFText_*` char index.
    /// Returns an error (never panics) if pdfium cannot provide page text.
    pub(crate) fn page_text(&self, index: usize) -> Result<String, String> {
        use pdfium_render::prelude::*;
        let page = self
            .document
            .pages()
            .get(index as PdfPageIndex)
            .map_err(|e| format!("pdf text page {}: {e}", index + 1))?;
        let text = page
            .text()
            .map_err(|e| format!("pdf text: {e}"))?;
        let mut out = String::new();
        for ch in text.chars().iter() {
            out.push(ch.unicode_char().unwrap_or('\u{FFFD}'));
        }
        Ok(out)
    }

    /// Case-insensitive search over every page. Uses the raw-bound pdfium
    /// text API (`FPDFText_LoadPage` / `FPDFText_CountChars` /
    /// `FPDFText_GetUnicode` through `PdfPage::text`), so an old engine that
    /// rejects text loading yields `Err` and the viewer shows a message
    /// instead of panicking.
    pub(crate) fn search_text(&self, query: &str) -> Result<Vec<SearchMatch>, String> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let mut texts = Vec::with_capacity(self.page_count());
        for page in 0..self.page_count() {
            texts.push(self.page_text(page)?);
        }
        Ok(search_pages(&texts, query))
    }

    /// Bounding rectangles of one match, obtained from pdfium's text layout
    /// (`FPDFText_CountRects` / `FPDFText_GetRect` via `segments_subset`),
    /// converted to top-left-origin points scaled to the page size.
    pub(crate) fn page_match_rects(
        &self,
        index: usize,
        start: usize,
        count: usize,
    ) -> Result<PageHighlights, String> {
        use pdfium_render::prelude::*;
        let page = self
            .document
            .pages()
            .get(index as PdfPageIndex)
            .map_err(|e| format!("pdf highlight page {}: {e}", index + 1))?;
        let page_width = page.width().value;
        let page_height = page.height().value;
        let text = page
            .text()
            .map_err(|e| format!("pdf text: {e}"))?;
        let mut rects = Vec::new();
        for segment in text.segments_subset(start, count).iter() {
            let bounds = segment.bounds();
            let w = bounds.right().value - bounds.left().value;
            let h = bounds.top().value - bounds.bottom().value;
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            rects.push(HighlightRect {
                x: bounds.left().value,
                y: page_height - bounds.top().value,
                w,
                h,
            });
        }
        Ok(PageHighlights {
            page_width,
            page_height,
            rects,
        })
    }
}

/// Open a PDF from raw bytes and render one page — used by the inline page
/// previews. Returns the rendered page and the total page count.
pub(crate) fn render_pdf_page(
    bytes: &[u8],
    lib_path: &Path,
    index: usize,
    width: f32,
) -> Result<(egui::ColorImage, usize), String> {
    let doc = PdfDoc::open(lib_path, bytes.to_vec())?;
    let pages = doc.page_count();
    let image = doc.render_page(index, width)?;
    Ok((image, pages))
}

/// Close the search bar and drop its matches/highlight, leaving the viewer
/// (and its current page, zoom) untouched.
fn close_search(state: &mut ViewerState) {
    state.search_open = false;
    state.search_focus = false;
    state.search_query.clear();
    state.search_hits.clear();
    state.search_active = None;
    state.search_error = None;
    state.highlight_key = None;
    state.highlight = None;
}

/// Re-run the search for the current query across all pages. `Err` from
/// pdfium (e.g. an engine without text support) becomes a message in the
/// search bar instead of a panic or a broken viewer.
fn run_search(state: &mut ViewerState) {
    state.search_error = None;
    state.highlight_key = None;
    state.highlight = None;
    if state.search_query.is_empty() {
        state.search_hits.clear();
        state.search_active = None;
        return;
    }
    let result = match state.pdf.as_ref() {
        Some(pdf) => pdf.search_text(&state.search_query),
        None => return,
    };
    match result {
        Ok(hits) => {
            let first_page = hits.first().map(|hit| hit.page);
            let has_hits = !hits.is_empty();
            state.search_hits = hits;
            state.search_active = has_hits.then_some(0);
            if let Some(page) = first_page {
                state.page = page.min(state.page_count().saturating_sub(1));
            }
        }
        Err(error) => {
            state.search_hits.clear();
            state.search_active = None;
            state.search_error = Some(error);
        }
    }
}

/// Move to the next/previous match (wrapping) and flip the viewer to its
/// page. Highlight rects are invalidated and recomputed before the page is
/// drawn on the following frame.
fn step_match(state: &mut ViewerState, forward: bool) {
    let total = state.search_hits.len();
    if total == 0 {
        return;
    }
    let current = state
        .search_active
        .unwrap_or(if forward { total - 1 } else { 0 });
    let next = if forward {
        (current + 1) % total
    } else {
        (current + total - 1) % total
    };
    state.search_active = Some(next);
    state.page = state.search_hits[next]
        .page
        .min(state.page_count().saturating_sub(1));
    state.highlight_key = None;
    state.highlight = None;
}

/// Compute the highlight rectangles for the active match on the current page,
/// caching them per `(page, start, len)` so normal frames do no pdfium work.
fn update_highlight(state: &mut ViewerState) {
    let wanted = if state.search_open {
        state
            .search_active
            .and_then(|index| state.search_hits.get(index))
            .filter(|hit| hit.page == state.page)
            .map(|hit| (hit.page, hit.start, hit.len))
    } else {
        None
    };
    if state.highlight_key == wanted {
        return;
    }
    state.highlight_key = wanted;
    state.highlight = None;
    let Some((page, start, len)) = wanted else {
        return;
    };
    let result = match state.pdf.as_ref() {
        Some(pdf) => pdf.page_match_rects(page, start, len),
        None => return,
    };
    match result {
        Ok(highlights) => state.highlight = Some(highlights),
        Err(error) => state.search_error = Some(error),
    }
}

/// Draw the overlay and handle closing. `Escape` and the ✕ button close;
/// clicks on the backdrop or the page no longer do. `ocr_busy` swaps the OCR
/// button for a live spinner — a second click must never read as a reset.
pub fn draw(
    viewer: &mut Option<ViewerState>,
    locale: Locale,
    ctx: &egui::Context,
    ocr_busy: bool,
) -> ViewerOutcome {
    let mut outcome = ViewerOutcome::default();
    // Take the state out so the Area closure can own it exclusively; it is
    // put back unless the overlay closed this frame.
    let mut state = match viewer.take() {
        Some(state) => state,
        None => return outcome,
    };
    // Escape closes the search bar first; only with no search open does it
    // close the overlay itself (the v1.12.3 contract is preserved).
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        if state.search_open {
            close_search(&mut state);
        } else {
            return outcome;
        }
    }
    // Ctrl+F (Cmd+F) opens the PDF text search on a PDF.
    if state.is_pdf()
        && ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::F))
    {
        state.search_open = true;
        state.search_focus = true;
    }

    // Typing in the query field must not trigger the viewer's shortcuts.
    let search_typing = state.search_open
        && ctx.memory(|memory| memory.has_focus(egui::Id::new(SEARCH_INPUT_ID)));

    // Keyboard: ← → flip pages, +/− zoom. Only while the overlay is open and
    // the search field is not taking the keystrokes.
    let (arrow_next, arrow_prev, zoom_in_key, zoom_out_key) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowRight),
            i.key_pressed(egui::Key::ArrowLeft),
            i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals),
            i.key_pressed(egui::Key::Minus),
        )
    });
    if !search_typing {
        if state.is_pdf() {
            if arrow_next && state.page + 1 < state.page_count() {
                state.page += 1;
            }
            if arrow_prev && state.page > 0 {
                state.page -= 1;
            }
        }
        if zoom_in_key {
            state.zoom = (state.zoom * 1.25).min(5.0);
        }
        if zoom_out_key {
            state.zoom = (state.zoom / 1.25).max(0.2);
        }
    }

    let full = ctx.content_rect();
    let mut close = false;

    egui::Area::new(egui::Id::new("attachment-viewer"))
        .order(egui::Order::Foreground)
        .fixed_pos(full.min)
        .show(ctx, |ui| {
            // Dimmed backdrop. Deliberately NOT click-to-close: a click is how
            // the user drags/scrolls the document, losing it to a mis-click
            // was the old viewer's worst habit.
            let (rect, _) = ui.allocate_exact_size(full.size(), Sense::hover());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(190));

            // Top toolbar.
            let bar = Rect::from_min_size(full.min + vec2(0.0, 0.0), vec2(full.width(), 46.0));
            ui.painter().rect_filled(bar, 0.0, theme::panel());
            ui.painter()
                .hline(bar.x_range(), bar.bottom(), theme::hairline());

            let mut bar_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(bar.shrink2(vec2(14.0, 0.0)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            icons::paint(
                bar_ui.painter(),
                Rect::from_center_size(
                    bar_ui.cursor().min + vec2(8.0, bar.height() / 2.0),
                    vec2(15.0, 15.0),
                ),
                if state.is_pdf() { Icon::Doc } else { Icon::Eye },
                theme::accent_ink(),
            );
            bar_ui.add_space(26.0);
            bar_ui.label(
                RichText::new(crate::util::truncate_chars(&state.name, 52))
                    .family(theme::medium())
                    .size(12.5)
                    .color(theme::ink()),
            );
            bar_ui.add_space(10.0);
            let pages_label = if state.is_pdf() {
                format!(
                    "{} {} / {}",
                    t(locale, Key::ViewerPage),
                    state.page + 1,
                    state.page_count()
                )
            } else {
                match &state.image {
                    Some(image) => format!("{}×{}", image.width(), image.height()),
                    None => String::new(),
                }
            };
            let _ = hud(&mut bar_ui, &pages_label, theme::faint());

            bar_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, Some(Icon::Close), t(locale, Key::ViewerClose), 30.0)
                    .clicked()
                {
                    close = true;
                }
                // OCR affordance: images are sent as-is, PDFs as a fresh
                // render of the page on screen (v2.1.0 — a scanned PDF was
                // previously a dead end: only raster attachments had the
                // button). While a job runs the slot becomes a spinner.
                if state.raw_image.is_some() || state.is_pdf() {
                    if ocr_busy {
                        ui.add(egui::Spinner::new().size(15.0))
                            .on_hover_text(t(locale, Key::OcrAlreadyRunning));
                    } else if secondary_button(
                        ui,
                        Some(Icon::Sparkle),
                        t(locale, Key::OcrAttachment),
                        30.0,
                    )
                    .on_hover_text(t(locale, Key::OcrAttachment))
                    .clicked()
                    {
                        match state.ocr_payload() {
                            Ok(bytes) => outcome.ocr = Some((state.name.clone(), bytes)),
                            Err(message) => state.error = Some(message),
                        }
                    }
                }
                let fit = secondary_button(ui, None, t(locale, Key::FitWidth), 26.0)
                    .on_hover_text(t(locale, Key::FitWidth));
                if fit.clicked() {
                    state.zoom = 1.0;
                }
                if secondary_button(ui, Some(Icon::Plus), t(locale, Key::ViewerZoom), 30.0)
                    .on_hover_text(t(locale, Key::ViewerZoom))
                    .clicked()
                {
                    state.zoom = (state.zoom * 1.25).min(5.0);
                }
                let _ = hud(
                    ui,
                    &format!("{}%", (state.zoom * 100.0) as i32),
                    theme::faint(),
                );
                if secondary_button(ui, Some(Icon::Minus), t(locale, Key::ViewerZoom), 30.0)
                    .on_hover_text(t(locale, Key::ViewerZoom))
                    .clicked()
                {
                    state.zoom = (state.zoom / 1.25).max(0.2);
                }
                if state.is_pdf() && state.page_count() > 1 {
                    if secondary_button(ui, Some(Icon::ChevronRight), "", 30.0).clicked()
                        && state.page + 1 < state.page_count()
                    {
                        state.page += 1;
                    }
                    if secondary_button(ui, Some(Icon::ChevronLeft), "", 30.0).clicked()
                        && state.page > 0
                    {
                        state.page -= 1;
                    }
                }
            });

            // Content area.
            let mut content = Rect::from_min_max(full.min + vec2(0.0, 46.0), full.max);

            // PDF text search bar (Ctrl+F): input, prev/next, counter, close.
            if state.is_pdf() && state.search_open {
                let bar_rect = Rect::from_min_size(content.min, vec2(content.width(), 44.0));
                ui.painter().rect_filled(bar_rect, 0.0, theme::panel());
                ui.painter()
                    .hline(bar_rect.x_range(), bar_rect.bottom(), theme::hairline());
                let mut search_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(bar_rect.shrink2(vec2(14.0, 5.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                let edit = search_ui.add(
                    egui::TextEdit::singleline(&mut state.search_query)
                        .id(egui::Id::new(SEARCH_INPUT_ID))
                        .desired_width(220.0)
                        .hint_text(search_hint(locale)),
                );
                if state.search_focus {
                    edit.request_focus();
                    state.search_focus = false;
                }
                let (enter, shift) = search_ui
                    .input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift));
                if edit.changed() {
                    run_search(&mut state);
                } else if enter {
                    step_match(&mut state, !shift);
                }
                let prev_label = match locale {
                    Locale::Ru => "Предыдущее совпадение",
                    Locale::En => "Previous match",
                };
                let next_label = match locale {
                    Locale::Ru => "Следующее совпадение",
                    Locale::En => "Next match",
                };
                if secondary_button(&mut search_ui, Some(Icon::ChevronLeft), "", 26.0)
                    .on_hover_text(prev_label)
                    .clicked()
                {
                    step_match(&mut state, false);
                }
                if secondary_button(&mut search_ui, Some(Icon::ChevronRight), "", 26.0)
                    .on_hover_text(next_label)
                    .clicked()
                {
                    step_match(&mut state, true);
                }
                if let Some(error) = &state.search_error {
                    search_ui.label(
                        RichText::new(crate::util::truncate_chars(error, 48))
                            .family(theme::medium())
                            .size(12.0)
                            .color(theme::bad()),
                    );
                } else if !state.search_query.is_empty() {
                    let status =
                        search_status(locale, &state.search_hits, state.search_active, state.page);
                    search_ui.label(
                        RichText::new(status)
                            .family(theme::medium())
                            .size(12.0)
                            .color(theme::ink()),
                    );
                }
                search_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, Some(Icon::Close), "", 26.0)
                        .on_hover_text(t(locale, Key::ClearSearch))
                        .clicked()
                    {
                        close_search(&mut state);
                    }
                });
                content = Rect::from_min_max(content.min + vec2(0.0, 44.0), content.max);
            }

            // Highlight rectangles for the active match on the visible page.
            update_highlight(&mut state);

            let mut content_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(content)
                    .layout(Layout::top_down(Align::Center)),
            );

            if let Some(error) = state.error.clone() {
                content_ui.add_space(80.0);
                content_ui.add(
                    Label::new(
                        RichText::new(error)
                            .family(theme::medium())
                            .size(13.0)
                            .color(theme::bad()),
                    )
                    .wrap(),
                );
                return;
            }

            if let Some(image) = state.image.clone() {
                draw_zoomable(&mut content_ui, ctx, image, state.zoom, "viewer-image");
                return;
            }

            if let Some(pdf) = state.pdf.as_ref() {
                // Snapshot the highlight before borrowing the document, so
                // the paint closure never holds a second borrow of `state`.
                let highlight = if state.search_open {
                    state.highlight.clone()
                } else {
                    None
                };
                // Render width tracks the available area × zoom, floored to
                // 64 px buckets so a resize does not re-render per pixel (and
                // never renders wider than the viewport at zoom 1.0).
                let target_width = content.width() * state.zoom;
                let bucket = ((target_width / 64.0).floor() * 64.0).max(320.0);
                let key = ((state.page as u64) << 32) | (bucket.max(1.0) as u64 & 0xFFFF_FFFF);
                let needs = state
                    .texture
                    .as_ref()
                    .map(|(cached, _)| *cached != key)
                    .unwrap_or(true);
                if needs || bucket != state.last_width {
                    state.last_width = bucket;
                    match pdf.render_page(state.page, bucket as f32) {
                        Ok(image) => {
                            let handle = ctx.load_texture(
                                format!("pdf-{}-{}", state.page, bucket),
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            state.texture = Some((key, handle));
                        }
                        Err(message) => {
                            state.error = Some(message);
                            return;
                        }
                    }
                }
                if let Some((_, handle)) = &state.texture {
                    // The scroll area is the whole point: a page taller than
                    // the window must scroll, not clip. The salt includes the
                    // page + bucket so flipping a page or zooming starts at
                    // the top instead of keeping a stale offset.
                    ScrollArea::both()
                        .id_salt(format!("pdf-view-{}-{}", state.page, bucket as u64))
                        .auto_shrink([false, false])
                        .show(&mut content_ui, |ui| {
                            ui.add_space(14.0);
                            Frame::new()
                                .fill(Color32::WHITE)
                                .corner_radius(4.0)
                                .inner_margin(Margin::same(0))
                                .show(ui, |ui| {
                                    let response =
                                        ui.add(egui::Image::new((handle.id(), handle.size_vec2())));
                                    if let Some(highlights) = &highlight {
                                        paint_highlights(ui, response.rect, highlights);
                                    }
                                });
                            ui.add_space(24.0);
                        });
                }
            }
        });

    if !close {
        *viewer = Some(state);
    }
    outcome
}

/// Paint the active match's rectangles over the displayed PDF page image,
/// scaling PDF points into the image's on-screen rect (zoom-independent: the
/// texture already reflects the current zoom bucket).
fn paint_highlights(ui: &egui::Ui, image_rect: Rect, highlights: &PageHighlights) {
    if highlights.page_width <= 0.0
        || highlights.page_height <= 0.0
        || image_rect.width() <= 0.0
        || image_rect.height() <= 0.0
    {
        return;
    }
    let fill = Color32::from_rgba_unmultiplied(255, 196, 0, 110);
    for rect in &highlights.rects {
        let left = image_rect.left() + rect.x / highlights.page_width * image_rect.width();
        let top = image_rect.top() + rect.y / highlights.page_height * image_rect.height();
        let width = (rect.w / highlights.page_width * image_rect.width()).max(1.0);
        let height = (rect.h / highlights.page_height * image_rect.height()).max(1.0);
        ui.painter().rect_filled(
            Rect::from_min_size(egui::pos2(left, top), vec2(width, height)),
            2.0,
            fill,
        );
    }
}

/// One cached viewer image texture. The identity of the decoded image (Arc
/// address, pixel size and a cheap content probe) is checked before reuse so
/// opening another picture never shows the previous one even if the allocator
/// hands back the same address and dimensions.
#[derive(Clone)]
struct ImageTexture {
    ptr: usize,
    width: usize,
    height: usize,
    probe: u64,
    handle: egui::TextureHandle,
}

/// Cheap fingerprint of a decoded image: size, a few sample pixels and the
/// `Arc` identity. O(1) per frame — the texture upload itself is not.
fn image_probe(image: &egui::ColorImage, ptr: usize) -> u64 {
    let mut probe = 0xcbf2_9ce4_8422_2325_u64;
    let mut mix = |value: u64| {
        probe ^= value;
        probe = probe.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(image.width() as u64);
    mix(image.height() as u64);
    mix(ptr as u64);
    let pixels = &image.pixels;
    for index in [0, pixels.len() / 2, pixels.len().saturating_sub(1)] {
        if let Some(pixel) = pixels.get(index) {
            mix(u32::from_le_bytes(pixel.to_array()) as u64);
        }
    }
    probe
}

/// The viewer's image texture, uploaded once per decoded image. The old path
/// called `load_texture` unconditionally every frame, allocating and freeing a
/// full-size GPU texture 60 times a second while an image was open.
fn viewer_image_texture(
    ui: &egui::Ui,
    ctx: &egui::Context,
    image: &Arc<egui::ColorImage>,
    id: &str,
) -> egui::TextureHandle {
    let key = egui::Id::new(("viewer-image-tex", id));
    let ptr = Arc::as_ptr(image) as usize;
    let probe = image_probe(image, ptr);
    if let Some(cached) = ui.data(|data| data.get_temp::<ImageTexture>(key)) {
        if cached.ptr == ptr
            && cached.width == image.width()
            && cached.height == image.height()
            && cached.probe == probe
        {
            return cached.handle;
        }
    }
    let handle = ctx.load_texture(
        format!("viewer-{id}-{}", image.width()),
        (**image).clone(),
        egui::TextureOptions::LINEAR,
    );
    ui.data_mut(|data| {
        data.insert_temp(
            key,
            ImageTexture {
                ptr,
                width: image.width(),
                height: image.height(),
                probe,
                handle: handle.clone(),
            },
        )
    });
    handle
}

fn draw_zoomable(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    image: Arc<egui::ColorImage>,
    zoom: f32,
    id: &str,
) {
    let handle = viewer_image_texture(ui, ctx, &image, id);
    let natural = handle.size_vec2();
    // At zoom 1.0 a huge image must FIT the viewport, not overflow it:
    // `fit` shrinks oversized images to the window, zoom then scales from
    // that base (so 200 % of an already-fitted photo is genuinely bigger).
    let viewport = ui.available_rect_before_wrap().size();
    let fit = if natural.x > 0.0 && natural.y > 0.0 {
        (viewport.x / natural.x)
            .min(viewport.y / natural.y)
            .min(1.0)
            .max(0.05)
    } else {
        1.0
    };
    let size = natural * (fit * zoom);
    egui::ScrollArea::both()
        .id_salt(format!("{id}-scroll"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(16.0);
            Frame::new()
                .fill(Color32::WHITE)
                .corner_radius(4.0)
                .show(ui, |ui| {
                    ui.add(egui::Image::new((handle.id(), size)));
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn ascii_search_is_case_insensitive_and_reports_offsets() {
        assert_eq!(find_matches("Hello world, hello", "hello"), vec![(0, 5), (13, 5)]);
        assert_eq!(find_matches("Hello", "WORLD"), Vec::new());
        assert_eq!(find_matches("aaa", "aa"), vec![(0, 2)]);
    }

    #[test]
    fn empty_query_or_haystack_finds_nothing() {
        assert!(find_matches("anything", "").is_empty());
        assert!(find_matches("", "query").is_empty());
        assert!(find_matches("short", "longer than text").is_empty());
    }

    #[test]
    fn cyrillic_search_folds_case() {
        assert_eq!(find_matches("Привет, МИР!", "привет"), vec![(0, 6)]);
        assert_eq!(find_matches("Привет, МИР!", "мир"), vec![(8, 3)]);
        // Ё/ё folding and a multi-word phrase.
        assert_eq!(
            find_matches("Тёплый ёжик в тумане", "ЁЖИК"),
            vec![(7, 4)]
        );
        assert_eq!(
            find_matches("Первый ряд\nвторой ряд", "ряд\nвторой"),
            vec![(7, 10)]
        );
    }

    #[test]
    fn case_expansion_keeps_original_char_offsets() {
        // 'İ' lowercases to two chars; offsets must still address the source.
        assert_eq!(find_matches("İx", "i"), vec![(0, 1)]);
        assert_eq!(find_matches("İx", "x"), vec![(1, 1)]);
    }

    #[test]
    fn search_pages_numbers_matches_across_pages() {
        let pages = texts(&["alpha beta beta", "gamma", "Beta ALPHA"]);
        let hits = search_pages(&pages, "beta");
        assert_eq!(
            hits,
            vec![
                SearchMatch { page: 0, start: 6, len: 4 },
                SearchMatch { page: 0, start: 11, len: 4 },
                SearchMatch { page: 2, start: 0, len: 4 },
            ]
        );
        let alpha = search_pages(&pages, "альфа");
        assert!(alpha.is_empty());
        let visible = search_pages(&pages, "alpha");
        assert_eq!(visible.iter().map(|hit| hit.page).collect::<Vec<_>>(), vec![0, 2]);
    }

    #[test]
    fn status_counts_matches_on_current_page_and_total() {
        let hits = search_pages(&texts(&["beta beta", "beta"]), "beta");
        assert_eq!(matches_on_page(&hits, 0), 2);
        assert_eq!(matches_on_page(&hits, 1), 1);
        assert_eq!(matches_on_page(&hits, 2), 0);
        let status_ru = search_status(Locale::Ru, &hits, Some(1), 0);
        assert!(
            status_ru.contains("найдено 2 на странице 1 / всего 3"),
            "{status_ru}"
        );
        assert!(status_ru.contains("2/3"), "{status_ru}");
        let status_en = search_status(Locale::En, &hits, Some(2), 1);
        assert!(
            status_en.contains("found 1 on page 2 / 3 total"),
            "{status_en}"
        );
        assert_eq!(search_status(Locale::Ru, &[], None, 0), "не найдено");
        assert_eq!(search_status(Locale::En, &[], None, 0), "No matches");
    }
}
