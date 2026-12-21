//! One pdfium binding per process — the whole point of this module.
//!
//! `pdfium-render` 0.9 refuses to bind twice: the second
//! `Pdfium::bind_to_library()` call returns
//! `PdfiumLibraryBindingsAlreadyInitialized`. The app hits pdfium from two
//! places — the inline page preview and the full-screen viewer — so binding
//! per document meant the viewer always lost the race against the preview and
//! showed "pdfium load: … already initialized" instead of a page (v2.0.0
//! bug report: «открывается, но страница пустая, выдаёт ошибку, что
//! библиотека рендера уже запущена»).
//!
//! The engine handle is cached in a thread-local: every pdfium call the app
//! makes happens on the UI thread, and `Pdfium` itself is not `Sync`, so a
//! process-wide `static` would need an `unsafe impl Sync` we do not want.
//!
//! Beside the engine sits a small LRU of parsed documents (`DOCS`, cap 4):
//! the inline PDF block re-renders its page whenever the width bucket or the
//! page number changes, and parsing the whole file again on every page flip
//! or zoom preset was the slow part. One entry pins one parsed PDF in pdfium
//! memory; replacing an attachment's bytes in place drops its entries through
//! [`invalidate_doc`].
//!
//! [`invalidate_doc`] also bumps a per-cid generation counter (bounded to 64
//! cids): the block keys its egui temp-store entries (bytes, texture, error)
//! on it, so a replace with identical byte length — same cache key — still
//! starts from fresh entries instead of serving the old document.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;

use pdfium_render::prelude::{Pdfium, PdfiumError};

use crate::viewer::PdfDoc;

/// How many parsed documents stay pinned. Four covers a page with a couple of
/// PDF blocks (plus the full-screen viewer) without unbounded growth.
const DOC_CACHE_CAP: usize = 4;

/// How many attachments keep an invalidation generation. Replacements are
/// rare user actions and only the UI's own temp-store keys read this, so a
/// small cap is plenty; the oldest cid is dropped once it fills.
const GENERATION_CAP: usize = 64;

/// Cache key for a parsed attachment: its clean cid plus the byte length. A
/// re-saved attachment changes the size, so the stale parse is never reused.
pub(crate) fn cache_key(cid: &str, size: usize) -> String {
    format!("{cid}:{size}")
}

/// True when a cache entry under `key` (format `"{cid}:{size}"`) belongs to
/// the attachment `cid`: replacing a document must drop every cached parse of
/// that attachment and nothing else (`doc.pdf@capsuleos` must not match
/// `doc.pdf@capsuleos-2`).
pub(crate) fn should_invalidate(key: &str, cid: &str) -> bool {
    !cid.is_empty()
        && key
            .strip_prefix(cid)
            .is_some_and(|rest| rest.starts_with(':'))
}

struct DocEntry {
    key: String,
    doc: PdfDoc,
}

/// Per-cid invalidation counter, bounded to [`GENERATION_CAP`] entries.
/// `invalidate_doc` bumps the counter so every temp-store key that embeds it
/// (in `blocks::pdf_embed`) becomes unreachable — an in-place replace with
/// identical byte length would otherwise reuse a stale texture or error.
struct GenerationTable {
    entries: HashMap<String, u64>,
    order: VecDeque<String>,
}

impl GenerationTable {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, cid: &str) -> u64 {
        self.entries.get(cid).copied().unwrap_or(0)
    }

    fn bump(&mut self, cid: &str) {
        if let Some(value) = self.entries.get_mut(cid) {
            *value = value.saturating_add(1);
            return;
        }
        while self.entries.len() >= GENERATION_CAP {
            let victim = self
                .order
                .pop_front()
                .or_else(|| self.entries.keys().next().cloned());
            match victim {
                Some(old) => {
                    self.entries.remove(&old);
                }
                None => break,
            }
        }
        self.entries.insert(cid.to_string(), 1);
        self.order.push_back(cid.to_string());
    }
}

thread_local! {
    /// Bound once per thread; the leaked box lives for the process lifetime.
    static ENGINE: Cell<Option<&'static Pdfium>> = const { Cell::new(None) };
    /// Parsed documents, most-recently-used first.
    static DOCS: RefCell<Vec<DocEntry>> = const { RefCell::new(Vec::new()) };
    /// Invalidation generation per cid; starts at 0 (never replaced).
    static GENERATIONS: RefCell<GenerationTable> = RefCell::new(GenerationTable::new());
}

