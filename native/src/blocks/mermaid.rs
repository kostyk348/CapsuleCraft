//! Offline Mermaid flowchart subset renderer (issue #80, phase 2).
//!
//! Self-contained, dependency-free: a pure parser turns a small, well-defined
//! slice of Mermaid flowchart syntax into a [`Flowchart`], a deterministic
//! layered [`layout`] places the nodes, and [`draw`] / [`draw_graph`] paint the
//! result with `egui::Painter` theme colours — no network, no JS engine, no
//! new crates.
//!
//! Supported subset (anything else is rejected, never half-drawn):
//! - header on the first non-comment line: `flowchart TD|TB|BT|LR|RL` or
//!   `graph TD|TB|BT|LR|RL` (statements after `;` on the header line are fine);
//! - `%%` comment lines and blank lines are ignored; statements are separated
//!   by newlines or `;`;
//! - nodes: `A`, `A[Label]`, `B(Label)`, `C{Label}`, `D([Label])` and quoted
//!   labels `A["Some text"]`; references without a label get `label = id`;
//!   a later explicit declaration overrides an earlier label/shape;
//! - edges: `-->` (arrow), `---` (plain line), `-.->` (dotted arrow), `==>`
//!   (thick arrow), chained `A --> B --> C`, optional edge labels
//!   `A -->|text| B`, `A -- text --> B`, `A -.->|text| B`;
//! - limits: ≤ [`MAX_NODES`] nodes, ≤ [`MAX_EDGES`] edges, ≤
//!   [`MAX_LINE_CHARS`] characters per line, ≤ [`MAX_SOURCE_CHARS`] total.
//!
//! Deliberately unsupported (parse returns `None`/`Err`): `sequenceDiagram`,
//! `classDiagram`, `stateDiagram`, `erDiagram`, `pie`, `gantt`, `subgraph`,
//! `style`, `classDef`, `click`, `linkStyle`, `direction`, `note`, `&` fan-out,
//! other bracket shapes, inline `%%` comments, …

use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};

use crate::theme;

// ── Limits ──────────────────────────────────────────────────────────────

/// Nodes allowed per diagram (parser rejects the rest).
pub const MAX_NODES: usize = 120;
/// Edges allowed per diagram.
pub const MAX_EDGES: usize = 240;
/// Characters allowed on a single source line.
pub const MAX_LINE_CHARS: usize = 400;
/// Characters allowed in the whole source (bounds per-frame work).
pub const MAX_SOURCE_CHARS: usize = 24_000;

const MAX_LABEL_CHARS: usize = 160;
const MAX_ID_CHARS: usize = 64;

// Layout metrics (screen pixels at scale 1.0).
const LABEL_WRAP_CHARS: usize = 24;
const CHAR_W: f32 = 6.8;
const NODE_PAD_X: f32 = 26.0;
const NODE_GAP: f32 = 26.0;
const LAYER_GAP: f32 = 46.0;
const CONTENT_PAD: f32 = 12.0;
const MIN_PREVIEW_H: f32 = 140.0;
const MAX_PREVIEW_H: f32 = 420.0;

// ── Model ───────────────────────────────────────────────────────────────

/// Flow direction from the header: `TD`/`TB` → Down, `BT` → Up, `LR` →
/// Right, `RL` → Left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
    Right,
    Left,
}

impl Direction {
    pub fn is_vertical(self) -> bool {
        matches!(self, Direction::Down | Direction::Up)
    }
}

/// Node outline: `[ ]` rectangle, `( )` rounded, `{ }` diamond, `([ ])` stadium.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeShape {
    Rect,
    Round,
    Diamond,
    Stadium,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    /// `-->` solid line with arrowhead.
    Arrow,
    /// `---` solid line, no arrowhead.
    Line,
    /// `-.->` dashed line with arrowhead.
    Dotted,
    /// `==>` thick line with arrowhead.
    Thick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub shape: NodeShape,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flowchart {
    pub dir: Direction,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

// ── Parsing ─────────────────────────────────────────────────────────────

/// Keywords / diagram types of the wider Mermaid language that this subset
/// does not draw. A statement starting with one of them aborts the parse.
const RESERVED: &[&str] = &[
    "flowchart",
    "graph",
    "subgraph",
    "end",
    "style",
    "classdef",
    "class",
    "click",
    "linkstyle",
    "direction",
    "note",
    "sequencediagram",
    "classdiagram",
    "statediagram",
    "statediagram-v2",
    "erdiagram",
    "gantt",
    "pie",
    "journey",
    "mindmap",
    "timeline",
    "gitgraph",
    "quadrantchart",
    "requirementdiagram",
    "c4context",
    "c4container",
    "c4component",
    "c4dynamic",
    "c4deployment",
    "participant",
    "actor",
    "loop",
    "alt",
    "opt",
    "par",
    "else",
    "activate",
    "deactivate",
    "autonumber",
    "title",
    "acctitle",
    "accdescr",
    "section",
];

fn is_reserved(word: &str) -> bool {
    RESERVED.contains(&word)
}

/// Parse the subset. `None` means "not a flowchart this renderer can draw
/// honestly" — the caller keeps its plain code editor.
pub fn parse(source: &str) -> Option<Flowchart> {
    parse_result(source).ok()
}

/// Same as [`parse`] but explains the rejection (useful in tests/debugging).
pub fn parse_result(source: &str) -> Result<Flowchart, String> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if source.chars().count() > MAX_SOURCE_CHARS {
        return Err("mermaid source too long".to_string());
    }

    let mut header: Option<&str> = None;
    let mut statements: Vec<&str> = Vec::new();
    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if line.chars().count() > MAX_LINE_CHARS {
            return Err("mermaid line too long".to_string());
        }
        let parts: Vec<&str> = split_statements(line)
            .into_iter()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if header.is_none() {
            let Some((first, rest)) = parts.split_first() else {
                continue;
            };
            header = Some(first);
            statements.extend(rest.iter().copied());
        } else {
            statements.extend(parts);
        }
    }

    let header = header.ok_or_else(|| "empty mermaid source".to_string())?;
    let dir = parse_header(header)?;
    let mut graph = Flowchart {
        dir,
        nodes: Vec::new(),
        edges: Vec::new(),
    };
    let mut index: HashMap<String, usize> = HashMap::new();
    for statement in statements {
        parse_statement(statement, &mut graph, &mut index)?;
    }
    if graph.nodes.is_empty() {
        return Err("flowchart has no nodes".to_string());
    }
    Ok(graph)
}

fn parse_header(line: &str) -> Result<Direction, String> {
    let line = line.trim().trim_end_matches(';').trim();
    let mut parts = line.split_whitespace();
    let kind = parts.next().unwrap_or("");
    if !kind.eq_ignore_ascii_case("flowchart") && !kind.eq_ignore_ascii_case("graph") {
        return Err(format!("unsupported mermaid diagram: {kind}"));
    }
    let dir = parts
        .next()
        .ok_or_else(|| "missing flowchart direction".to_string())?;
    if parts.next().is_some() {
        return Err("unexpected tokens after flowchart direction".to_string());
    }
    match dir.to_ascii_uppercase().as_str() {
        "TD" | "TB" => Ok(Direction::Down),
        "BT" => Ok(Direction::Up),
        "LR" => Ok(Direction::Right),
        "RL" => Ok(Direction::Left),
        _ => Err(format!("unsupported flowchart direction: {dir}")),
    }
}

