# Known limitations

Honest list of what CapsuleCraft does **not** do yet. Updated as features land — if a
limitation below is fixed, it gets removed instead of being quietly forgotten.

_Last updated: 2026-12-22 (v2.14.0)_

## Page hierarchy

- Siblings are sorted alphabetically; there is no manual drag-to-reorder and no
  persisted `order` field. Renaming a page can move it within its parent.
- The parent link is a custom `X-Capsule-Page-Parent` MIME header. It is a valid
  `X-` header and survives our own round-trip, but external mail clients ignore
  it (they only see `In-Reply-To` / `References`).
- Page hierarchy is deliberately separate from mail threading: sub-pages do not
  appear in the Thread view, and replies do not become sub-pages.
- Deleting a page never cascades — children are promoted to roots. Moving a page
  between vaults (or copying a subtree) is not implemented.
- Reparenting rejects cycles in the engine and hides descendants from the parent
  picker, but existing hand-edited `.eml` files can still contain a cycle; the
  sidebar then promotes one page to a root instead of hiding the branch.

## Planning & tasks

- Gantt has no drag-and-drop of bars, no zoom and no rescheduling by dragging;
  dates are edited in the table below the chart.
- Dates are local calendar days (`YYYY-MM-DD`), not instants: there is no time
  of day or timezone. Recurring tasks (`repeat`: daily / weekly / monthly /
  yearly) roll forward to the next due day when completed, and reminders
  (`remindDaysBefore`, default 1 day, can be turned off; `snoozeUntil`) exist
  since v2.13.0. Reminders are an in-app Planning banner plus `VALARM` in
  exported ICS only — there are no background/OS notifications, custom RRULE
  patterns or arbitrary snooze durations.
- ICS export is a VTODO handoff (with `VALARM` reminders for open dated tasks) —
  no attendees or timezone block, and recurring tasks are not exported as
  `RRULE`; there is no ICS import yet.
- Status model is `todo / doing / done`; no custom columns, WIP limits or swimlanes.
- Completing a blocked task is not prevented — the UI warns, but the action is
  allowed (a warning, not a hard gate).
- Task filters are session-only: there are no saved views, named lists or
  persisted filter sets yet. A reload returns to the unfiltered planning view.
- Filtering is deliberately simple: case-insensitive substring search, one
  status / priority / capsule / tag at a time, and fixed due buckets
  (`overdue`, `today`, next 7 days, no date). No fuzzy search, boolean
  operators, custom date ranges or multi-select facets.
- Quick-add clears the active filters on purpose; without that, a task added to
  Inbox while filtering another capsule would look like a lost write.

## Editor & data

- Data tables (`data_grid_view`) are either CSV-attachment-backed or carry
  inline `rows` in the block JSON (from XLSX/XLS/XLSB/ODS sheets and DOCX
  tables; `sheet`, `sheet_index`, `truncated`, `imported_from`, `source_cid`).
  Inline tables edit back into JSON; CSV grids edit the attachment. CSV parsing
  is deliberately simple (comma split: no quoted fields, no embedded commas or
  newlines). There is no arbitrary JSON-table file import and no clipboard
  paste; a grid without a matching attachment or inline `rows` shows a
  missing-source notice.
- Spreadsheet import caps each sheet at **5000 rows × 128 columns** and sets
  `truncated: true` when a sheet is cut; DOCX tables use the same 5000×128 cap
  but do not set the flag. Chart/dialog and empty sheets are skipped, merged
  XLSX cells are not expanded, and spreadsheet formulas are imported only as
  their cached values, never as live formulas. The original file stays
  untouched in `capsule.attachments`; re-importing the same file replaces its
  previous expansion (matched by `imported_from` + `source_cid`) instead of
  duplicating it.
