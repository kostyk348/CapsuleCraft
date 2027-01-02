//! Paste-box parser (issue #80 core): pure text → Capsule block JSON.
//!
//! `parse_pasted_blocks` turns pasted Markdown / LLM output / CSV / TSV into
//! native Capsule blocks in document order. It is a pure, UI-free function so
//! the shell can append the returned blocks to the open page:
//!
//! - ATX headings `#`/`##`/`###` → `heading` (`data: {level 1..=3, text}`);
//!   deeper levels clamp to 3.
//! - Task lines `- [ ]`, `- [x]`, `* [ ]` group into one `todo_list`
//!   (`data: {title, items: [{id, text, done, status}]}`).
//! - Plain bullet / numbered lists stay as `paragraph` text (lines joined
//!   with `\n`), never todo lists.
//! - Blockquote groups `>` → `callout` (`data: {title, content, icon, tone}`);
//!   a leading `[!TYPE] Title` header sets tone/icon/title.
//! - Fenced code ```` ```lang ```` → `code_repl` (`data: {language, code}`);
//!   an empty info string defaults to `text` and `mermaid` stays `mermaid`.
//! - Display math `$$…$$` / `\[…\]` alone on its line(s) → `math`
//!   (`data: {content, display: true}`); inline `$…$` is left untouched in
//!   paragraph text.
//! - Markdown pipe tables (header + separator row) → `data_grid_view` with
//!   inline `data.rows` (`view: "table"`, `imported_from: "paste"`,
//!   `format: "markdown"`).
//! - A standalone CSV/TSV blob (≥2 rows, ≥2 columns, rectangular, RFC-4180
//!   quoted fields honored) → one `data_grid_view` (`format: "csv"`/`"tsv"`).
//!
//! Return value: `None` when the input is empty/whitespace or plain
//! unstructured prose (no recognized construct), `Some(blocks)` otherwise.
//! Once any construct is recognized, the intermediate paragraphs are emitted
//! too so document order is preserved.
//!
//! Limits: input is capped at [`MAX_PASTE_CHARS`] Unicode scalar values
//! (prefix kept, cut on a char boundary — never split mid-UTF-8); parsed on
//! that prefix, so an unterminated fence/math block closes at end of input.
//! Tables keep at most [`MAX_TABLE_ROWS`] rows and [`MAX_TABLE_COLS`] columns;
//! a clipped table gets `data.truncated: true`. Ragged rows are padded to the
//! widest row. Block ids come from [`crate::mime::new_block_id`] and todo item
//! ids are positional (`task_0`, `task_1`, …).

use serde_json::{json, Value};

use crate::mime::new_block_id;

/// Hard cap on pasted input, counted in Unicode scalar values (chars).
const MAX_PASTE_CHARS: usize = 200_000;
/// Hard cap on rows kept in one pasted table.
const MAX_TABLE_ROWS: usize = 5000;
/// Hard cap on columns kept in one pasted table.
const MAX_TABLE_COLS: usize = 128;

/// Parse pasted text into Capsule blocks. See the module docs for the exact
/// mapping, limits and the `None` (plain unstructured text) contract.
pub fn parse_pasted_blocks(text: &str) -> Option<Vec<Value>> {
    let text = cap_input(text);
    if text.trim().is_empty() {
        return None;
    }
    // A standalone delimited blob (CSV/TSV) is only considered when the text
    // carries no Markdown structure at all; otherwise the line parser runs.
    if !looks_like_markdown(text) {
        if let Some(block) = standalone_table_block(text) {
            return Some(vec![block]);
        }
    }
    parse_markdown(text)
}

/// Keep at most [`MAX_PASTE_CHARS`] chars of the input, cutting on a char
/// boundary so the result is always valid UTF-8.
fn cap_input(text: &str) -> &str {
    // Byte length bounds char count from above: a short byte slice is always
    // within the char budget.
    if text.len() <= MAX_PASTE_CHARS {
        return text;
    }
    match text.char_indices().nth(MAX_PASTE_CHARS) {
        Some((byte_index, _)) => &text[..byte_index],
        None => text,
    }
}

/// True when the text starts (any line) with a Markdown construct this parser
/// recognizes, or with a list/bullet marker. Used to decide whether a
/// standalone CSV/TSV detection is allowed to claim the whole input.
fn looks_like_markdown(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("```")
            || is_display_math_start(trimmed)
            || contains_llm_delimiters(trimmed)
            || trimmed.starts_with('>')
            || trimmed.starts_with('|')
            || parse_atx_heading(trimmed).is_some()
            || is_task_line(trimmed)
            || is_plain_list_line(trimmed)
    })
}

/// True when `line` starts a display-math construct: `$$…$$`, `\[…\]`, or a
/// LaTeX display environment such as `\begin{equation}`.
fn is_display_math_start(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("$$")
        || trimmed.starts_with("\\[")
        || parse_display_env_open(trimmed).is_some()
}

/// True when the text carries an LLM-style LaTeX delimiter (`\(`, `\)`, `\[`,
/// `\]`, `$$`) that should be normalized inside paragraph text.
fn contains_llm_delimiters(text: &str) -> bool {
    text.contains("\\(")
        || text.contains("\\)")
        || text.contains("\\[")
        || text.contains("\\]")
        || text.contains("$$")
}

/// Supported LaTeX display-math environments recognised as `math` blocks.
const DISPLAY_ENVS: &[&str] = &[
    "equation",
    "equation*",
    "displaymath",
    "align",
    "align*",
    "gather",
    "gather*",
    "multline",
    "multline*",
    "eqnarray",
    "eqnarray*",
];

/// `\begin{env}rest` where `env` is a supported display-math environment →
/// `(env, rest)`.
fn parse_display_env_open(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start().strip_prefix("\\begin{")?;
    let end = rest.find('}')?;
    let env = &rest[..end];
    if !DISPLAY_ENVS.contains(&env) {
        return None;
    }
    Some((env, &rest[end + 1..]))
}

