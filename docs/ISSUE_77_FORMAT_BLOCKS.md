# Issue #77 — Document format blocks

Native editor support for more input formats, offline and pure Rust, on top of
the same `.eml` capsule model: the note stays a plain RFC 5322 file, binary
input stays a MIME attachment, and the blocks are a lossless expansion inside
`canvas_state.json`.

## Blocks

| Block | Type | Data | What it does |
|---|---|---|---|
| LaTeX formula | `math` | `{content, display}` | Typesets LaTeX natively with the vendored `latex-rust` 3.0.3 (egui 0.37). Click the formula to edit the source; live preview; parse errors fall back to the raw source with an error badge. Fractions, roots, scripts, Greek/AMS symbols, matrices, `align`, `cases`, accents, colors. |
| Embedded PDF | `pdf_embed` | `{cid, page, zoom, caption}` | Shows one page of an attached PDF inline via the shared pdfium engine (downloadable component from Integrations). Pager, 50/75/100 % zoom, click or "Open full screen" → viewer at the same page. Without pdfium the block offers the Integrations catalog instead of a dead end. |
| draw.io diagram | `drawio` | `{content, zoom, caption, source_name}` | `mxGraphModel` XML stored inline (diffable in the `.eml`). Native painter: rectangles, rounded, ellipses, rhombi, one-way arrows, orthogonal/elbow edges with waypoints, dashed strokes, fills, labels (HTML stripped, contrast-aware ink), zoom. Any failure shows the raw XML editor + Copy / Save `.drawio` + `app.diagrams.net` hint. |
| Data grid (extended) | `data_grid_view` | `{source_cid, sheet, sheet_index, rows, truncated, imported_from}` | Besides the CSV-attachment mode, grids can now carry inline `rows` (strings), a sheet label and a truncation flag. Used by XLSX/DOCX imports; editable and exportable as Markdown tables. |

## Importing documents

`Ctrl+K → Import document…` or **drag-and-drop** a file onto the window. The
extension picks the path:

| File | Result |
|---|---|
| `.pdf` | attachment + `pdf_embed` block |
| `.drawio` | `drawio` block (compressed diagrams are decoded: base64 → raw deflate → percent-decode) |
| `.docx` | native blocks: headings (styles/outlineLvl, clamped 1–3), paragraphs, lists (`•`/numbers), tables → inline-rows grids, images → attachments + image blocks, hyperlinks |
| `.xlsx` / `.xls` / `.xlsb` / `.ods` | one `data_grid_view` per sheet via `calamine`: dates through `ExcelDateTime` (1900-leap/1904 handled), sparse cells, cached formula values, cap 5000×128 rows (`truncated: true`) |
| `.csv` | attachment + CSV-backed grid |
| `.md` | blocks through the Markdown importer |

The original file remains untouched in `capsule.attachments` (the `.eml` still
opens in Word/Excel). Office attachments already in the page also get an
"Import into page" button in the attachment shelf. Re-importing the same file
replaces its previous expansion (blocks carry `source_cid` + `imported_from`)
instead of duplicating it.

## Hot-path notes

- PDF: parsed documents are cached per thread in `pdf.rs` (LRU, cap 4), page
  textures in egui temp store (one current page per attachment), failures are
  negatively cached so a corrupt file is not re-parsed every frame.
- LaTeX: parsed shape cache keyed by source/size/ppp/ink, oldest-entry eviction.
- draw.io: parsed diagram cache keyed by content hash; parse errors cached too.
- Grids: CSV parse cache and inline-rows cache keyed by block id + rows hash.
- Attachment `size` (and a per-cid generation bumped on replace) is part of the
  cache keys, so replacing a file under the same cid invalidates cleanly.
- drawio/grid textures no longer use scope-relative egui ids; image block
  textures are downscaled to 1600 px like previews.

## Dependencies

- `native/vendor/latex-rust` — vendored 3.0.3 (MIT OR Apache-2.0, STIX Two Math
  OFL). Two lines differ from crates.io: `egui`/`epaint` pins `=0.36.2` →
  `=0.37.0`. No source changes.
- `roxmltree 0.21`, `zip 9`, `calamine 0.40` — all pure Rust and already in the
  dependency tree (or a pure-Rust leaf). No C, no runtime network.

## Known limits (honest)

- DOCX: headers/footers/footnotes/comments, text boxes, EMF/WMF/SVG/TIFF and
  externally linked images are skipped; numbering overrides and non-decimal
  formats fall back to bullets/simple counters.
- XLSX: chart sheets skipped, merged cells not expanded, formulas only as
  cached values (never turned into JS formulas), rows/cols capped.
- draw.io: first diagram page only, no stencils/bitmaps/gradients/curves,
  arrows approximated, edges not routed around obstacles; edit via raw XML.
- PDF: needs the pdfium component for rendering; without it the block explains
  where to install it.
- Inline `$…$` math inside paragraphs and PPTX/ODT/EPUB import are follow-ups
  (see roadmap notes in the PR).
