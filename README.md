<p align="center"><img src="docs/icon.png" width="128" height="128" alt="CapsuleCraft icon"></p>

<div align="center">

<img src="docs/banner.svg" alt="CapsuleCraft — your knowledge base is a folder of emails" width="100%">

# CapsuleCraft

### Your knowledge base is a folder of emails.

**A local-first daily planner and note editor with no database, no cloud and no accounts —
every note, task and dataset is a plain, RFC 5322 `.eml` file on your disk.**

Built for everyday use: press `Ctrl+Shift+T` for today's Hobonichi-style day page (`Ctrl+Alt+←/→` walks diary days),
capture into today with `Ctrl+Shift+I`, OCR a screenshot into a page with `Ctrl+Shift+O`, dictate a voice note into today with `Ctrl+Shift+V` (local Whisper transcript when the model is installed, honest audio-only otherwise), lock a page inside the vault as `.eml.asc`, get reminded before deadlines (recurring tasks and snooze included), import your Obsidian vault, and export everything
back to Markdown with one command. Your files stay readable without the app.

[![CI](docs/badge-ci.svg)](https://github.com/kostyk348/CapsuleCraft/actions/workflows/ci.yml)
[![native tests](docs/badge-tests.svg)](native/)
[![License: MITPA-1.3](docs/badge-license.svg)](LICENSE)
[![No DB](docs/badge-database.svg)](#why-eml)
[![Offline](docs/badge-offline.svg)](#strengths)
[![listed on remade](docs/badge-remade.svg)](https://remade.wiki/projects/capsulecraft/)
[![i did my own](docs/badge-idmo.svg)](https://idmo.app/p/capsulecraft)
**English** · [Русский](README.ru.md)

</div>

---

<p align="center"><a href="screenshots/demo.mp4"><img src="screenshots/demo.gif" alt="CapsuleCraft in motion — eight themes, the .eml block editor, BM25 search, planning, the 200k-page graph, today's Hobonichi page, and documents / diagrams / formulas (v2.14)" width="800"></a></p>
<p align="center"><sub>▶ <a href="screenshots/demo.mp4">Watch the 27-second MP4</a> (1280×720, H.264) — rendered from real screenshots by <code>scripts/make_demo_video.py</code></sub></p>

## What is CapsuleCraft?

A desktop app for thinking. Each page is a real email-format file (`.eml` —
RFC 5322 / RFC 2045): open it in Thunderbird, search it with `grep`, diff it in
`git`, back it up with `rsync`, sync it with Syncthing. CapsuleCraft adds the
editor, search, planning and structure on top — and the files stay yours.

- 🗂 **Zero database** — a folder of `.eml` files is the entire knowledge base.
- 🛰 **Offline by design** — parsing, search, AI and planning all run locally; the app makes no network calls of its own.
- 🎨 **Eight full themes** — Graphite, Paper, Nord, Gruvbox, Catppuccin, Solarized, Everforest and Rosé Pine, plus a personal accent colour and an 80–140 % interface scale on top of any of them.
- 🤖 **Offline Co-Thinker** — deterministic local critique and data analysis. No API keys, no cloud.
- 🧩 **Downloadable local AI** — OCR (Xiaomi-OCR-0 on a Rust engine), speech-to-text (whisper) and text-to-speech install from the in-app Integrations catalog and run fully offline.
- 🖥 **Tiny native shell** — Rust + egui, no browser engine. Ships as an AppImage with **zero bundled libraries**.

CapsuleCraft starts **empty** — no demo notes, no filler. A bilingual
**interactive onboarding tour** (auto-opens on first launch, 13 steps, with
"try it" buttons that jump straight into the real feature) and a built-in
**FAQ** (`F1`, `ⓘ FAQ`, or the command palette) explain storage, search and
data transfer right inside the app.

## Screenshots (from the real app)

Every screenshot below is rendered by the app itself — the `--snapshot` CLI
captures the real window with the real fonts, layout and the active theme.

| Page | Search (BM25) |
|---|---|
| ![Native page editor with a task list and status pills](screenshots/capsulecraft-native-page.png) | ![BM25 search with snippets](screenshots/capsulecraft-native-search.png) |
| **Planning** | **Graph** |
| ![Agenda buckets with due dates and source pages](screenshots/capsulecraft-native-planning.png) | ![Link graph](screenshots/capsulecraft-native-graph.png) |
| **Onboarding tour (13 steps, RU/EN)** | **FAQ (built-in)** |
| ![The onboarding tour step that opens the command palette](screenshots/capsulecraft-native-onboarding.png) | ![Built-in FAQ on a fresh empty vault](screenshots/capsulecraft-native-faq.png) |

<details>
<summary><b>Eight themes</b> — one click each in «Внешний вид / Appearance», plus your own accent colour and interface scale</summary>

| Graphite (default) | Nord |
|---|---|
| ![The original Graphite dark theme](screenshots/capsulecraft-native-page.png) | ![Nord theme](screenshots/themes/theme-nord.png) |
| **Gruvbox** | **Catppuccin** |
| ![Gruvbox theme](screenshots/themes/theme-gruvbox.png) | ![Catppuccin theme](screenshots/themes/theme-catppuccin.png) |
| **Paper (light)** | **Rosé Pine** |
| ![Paper light theme](screenshots/themes/theme-paper.png) | ![Rosé Pine theme](screenshots/themes/theme-rose.png) |

Everforest and Solarized ship in the same picker — eight presets total, every
one accepting a custom accent colour and an 80–140 % font scale, all persisted
to a single `native-appearance.json`.

</details>

<details>
<summary><b>More views</b> — reminders, Hobonichi templates, threads, raw MIME, mail preview</summary>

| Due-date reminders | Hobonichi day page |
|---|---|
| ![Reminder banner in Planning with overdue, today and upcoming tasks](screenshots/capsulecraft-native-reminders.png) | ![Hobonichi-style daily page with mood, one line, tasks and gratitude](screenshots/capsulecraft-native-hobonichi-day.png) |
| **Hobonichi month tracker** | **Threads** |
| ![Hobonichi-style monthly habit tracker grid](screenshots/capsulecraft-native-hobonichi-month.png) | ![Reply threads from In-Reply-To](screenshots/capsulecraft-native-threads.png) |
| **MIME inspector** | **Mail view** |
| ![Raw MIME inspector](screenshots/capsulecraft-native-mime.png) | ![A page as a real email](screenshots/capsulecraft-native-mail.png) |

</details>

## Features

- **Block editor** — headings, paragraphs, task lists, callouts, code blocks,
  CSV datagrids, audio-attachment notes; autosave, undo/redo, `.eml` round-trip.
- **`[[Wiki links]]`** — parsed from page text, clickable, with a live backlink
  index («Linked from»); renaming a page rewrites every link.
- **Search** — Okapi BM25 over the whole vault with relevance scores, highlighted
  snippets and Cyrillic-aware case folding; «Related by meaning» ranks pages by
  tf-idf cosine similarity using the same index.
- **Planning** — every task block across the vault aggregated into Agenda,
  Kanban, Gantt (with dependency arrows and cycle protection) and a two-pane
  calendar: click any plan to open its page — row, chip or Gantt bar — and
  drag a calendar chip onto another day to reschedule it. Due-date reminders
  live inside the task's own `.eml` capsule (remind on the day, or 1/3/7 days
  before, or never): a banner in Planning surfaces what is overdue, due today
  or coming up, and the RFC 5545 ICS export carries a matching `VALARM`, so
  your calendar reminds you too. No daemon, no database, no network.
- **Hobonichi-style templates** — daily page (mood, one line, tasks,
  gratitude), weekly review with real dates, monthly habit-tracker grid and a
  year overview, all from the command palette and all plain `.eml` pages.
- **Scale-proof relationship graph** — one canvas, three LOD levels: zoomed out it is a
  cluster map (one colored bubble per folder, folder-to-folder edges aggregated and weighted,
  labels on the largest clusters, click to fly in); when thousands of nodes crowd the
  viewport they collapse into cluster-colored density bins; zoom in for individual pages
  with per-frame capped labels. Above 384 nodes the Barnes–Hut layout runs on a background
  thread and streams snapshots into the canvas as it converges, positions persist between
  launches — a 200k-page vault renders and pans instead of freezing
  (`cargo run --release -- --stress-graph 200000` to see it).
- **Theming** — eight complete presets (Graphite, Paper, Nord, Gruvbox,
  Catppuccin, Solarized, Everforest, Rosé Pine) in an Obsidian-style appearance
  picker: theme cards with live swatches, a personal accent colour layered over
  any preset, and an 80–140 % interface scale. Everything persists to
  `native-appearance.json` — copy one file to a new machine and the look follows.
- **Studio workspace: project view, sidebar menu, saved views, bundles, templates (v2.15)** — `View::Project` dashboard for `.capsule` projects (meta, module tree, doc registry, tech debt, task summary, last indexed; re-index / verify / reveal / changed since index, empty state for plain vaults); undo now covers attachments and the page canvas; sidebar right-click / Menu-key context menu with Shift/Ctrl multi-select and bulk duplicate/pin/copy-link/export/delete (confirm with count); planning views stored as `view`-block `.eml` pages with a sidebar «Views» section; move/copy a page subtree between vaults and export/import zip bundles (unique ids, rewritten links, zip-slip guards); optional git history in the MIME viewer + «Commit vault» palette action (soft without git); user templates as pages in a `Templates` folder, listed and instantiated from the palette. Tests 429 → 535.
- **Paste-to-blocks, tasks from email, canvas/table fixes (v2.16)** — Ctrl+V of structured Markdown/LLM/CSV/TSV (no field focused) becomes Capsule blocks (headings, todo lists, callouts, code fences, `$$…$$` math, pipe tables, CSV/TSV grids) via `importers/paste.rs` (200k chars, 5000×128); palette «Paste as blocks» forces conversion. `TodoItem` gains `parent`/`source`, nested subtasks render with cycle/orphan guards, the status menu adds «Add subtask», deleting a parent removes descendants; palette/Mail button «Create task from email» builds a linked task page (`source` = message id, `due` = today, `From: [[…]]` + body quote). Canvas stops deep-cloning JSON every frame (off-screen culling, decimated strokes, ~4.0 → ~2.9 ms/frame on a 150-node/2000-point headless debug bench); imported tables auto-fit the page width (40 px column floor, gap 4/6 px, up to ~20 columns at 960 px; wider sheets scroll horizontally). Tests 535 → 592.
- **Static wiki export + #80 phase 2 (v2.17)** — `[[wiki]]` links become real links and unresolved ones get a `missing` style; **Linked from** backlinks, a `parent_id` sidebar tree (cycle-safe), client-side search, and two built-in themes (**Paper** / **Slate**) generate an offline static site (`index.html`, `pages/*.html`, `assets/{site.css,site.js,search.js}`) that works from `file://` — no server, CDN or network fetch. CLI `--export-site <dir> --site-title … --site-theme paper|slate`; palette command «Export wiki site» opens a modal with title/theme/folder picker. Inline `$…$` math renders in non-focused paragraph previews (click edits raw text; invalid/oversized TeX stays literal; baseline alignment is approximate), external `[label](url)` (http/https/mailto only) and `[[wiki]]` links are clickable in previews. `.html/.htm` files import via dialog/drag-drop into native blocks (headings, paragraphs with Markdown inline, callouts, todo lists, code; original kept as attachment; script/style stripped; CSS/images/tables flattened). Code blocks with `language: mermaid` render an offline **Mermaid flowchart subset** (`flowchart/graph TD|TB|BT|LR|RL`, node shapes, arrows, chains, edge labels; ≤120 nodes/240 edges) above the editable source; other diagrams fall back to source. CSV parsing/serialization in the grid block supports RFC 4180 quoting (commas, doubled quotes, embedded newlines, CRLF/LF/CR). Tests 592 → 683.
- **LaTeX fix, note encryption UX, git/GitHub vault sync (v2.19)** — **#82**: math blocks now render via a 4×4 supersampled software rasteriser (real anti-aliasing, ppp-aware texture, 8192 px/16 Mpx caps, cached), display em 17→19 pt with proper padding/centring/scaling, inline math baseline-aligned and text-sized; paste normalises LLM LaTeX (`\(…\)`, `\[…\]`, inline `$$…$$`, `equation/align/gather/multline/eqnarray` environments) into `$…$`/display math blocks; **#83**: encrypt a note end-to-end — core `seal_and_verify` (decrypt proof before deleting plaintext), `lock_page_file`/`unlock_page_file`/`lock_all_pages` with collision-safe names and `.asc` rollback, palette «Зашифровать страницу… (пароль)» / «Зашифровать все страницы…» / «Расшифровать…» + page context menu, password modal (confirm, unrecoverable warning, focus/Enter/Esc, secret wiping), sidebar «Зашифрованные страницы · N» with badge, folder sync/watcher see `.asc`, leak tests (search/Markdown/site export/raw `.asc`); **#84**: git/GitHub vault sync — validated remote URL + `git init`, commit with identity fallback, offline status (branch/ahead/behind/dirty/last sync), safe sync (commit→ls-remote→fetch→ff/merge→push) with conflict abort + report keeping local data, sync modal, palette `Git: Sync vault` (`Ctrl+Shift+G`) / `Git: Commit vault`, sidebar status line, i18n ru/en, tests on a bare tempdir repo with two "devices". Tests 707 → 769.
- **Book formatting, inline images in `.eml`, editable callouts (v2.18)** — inline markup grew `~~strike~~`, `==mark==`, `++underline++`, `^sup^`, `<sub>` and HTML tags `<b>/<i>/<u>/<s>/<del>/<mark>/<code>`, nested styles, and `![alt](cid:…)` inline images; new **Quote** (italic blockquote) and **Divider** blocks; the **Callout** is now editable with one click (title, body, tone dots) instead of being convert-only; **images are inlined into the `.eml`** as `multipart/related` parts with `Content-ID`/`cid:` references (no duplicate loose attachment, parser round-trips nested multiparts) and the HTML letter is a self-contained book page (embedded CSS, headings, callouts, quotes, dividers, tasks, code, tables, figures); keyboard editing works — Enter splits the block at the caret, Backspace at the start merges with the previous block, inserted blocks get focus, `Ctrl+B/I/U/K/E` + `Ctrl+Shift+X/H` wrap the selection with caret kept inside the mark (and `Ctrl+K`/`Ctrl+E` no longer stolen by global palette/export while typing); `char_range_to_byte_range` collapsed-range fix; bubble toolbar clamped on screen; ghost markers faded to 25 %. Tests 686 → 707.
- **HTML import crash fix (v2.17.1)** — `mail::decode_entities` no longer slices its 12-byte lookahead through a UTF-8 character; real pages with `&` followed by Cyrillic/emoji (`R&D Привет`, `?a=1&b=Привет`) no longer panic during HTML import. `strip_invisible` now uses one ASCII-lowered copy instead of re-lowercasing the tail per script/style/comment tag. Tests 683 → 686.
- **Documents, diagrams and formulas (v2.14)** — LaTeX math blocks
  (`latex-rust`, click-to-edit source + live preview), embedded PDF pages via
  the pdfium component, draw.io diagrams rendered natively (mxGraphModel XML
  with a raw-XML fallback), and DOCX/XLSX/XLS/XLSB/ODS import into native
  blocks or editable data-table blocks (5000×128 cap, the original file stays
  an attachment); one «Import document…» palette command, drag-and-drop, and
  an «Import into page» button on office attachments.
- **Interactive onboarding** — a 13-step bilingual tour opens on first launch
  and stays available from ⌘K («Обзор приложения / Onboarding tour»): it walks
  through every feature and its "try it" buttons open the real thing — the
  command palette, the theme picker, the graph, the integrations catalog.
- **Project Knowledge Engine** — turn a source tree into a knowledge base:
  an incremental scan (FNV-1a + mtime cache, a 500-file rescan in under 30 ms)
  feeds a signature/docstring parser for eight languages (Rust, TypeScript,
  JavaScript, Python, Go, C#, Java, Dart) plus Markdown docs; the result lands
  as `.eml` capsules in `.capsule/` with a tech-debt registry and generated
  agent skills for MCP clients. Orphaned capsules are cleaned automatically
  when a source file is renamed or deleted. The entire engine — parser, cache,
  skills scaffolding and the sidebar folder-folding controls — was contributed
  by [@kobaltgit](https://github.com/kobaltgit) (see
  [docs/PROJECT_KNOWLEDGE_ENGINE.md](docs/PROJECT_KNOWLEDGE_ENGINE.md)).
- **Threads** — replies are real child `.eml`s with `In-Reply-To`/`References`,
  exactly like email. Your reasoning tree is standard mail threading.
- **Datasets** — CSV/JSON travel as MIME parts addressed by `Content-ID`;
  datagrid blocks render them as tables — and `=SUM(A1:A5)`-style formula cells
  are evaluated by the embedded offline boa JS engine right in the native
  shell.
- **Native audio recording & playback** — record voice notes right from the
  audio block (cpal → 16-bit PCM WAV, live level meter) and play MIME audio
  in the egui shell (rodio: WAV/MP3/OGG/FLAC) with play/pause/stop, scrub
  seeking and a volume slider.
- **OpenPGP capsule encryption** — any capsule can be exported as an armored,
  passphrase-encrypted `.eml.asc` (AES-256, SEIPD v1 via rPGP) and imported
  back with the same dialog; fully offline, no gpg binary required.
- **Offline code execution** — JavaScript REPL blocks run in the native shell
  through the embedded boa engine;
  JSON blocks validate and pretty-print; Python/Rust stay honest about having
  no interpreter in a zero-dependency build.
- **Import** — drop `.eml` files into the window (byte-for-byte), import from
  IMAP or migrate an existing Obsidian vault (`--import-obsidian`).
- **Markdown export** — `export-markdown <folder> --vault <vault>` writes the
  whole vault as a Markdown folder, preserving the folder structure, so
  leaving is always one command. Your notes are never hostage.
- **AI-agent ready** — expose the vault over [MCP](https://modelcontextprotocol.io)
  so Claude, Cursor or any MCP client can read and search your knowledge base.
  The built-in Co-Thinker argues with your theses offline instead.
- **Built-in FAQ + snapshot CLI** — `--snapshot` renders the real window to PNG
  (which is how every screenshot above was made). RU/EN interface included,
  and the EN locale is enforced 100% Latin by a unit test.

## Why `.eml`?

Most apps lock your knowledge in a database that dies with the app. CapsuleCraft
flips it: one page = one plain-text message on disk.

| | Typical PKM app | CapsuleCraft |
|---|---|---|
| Storage | closed database | plain `.eml` files |
| Opened by | the app only | any mail client, `grep`, `git` |
| Export | lossy conversion | the file is already the export |
| Migrations | App updates | never needed |
| Telemetry / accounts | varies | none — the folder is the app |

## Capsule format

```eml
Message-ID: <capsule-1755000000000@vault.local>
Subject: Q4 pricing experiment
From: Owner <owner@vault.local>
To: Vault <vault@capsuleos.local>
X-Capsule-Tags: pricing, experiment

--capsule-boundary
Content-Type: application/json; name="blocks.json"
Content-ID: <blocks_json>

[{"id":"blk_1","type":"heading","data":{"level":1,"text":"Q4 pricing experiment"}}]
--capsule-boundary
Content-Type: text/csv; name="cohorts.csv"
Content-ID: <dataset_cohorts_csv>

cohort,users,conversion
Q4-A,1200,0.041
--capsule-boundary--
```

The JSON part is the structured block canvas; extra parts are datasets and
attachments addressed by `Content-ID` from datagrid blocks. Threads ride on
standard mail headers.

## How CapsuleCraft compares

| | **CapsuleCraft** | Obsidian | OneNote | Notion |
|---|---|---|---|---|
| Storage format | plain `.eml` (open standard) | Markdown + hidden app data | proprietary binary sections | proprietary cloud database |
| Works fully offline | ✅ by design | ✅ | ⚠️ mostly | ⚠️ limited |
| Account required | ❌ never | ❌ (paid sync needs one) | ✅ Microsoft account | ✅ for sync |
| Your data readable without the app | ✅ Thunderbird / mutt / `grep` | ✅ Markdown | ❌ | ❌ (export only) |
| `git`-diffable, `grep`, `rsync` | ✅ native | ✅ | ❌ | ❌ |
| Real email threading | ✅ `In-Reply-To`/`References` | ❌ | ❌ | ❌ |
| Themes & custom accent | ✅ 8 presets + accent + scale | ✅ (community themes) | ⚠️ dark mode only | ⚠️ limited |
| Local deterministic AI | ✅ Co-Thinker | ⚠️ via plugins/cloud | ⚠️ Copilot (cloud) | ⚠️ cloud |
| Source-available (MITPA-1.3) | ✅ MITPA-1.3 | ❌ (free but closed) | ❌ | ❌ |
| Install size (Linux) | ~11 MB AppImage, no webview | ~100 MB Electron | 100+ MB | web app |
| Vendor lock-in | none | low | high | high |

**Where Obsidian/OneNote win today:** Obsidian's plugin ecosystem, OneNote's
stylus/inking depth, Notion's collaborative cloud editing. CapsuleCraft is
deliberately narrower: local-first storage you can trust for decades.

## Strengths

- **Data outlives the app.** Delete CapsuleCraft tomorrow — Thunderbird still
  opens every note. No migrations, no conversions, ever.
- **Privacy is structural.** No accounts, no telemetry, no API keys, no network
  calls. The AI runs offline because that's the only honest option.
- **Small and fast.** The native shell has no browser engine inside: an
  8–12 MB AppImage, instant start, glibc-only dependencies.
- **Honest launch.** Starts with an empty vault, a 12-step onboarding tour and
  a built-in FAQ — no demo notes pretending to be data. Known gaps are tracked
  in [LIMITATIONS.md](LIMITATIONS.md), not hidden in marketing.
- **A migration path.** An Obsidian importer, IMAP sync and `.eml` import
  get real content in on day one.

## Getting started

### Download

The **native AppImage** (recommended, Linux) or the **.deb** package:

```bash
chmod +x CapsuleCraft_2.9.0_amd64.AppImage
./CapsuleCraft_2.9.0_amd64.AppImage            # default vault...
./CapsuleCraft_2.9.0_amd64.AppImage /path/to/vault   # ...or your folder
# or the deb:
sudo apt install ./CapsuleCraft_2.9.0_amd64.deb
```

It needs only glibc, an X11 or Wayland desktop and (for audio playback) ALSA —
no WebKitGTK, no WebView2, nothing else. Every GitHub release also carries
`SHA256SUMS.txt`.

The **native Windows installer** (x64) is `CapsuleCraft_2.9.0_x64-setup.exe`
(NSIS: Start-menu & desktop shortcuts, uninstaller). Prefer portable? Use
`CapsuleCraft_native_2.8.0_x64.zip`: unzip it and run `CapsuleCraft.exe`.
Standalone native egui shell, zero dependencies, no WebView2 required.

The **native macOS app** (universal: Apple Silicon + Intel) ships as
`CapsuleCraft_2.9.0_macos_universal.dmg`: open it, drag `CapsuleCraft.app`
onto Applications. It is ad-hoc signed; if Gatekeeper blocks the first launch,
run `xattr -d com.apple.quarantine /Applications/CapsuleCraft.app`.

Releases carry **native builds only** — the legacy web engine was removed from
the repository in v2.9.0; no web/Tauri installers exist. The Linux
**AppImage / .deb**, Windows **setup.exe**, and macOS **.dmg** are the app,
period: no browser engine, no webview libraries.

#### Where your data lives

Components (the OCR/STT/TTS engines and the 1.75 GB OCR model), the active
vault pointer and recent vaults go to the **data root**: `%APPDATA%\com.capsuleos.app`
(Windows), `$XDG_DATA_HOME/com.capsuleos.app` or `~/.local/share/com.capsuleos.app`
(Linux/macOS). Settings (theme, zoom, custom model folders) go to the **config
root**: `~/.config/capsuleos` or `$XDG_CONFIG_HOME/capsuleos`. Both are
independent of where the AppImage, .deb or portable binary lives — an update
never touches your engines or models. Portable runs can relocate either root:

```bash
CAPSULECRAFT_DATA_DIR=/mnt/usb/capsulecraft-data ./CapsuleCraft_amd64.AppImage
CAPSULECRAFT_CONFIG_DIR=/mnt/usb/capsulecraft-config ./CapsuleCraft_amd64.AppImage
```

> First launch shows an empty vault, the **onboarding tour** (12 bilingual
> steps — skip it freely, it never nags again and lives in ⌘K) and the
> built-in **FAQ**. Press `F1`, use the `ⓘ FAQ` button or ⌘K → FAQ. No demo
> notes are ever created.

### Build from source

```bash
git clone https://github.com/kostyk348/CapsuleCraft.git
cd CapsuleCraft/native
cargo run --release -- /path/to/your/vault
```

Native-only requirements: Rust stable, no GUI toolkit dependencies.

### Snapshot CLI (docs/CI)

```bash
cargo run --release -- --snapshot out.png --page 1 [--view graph] [--search "query"] [--onboarding]
```

To regenerate the README screenshots: `cargo test generate_demo_vault -- --ignored`
writes a six-page demo vault to `/tmp/capsule-demo-vault`, then run the binary
with `--snapshot` under Xvfb (the exact loop is documented in
`docs/releases/v2.2.0.md`).

## Architecture (native shell)

```text
native/src/
  main.rs        entry, arg parsing, modals wiring, snapshot CLI
  cli.rs         typed CLI surface
  theme.rs       8 theme presets, accent override, font scale, persistence
  mail.rs        RFC 5322 / MIME parsing & serialization
  mime.rs        part splitting, Media-Type registry, datasets
  blocks/        block renderers: paragraph, todo_list, callout, grid, code…
  links.rs       [[wiki links]], backlink index
  graph.rs       capsule relationship DAG
  threads.rs     In-Reply-To / References threading
  planning.rs    agenda / kanban / gantt extraction, ICS export
  search.rs      BM25 index over the whole vault
  project_parser.rs  Project Knowledge Engine (codebase -> .capsule/ vault)
  project_skill.rs   generated agent skills
  mcp.rs         MCP server config for AI agents
  sync_imap.rs   IMAP account sync
  components.rs  integrations catalog (OCR / STT / TTS engines)
  i18n.rs        RU / EN strings
  modals/        onboarding tour, appearance picker, FAQ, MCP, integrations…
  views/         page, graph, mail, mime, planning, threads, palette
```

## Tests

```bash
# native shell
cd native
cargo test          # 769 unit tests (+3 ignored)
```

## Releases

| Version | What | When |
|---|---|---|
| **v2.19.0** | **LaTeX fix (#82), note encryption UX (#83), git/GitHub vault sync (#84)**: 4×4 supersampled AA math raster + 19 pt display + baseline inline math + LLM LaTeX paste normalisation; encrypt a note end-to-end (core seal+verify, lock/unlock/lock-all with `.asc` rollback, palette/context-menu/modal/sidebar locked section, `.asc` in sync/watch, leak tests); git sync engine (remote URL, commit, ff/merge, conflict abort + report, offline status), sync modal, `Git: Sync vault` `Ctrl+Shift+G`, sidebar indicator. Tests 769 | 2027-01-02 |
| **v2.18.0** | **Book formatting, inline images in `.eml`, editable callouts, keyboard editing**: HTML-like inline markup (`~~s~~`, `==mark==`, `++u++`, `^sup^`, `<sub>`, `<b>/<i>/<u>/<s>/<mark>/<code>`, nested styles, `![alt](cid:…)`), **Quote** and **Divider** blocks, one-click editable **Callout** (title/body/tone dots), images inlined in the `.eml` via `multipart/related` + `Content-ID`/`cid:` (parser walks nested multiparts), book-style HTML letter (embedded CSS, figures, callouts, code, tables); keyboard: Enter splits at caret, Backspace merges with previous, inserted blocks focus, `Ctrl+B/I/U/K/E` + `Ctrl+Shift+X/H` keep selection inside the mark, `Ctrl+K/E` no longer hijacked while typing; `char_range_to_byte_range` fix; bubble toolbar clamped; ghost markers 25 %. Tests 707 | 2027-01-01 |
| **v2.17.1** | **HTML import crash fix**: `mail::decode_entities` no longer slices through a multibyte UTF-8 scalar when `&` is followed by Cyrillic/emoji; `strip_invisible` linearised (one lowered copy); regression tests for ampersand+multibyte, query-string hrefs and many script/style tags. Tests 686 | 2026-12-25 |
| **v2.17.0** | **Wiki site export + #80 phase 2**: offline static wiki from vault (`--export-site` + palette modal «Export wiki site»): resolved `[[wiki]]` links, backlinks, parent tree, client search, Paper/Slate themes; inline `$…$` math + clickable external/wiki links in paragraph previews; `.html/.htm` import to native blocks; offline Mermaid flowchart subset in code blocks; RFC 4180 CSV quoting. Tests 683 | 2026-12-25 |
| **v2.16.0** | **Paste-to-blocks & tasks out of email; canvas and table-fit fixes**: Ctrl+V structured Markdown/LLM/CSV/TSV → blocks (headings, todos, callouts, code, display math, pipe tables, CSV/TSV grids) + palette «Paste as blocks»; `TodoItem` `parent`/`source`, nested subtasks, «Add subtask», parent delete removes descendants; «Create task from email» creates a linked task page (source, due today, `From: [[…]]`, body quote); canvas per-frame JSON clones removed, off-screen culling, stroke decimation (~4.0 → ~2.9 ms/frame headless debug); imported tables auto-fit page width (40 px floor, up to ~20 cols at 960 px; wider scroll); PowerShell verify-release twin (#73), Markdown export example (#74), block-delete regression (#79). Tests 592 | 2026-12-24 |
| **v2.15.0** | **Studio workspace**: `View::Project` project dashboard (`.capsule` index + IndexState + planning, re-index/verify/reveal/changed-since-index, empty state); undo for attachments and page canvas; sidebar context menu (right-click / Menu key) + Shift/Ctrl multi-select + bulk duplicate/pin/copy-link/export/delete via confirm; saved planning views as `.eml` pages with sidebar Views section; vault move/copy subtree + page bundle zip export/import; optional git history in MIME view + commit-vault palette action; user templates in `Templates/` listed in the palette; PDF search, Gantt drag/zoom, grid virtualization and conditional repaint. Tests 535 | 2026-12-23 |
| **v2.14.0** | **Documents, diagrams, formulas**: native LaTeX math blocks (vendored `latex-rust` 3.0.3, click-to-edit source + live preview); embedded PDF page blocks (`pdf_embed`, pdfium pager/zoom, opens the viewer at the same page); draw.io diagrams rendered natively (mxGraphModel XML, arrows, labels, zoom, raw-XML fallback); DOCX and XLSX/XLS/XLSB/ODS import into native blocks / editable data-table blocks (5000×128 cap, original kept as an attachment, re-import replaces); one «Import document…» palette command + drag-and-drop; onboarding step 13; `docs/ROADMAP.md` Studio audit. Tests 429 | 2026-12-21 |
| **v2.13.0** | **Everyday planning**: due-date reminders (`remindDaysBefore` in the task's `.eml`, Planning banner, `VALARM` in ICS); Hobonichi-style templates (day / week / month / year); `Ctrl+Shift+T` today page + `Ctrl+Alt+←/→` diary days; inbox capture to today (`Ctrl+Shift+I`), on-this-day, evening review, future letter, person page, month mood strip, reading mode (`Ctrl+Shift+R`), week export as one `.eml`; recurring tasks + snooze; OCR / voice / lock in the daily flow | 2026-12-17 |
| **v2.12.4** | Android app finally launches on every device: `libc++_shared.so` bundled into `jniLibs` + an APK gate (`scripts/check_apk_native_deps.py`: `DT_NEEDED`, 16 KB alignment, `ANativeActivity_onCreate`); `versionCode` follows the version | 2026-11-08 |
| **v2.12.3** | Create a page straight from the sidebar search field; `Esc` empties the search; absolute timestamp in the page meta line; `Enter` opens the top result | 2026-11-08 |
| **v2.12.2** | Drag-and-drop page reorder fixed: drop targets visible again, release reliably lands, no stuck drag state | 2026-11-08 |
| **v2.12.1** | Planning edits (add, tick, reschedule) survive reload; quick add lands on a savable page; due-date field no longer fights the keyboard | 2026-11-08 |
| **v2.12.0** | Android launch fix (per-target eframe, `NativeActivity`), the APK gets the app icon; navigation wave (`Alt+Right` forward, `Ctrl+1…9` Nth page, `Ctrl+Tab` views, `N` quick capture, `F2` rename), window size persistence | 2026-11-08 |
| **v2.11.0** | Five user-reported bugs fixed — **checkboxes clickable again** (egui does not set `CHANGED` on plain click widgets; `mark_changed()`), the **insert-below popup survives the pointer** (registered every frame instead of living inside the hover gate), **IMAP sync updates existing letters** (newer server copy + different body digest overwrites the stale local file), **imported email pages render their body** (HTML stripped to text, copy button), and thread numbering lives in **Threads only**. QoL wave: `J`/`K` page walking, `Alt+Left` back-stack, `F5` reload, `Ctrl+F` search focus, `Ctrl+D` duplicate, palette commands (duplicate / copy link / reload / sync folder), folder sync made discoverable in the vault menu, reading-time estimate, window title follows the page. Tests 310 → 313 | 2026-11-08 |
| **v2.10.1** | The graph stops overlapping: cluster bubbles are **packed** (radii scaled to an area budget, overlaps relaxed apart with an anchor pull to the real centroids, cached by input fingerprint), labels are **de-collided** in the pages view and the overview (greedy priority placement instead of drawing over each other), and the layout ends with a deterministic **separation pass** that pushes coincident nodes apart (golden-angle split when pushes would cancel). Tests 304 → 310 | 2026-11-08 |
| **v2.10.0** | The graph survives vault scale: three LOD levels (cluster overview with fit-to-screen bubbles + weighted aggregate edges; screen-space **density bins** when thousands of nodes share the viewport; individual pages with capped labels near zoom), folder **clusters** + label-propagation communities, **background Barnes–Hut layout** above 384 nodes streaming snapshots with a progress chip, layout cached by Message-ID between launches; **every release now ships a signed Android APK** (arm64-v8a, repo-borne release keystore, enforced by the finalizer); `--stress-graph N` + `--zoom` harness. Tests 291 → 304 | 2026-11-07 |
| **v2.9.1** | Nine QoL fixes from a critique pass: the sidebar footer literally rendered «стр. .eml» — now `стр. 3 из 6`; the search placeholder, empty-vault message and «New page» button are finally localized; no-date planning rows show «—» (format moved to a hover tooltip) instead of a clipped «YYYY-MM…»; graph labels carry 26 chars; **session restore** — the open page (by Message-ID) and view reopen on launch; word count in the page meta line («2 блока · 39 слов», RU plurals); **«/» focuses the sidebar search from anywhere** (un-collapses the sidebar if needed); ✕ button + Esc clear the search. Tests 286 → 291 | 2026-11-07 |
| **v2.9.0** | Blocks move three ways (hover toolbar ↑/⧉/↓, a full-height gutter grab strip, Alt+↑/↓), the unreachable topmost drag gap fixed; the canvas opens on content, keyboard zoom `+`/`−`/`Home`/`Ctrl+0`, minimap from any content; **cross-device sync** — two-way vault ↔ folder merge (LWW by mtime, 5 tests), a «Sync» button in the sidebar; Android begins (NativeActivity scaffold, debug-APK in CI, five cross-build obstacles fixed); **the legacy web engine removed** — the repo is the native shell only, CI runs native tests only. Tests 277 → 286 | 2026-11-07 |
| **v2.8.0** | Planning made clickable and the calendar made useful: every plan opens its page (row background, calendar chip, «+N», Gantt bar — five click-pipeline regression tests drive real pointer events); the calendar becomes two-pane — the month grid on the left, the focused day with full task rows and a quick add on the right, and a chip **dragged onto another day reschedules the plan**; Russian README restored (`README.ru.md`, the language switcher in both files actually works now); promo banner + social card. Tests 272 → 277 | 2026-11-07 |
| **v2.7.0** | Icon sets: **Nova** (new default), **Document**, **Capsule**, **custom PNG** — live taskbar/titlebar switching, palette commands + mark cycle, legacy `mascot` alias kept; **drag-to-reorder of blocks fixed** (dead since v2.2.1 — stale cleanup raced the landing; regression test drives a real pointer drag); README promo reel `demo.gif` (was referenced, never committed) + Nova hero + honest counts. Tests 268 → 272 | 2026-11-07 |
| **v2.6.0** | Freehand on the canvas: «Рисовать» toggle (Icon::Pen), decimated strokes as `{type:"ink"}` (bbox + relative points), polyline/dot rendering, persistent pen flag; the STT busy-flag test de-raced (was the red CI on v2.5.0). Tests 263 → 268 | 2026-11-07 |
| **v2.5.0** | Image nodes on the canvas: «Картинка» on the toolbar picks from the capsule's pictures or a file, the node references the attachment by cid (one copy of the bytes), letterboxed rendering with a quiet placeholder, double-click opens the viewer; page mode and block canvas share the ops. Tests 259 → 263 | 2026-11-07 |
| **v2.4.1** | Canvas toolbar adds spawn at the visible center (were pinned near the world origin — off-screen after panning: «при добавлении через кнопку нестабильно показывает»), +16 px cascade for consecutive adds; tests 255 → 259 | 2026-11-07 |
| **v2.4.0** | Page mode «Страница \| Канвас»: every page toggles between the block editor and a full-height canvas (v2.3 engine: pan/zoom, arrows, shapes, snap, minimap); diagrams persist as `page-canvas.json` inside the same `.eml`; page-link nodes open/create pages like `[[wiki-links]]`; IMAP sync off the UI thread, duplicate-proof downloads (content hashing + Message-Id names), working auto_sync; honest data dirs with `CAPSULECRAFT_DATA_DIR` / `CAPSULECRAFT_CONFIG_DIR` overrides | 2026-11-07 |
| **v2.3.0** | The canvas engine: node boards with pan/zoom, snapping, minimap and undo; sticky notes, shapes, arrows and free text as first-class canvas elements; the planning Gantt and the board share one zooming field language | 2026-11-07 |
| **v2.2.1** | Editor promises kept: «Вставить ниже ▸» expands the full block palette in the grip menu; Notion-style «+» appears in the gutter on hover and inserts below the hovered block; slash menu — typing «/» opens a live-filtered floating palette and converts the paragraph; drag-and-drop block reorder with an accent insertion line (the op wiring landed for real in v2.7.0); version manifests re-synced after the 2.1.0 stragglers | 2026-11-06 |
| **v2.2.0** | Obsidian-style theming: 8 complete theme presets, personal accent colour, 80–140 % interface scale, appearance picker in ⌘K; interactive bilingual onboarding tour (12 steps, try-it buttons, first-run auto-open); OCR diagnostics (model preflight + engine log tail in the error); refreshed real-app screenshots incl. a themes gallery | 2026-11-06 |
| **v2.1.0** | PDF pages render again (one pdfium binding per process); image block inserts a picture below any block with width/caption and viewer; OCR fixed (no invalid `-a`, real model id from `/v1/models`, 15-minute cold start, PDF page → OCR); English TTS voice Amy + STT language follows the locale; custom model folders for STT/TTS/OCR | 2026-11-05 |
| **v2.0.0** | Project Knowledge Engine: index any source tree into a `.capsule/` vault of `.eml` pages (incremental FNV-1a scan, signature/docstring parsing for 8 languages, tech-debt registry, zero-loss re-sync) + generated agent skills; folder folding in the sidebar | 2026-11-03 |
| **v1.12.2** | Fixed the ⚙ Integrations button doing nothing (action field lost in `ShellAction::absorb`); Integrations in the ⌘K palette; installers for every platform (Windows NSIS setup.exe, macOS universal .dmg, Linux .deb) | 2026-11-02 |
| **v1.12.1** | Native-only releases (Windows zip, Linux AppImage, macOS universal .app); fixed the Integrations modal swallowing clicks; TTS runtime pinned to the sherpa-onnx tag the FFI mirrors (v1.12.40); component URLs decoupled from release tags | 2026-11-02 |
| **v1.12.0** | Integrations: downloadable local OCR (Xiaomi-OCR-0 on the pure-Rust mistral.rs engine), whisper STT in-process, Russian TTS (piper via sherpa-onnx), native PDF + image viewers | 2026-11-01 |
| **v1.11.0** | Polish: multi-blocker tasks in the web Gantt editor; undo + marquee multi-select on the native whiteboard; seek + volume in native audio playback | 2026-11-01 |
| **v1.10.0** | Microphone recording from the native audio block (cpal → WAV, live meter); fixed audio file attachments never reaching the capsule; AppImage CI fix | 2026-11-01 |
| **v1.9.0** | Roadmap trio in the native shell: audio playback (rodio), OpenPGP `.eml.asc` encryption (rPGP), code execution + grid formulas (boa); full English UI with a purism test | 2026-10-31 |
| **v1.8.1** | Release pipeline rebuilt: native Windows portable build, pre-created release (no more lost artifacts), unified `SHA256SUMS.txt`, native test job in CI | 2026-10-27 |
| **v1.8.0** | Two-tier header, Zen focus mode, wide canvas; macOS arm64 builds; AppImage hardening | 2026-10-26 |
| **v1.7.0** | Built-in FAQ in the shell; no demo notes anywhere; README redrawn | 2026-10-25 |
| **v1.6.0** | Native standalone AppImage (zero bundled libraries) | 2026-10-25 |
| **v1.5.0** | Renamed to CapsuleCraft; native egui shell | 2026-10-23 |
| **v1.4.0** | Planning (Agenda/Kanban/Gantt/ICS); email import | 2026-10-22 |
| **v1.3.0** | Co-Thinker offline proposal engine | 2026-09-25 |
| **v1.2.0** | BM25 search; Linux installers | 2026-09-15 |
| **v1.1.0** | Real audio playback | 2026-09-05 |
| **v1.0.0** | First Tauri release | 2026-08-16 |

## Limitations (honest ones)

See [`LIMITATIONS.md`](LIMITATIONS.md). Notably: audio playback covers
WAV/MP3/OGG/FLAC (browser-recorded webm/opus needs conversion), the JS engine
runs no timed side effects or I/O, and sync is a two-way folder merge with no
built-in cloud transport.

## Roadmap

- ✅ v1.0 – v2.15 (current milestone): native-only shell, 8 themes + onboarding, planning (Agenda / Kanban / Gantt / calendar + ICS), graph at 200k pages, documents / LaTeX / PDF / draw.io / Office import (v2.14), project view, sidebar menu, saved views, bundles and templates (v2.15)
- ⬜ **Studio roadmap** — [`docs/ROADMAP.md`](docs/ROADMAP.md): project workspace view, project actions (verify, changed-since-index), saved views, split panes, HTML/PDF export, inline math in prose, diagram editing, hot-path performance (idle repaint, revision cache, incremental search)
- ✅ Native code execution (REPL / JS table formulas) — done in v1.9.0 (boa)
- ✅ Audio playback in the native shell — done in v1.9.0 (rodio)
- ✅ GPG-encrypted capsules — done in v1.9.0 (rPGP, passphrase `.eml.asc`)
- ✅ macOS native builds in CI (arm64 + x64 universal)
- ✅ Full theming (8 presets, accent, font scale) + onboarding tour — done in v2.2.0 (13 steps since v2.14)
- ⬜ Optional end-to-end-encrypted vault sync (tamper/censor-proof, still zero-cloud)

## Community

- 🐛 **Issues** — bugs and feature requests: [github.com/kostyk348/CapsuleCraft/issues](https://github.com/kostyk348/CapsuleCraft/issues)
- 🚀 **Releases** — installers for Windows, macOS and Linux, with `SHA256SUMS.txt` for every build: [github.com/kostyk348/CapsuleCraft/releases](https://github.com/kostyk348/CapsuleCraft/releases)
- 💬 **Discussions** — not enabled yet; open an issue and it will be routed.
- ✉️ **Telegram / X** — no official channel yet; if you mirror the releases somewhere, open an issue and the link will land here.

## Contributing

PRs welcome — see [`CONTRIBUTING.md`](CONTRIBUTING.md). Changes are tracked in
[`CHANGELOG.md`](CHANGELOG.md).

## Contributors

- **Konstantin** ([@kostyk348](https://github.com/kostyk348)) — creator, architecture, native shell, theming system, releases
- **kobaltGIT** ([@kobaltgit](https://github.com/kobaltgit)) — author of the **Project Knowledge Engine** (the codebase→knowledge-base pipeline: 8-language signature parser, incremental FNV-1a cache, `.capsule/` capsule generation, tech-debt registry, AI-skills scaffolding, folder folding — the heart of v2.0.0), the in-place rich text editor and block transformation, the two-tier header redesign with Zen focus mode and wide canvas, live vault watching, the offline Co-Thinker, MCP server, Obsidian importer, hierarchy drag & drop, IMAP sync, microphone recording, OpenPGP capsule encryption, grid formulas + code execution, the customizable brand icon, and the multi-platform release pipeline

## License

MITPA-1.3 — see [`LICENSE`](LICENSE).

<div align="center">

**CapsuleCraft** — your thoughts, stored as mail.

</div>

## 💬 Feedback wanted

If CapsuleCraft holds your thinking, a star helps other local-first people find it. Bug reports and format-longevity ideas are welcome in issues.