fn parse_markdown(text: &str) -> Option<Vec<Value>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks: Vec<Value> = Vec::new();
    let mut structured = false;
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // 1. Fenced code block.
        if trimmed.starts_with("```") {
            let (language, code, next) = collect_fenced_code(&lines, i);
            blocks.push(code_block(&language, &code));
            structured = true;
            i = next;
            continue;
        }

        // 2. Display math ($$ … $$, \[ … \], \begin{env} … \end{env}) standing
        //    on its own line(s).
        if is_display_math_start(trimmed) {
            if let Some((content, next)) = collect_display_math(&lines, i) {
                blocks.push(math_block(&content));
                structured = true;
                i = next;
                continue;
            }
        }

        // 3. ATX heading.
        if let Some((level, heading)) = parse_atx_heading(trimmed) {
            blocks.push(heading_block(level, heading));
            structured = true;
            i += 1;
            continue;
        }

        // 4. Markdown pipe table (header + separator row).
        if is_pipe_table_start(&lines, i) {
            let (rows, next) = collect_pipe_table(&lines, i);
            blocks.push(grid_block(rows, "markdown"));
            structured = true;
            i = next;
            continue;
        }

        // 5. Task list group.
        if is_task_line(trimmed) {
            let mut items = Vec::new();
            while i < lines.len() {
                let Some((done, item_text)) = parse_task_line(lines[i].trim()) else {
                    break;
                };
                items.push(task_item(items.len(), item_text, done));
                i += 1;
            }
            blocks.push(todo_block(items));
            structured = true;
            continue;
        }

        // 6. Blockquote group → callout.
        if trimmed.starts_with('>') {
            let (title, content, tone, icon, next) = collect_blockquote(&lines, i);
            blocks.push(callout_block(title, content, tone, icon));
            structured = true;
            i = next;
            continue;
        }

        // 7. Plain bullet / numbered list → paragraph text, kept verbatim.
        if is_plain_list_line(trimmed) {
            let mut list_lines: Vec<&str> = Vec::new();
            while i < lines.len() {
                let current = lines[i].trim();
                if current.is_empty() || !is_plain_list_line(current) {
                    break;
                }
                list_lines.push(current);
                i += 1;
            }
            blocks.push(paragraph_block(&list_lines.join("\n")));
            structured = true;
            continue;
        }

        // 8. Paragraph: consecutive non-blank lines until the next construct.
        let start = i;
        let mut para_lines: Vec<&str> = Vec::new();
        while i < lines.len() {
            let current = lines[i].trim();
            if current.is_empty() {
                break;
            }
            // `i > start` guarantees progress even for a delimiter line whose
            // construct collector declined (e.g. an empty `$$` pair).
            if i > start && starts_block(&lines, i) {
                break;
            }
            para_lines.push(current);
            i += 1;
        }
        let paragraph = para_lines.join("\n");
        if !paragraph.is_empty() {
            if normalize_latex_delimiters(&paragraph) != paragraph {
                // LLM-style delimiters normalized inside prose make the paste
                // structured even without another Markdown construct.
                structured = true;
            }
            blocks.push(paragraph_block(&paragraph));
        }
    }

    if structured {
        Some(blocks)
    } else {
        None
    }
}

/// True when `lines[idx]` begins a Markdown construct (used to end a
/// paragraph).
fn starts_block(lines: &[&str], idx: usize) -> bool {
    let trimmed = lines[idx].trim();
    trimmed.starts_with("```")
        || is_display_math_start(trimmed)
        || parse_atx_heading(trimmed).is_some()
        || is_pipe_table_start(lines, idx)
        || is_task_line(trimmed)
        || trimmed.starts_with('>')
        || is_plain_list_line(trimmed)
}

// ---------------------------------------------------------------------------
// Headings, task lines, lists, blockquotes
// ---------------------------------------------------------------------------

/// `# Text` … `###### Text` → (level clamped 1..=3, text). Requires whitespace
/// after the hash run and a non-empty title, so `#tag` is not a heading.
fn parse_atx_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim();
    if text.is_empty() {
        return None;
    }
    Some((hashes.min(3) as u8, text))
}

fn is_task_line(line: &str) -> bool {
    parse_task_line(line).is_some()
}

/// Parse `- [ ] text`, `- [x] text`, `* [ ] text`, `* [X] text`.
fn parse_task_line(line: &str) -> Option<(bool, String)> {
    let trimmed = line.trim();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?;
    let rest = rest.strip_prefix('[')?;
    let (done, after) = if let Some(after) = rest.strip_prefix(' ') {
        (false, after)
    } else if let Some(after) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
        (true, after)
    } else {
        return None;
    };
    let after = after.strip_prefix(']')?;
    if !(after.is_empty() || after.starts_with(' ') || after.starts_with('\t')) {
        return None;
    }
    Some((done, after.trim().to_string()))
}

/// Plain bullet (`- `, `* `, `+ `) or numbered (`1. `, `1) `) list line. Task
/// lines are excluded: they belong to `todo_list`.
fn is_plain_list_line(line: &str) -> bool {
    let trimmed = line.trim();
    if is_task_line(trimmed) {
        return false;
    }
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            if !rest.trim().is_empty() {
                return true;
            }
        }
    }
    let digits = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if let Some(rest) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
            if (rest.starts_with(' ') || rest.starts_with('\t')) && !rest.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

/// Gather consecutive `>` lines into (title, content, tone, icon, next_index).
fn collect_blockquote(lines: &[&str], start: usize) -> (String, String, &'static str, &'static str, usize) {
    let mut quote_lines: Vec<String> = Vec::new();
    let mut i = start;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if !trimmed.starts_with('>') {
            break;
        }
        let after = trimmed.strip_prefix('>').unwrap_or(trimmed);
        let after = after.strip_prefix(' ').unwrap_or(after);
        quote_lines.push(after.trim_end().to_string());
        i += 1;
    }

    let mut title = String::new();
    let mut tone = "blue";
    let mut icon = "info";
    if let Some((kind, header_title)) = quote_lines
        .first()
        .and_then(|first| parse_callout_header(first))
    {
        quote_lines.remove(0);
        let lower = kind.to_ascii_lowercase();
        (tone, icon) = match lower.as_str() {
            "note" | "info" => ("blue", "info"),
            "tip" | "success" => ("emerald", "lightbulb"),
            "warning" | "caution" | "danger" => ("amber", "alert"),
            "error" | "failure" | "bug" => ("rose", "alert"),
            "question" | "faq" => ("purple", "info"),
            "quote" => ("blue", "quote"),
            _ => ("blue", "info"),
        };
        title = if header_title.is_empty() {
            kind
        } else {
            header_title
        };
    }

    let content = quote_lines.join("\n").trim().to_string();
    (title, content, tone, icon, i)
}

/// `[!TYPE] optional title` → (type, title).
fn parse_callout_header(line: &str) -> Option<(String, String)> {
    let rest = line.trim_start().strip_prefix("[!")?;
    let end = rest.find(']')?;
    let kind = rest[..end].trim();
    if kind.is_empty()
        || !kind
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return None;
    }
    Some((kind.to_string(), rest[end + 1..].trim().to_string()))
}

// ---------------------------------------------------------------------------
// Fenced code and display math
// ---------------------------------------------------------------------------

