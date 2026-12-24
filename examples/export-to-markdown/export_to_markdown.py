#!/usr/bin/env python3
"""Export a CapsuleCraft vault (.eml pages) to Markdown files.

Python 3 standard library only. The parser and block renderer mirror the
native CapsuleCraft app (``native/src/mime.rs`` and ``native/src/export.rs``):

* every native page is a MIME ``multipart/mixed`` message whose
  ``canvas_state.json`` part carries the block payload
  (``{"version", "generator", "messageId", "subject", "tags", "blocks"}``);
* ``X-Capsule-Tags`` is a comma-separated tag header;
* imported emails without a capsule payload fall back to their
  ``text/plain`` part (or their ``text/html`` part stripped to text);
* the page subject becomes the ``# Heading``, tags become YAML front matter,
  and every supported block type is rendered the same way the native
  Markdown exporter renders it.

Usage:
    python export_to_markdown.py <vault-dir> <out-dir>

Run ``python export_to_markdown.py --help`` for the argument summary.
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import quopri
import shlex
import sys
from html.parser import HTMLParser
from pathlib import Path

__version__ = "1.0.0"

CAPSULE_PARTS = ("canvas_state.json", "page-canvas.json")


# ── MIME parsing (mirrors native/src/mime.rs) ──────────────────────────────


def split_headers_body(raw: str) -> tuple[str, str]:
    """Split a MIME entity into its header block and body."""
    for separator in ("\r\n\r\n", "\n\n"):
        position = raw.find(separator)
        if position != -1:
            return raw[:position], raw[position + len(separator):]
    return raw, ""


def parse_headers(raw_headers: str) -> dict[str, str]:
    """Unfold and lowercase RFC 5322 headers (first occurrence wins)."""
    headers: dict[str, str] = {}
    last_key: str | None = None
    for line in raw_headers.splitlines():
        if line.startswith((" ", "\t")):
            if last_key is not None:
                headers[last_key] = headers[last_key] + " " + line.strip()
            continue
        if ":" in line:
            key, value = line.split(":", 1)
            last_key = key.strip().lower()
            headers[last_key] = value.strip()
    return headers


def decode_rfc2047(value: str) -> str:
    """Decode RFC 2047 encoded words (B and Q) using the stdlib codec table."""
    if "=?" not in value:
        return value
    try:
        from email.header import decode_header, make_header

        return str(make_header(decode_header(value)))
    except Exception:
        return value


def split_header_params(value: str) -> list[str]:
    """Split a header value on ``;`` outside of quoted strings."""
    parts: list[str] = []
    buffer: list[str] = []
    in_quotes = False
    escaped = False
    for char in value:
        if escaped:
            buffer.append(char)
            escaped = False
        elif char == "\\" and in_quotes:
            escaped = True
        elif char == '"':
            in_quotes = not in_quotes
            buffer.append(char)
        elif char == ";" and not in_quotes:
            parts.append("".join(buffer))
            buffer = []
        else:
            buffer.append(char)
    parts.append("".join(buffer))
    return parts


def parse_typed_header(value: str, default: str) -> tuple[str, dict[str, str]]:
    """Parse ``type; key="value"; flag`` into ``(type, {param: value})``."""
    parts = split_header_params(value or default)
    kind = parts[0].strip().lower() or default
    params: dict[str, str] = {}
    for chunk in parts[1:]:
        if "=" not in chunk:
            continue
        key, raw = chunk.split("=", 1)
        key = key.strip().lower()
        raw = raw.strip()
        if len(raw) >= 2 and raw[0] == '"' and raw[-1] == '"':
            raw = raw[1:-1].replace('\\"', '"').replace("\\\\", "\\")
        params[key] = raw
    return kind, params


def split_multipart(body: str, boundary: str) -> list[str]:
    """Return every part chunk between ``--boundary`` delimiters."""
    delimiter = "--" + boundary
    chunks = body.split(delimiter)
    parts: list[str] = []
    # chunks[0] is the preamble before the first delimiter.
    for chunk in chunks[1:]:
        part = chunk
        while part.startswith("\r\n"):
            part = part[2:]
        while part.startswith("\n"):
            part = part[1:]
        if not part or part.startswith("--"):
            continue
        parts.append(part)
    return parts


def collect_leaf_parts(headers: dict[str, str], body: str, depth: int = 0) -> list[tuple[dict[str, str], str]]:
    """Walk nested multipart entities and return every leaf ``(headers, body)``."""
    if depth > 8:
        return []
    mime, params = parse_typed_header(headers.get("content-type", ""), "text/plain")
    boundary = params.get("boundary")
    if mime.startswith("multipart/") and boundary:
        leaves: list[tuple[dict[str, str], str]] = []
        for chunk in split_multipart(body, boundary):
            raw_headers, raw_body = split_headers_body(chunk)
            part_headers = parse_headers(raw_headers)
            leaves.extend(collect_leaf_parts(part_headers, raw_body, depth + 1))
        return leaves
    # Strip the single framing newline that precedes the next boundary.
    if body.endswith("\r\n"):
        body = body[:-2]
    elif body.endswith("\n"):
        body = body[:-1]
    return [(headers, body)]


def decode_body(body: str, headers: dict[str, str], content_type: str) -> str:
    """Decode Content-Transfer-Encoding and charset of a text part."""
    encoding = headers.get("content-transfer-encoding", "").strip().lower()
    if encoding == "base64":
        compact = "".join(body.split())
        try:
            data = base64.b64decode(compact)
        except Exception:
            data = body.encode("utf-8", errors="replace")
    elif encoding == "quoted-printable":
        data = quopri.decodestring(body.encode("utf-8", errors="replace"))
    else:
        data = body.encode("utf-8", errors="replace")
    charset = parse_typed_header(content_type or "text/plain", "text/plain")[1].get("charset", "utf-8")
    try:
        return data.decode(charset, errors="replace")
    except LookupError:
        return data.decode("utf-8", errors="replace")


def part_filename(headers: dict[str, str], params: dict[str, str]) -> str:
    disposition_kind, disposition_params = parse_typed_header(
        headers.get("content-disposition", ""), "inline"
    )
    del disposition_kind
    return params.get("name") or disposition_params.get("filename") or disposition_params.get("name") or ""


def extract_capsule(parts: list[tuple[dict[str, str], str]]) -> tuple[dict | None, str | None]:
    """Return the parsed ``canvas_state.json`` payload, or ``(None, note)``."""
    note: str | None = None
    for headers, body in parts:
        content_type = headers.get("content-type", "")
        mime, params = parse_typed_header(content_type, "text/plain")
        if mime != "application/json":
            continue
        filename = part_filename(headers, params).strip().lower()
        if filename and filename not in CAPSULE_PARTS:
            continue
        text = decode_body(body, headers, content_type).strip()
        if not text:
            continue
        try:
            payload = json.loads(text)
        except json.JSONDecodeError as error:
            if filename == "canvas_state.json" or note is None:
                note = f"canvas_state.json is not valid JSON: {error}"
            continue
        if isinstance(payload, dict) and isinstance(payload.get("blocks"), list):
            return payload, None
        if filename == "canvas_state.json":
            note = "canvas_state.json has no blocks array; page kept read-only"
    return None, note


def find_text(body_parts: list[tuple[dict[str, str], str]], wanted_mime: str) -> str | None:
    """Return the first non-attachment text part of the requested MIME type."""
    for headers, body in body_parts:
        content_type = headers.get("content-type", "text/plain")
        mime, params = parse_typed_header(content_type, "text/plain")
        if mime != wanted_mime:
            continue
        disposition_kind, _ = parse_typed_header(headers.get("content-disposition", ""), "inline")
        if disposition_kind == "attachment":
            continue
        if part_filename(headers, params).strip().lower() in CAPSULE_PARTS:
            continue
        text = decode_body(body, headers, content_type)
        if text.strip():
            return text
    return None


class _HTMLText(HTMLParser):
    """Minimal HTML → plain text fallback for imported emails."""

    BLOCK_TAGS = {
        "p", "div", "br", "tr", "li", "h1", "h2", "h3", "h4", "h5", "h6",
        "table", "blockquote", "section", "article", "header", "footer",
        "ul", "ol", "pre", "hr",
    }
    SKIP_TAGS = {"script", "style", "head", "title"}

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.chunks: list[str] = []
        self.skip_depth = 0

    def handle_starttag(self, tag: str, attrs) -> None:
        if tag in self.SKIP_TAGS:
            self.skip_depth += 1
        elif tag in self.BLOCK_TAGS:
            self.chunks.append("\n")

    def handle_endtag(self, tag: str) -> None:
        if tag in self.SKIP_TAGS and self.skip_depth:
            self.skip_depth -= 1
        elif tag in self.BLOCK_TAGS:
            self.chunks.append("\n")

    def handle_data(self, data: str) -> None:
        if not self.skip_depth:
            self.chunks.append(data)


def html_to_text(html: str) -> str:
    parser = _HTMLText()
    try:
        parser.feed(html)
        parser.close()
    except Exception:
        return html
    lines = [line.strip() for line in "".join(parser.chunks).splitlines()]
    out: list[str] = []
    for line in lines:
        if line or (out and out[-1]):
            out.append(line)
    return "\n".join(out).strip()


# ── Markdown block rendering (mirrors native/src/export.rs) ─────────────────


def _s(data: dict, key: str) -> str:
    value = data.get(key)
    return value if isinstance(value, str) else ""


def _t(data: dict, key: str) -> str:
    return _s(data, key).strip()


def _int(value, default: int | None = None) -> int | None:
    if isinstance(value, bool) or not isinstance(value, int):
        return default
    return value


def markdown_table(rows) -> str:
    cells: list[list[str]] = []
    for row in rows if isinstance(rows, list) else []:
        if not isinstance(row, list):
            cells.append([])
            continue
        converted: list[str] = []
        for cell in row:
            if cell is None:
                raw = ""
            elif isinstance(cell, str):
                raw = cell
            else:
                raw = json.dumps(cell, ensure_ascii=False, separators=(",", ":"))
            raw = raw.replace("|", "\\|").replace("\r", "").replace("\n", "<br>").strip()
            converted.append(raw)
        cells.append(converted)
    columns = max((len(row) for row in cells), default=0)
    if columns == 0:
        return ""
    out: list[str] = []
    for index, row in enumerate(cells):
        out.append("| " + " | ".join(row[column] if column < len(row) else "" for column in range(columns)) + " |")
        if index == 0:
            out.append("| " + " | ".join("---" for _ in range(columns)) + " |")
    return "\n".join(out) + "\n"


def render_block(block, out: list[str]) -> None:
    if not isinstance(block, dict):
        return
    kind = block.get("type") if isinstance(block.get("type"), str) else "unknown"
    data = block.get("data") if isinstance(block.get("data"), dict) else {}

    if kind == "heading":
        level = max(1, min(3, _int(data.get("level"), 1)))
        out.append("#" * (level + 1) + " " + _t(data, "text") + "\n\n")
    elif kind == "paragraph":
        body = _t(data, "text")
        if body:
            out.append(body + "\n\n")
    elif kind == "todo_list":
        title = _t(data, "title")
        if title:
            out.append(f"**{title}**\n\n")
        items = data.get("items")
        if isinstance(items, list):
            for item in items:
                if not isinstance(item, dict):
                    continue
                status = item.get("status")
                if isinstance(status, str):
                    checked = status == "done"
                else:
                    checked = item.get("done") is True
                line = f"- [{'x' if checked else ' '}] {_s(item, 'text')}"
                meta: list[str] = []
                due = item.get("due")
                if isinstance(due, str):
                    meta.append(f"due {due}")
                days = _int(item.get("remindDaysBefore"))
                if days is not None and days >= 0:
                    meta.append(f"remind {days}d before")
                priority = item.get("priority")
                if isinstance(priority, str) and priority and priority != "normal":
                    meta.append(priority)
                if meta:
                    line += " _(" + ", ".join(meta) + ")_"
                out.append(line + "\n")
            out.append("\n")
    elif kind == "callout":
        title = _t(data, "title")
        if title:
            out.append(f"> **{title}**\n>\n")
        for line in _t(data, "content").splitlines():
            out.append("> " + line + "\n")
        out.append("\n")
    elif kind == "code_repl":
        language = _t(data, "language")
        out.append("```" + (language or "text") + "\n" + _t(data, "code") + "\n```\n\n")
    elif kind == "data_grid_view":
        source = _t(data, "source_cid")
        sheet = _t(data, "sheet")
        header = "> 📊 **Data table**"
        if sheet:
            header += f" — sheet: {sheet}"
        rows = data.get("rows")
        has_rows = isinstance(rows, list) and len(rows) > 0
        if has_rows:
            if source:
                header += f" · source: `{source}`"
            out.append(header + "\n\n")
            out.append(markdown_table(rows))
            out.append("\n")
        else:
            out.append(header + f" — source attachment: `{source or 'none'}`\n\n")
    elif kind == "math":
        body = _t(data, "content")
        if not body:
            return
        display = data.get("display")
        display = display if isinstance(display, bool) else True
        if display:
            out.append(f"$$\n{body}\n$$\n\n")
        else:
            out.append(f"${body}$\n\n")
    elif kind == "pdf_embed":
        source = _t(data, "cid")
        page = _int(data.get("page"))
        page = page + 1 if page is not None and page >= 0 else 1
        out.append(f"> 📄 **PDF** — attachment: `{source or 'none'}` (p. {page})\n\n")
    elif kind == "drawio":
        caption = _t(data, "caption")
        if caption:
            out.append(f"**{caption}**\n\n")
        out.append("> 🧭 **draw.io diagram**\n\n```xml\n" + _t(data, "content") + "\n```\n\n")
    elif kind == "audio_note":
        duration = _t(data, "duration")
        transcript = _t(data, "transcript")
        out.append(f"> 🎧 **Audio note** ({duration})\n>\n> {transcript}\n\n")
    elif kind == "interactive_canvas":
        out.append("> 🧩 **Whiteboard**\n\n")
        elements = data.get("elements")
        if isinstance(elements, list):
            for element in elements:
                if not isinstance(element, dict):
                    continue
                element_kind = element.get("type") if isinstance(element.get("type"), str) else "element"
                out.append(f"- {element_kind}: {_s(element, 'text')}\n")
            out.append("\n")
    elif kind == "ai_opponent_block":
        claim = _t(data, "sourceClaim")
        if claim:
            out.append(f"**Claim:** {claim}\n\n")
        for line in _t(data, "criticism").splitlines():
            out.append("> " + line + "\n")
        out.append("\n")
    else:
        out.append(f"<!-- preserved block: {kind} -->\n\n")


# ── Page assembly ───────────────────────────────────────────────────────────


def parse_tags(raw: str | None) -> list[str]:
    if not raw:
        return []
    tags: list[str] = []
    for tag in raw.split(","):
        tag = tag.strip()
        if tag:
            tags.append(tag)
    return tags


def yaml_scalar(value: str) -> str:
    # JSON double-quoted strings are valid YAML double-quoted scalars.
    return json.dumps(value, ensure_ascii=False)


def parse_page(raw: str, fallback_stem: str) -> dict:
    """Parse one .eml text into page metadata and Markdown body blocks."""
    raw_headers, raw_body = split_headers_body(raw)
    headers = parse_headers(raw_headers)
    top_content_type = headers.get("content-type", "text/plain")
    parts = collect_leaf_parts(headers, raw_body) if top_content_type else [(headers, raw_body)]

    canvas, note = extract_capsule(parts)

    if canvas is not None:
        subject = headers.get("subject")
        if subject is None:
            subject = canvas.get("subject") if isinstance(canvas.get("subject"), str) else ""
        subject = decode_rfc2047(subject)
        tags_header = headers.get("x-capsule-tags")
        if tags_header is not None:
            tags = parse_tags(tags_header)
        else:
            canvas_tags = canvas.get("tags")
            tags = [t for t in canvas_tags if isinstance(t, str)] if isinstance(canvas_tags, list) else []
        block_list = canvas.get("blocks") if isinstance(canvas.get("blocks"), list) else []
        chunks: list[str] = []
        for block in block_list:
            render_block(block, chunks)
        body = "".join(chunks)
        message_id = headers.get("message-id") or (
            canvas.get("messageId") if isinstance(canvas.get("messageId"), str) else ""
        ) or f"<{fallback_stem}@vault.local>"
        has_body = bool(body)
    else:
        subject = decode_rfc2047(headers.get("subject", ""))
        tags = parse_tags(headers.get("x-capsule-tags"))
        has_body = False
        plain = find_text(parts, "text/plain")
        if plain is not None:
            body = plain.strip() + "\n\n"
            has_body = bool(plain.strip())
        else:
            html = find_text(parts, "text/html")
            stripped = html_to_text(html) if html else ""
            body = (stripped + "\n\n") if stripped else ""
            has_body = bool(stripped)
        message_id = headers.get("message-id") or f"<{fallback_stem}@vault.local>"

    title = subject.strip() or "Untitled"
    while body.endswith("\n\n\n"):
        body = body[:-1]

    from_value = decode_rfc2047(headers.get("from", "Unknown <unknown@local>")).strip()
    date_value = headers.get("date", "").strip()
    status_value = headers.get("x-capsule-status", "Active").strip()

    lines: list[str] = ["---"]
    lines.append(f"title: {yaml_scalar(title)}")
    lines.append(f"from: {yaml_scalar(from_value)}")
    lines.append(f"date: {yaml_scalar(date_value)}")
    lines.append(f"status: {yaml_scalar(status_value)}")
    lines.append(f"message_id: {yaml_scalar(message_id)}")
    if tags:
        lines.append("tags:")
        for tag in tags:
            lines.append(f"  - {yaml_scalar(tag.lstrip('#').strip())}")
    else:
        lines.append("tags: []")
    lines.append("---")
    lines.append("")
    lines.append(f"# {title}")
    lines.append("")
    page = "\n".join(lines) + "\n" + body
    if not page.endswith("\n"):
        page += "\n"
    return {"markdown": page, "note": note, "native": canvas is not None, "has_body": has_body}


def markdown_relative_path(relative_eml: Path, used: set[str]) -> Path:
    """Map a vault-relative ``.eml`` path to a deterministic ``.md`` path.

    Mirrors ``markdown_relative_path`` in ``native/src/export.rs``: folders are
    preserved, path traversal components are dropped, and case-insensitive
    name collisions get a ``-2``, ``-3``, … suffix.
    """
    parts = [part for part in relative_eml.parts if part not in ("", ".", "..")]
    name = parts[-1] if parts else "untitled.eml"
    stem = name[:-4] if name.lower().endswith(".eml") else name
    stem = stem if stem.strip() else "untitled"
    folder = Path(*parts[:-1]) if len(parts) > 1 else Path()
    candidate = folder / f"{stem}.md"
    counter = 2
    while candidate.as_posix().lower() in used:
        candidate = folder / f"{stem}-{counter}.md"
        counter += 1
    used.add(candidate.as_posix().lower())
    return candidate


def convert_vault(vault_dir: Path, out_dir: Path) -> tuple[int, int, list[str]]:
    """Walk the vault recursively, convert every ``.eml`` page to Markdown."""
    converted = 0
    skipped = 0
    errors: list[str] = []
    used: set[str] = set()

    for root, dirs, files in os.walk(vault_dir):
        dirs.sort()
        files.sort()
        for name in files:
            path = Path(root) / name
            if path.suffix.lower() != ".eml":
                skipped += 1
                continue
            relative = path.relative_to(vault_dir)
            destination_rel = markdown_relative_path(relative, used)
            destination = out_dir / destination_rel
            try:
                raw = path.read_bytes().decode("utf-8", errors="replace")
                page = parse_page(raw, relative.stem)
                if not page["has_body"]:
                    errors.append(f"{relative.as_posix()}: no capsule payload or text body")
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_text(page["markdown"], encoding="utf-8", newline="\n")
                converted += 1
            except OSError as error:
                errors.append(f"Cannot write {destination}: {error}")
            except Exception as error:  # defensive: one bad page never aborts the vault
                errors.append(f"{relative.as_posix()}: {error}")
    return converted, skipped, errors


def invoked_command() -> str:
    """Reconstruct the command line that launched this script."""
    program = Path(sys.executable).name
    return " ".join(shlex.quote(part) for part in [program, *sys.argv])


def main(argv: list[str] | None = None) -> int:
    if argv is not None:
        sys.argv = [sys.argv[0], *argv]
    parser = argparse.ArgumentParser(
        description="Export a CapsuleCraft vault (.eml pages) to Markdown files."
    )
    parser.add_argument("vault", help="CapsuleCraft vault folder containing .eml pages")
    parser.add_argument("out", help="output folder for the .md files")
    args = parser.parse_args()

    vault_dir = Path(args.vault)
    out_dir = Path(args.out)
    if not vault_dir.is_dir():
        print(f"Error: vault folder not found: {vault_dir}", file=sys.stderr)
        return 1
    try:
        out_dir.mkdir(parents=True, exist_ok=True)
    except OSError as error:
        print(f"Error: cannot create export folder {out_dir}: {error}", file=sys.stderr)
        return 1

    converted, skipped, errors = convert_vault(vault_dir, out_dir)
    print(f"Exported {converted} page(s) from {vault_dir} to {out_dir}")
    if skipped:
        print(f"Skipped {skipped} non-.eml file(s)")
    if errors:
        print(f"Warnings ({len(errors)}):", file=sys.stderr)
        for error in errors:
            print(f"  • {error}", file=sys.stderr)
    print(f"Command: {invoked_command()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
