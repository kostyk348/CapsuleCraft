# CapsuleCraft Studio Roadmap — UX, project surface, hot paths

Status: living document, opened 2026-12-21 after issue #77 / v2.14.0.
The audit below was written against `main` at v2.13.0 + the #77 branch and cites
`file:line` at that commit; line numbers drift as the code moves — use the named
functions and file paths as the anchor.

## What already shipped with v2.14.0 (issue #77)

- Native format blocks: `math` (LaTeX via vendored `latex-rust` 3.0.3),
  `pdf_embed` (pdfium page card), `drawio` (mxGraphModel renderer), extended
  `data_grid_view` with inline `rows`/`sheet`/`truncated`; DOCX and
  XLSX/XLS/XLSB/ODS importers; CSV/Markdown routing.
- Entry points: Ctrl+K "Import document…", drag-and-drop of documents onto the
  window (A1), "Import into page" on office attachments in the shelf.
- Hot-path: pdfium path cached (C3 part 1), parsed-PDF LRU, bounded page
  textures + negative error cache, LaTeX shape cache, drawio parse cache (and
  error cache), grid CSV + inline-rows cache with single clone (A6 part 1),
  image texture key fixed + 1600 px downscale, viewer image texture cache.
- Review fixes: UTF-8 slicing panics in drawio, DOCX image cid resolution +
  source-scoped media cids, XLSX zip-bomb pre-check, 32 MiB import cap,
  emptiness-before-replace on re-import, idempotent generation invalidation.
- Docs: `docs/ISSUE_77_FORMAT_BLOCKS.md`; CHANGELOG 2.14.0; FAQ Q9/Q10;
  onboarding step 13.

The tables below keep the original audit text; shipped items are marked ✅/🟡.

---

## 0. One-paragraph verdict

CapsuleCraft today is a very capable **personal knowledge + planning tool** with an unusually
deep offline stack (encrypted pages, IMAP, MCP, local AI, canvas, LaTeX, docx/xlsx import).
It is **not yet a "studio"**: there is no project workspace view, no multi-pane working area,
no way to act on a project beyond "index it" (and the verifier that exists is unreachable),
no PDF/HTML export, no inline math, no diagram editing, and the document formats stop at
docx/xlsx/pdf/drawio/csv/md. The frame loop is also doing a surprising amount of per-frame
work that is recomputed from scratch (tree, word counts, a filesystem walk for pdfium, `stat`
for the edited hint, a full planning scan when Planning is open, a full JSON deep-clone of
every block in the open page), and it is **unconditionally repainting 5×/s while idle** so that
work runs forever. Fixing that is cheap relative to the UX gains it unlocks (most phase-C
items are hours, not days).

---

## 1. What exists today (the "project management" surface, verified)

### 1.1 Project vaults ("Project Knowledge Engine" — PKE)

| Capability | Where | Status |
|---|---|---|
| Turn a source folder into a `.capsule/` vault | `project_parser::ingest_project` (`project_parser.rs:861`) | Shipped |
| Incremental cache (FNV-1a + mtime + size, `.index_state.json`) | `project_parser.rs:70-96, 875-891`; `compute_fast_hash` `:97` | Shipped |
| 8-language signature/docstring parser + Markdown docs | `parse_source_file` `:541`, `parse_markdown_file` `:395`, `is_doc_file` `:354` | Shipped (line-based heuristics) |
| `.capsule/index.eml`, `tasks_todo.eml`, `subsystems/`, `modules/`, `docs/` | `ingest_project` `:861-1176` | Shipped |
| Orphan cleanup on re-scan | `IngestSummary.capsules_removed` (`:128-140`), reported in toasts | Shipped |
| Zero-loss re-sync (user blocks/tags/status/canvas preserved) | `extract_user_state` `:1182`, `write_capsule_preserving` `:1240` | Shipped |
| Agent skills + marker injection (AGENTS.md / CLAUDE.md / GEMINI.md, `.agents/skills/...`) | `project_skill.rs` (193 lines) | Shipped |
| "Open project as vault…" (folder picker → ingest → switch vault → toast) | `main.rs:2270-2297` | Shipped, **synchronous on UI thread** |
| Sidebar "sync project" button when vault is `.capsule` | `views/sidebar/mod.rs:264, 320-352`; `vault::is_project_vault` `vault.rs:348` | Shipped |
| Project-aware vault naming/badge | `vault::get_vault_display_info` `vault.rs:353-365` | Shipped |
| MCP tools: `project_overview`, `capsule_{list,read,search,create,reply,patch,backlinks,related,tasks}` | `mcp.rs:62-331, 558-571` | Shipped |
| Integrity verifier (MIME envelope, wiki-link resolution, parent cycles, task consistency) | `project_verify::verify_project_vault` `project_verify.rs:70`; CLI printer `:197` | **Computable but not reachable**: no palette command, no view, and `main()` ignores `launch.verify_project` (`main.rs:90-157`), so `--verify-project` and `--ingest-project` (`cli.rs:50-53, 134-138`) are dead flags |
| Project dashboard / metric view / "what changed since last index" UI | — | **Does not exist**; only `index.eml` as a page |

### 1.2 Planning / tasks

- 4 modes: Agenda, Kanban, Gantt, Calendar (`views/planning_view.rs:41-62, 145-152`).
- Tasks are aggregated from `todo_list` blocks in **any** page (`planning_view.rs:360-371`,
  `planning.rs`), so the PKE `tasks_todo.eml` checklist joins the same board.
- Priorities, statuses, due dates, blockers (cycle-protected), **recurrence**
  (daily/weekly/monthly/yearly) and **snooze** are in `planning.rs:29-33, 81-98` and
  `planning_view.rs:913-914, 351-353` — despite `LIMITATIONS.md:27-29` still saying there is no
  recurrence and no alarms.