/// Collect a ```` ```lang ```` fenced block. Returns (language, code, next).
/// An unclosed fence runs to end of input; an empty info string → `text`.
fn collect_fenced_code(lines: &[&str], start: usize) -> (String, String, usize) {
    let opening = lines[start].trim();
    let info = opening.strip_prefix("```").unwrap_or(opening).trim();
    let language = info
        .split(|ch: char| ch.is_whitespace() || ch == '{' || ch == '}' || ch == ',')
        .next()
        .unwrap_or("")
        .trim_matches(|ch| ch == '{' || ch == '}')
        .to_ascii_lowercase();
    let language = if language.is_empty() {
        "text".to_string()
    } else {
        language
    };

    let mut code_lines: Vec<&str> = Vec::new();
    let mut i = start + 1;
    while i < lines.len() {
        if lines[i].trim_start().starts_with("```") {
            i += 1;
            break;
        }
        code_lines.push(lines[i]);
        i += 1;
    }
    (language, code_lines.join("\n"), i)
}

/// Collect a display-math block starting at `start`:
/// `$$…$$` (single or multi-line), `\[…\]`, or a LaTeX display
/// environment (`\begin{equation}…\end{equation}`, `align`, `gather`, …).
/// Returns (content, next) or `None` when the content is empty (so the
/// caller treats it as text) or when a single-line delimiter is followed by
/// trailing prose (the paragraph path normalizes that instead).
fn collect_display_math(lines: &[&str], start: usize) -> Option<(String, usize)> {
    let opening = lines[start].trim();

    if let Some((env, rest)) = parse_display_env_open(opening) {
        let close = format!("\\end{{{env}}}");
        // Single-line `\begin{env}content\end{env}`.
        if let Some(end) = rest.find(&close) {
            if !rest[end + close.len()..].trim().is_empty() {
                return None;
            }
            let inner = rest[..end].trim();
            if inner.is_empty() {
                return None;
            }
            return Some((normalize_display_env_content(env, inner), start + 1));
        }
        // Multi-line environment body, closed by `\end{env}`.
        let mut parts: Vec<&str> = Vec::new();
        let first = rest.trim();
        if !first.is_empty() {
            parts.push(first);
        }
        let mut i = start + 1;
        while i < lines.len() {
            let trimmed = lines[i].trim();
            if let Some(end) = trimmed.find(&close) {
                let before = trimmed[..end].trim();
                if !before.is_empty() {
                    parts.push(before);
                }
                i += 1;
                break;
            }
            parts.push(trimmed);
            i += 1;
        }
        let inner = parts.join("\n");
        let inner = inner.trim();
        if inner.is_empty() {
            return None;
        }
        return Some((normalize_display_env_content(env, inner), i));
    }

    if let Some(rest) = opening.strip_prefix("$$") {
        // Single-line `$$content$$` (only when nothing follows the closer).
        if let Some(end) = rest.find("$$") {
            if !rest[end + 2..].trim().is_empty() {
                return None;
            }
            let content = rest[..end].trim().to_string();
            if content.is_empty() {
                return None;
            }
            return Some((content, start + 1));
        }
        let mut parts: Vec<&str> = Vec::new();
        let first = rest.trim();
        if !first.is_empty() {
            parts.push(first);
        }
        let mut i = start + 1;
        while i < lines.len() {
            let trimmed = lines[i].trim();
            if trimmed == "$$" {
                i += 1;
                break;
            }
            if let Some(before) = trimmed.strip_suffix("$$") {
                let before = before.trim();
                if !before.is_empty() {
                    parts.push(before);
                }
                i += 1;
                break;
            }
            parts.push(trimmed);
            i += 1;
        }
        let content = parts.join("\n").trim().to_string();
        if content.is_empty() {
            return None;
        }
        return Some((content, i));
    }

    if let Some(rest) = opening.strip_prefix("\\[") {
        // Single-line `\[content\]` (only when nothing follows the closer).
        if let Some(end) = rest.find("\\]") {
            if !rest[end + 2..].trim().is_empty() {
                return None;
            }
            let content = rest[..end].trim().to_string();
            if content.is_empty() {
                return None;
            }
            return Some((content, start + 1));
        }
        let mut parts: Vec<&str> = Vec::new();
        let first = rest.trim();
        if !first.is_empty() {
            parts.push(first);
        }
        let mut i = start + 1;
        while i < lines.len() {
            let trimmed = lines[i].trim();
            if let Some(end) = trimmed.find("\\]") {
                let before = trimmed[..end].trim();
                if !before.is_empty() {
                    parts.push(before);
                }
                i += 1;
                break;
            }
            parts.push(trimmed);
            i += 1;
        }
        let content = parts.join("\n").trim().to_string();
        if content.is_empty() {
            return None;
        }
        return Some((content, i));
    }

    None
}

/// Turn the inner body of a LaTeX display environment into the `math` block
/// content. `equation` / `equation*` / `displaymath` hold a plain formula, so
/// the wrapper is dropped; row-based environments (`align`, `gather`,
/// `multline`, `eqnarray`) keep a `latex-rust`-supported wrapper (starred
/// variants lose their star, `eqnarray` maps to `align`).
fn normalize_display_env_content(env: &str, inner: &str) -> String {
    let base = env.trim_end_matches('*');
    match base {
        "align" | "gather" | "multline" => {
            format!("\\begin{{{base}}}{inner}\n\\end{{{base}}}")
        }
        "eqnarray" => format!("\\begin{{align}}{inner}\n\\end{{align}}"),
        _ => inner.to_string(),
    }
}

// ---------------------------------------------------------------------------
// LLM LaTeX delimiter normalization (paragraph text)
// ---------------------------------------------------------------------------