/// Split a line on `;` that is not inside quotes or brackets, so
/// `A["a;b"] --> C; C --> D` stays intact.
fn split_statements(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut in_quote = false;
    for (index, &byte) in bytes.iter().enumerate() {
        if in_quote {
            if byte == b'"' {
                in_quote = false;
            }
            continue;
        }
        match byte {
            b'"' => in_quote = true,
            b'[' | b'(' | b'{' => depth += 1,
            b']' | b')' | b'}' => depth -= 1,
            b';' if depth <= 0 => {
                out.push(&line[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    out.push(&line[start..]);
    out
}

struct Cursor<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Cursor<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, i: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.bump();
        }
    }

    fn advance_bytes(&mut self, n: usize) {
        self.i = (self.i + n).min(self.s.len());
    }

    fn is_eof(&self) -> bool {
        self.i >= self.s.len()
    }
}

fn parse_statement(
    stmt: &str,
    graph: &mut Flowchart,
    index: &mut HashMap<String, usize>,
) -> Result<(), String> {
    let head: String = stmt
        .chars()
        .take_while(|c| {
            !c.is_whitespace() && !matches!(c, '[' | '(' | '{' | ']' | ')' | '}' | ';' | '"')
        })
        .collect::<String>()
        .to_ascii_lowercase();
    if head.is_empty() {
        return Err("unexpected statement".to_string());
    }
    if is_reserved(&head) {
        return Err(format!("unsupported mermaid statement: {head}"));
    }

    let mut cur = Cursor::new(stmt);
    let mut current = parse_node_ref(&mut cur, graph, index)?;
    loop {
        cur.skip_ws();
        if cur.is_eof() {
            break;
        }
        let (kind, label) = parse_edge_op(&mut cur)?;
        cur.skip_ws();
        let target = parse_node_ref(&mut cur, graph, index)?;
        if graph.edges.len() >= MAX_EDGES {
            return Err("too many edges".to_string());
        }
        graph.edges.push(Edge {
            from: current,
            to: target,
            kind,
            label,
        });
        current = target;
    }
    Ok(())
}

/// Parse `id` plus an optional shape/label. A bare reference creates the node
/// with `label = id` when missing; an explicit `id[Label]` always wins.
fn parse_node_ref(
    cur: &mut Cursor,
    graph: &mut Flowchart,
    index: &mut HashMap<String, usize>,
) -> Result<usize, String> {
    cur.skip_ws();
    let start = cur.i;
    while let Some(c) = cur.peek() {
        if c.is_alphanumeric() || c == '_' {
            cur.bump();
        } else {
            break;
        }
    }
    if cur.i == start {
        return Err("expected node id".to_string());
    }
    let id = cur.s[start..cur.i].to_string();
    if id.chars().count() > MAX_ID_CHARS {
        return Err("node id too long".to_string());
    }
    let shape = match cur.peek() {
        Some('[') | Some('(') | Some('{') => Some(parse_shape(cur)?),
        _ => None,
    };
    if let Some(&existing) = index.get(&id) {
        if let Some((shape, label)) = shape {
            graph.nodes[existing].shape = shape;
            graph.nodes[existing].label = label;
        }
        return Ok(existing);
    }
    if graph.nodes.len() >= MAX_NODES {
        return Err("too many nodes".to_string());
    }
    let (shape, label) = match shape {
        Some((shape, label)) => (shape, label),
        None => (NodeShape::Rect, id.clone()),
    };
    let position = graph.nodes.len();
    graph.nodes.push(Node {
        id: id.clone(),
        label,
        shape,
    });
    index.insert(id, position);
    Ok(position)
}

fn parse_shape(cur: &mut Cursor) -> Result<(NodeShape, String), String> {
    let Some(open) = cur.bump() else {
        return Err("expected node shape".to_string());
    };
    let (shape, close) = match open {
        '[' => match cur.peek() {
            // `[[…]]`, `[(…)]`, `[{…}]`: other Mermaid node kinds.
            Some('(') | Some('[') | Some('{') => {
                return Err("unsupported node shape".to_string());
            }
            _ => (NodeShape::Rect, "]"),
        },
        '(' => match cur.peek() {
            Some('[') => {
                cur.bump();
                (NodeShape::Stadium, "])")
            }
            // `((…))` circle: drawn as a rounded box (closest subset shape).
            Some('(') => {
                cur.bump();
                (NodeShape::Round, "))")
            }
            _ => (NodeShape::Round, ")"),
        },
        '{' => match cur.peek() {
            Some('{') => return Err("unsupported node shape".to_string()),
            _ => (NodeShape::Diamond, "}"),
        },
        _ => return Err("unsupported node shape".to_string()),
    };
    let label = read_label_until(cur, close)?;
    Ok((shape, label))
}

fn read_label_until(cur: &mut Cursor, close: &str) -> Result<String, String> {
    let mut label = String::new();
    if cur.peek() == Some('"') {
        cur.bump();
        loop {
            let Some(c) = cur.bump() else {
                return Err("unterminated quoted label".to_string());
            };
            if c == '"' {
                break;
            }
            if label.chars().count() >= MAX_LABEL_CHARS {
                return Err("node label too long".to_string());
            }
            label.push(c);
        }
        cur.skip_ws();
        if !cur.rest().starts_with(close) {
            return Err("expected closing bracket after quoted label".to_string());
        }
        cur.advance_bytes(close.len());
        return Ok(label.trim().to_string());
    }
    loop {
        let Some(c) = cur.peek() else {
            return Err("unterminated node label".to_string());
        };
        if cur.rest().starts_with(close) {
            cur.advance_bytes(close.len());
            break;
        }
        cur.bump();
        if label.chars().count() >= MAX_LABEL_CHARS {
            return Err("node label too long".to_string());
        }
        label.push(c);
    }
    Ok(label.trim().to_string())
}

fn parse_edge_op(cur: &mut Cursor) -> Result<(EdgeKind, String), String> {
    cur.skip_ws();
    let rest = cur.rest();
    let (kind, consumed, preset_label): (EdgeKind, usize, Option<&str>) =
        if rest.starts_with("-.->") {
            (EdgeKind::Dotted, 4, None)
        } else if rest.starts_with("==>") {
            (EdgeKind::Thick, 3, None)
        } else if rest.starts_with("--->") {
            (EdgeKind::Arrow, 4, None)
        } else if rest.starts_with("-->") {
            (EdgeKind::Arrow, 3, None)
        } else if rest.starts_with("---") {
            (EdgeKind::Line, 3, None)
        } else if let Some(after) = rest.strip_prefix("--") {
            // `-- text -->` labeled solid arrow.
            let Some(position) = after.find("-->") else {
                return Err("unsupported edge operator".to_string());
            };
            let label = after[..position].trim();
            (EdgeKind::Arrow, 2 + position + 3, Some(label))
        } else {
            return Err("expected edge operator".to_string());
        };
    cur.advance_bytes(consumed);

    if let Some(label) = preset_label {
        return finish_edge_label(kind, label);
    }
    cur.skip_ws();
    if cur.peek() == Some('|') {
        cur.bump();
        let mut buf = String::new();
        loop {
            let Some(c) = cur.bump() else {
                return Err("unterminated edge label".to_string());
            };
            if c == '|' {
                break;
            }
            if buf.chars().count() >= MAX_LABEL_CHARS {
                return Err("edge label too long".to_string());
            }
            buf.push(c);
        }
        return finish_edge_label(kind, &buf);
    }
    Ok((kind, String::new()))
}

fn finish_edge_label(kind: EdgeKind, raw: &str) -> Result<(EdgeKind, String), String> {
    let trimmed = raw.trim();
    let trimmed = trimmed
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim();
    if trimmed.chars().count() > MAX_LABEL_CHARS {
        return Err("edge label too long".to_string());
    }
    Ok((kind, trimmed.to_string()))
}

// ── Label wrapping ──────────────────────────────────────────────────────

/// Wrap a node label into at most two lines of `max_chars` characters each.
/// Longer labels keep two lines and lose the tail behind `…`. Char-based, so
/// Cyrillic / emoji labels never split inside a code point.
pub fn wrap_label(label: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(1);
    let cleaned: String = label
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return vec![String::new()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut truncated = false;
    'words: for word in cleaned.split(' ').filter(|word| !word.is_empty()) {
        let mut rest = word;
        loop {
            let cur_len = current.chars().count();
            let rest_len = rest.chars().count();
            let sep = usize::from(!current.is_empty());
            if cur_len + sep + rest_len <= max_chars {
                if sep == 1 {
                    current.push(' ');
                }
                current.push_str(rest);
                break;
            }
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                if lines.len() >= 2 {
                    truncated = true;
                    break 'words;
                }
                continue;
            }
            // One word wider than the line: hard-split on char boundaries.
            let keep = max_chars.saturating_sub(1).max(1);
            let chunk: String = rest.chars().take(keep).collect();
            let used = chunk.chars().count();
            rest = rest
                .char_indices()
                .nth(used)
                .map(|(offset, _)| &rest[offset..])
                .unwrap_or("");
            current = chunk;
            if rest.is_empty() {
                break;
            }
            lines.push(std::mem::take(&mut current));
            if lines.len() >= 2 {
                truncated = true;
                break 'words;
            }
        }
    }
    if !truncated && !current.is_empty() {
        lines.push(current);
    }
    if truncated {
        if let Some(last) = lines.last_mut() {
            let keep = max_chars.saturating_sub(1).max(1);
            let mut cut: String = last.chars().take(keep).collect();
            cut.push('…');
            *last = cut;
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ── Layout ──────────────────────────────────────────────────────────────

/// A placed node in layout space (origin padded by [`CONTENT_PAD`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LaidNode {
    pub rect: Rect,
    pub lines: Vec<String>,
    pub shape: NodeShape,
}

/// A routed edge; `points` are layout-space polyline vertices, already clipped
/// to the node borders.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidEdge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
    pub label: String,
    pub points: Vec<Pos2>,
    /// Edge closed a cycle and was ignored for ranking; routed around the
    /// nodes on the trailing side.
    pub back: bool,
}

/// Fully positioned diagram. Pure data, comparable: `layout(g) == layout(g)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub nodes: Vec<LaidNode>,
    pub edges: Vec<LaidEdge>,
    /// Rank (layer) per node, index-aligned with `nodes`.
    pub ranks: Vec<usize>,
    pub rank_count: usize,
    pub width: f32,
    pub height: f32,
}

fn node_metrics(node: &Node) -> (Vec<String>, Vec2) {
    let lines = wrap_label(&node.label, LABEL_WRAP_CHARS);
    let chars = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let mut w = (chars * CHAR_W + NODE_PAD_X).clamp(64.0, 208.0);
    let mut h = if lines.len() > 1 { 44.0 } else { 36.0 };
    match node.shape {
        NodeShape::Diamond => {
            w = (w * 1.3 + 14.0).min(240.0);
            h += 12.0;
        }
        NodeShape::Stadium => {
            w = (w + 16.0).min(224.0);
        }
        NodeShape::Rect | NodeShape::Round => {}
    }
    (lines, vec2(w, h))
}

/// DFS back-edge detection: an edge to a grey (in-progress) node closes a
/// cycle. Recursion depth is bounded by [`MAX_NODES`].
fn mark_back_edges(
    node: usize,
    outgoing: &[Vec<(usize, usize)>],
    color: &mut [u8],
    back: &mut [bool],
) {
    color[node] = 1;
    for &(edge_index, to) in &outgoing[node] {
        match color[to] {
            0 => mark_back_edges(to, outgoing, color, back),
            1 => back[edge_index] = true,
            _ => {}
        }
    }
    color[node] = 2;
}

fn reorder_layer(layer: &mut Vec<usize>, neighbours: &[Vec<usize>], slot: &mut [usize]) {
    let mut keyed: Vec<(f32, usize)> = layer
        .iter()
        .map(|&v| {
            let key = if neighbours[v].is_empty() {
                slot[v] as f32
            } else {
                neighbours[v]
                    .iter()
                    .map(|&other| slot[other] as f32)
                    .sum::<f32>()
                    / neighbours[v].len() as f32
            };
            (key, v)
        })
        .collect();
    keyed.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    *layer = keyed.into_iter().map(|(_, v)| v).collect();
    for (index, &v) in layer.iter().enumerate() {
        slot[v] = index;
    }
}

/// Intersect the ray `from → toward` with the border of `rect` (slab method)
/// so edges stop at the node box instead of its center.
fn clip_to_rect(rect: Rect, from: Pos2, toward: Pos2) -> Pos2 {
    let dir = toward - from;
    if dir.length_sq() < 1e-6 {
        return from;
    }
    let mut t_min = f32::INFINITY;
    if dir.x.abs() > 1e-6 {
        let tx = if dir.x > 0.0 {
            (rect.max.x - from.x) / dir.x
        } else {
            (rect.min.x - from.x) / dir.x
        };
        if tx >= 0.0 && tx < t_min {
            t_min = tx;
        }
    }
    if dir.y.abs() > 1e-6 {
        let ty = if dir.y > 0.0 {
            (rect.max.y - from.y) / dir.y
        } else {
            (rect.min.y - from.y) / dir.y
        };
        if ty >= 0.0 && ty < t_min {
            t_min = ty;
        }
    }
    if t_min.is_finite() {
        pos2(from.x + dir.x * t_min, from.y + dir.y * t_min)
    } else {
        from
    }
}

/// Deterministic layered layout: longest-path ranks over the acyclic remainder
/// (back edges found by DFS are ignored for ranking), three barycenter sweeps
/// with index tie-breaks inside each layer, then fixed-gap placement along the
/// flow axis. All coordinates are finite and bounded by the parser caps.
pub fn layout(graph: &Flowchart) -> Layout {
    let n = graph.nodes.len();
    if n == 0 {
        return Layout {
            nodes: Vec::new(),
            edges: Vec::new(),
            ranks: Vec::new(),
            rank_count: 0,
            width: 0.0,
            height: 0.0,
        };
    }
    let edge_count = graph.edges.len();

    let mut outgoing: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    for (edge_index, edge) in graph.edges.iter().enumerate() {
        if edge.from < n && edge.to < n {
            outgoing[edge.from].push((edge_index, edge.to));
        }
    }
    let mut color = vec![0u8; n];
    let mut back = vec![false; edge_count];
    for start in 0..n {
        if color[start] == 0 {
            mark_back_edges(start, &outgoing, &mut color, &mut back);
        }
    }

    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree = vec![0usize; n];
    for (edge_index, edge) in graph.edges.iter().enumerate() {
        if back[edge_index] || edge.from >= n || edge.to >= n {
            continue;
        }
        succs[edge.from].push(edge.to);
        preds[edge.to].push(edge.from);
        indegree[edge.to] += 1;
    }

    // Kahn topological order; ranks relax to the longest forward path.
    let mut rank = vec![0usize; n];
    let mut queue: VecDeque<usize> = (0..n).filter(|&v| indegree[v] == 0).collect();
    let mut settled = vec![false; n];
    while let Some(v) = queue.pop_front() {
        settled[v] = true;
        for &to in &succs[v] {
            if rank[to] < rank[v] + 1 {
                rank[to] = rank[v] + 1;
            }
            indegree[to] = indegree[to].saturating_sub(1);
            if indegree[to] == 0 {
                queue.push_back(to);
            }
        }
    }
    // Removing DFS back edges leaves a DAG, so every node settles. Defensive
    // fallback for the impossible rest: push stragglers to the deepest rank.
    if settled.iter().any(|done| !done) {
        let deepest = rank.iter().copied().max().unwrap_or(0);
        for v in 0..n {
            if !settled[v] {
                rank[v] = rank[v].max(deepest);
            }
        }
    }

    let rank_count = rank.iter().copied().max().unwrap_or(0) + 1;
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); rank_count];
    for v in 0..n {
        layers[rank[v]].push(v);
    }
    let mut slot = vec![0usize; n];
    for layer in &layers {
        for (index, &v) in layer.iter().enumerate() {
            slot[v] = index;
        }
    }
    for sweep in 0..3 {
        if sweep % 2 == 0 {
            for r in 1..rank_count {
                reorder_layer(&mut layers[r], &preds, &mut slot);
            }
        } else {
            for r in (0..rank_count.saturating_sub(1)).rev() {
                reorder_layer(&mut layers[r], &succs, &mut slot);
            }
        }
    }

    let metrics: Vec<(Vec<String>, Vec2)> = graph.nodes.iter().map(node_metrics).collect();
    let sizes: Vec<Vec2> = metrics.iter().map(|(_, size)| *size).collect();
    let mut centers = vec![Pos2::ZERO; n];
    let vertical = graph.dir.is_vertical();
    let total_w: f32;
    let total_h: f32;

    if vertical {
        let rows: Vec<(f32, f32)> = layers
            .iter()
            .map(|layer| {
                let width = layer.iter().map(|&v| sizes[v].x).sum::<f32>()
                    + NODE_GAP * layer.len().saturating_sub(1) as f32;
                let height = layer.iter().map(|&v| sizes[v].y).fold(0.0_f32, f32::max);
                (width, height)
            })
            .collect();
        let max_w = rows.iter().map(|row| row.0).fold(0.0_f32, f32::max);
        let mut y = 0.0_f32;
        for (r, layer) in layers.iter().enumerate() {
            let (row_w, row_h) = rows[r];
            let mut x = (max_w - row_w) / 2.0;
            for &v in layer {
                centers[v] = pos2(x + sizes[v].x / 2.0, y + row_h / 2.0);
                x += sizes[v].x + NODE_GAP;
            }
            y += row_h + LAYER_GAP;
        }
        total_w = max_w;
        total_h = (y - LAYER_GAP).max(0.0);
        if graph.dir == Direction::Up {
            for center in &mut centers {
                center.y = total_h - center.y;
            }
        }
    } else {
        let columns: Vec<(f32, f32)> = layers
            .iter()
            .map(|layer| {
                let width = layer.iter().map(|&v| sizes[v].x).fold(0.0_f32, f32::max);
                let height = layer.iter().map(|&v| sizes[v].y).sum::<f32>()
                    + NODE_GAP * layer.len().saturating_sub(1) as f32;
                (width, height)
            })
            .collect();
        let max_h = columns
            .iter()
            .map(|column| column.1)
            .fold(0.0_f32, f32::max);
        let mut x = 0.0_f32;
        for (r, layer) in layers.iter().enumerate() {
            let (col_w, col_h) = columns[r];
            let mut y = (max_h - col_h) / 2.0;
            for &v in layer {
                centers[v] = pos2(x + col_w / 2.0, y + sizes[v].y / 2.0);
                y += sizes[v].y + NODE_GAP;
            }
            x += col_w + LAYER_GAP;
        }
        total_h = max_h;
        total_w = (x - LAYER_GAP).max(0.0);
        if graph.dir == Direction::Left {
            for center in &mut centers {
                center.x = total_w - center.x;
            }
        }
    }

    let mut rects: Vec<Rect> = (0..n)
        .map(|v| Rect::from_center_size(centers[v], sizes[v]))
        .collect();

    let mut edges: Vec<LaidEdge> = Vec::with_capacity(edge_count);
    let mut back_index = 0usize;
    for (edge_index, edge) in graph.edges.iter().enumerate() {
        if edge.from >= n || edge.to >= n {
            continue;
        }
        let source = rects[edge.from];
        let target = rects[edge.to];
        let is_back = back[edge_index] || edge.from == edge.to;
        let points: Vec<Pos2> = if is_back {
            // Route cycles and self-loops around the trailing side so they
            // never cut through the boxes.
            let spread = 16.0 + back_index as f32 * 7.0;
            back_index += 1;
            if vertical {
                let out_x = source.max.x.max(target.max.x) + spread;
                vec![
                    pos2(source.max.x, source.center().y),
                    pos2(out_x, source.center().y),
                    pos2(out_x, target.center().y),
                    pos2(target.max.x, target.center().y),
                ]
            } else {
                let out_y = source.max.y.max(target.max.y) + spread;
                vec![
                    pos2(source.center().x, source.max.y),
                    pos2(source.center().x, out_y),
                    pos2(target.center().x, out_y),
                    pos2(target.center().x, target.max.y),
                ]
            }
        } else {
            vec![
                clip_to_rect(source, source.center(), target.center()),
                clip_to_rect(target, target.center(), source.center()),
            ]
        };
        edges.push(LaidEdge {
            from: edge.from,
            to: edge.to,
            kind: edge.kind,
            label: edge.label.clone(),
            points,
            back: is_back,
        });
    }

    // Content bounds (nodes + routed edges), then shift into padded origin.
    let mut min = pos2(f32::INFINITY, f32::INFINITY);
    let mut max = pos2(f32::NEG_INFINITY, f32::NEG_INFINITY);
    for rect in &rects {
        min = min.min(rect.min);
        max = max.max(rect.max);
    }
    for edge in &edges {
        for point in &edge.points {
            min = min.min(*point);
            max = max.max(*point);
        }
    }
    if !min.x.is_finite() || !min.y.is_finite() || !max.x.is_finite() || !max.y.is_finite() {
        min = pos2(0.0, 0.0);
        max = pos2(total_w.max(1.0), total_h.max(1.0));
    }
    let delta = vec2(CONTENT_PAD - min.x, CONTENT_PAD - min.y);
    for rect in &mut rects {
        *rect = rect.translate(delta);
    }
    for edge in &mut edges {
        for point in &mut edge.points {
            *point += delta;
        }
    }
    let width = (max.x - min.x).max(1.0) + 2.0 * CONTENT_PAD;
    let height = (max.y - min.y).max(1.0) + 2.0 * CONTENT_PAD;

    let nodes = (0..n)
        .map(|v| LaidNode {
            rect: rects[v],
            lines: metrics[v].0.clone(),
            shape: graph.nodes[v].shape,
        })
        .collect();

    Layout {
        nodes,
        edges,
        ranks: rank,
        rank_count,
        width,
        height,
    }
}