/// The invalidation generation of `cid`: 0 before its first replace, +1 on
/// every [`invalidate_doc`]. Callers embed it in cache keys so a replace with
/// identical byte length still opens fresh entries.
pub(crate) fn generation(cid: &str) -> u64 {
    GENERATIONS.with(|table| table.borrow().get(cid))
}

/// Bind the pdfium shared library at `lib_path`, or return the engine already
/// bound by an earlier call. Idempotent by construction: the second caller in
/// the same process gets the same handle instead of an `AlreadyInitialized`
/// error.
pub fn engine(lib_path: &Path) -> Result<&'static Pdfium, String> {
    if let Some(bound) = ENGINE.with(|cell| cell.get()) {
        return Ok(bound);
    }
    let bindings = Pdfium::bind_to_library(lib_path).map_err(|error| match error {
        PdfiumError::LoadLibraryError(reason) => {
            format!("pdfium: cannot load {}: {reason}", lib_path.display())
        }
        // Cannot happen while this module owns the only bind, but name it
        // precisely if it ever does: the message used to be unreadable.
        PdfiumError::PdfiumLibraryBindingsAlreadyInitialized => {
            "pdfium: the renderer was already initialised in this process".to_string()
        }
        other => format!("pdfium: {other}"),
    })?;
    let engine: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
    ENGINE.with(|cell| cell.set(Some(engine)));
    Ok(engine)
}

/// True when an engine is already bound on this thread (tests / diagnostics).
pub fn is_bound() -> bool {
    ENGINE.with(|cell| cell.get().is_some())
}

/// LRU touch: move the entry whose key equals `key` to the front (most
/// recently used) and return `true`; return `false` when it was not cached.
/// Generic over the entry so the ordering is testable without a live pdfium
/// document.
fn lru_touch<T>(entries: &mut Vec<T>, key: &str, key_of: impl Fn(&T) -> &str) -> bool {
    match entries.iter().position(|entry| key_of(entry) == key) {
        Some(index) => {
            let entry = entries.remove(index);
            entries.insert(0, entry);
            true
        }
        None => false,
    }
}

/// Make sure the parsed document for `key` is cached, opening it from `bytes`
/// on a miss. Borrow discipline: the cache is never borrowed while pdfium
/// opens the file, and only immutably while a page renders.
fn ensure_doc(key: &str, lib_path: &Path, bytes: &[u8]) -> Result<(), String> {
    let hit = DOCS.with(|docs| {
        let mut docs = docs.borrow_mut();
        lru_touch(&mut docs, key, |entry| entry.key.as_str())
    });
    if hit {
        return Ok(());
    }
    let doc = PdfDoc::open(lib_path, bytes.to_vec())?;
    DOCS.with(|docs| {
        let mut docs = docs.borrow_mut();
        docs.insert(
            0,
            DocEntry {
                key: key.to_string(),
                doc,
            },
        );
        docs.truncate(DOC_CACHE_CAP);
    });
    Ok(())
}

/// Render one page through the cached document for `key`, parsing `bytes`
/// only when the cache has no entry yet. Returns the page image and the
/// document's page count.
pub(crate) fn render_page_cached(
    key: &str,
    lib_path: &Path,
    bytes: &[u8],
    page: usize,
    width: f32,
) -> Result<(egui::ColorImage, usize), String> {
    ensure_doc(key, lib_path, bytes)?;
    DOCS.with(|docs| {
        let docs = docs.borrow();
        let entry = docs
            .iter()
            .find(|entry| entry.key == key)
            .ok_or_else(|| "pdf cache: entry vanished after lookup".to_string())?;
        let pages = entry.doc.page_count();
        let image = entry.doc.render_page(page, width)?;
        Ok((image, pages))
    })
}