/// Normalize LLM-style LaTeX delimiters inside paragraph prose:
/// `\( … \)`, `\[ … \]` and inline `$$ … $$` become `$…$`. Content is
/// trimmed and inner newlines/spaces collapse to one space. Empty or
/// unclosed delimiters are left untouched (never a panic). Escaped `\\`
/// pairs are passed through so `\\[2pt]` is not mistaken for `\[`.
fn normalize_latex_delimiters(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == '\\' {
                // Literal line break command / escaped backslash.
                out.push('\\');
                out.push('\\');
                i += 2;
                continue;
            }
            if next == '(' {
                if let Some((content, after)) = find_delim(&chars, i + 2, ['\\', ')']) {
                    let inner = collapse_math_whitespace(&content);
                    if !inner.is_empty() {
                        out.push('$');
                        out.push_str(&inner);
                        out.push('$');
                        i = after;
                        continue;
                    }
                }
            } else if next == '[' {
                if let Some((content, after)) = find_delim(&chars, i + 2, ['\\', ']']) {
                    let inner = collapse_math_whitespace(&content);
                    if !inner.is_empty() {
                        out.push('$');
                        out.push_str(&inner);
                        out.push('$');
                        i = after;
                        continue;
                    }
                }
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '$' {
            if let Some((content, after)) = find_delim(&chars, i + 2, ['$', '$']) {
                let inner = collapse_math_whitespace(&content);
                if !inner.is_empty() {
                    out.push('$');
                    out.push_str(&inner);
                    out.push('$');
                    i = after;
                    continue;
                }
            }
            out.push_str("$$");
            i += 2;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Find the two-char closing delimiter `close` starting at `from`, skipping
/// escaped `\\` pairs when the closer starts with a backslash. Returns the
/// raw inner content and the index just past the closer.
fn find_delim(chars: &[char], from: usize, close: [char; 2]) -> Option<(String, usize)> {
    let mut j = from;
    while j + 1 < chars.len() {
        if close[0] == '\\' && chars[j] == '\\' && chars[j + 1] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == close[0] && chars[j + 1] == close[1] {
            return Some((chars[from..j].iter().collect(), j + 2));
        }
        j += 1;
    }
    None
}

/// Trim and collapse every whitespace run (including newlines) to one space.
fn collapse_math_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Markdown pipe tables
// ---------------------------------------------------------------------------

/// True when `lines[i]` is a pipe header row followed by a separator row.
fn is_pipe_table_start(lines: &[&str], i: usize) -> bool {
    let Some(header) = lines.get(i) else {
        return false;
    };
    let Some(separator) = lines.get(i + 1) else {
        return false;
    };
    let header = header.trim();
    let separator = separator.trim();
    if !header.contains('|') || !separator.contains('-') {
        return false;
    }
    let cells = split_pipe_row(separator);
    is_separator_row(&cells)
}

fn is_separator_row(cells: &[String]) -> bool {
    !cells.is_empty() && cells.iter().all(|cell| is_separator_cell(cell))
}

fn is_separator_cell(cell: &str) -> bool {
    let trimmed = cell.trim();
    !trimmed.is_empty()
        && trimmed.contains('-')
        && trimmed
            .chars()
            .all(|ch| ch == '-' || ch == ':' || ch == ' ')
}

/// Split one pipe-table row into trimmed cells. Handles optional outer pipes
/// and `\|` escapes.
fn split_pipe_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let starts_with_pipe = chars.first() == Some(&'|');
    let ends_with_pipe = chars.last() == Some(&'|')
        && (chars.len() < 2 || chars[chars.len() - 2] != '\\');
    let begin = usize::from(starts_with_pipe);
    let end = if ends_with_pipe {
        chars.len() - 1
    } else {
        chars.len()
    };
    if begin > end {
        return Vec::new();
    }

    let mut cells: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = begin;
    while i < end {
        let ch = chars[i];
        if ch == '\\' && i + 1 < end && chars[i + 1] == '|' {
            current.push('|');
            i += 2;
            continue;
        }
        if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
            i += 1;
            continue;
        }
        current.push(ch);
        i += 1;
    }
    cells.push(current.trim().to_string());
    cells
}

/// Collect a pipe table starting at `start` (header line; `start + 1` is the
/// separator). Returns (rows including header, next_index).
fn collect_pipe_table(lines: &[&str], start: usize) -> (Vec<Vec<String>>, usize) {
    let header = split_pipe_row(lines[start]);
    let width = header.len();
    let mut rows: Vec<Vec<String>> = vec![header];
    let mut i = start + 2;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() || !trimmed.contains('|') {
            break;
        }
        let mut cells = split_pipe_row(trimmed);
        if is_separator_row(&cells) {
            i += 1;
            continue;
        }
        if cells.len() < width {
            cells.resize(width, String::new());
        }
        rows.push(cells);
        i += 1;
    }
    (rows, i)
}

// ---------------------------------------------------------------------------
// Standalone CSV / TSV
// ---------------------------------------------------------------------------

/// Try the whole input as a standalone delimited blob. Only a rectangular
/// table with ≥2 rows and ≥2 columns is accepted.
fn standalone_table_block(text: &str) -> Option<Value> {
    let first_line = text.lines().find(|line| !line.trim().is_empty())?;
    let delimiter = sniff_delimiter(first_line);
    let format = if delimiter == '\t' { "tsv" } else { "csv" };
    let table = parse_delimited(text, delimiter);
    if table.len() < 2 {
        return None;
    }
    let width = table[0].len();
    if width < 2 {
        return None;
    }
    if table.iter().any(|row| row.len() != width) {
        return None;
    }
    if table
        .iter()
        .all(|row| row.iter().all(|cell| cell.trim().is_empty()))
    {
        return None;
    }
    Some(grid_block(table, format))
}

/// Sniff `\t` vs `,` from the first non-empty line, ignoring quoted content.
fn sniff_delimiter(line: &str) -> char {
    let mut tabs = 0usize;
    let mut commas = 0usize;
    let mut in_quotes = false;
    for ch in line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes {
            continue;
        }
        match ch {
            '\t' => tabs += 1,
            ',' => commas += 1,
            _ => {}
        }
    }
    if tabs > 0 && tabs >= commas {
        '\t'
    } else {
        ','
    }
}

/// RFC-4180-style delimited parser: quoted fields may contain the delimiter,
/// newlines and doubled `""` quotes; blank lines are skipped; unquoted fields
/// are trimmed, quoted fields are kept verbatim.
fn parse_delimited(text: &str, delimiter: char) -> Vec<Vec<String>> {
    fn finish_field(field: &mut String, quoted: &mut bool, row: &mut Vec<String>) {
        let value = if *quoted {
            std::mem::take(field)
        } else {
            field.trim().to_string()
        };
        field.clear();
        *quoted = false;
        row.push(value);
    }

    fn push_record(rows: &mut Vec<Vec<String>>, row: &mut Vec<String>) {
        let blank = row.len() == 1 && row[0].trim().is_empty();
        if !blank && !row.is_empty() {
            rows.push(std::mem::take(row));
        } else {
            row.clear();
        }
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut quoted = false;
    let mut at_field_start = true;
    let mut after_quote = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                    after_quote = true;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if after_quote {
            if ch == delimiter {
                finish_field(&mut field, &mut quoted, &mut row);
                at_field_start = true;
                after_quote = false;
                continue;
            }
            if ch == '\r' || ch == '\n' {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                finish_field(&mut field, &mut quoted, &mut row);
                push_record(&mut rows, &mut row);
                at_field_start = true;
                after_quote = false;
                continue;
            }
            if ch.is_whitespace() {
                continue;
            }
            after_quote = false;
            // Fall through: lenient about stray text after a closing quote.
        }
        if ch == '"' && at_field_start {
            field.clear();
            in_quotes = true;
            quoted = true;
            at_field_start = false;
            continue;
        }
        if ch == delimiter {
            finish_field(&mut field, &mut quoted, &mut row);
            at_field_start = true;
            continue;
        }
        if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            finish_field(&mut field, &mut quoted, &mut row);
            push_record(&mut rows, &mut row);
            at_field_start = true;
            continue;
        }
        field.push(ch);
        if !ch.is_whitespace() {
            at_field_start = false;
        }
    }
    if in_quotes || after_quote || !field.is_empty() || !row.is_empty() {
        finish_field(&mut field, &mut quoted, &mut row);
        push_record(&mut rows, &mut row);
    }
    rows
}