// ── Painting ────────────────────────────────────────────────────────────

fn polyline_midpoint(points: &[Pos2]) -> Option<Pos2> {
    if points.is_empty() {
        return None;
    }
    let total: f32 = points
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).length())
        .sum();
    if total < 1e-3 {
        return Some(points[0]);
    }
    let mut remaining = total * 0.5;
    for pair in points.windows(2) {
        let segment = (pair[1] - pair[0]).length();
        if segment > 0.0 && remaining <= segment {
            return Some(pair[0] + (pair[1] - pair[0]) * (remaining / segment));
        }
        remaining -= segment;
    }
    points.last().copied()
}

fn paint_arrow(painter: &egui::Painter, tip: Pos2, from: Pos2, color: Color32, scale: f32) {
    let delta = tip - from;
    let length = delta.length();
    if length < 1e-3 || !length.is_finite() {
        return;
    }
    let dir = delta / length;
    let arrow_len = (9.0 * scale).clamp(4.5, 9.5).min(length * 0.6);
    let half = arrow_len * 0.42;
    let perp = vec2(-dir.y, dir.x);
    let base = tip - dir * arrow_len;
    painter.add(Shape::convex_polygon(
        vec![tip, base + perp * half, base - perp * half],
        color,
        Stroke::NONE,
    ));
}