- ICS export is VTODO + VALARM (`planning.rs:944-1045`, `BEGIN:VALARM` at `:1022`).
- Filters, mode, month/year, focus day live in in-memory `PlanningState`
  (`planning_view.rs:41-62`); there are no persisted views/saved filters. `ui_state.rs:99`
  stores only plain-text `saved_searches` (sidebar search strings).
- Shared task logic is UI-free and tested in `planning.rs` (`filter_tasks:488`,
  `task_stats:652`, `build_ics:944`).

### 1.3 PKM engine (personal side)

Pages with `X-Capsule-Page-Parent` hierarchy + DnD re-parenting (`docs/NATIVE_HIERARCHY_DND.md`,
`sidebar/dnd.rs`, `sidebar/tree.rs:18`), `[[wiki links]]` + backlinks + "related by meaning"
(`links.rs`, `search.rs`), BM25 search, block editor (13 block kinds, `blocks/mod.rs:300-330`),
slash menu, transform/move/duplicate, templates for meeting/todo/journal/Hobonichi day/week/
month/year/evening/future-letter/person (`main.rs:270-346, 1645-1720`), canvas per page
(`page-canvas.json`, `document_view.rs:375-440`), inbox capture, remind banner, lock/encrypt
(`.eml.asc`), threads, MIME inspector, mail preview, graph with 3 LOD levels and background
Barnes–Hut (`views/graph/`), Co-Thinker, OCR/STT/TTS components, IMAP sync, folder sync,
Obsidian importer, Markdown export, snapshot CLI, 8 themes, onboarding, FAQ.

### 1.4 Issue #77 surface (new)

- Block kinds `math` (LaTeX → shapes), `pdf_embed` (pdfium inline page), `drawio` (native XML
  render) — `blocks/mod.rs:209-215, 274-291`, dispatch `blocks/mod.rs:1480-1487`.
- Importers: `importers/office.rs` docx (zip+roxmltree) / xlsx (calamine), inline grid rows
  (`data.rows`), attachments preserved; `document_kind` = pdf/drawio/docx/xlsx/csv/md
  (`office.rs:37-52`).
- Command palette "Import document…" (`views/palette.rs:287-309`, `main.rs:2737-2773, 2775-2892`).
- Export: markdown for math (`$$…$$` / `$…$`), drawio fenced XML, inline grid tables
  (`export.rs:153-360`).
- Hot-path caches added: LaTeX shape cache (`blocks/math.rs:33, 86-121`), drawio parse cache
  (`blocks/drawio.rs:816-840`), pdfium doc cache (`pdf.rs:32, 128`), CSV table cache
  (`blocks/grid.rs:57`).

---

## 2. What is missing versus a "studio"

| Studio capability | Today | Gap severity |
|---|---|---|
| Project workspace view (overview, modules, doc registry, tech debt, activity) | Only `index.eml` page | **High** — the PKE produces structured data, the UI exposes none of it as a workspace |
| Project actions (verify, re-index from UI, "changed since last index", open source folder) | re-index button only; verify exists but unreachable | **High** |
| Multi-pane / split / tabs (work on two documents at once) | one central panel, one view | **High** — "work on every document in every possible way" implies side-by-side |
| Document format breadth (pptx, odt/ods, rtf, epub, html, bib) | pdf, drawio, docx, xlsx, csv, md | Medium-High (ods/xls are already free via calamine) |
| Output/export (PDF, HTML, DOCX round-trip) | Markdown only (`export.rs:17,74`); onboarding already *claims* PDF export (`i18n.rs:591`) | **High** (trust issue too) |
| Inline math in prose | block-only (`blocks/mod.rs:1209-1226` layouter has no `$`) | Medium — #77 review item |
| Diagram editing | render + raw XML fallback; no create/move | Medium |
| Saved planning views/lenses | session-only `PlanningState` | Medium (`LIMITATIONS.md:31-34` admits) |
| Time-of-day scheduling, VEVENT, ICS import | VTODO+VALARM export only (`planning.rs:944`) | Medium |
| Undo coverage for attachments/canvas | `PageSnapshot` = subject/tags/status/blocks only (`main.rs:250-265`) | Medium |
| Bulk ops / multi-select / page context menu | none in sidebar (`sidebar/tree.rs:41-46`); marquee only on canvas (`blocks/canvas.rs:373-378`) | Medium |
| Cross-vault page move / subtree copy | none (`LIMITATIONS.md:17-18`) | Medium |
| Template manager (user templates as data) | hardcoded `PageTemplate` enum (`main.rs:270-283`) | Medium |
| Local git awareness | none | Medium |
| Plugin/script surface | boa JS engine exists (`js_engine.rs`), no hooks | Low-Medium |
| PDF tooling: selection/search/print | none (`viewer.rs:220-235, 324-341`) | Medium |
| Encryption at rest for the folder, keyring | not present (`LIMITATIONS.md:97-100`) | Low (by design for now) |
| Multi-user / collaboration | out of philosophy | n/a |

---

## 3. Top 10 UI/UX friction points (substantiated)

Ordered by user-visible pain × how cheap the fix is.

