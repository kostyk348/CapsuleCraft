# Export a CapsuleCraft vault to Markdown (standalone example)

A small, dependency-free Python script that converts a CapsuleCraft vault
(`.eml` pages) into plain Markdown files — the same idea as the built-in
`--export-markdown` command in the native app, kept deliberately small so it
can be read, copied and adapted in one sitting.

- **Python 3 standard library only** (no pip install; verified on Python 3.14.9).
- **Reads the real CapsuleCraft `.eml` layout** (`native/src/mime.rs`):
  a `multipart/mixed` root, a `multipart/alternative` payload with a
  `canvas_state.json` part holding `{"version", "generator", "messageId",
  "subject", "tags", "blocks"}`, an HTML fallback part, and optional
  `X-Capsule-Tags` / `X-Capsule-Page-Parent` / `X-Capsule-Status` headers.
- **Block rendering mirrors the native exporter** (`native/src/export.rs`):
  headings, paragraphs, task lists, callouts, code blocks, inline data-grid
  tables, math, PDF/draw.io/audio/whiteboard/AI-opponent blocks, and unknown
  blocks preserved as `<!-- preserved block: … -->` comments.
- **Plain emails still export**: pages without a capsule payload (imported
  mail) fall back to their `text/plain` part, or to `text/html` stripped to
  text, with `Content-Transfer-Encoding` (base64 / quoted-printable) and
  charset decoded.

## Usage

```bash
python export_to_markdown.py <vault-dir> <out-dir>
```

Run it from this directory (or pass paths to the script):

```bash
python export_to_markdown.py sample-vault sample-out
```

What it does:

1. Walks `<vault-dir>` recursively in sorted order (deterministic).
2. Converts every file whose extension is `.eml` (case-insensitive) and
   **skips all other files** (they are counted in the summary).
3. Parses the headers (unfolding folded lines, decoding RFC 2047 `=?…?=` words
   in `Subject` / `From`), finds the capsule payload, and renders the page:
   - YAML front matter from the page metadata and **`X-Capsule-Tags`**
     (falling back to the `tags` array inside `canvas_state.json`);
   - the subject as a `# Heading`;
   - the block content as Markdown text.
4. Writes each page to `<out-dir>/<same relative folder>/<same stem>.md`,
   preserving the vault's folder structure (like the native exporter).
   Collisions on a case-insensitive match get a `-2`, `-3`, … suffix so one
   page never overwrites another.
5. Prints a summary: converted page count, skipped non-`.eml` count, and the
   exact command line used. Per-file problems are printed as warnings on
   stderr.

### Front matter

```yaml
---
title: "Welcome to CapsuleCraft"
from: "Local user <user@capsuleos.local>"
date: "Mon, 26 Oct 2026 09:00:00 +0300"
status: "Active"
message_id: "<welcome@capsuleos.local>"
tags:
  - "start"
  - "capsulecraft"
---
```

Values are emitted as JSON/YAML double-quoted scalars, so quotes, colons,
Cyrillic and other non-ASCII text survive intact. Leading `#` on a tag is
stripped (`X-Capsule-Tags: #work, проект` → `work`, `проект`). Pages without
tags get `tags: []`.

## Run on the bundled sample vault

`sample-vault/` contains three valid CapsuleCraft `.eml` fixtures written in
the native serialization format (CRLF, `BOUNDARY_ROOT_…` /
`BOUNDARY_PAYLOAD_…`, pretty-printed `canvas_state.json`, HTML alternative)
plus one non-`.eml` file to demonstrate skipping:

```
sample-vault/
├── welcome.eml                    # paragraphs, heading, task list, wikilink
├── notes/
│   ├── roadmap-q4.eml             # tasks with due/priority/remind, callout, code, math, unknown block
│   ├── meeting-2026-10-20.eml     # RFC 2047 Cyrillic subject, data_grid_view table, follow-ups
│   └── scratch.txt                # not a .eml → skipped
```

Command, run from `examples/export-to-markdown/`:

```bash
python export_to_markdown.py sample-vault sample-out
```

Actual output:

```text
Exported 3 page(s) from sample-vault to sample-out
Skipped 1 non-.eml file(s)
Command: python.exe export_to_markdown.py sample-vault sample-out
```

Resulting tree:

```text
sample-out/
├── welcome.md
└── notes/
    ├── roadmap-q4.md
    └── meeting-2026-10-20.md
```

Excerpt — the real generated `sample-out/welcome.md`:

```markdown
---
title: "Welcome to CapsuleCraft"
from: "Local user <user@capsuleos.local>"
date: "Mon, 26 Oct 2026 09:00:00 +0300"
status: "Active"
message_id: "<welcome@capsuleos.local>"
tags:
  - "start"
  - "capsulecraft"
---

# Welcome to CapsuleCraft

Every page in this vault is a real .eml file on disk — open the folder in any mail client and your notes are simply emails.

### Where to look first

**First steps**

- [ ] Skim the FAQ (F1) — storage and search explained
- [x] Press Ctrl+K and browse the command palette
- [ ] Open the graph view and follow a few links _(high)_

The capsule payload lives in the `canvas_state.json` MIME part; this exporter renders it as Markdown and turns `X-Capsule-Tags` into YAML front matter. See [[Roadmap Q4 — release train]] for what ships next.
```