/// Parse and paint `source`. Returns `false` (drawing nothing) when the source
/// is outside the supported subset, so the caller can fall back to its editor.
pub fn draw(ui: &mut Ui, source: &str) -> bool {
    match parse(source) {
        Some(graph) => draw_graph(ui, &graph),
        None => false,
    }
}

/// Paint an already parsed flowchart in a bordered preview panel. Height
/// follows the scaled diagram and is clamped to 140–420 px; width fills
/// `ui.available_width()`. Stateless: no interaction, no repaint requests.
pub fn draw_graph(ui: &mut Ui, graph: &Flowchart) -> bool {
    if graph.nodes.is_empty() {
        return false;
    }
    let model = layout(graph);
    if !(model.width.is_finite() && model.height.is_finite())
        || model.width <= 0.0
        || model.height <= 0.0
    {
        return false;
    }

    let avail_w = ui.available_width().max(80.0);
    let inner_w = (avail_w - 2.0 * CONTENT_PAD).max(20.0);
    let inner_max_h = MAX_PREVIEW_H - 2.0 * CONTENT_PAD;
    let mut scale = (inner_w / model.width).min(1.0);
    if model.height * scale > inner_max_h {
        scale = inner_max_h / model.height;
    }
    scale = scale.max(0.15);
    let content_h = model.height * scale;
    let height = (content_h + 2.0 * CONTENT_PAD).clamp(MIN_PREVIEW_H, MAX_PREVIEW_H);
    let (rect, _) = ui.allocate_exact_size(vec2(avail_w, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, theme::RADIUS, theme::wash());
    painter.rect_stroke(rect, theme::RADIUS, theme::hairline(), StrokeKind::Inside);

    let origin = pos2(
        rect.center().x - model.width * scale / 2.0,
        rect.center().y - content_h / 2.0,
    );
    let map =
        |point: Pos2| -> Pos2 { pos2(origin.x + point.x * scale, origin.y + point.y * scale) };

    let node_fill: Color32 = theme::panel();
    let node_stroke = Stroke::new(1.2, theme::accent());
    let edge_color: Color32 = theme::muted();

    // ── Edges: lines, dashes, arrowheads ───────────────────────────────
    for edge in &model.edges {
        let screen: Vec<Pos2> = edge.points.iter().map(|point| map(*point)).collect();
        if screen.len() < 2 {
            continue;
        }
        let width = if edge.kind == EdgeKind::Thick {
            2.2
        } else {
            1.3
        };
        let stroke = Stroke::new(width, edge_color);
        match edge.kind {
            EdgeKind::Dotted => {
                let dash = (5.0 * scale).clamp(3.0, 6.0);
                let gap = (3.5 * scale).clamp(2.0, 4.5);
                for shape in Shape::dashed_line(&screen, stroke, dash, gap) {
                    painter.add(shape);
                }
            }
            _ => {
                painter.add(Shape::line(screen.clone(), stroke));
            }
        }
        if edge.kind != EdgeKind::Line {
            if let Some(pair) = screen
                .windows(2)
                .rev()
                .find(|pair| (pair[1] - pair[0]).length() > 0.5)
            {
                paint_arrow(&painter, pair[1], pair[0], edge_color, scale);
            }
        }
    }

    // ── Nodes: shape fill + outline ────────────────────────────────────
    for node in &model.nodes {
        let r = Rect::from_min_max(map(node.rect.min), map(node.rect.max));
        match node.shape {
            NodeShape::Rect => {
                painter.rect(
                    r,
                    CornerRadius::same(4),
                    node_fill,
                    node_stroke,
                    StrokeKind::Inside,
                );
            }
            NodeShape::Round => {
                let radius = (8.0 * scale).clamp(4.0, 10.0) as u8;
                painter.rect(
                    r,
                    CornerRadius::same(radius),
                    node_fill,
                    node_stroke,
                    StrokeKind::Inside,
                );
            }
            NodeShape::Stadium => {
                let radius = ((r.height() / 2.0).max(2.0).min(22.0)) as u8;
                painter.rect(
                    r,
                    CornerRadius::same(radius),
                    node_fill,
                    node_stroke,
                    StrokeKind::Inside,
                );
            }
            NodeShape::Diamond => {
                let c = r.center();
                let outline = vec![
                    pos2(c.x, r.top()),
                    pos2(r.right(), c.y),
                    pos2(c.x, r.bottom()),
                    pos2(r.left(), c.y),
                ];
                painter.add(Shape::convex_polygon(outline, node_fill, node_stroke));
            }
        }
    }

    // ── Node labels (≤ 2 lines, centered) ──────────────────────────────
    let font_size = (12.0 * scale).clamp(6.0, 13.0);
    let node_font = FontId::new(font_size, theme::medium());
    let line_h = font_size * 1.25;
    for node in &model.nodes {
        let center = map(node.rect.center());
        let count = node.lines.len() as f32;
        for (index, line) in node.lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let dy = (index as f32 - (count - 1.0) / 2.0) * line_h;
            painter.text(
                pos2(center.x, center.y + dy),
                Align2::CENTER_CENTER,
                line,
                node_font.clone(),
                theme::ink(),
            );
        }
    }

    // ── Edge labels on a small background plate ────────────────────────
    let edge_font_size = (10.5 * scale).clamp(6.5, 11.5);
    let edge_font = FontId::new(edge_font_size, FontFamily::Proportional);
    for edge in &model.edges {
        if edge.label.is_empty() {
            continue;
        }
        let Some(mid) = polyline_midpoint(&edge.points) else {
            continue;
        };
        let at = map(mid);
        let text = truncate_chars(&edge.label, 22);
        let plate = Rect::from_center_size(
            at,
            vec2(
                text.chars().count() as f32 * edge_font_size * 0.58 + 8.0,
                edge_font_size * 1.35 + 3.0,
            ),
        );
        painter.rect_filled(plate, 3.0, theme::wash());
        painter.text(
            at,
            Align2::CENTER_CENTER,
            &text,
            edge_font.clone(),
            theme::muted(),
        );
    }

    true
}

// ── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn node<'a>(graph: &'a Flowchart, id: &str) -> &'a Node {
        graph
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("node {id} missing"))
    }

    fn edge_pairs(graph: &Flowchart) -> Vec<(usize, usize, EdgeKind, &str)> {
        graph
            .edges
            .iter()
            .map(|edge| (edge.from, edge.to, edge.kind, edge.label.as_str()))
            .collect()
    }

    #[test]
    fn parses_td_chain_and_graph_alias() {
        let graph = parse("flowchart TD\nA[Start] --> B[Middle] --> C[End]").unwrap();
        assert_eq!(graph.dir, Direction::Down);
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(node(&graph, "A").label, "Start");
        assert_eq!(node(&graph, "B").label, "Middle");
        assert_eq!(node(&graph, "C").label, "End");
        assert_eq!(
            edge_pairs(&graph),
            vec![(0, 1, EdgeKind::Arrow, ""), (1, 2, EdgeKind::Arrow, "")]
        );

        // `graph` alias, trailing semicolons (the paste importer produces it).
        let graph = parse("graph LR;\nA-->B;\nB-->C;").unwrap();
        assert_eq!(graph.dir, Direction::Right);
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(graph.edges.len(), 2);
        assert_eq!(
            node(&graph, "A").label,
            "A",
            "auto-created node uses its id"
        );

        // Statements on the header line and several per line.
        let graph = parse("flowchart TB; A --> B; B --> C").unwrap();
        assert_eq!(graph.dir, Direction::Down);
        assert_eq!(graph.nodes.len(), 3);

        assert_eq!(parse("flowchart BT\nA --> B").unwrap().dir, Direction::Up);
        assert_eq!(parse("flowchart RL\nA --> B").unwrap().dir, Direction::Left);
        assert_eq!(parse("graph TD\nA --> B").unwrap().dir, Direction::Down);
    }

    #[test]
    fn parses_lr_branch_with_auto_nodes() {
        let graph = parse("flowchart LR\nA --> B\nA --> C\nB --> D").unwrap();
        assert_eq!(graph.dir, Direction::Right);
        let ids: Vec<&str> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
        assert_eq!(ids, vec!["A", "B", "C", "D"]);
        for n in &graph.nodes {
            assert_eq!(n.label, n.id, "undeclared nodes keep label = id");
            assert_eq!(n.shape, NodeShape::Rect);
        }
        assert_eq!(
            edge_pairs(&graph),
            vec![
                (0, 1, EdgeKind::Arrow, ""),
                (0, 2, EdgeKind::Arrow, ""),
                (1, 3, EdgeKind::Arrow, ""),
            ]
        );

        // A later explicit declaration updates a node created by a bare ref,
        // and a later declaration wins over an earlier one.
        let graph = parse("flowchart TD\nA --> B\nB[Decided]\nB[Final]").unwrap();
        assert_eq!(node(&graph, "B").label, "Final");
        assert_eq!(graph.nodes.len(), 2);
    }

    #[test]
    fn parses_shapes_and_quoted_labels() {
        let graph = parse(
            "flowchart TD\nA[Rect] --> B(Round) --> C{Diamond} --> D([Stadium])\nE[\"Some text\"] --> F[\"with [brackets] and ; semicolon\"]",
        )
        .unwrap();
        assert_eq!(node(&graph, "A").shape, NodeShape::Rect);
        assert_eq!(node(&graph, "A").label, "Rect");
        assert_eq!(node(&graph, "B").shape, NodeShape::Round);
        assert_eq!(node(&graph, "B").label, "Round");
        assert_eq!(node(&graph, "C").shape, NodeShape::Diamond);
        assert_eq!(node(&graph, "C").label, "Diamond");
        assert_eq!(node(&graph, "D").shape, NodeShape::Stadium);
        assert_eq!(node(&graph, "D").label, "Stadium");
        assert_eq!(node(&graph, "E").label, "Some text");
        assert_eq!(node(&graph, "F").label, "with [brackets] and ; semicolon");
        assert_eq!(graph.nodes.len(), 6);

        // Quoted label with spaces before the bracket, and the `((…))` form.
        let graph = parse("flowchart TD\nA[\" spaced \" ] --> B((Circle))").unwrap();
        assert_eq!(node(&graph, "A").label, "spaced");
        assert_eq!(node(&graph, "B").shape, NodeShape::Round);
    }

    #[test]
    fn parses_edge_kinds_and_labels() {
        let graph = parse(
            "flowchart TD\nA -->|yes| B\nB -- no --> C\nC -.->|later| D\nD ==> E\nE --- F\nF -->|  \"quoted\"  | G",
        )
        .unwrap();
        assert_eq!(
            edge_pairs(&graph),
            vec![
                (0, 1, EdgeKind::Arrow, "yes"),
                (1, 2, EdgeKind::Arrow, "no"),
                (2, 3, EdgeKind::Dotted, "later"),
                (3, 4, EdgeKind::Thick, ""),
                (4, 5, EdgeKind::Line, ""),
                (5, 6, EdgeKind::Arrow, "quoted"),
            ]
        );

        // Chained edges with labels on each hop; shapes declared mid-chain.
        let graph = parse("flowchart LR\nA[Start] -->|ok| B{Check} -.->|retry| C([Done])").unwrap();
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(node(&graph, "B").shape, NodeShape::Diamond);
        assert_eq!(node(&graph, "C").shape, NodeShape::Stadium);
        let pairs = edge_pairs(&graph);
        assert_eq!(pairs[0], (0, 1, EdgeKind::Arrow, "ok"));
        assert_eq!(pairs[1], (1, 2, EdgeKind::Dotted, "retry"));

        // `--->` is accepted as a plain arrow.
        let graph = parse("flowchart TD\nA ---> B").unwrap();
        assert_eq!(edge_pairs(&graph), vec![(0, 1, EdgeKind::Arrow, "")]);
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let graph = parse(
            "%% leading comment\n\n%%{init: {'theme': 'dark'}}%%\nflowchart TD\n\n%% between statements\nA --> B\n   \nB --> C\n%% trailing\n",
        )
        .unwrap();
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(graph.edges.len(), 2);
        // BOM at the start of a pasted string must not break the header.
        assert!(parse("\u{feff}flowchart TD\nA --> B").is_some());
    }

    #[test]
    fn unsupported_syntax_returns_none() {
        let unsupported = [
            "",
            "   \n\n",
            "%% only a comment",
            "flowchart TD",
            "flowchart TD\n%% no nodes",
            "flowchart XX\nA --> B",
            "flowchart\nA --> B",
            "flowchart TD extra\nA --> B",
            "sequenceDiagram\nA->>B: hi",
            "classDiagram\nA <|-- B",
            "stateDiagram-v2\n[*] --> A",
            "erDiagram\nA ||--o{ B : has",
            "pie title Pets\n\"Dogs\": 10",
            "gantt\nsection A\ntask: 1, 1, 2",
            "journey\ntitle My day",
            "mindmap\nroot((x))",
            "timeline\n2024 : event",
            "flowchart TD\nsubgraph One\nA --> B\nend",
            "flowchart TD\nA --> B\nstyle A fill:#f9f",
            "flowchart TD\nA --> B\nclassDef red fill:#f00",
            "flowchart TD\nA --> B\nclass A red",
            "flowchart TD\nA --> B\nclick A callback",
            "flowchart TD\nA --> B\nlinkStyle 0 stroke:#ff3",
            "flowchart TD\ndirection LR\nA --> B",
            "flowchart TD\nA --> B\nnote right of A: text",
            "flowchart TD\nA --> B\nB -->",
            "flowchart TD\nA[Unclosed --> B",
            "flowchart TD\nA[l] --> B[r] trailing",
            "flowchart TD\nA & B --> C",
            "flowchart TD\nA --> B & C",
            "flowchart TD\nA --x B",
            "flowchart TD\nA --o B",
            "flowchart TD\nA o--o B",
            "flowchart TD\nA -.- B",
            "flowchart TD\nA === B",
            "flowchart TD\nA --> B\nsubgraph S\nA --> B\nend",
            "flowchart TD\nA[(Database)] --> B",
            "flowchart TD\nA[[Subroutine]] --> B",
            "flowchart TD\nA{{Hexagon}} --> B",
            "flowchart TD\nA>Flag] --> B",
            "flowchart TD\nA:::cls --> B",
            "flowchart TD\nA0 --> A1\nflowchart LR",
            "flowchart TD\nA --> B %% inline comment",
            "flowchart TD\nA[\"unterminated] --> B",
            "flowchart TD\nA[\"x\" y] --> B",
            "flowchart TD\nA -->|unterminated B",
        ];
        for source in unsupported {
            assert!(
                parse(source).is_none(),
                "must be rejected, not half-drawn: {source:?}"
            );
        }
    }

    #[test]
    fn parser_limits_are_enforced() {
        // 120 nodes is the ceiling: a 119-edge chain fits, one more node does not.
        let mut exact = String::from("flowchart TD\n");
        for index in 0..(MAX_NODES - 1) {
            exact.push_str(&format!("N{index} --> N{}\n", index + 1));
        }
        let graph = parse(&exact).expect("exactly MAX_NODES nodes parse");
        assert_eq!(graph.nodes.len(), MAX_NODES);
        assert_eq!(graph.edges.len(), MAX_NODES - 1);

        let mut over = exact.clone();
        over.push_str(&format!("N{} --> Extra\n", MAX_NODES - 1));
        assert!(
            parse(&over).is_none(),
            "one node past MAX_NODES is rejected"
        );

        // 240 edges is the ceiling: 120 declared nodes, 4 rounds of 60 edges.
        let mut edges_ok = String::from("flowchart TD\n");
        for index in 0..MAX_NODES {
            edges_ok.push_str(&format!("E{index}\n"));
        }
        for _ in 0..4 {
            for index in 0..60 {
                edges_ok.push_str(&format!("E{index} --> E{}\n", index + 1));
            }
        }
        assert_eq!(parse(&edges_ok).unwrap().edges.len(), MAX_EDGES);

        let mut edges_over = edges_ok.clone();
        edges_over.push_str("E0 --> E1\n");
        assert!(
            parse(&edges_over).is_none(),
            "one edge past MAX_EDGES is rejected"
        );

        // Line length cap: a 500-character line is rejected.
        let filler = "x".repeat(MAX_LINE_CHARS);
        let too_long = format!("flowchart TD\nA[{filler}] --> B");
        assert!(parse(&too_long).is_none());

        // Label cap (inside the line cap): a 200-char label is rejected.
        let long_label = format!("flowchart TD\nA[{}] --> B", "y".repeat(200));
        assert!(parse(&long_label).is_none());

        // Source cap: many short valid comment lines beyond MAX_SOURCE_CHARS.
        let mut huge = String::from("flowchart TD\n");
        while huge.len() <= MAX_SOURCE_CHARS + 100 {
            huge.push_str("%% padding padding padding padding\n");
        }
        huge.push_str("A --> B\n");
        assert!(parse(&huge).is_none());
    }

    #[test]
    fn cycle_and_self_loop_are_handled() {
        let graph = parse("flowchart TD\nA --> B\nB --> C\nC --> A").unwrap();
        let model = layout(&graph);
        assert_eq!(model.ranks, vec![0, 1, 2]);
        assert_eq!(model.rank_count, 3);
        assert_eq!(model.edges.len(), 3);
        assert!(!model.edges[0].back);
        assert!(!model.edges[1].back);
        assert!(model.edges[2].back, "C --> A closes the cycle");
        assert_eq!(model.edges[2].points.len(), 4, "back edges route around");
        for node in &model.nodes {
            assert!(node.rect.min.x.is_finite() && node.rect.min.y.is_finite());
            assert!(node.rect.max.x.is_finite() && node.rect.max.y.is_finite());
        }
        for edge in &model.edges {
            for point in &edge.points {
                assert!(point.x.is_finite() && point.y.is_finite());
            }
        }
        assert!(model.width.is_finite() && model.height.is_finite());

        // Self-loop: one node, one back edge, no hang.
        let graph = parse("flowchart LR\nA --> A").unwrap();
        let model = layout(&graph);
        assert_eq!(model.nodes.len(), 1);
        assert_eq!(model.edges.len(), 1);
        assert!(model.edges[0].back);

        // Two-node cycle: A <-> B, the back edge is ignored for ranking.
        let graph = parse("flowchart TD\nA --> B\nB --> A").unwrap();
        let model = layout(&graph);
        assert_eq!(model.ranks, vec![0, 1]);
        assert!(model.edges[1].back);

        // A diamond-shaped cycle plus a tail.
        let graph = parse("flowchart TD\nA --> B\nB --> C\nC --> D\nD --> B").unwrap();
        let model = layout(&graph);
        assert_eq!(model.ranks, vec![0, 1, 2, 3]);
        assert!(model.edges[3].back);
    }

    #[test]
    fn layout_is_deterministic_and_direction_aware() {
        let source = "flowchart TD\nA[Start] --> B{Check}\nB -->|yes| C([Done])\nB -->|no| D[Fix]\nD --> B\nA --> C";
        let graph = parse(source).unwrap();
        let first = layout(&graph);
        let second = layout(&graph);
        assert_eq!(
            first, second,
            "layout must be a pure deterministic function"
        );
        assert_eq!(first.ranks, vec![0, 1, 2, 2]);
        assert_eq!(first.rank_count, 3);
        assert_eq!(first.nodes.len(), 4);
        assert_eq!(first.edges.len(), 5);
        assert!(first.edges[3].back, "D --> B is a back edge");
        for node in &first.nodes {
            assert!(node.rect.width() > 0.0 && node.rect.height() > 0.0);
            assert!(node.rect.min.x >= 0.0 && node.rect.min.y >= 0.0);
            assert!(node.rect.max.x <= first.width && node.rect.max.y <= first.height);
        }

        // TD: deeper ranks sit lower; LR: further right; RL: further left; BT: higher.
        let graph = parse("flowchart TD\nA --> B --> C").unwrap();
        let model = layout(&graph);
        assert!(model.nodes[0].rect.center().y < model.nodes[1].rect.center().y);
        assert!(model.nodes[1].rect.center().y < model.nodes[2].rect.center().y);

        let graph = parse("flowchart LR\nA --> B --> C").unwrap();
        let model = layout(&graph);
        assert!(model.nodes[0].rect.center().x < model.nodes[1].rect.center().x);
        assert!(model.nodes[1].rect.center().x < model.nodes[2].rect.center().x);

        let graph = parse("flowchart RL\nA --> B --> C").unwrap();
        let model = layout(&graph);
        assert!(model.nodes[0].rect.center().x > model.nodes[1].rect.center().x);
        assert!(model.nodes[1].rect.center().x > model.nodes[2].rect.center().x);

        let graph = parse("flowchart BT\nA --> B --> C").unwrap();
        let model = layout(&graph);
        assert!(model.nodes[0].rect.center().y > model.nodes[1].rect.center().y);
        assert!(model.nodes[1].rect.center().y > model.nodes[2].rect.center().y);

        // Branches in one rank share the layer and do not overlap.
        let graph = parse("flowchart TD\nA --> B\nA --> C\nA --> D").unwrap();
        let model = layout(&graph);
        assert_eq!(model.ranks, vec![0, 1, 1, 1]);
        let mut xs: Vec<f32> = model.nodes[1..].iter().map(|n| n.rect.min.x).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for pair in xs.windows(2) {
            assert!(pair[1] > pair[0], "sibling nodes must not overlap");
        }
    }

    #[test]
    fn layout_stays_finite_at_the_limits() {
        let mut source = String::from("flowchart LR\n");
        for index in 0..(MAX_NODES - 1) {
            source.push_str(&format!("N{index} --> N{}\n", index + 1));
        }
        let graph = parse(&source).unwrap();
        let model = layout(&graph);
        assert_eq!(model.nodes.len(), MAX_NODES);
        assert!(model.width.is_finite() && model.width > 0.0);
        assert!(model.height.is_finite() && model.height > 0.0);
        for node in &model.nodes {
            assert!(node.rect.min.x.is_finite() && node.rect.max.y.is_finite());
        }
        for edge in &model.edges {
            for point in &edge.points {
                assert!(point.x.is_finite() && point.y.is_finite());
            }
        }
    }

    #[test]
    fn wrap_label_is_two_lines_and_char_safe() {
        assert_eq!(wrap_label("Hello world", 24), vec!["Hello world"]);
        assert_eq!(wrap_label("", 24), vec![""]);
        assert_eq!(wrap_label("   ", 24), vec![""]);

        let two = wrap_label("A rather long label that wraps", 24);
        assert_eq!(two, vec!["A rather long label that", "wraps"]);
        assert!(two.iter().all(|line| line.chars().count() <= 24));

        let three = wrap_label(
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda",
            24,
        );
        assert_eq!(three.len(), 2, "never more than two lines");
        assert!(three[1].ends_with('…'), "overflow is marked: {three:?}");
        assert!(three.iter().all(|line| line.chars().count() <= 24));

        // One very long word is hard-split, never dropped and never panics.
        let word = "x".repeat(70);
        let hard = wrap_label(&word, 24);
        assert_eq!(hard.len(), 2);
        assert!(hard[1].ends_with('…'));
        assert!(hard.iter().all(|line| line.chars().count() <= 24));

        // Multibyte: Cyrillic and euro signs stay on char boundaries.
        let ru = wrap_label("Привет мир это довольно длинная подпись узла", 24);
        assert_eq!(ru.len(), 2);
        assert!(ru.iter().all(|line| line.chars().count() <= 24));
        let multibyte = wrap_label(&"€".repeat(60), 24);
        assert_eq!(multibyte.len(), 2);
        assert!(multibyte.iter().all(|line| line.chars().count() <= 24));
        for line in &multibyte {
            assert!(line.chars().all(|c| c == '€' || c == '…'));
        }

        assert_eq!(truncate_chars("abcdef", 4), "abc…");
        assert_eq!(truncate_chars("abc", 4), "abc");
        assert_eq!(truncate_chars("привет", 4), "при…");
    }

    #[test]
    fn node_sizes_stay_bounded() {
        // 29 words = 144 chars, under the 160-char label cap but far past
        // what two 24-char lines can show.
        let long = format!("flowchart TD\nA[\"{}\"] --> B", "word ".repeat(29).trim());
        let graph = parse(&long).unwrap();
        let model = layout(&graph);
        let a = node(&graph, "A");
        assert!(a.label.chars().count() > 48);
        for node in &model.nodes {
            assert!(node.lines.len() <= 2);
            assert!(node.rect.width() <= 240.0);
            assert!(node.rect.height() <= 56.0);
        }
        let rendered = &model.nodes[0];
        assert_eq!(rendered.lines.len(), 2);
        assert!(rendered.lines[1].ends_with('…'));
        assert!(rendered.lines.iter().all(|line| line.chars().count() <= 24));
    }

    fn run_draw(source: &str) -> (bool, Vec<egui::epaint::ClippedShape>) {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720.0, 900.0))),
            ..Default::default()
        };
        let mut drawn = false;
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_width(680.0);
            drawn = draw(ui, source);
        });
        out.textures_delta.clear();
        (drawn, out.shapes)
    }

    #[test]
    fn headless_draw_paints_shapes_for_all_node_kinds() {
        let source = "flowchart TD\nA([Start]) --> B{Check}\nB -->|yes| C[Work]\nB -- no --> D(Round)\nC --> E([Done])\nD --> B";
        let (drawn, shapes) = run_draw(source);
        assert!(drawn, "parsed flowchart draws");
        assert!(!shapes.is_empty());
        let rects = shapes
            .iter()
            .filter(|clipped| matches!(clipped.shape, Shape::Rect(_)))
            .count();
        // Preview plate + its hairline + the four boxed nodes.
        assert!(rects >= 6, "rect shapes (plate + nodes): {rects}");
        let polygons = shapes
            .iter()
            .filter(|clipped| matches!(clipped.shape, Shape::Path(_)))
            .count();
        // Solid edges, the back-edge loop, the diamond and the arrowheads
        // are all path shapes.
        assert!(
            polygons >= 8,
            "edges + diamond + arrowheads are path shapes: {polygons}"
        );
        let texts = shapes
            .iter()
            .filter(|clipped| matches!(clipped.shape, Shape::Text(_)))
            .count();
        assert!(texts >= 5, "node + edge labels are painted: {texts}");
        let other_shapes = shapes
            .iter()
            .filter(|clipped| {
                !matches!(
                    clipped.shape,
                    Shape::Rect(_) | Shape::Path(_) | Shape::Text(_)
                )
            })
            .count();
        assert!(
            other_shapes <= shapes.len() / 2,
            "the preview paints only rects, paths and text"
        );
    }

    #[test]
    fn headless_draw_handles_directions_and_cycles() {
        for source in [
            "flowchart LR\nA --> B --> C --> A",
            "flowchart RL\nA -.-> B\nB ==> C",
            "flowchart BT\nA --- B\nB -->|back| A",
            "graph TD;\nA-->B;",
            "flowchart TD\nA --> A",
        ] {
            let (drawn, shapes) = run_draw(source);
            assert!(drawn, "draws: {source:?}");
            assert!(!shapes.is_empty(), "painted shapes: {source:?}");
        }
    }

    #[test]
    fn headless_draw_returns_false_on_unsupported_source() {
        let (drawn, shapes) = run_draw("sequenceDiagram\nA->>B: hi");
        assert!(!drawn);
        assert!(
            shapes.is_empty(),
            "nothing is painted for a rejected source"
        );

        let (drawn, _) = run_draw("");
        assert!(!drawn);
        let (drawn, _) = run_draw("flowchart TD\nsubgraph S\nA --> B\nend");
        assert!(!drawn);
    }

    fn measure_preview(source: &str) -> f32 {
        let graph = parse(source).unwrap();
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720.0, 4000.0))),
            ..Default::default()
        };
        let mut height = 0.0_f32;
        let mut out = ctx.run_ui(raw, |ui| {
            ui.set_width(680.0);
            // `allocate_exact_size` also advances the cursor by the vertical
            // item spacing, so subtract it to read the widget's own height.
            let spacing = ui.spacing().item_spacing.y;
            let before = ui.cursor().min.y;
            assert!(draw_graph(ui, &graph));
            height = ui.cursor().min.y - before - spacing;
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
        height
    }

    #[test]
    fn preview_height_grows_with_rank_count_and_is_clamped() {
        let single = measure_preview("flowchart TD\nA");
        assert_eq!(
            single, MIN_PREVIEW_H,
            "a one-node chart clamps to the minimum"
        );
        let short = measure_preview("flowchart TD\nA --> B");
        assert!(short >= MIN_PREVIEW_H && short <= MAX_PREVIEW_H);
        assert!(
            short > single,
            "more ranks grow the preview: {short} vs {single}"
        );
        let medium = measure_preview("flowchart TD\nA --> B --> C --> D");
        assert!(
            medium > short,
            "four ranks taller than two: {medium} vs {short}"
        );
        assert!(medium <= MAX_PREVIEW_H);

        let mut tall_source = String::from("flowchart TD\n");
        for index in 0..40 {
            tall_source.push_str(&format!("A{index} --> A{}\n", index + 1));
        }
        let tall = measure_preview(&tall_source);
        assert_eq!(tall, MAX_PREVIEW_H, "a 40-rank chain clamps to the maximum");
    }
}