- Document blocks (v2.14.0):
  - **Math (`math`)** typesets LaTeX natively with the vendored `latex-rust`
    3.0.3 (egui 0.37): fractions, roots, scripts, Greek/AMS symbols, matrices,
    `align`, `cases`, accents and colours. Click to edit the source with live
    preview. It is block-level only (no inline `$…$` in paragraphs); a parse
    error, or source over 4096 characters, falls back to the raw source with an
    error badge (the shown fallback is capped at 300 characters). This is a
    LaTeX subset, not a full TeX engine.
  - **Embedded PDF (`pdf_embed`)** needs the **pdfium component** to render a
    page; without it the block says so and offers the Integrations catalog
    instead of a dead end. It shows one page with pager, 50/75/100 % zoom
    presets and click-through to the full-screen viewer at the same page, and
    pins at most one rendered page texture per attachment. There is no text
    selection, search or printing; PDF import creates this page-card block, not
    editable text.
  - **draw.io (`drawio`)** stores `mxGraphModel` XML inline and paints it
    natively on the first diagram page only: rectangles, rounded rectangles,
    ellipses, rhombi, one-way arrows, orthogonal edges with waypoints, dashed
    strokes, fills, contrast-aware labels (HTML stripped) and 50–200 % zoom.
    Compressed `.drawio` payloads are decoded. Stencils, bitmaps, gradients,
    curves and obstacle-avoiding edge routing are not supported, and there is
    no native node/edge creation or editing — geometry is edited only through
    the raw XML box. Any parse failure falls back to that editable raw XML box
    with Copy / Save `.drawio` and an app.diagrams.net hint; content over
    512 KiB is a bounded read-only preview, and decode refuses files over
    16 MiB.
  - **DOCX** becomes native blocks (headings, paragraphs, lists, tables as
    inline-row grids, embedded images as attachments + image blocks,
    hyperlinks). Headers/footers/footnotes/comments, text boxes,
    EMF/WMF/SVG/TIFF and externally linked images are skipped; numbering
    overrides and non-decimal formats fall back to bullets/simple counters.
    Embedded DOCX media is capped at 8 MiB per image, 64 images and 64 MiB
    total per document.
  - **XLSX / XLS / XLSB / ODS** become one editable data table per sheet.
    **PPTX, ODT and EPUB are not imported yet.**
  - One **“Import document…”** command (Ctrl+K) and drag-and-drop route `.pdf`,
    `.drawio`, `.docx`, `.xlsx`/`.xls`/`.xlsb`/`.ods`, `.csv` and `.md`; files
    over 32 MiB are refused before reading.
- Whiteboards/canvas store a flat node list (`rectangle`, `rounded`, `diamond`,
  `sticky`, `text`, `image`, `page`, `ink`) plus `arrow` connectors. The native
  board has undo, marquee multi-select, grid snapping and freehand ink; there is
  no grouping or connection routing.
- Code blocks execute JavaScript through the embedded boa engine and validate /
  pretty-print JSON; Python, Rust, TypeScript and SQL selectors are honest
  syntax labels, not execution environments.
- Grid formula cells evaluate one expression per cell (`=SUM(A1:A5)`,
  `=AVG`, `=MIN`, `=MAX`, `=COUNT`, arithmetic, nested refs). There is no
  cross-cell dependency graph: a cell resolves against the values committed
  in the previous frame, and mutually recursive cells stop after 8 levels.
- Undo (`PageSnapshot`) covers only subject, tags, status and blocks; attachment
  changes and canvas edits are not captured, so Ctrl+Z after those can miss.
- New capsules have no default tags or demo body; the subject falls back to a
  localized "New capsule" until you rename it.

## Integrations (local AI, v1.12.0)

- **OCR, voice notes and page lock (v2.13.0).** `Ctrl+Shift+O` (or dropping an
  image) OCRs into the open page; without the local OCR component the
  Integrations catalog opens instead of pretending. `Ctrl+Shift+V` records a
  16-bit mono WAV voice note into today's page (recording caps at 600 s) and
  auto-transcribes only when a Whisper model is installed — without one the
  audio stays audio and the app says so. Page lock encrypts a page to
  `.eml.asc` (OpenPGP AES-256) only after a decrypt round-trip check, and
  unlocking moves it back; there is no keyring or folder-at-rest encryption.
- **Downloads do not resume.** A 1.75 GB OCR model that fails at 90 % starts
  over. Component sizes are known up front, so the catalog shows what you are
  committing to before the download starts.
- **OCR speed is CPU-honest.** Xiaomi-OCR-0 (0.8B) runs on the mistral.rs CPU
  engine: a few seconds for a receipt on a modern laptop, noticeably slower on
  old hardware. There is no GPU path in v1.12 (mistral.rs supports CUDA/Metal,
  but the component is built CPU-only to stay dependency-free).
- **The OCR engine is pinned to mistral.rs 0.9.5** and ships per release as
  `mistralrs-engine-*.tar.gz`. It does not auto-update; a new engine lands
  with the next release that bumps the component.
- **whisper models are fp32 safetensors** (tiny 151 MB / base 290 MB / small
  967 MB) running on CPU in-process. Transcription of a long recording blocks
  that one job (not the UI); there is no streaming or word-level timing yet,
  and the transcript lands as plain text. Since v2.1.0 the decoded language
  follows the app locale (ru in a Russian UI, en in an English one) — there is
  no per-recording language switch and no auto-detect.
- **TTS voices are piper-medium quality** (Ирина / Дмитрий / Amy): clear,
  slightly robotic. Speed is fixed at 1.0 in the UI; speaker id and rate are
  constants in code. Since v2.1.0 the voice follows the page script (Cyrillic →
  Russian, Latin → English). sherpa-onnx (the TTS runtime) and pdfium (the PDF
  renderer) are the only non-Rust pieces — both are runtime libraries loaded on
  demand, not inference engines; the OCR/STT inference itself is pure Rust.