`sample-out/notes/meeting-2026-10-20.md` shows the RFC 2047 subject decoding
(`# Встреча: синхронизация vault`) and the inline grid table:

```markdown
> 📊 **Data table** — sheet: Q4 · source: `budget.xlsx@capsuleos`

| Item | Owner | Due |
| --- | --- | --- |
| Rotate IMAP app password | ops | 2026-11-12 |
| Draft migration chapter | docs | 2026-11-20 |
| Review \| approve | both | 2026-11-24 |
```

## Built-in native CLI (full implementation)

This script is an example, not the product. CapsuleCraft itself ships the same
export inside the native binary, with the complete Rust block renderer and
vault loader:

```bash
capsuleos-native --export-markdown <out> --vault <vault>
```

(`export-markdown <out> --vault <vault>` without the leading `--` is accepted
as an alias; the vault defaults to the active vault when `--vault` is omitted.
The command prints `Exported N page(s) from <vault> to <out>` and exits without
opening a window.) Use the built-in command for real backups/migrations; use
this directory when you want a readable, hackable reference in Python that
runs anywhere without building the Rust crate.

## Conversion rules (same as `native/src/export.rs`)

| Block `type`           | Markdown output                                                                 |
| ---------------------- | ------------------------------------------------------------------------------- |
| `heading`              | `##`–`####` (level clamped to 1–3, shifted under the `#` page title)             |
| `paragraph`            | text as-is                                                                        |
| `todo_list`            | `**title**`, then `- [x]` / `- [ ]`; meta `_(due …, remind Nd before, high)_`     |
| `callout`              | `> **title**` + `>` + quoted content lines                                       |
| `code_repl`            | fenced ```` ```lang ```` block (language or `text`)                              |
| `data_grid_view`       | `> 📊 **Data table** — sheet: … · source: …` + GitHub pipe table (inline rows)   |
| `math`                 | `$$ … $$` (display) or `$ … $` (inline)                                          |
| `pdf_embed`            | ``> 📄 **PDF** — attachment: `cid` (p. N)``                                         |
| `drawio`               | optional bold caption + `> 🧭 **draw.io diagram**` + ```` ```xml ```` block        |
| `audio_note`           | `> 🎧 **Audio note** (duration)` + `>` + transcript                               |
| `interactive_canvas`   | `> 🧩 **Whiteboard**` + `- type: text` lines                                      |
| `ai_opponent_block`    | `**Claim:** …` + quoted criticism lines                                           |
| anything else          | `<!-- preserved block: <type> -->`                                                |

External emails (no `canvas_state.json`) use their `text/plain` part if
present, otherwise their `text/html` part stripped to text; their subject is
still the `#` heading and any `X-Capsule-Tags` header becomes front matter.

## Limits (honest scope of the example)

- **Not a full exporter replacement.** Attachments are not extracted, listed
  or unpacked; the page-mode `page-canvas.json` diagram part is ignored. Use
  the built-in `capsuleos-native --export-markdown` for a complete vault
  export (it lists attachments on each page and keeps the `.eml` files as the
  full-fidelity copy).
- **Inline tables only.** A `data_grid_view` without inline `rows` is emitted
  as the native Markdown exporter does (`source attachment: cid`) — CSV /
  XLSX attachment rows are not read from the attachment payload. The HTML
  exporter in the app does render CSV attachments; this Markdown example does
  not.
- **Plain/HTML fallback is intentionally simple.** HTML is stripped to text
  with `html.parser` (block tags become line breaks, `script`/`style` dropped)
  rather than a full HTML-to-Markdown converter. The raw `.eml` is decoded as
  UTF-8; bodies carried as base64 or quoted-printable in another charset are
  decoded via Python's codec table, but a raw 8-bit non-UTF-8 body is only
  best-effort.
- **Block fidelity follows the Markdown exporter, not the GUI.** Math is
  emitted as LaTeX source (`$$…$$`), draw.io as XML source, wikilinks stay as
  `[[…]]` text, unknown block types are preserved as HTML comments instead of
  being dropped.
- **No metadata beyond front matter.** `X-Capsule-Page-Parent`, `In-Reply-To`
  and `References` are parsed as ordinary headers but not rendered as a thread
  view; `page-canvas.json` and other JSON parts are skipped.
- **Exit status.** The script returns `1` only for fatal argument/vault
  errors (missing vault, unwritable output folder). Per-file issues (no
  payload or body at all, write failure) are reported as `Warnings (N):` on
  stderr and do not abort the rest of the vault, mirroring the native CLI's
  warning behavior. A page with no body is still written with its heading and
  front matter.