// ---------------------------------------------------------------------------
// Table caps and block constructors
// ---------------------------------------------------------------------------

/// Enforce the row/column caps and pad ragged rows to a rectangle.
fn cap_table(mut rows: Vec<Vec<String>>) -> (Vec<Vec<String>>, bool) {
    let mut truncated = false;
    if rows.len() > MAX_TABLE_ROWS {
        rows.truncate(MAX_TABLE_ROWS);
        truncated = true;
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width > MAX_TABLE_COLS {
        truncated = true;
    }
    let width = width.min(MAX_TABLE_COLS).max(1);
    for row in rows.iter_mut() {
        if row.len() > MAX_TABLE_COLS {
            row.truncate(MAX_TABLE_COLS);
        }
        if row.len() < width {
            row.resize(width, String::new());
        }
    }
    (rows, truncated)
}

fn grid_block(rows: Vec<Vec<String>>, format: &str) -> Value {
    let (rows, truncated) = cap_table(rows);
    json!({
        "id": new_block_id("data_grid_view"),
        "type": "data_grid_view",
        "data": {
            "view": "table",
            "rows": rows,
            "truncated": truncated,
            "imported_from": "paste",
            "format": format,
        }
    })
}

fn heading_block(level: u8, text: &str) -> Value {
    json!({
        "id": new_block_id("heading"),
        "type": "heading",
        "data": { "level": level, "text": text }
    })
}

fn paragraph_block(text: &str) -> Value {
    let text = normalize_latex_delimiters(text);
    json!({
        "id": new_block_id("paragraph"),
        "type": "paragraph",
        "data": { "text": text }
    })
}

fn todo_block(items: Vec<Value>) -> Value {
    json!({
        "id": new_block_id("todo_list"),
        "type": "todo_list",
        "data": { "title": "", "items": items }
    })
}

fn task_item(index: usize, text: String, done: bool) -> Value {
    json!({
        "id": format!("task_{index}"),
        "text": text,
        "done": done,
        "status": if done { "done" } else { "todo" }
    })
}

fn callout_block(title: String, content: String, tone: &str, icon: &str) -> Value {
    json!({
        "id": new_block_id("callout"),
        "type": "callout",
        "data": { "title": title, "content": content, "icon": icon, "tone": tone }
    })
}

fn code_block(language: &str, code: &str) -> Value {
    json!({
        "id": new_block_id("code_repl"),
        "type": "code_repl",
        "data": { "language": language, "code": code }
    })
}

fn math_block(content: &str) -> Value {
    json!({
        "id": new_block_id("math"),
        "type": "math",
        "data": { "content": content, "display": true }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    fn types(blocks: &[Value]) -> Vec<&str> {
        blocks
            .iter()
            .map(|block| block["type"].as_str().expect("block type"))
            .collect()
    }

    fn table_rows(block: &Value) -> Vec<Vec<String>> {
        block["data"]["rows"]
            .as_array()
            .expect("inline rows")
            .iter()
            .map(|row| {
                row.as_array()
                    .expect("row array")
                    .iter()
                    .map(|cell| cell.as_str().expect("cell string").to_string())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn empty_and_plain_text_return_none() {
        assert!(parse_pasted_blocks("").is_none());
        assert!(parse_pasted_blocks("   \n\t\n  ").is_none());
        assert!(parse_pasted_blocks("Just a plain sentence.").is_none());
        assert!(parse_pasted_blocks(
            "First paragraph line one\nline two.\n\nSecond paragraph."
        )
        .is_none());
        // Inline math alone does not make the text structured.
        assert!(parse_pasted_blocks("Inline math $x^2 + y^2$ stays plain.").is_none());
        assert!(parse_pasted_blocks("#NoSpace is not a heading").is_none());
    }

    #[test]
    fn atx_headings_levels_one_to_three_with_clamp() {
        let blocks = parse_pasted_blocks("# Title\n\n## Sub\n\n### Deep\n\n#### Clamped").unwrap();
        assert_eq!(
            types(&blocks),
            vec!["heading", "heading", "heading", "heading"]
        );
        let levels: Vec<u64> = blocks
            .iter()
            .map(|block| block["data"]["level"].as_u64().unwrap())
            .collect();
        assert_eq!(levels, vec![1, 2, 3, 3]);
        assert_eq!(blocks[0]["data"]["text"], json!("Title"));
        assert_eq!(blocks[1]["data"]["text"], json!("Sub"));
        assert_eq!(blocks[2]["data"]["text"], json!("Deep"));
        assert_eq!(blocks[3]["data"]["text"], json!("Clamped"));
    }

    #[test]
    fn task_lines_group_into_todo_list() {
        let blocks = parse_pasted_blocks(
            "- [ ] alpha\n- [x] beta\n* [ ] gamma\n\nMiddle\n\n- [X] delta",
        )
        .unwrap();
        assert_eq!(types(&blocks), vec!["todo_list", "paragraph", "todo_list"]);
        let items = blocks[0]["data"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0], json!({"id": "task_0", "text": "alpha", "done": false, "status": "todo"}));
        assert_eq!(items[1], json!({"id": "task_1", "text": "beta", "done": true, "status": "done"}));
        assert_eq!(items[2], json!({"id": "task_2", "text": "gamma", "done": false, "status": "todo"}));
        assert_eq!(blocks[0]["data"]["title"], json!(""));
        let second = blocks[2]["data"]["items"].as_array().unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0]["id"], json!("task_0"));
        assert_eq!(second[0]["text"], json!("delta"));
        assert_eq!(second[0]["done"], json!(true));
        assert_eq!(second[0]["status"], json!("done"));
        assert_eq!(blocks[1]["data"]["text"], json!("Middle"));
    }

    #[test]
    fn plain_bullet_and_numbered_lists_stay_paragraphs() {
        let blocks =
            parse_pasted_blocks("- one, comma\n- two\n\n1. first\n2) second\n\n+ plus").unwrap();
        assert_eq!(
            types(&blocks),
            vec!["paragraph", "paragraph", "paragraph"]
        );
        assert_eq!(blocks[0]["data"]["text"], json!("- one, comma\n- two"));
        assert_eq!(blocks[1]["data"]["text"], json!("1. first\n2) second"));
        assert_eq!(blocks[2]["data"]["text"], json!("+ plus"));
    }

    #[test]
    fn blockquote_groups_become_callouts() {
        let blocks = parse_pasted_blocks(
            "> line one\n> line two\n\n> [!WARNING] Careful\n> hot surface\n\n> [!TIP]\n> use it",
        )
        .unwrap();
        assert_eq!(types(&blocks), vec!["callout", "callout", "callout"]);
        assert_eq!(blocks[0]["data"]["content"], json!("line one\nline two"));
        assert_eq!(blocks[0]["data"]["title"], json!(""));
        assert_eq!(blocks[0]["data"]["tone"], json!("blue"));
        assert_eq!(blocks[0]["data"]["icon"], json!("info"));

        assert_eq!(blocks[1]["data"]["title"], json!("Careful"));
        assert_eq!(blocks[1]["data"]["content"], json!("hot surface"));
        assert_eq!(blocks[1]["data"]["tone"], json!("amber"));
        assert_eq!(blocks[1]["data"]["icon"], json!("alert"));

        assert_eq!(blocks[2]["data"]["title"], json!("TIP"));
        assert_eq!(blocks[2]["data"]["content"], json!("use it"));
        assert_eq!(blocks[2]["data"]["tone"], json!("emerald"));
        assert_eq!(blocks[2]["data"]["icon"], json!("lightbulb"));
    }

    #[test]
    fn fenced_code_blocks_keep_language_and_mermaid() {
        let blocks = parse_pasted_blocks(
            "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n```mermaid\ngraph TD;\nA-->B;\n```\n\n```\nplain\n```\n\n```python\nprint(1)",
        )
        .unwrap();
        assert_eq!(
            types(&blocks),
            vec!["code_repl", "code_repl", "code_repl", "code_repl"]
        );
        assert_eq!(blocks[0]["data"]["language"], json!("rust"));
        assert_eq!(
            blocks[0]["data"]["code"],
            json!("fn main() {\n    println!(\"hi\");\n}")
        );
        assert_eq!(blocks[1]["data"]["language"], json!("mermaid"));
        assert_eq!(blocks[1]["data"]["code"], json!("graph TD;\nA-->B;"));
        assert_eq!(blocks[2]["data"]["language"], json!("text"));
        assert_eq!(blocks[2]["data"]["code"], json!("plain"));
        // Unclosed fence runs to end of input.
        assert_eq!(blocks[3]["data"]["language"], json!("python"));
        assert_eq!(blocks[3]["data"]["code"], json!("print(1)"));
    }

    #[test]
    fn display_math_variants_become_math_blocks() {
        let blocks = parse_pasted_blocks(
            "$$\nE = mc^2\n$$\n\n$$a^2 + b^2 = c^2$$\n\n\\[\n\\int_0^1 x\\,dx\n\\]\n\n\\[ x + y \\]",
        )
        .unwrap();
        assert_eq!(
            types(&blocks),
            vec!["math", "math", "math", "math"]
        );
        assert_eq!(blocks[0]["data"]["content"], json!("E = mc^2"));
        assert_eq!(blocks[1]["data"]["content"], json!("a^2 + b^2 = c^2"));
        assert_eq!(blocks[2]["data"]["content"], json!("\\int_0^1 x\\,dx"));
        assert_eq!(blocks[3]["data"]["content"], json!("x + y"));
        for block in &blocks {
            assert_eq!(block["data"]["display"], json!(true));
        }
    }

    #[test]
    fn inline_dollar_math_stays_in_paragraph_text() {
        let blocks =
            parse_pasted_blocks("The value $x + y$ is inline.\n\n$$\nz = 1\n$$").unwrap();
        assert_eq!(types(&blocks), vec!["paragraph", "math"]);
        assert_eq!(
            blocks[0]["data"]["text"],
            json!("The value $x + y$ is inline.")
        );
        assert_eq!(blocks[1]["data"]["content"], json!("z = 1"));
    }

    #[test]
    fn markdown_pipe_tables_become_inline_row_grids() {
        let blocks = parse_pasted_blocks(
            "| Name | Qty | Note |\n| :--- | :---: | ---: |\n| Bolt | 12 | a \\| b |\n| Nut | 4 |\n| Washer | 7 | ok |",
        )
        .unwrap();
        assert_eq!(types(&blocks), vec!["data_grid_view"]);
        assert_eq!(blocks[0]["data"]["view"], json!("table"));
        assert_eq!(blocks[0]["data"]["imported_from"], json!("paste"));
        assert_eq!(blocks[0]["data"]["format"], json!("markdown"));
        assert_eq!(blocks[0]["data"]["truncated"], json!(false));
        assert_eq!(
            table_rows(&blocks[0]),
            vec![
                vec!["Name", "Qty", "Note"],
                vec!["Bolt", "12", "a | b"],
                vec!["Nut", "4", ""],
                vec!["Washer", "7", "ok"],
            ]
        );

        // No outer pipes.
        let blocks = parse_pasted_blocks("Name | Qty\n--- | ---\nBolt | 12").unwrap();
        assert_eq!(types(&blocks), vec!["data_grid_view"]);
        assert_eq!(
            table_rows(&blocks[0]),
            vec![vec!["Name", "Qty"], vec!["Bolt", "12"]]
        );
    }

    #[test]
    fn standalone_csv_with_quoted_fields_becomes_grid() {
        let csv = "name,note\n\"Bolt, hex\",\"say \"\"hi\"\"\"\nNut,\"multi\nline\"";
        let blocks = parse_pasted_blocks(csv).unwrap();
        assert_eq!(types(&blocks), vec!["data_grid_view"]);
        assert_eq!(blocks[0]["data"]["format"], json!("csv"));
        assert_eq!(blocks[0]["data"]["truncated"], json!(false));
        assert_eq!(
            table_rows(&blocks[0]),
            vec![
                vec!["name", "note"],
                vec!["Bolt, hex", "say \"hi\""],
                vec!["Nut", "multi\nline"],
            ]
        );
    }

    #[test]
    fn standalone_tsv_with_quoted_fields_becomes_grid() {
        let blocks = parse_pasted_blocks("a\tb\n1\t2\n\"x\ty\"\t4").unwrap();
        assert_eq!(types(&blocks), vec!["data_grid_view"]);
        assert_eq!(blocks[0]["data"]["format"], json!("tsv"));
        assert_eq!(
            table_rows(&blocks[0]),
            vec![
                vec!["a", "b"],
                vec!["1", "2"],
                vec!["x\ty", "4"],
            ]
        );
    }

    #[test]
    fn non_table_delimited_text_is_rejected() {
        // Single row.
        assert!(parse_pasted_blocks("a,b,c").is_none());
        // Single column.
        assert!(parse_pasted_blocks("a\nb\nc").is_none());
        // Ragged rows are not a table and carry no Markdown structure.
        assert!(parse_pasted_blocks("a,b\n1,2,3").is_none());
    }

    #[test]
    fn mixed_content_preserves_document_order() {
        let blocks = parse_pasted_blocks(
            "# Plan\n\nFirst paragraph\ncontinues here.\n\n- [ ] draft\n- [x] review\n\n> Important note\n> second line\n\n```rust\nfn main() {}\n```\n\n$$\nE = mc^2\n$$\n\n| Name | Qty |\n| --- | :-: |\n| Bolt | 12 |\n\nFinal words.",
        )
        .unwrap();
        assert_eq!(
            types(&blocks),
            vec![
                "heading",
                "paragraph",
                "todo_list",
                "callout",
                "code_repl",
                "math",
                "data_grid_view",
                "paragraph",
            ]
        );
        assert_eq!(blocks[0]["data"]["text"], json!("Plan"));
        assert_eq!(
            blocks[1]["data"]["text"],
            json!("First paragraph\ncontinues here.")
        );
        assert_eq!(blocks[2]["data"]["items"].as_array().unwrap().len(), 2);
        assert_eq!(
            blocks[3]["data"]["content"],
            json!("Important note\nsecond line")
        );
        assert_eq!(blocks[4]["data"]["language"], json!("rust"));
        assert_eq!(blocks[5]["data"]["content"], json!("E = mc^2"));
        assert_eq!(
            table_rows(&blocks[6]),
            vec![vec!["Name", "Qty"], vec!["Bolt", "12"]]
        );
        assert_eq!(blocks[7]["data"]["text"], json!("Final words."));
    }

    #[test]
    fn table_rows_capped_at_5000() {
        let mut csv = String::from("h1,h2\n");
        for index in 0..(MAX_TABLE_ROWS + 5) {
            csv.push_str(&format!("r{index},v{index}\n"));
        }
        let blocks = parse_pasted_blocks(&csv).unwrap();
        let data = &blocks[0]["data"];
        assert_eq!(data["rows"].as_array().unwrap().len(), MAX_TABLE_ROWS);
        assert_eq!(data["truncated"], json!(true));
        assert_eq!(data["rows"][1][0], json!("r0"));
        assert_eq!(
            data["rows"][MAX_TABLE_ROWS - 1][0],
            json!(format!("r{}", MAX_TABLE_ROWS - 2))
        );
    }

    #[test]
    fn table_columns_capped_at_128() {
        let headers: Vec<String> = (0..(MAX_TABLE_COLS + 4)).map(|c| format!("c{c}")).collect();
        let separators = vec!["---"; MAX_TABLE_COLS + 4].join(" | ");
        let row: Vec<String> = (0..(MAX_TABLE_COLS + 4)).map(|c| format!("v{c}")).collect();
        let text = format!(
            "| {} |\n| {} |\n| {} |\n| {} |",
            headers.join(" | "),
            separators,
            row.join(" | "),
            row.join(" | ")
        );
        let blocks = parse_pasted_blocks(&text).unwrap();
        let rows = table_rows(&blocks[0]);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.len() == MAX_TABLE_COLS));
        assert_eq!(rows[0][0], "c0");
        assert_eq!(rows[0][MAX_TABLE_COLS - 1], "c127");
        assert_eq!(blocks[0]["data"]["truncated"], json!(true));
    }

    #[test]
    fn input_is_capped_at_200k_chars_on_char_boundary() {
        let prefix = "# Title\n\n";
        let mut text = String::from(prefix);
        text.push_str(&"é".repeat(MAX_PASTE_CHARS + 5_000));
        assert!(text.chars().count() > MAX_PASTE_CHARS);
        let blocks = parse_pasted_blocks(&text).unwrap();
        assert_eq!(types(&blocks), vec!["heading", "paragraph"]);
        let paragraph = blocks[1]["data"]["text"].as_str().unwrap();
        assert_eq!(
            paragraph.chars().count(),
            MAX_PASTE_CHARS - prefix.chars().count()
        );
        assert!(paragraph.chars().all(|ch| ch == 'é'));
        // The cap also applies to a giant plain-text input → still None.
        assert!(parse_pasted_blocks(&"a".repeat(MAX_PASTE_CHARS + 100)).is_none());
    }

    #[test]
    fn block_ids_use_new_block_id_with_type_prefix() {
        let blocks = parse_pasted_blocks(
            "# H\n\nPara\n\n- [ ] t\n\n> q\n\n```\nx\n```\n\n$$\ny\n$$\n\n| a | b |\n| --- | --- |\n| 1 | 2 |",
        )
        .unwrap();
        let mut seen = HashSet::new();
        for block in &blocks {
            let kind = block["type"].as_str().unwrap();
            let id = block["id"].as_str().unwrap();
            assert!(
                id.starts_with(&format!("blk_native_{kind}_")),
                "unexpected id {id} for {kind}"
            );
            assert!(seen.insert(id.to_string()), "duplicate id {id}");
        }
    }

    #[test]
    fn grid_rows_roundtrip_through_grid_csv_helpers() {
        let blocks = parse_pasted_blocks(
            "| Item | Qty |\n| --- | --- |\n| Bolt | 12 |\n| Nut | 4 |",
        )
        .unwrap();
        let rows = table_rows(&blocks[0]);
        let csv = crate::blocks::grid::to_csv(&rows);
        assert_eq!(csv, "Item,Qty\nBolt,12\nNut,4");
        assert_eq!(crate::blocks::grid::parse_csv(&csv), rows);
    }

    // -----------------------------------------------------------------------
    // LLM LaTeX delimiter normalization (#82)
    // -----------------------------------------------------------------------

    #[test]
    fn inline_paren_math_becomes_dollar_paragraph() {
        let blocks = parse_pasted_blocks("Inline \\(x\\) with backslashes.")
            .expect("normalized delimiters make the paste structured");
        assert_eq!(types(&blocks), vec!["paragraph"]);
        assert_eq!(
            blocks[0]["data"]["text"],
            json!("Inline $x$ with backslashes.")
        );
        let text = blocks[0]["data"]["text"].as_str().unwrap();
        assert!(!text.contains("\\("));
        assert!(!text.contains("\\)"));
    }

    #[test]
    fn inline_paren_math_multiline_collapses_and_keeps_dollars() {
        let blocks =
            parse_pasted_blocks("Value \\(a +\n  b\\) and $c$ stay inline.").expect("blocks");
        assert_eq!(types(&blocks), vec!["paragraph"]);
        assert_eq!(
            blocks[0]["data"]["text"],
            json!("Value $a + b$ and $c$ stay inline.")
        );
    }

    #[test]
    fn empty_or_unclosed_paren_delimiters_do_not_panic() {
        // Empty `\(\)` is left as-is and yields no structure.
        let empty = parse_pasted_blocks("\\(\\)");
        assert!(empty.is_none());
        // Unclosed `\(x` must not panic.
        let unclosed = parse_pasted_blocks("text \\(x");
        assert!(unclosed.is_none() || types(&unclosed.unwrap()) == vec!["paragraph"]);
        // Unterminated nested delimiter does not panic either.
        let _ = parse_pasted_blocks("a \\(b \\[c d");
    }

    #[test]
    fn inline_double_dollar_in_sentence_becomes_single_dollar() {
        let blocks = parse_pasted_blocks("получаем $$x=1$$ и всё").expect("blocks");
        assert_eq!(types(&blocks), vec!["paragraph"]);
        assert_eq!(blocks[0]["data"]["text"], json!("получаем $x=1$ и всё"));
    }

    #[test]
    fn inline_bracket_math_in_sentence_becomes_dollar() {
        let blocks = parse_pasted_blocks("before \\[x^2\\] after").expect("blocks");
        assert_eq!(types(&blocks), vec!["paragraph"]);
        assert_eq!(blocks[0]["data"]["text"], json!("before $x^2$ after"));

        // Starts like display math but has trailing prose → normalized inline.
        let blocks = parse_pasted_blocks("\\[x\\] tail").expect("blocks");
        assert_eq!(types(&blocks), vec!["paragraph"]);
        assert_eq!(blocks[0]["data"]["text"], json!("$x$ tail"));
    }

    #[test]
    fn display_equation_environment_single_and_multiline() {
        let blocks = parse_pasted_blocks(
            "\\begin{equation}a^2 + b^2 = c^2\\end{equation}\n\n\\begin{equation}\n  E = mc^2\n\\end{equation}",
        )
        .unwrap();
        assert_eq!(types(&blocks), vec!["math", "math"]);
        assert_eq!(blocks[0]["data"]["content"], json!("a^2 + b^2 = c^2"));
        assert_eq!(blocks[1]["data"]["content"], json!("E = mc^2"));
        for block in &blocks {
            assert_eq!(block["data"]["display"], json!(true));
            let content = block["data"]["content"].as_str().unwrap();
            assert!(!content.contains("\\begin"));
            assert!(!content.contains("\\end"));
            assert!(latex_rust::parse(content).is_ok(), "parse failed: {content}");
        }
    }

    #[test]
    fn display_env_variants_star_align_gather_parse() {
        let blocks = parse_pasted_blocks(
            "\\begin{equation*}x^2\\end{equation*}\n\n\\begin{displaymath}\ny = 2\n\\end{displaymath}\n\n\\begin{align}\na &= b \\\\\n c &= d\n\\end{align}\n\n\\begin{align*}\nu &= v \\\\ w &= z\n\\end{align*}\n\n\\begin{gather}\np = q \\\\ r = s\n\\end{gather}",
        )
        .unwrap();
        assert_eq!(types(&blocks), vec!["math"; 5]);
        assert_eq!(blocks[0]["data"]["content"], json!("x^2"));
        assert_eq!(blocks[1]["data"]["content"], json!("y = 2"));
        for block in &blocks {
            assert_eq!(block["data"]["display"], json!(true));
            let content = block["data"]["content"].as_str().unwrap();
            assert!(
                latex_rust::parse(content).is_ok(),
                "latex-rust rejected content: {content}"
            );
        }
    }

    #[test]
    fn empty_display_environment_is_not_a_math_block() {
        assert!(parse_pasted_blocks("\\begin{equation}\\end{equation}").is_none());
    }

    #[test]
    fn fenced_code_with_latex_delimiters_is_not_normalized() {
        let blocks =
            parse_pasted_blocks("```latex\n\\(x+y\\) and \\[z\\] and $$w$$\n```").unwrap();
        assert_eq!(types(&blocks), vec!["code_repl"]);
        assert_eq!(
            blocks[0]["data"]["code"],
            json!("\\(x+y\\) and \\[z\\] and $$w$$")
        );
    }

    #[test]
    fn mixed_llm_output_preserves_block_order() {
        let text = "Рассмотри \\(\\hat{x}_{un}\\) здесь.\n\n\\[\n\\int_0^1 x\\,dx\n\\]\n\n\\begin{equation}\nE = mc^2\n\\end{equation}\n\n$$\na^2 + b^2 = c^2\n$$\n\nИ ещё $$y=2$$ в тексте.";
        let blocks = parse_pasted_blocks(text).unwrap();
        assert_eq!(
            types(&blocks),
            vec!["paragraph", "math", "math", "math", "paragraph"]
        );
        assert_eq!(
            blocks[0]["data"]["text"],
            json!("Рассмотри $\\hat{x}_{un}$ здесь.")
        );
        assert_eq!(blocks[1]["data"]["content"], json!("\\int_0^1 x\\,dx"));
        assert_eq!(blocks[2]["data"]["content"], json!("E = mc^2"));
        assert_eq!(blocks[3]["data"]["content"], json!("a^2 + b^2 = c^2"));
        assert_eq!(blocks[4]["data"]["text"], json!("И ещё $y=2$ в тексте."));
    }

    #[test]
    fn escaped_linebreak_bracket_is_not_mistaken_for_delimiter() {
        let blocks = parse_pasted_blocks("Row one \\\\[2pt] stays\n\nNext \\(x\\).").unwrap();
        assert_eq!(types(&blocks), vec!["paragraph", "paragraph"]);
        assert_eq!(
            blocks[0]["data"]["text"],
            json!("Row one \\\\[2pt] stays")
        );
        assert_eq!(blocks[1]["data"]["text"], json!("Next $x$."));
    }

    #[test]
    fn plain_prose_without_delimiters_still_returns_none() {
        assert!(parse_pasted_blocks("plain text").is_none());
        assert!(parse_pasted_blocks("Inline $x$ stays plain.").is_none());
        assert!(parse_pasted_blocks("Inline math $x^2 + y^2$ stays plain.").is_none());
    }
}