**U1. Dropping a document on the window silently does nothing (#77's biggest gap).**
`capture::classify_drop` only knows `.eml`, `.eml.asc`/`.asc` and image extensions
(`capture.rs:20-38`); everything else is `DropKind::Other`, and `import_paths` counts it as
"skipped" (`main.rs:2980-2983`) — so dropping a `.pdf`, `.docx`, `.xlsx` or `.drawio` shows
"attach failed" even though the app can now import all of them through Ctrl+K
(`main.rs:2737-2773`). Worse, an image drop *replaces* the flow with OCR (`main.rs:2967-2978`),
not attach. Acceptance-level fix is ~1 day (see A1).

**U2. Project indexing and document import freeze the UI.**
`open_project_dialog` calls `project_parser::ingest_project` inline (`main.rs:2281`), as does
the sidebar sync button (`main.rs:2306`); "Import document…" does `fs::read` + full parse inline
(`main.rs:2751-2755`). There is no progress indicator and no cancel; the window is unresponsive
for the duration. The codebase already has the right pattern for this (IMAP offloaded to a
thread with a channel, `main.rs:4651-4661`). This directly hurts the "studio" story: opening a
real repo or a 20 MB xlsx looks like a hang.

**U3. The sidebar page tree has no context menu — only the graph does.**
`secondary_clicked`/`context_menu` appear only in `views/graph/mod.rs:472-521`. Sidebar rows
are plain `click_and_drag` (`sidebar/tree.rs:41-46`), so rename/duplicate/pin/delete/export/
copy-link on a page requires selecting it and knowing a shortcut or palette command. For a
vault that is the primary navigation surface this is the daily paper-cut.

**U4. Undo ignores attachments and canvas edits.**
`PageSnapshot` is `{subject, tags, status, blocks}` (`main.rs:250-265`). Attaching a PDF or
image mutates `capsule.attachments` (`document_view.rs:637-660`, `:407-423`) and canvas edits
write `capsule.page_canvas` (`document_view.rs:394-396`) — neither is captured, so Ctrl+Z after
"delete attachment" or after a canvas stroke does something else (or nothing) and can lose work.

**U5. Export promises don't match reality; limitations doc is 10 releases stale.**
Onboarding text: "Export: Markdown, the whole vault and **printable PDFs**" (`i18n.rs:591`) —
there is no PDF export anywhere (`export.rs` exposes only `page_markdown:17` and
`export_vault_markdown:74`; `grep` for pdf export is empty). `LIMITATIONS.md` says "Last updated
2026-11-01 (v1.12.0)" (`:6`) against crate version 2.13.0 (`native/Cargo.toml:3`), claims there
is no recurrence (`:27-29` — `planning.rs:29-33`), no alarms (`:29` — `planning.rs:1022` emits
VALARM), no seeking/volume (`:135-136` — README:150-152 and player code exist), no grid JSON
(`:44` — #77 added it). `docs/NATIVE_MAIN_DECOMPOSITION.md:162` claims `main.rs` is 1801 lines
(it is 5115), and still names `views/sidebar_view.rs` which no longer exists. For an app whose
selling point is honesty, this is the most expensive kind of friction.

**U6. Bilingual app with hard-coded English strings in user-visible paths.**
`main.rs:2038, 2058` ("Saved HH:MM:SS"), `:2092` ("New page"), `:2285-2293` and `:2310-2318`
("Project … synchronized: N modules …", "Error indexing project: …"). The i18n purism test only
asserts that *English* strings contain no Cyrillic (`i18n.rs:1043`) — it cannot catch English
leaking into the Russian UI. A ru-locale user sees English on every save in the titlebar.

**U7. Dead flags / unreachable features (`--verify-project`, `--ingest-project`).**
`cli.rs:50-53` documents both; `cli.rs:134-138` parses them; `main()` never branches on them
(`main.rs:90-157`). `project_verify::run_cli` (`project_verify.rs:197`) is written and tested
but unreachable. A user following `--help` gets a normal app launch and no verification.

**U8. Planning state is amnesic and quick-add wipes the user's filters.**
`PlanningState` is in-memory only (`planning_view.rs:41-62`); filters, mode and focus day reset
on restart, and adding a task clears active filters by design (`LIMITATIONS.md:39-40`). Working
"by project" or "by priority" means re-applying the same lens every session.

**U9. No multi-select or bulk action outside the canvas; no cross-vault move.**
Only the canvas has marquee selection (`blocks/canvas.rs:373-378`); the sidebar/planning lists
have no shift-click/multi-select. Moving a page between vaults or copying a subtree is absent
(`LIMITATIONS.md:17-18`). Combined with U3, every page operation is one-page-at-a-time.

**U10. PDF (viewer and #77 embed) has no text selection, search or print.**
`viewer.rs` handles pages and zoom only (`:220-235`, `:324-341`); `LIMITATIONS.md:91-93` admits
the viewer has no selection/search/printing. Since #77 makes PDFs first-class inline content,
"read a paper and quote a sentence" is still impossible inside the studio.

**Bonus friction (cheap, worth an issue):** the only `Import document…` destination is the end
of the currently open page (`main.rs:2879`, `:2930`), and with no page selected it just toasts
"No page for import" (`main.rs:2738-2741`) — no "import as new page", no insertion at the
cursor. Also the #77 PDF embed block with no pdfium dead-ends into Integrations — honest, but
there is no one-click "install engine" path inside the block.

---

## 4. Hot-path audit

### 4.1 Per-frame work in `NativeApp::frame_ui` and below

`frame_ui` is `main.rs:3240-4374`. Per frame, unconditionally:

| # | Work | Location | Cost |
|---|---|---|---|
| F1 | `PageTree::build(&capsules)` — builds `HashMap<&str,usize>`, `parents` Vec, `BTreeMap` children, sorts each bucket with `to_lowercase()` per comparator call | `main.rs:3644` → `vault.rs:379-418` | O(n log n), many allocs; for 10k pages → ms-scale, every frame |
| F2 | `vault_words()` — `split_whitespace().count()` over **every page's full text**; `vault_threads()` another O(n) pass | `main.rs:3754` → `main.rs:1581-1595` | O(vault bytes) per frame, purely for a sidebar footer number |
| F3 | `components.lib_path(PdfEngine, "pdfium")` — mutex lock + `is_installed` map lookup + `resolve_lib` → `find_file` **`fs::read_dir` recursion** | `main.rs:3864-3866` → `components.rs:624-629`, `:314-339` | 1+ syscalls + directory walk per frame |
| F4 | `page_edited_hint(index)` — `fs::metadata` on the .eml **up to 3×** per frame (once for the "now" branch, twice for the absolute stamp) plus `chrono::Local` formatting | `main.rs:3844` → `main.rs:1608-1641` | 1–3 `stat` syscalls + 2 heap Strings per frame |
| F5 | `current_link_context()` — clones `backlinks`, resolves each outgoing `[[link]]` by **linear scan** over `link_index` (twice: id then subject) | `main.rs:3647` → `main.rs:1354-1397` | O(outgoing × pages) per frame |
| F6 | Unconditional `ctx.request_repaint_after(200 ms)` at the **end of every frame** | `main.rs:4373` | 5 redraws/s while idle → F1–F5, F7–F9 all run forever on a static screen |
| F7 | `poll_ai_jobs` — before checking whether any job exists, walks every capsule × attachments calling `stt.take_finished(cid)` | `main.rs:4093` → `main.rs:1133-1145` | O(pages × attachments) per frame |
| F8 | `persist_session` — clones the selected page's `message_id` and `view` string each frame | `main.rs:4370` → `main.rs:4621-4634` | cheap, but avoidable |
| F9 | Window-title lookup — linear `.find` over capsules + String compare | `main.rs:3604-3642` | O(n) per frame |

**Only when the Page view is open** (`document_view.rs:126-...`):

| # | Work | Location | Cost |
|---|---|---|---|
| F10 | **Every block deep-cloned per frame**: `let mut block = capsule.blocks[index].clone()`, drawn, written back if changed | `document_view.rs:445-466`, write-back `:483-486` | For a 300-block DOCX import that is 300 serde_json deep clones/frame — this is the #1 document-view cost and it scales with page size × 5 fps |
| F11 | No virtualization: all blocks drawn in one `ScrollArea` (no `show_rows`/`show_viewport` anywhere in `native/src`) | `document_view.rs:162, 445` | Off-screen blocks still laid out |
| F12 | Imported-sheet grids: `inline_rows(block)` rebuilds `Vec<Vec<String>>` from JSON, then `inline.clone()` and a `table.clone()` snapshot — **3 full table copies per frame**, then `js_engine::eval_formula` (boa) per formula cell | `blocks/grid.rs:212, 272, 319, 350`; `inline_rows` `:139-150`; CSV cache at `:57` has no inline-row analogue | A 5000×N sheet from XLSX import is copied 3× per frame |
| F13 | Math: cache is global with `map.clear()` at 64 entries; a page with >64 formulas (or editing session) thrashes | `blocks/math.rs:33, 118-119` | minor; acceptable |
| F14 | `edited_hint` String pair built each frame (see F4) | `main.rs:3844` | minor |

**Only when Planning is open** (`planning_view.rs:101-...`):

| # | Work | Location | Cost |
|---|---|---|---|
| F15 | `collect(vault)` walks **every capsule's blocks**, building `PlannedTask`s with Strings; then `filter_tasks` clones the visible set and `task_stats` walks all tasks — every frame | `planning_view.rs:110-112`, `collect` `:360-371`; `planning.rs:488, 652` | O(all blocks in vault) per frame, no revision cache |

**Only when Graph is open**:

| # | Work | Location | Cost |
|---|---|---|---|
| F16 | `vault_signature` re-hashes every capsule's ids/parents/refs each frame to decide cache validity | `views/graph/mod.rs:135` → `:76-92` | O(n) per frame; graph rebuild itself is already cached |

**Sidebar (open, not in Zen)**:

| # | Work | Location | Cost |
|---|---|---|---|
| F17 | `subfolder_ids`: for every capsule does `tree.children_of(Some(idx))` (allocates a Vec) and `tree.roots().contains(&idx)` (linear over roots) | `sidebar/mod.rs:266-269` | O(n × roots) + O(n) allocs per frame |
| F18 | Pinned ids → `vault.capsules.iter().position(...)` per pin; recents likewise | `sidebar/mod.rs:452-461`, `:543-559` | O(pins × n) per frame |
| F19 | With a non-empty search query: `index.rank(search)` + per-hit O(n) `position` lookup + `snippet()` for **all** hits (only the first 60 are drawn) | `sidebar/mod.rs:582-599`, draw cap `:676` | Every frame while typing; O(hits × n + hits × text) |
| F20 | Page tree: recursive `draw_page_nodes`, no virtualization | `sidebar/tree.rs:18-243` | all visible rows every frame |
| F21 | Search index is **rebuilt wholesale** on every save: `save_selected` → `refresh_links()` → `page_texts` for all pages, `search_index.clear()` + re-add every page, `link_index`, `backlinks`, `related` (tf-idf over all pages) | `main.rs:1258-1306` called from `main.rs:2061` | Autosave fires 750 ms after the last keystroke (`main.rs:4366-4368`) → a typing session with 1 s pauses re-indexes the whole vault repeatedly |
| F22 | `record_change` → `PageSnapshot::of` deep-clones **all** blocks on every editor change, then `snapshot_to_string` compare/push | `main.rs:2344-2361`, `:250-265` | Per-keystroke cost on big pages; also the U4 undo gap |
| F23 | `sidebar_order()` with an empty query calls `ui_state.order_pages` (sorts all pages) | `main.rs:1564-1577` | only on Ctrl+1..9 — fine |

### 4.2 Five highest-ROI performance fixes

Ordered by (removed work × inverse effort). Estimates assume one engineer familiar with the crate.

**P1 — Add a vault `revision` counter and memoize derived state (3–5 h).**
Add `revision: u64` on `NativeApp`, bumped in `Vault::load`/`save`/create/delete/reparent and
`reload`. Cache in `NativeApp`: `PageTree`, `vault_words`, `vault_threads`, window-title string
and an id→index map (used by F5/F18/F19/F9). Invalidate only on bump.
Fixes F1, F2, F9, most of F5. Acceptance: derived values identical before/after (unit test that
flips the counter once per mutation and asserts `PageTree::build` is called once); reopen of a
10k-page vault drops idle CPU measurably (see measurement note below).

**P2 — Cache the pdfium path and the edited-hint stamp (1–2 h).**
Resolve `components.lib_path(PdfEngine, …)` once at startup and on `IntegrationsAction::Changed`
/ install completion; cache `page_edited_hint` per selected page id + file mtime, recompute on
save or every ≥2 s tick. Fixes F3, F4, F14 (syscalls per frame → zero). Acceptance: no
`read_dir`/`metadata` calls in steady state (debug counter or `strace -c` over 10 s idle).

**P3 — Stop the unconditional 5 FPS idle repaint (1–2 h + audit).**
`request_repaint_after(200 ms)` (`main.rs:4373`) is the multiplier that makes F1–F19 run on a
untouched window. Request a repaint only when something is pending: a job channel (OCR/STT/
TTS/IMAP), toast TTL, watcher `external_pending`, animation. If relative-time labels ("edited
2m ago") are the only reason to tick, use a 1 s tick that **only** updates that label (and
keeps the watcher poll). Risk: things that rely on continuous frames — egui caret blink is
internal and event-driven; the graph background layout already sends a channel; check the
onboarding/page-canvas animations for `ctx.request_repaint()` calls and keep those local.
Acceptance: after 30 s idle, process CPU ≈ 1–2 % (current: 5 fps × per-frame work); all
existing headless frame tests still pass (`frame_ui` is driven directly by tests, so
interactive behaviour is covered).

**P4 — Make `refresh_links` incremental and debounced (1–2 days incl. tests).**
Right now every autosave rebuilds the whole BM25 index, link index, backlinks and related set
(F21). Add `Bm25Index::replace(id, tokens)` (drop old postings for that doc, add new),
`link_index` update for one doc, backlinks/related computed lazily when a page is opened (or
when the sidebar query is non-empty), and debounce the whole pass to ≥500 ms idle / money
events (page switch, explicit save) rather than each autosave. Acceptance: ranking parity test
(incremental vs full rebuild on a fixture vault, top-20 identical, scores within 1e-6); typing
for 10 s produces ≤2 index refreshes (counter).

**P5 — Kill the per-frame clones and add caches for block-level heavy work (2–4 days).**
(a) `document_view.rs:445-466`: draw blocks **in place** (`capsule.blocks.split_at_mut` or take/
put-back per index) or draw from a `&mut Value` borrowed out of the Vec, writing back only on
change — removes F10's deep clones. (b) Memoize `planning_view::collect` by the P1 revision +
the touched-queue → removes F15. (c) Mirror the CSV cache for inline rows: key
`(block id, hash of serialized rows)` → `Arc<Vec<Vec<String>>>`; clone only the visible window;
cache formula results keyed by `(table hash, cell)` → removes F12. (d) Optional but cheap once
(a) lands: virtualize the document/sidebar with `show_rows` (block heights are dynamic, so
start with cached max height per block id) — F11/F20.
Acceptance: a 400-block synthetic page (`--stress-blocks N` flag next to `--stress-graph`,
`cli.rs:39-40`; `stress_capsules` at `main.rs:492` shows the pattern) holds 60 fps while
scrolling; no `Value::clone` of untouched blocks per frame (instrument with a counter in debug).

**Measurement note (do this before/after):** add an opt-in frame log behind an env var
(`CAPSULECRAFT_FRAME_LOG=1`) that prints ms per frame and a coarse section breakdown
(input/sidebar/doc/planning/graph/modals/autosave). `--stress-graph N` already exists; add
`--stress-blocks N` and `--stress-vault N` (create in-memory capsules without touching disk) so
the five fixes can be regression-tested as numbers, not impressions.

---

## 5. Integration ideas consistent with the philosophy

Rule used: pure Rust, offline, no database, no accounts, data stays `.eml`/plain files, no
cloud calls. Each row states whether any part already exists (so we don't rebuild it).

| Idea | What already exists | What to add | New deps | Size |
|---|---|---|---|---|
| **ODS / XLS import** | `calamine` already reads xls/xlsx/xlsb/ods via `open_workbook_auto_from_rs` (`office.rs:68-70`); `xlsx_to_blocks` already generic over the workbook | add `"ods"`/`"xls"` arms to `document_kind` (`office.rs:37-52`) + dialog filter (`main.rs:2744`); rename function to `sheet_to_blocks` | none | 2–3 h |
| **PPTX → slide blocks** | `zip` + `roxmltree` already used by `docx_to_blocks` (`office.rs:228-325`), media ext + rels helpers (`:652-742`) | read `ppt/slides/slideN.xml` → heading + bullet paragraphs, speaker notes → callout; images via rels → attachments | none | 1–2 d |
| **ODT / RTF / HTML import** | `content.xml`/HTML text handling in `mime.rs` (`html_to_plain_text`) and `importers/obsidian.rs` markdown-to-blocks | three small parsers; ODT is zip+XML like docx | none | 3–5 d total |
| **EPUB import** | `zip` + HTML-to-plain + markdown-to-blocks | container.xml → opf spine → per-chapter page | none | 1–2 d |
| **PDF export of a page** | `--snapshot` already captures the real egui framebuffer to PNG (`snapshot.rs`, `main.rs:1966-1990`); `pdfium` is read-only (cannot author) | render the page into long images / paginated frames, write PDF with a pure-Rust writer; or export self-contained HTML (then print). Note the onboarding already promises "printable PDFs" (`i18n.rs:591`) | `pdf-writer` or `printpdf` (pure Rust) — or none for HTML | 2–4 d |
| **HTML export** | markdown export has all block renderers (`export.rs:202-360`); vendored `latex-rust` has an SVG feature (see `native/vendor/latex-rust/tests/svg_golds.rs`) | HTML writer mirroring `render_block`, inline SVG for math, base64 attachments | none | 2–3 d |
| **Inline math `$…$`** | shape cache and typesetter in `blocks/math.rs:86-121`; paragraph layouter hook is `links::layout` (`blocks/mod.rs:1212-1217`) | make the layouter split on `$…$` and paint cached shapes; plain fallback on parse error | none | 1–2 d |
| **Local git awareness** | none (no git crate); vault is already a folder of text files | shell out to `git` **if present** (feature-detected, never required): (a) "changed since last index" for PKE from `git status --porcelain` + mtime vs `.index_state.json`; (b) page history via `git log -p -- <file>` in the MIME view; (c) "commit vault" palette action | none (`std::process`) — keeps "pure Rust / zero bundled libs" | 1–3 d |
| **ICS import → tasks** | ICS *export* VTODO+VALARM exists (`planning.rs:944-1045`); no parser | read a local `.ics` (VEVENT/VTODO, line unfolding per `fold_ics_line` inverse) → pages/tasks; a folder-watched `.ics` is the offline CalDAV equivalent (network CalDAV is out of philosophy) | none | 4–6 h |
| **Time-blocking + VEVENT** | tasks have `due` only (`planning.rs:29-33`); `build_ics` emits VTODO | add `start`/`end` times to todo items, emit VEVENT in `build_ics`, show in the calendar day pane (`planning_view.rs:1762`) | none | 1 d |
| **Saved views as capsules** | `PlanningState.filters` in memory (`planning_view.rs:41-62`); `saved_searches` in `ui_state` (`ui_state.rs:99`) | a `view` block (`{mode, filters, sort}`) stored in a normal `.eml` page; sidebar section lists them; read from the vault, not a config file (zero-db) | none | 1–2 d |
| **Vault integrity in-app** | `project_verify::verify_project_vault` (`project_verify.rs:70`) + report printer (`:197`) | palette command "Verify vault integrity…" + modal (reuse `modals/faq.rs` layout) + wire `--verify-project`/`--ingest-project` in `main()` | none | 2–3 h |
| **Script/macro blocks on boa** | `js_engine.rs` embedded (no timers/fetch/fs by design, `LIMITATIONS.md:105-108`); `code_repl` block exists | a `script` block that runs against a read-only JSON snapshot of the page/vault (deterministic, sandboxed); output rendered as a paragraph | none | 2–4 d |
| **BibTeX / citation manager** | none | `.bib` → dataset attachment + `citation` block rendering `@key` → formatted reference; pure parser | none | 1–2 d |
| **Project workspace panel** | PKE index data (`project_parser.rs`), `IndexState` (`:70-96`), verify report | new `View::Project` (see roadmap B1) | none | 2–3 d |
| **Encrypted folder at rest / keyring** | per-page `.eml.asc` only (`LIMITATIONS.md:97-100`) | out of scope until roadmap; would need a per-vault key file + streaming crypto | none new (pgp present) | 3–5 d |

Deliberately **not** suggested: cloud sync, accounts, telemetry, API-key AI, caldav/smtp network
clients, converting the vault to a DB, external converters (pandoc/LibreOffice) — all contradict
the stated philosophy.

---

## 6. Issue #77 PR review notes — kept for history

> **Resolved in v2.14.0 (PR #78):** items 1 (grid cache), 3 (drag-and-drop),
> 4 (CLI flags still open — see A4), 7 (onboarding "printable PDFs" wording
> fixed). Items 2 (stored rows duplication) and 5/6 (localized toasts, import
> placement) remain open follow-ups. The list below is the original review.

Blocking-level (should be fixed before merging the branch):
1. **Grid inline-rows regression** — `blocks/grid.rs:212, 272, 319`: for imported sheets the
   table is rebuilt from JSON and cloned twice per frame, and formulas run in boa per cell per
   frame (`:350`). The CSV path has a cache (`:57`); the new path has none. This makes an XLSX
   import the most expensive block in the app on a file that goes up to 5000×128 rows
   (`office.rs:63-65`). Add a cache keyed by block id + rows hash, or store the table in a
   session cache the way csv is cached.
2. **Stored `rows` bloat** — XLSX rows live inline in `blocks.json` (`office.rs:88-121`,
   `grid.rs:139-150`) and the original attachment is also stored (`main.rs:2821-2831`). That is
   two copies of the data in the `.eml` (blocks part + MIME part) — a 5000×128 sheet can push the
   JSON part to several MB and is re-serialized on every save. Consider storing only
   `source_cid` and reading rows from the attachment at render time (cached), or document the
   cap clearly (`truncated` flag exists — good — but the user is not told the size cost).
3. **Drag-and-drop missing** — see U1 (`capture.rs:20-38`, `main.rs:2980-2983`).
4. **`--ingest-project` and `--verify-project` are dead flags** — see U7. Since #77 touches
   `main.rs`, wiring them now is 2–3 h.
5. **Hard-coded English toasts** in the new code path (`main.rs:2285-2293, 2310-2318`) violate
   the app's bilingual promise (compare `i18n.rs:272-298` which does localize the blocks).
6. **Import destination** — always appended to the end of the open page (`main.rs:2879, 2930`);
   no "import as new page" and no cursor insertion; with no open page the command is a toast
   (`:2738-2741`). Re-import replacement only matches blocks that carry `imported_from` +
   `source_cid` (`:2860-2878`), which is fine — but the README/FAQ should say so.
7. **Onboarding claim** — `i18n.rs:591` still says "printable PDFs" export, which the branch
   does not add. Either remove the claim or land the export.

Non-blocking but worth filing:
8. **No slide support** — `document_kind` has no `pptx`/`ppt`/`odp` (`office.rs:37-52`).
9. **No OpenDocument support** — no `odt`/`ods`/`odp`, even though `calamine` can already open
   `.ods`/`.xls`; `.doc` and `.odt` are rejected as Unknown.
10. **No inline math** — `$…$` in a paragraph is literal text; the paragraph layouter
    (`blocks/mod.rs:1209-1226`, `links::layout`) never looks for `$`. Export handles `$` only
    for standalone blocks (`export.rs:344-354`). So `$x^2$` in prose stays raw.
11. **No diagram editing** — drawio blocks render and fall back to editable raw XML
    (`blocks/drawio.rs:1212+`, `parse_diagram` cache `:816-840`); there is no native way to add
    a node/edge, and no "open in draw.io" hand-off (the FAQ mentions app.diagrams.net, `i18n.rs:693`).
    Creating a new diagram from a palette insert gives an empty XML box.
12. **PDF embed has no text search/selection** (also see C9) and inherits `LIMITATIONS.md:91-93`; clicking
    through opens the same viewer.
13. ~~**Math cache clears wholesale at 64 entries**~~ — fixed in v2.14.0: both the
    LaTeX shape cache and the drawio diagram cache evict one oldest entry (FIFO)
    instead of clearing wholesale.
14. **`LIMITATIONS.md` was not updated for #77** — no mention of the new blocks, the pdfium
    requirement for PDF embed, the 5000-row cap, the drawio fallback, or that DOCX/XLSX import
    copies the original attachment.

What #77 got right (worth saying in review): pure-Rust offline stack (vendored `latex-rust`
with no source edits), honest fallbacks on parse error, process-wide shape/diagram caches,
pdfium page bucketing to 64 px so resizes do not re-render per pixel
(`blocks/pdf_embed.rs:51-57`), markdown export of all new kinds, slash aliases in EN/RU,
tests for wire schemas/transforms/exports.

---

## 7. Phased roadmap

Sizes are engineering estimates for one person; acceptance criteria are what makes an item done.

### Phase A — Finish #77 + quick wins (≈2–3 dev-days)

| # | Item | Size | Acceptance criteria |
|---|---|---|---|
| A1 ✅ | **Drag-and-drop documents** *(shipped v2.14.0: documents route to the importer; images still OCR-only — "attach instead" remains open)*: extend `capture::classify_drop` (`capture.rs:20-38`) with `Document(DocumentKind)`; `import_paths` (`main.rs:2947-3016`) routes those through `insert_document` into the open page (or a new page if none); images keep OCR **and** offer "attach instead" when a page is open | 6–8 h | Dropping `.pdf/.docx/.xlsx/.drawio/.csv/.md` on the window produces the same blocks as Ctrl+K ("Import document…"); multi-file drop imports all; unsupported extensions still counted as skipped; `classify_drop` unit test covers each kind |
| A2 | **Import placement**: palette option "Import document… (new page)"; when no page is open default to new page; keep append-at-end otherwise | 3–4 h | Import with nothing selected creates a titled page and succeeds, no "No page for import" toast |
| A3 | **Inline math `$…$`** in the paragraph layouter reusing `blocks/math.rs` shape cache | 1–2 d | `$x^2$` in a paragraph renders typeset; bad LaTeX falls back to literal text, no panic; snapshot test; export keeps `$…$` verbatim in markdown |
| A4 | **Wire dead CLI flags + palette verify**: `--verify-project`, `--ingest-project` in `main()`, "Verify vault integrity…" palette command + report modal | 3–5 h | `--verify-project <dir>` exits 0/1 with the report text; broken-link fixture makes exit 1; palette opens the same report |
| A5 | **Honesty pass**: fix `i18n.rs:591` claim; refresh `LIMITATIONS.md` (last-updated, recurrence/VALARM/seeking, grid JSON, #77 blocks); fix `docs/NATIVE_MAIN_DECOMPOSITION.md` counts; localize the hard-coded toasts (`main.rs:2038, 2058, 2092, 2285-2318`) | 4–6 h | `grep` for user-visible English literals outside `i18n.rs` returns none in the touched paths; RU locale spot-check; docs match `wc -l` |
| A6 🟡 | **Grid inline-rows cache + formula memo** *(inline-rows cache + single clone shipped v2.14.0; formula-result memo still open)* (PR-review item 1) | 4–6 h | Frame with a 5000-row imported sheet does no `inline_rows` rebuild unless the block changed (counter); formula results cached by table hash; tests for edit→recompute |
| A7 | **Undo covers attachments and `page_canvas`** — add both to `PageSnapshot` (`main.rs:250-265`) | 2–3 h | Attach a PDF then Ctrl+Z removes it; canvas stroke then Ctrl+Z reverts; existing undo tests pass |

Exit criterion for Phase A: the branch is mergeable with no dead code paths it introduced, no
honesty regressions, and every #77 entry point works by drag, palette and slash.

### Phase B — Studio workspace / projects (≈7–11 dev-days)

| # | Item | Size | Acceptance criteria |
|---|---|---|---|
| B1 | **Project workspace view** (`View::Project`): when the vault is `.capsule`, a dashboard page built from `index.eml` + `IndexState` + `PlanningState` data: project meta, subsystem/module tree with links, doc registry, tech-debt count by file, task summary, "last indexed" timestamp | 2–3 d | Opening a project vault in a fresh session shows the dashboard without editing `index.eml`; empty/non-project vault shows an empty state with "Index a project…" button; snapshot test |
| B2 | **Project actions**: re-index (exists), verify (A4), reveal source folder, "changed since last index" (mtime/size vs `.index_state.json`; optional `git status`), one-click "index this repo" from the dashboard | 1–2 d | After touching a source file the dashboard lists it under "changed"; re-index clears it; no new dependencies required |
| B3 | **Saved views as capsules**: `TaskFilters` + mode persisted in a `view` block page; sidebar "Views" section; save/cycle commands (exists as `SaveSearch`/`CycleSavedSearch` for search text) | 1–2 d | Reload restores planning filters from a page, not `ui_state.json`; deleting the page deletes the view; filter state round-trips (test) |
| B4 | **Studio panes**: secondary pane to the right of the document (graph, planning, or a second page) | 2–4 d | At 980×640 minimum width both panes remain usable (no overlap, existing `NATIVE_MOBILE_RESPONSIVE_UI.md` rules hold); layout persisted in `ui_state`; no per-frame regression (see C1) |
| B5 | **User templates as data**: templates live as `.eml` pages in a `Templates` folder; palette lists them; built-in ten seeded lazily | 1–2 d | Editing a template page changes what `New page from template` produces; deleting it removes the command |
| B6 | **Time-blocking**: `start`/`end` on todo items; VEVENT in ICS export; calendar day pane shows time slots | 1 d | Exported ICS has VEVENT with DTSTART/DTEND; round-trip test; no change for tasks without times |
| B7 🟡 | **Format breadth** *(ODS/XLS/XLSB shipped v2.14.0; PPTX and ODT still open)*: ODS/XLS (2–3 h), PPTX (1–2 d), ODT (1 d) | 2–3 d | Fixture-based tests per format; `document_kind` + dialog filter updated; unknown types still error honestly |
| B8 | **HTML/PDF export of a page** (whichever ships first; HTML is safer) | 2–3 d | HTML export is self-contained (images base64, math as SVG), opens in a browser offline; PDF export produces one file with the same text order as `page_markdown` |
| B9 | **Local git panel (optional)**: page history in the MIME view, "commit vault" palette action | 1–3 d | Only enabled when `git` is on PATH and the vault is a repo; failures are silent/soft; never a required dependency |

Exit criterion for Phase B: a user can open a repo as a project, see what PKE knows, verify it,
see what changed, open a saved planning lens, and work with two surfaces side by side — all in
plain `.eml` files that remain readable without the app.

### Phase C — Performance + UX audit fixes (≈6–9 dev-days)

| # | Item | Size | Acceptance criteria |
|---|---|---|---|
| C1 | **P1 revision + memoized derived state** (tree, word/thread counts, id→index map, title) | 3–5 h | `PageTree::build` called once per mutation (test); idle CPU measured before/after |
| C2 | **P3 conditional repaint**: no 5 FPS idle loop; 1 s tick only for relative time + watcher | 1–2 d | 30 s idle CPU at 1–2 %; toasts, watcher reload, OCR/STT progress, IMAP status all still update; headless frame tests unchanged |
| C3 🟡 | **P2 caches** *(pdfium lib path cache shipped v2.14.0; edited-hint mtime cache still open)*: pdfium lib path, edited-hint (mtime-keyed) | 1–2 h | No `read_dir`/`metadata` syscalls in steady state (`strace -c` 10 s idle) |
| C4 | **P4 incremental BM25 + debounced link/backlink refresh** | 1–2 d | Incremental vs full rebuild parity test; autosave no longer reindexes (counter ≤2 per 10 s typing) |
| C5 | **P5 document/planning caches + no per-block clones** (and optionally `show_rows` virtualization) | 2–4 d | 400-block page scrolls at 60 fps in release (`--stress-blocks 400`); planning open on 5k-task vault ≤ frame budget; no `Value::clone` on untouched blocks |
| C6 | **Sidebar context menu + multi-select bulk ops** (rename/duplicate/pin/delete/export/copy-[[link]]/move to…) | 1–2 d | Right-click a row → menu; shift-click multi-select; bulk delete goes through `confirm_delete`; keyboard-only path (menu key) opens the same menu |
| C7 | **Planning polish**: persist filters (B3), card context menu, Gantt zoom/drag (listed in `LIMITATIONS.md:25-29` as missing) | 1–2 d | Gantt bars can be dragged to reschedule with undo; filters survive restart |
| C8 | **Vault move/copy subtree** + page bundle export/import (`.eml` + children zip) | 1–2 d | Move a page between two vaults keeping children and rewriting `[[links]]`; round-trip export→import |
| C9 | **PDF viewer text search/selection** via pdfium text extraction, and a "print / export page to PDF" hook | 2–3 d | Ctrl+F in viewer highlights matches across pages; copy selected text works; print path produces a PDF |

Exit criterion for Phase C: idle CPU and scroll frame times meet the numbers above, the sidebar
supports mouse-first page management, and planning state survives restarts.

---

## 8. Sequencing recommendation

With A1 ✅ and A6/C3 partially shipped, start with the remaining half-day items —
**A4, A5, A7, C3 (edited-hint), A6 (formula memo)** — then **C1–C2**, then **B1–B3**.
Original ordering: do **A1–A7 first** (they are the merge gate for #77 and the honesty fixes are cheap), then
**C1–C4** (half a day each, they make every later measurement meaningful and make Phase B's
new UI not regress the frame loop), then **B1–B3** (the workspace view, project actions, saved
views — the actual "studio" story), then **B4/B7/B8**, with **C5–C9** interleaved as the
blocking measurements appear. B4 (split panes) and B6 (time-blocking) are the two "feels like
a studio" items with the highest UI risk and should each get their own issue and review.

## 9. Measurement / verification plan (for the implementer)

- Add `--stress-vault N` (reuse `stress_capsules`, `main.rs:492`) and `--stress-blocks N`
  (synthetic page with N blocks: paragraphs, one 5000-row grid, one math block) so P1/P5 can be
  demonstrated without a real vault.
- Add `CAPSULECRAFT_FRAME_LOG=1` to print frame ms + section attribution to stderr; run under
  `taskset -c 0` and record 30 s idle + 30 s scroll.
- Keep the existing headless `frame_ui` tests as the interaction safety net (they drive the real
  frame); new tests named in the acceptance column above.
- Re-run `cargo test --manifest-path native/Cargo.toml -j 1` before/after; #77 currently claims
  405+ tests — record the real number in the release note rather than the README badge
  (`README.md:18` still says 355, another honesty nit).