- **Custom model folders are validated, not converted** (v2.1.0): a directory
  must already hold `config.json` + `model.safetensors` (whisper / OCR) or any
  `.onnx` + `tokens.txt` (piper voice). The app does not convert, quantize or
  download on your behalf, and a moved folder falls back to the catalog
  silently — Integrations shows the path in red when it stops validating.
- **The OCR engine process stays alive** after the first recognition (it holds
  ~2 GB of RAM with the model loaded) and exits with the app. There is no
  "stop engine" button yet; changing the custom OCR model folder does restart
  it.
- **Viewer scope**: the PDF viewer and `pdf_embed` block need pdfium. The viewer
  has page navigation, zoom and "recognize this page" (v2.1.0); `pdf_embed` has
  a pager, 50/75/100 % zoom and click-through. Neither has text selection,
  search or printing, and the image viewer has no rotation or crop.

## Architecture / product

- Multi-user access and RBAC remain roadmap items. Per-page OpenPGP encryption
  exists — export (`passphrase .eml.asc`, v1.9.0) and in-vault page lock (since
  v2.13.0) — but there is no keyring integration, no per-user public-key
  workflow and no encryption-at-rest for the vault folder itself.
- Native audio playback decodes WAV/MP3/OGG/FLAC through rodio's built-in
  decoders; browser-recorded webm/opus notes are reported as not decodable
  instead of playing silence. Seeking and volume arrived in v1.11.0; there is
  no waveform scrub yet.
- The native JS engine (boa) executes pure computation only: a console shim
  captures `log/warn/error`, but there are no timers, no `fetch`, no filesystem
  access and no shared state between runs.
- No plugin API, webhooks or external API yet. Extensibility is limited to the
  `.eml` file format and the built-in `boa` JS engine.
- Cross-device sync is a two-way **folder merge** (v2.9.0, `native/src/sync.rs`):
  point CapsuleCraft at a folder another service mirrors (Syncthing, Dropbox,
  Nextcloud, a USB drive) and it merges both sides. There is no built-in cloud
  transport, no conflict UI beyond last-writer-wins by mtime and no mobile
  client yet (Android scaffold only).
- The "Co-Thinker" is a deterministic heuristic engine, not an LLM. It quotes
  real capsule content and refuses to invent numbers, but it cannot reason
  beyond its rule set.
- Imported email HTML is parsed with a small dependency-free tag reader, not a
  full HTML5 parser: deeply nested layouts, tables used for design, CSS
  positioning, images and scripts are dropped or flattened into fewer blocks.
- Import covers `.eml` files and vault ZIPs, plus v2.14.0 document expansion
  for PDF, draw.io, DOCX, XLSX/XLS/XLSB/ODS, CSV and Markdown; there is no
  Evernote, Notion, PPTX, ODT or EPUB importer. Folder watching is best-effort
  and desktop-only; the fallback is the manual Reload button.
- Export is Markdown-only (one page or the whole vault; math, draw.io and grid
  blocks have Markdown forms). There is no PDF, HTML or DOCX export/round-trip;
  ICS export covers planning tasks only.
- Imported quote blocks carry an empty title by design (no language assumption);
  the exported dashboard labels them "Quote".

## Native egui prototype

The `native/` crate is the native egui shell over the `.eml` folder (Cargo still
labels the package a prototype; the legacy web engine was removed in v2.9.0).
It is honest about what it does not do yet:

- **Audio playback covers WAV/MP3/OGG/FLAC** (rodio decoders); seeking and
  volume exist since v1.11.0, with no waveform scrub yet. Browser MediaRecorder
  webm/opus attachments show an honest "attach mp3/wav/ogg/flac instead" note.
- **Code blocks execute JavaScript (boa) and validate/pretty-print JSON** in the
  native shell; the source of truth is still the `.eml`, and other language
  selectors remain honest syntax labels.
- **Folder watching is debounced and best-effort.** The native shell polls the
  watcher once per frame and waits for unsaved edits to flush before reloading;
  on network shares or filesystems without change notifications it falls back to
  the manual **Reload** button.
- **Search index is rebuilt on save and on navigation**, not incrementally while
  typing. On a very large vault the first search after a bulk import can pause.
- **Links are title-based.** A `[[link]]` matches a page subject (case- and
  whitespace-insensitive) or an explicit `[[<message-id>]]`. Renaming a page
  rewrites title links across the vault, but a link written as a Message-ID keeps
  pointing at the same page (that is the point) and is not rewritten.
- **Backlinks are computed on navigation**, not per keystroke, so a page shows
  the backlinks it had when you opened it.
- **Imported email is read-only.** The native shell renders `text/plain` /
  `text/html` text (tags stripped; CSS, layout tables, images and scripts
  dropped) and never rewrites a file it did not create.
- **Unsupported blocks are preserved, not edited**: they stay in
  `canvas_state.json` and render as a read-only preserved placeholder in the
  native shell (the removed web fallback no longer exists).
- **`--snapshot` is a developer command**: it writes one PNG and exits; it is not
  a live screencast.