/// Drop cached parsed documents for an attachment whose bytes were replaced
/// in place (same cid, new content) and bump its generation so any cache key
/// built from the old generation (e.g. `blocks::pdf_embed`'s temp store) is no
/// longer read.
pub(crate) fn invalidate_doc(cid: &str) {
    if cid.is_empty() {
        return;
    }
    DOCS.with(|docs| {
        docs.borrow_mut()
            .retain(|entry| !should_invalidate(&entry.key, cid));
    });
    GENERATIONS.with(|table| table.borrow_mut().bump(cid));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_library_reports_its_path() {
        let missing = Path::new("/definitely/not/here/pdfium.so");
        // No engine was bound in this test thread, so the load is attempted.
        if is_bound() {
            return;
        }
        let error = engine(missing).expect_err("a missing library must not bind");
        assert!(
            error.contains("pdfium"),
            "error should name the engine: {error}"
        );
        assert!(!is_bound());
    }

    #[test]
    fn the_already_initialised_case_is_named() {
        // Guard against the old, unreadable message coming back: the whole bug
        // was a second bind reported as a generic render failure.
        let text = format!("{}", PdfiumError::PdfiumLibraryBindingsAlreadyInitialized);
        assert!(text.to_lowercase().contains("already"), "{text}");
    }

    #[test]
    fn cache_key_names_the_attachment_and_its_size() {
        assert_eq!(
            cache_key("scan.pdf@capsuleos", 1024),
            "scan.pdf@capsuleos:1024"
        );
        // Same attachment, new bytes → new key; same size, other file → other key.
        assert_ne!(cache_key("a", 1), cache_key("a", 2));
        assert_ne!(cache_key("a", 1), cache_key("b", 1));
    }

    #[test]
    fn invalidation_matches_exactly_one_attachment() {
        let cid = "doc@capsuleos";
        assert!(should_invalidate(&cache_key(cid, 10), cid));
        // A longer cid that merely shares the prefix is another file.
        assert!(!should_invalidate(&cache_key("doc@capsuleos-2", 10), cid));
        assert!(!should_invalidate(&cache_key("other@capsuleos", 10), cid));
        assert!(!should_invalidate(&cache_key(cid, 10), ""));
        // The retain `invalidate_doc` runs: only the replaced attachment goes.
        let mut keys = vec![
            cache_key("a@capsuleos", 5),
            cache_key("a@capsuleos-2", 5),
            cache_key("b@capsuleos", 5),
        ];
        keys.retain(|key| !should_invalidate(key, "a@capsuleos"));
        assert_eq!(
            keys,
            vec![
                cache_key("a@capsuleos-2", 5),
                cache_key("b@capsuleos", 5)
            ]
        );
    }

    #[test]
    fn lru_touch_promotes_hits_and_keeps_misses_untouched() {
        let mut keys = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert!(!lru_touch(&mut keys, "missing", |key| key.as_str()));
        assert_eq!(keys, vec!["a", "b", "c"]);
        assert!(lru_touch(&mut keys, "c", |key| key.as_str()));
        assert_eq!(keys, vec!["c", "a", "b"]);
        assert!(lru_touch(&mut keys, "b", |key| key.as_str()));
        assert_eq!(keys, vec!["b", "c", "a"]);
        assert!(lru_touch(&mut keys, "a", |key| key.as_str()));
        assert_eq!(keys, vec!["a", "b", "c"]);
    }

    #[test]
    fn an_unknown_cid_has_generation_zero() {
        assert_eq!(generation("never-replaced@capsuleos"), 0);
        assert_eq!(generation(""), 0);
    }

    #[test]
    fn invalidate_doc_bumps_the_generation() {
        let cid = "bump@capsuleos";
        assert_eq!(generation(cid), 0);
        invalidate_doc(cid);
        assert_eq!(generation(cid), 1);
        // Another attachment's counter is untouched by the replace.
        assert_eq!(generation("bump@capsuleos-2"), 0);
    }

    #[test]
    fn two_invalidations_increase_the_generation() {
        let cid = "twice@capsuleos";
        invalidate_doc(cid);
        let first = generation(cid);
        invalidate_doc(cid);
        let second = generation(cid);
        assert_eq!(first, 1);
        assert_eq!(second, 2);
        assert!(second > first, "each replace must mint a fresh generation");
    }

    #[test]
    fn the_generation_table_stays_bounded() {
        for index in 0..(GENERATION_CAP * 2) {
            invalidate_doc(&format!("cap-{index}@capsuleos"));
        }
        let len = GENERATIONS.with(|table| table.borrow().entries.len());
        assert!(
            len <= GENERATION_CAP,
            "generation table grew past its cap: {len}"
        );
        // The newest cid is still tracked after the oldest were evicted.
        assert_eq!(generation(&format!("cap-{}@capsuleos", GENERATION_CAP * 2 - 1)), 1);
    }
}
