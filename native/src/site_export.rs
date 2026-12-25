//! Static wiki/site export from a CapsuleCraft vault (wave 9 core).
//!
//! Pure, deterministic and offline: a vault of capsules becomes a folder of
//! plain HTML pages plus one stylesheet and two tiny vanilla scripts. No
//! server, no database, no external fonts/CDN/images/scripts — everything
//! works from `file://`.
//!
//! [`build_site`] returns the whole site as `relative path -> bytes` so it can
//! be inspected and tested without touching the disk; [`export_site`] writes
//! that map into a folder and reports what it wrote. Rendering of blocks,
//! headers and attachments is reused from [`crate::export`] so the static site
//! and the single-page HTML export never drift apart.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::Serialize;

use crate::export::{
    html_escape, render_attachments_html, render_html_block, render_page_header,
};
use crate::links;
use crate::mime::Capsule;

/// Built-in stylesheet themes for the generated site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SiteTheme {
    /// Warm paper light theme with a serif body; dark variant via
    /// `prefers-color-scheme: dark`.
    #[default]
    Paper,
    /// Cool slate dark theme with a system sans body; light variant via
    /// `prefers-color-scheme: light`.
    Slate,
}

impl SiteTheme {
    fn key(self) -> &'static str {
        match self {
            SiteTheme::Paper => "paper",
            SiteTheme::Slate => "slate",
        }
    }
}

/// Options for a generated site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteOptions {
    /// Site name shown in the sidebar brand, home heading and page titles.
    pub title: String,
    /// Built-in CSS theme.
    pub theme: SiteTheme,
}

impl Default for SiteOptions {
    fn default() -> Self {
        Self {
            title: FALLBACK_TITLE.to_string(),
            theme: SiteTheme::Paper,
        }
    }
}

/// What [`export_site`] wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteSummary {
    /// Number of capsule pages rendered under `pages/`.
    pub pages: usize,
    /// Total number of files written (pages + index + assets).
    pub files: usize,
}

const FALLBACK_TITLE: &str = "CapsuleCraft Wiki";
const MAX_SLUG_LEN: usize = 64;
/// Upper bound for the plain-text body stored per entry in `search.js`, so a
/// huge vault does not produce an unbounded search index.
const MAX_SEARCH_TEXT_CHARS: usize = 1600;

const WIKILINK_OPEN: &str = "<span class=\"wikilink\">[[";
const WIKILINK_CLOSE: &str = "]]</span>";

/// Build the whole static site in memory.
///
/// Keys are relative paths using `/` separators:
/// `index.html`, `pages/<slug>.html`, `assets/site.css`, `assets/site.js`,
/// `assets/search.js`. Pure and deterministic: the same capsules and options
/// always produce byte-identical output, no filesystem or clock access.
pub fn build_site(capsules: &[Capsule], options: &SiteOptions) -> BTreeMap<String, Vec<u8>> {
    let slugs = assign_slugs(capsules);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    files.insert(
        "index.html".to_string(),
        render_index(capsules, &slugs, options).into_bytes(),
    );
    for (index, _capsule) in capsules.iter().enumerate() {
        let relative = format!("pages/{}.html", slugs[index]);
        files.insert(
            relative,
            render_page(capsules, &slugs, index, options).into_bytes(),
        );
    }
    files.insert(
        "assets/site.css".to_string(),
        site_css(options.theme).into_bytes(),
    );
    files.insert("assets/site.js".to_string(), SITE_JS.as_bytes().to_vec());
    files.insert(
        "assets/search.js".to_string(),
        search_js(capsules, &slugs).into_bytes(),
    );

    files
}

/// Write the site from [`build_site`] into `out_dir`.
///
/// Creates `out_dir` (and `pages/`, `assets/`) as needed, refuses a target
/// that exists but is not a directory, and only ever writes the relative
/// paths produced by [`build_site`] — no other file in `out_dir` is touched
/// or removed, so stale pages from an earlier export are left alone.
pub fn export_site(
    capsules: &[Capsule],
    out_dir: &Path,
    options: &SiteOptions,
) -> Result<SiteSummary, String> {
    match fs::metadata(out_dir) {
        Ok(meta) if meta.is_file() => {
            return Err(format!(
                "Export target {} is a file, not a directory",
                out_dir.display()
            ));
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(format!(
                "Export target {} is not a directory",
                out_dir.display()
            ));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "Cannot inspect export folder {}: {err}",
                out_dir.display()
            ));
        }
    }

    fs::create_dir_all(out_dir)
        .map_err(|err| format!("Cannot create export folder {}: {err}", out_dir.display()))?;

    let files = build_site(capsules, options);
    let mut written = 0usize;
    for (relative, bytes) in &files {
        if !is_safe_relative_path(relative) {
            return Err(format!("Refusing to write unsafe site path: {relative}"));
        }
        let destination = out_dir.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("Cannot create {}: {err}", parent.display()))?;
        }
        fs::write(&destination, bytes)
            .map_err(|err| format!("Cannot write {}: {err}", destination.display()))?;
        written += 1;
    }

    Ok(SiteSummary {
        pages: capsules.len(),
        files: written,
    })
}

/// Only plain relative `a/b.ext` paths without traversal or drive prefixes.
fn is_safe_relative_path(relative: &str) -> bool {
    !relative.is_empty()
        && !relative.starts_with('/')
        && !relative.contains('\\')
        && !relative.contains(':')
        && relative
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

// ---------------------------------------------------------------------------
// Slugs
// ---------------------------------------------------------------------------

fn display_title(capsule: &Capsule) -> String {
    let trimmed = capsule.subject.trim();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed.to_string()
    }
}

fn site_title(options: &SiteOptions) -> String {
    let trimmed = options.title.trim();
    if trimmed.is_empty() {
        FALLBACK_TITLE.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Deterministic page slug: lowercased ASCII-ish subject (`a-z0-9` and single
/// hyphens), fallback `page-<n>`, collisions get `-2`, `-3`, ….
fn assign_slugs(capsules: &[Capsule]) -> Vec<String> {
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut slugs = Vec::with_capacity(capsules.len());
    for (index, capsule) in capsules.iter().enumerate() {
        let base = base_slug(&capsule.subject, index);
        let mut candidate = base.clone();
        let mut suffix = 2usize;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        slugs.push(candidate);
    }
    slugs
}

fn base_slug(subject: &str, index: usize) -> String {
    let mut slug = String::new();
    let mut last_hyphen = true; // suppresses leading and repeated hyphens
    for ch in subject.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            if slug.len() >= MAX_SLUG_LEN {
                break;
            }
            slug.push(ch);
            last_hyphen = false;
        } else if !last_hyphen {
            if slug.len() >= MAX_SLUG_LEN {
                break;
            }
            slug.push('-');
            last_hyphen = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        format!("page-{}", index + 1)
    } else {
        slug
    }
}

// ---------------------------------------------------------------------------
// HTML rendering
// ---------------------------------------------------------------------------

fn document(title: &str, options: &SiteOptions, base: &str, content: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"{theme}\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"generator\" content=\"CapsuleCraft\">\n<title>{title}</title>\n<link rel=\"stylesheet\" href=\"{base}assets/site.css\">\n</head>\n<body>\n{content}<script src=\"{base}assets/search.js\"></script>\n<script src=\"{base}assets/site.js\"></script>\n</body>\n</html>\n",
        theme = options.theme.key(),
        title = html_escape(title),
        base = base,
        content = content,
    )
}

fn render_index(capsules: &[Capsule], slugs: &[String], options: &SiteOptions) -> String {
    let title = site_title(options);
    let sidebar = render_sidebar(capsules, slugs, options, "pages/", None);
    let page_count = if capsules.len() == 1 {
        "1 page".to_string()
    } else {
        format!("{} pages", capsules.len())
    };

    let mut out = String::new();
    out.push_str("<div class=\"layout\">\n");
    out.push_str(&sidebar);
    out.push_str("<main class=\"content\">\n");
    out.push_str(&format!(
        "<header class=\"index-header\">\n<h1 class=\"site-title\">{}</h1>\n<p class=\"site-meta\">{} · offline static wiki</p>\n</header>\n",
        html_escape(&title),
        page_count
    ));
    out.push_str(
        "<div class=\"search\" role=\"search\">\n<label class=\"visually-hidden\" for=\"site-search\">Search pages</label>\n<input id=\"site-search\" type=\"search\" placeholder=\"Search pages…\" autocomplete=\"off\" spellcheck=\"false\">\n<p id=\"search-status\" class=\"search-status\" aria-live=\"polite\"></p>\n<ul id=\"search-results\" class=\"search-results\" hidden></ul>\n</div>\n",
    );

    let tags = tag_counts(capsules);
    if !tags.is_empty() {
        out.push_str("<section class=\"tag-cloud\" aria-label=\"Tags\">\n<h2>Tags</h2>\n<p class=\"tags\">\n");
        for (tag, count) in tags {
            let escaped = html_escape(&tag);
            out.push_str(&format!(
                "<button type=\"button\" class=\"tag tag-filter\" data-tag-filter=\"{escaped}\">#{escaped} <span class=\"tag-count\">{count}</span></button>\n"
            ));
        }
        out.push_str("</p>\n</section>\n");
    }

    out.push_str("<section class=\"page-index\" id=\"page-index\">\n<h2>Pages</h2>\n");
    if capsules.is_empty() {
        out.push_str("<p class=\"empty\">No pages in this vault yet.</p>\n");
    } else {
        let mut order: Vec<usize> = (0..capsules.len()).collect();
        sort_by_subject(&mut order, capsules);
        out.push_str("<ul id=\"page-list\" class=\"page-list\">\n");
        for index in order {
            let capsule = &capsules[index];
            out.push_str(&format!(
                "<li class=\"page-item\"><a class=\"page-link\" href=\"pages/{}.html\">{}</a>",
                html_escape(&slugs[index]),
                html_escape(&display_title(capsule))
            ));
            let date = capsule.date.trim();
            if !date.is_empty() {
                out.push_str(&format!(
                    "<span class=\"page-date\"> · {}</span>",
                    html_escape(date)
                ));
            }
            out.push_str("</li>\n");
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</section>\n");
    out.push_str("</main>\n</div>\n");

    document(&title, options, "", &out)
}

fn render_page(
    capsules: &[Capsule],
    slugs: &[String],
    index: usize,
    options: &SiteOptions,
) -> String {
    let capsule = &capsules[index];
    let title = display_title(capsule);
    let page_title = format!("{} · {}", title, site_title(options));
    let sidebar = render_sidebar(capsules, slugs, options, "", Some(index));
    let header = render_page_header(capsule);

    let mut body = render_body_blocks(capsule);
    if body.trim().is_empty() {
        body.push_str("<p class=\"empty\">This page has no content yet.</p>\n");
    }
    let body = linkify_wikilinks(&body, capsules, slugs);

    let attachments = render_attachments_html(&capsule.attachments);
    let backlinks = render_backlinks(capsules, slugs, index);

    let content = format!(
        "<div class=\"layout\">\n{sidebar}<main class=\"content\">\n<article class=\"page\">\n{header}<div class=\"page-body\">\n{body}</div>\n{attachments}{backlinks}<nav class=\"page-nav\"><a href=\"../index.html\">← All pages</a></nav>\n</article>\n</main>\n</div>\n"
    );

    document(&page_title, options, "../", &content)
}

/// Render all blocks of a capsule, falling back to `plain_body` /
/// `html_body` for imported (non-native) emails that have no blocks.
fn render_body_blocks(capsule: &Capsule) -> String {
    let mut body = String::new();
    for block in &capsule.blocks {
        render_html_block(block, &capsule.attachments, &mut body);
    }
    if body.trim().is_empty() {
        let fallback = capsule
            .plain_body
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                capsule
                    .html_body
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                    .map(crate::mail::html_to_text)
            });
        if let Some(text) = fallback {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            body.push_str("<div class=\"plain-body\">");
            body.push_str(&html_escape(normalized.trim()));
            body.push_str("</div>\n");
        }
    }
    body
}

/// Turn the `[[wiki]]` spans produced by `export.rs` into real links to the
/// generated page, and mark unresolved targets as `missing`.
fn linkify_wikilinks(html: &str, capsules: &[Capsule], slugs: &[String]) -> String {
    let mut out = String::with_capacity(html.len() + 16);
    let mut rest = html;
    while let Some(open) = rest.find(WIKILINK_OPEN) {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + WIKILINK_OPEN.len()..];
        let Some(close) = after_open.find(WIKILINK_CLOSE) else {
            out.push_str(&rest[open..]);
            return out;
        };
        let escaped_inner = &after_open[..close];
        let plain = unescape_html(escaped_inner);
        let (target, label) = match plain.split_once('|') {
            Some((target, label)) => (target.trim(), label.trim()),
            None => (plain.trim(), plain.trim()),
        };
        let resolved = if target.is_empty() {
            None
        } else {
            links::resolve(target, capsules)
        };
        match resolved {
            Some(index) if index < slugs.len() => {
                out.push_str("<a class=\"wikilink\" href=\"");
                out.push_str(&html_escape(&format!("{}.html", slugs[index])));
                out.push_str("\">");
                out.push_str(&html_escape(label));
                out.push_str("</a>");
            }
            _ => {
                out.push_str("<span class=\"wikilink missing\">[[");
                out.push_str(escaped_inner);
                out.push_str("]]</span>");
            }
        }
        rest = &after_open[close + WIKILINK_CLOSE.len()..];
    }
    out.push_str(rest);
    out
}

/// Decode the five entities produced by `export::html_escape`, so a wiki
/// target can be resolved against the unescaped capsule titles.
fn unescape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let decoded = if tail.starts_with("&amp;") {
            Some(("&", 5))
        } else if tail.starts_with("&lt;") {
            Some(("<", 4))
        } else if tail.starts_with("&gt;") {
            Some((">", 4))
        } else if tail.starts_with("&quot;") {
            Some(("\"", 6))
        } else if tail.starts_with("&#39;") {
            Some(("'", 5))
        } else {
            None
        };
        match decoded {
            Some((replacement, len)) => {
                out.push_str(replacement);
                rest = &tail[len..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn render_backlinks(capsules: &[Capsule], slugs: &[String], index: usize) -> String {
    let incoming = links::backlinks(capsules, index);
    if incoming.is_empty() {
        return String::new();
    }
    let mut out = String::from("<section class=\"backlinks\">\n<h2>Linked from</h2>\n<ul>\n");
    for other in incoming {
        if other >= slugs.len() {
            continue;
        }
        out.push_str(&format!(
            "<li><a href=\"{}.html\">{}</a></li>\n",
            html_escape(&slugs[other]),
            html_escape(&display_title(&capsules[other]))
        ));
    }
    out.push_str("</ul>\n</section>\n");
    out
}

// ---------------------------------------------------------------------------
// Sidebar tree
// ---------------------------------------------------------------------------

fn render_sidebar(
    capsules: &[Capsule],
    slugs: &[String],
    options: &SiteOptions,
    href_base: &str,
    current: Option<usize>,
) -> String {
    let home = if href_base.is_empty() {
        "index.html"
    } else {
        "../index.html"
    };
    let mut out = String::new();
    out.push_str("<aside class=\"sidebar\">\n");
    out.push_str(&format!(
        "<a class=\"site-brand\" href=\"{home}\">{}</a>\n",
        html_escape(&site_title(options))
    ));
    out.push_str(
        "<nav class=\"site-nav\" aria-label=\"Pages\">\n<p class=\"site-nav-label\">Pages</p>\n",
    );
    if capsules.is_empty() {
        out.push_str("<p class=\"nav-empty\">No pages yet.</p>\n");
    } else {
        let parents = parent_links(capsules);
        let count = capsules.len();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut roots: Vec<usize> = Vec::new();
        for (index, parent) in parents.iter().enumerate() {
            match parent {
                Some(parent) if *parent < count && *parent != index => {
                    children[*parent].push(index);
                }
                _ => roots.push(index),
            }
        }
        sort_by_subject(&mut roots, capsules);
        for list in children.iter_mut() {
            sort_by_subject(list, capsules);
        }
        render_tree(
            &children,
            &roots,
            capsules,
            slugs,
            href_base,
            current,
            &mut out,
        );
    }
    out.push_str("</nav>\n</aside>\n");
    out
}

/// Resolve each page's `parent_id` to a parent index. A parent that points
/// back into its own ancestry (cycle) or to an unknown page (orphan) is
/// ignored, so the page becomes a root instead of looping forever.
fn parent_links(capsules: &[Capsule]) -> Vec<Option<usize>> {
    let raw: Vec<Option<usize>> = capsules
        .iter()
        .map(|capsule| {
            capsule
                .parent_id
                .as_deref()
                .filter(|parent| !parent.trim().is_empty())
                .and_then(|parent| links::resolve(parent, capsules))
        })
        .collect();
    let count = capsules.len();
    raw.iter()
        .enumerate()
        .map(|(index, parent)| {
            let mut cursor = *parent;
            let mut steps = 0usize;
            while let Some(parent_index) = cursor {
                if parent_index == index || parent_index >= count || steps > count {
                    return None;
                }
                cursor = raw[parent_index];
                steps += 1;
            }
            *parent
        })
        .collect()
}

fn sort_by_subject(indices: &mut [usize], capsules: &[Capsule]) {
    indices.sort_by(|a, b| {
        capsules[*a]
            .subject
            .trim()
            .to_lowercase()
            .cmp(&capsules[*b].subject.trim().to_lowercase())
            .then_with(|| a.cmp(b))
    });
}

fn render_tree(
    children: &[Vec<usize>],
    indices: &[usize],
    capsules: &[Capsule],
    slugs: &[String],
    href_base: &str,
    current: Option<usize>,
    out: &mut String,
) {
    out.push_str("<ul class=\"nav-tree\">\n");
    for &index in indices {
        out.push_str("<li>");
        let href = format!("{}{}.html", href_base, slugs[index]);
        if current == Some(index) {
            out.push_str(&format!(
                "<a class=\"nav-link current\" aria-current=\"page\" href=\"{}\">{}</a>",
                html_escape(&href),
                html_escape(&display_title(&capsules[index]))
            ));
        } else {
            out.push_str(&format!(
                "<a class=\"nav-link\" href=\"{}\">{}</a>",
                html_escape(&href),
                html_escape(&display_title(&capsules[index]))
            ));
        }
        if !children[index].is_empty() {
            render_tree(
                children,
                &children[index],
                capsules,
                slugs,
                href_base,
                current,
                out,
            );
        }
        out.push_str("</li>\n");
    }
    out.push_str("</ul>\n");
}

// ---------------------------------------------------------------------------
// Tags and search index
// ---------------------------------------------------------------------------

/// Tag cloud entries: `(tag, page count)`, most used first, then alphabetical.
fn tag_counts(capsules: &[Capsule]) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for capsule in capsules {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for tag in &capsule.tags {
            let trimmed = tag.trim();
            if !trimmed.is_empty() && seen.insert(trimmed) {
                *counts.entry(trimmed.to_string()).or_insert(0) += 1;
            }
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });
    list
}

#[derive(Serialize)]
struct SearchEntry {
    title: String,
    url: String,
    tags: Vec<String>,
    text: String,
}

/// `assets/search.js`: `window.CAPSULE_SITE_SEARCH = [...]`. The JSON has
/// `<`, `>` and `&` escaped as `\uXXXX` so it stays safe even if inlined in
/// HTML, and each page's plain-text body is capped at
/// [`MAX_SEARCH_TEXT_CHARS`] characters.
fn search_js(capsules: &[Capsule], slugs: &[String]) -> String {
    let entries: Vec<SearchEntry> = capsules
        .iter()
        .enumerate()
        .map(|(index, capsule)| SearchEntry {
            title: display_title(capsule),
            url: format!("pages/{}.html", slugs[index]),
            tags: capsule
                .tags
                .iter()
                .map(|tag| tag.trim().to_string())
                .filter(|tag| !tag.is_empty())
                .collect(),
            text: truncate_chars(&search_body_text(capsule), MAX_SEARCH_TEXT_CHARS),
        })
        .collect();
    let json = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string());
    let json = json
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    format!("window.CAPSULE_SITE_SEARCH = {json};\n")
}

/// Plain-text page body for the search index: every string in the block
/// data (via `links::page_text`), with `[[ ]]`, `**` and backticks stripped,
/// falling back to `plain_body` / `html_body` for imported emails.
fn search_body_text(capsule: &Capsule) -> String {
    let full = links::page_text(capsule);
    let body = full
        .strip_prefix(capsule.subject.as_str())
        .unwrap_or(&full)
        .trim_start_matches('\n');
    let mut text = strip_markup(body);
    if text.trim().is_empty() {
        let fallback = capsule
            .plain_body
            .as_deref()
            .map(str::to_string)
            .or_else(|| capsule.html_body.as_deref().map(crate::mail::html_to_text));
        if let Some(fallback) = fallback {
            text = strip_markup(&fallback);
        }
    }
    text
}

fn strip_markup(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '[' if chars.peek() == Some(&'[') => {
                chars.next();
            }
            ']' if chars.peek() == Some(&']') => {
                chars.next();
            }
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
            }
            '`' => {}
            _ => cleaned.push(ch),
        }
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

// ---------------------------------------------------------------------------
// Stylesheet (two built-in themes)
// ---------------------------------------------------------------------------

fn site_css(theme: SiteTheme) -> String {
    let header = format!("/* CapsuleCraft static wiki - theme: {} */\n", theme.key());
    let tokens = match theme {
        SiteTheme::Paper => PAPER_TOKENS,
        SiteTheme::Slate => SLATE_TOKENS,
    };
    let mut css = String::with_capacity(header.len() + tokens.len() + SITE_CSS_COMMON.len() + 2);
    css.push_str(&header);
    css.push_str(tokens);
    css.push('\n');
    css.push_str(SITE_CSS_COMMON);
    css
}

/// Warm paper light palette (serif body); dark variant via
/// `prefers-color-scheme: dark`.
const PAPER_TOKENS: &str = r##":root {
  color-scheme: light dark;
  --bg: #f2ece0;
  --surface: #fbf7ee;
  --surface-2: #f0e9da;
  --ink: #2b2418;
  --muted: #6a5d4a;
  --faint: #8d7f69;
  --border: #ddd2bc;
  --accent: #9a4b1e;
  --accent-soft: #f0dfc9;
  --code-bg: #efe6d3;
  --code-ink: #2b2418;
  --missing: #a33a3a;
  --shadow: 0 1px 2px rgba(58, 44, 22, 0.08);
  --font-body: Georgia, "Iowan Old Style", "Palatino Linotype", "Book Antiqua", "Times New Roman", serif;
  --font-ui: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Noto Sans", sans-serif;
  --font-mono: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  --page-width: 860px;
  --sidebar-width: 280px;
}
@media (prefers-color-scheme: dark) {
  :root {
    color-scheme: dark;
    --bg: #19150f;
    --surface: #221d15;
    --surface-2: #2b241b;
    --ink: #ece2d0;
    --muted: #b5a68f;
    --faint: #8d7f69;
    --border: #3b3225;
    --accent: #e2a36b;
    --accent-soft: #33281a;
    --code-bg: #1d1811;
    --code-ink: #e7dcc8;
    --missing: #f08c8c;
    --shadow: 0 1px 2px rgba(0, 0, 0, 0.35);
  }
}"##;

/// Cool slate dark palette (system sans body); light variant via
/// `prefers-color-scheme: light`.
const SLATE_TOKENS: &str = r##":root {
  color-scheme: dark light;
  --bg: #0e1319;
  --surface: #151c24;
  --surface-2: #1c2530;
  --ink: #e3eaf2;
  --muted: #9fb0c2;
  --faint: #74869a;
  --border: #2a3745;
  --accent: #6cb6ff;
  --accent-soft: #17293d;
  --code-bg: #111922;
  --code-ink: #d8e3ef;
  --missing: #ff8a8a;
  --shadow: 0 1px 2px rgba(0, 0, 0, 0.35);
  --font-body: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Noto Sans", sans-serif;
  --font-ui: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Noto Sans", sans-serif;
  --font-mono: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  --page-width: 860px;
  --sidebar-width: 280px;
}
@media (prefers-color-scheme: light) {
  :root {
    color-scheme: light;
    --bg: #eef2f7;
    --surface: #ffffff;
    --surface-2: #e9eff6;
    --ink: #16202b;
    --muted: #53657a;
    --faint: #7a8b9e;
    --border: #d3deea;
    --accent: #1f6feb;
    --accent-soft: #e2eefc;
    --code-bg: #eef2f7;
    --code-ink: #16202b;
    --missing: #b42318;
    --shadow: 0 1px 2px rgba(22, 32, 43, 0.08);
  }
}"##;

/// Rules shared by both themes; every colour comes from the variables above.
const SITE_CSS_COMMON: &str = r##"* { box-sizing: border-box; }
html { -webkit-text-size-adjust: 100%; scroll-behavior: smooth; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--ink);
  font-family: var(--font-body);
  font-size: 17px;
  line-height: 1.68;
}
a { color: var(--accent); text-decoration-thickness: 1px; text-underline-offset: 2px; }
a:hover { text-decoration-thickness: 2px; }
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 3px; }
[hidden] { display: none !important; }
.visually-hidden {
  position: absolute !important;
  width: 1px;
  height: 1px;
  margin: -1px;
  padding: 0;
  overflow: hidden;
  clip: rect(0 0 0 0);
  white-space: nowrap;
  border: 0;
}

/* Shell: sidebar + content */
.layout {
  display: grid;
  grid-template-columns: var(--sidebar-width) minmax(0, 1fr);
  min-height: 100vh;
}
.sidebar {
  position: sticky;
  top: 0;
  align-self: start;
  max-height: 100vh;
  overflow-y: auto;
  padding: 26px 18px 32px;
  background: var(--surface);
  border-right: 1px solid var(--border);
  font-family: var(--font-ui);
  font-size: 0.92rem;
}
.site-brand {
  display: block;
  margin-bottom: 14px;
  color: var(--ink);
  font-weight: 700;
  font-size: 1.02rem;
  letter-spacing: -0.01em;
  text-decoration: none;
  overflow-wrap: anywhere;
}
.site-brand:hover { color: var(--accent); }
.site-nav-label {
  margin: 16px 0 6px;
  color: var(--faint);
  font-size: 0.72rem;
  font-weight: 700;
  letter-spacing: 0.08em;
  text-transform: uppercase;
}
.nav-tree { margin: 0; padding: 0; list-style: none; }
.nav-tree .nav-tree {
  margin: 0;
  padding: 0 0 0 14px;
  border-left: 1px solid var(--border);
}
.nav-tree li { margin: 1px 0; }
.nav-link {
  display: block;
  padding: 3px 8px;
  border-radius: 6px;
  color: var(--muted);
  text-decoration: none;
  overflow-wrap: anywhere;
}
.nav-link:hover { background: var(--surface-2); color: var(--ink); }
.nav-link.current { background: var(--accent-soft); color: var(--accent); font-weight: 700; }
.nav-empty { color: var(--muted); font-style: italic; }
.content { min-width: 0; padding: 36px 32px 72px; }

/* Index / search / tag cloud */
.index-header, .search, .tag-cloud, .page-index {
  max-width: var(--page-width);
  margin-left: auto;
  margin-right: auto;
}
.site-title { margin: 0 0 6px; font-size: 2.2rem; line-height: 1.15; letter-spacing: -0.02em; overflow-wrap: anywhere; }
.site-meta { margin: 0 0 22px; color: var(--muted); font-family: var(--font-ui); font-size: 0.92rem; }
.search { position: relative; margin-bottom: 26px; font-family: var(--font-ui); }
.search input {
  width: 100%;
  padding: 12px 14px;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--surface);
  color: var(--ink);
  font-family: var(--font-ui);
  font-size: 1rem;
  box-shadow: var(--shadow);
}
.search input:focus { outline: 2px solid var(--accent); outline-offset: 1px; border-color: var(--accent); }
.search-status { margin: 8px 2px 0; min-height: 1.2em; color: var(--muted); font-size: 0.85rem; }
.search-results {
  margin: 10px 0 0;
  padding: 0;
  list-style: none;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  overflow: hidden;
}
.search-result { padding: 12px 14px; border-top: 1px solid var(--border); }
.search-result:first-child { border-top: 0; }
.search-result-title { display: block; font-weight: 700; font-size: 1rem; text-decoration: none; }
.search-result-title:hover { text-decoration: underline; }
.search-result-meta { margin: 4px 0 0; color: var(--accent); font-size: 0.78rem; }
.search-result-snippet { margin: 4px 0 0; color: var(--muted); font-size: 0.86rem; line-height: 1.5; overflow-wrap: anywhere; }
.tag-cloud { margin-bottom: 26px; }
.tag-cloud h2, .page-index h2 {
  margin: 0 0 10px;
  font-family: var(--font-ui);
  font-size: 0.8rem;
  letter-spacing: 0.09em;
  text-transform: uppercase;
  color: var(--muted);
}
.tags { margin: 0; display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
.tag {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 1px 9px;
  border: 0;
  border-radius: 999px;
  background: var(--accent-soft);
  color: var(--accent);
  font-family: var(--font-ui);
  font-size: 0.78rem;
  font-weight: 600;
  line-height: 1.7;
}
button.tag { cursor: pointer; }
button.tag:hover { outline: 1px solid var(--accent); }
.tag-count { color: var(--muted); font-weight: 500; }
.page-list { margin: 0; padding: 0; list-style: none; display: grid; gap: 8px; }
.page-item {
  padding: 12px 14px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  font-family: var(--font-ui);
}
.page-link { font-size: 1.05rem; font-weight: 700; text-decoration: none; overflow-wrap: anywhere; }
.page-link:hover { text-decoration: underline; }
.page-date { color: var(--muted); font-size: 0.82rem; }
.empty { color: var(--muted); font-style: italic; }

/* Article page */
.page {
  max-width: var(--page-width);
  margin: 0 auto;
  padding: 34px 40px 44px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: var(--shadow);
}
.page-header { margin-bottom: 26px; padding-bottom: 18px; border-bottom: 1px solid var(--border); }
.doc-title { margin: 0 0 10px; font-size: 2.05rem; line-height: 1.18; letter-spacing: -0.015em; overflow-wrap: anywhere; }
.meta { margin: 0 0 10px; color: var(--muted); font-family: var(--font-ui); font-size: 0.86rem; }
.page-header .tags { margin-top: 0; }
.page-body { overflow-wrap: anywhere; }
.page-body > :first-child { margin-top: 0; }
.page-body > :last-child { margin-bottom: 0; }
.plain-body { white-space: pre-wrap; overflow-wrap: anywhere; }

/* Typography and inline formatting */
.page-body h1, .page-body h2, .page-body h3 { margin: 1.5em 0 0.5em; line-height: 1.25; letter-spacing: -0.01em; }
.page-body h1 { font-size: 1.7rem; }
.page-body h2 { font-size: 1.4rem; }
.page-body h3 { font-size: 1.15rem; }
p { margin: 0.75em 0; }
code {
  padding: 0.1em 0.35em;
  border-radius: 4px;
  background: var(--code-bg);
  color: var(--code-ink);
  font-family: var(--font-mono);
  font-size: 0.88em;
}
pre {
  margin: 1em 0;
  padding: 14px 16px;
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--code-bg);
  line-height: 1.5;
}
pre code { padding: 0; background: transparent; font-size: 0.86rem; white-space: pre; }
.code-block { border-left: 3px solid var(--border); }
pre[data-language]:not([data-language=""])::before {
  content: attr(data-language);
  display: block;
  margin-bottom: 6px;
  color: var(--faint);
  font-family: var(--font-ui);
  font-size: 0.72rem;
  letter-spacing: 0.06em;
  text-transform: uppercase;
}
.code-output { border-left: 3px solid var(--accent); }
.code-error { border-left: 3px solid var(--missing); color: var(--missing); }

/* Wiki links: resolved, unresolved */
.wikilink {
  color: var(--accent);
  text-decoration: underline;
  text-decoration-style: dotted;
  text-decoration-thickness: 1px;
  text-underline-offset: 2px;
}
a.wikilink { text-decoration-style: solid; }
.wikilink.missing { color: var(--missing); text-decoration-style: dotted; cursor: help; }

/* Task lists */
.task-title { margin-top: 1.2em; }
.task-list { margin: 0.6em 0 1.2em; padding: 0; list-style: none; }
.task-item { display: flex; flex-wrap: wrap; align-items: baseline; gap: 8px; margin: 0.3em 0; }
.task-item label { display: inline-flex; align-items: baseline; gap: 8px; }
.task-item input[type="checkbox"] { margin: 0; transform: translateY(1px); accent-color: var(--accent); }
.task-item.is-done .task-text { color: var(--muted); text-decoration: line-through; }
.task-meta { color: var(--faint); font-family: var(--font-ui); font-size: 0.8rem; }

/* Callouts */
blockquote {
  margin: 1em 0;
  padding: 12px 16px;
  border-left: 4px solid var(--accent);
  border-radius: 0 8px 8px 0;
  background: var(--accent-soft);
}
blockquote p { margin: 0.25em 0; }
.callout-title { margin-top: 0; font-weight: 700; }
.callout-emerald { border-left-color: #10b981; }
.callout-amber { border-left-color: #f59e0b; }
.callout-purple { border-left-color: #a78bfa; }
.callout-rose { border-left-color: #fb7185; }

/* Math (escaped LaTeX source fallback) */
.math { font-family: "Cambria Math", "STIX Two Math", "Latin Modern Math", Georgia, serif; }
.math code { padding: 0; background: transparent; font-family: inherit; font-size: 1em; }
.math-display {
  margin: 1em 0;
  padding: 12px 16px;
  overflow-x: auto;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--surface-2);
  text-align: center;
}
.math-inline { display: inline; }

/* Tables / grids */
.table-meta { margin: 1.2em 0 0.4em; color: var(--muted); font-family: var(--font-ui); font-size: 0.86rem; }
.table-wrap { margin: 0.6em 0 1.2em; overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-family: var(--font-ui); font-size: 0.92rem; }
th, td { padding: 7px 10px; border: 1px solid var(--border); text-align: left; vertical-align: top; }
th { background: var(--surface-2); font-weight: 700; }
tbody tr:nth-child(even) td { background: var(--surface-2); }
.grid-missing { color: var(--muted); }

/* Images / embeds */
figure.image-block { max-width: 100%; margin: 1.2em 0; }
figure.image-block img { display: block; max-width: 100%; height: auto; border: 1px solid var(--border); border-radius: 6px; }
figcaption { margin-top: 6px; color: var(--muted); font-family: var(--font-ui); font-size: 0.86rem; }
.image-placeholder {
  padding: 14px 16px;
  border: 1px dashed var(--border);
  border-radius: 8px;
  background: var(--surface-2);
  color: var(--muted);
}
.pdf-embed, .audio-note, .canvas-embed, .ai-opponent, .diagram-embed { margin: 1em 0; }
.diagram-caption { margin-bottom: 0.4em; }
.canvas-elements { margin: 0.4em 0 1em; }
.element-kind { color: var(--muted); font-family: var(--font-mono); font-size: 0.9em; }

/* Attachments */
.attachments { margin-top: 34px; padding-top: 16px; border-top: 1px solid var(--border); }
.attachments h2 { margin-top: 0; font-size: 1.25rem; }
.attachments ul { padding-left: 1.2em; }
.attachments li { margin: 0.35em 0; font-family: var(--font-ui); font-size: 0.9rem; overflow-wrap: anywhere; }
.attachment-thumb {
  max-width: 160px;
  max-height: 120px;
  margin-right: 6px;
  vertical-align: middle;
  border: 1px solid var(--border);
  border-radius: 4px;
}

/* Backlinks and page footer nav */
.backlinks { margin-top: 30px; padding-top: 16px; border-top: 1px solid var(--border); font-family: var(--font-ui); }
.backlinks h2 {
  margin: 0 0 8px;
  font-size: 0.8rem;
  letter-spacing: 0.09em;
  text-transform: uppercase;
  color: var(--muted);
}
.backlinks ul { margin: 0; padding-left: 1.1em; }
.backlinks li { margin: 0.25em 0; }
.page-nav { margin-top: 30px; font-family: var(--font-ui); font-size: 0.9rem; }

/* Responsive: below 900px the sidebar collapses to the top */
@media (max-width: 900px) {
  .layout { display: block; }
  .sidebar {
    position: static;
    max-height: none;
    overflow: visible;
    padding: 16px 18px 12px;
    border-right: 0;
    border-bottom: 1px solid var(--border);
  }
  .site-nav .nav-tree { max-height: 38vh; overflow-y: auto; }
  .content { padding: 22px 16px 48px; }
  .page { padding: 22px 18px 30px; border-radius: 10px; }
  .doc-title { font-size: 1.65rem; }
  .site-title { font-size: 1.8rem; }
}

@media (prefers-reduced-motion: reduce) {
  html { scroll-behavior: auto; }
  *, *::before, *::after {
    animation-duration: 0.001ms !important;
    animation-iteration-count: 1 !important;
    transition-duration: 0.001ms !important;
  }
}

/* Print: clean paper output, no chrome */
@media print {
  :root { color-scheme: light; }
  body { background: #fff; color: #111; font-size: 11pt; }
  .layout { display: block; }
  .sidebar, .search, .page-nav, .tag-cloud, .backlinks { display: none; }
  .content { padding: 0; }
  .page { max-width: none; border: 0; border-radius: 0; box-shadow: none; padding: 0; background: #fff; }
  a { color: #111; text-decoration: underline; }
  pre, blockquote, table, figure, .task-item { break-inside: avoid; }
  pre { white-space: pre-wrap; overflow-wrap: anywhere; }
  thead { display: table-header-group; }
}
"##;

// ---------------------------------------------------------------------------
// Client-side search (vanilla JS, works from file://)
// ---------------------------------------------------------------------------

/// Tiny search over `window.CAPSULE_SITE_SEARCH`: filters by title, tags and
/// text, renders results with `textContent` only (never `innerHTML`), and
/// falls back to the full page list when the query is empty.
const SITE_JS: &str = r##"(function () {
  'use strict';
  var input = document.getElementById('site-search');
  if (!input) {
    return;
  }
  var results = document.getElementById('search-results');
  var status = document.getElementById('search-status');
  var pageIndex = document.getElementById('page-index');
  if (!results) {
    return;
  }
  var entries = Array.isArray(window.CAPSULE_SITE_SEARCH) ? window.CAPSULE_SITE_SEARCH : [];

  function normalise(value) {
    return (typeof value === 'string' ? value : '').toLowerCase().replace(/\s+/g, ' ').trim();
  }

  function cleanUrl(value) {
    if (typeof value !== 'string') {
      return '';
    }
    if (!/^[a-z0-9][a-z0-9._\/-]*$/.test(value) || value.indexOf('..') !== -1) {
      return '';
    }
    return value;
  }

  var docs = [];
  for (var i = 0; i < entries.length; i++) {
    var entry = entries[i] || {};
    var tags = [];
    if (Array.isArray(entry.tags)) {
      for (var t = 0; t < entry.tags.length; t++) {
        var tag = normalise(entry.tags[t]);
        if (tag) {
          tags.push(tag);
        }
      }
    }
    docs.push({
      title: typeof entry.title === 'string' ? entry.title : '',
      url: cleanUrl(entry.url),
      tags: tags,
      text: typeof entry.text === 'string' ? entry.text : '',
      haystack: normalise([entry.title, tags.join(' '), entry.text].join(' '))
    });
  }

  function termsOf(query) {
    var normalised = normalise(query);
    return normalised ? normalised.split(' ') : [];
  }

  function matches(doc, terms) {
    for (var i = 0; i < terms.length; i++) {
      if (doc.haystack.indexOf(terms[i]) === -1) {
        return false;
      }
    }
    return true;
  }

  function snippet(text, terms) {
    if (text.length <= 150) {
      return text;
    }
    var lower = text.toLowerCase();
    var at = -1;
    for (var i = 0; i < terms.length && at === -1; i++) {
      at = lower.indexOf(terms[i]);
    }
    if (at === -1) {
      return text.slice(0, 150) + '…';
    }
    var start = Math.max(0, at - 50);
    var end = Math.min(text.length, at + 100);
    return (start > 0 ? '…' : '') + text.slice(start, end) + (end < text.length ? '…' : '');
  }

  function removeChildren(node) {
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
  }

  function render(list, terms) {
    removeChildren(results);
    if (list.length === 0) {
      status.textContent = 'No matching pages.';
      return;
    }
    status.textContent = list.length === 1 ? '1 page found.' : list.length + ' pages found.';
    for (var i = 0; i < list.length; i++) {
      var doc = list[i];
      var item = document.createElement('li');
      item.className = 'search-result';
      var link = document.createElement('a');
      link.className = 'search-result-title';
      link.textContent = doc.title || 'Untitled';
      if (doc.url) {
        link.setAttribute('href', doc.url);
      }
      item.appendChild(link);
      if (doc.tags.length) {
        var meta = document.createElement('p');
        meta.className = 'search-result-meta';
        meta.textContent = doc.tags.map(function (tag) { return '#' + tag; }).join(' ');
        item.appendChild(meta);
      }
      if (doc.text) {
        var snip = document.createElement('p');
        snip.className = 'search-result-snippet';
        snip.textContent = snippet(doc.text, terms);
        item.appendChild(snip);
      }
      results.appendChild(item);
    }
  }

  function update() {
    var terms = termsOf(input.value);
    if (terms.length === 0) {
      removeChildren(results);
      status.textContent = '';
      results.hidden = true;
      if (pageIndex) {
        pageIndex.hidden = false;
      }
      return;
    }
    results.hidden = false;
    if (pageIndex) {
      pageIndex.hidden = true;
    }
    var found = [];
    for (var i = 0; i < docs.length; i++) {
      if (matches(docs[i], terms)) {
        found.push(docs[i]);
      }
    }
    render(found, terms);
  }

  input.addEventListener('input', update);

  var filters = document.querySelectorAll('[data-tag-filter]');
  for (var f = 0; f < filters.length; f++) {
    filters[f].addEventListener('click', function (event) {
      input.value = event.currentTarget.getAttribute('data-tag-filter') || '';
      update();
      input.focus();
    });
  }

  if (input.value) {
    update();
  }
})();
"##;

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn capsule(subject: &str, blocks: Vec<Value>) -> Capsule {
        let id: String = subject
            .to_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        let mut capsule = Capsule::blank(
            format!("<{id}@vault.local>"),
            "page.eml".to_string(),
            subject.to_string(),
        );
        capsule.from = "you@vault.local".into();
        capsule.date = "Fri, 23 Oct 2026 12:00:00 +0300".into();
        capsule.blocks = blocks;
        capsule
    }

    fn paragraph(text: &str) -> Value {
        json!({"id": "p", "type": "paragraph", "data": {"text": text}})
    }

    fn text_of<'a>(site: &'a BTreeMap<String, Vec<u8>>, path: &str) -> &'a str {
        let bytes = site
            .get(path)
            .unwrap_or_else(|| panic!("missing site file: {path}; have {:?}", site.keys()));
        std::str::from_utf8(bytes).expect("site file is utf-8")
    }

    fn page_keys(site: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
        site.keys()
            .filter(|key| key.starts_with("pages/"))
            .cloned()
            .collect()
    }

    #[test]
    fn defaults_are_paper_and_capsulecraft_wiki() {
        let options = SiteOptions::default();
        assert_eq!(options.title, "CapsuleCraft Wiki");
        assert_eq!(options.theme, SiteTheme::Paper);
    }

    #[test]
    fn build_site_creates_slugs_collisions_and_fallback_for_special_characters() {
        let capsules = vec![
            capsule("Hello World", vec![]),
            capsule("Hello World", vec![]),
            capsule("Hello, World!", vec![]),
            capsule("  Привет мир  ", vec![]),
            capsule("../../etc/passwd", vec![]),
            capsule("", vec![]),
        ];
        let site = build_site(&capsules, &SiteOptions::default());
        assert_eq!(page_keys(&site).len(), 6);
        assert!(site.contains_key("pages/hello-world.html"));
        assert!(site.contains_key("pages/hello-world-2.html"));
        assert!(site.contains_key("pages/hello-world-3.html"));
        assert!(site.contains_key("pages/page-4.html"));
        assert!(site.contains_key("pages/etc-passwd.html"));
        assert!(site.contains_key("pages/page-6.html"));
        // Every page path is one safe component of [a-z0-9-].
        for key in page_keys(&site) {
            let slug = key
                .strip_prefix("pages/")
                .and_then(|rest| rest.strip_suffix(".html"))
                .expect("pages/<slug>.html");
            assert!(!slug.is_empty());
            assert!(slug
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'));
            assert!(slug
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric()));
        }
        // Empty subject renders as Untitled.
        let untitled = text_of(&site, "pages/page-6.html");
        assert!(untitled.contains("<h1 class=\"doc-title\">Untitled</h1>"));
    }

    #[test]
    fn slugs_never_contain_dots_slashes_or_backslashes() {
        let capsules = vec![
            capsule("..", vec![]),
            capsule("../index.html", vec![]),
            capsule("a/b\\c", vec![]),
            capsule("....//....//x", vec![]),
        ];
        let site = build_site(&capsules, &SiteOptions::default());
        for key in page_keys(&site) {
            assert!(!key.contains(".."), "unsafe key: {key}");
            let slug = key
                .strip_prefix("pages/")
                .unwrap()
                .strip_suffix(".html")
                .unwrap();
            assert!(!slug.contains('/') && !slug.contains('\\') && !slug.contains('.'));
        }
    }

    #[test]
    fn wiki_links_resolve_to_anchors_and_missing_targets_stay_spans() {
        let mut target = capsule("Roadmap & more", vec![paragraph("Plan")]);
        target.tags = vec!["plan".into()];
        let source = capsule(
            "Source",
            vec![paragraph(
                "See [[Roadmap & more]] and [[Ghost]] and [[roadmap & MORE|the roadmap]].",
            )],
        );
        let capsules = vec![target, source];
        let site = build_site(&capsules, &SiteOptions::default());
        let source_html = text_of(&site, "pages/source.html");
        assert!(source_html.contains(
            "<a class=\"wikilink\" href=\"roadmap-more.html\">Roadmap &amp; more</a>"
        ));
        assert!(source_html.contains("<span class=\"wikilink missing\">[[Ghost]]</span>"));
        // Aliased link resolves by its target and shows the label.
        assert!(source_html.contains(
            "<a class=\"wikilink\" href=\"roadmap-more.html\">the roadmap</a>"
        ));
        // No raw wikilink span for the resolved labels remains.
        assert!(!source_html.contains("<span class=\"wikilink\">[[Roadmap"));
    }

    #[test]
    fn target_page_lists_backlinks() {
        let target = capsule("Target Page", vec![paragraph("Body")]);
        let other = capsule("Zebra", vec![paragraph("See [[Target Page]].")]);
        let earlier = capsule("Alpha", vec![paragraph("Also [[target page]] here")]);
        let capsules = vec![target, other, earlier];
        let site = build_site(&capsules, &SiteOptions::default());
        let target_html = text_of(&site, "pages/target-page.html");
        assert!(target_html.contains("<section class=\"backlinks\">"));
        assert!(target_html.contains("<h2>Linked from</h2>"));
        // Sorted by subject: Alpha before Zebra.
        let alpha_at = target_html
            .find("<a href=\"alpha.html\">Alpha</a>")
            .expect("alpha backlink");
        let zebra_at = target_html
            .find("<a href=\"zebra.html\">Zebra</a>")
            .expect("zebra backlink");
        assert!(alpha_at < zebra_at);
        // A page nobody links to has no backlinks section.
        let alpha_html = text_of(&site, "pages/alpha.html");
        assert!(!alpha_html.contains("class=\"backlinks\""));
    }

    #[test]
    fn subject_tags_and_body_scripts_are_escaped_everywhere() {
        let mut page = capsule(
            "Title <script>alert(1)</script>",
            vec![
                paragraph("Body <script>alert('x')</script> & \"quoted\""),
                json!({"id": "c", "type": "code_repl", "data": {"language": "rust", "code": "let x = \"<tag>\";"}}),
            ],
        );
        page.tags = vec!["<b>tag</b>".into(), "a&b".into()];
        let capsules = vec![page];
        let site = build_site(&capsules, &SiteOptions::default());

        let index_html = text_of(&site, "index.html");
        let page_html = text_of(&site, "pages/title-script-alert-1-script.html");

        for html in [index_html, page_html] {
            assert!(!html.contains("Title <script>"), "raw subject leaked");
            assert!(!html.contains("<script>alert"), "raw body script leaked");
            assert!(!html.contains("<b>tag</b>"), "raw tag leaked");
            assert!(!html.contains("data-tag-filter=\"<b>"), "raw tag attr leaked");
            assert!(!html.contains("<script>"), "unexpected inline script tag");
            assert!(html.contains("&lt;script&gt;"));
        }
        assert!(page_html.contains(
            "<title>Title &lt;script&gt;alert(1)&lt;/script&gt; · CapsuleCraft Wiki</title>"
        ));
        assert!(page_html.contains(
            "<h1 class=\"doc-title\">Title &lt;script&gt;alert(1)&lt;/script&gt;</h1>"
        ));
        assert!(page_html.contains(
            "<p>Body &lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &amp; &quot;quoted&quot;</p>"
        ));
        assert!(page_html.contains("<span class=\"tag\">#&lt;b&gt;tag&lt;/b&gt;</span>"));
        assert!(page_html.contains("<span class=\"tag\">#a&amp;b</span>"));
        assert!(page_html.contains("let x = &quot;&lt;tag&gt;&quot;;"));
        assert!(index_html.contains("Title &lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(index_html.contains("data-tag-filter=\"&lt;b&gt;tag&lt;/b&gt;\""));
        assert!(index_html.contains("href=\"pages/title-script-alert-1-script.html\""));
    }

    #[test]
    fn search_js_is_a_valid_prefix_and_escapes_content() {
        let mut page = capsule(
            "Rust & <Tips>",
            vec![paragraph(
                "Body <script>alert('x')</script> `code` [[Target]] **bold**",
            )],
        );
        page.tags = vec!["lang".into(), "tag<&>".into()];
        let target = capsule("Target", vec![paragraph("Target body")]);
        let site = build_site(&[page, target], &SiteOptions::default());
        let raw = text_of(&site, "assets/search.js");

        const PREFIX: &str = "window.CAPSULE_SITE_SEARCH = ";
        assert!(raw.starts_with(PREFIX));
        assert!(raw.ends_with(";\n"));
        assert!(
            !raw.contains("<script>"),
            "search.js must not embed raw script tags"
        );
        assert!(raw.contains("\\u003cscript\\u003e"));
        assert!(raw.contains("\\u003cTips\\u003e"));

        let json_text = raw
            .strip_prefix(PREFIX)
            .unwrap()
            .strip_suffix(";\n")
            .unwrap();
        let parsed: Value = serde_json::from_str(json_text).expect("valid JSON array");
        let entries = parsed.as_array().expect("array");
        assert_eq!(entries.len(), 2);
        let first = &entries[0];
        assert_eq!(first["title"], "Rust & <Tips>");
        assert_eq!(first["url"], "pages/rust-tips.html");
        assert_eq!(first["tags"], json!(["lang", "tag<&>"]));
        let text = first["text"].as_str().expect("text");
        assert!(text.contains("Body <script>alert('x')</script>"));
        assert!(!text.contains('`'));
        assert!(!text.contains("[["));
        assert!(text.contains("Target"));
        let second = &entries[1];
        assert_eq!(second["url"], "pages/target.html");
        assert_eq!(second["text"], "Target body");
    }

    #[test]
    fn search_text_is_capped_per_page() {
        let huge = "word ".repeat(5000);
        let page = capsule("Huge", vec![paragraph(&huge)]);
        let site = build_site(&[page], &SiteOptions::default());
        let raw = text_of(&site, "assets/search.js");
        let json_text = raw
            .strip_prefix("window.CAPSULE_SITE_SEARCH = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap();
        let parsed: Value = serde_json::from_str(json_text).unwrap();
        let text = parsed[0]["text"].as_str().unwrap();
        assert!(text.chars().count() <= MAX_SEARCH_TEXT_CHARS + 1);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn paper_and_slate_generate_different_css_themes() {
        let capsules = vec![capsule("Page", vec![paragraph("Body")])];
        let paper = build_site(&capsules, &SiteOptions::default());
        let slate = build_site(
            &capsules,
            &SiteOptions {
                title: "CapsuleCraft Wiki".into(),
                theme: SiteTheme::Slate,
            },
        );
        let paper_css = text_of(&paper, "assets/site.css");
        let slate_css = text_of(&slate, "assets/site.css");
        assert_ne!(paper_css, slate_css);
        assert!(paper_css.contains("theme: paper"));
        assert!(paper_css.contains("--bg: #f2ece0"));
        assert!(paper_css.contains("Georgia"));
        assert!(paper_css.contains("prefers-color-scheme: dark"));
        assert!(slate_css.contains("theme: slate"));
        assert!(slate_css.contains("--bg: #0e1319"));
        assert!(slate_css.contains("prefers-color-scheme: light"));
        assert!(!slate_css.contains("theme: paper"));
        // Both share the layout and styling hooks without external resources.
        for css in [paper_css, slate_css] {
            assert!(css.contains("@media (max-width: 900px)"));
            assert!(css.contains("@media (prefers-reduced-motion: reduce)"));
            assert!(css.contains("@media print"));
            assert!(css.contains(".wikilink.missing"));
            assert!(css.contains(".task-item"));
            assert!(css.contains(".callout-title"));
            assert!(css.contains(".code-block"));
            assert!(css.contains(".code-output"));
            assert!(!css.contains("http://") && !css.contains("https://"));
            assert!(!css.contains("@import") && !css.contains("url("));
        }
        // The theme key also switches the html data attribute.
        assert!(text_of(&paper, "index.html").contains("data-theme=\"paper\""));
        assert!(text_of(&slate, "index.html").contains("data-theme=\"slate\""));
    }

    #[test]
    fn generated_html_has_no_external_references() {
        let capsules = vec![
            capsule("Home", vec![paragraph("See [[Other]]")]),
            capsule("Other", vec![paragraph("Back to [[Home]]")]),
        ];
        let site = build_site(&capsules, &SiteOptions::default());
        for (path, bytes) in &site {
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(!text.contains("http://"), "external url in {path}");
            assert!(!text.contains("https://"), "external url in {path}");
            assert!(!text.contains("src=\"//"), "protocol-relative url in {path}");
        }
        let page_html = text_of(&site, "pages/home.html");
        assert!(page_html.contains("href=\"../assets/site.css\""));
        assert!(page_html.contains("src=\"../assets/search.js\""));
        assert!(page_html.contains("src=\"../assets/site.js\""));
        assert!(page_html.contains("href=\"../index.html\""));
        assert!(page_html.contains("href=\"other.html\""));
        let index_html = text_of(&site, "index.html");
        assert!(index_html.contains("href=\"assets/site.css\""));
        assert!(index_html.contains("href=\"pages/home.html\""));
        assert!(index_html.contains("id=\"site-search\""));
    }

    #[test]
    fn site_js_uses_text_content_and_no_inner_html() {
        let site = build_site(&[], &SiteOptions::default());
        let js = text_of(&site, "assets/site.js");
        assert!(js.contains("CAPSULE_SITE_SEARCH"));
        assert!(js.contains("textContent"));
        assert!(!js.contains("innerHTML"));
        assert!(!js.contains("http://") && !js.contains("https://"));
        assert!(js.contains("addEventListener('input'"));
    }

    #[test]
    fn build_site_is_deterministic_across_runs() {
        let mut a = capsule("Alpha Page", vec![paragraph("Links [[Beta]]")]);
        a.tags = vec!["zeta".into(), "alpha".into()];
        let mut b = capsule("Beta Page", vec![paragraph("Body [[Alpha Page]]")]);
        b.tags = vec!["alpha".into()];
        let capsules = vec![a, b];
        let options = SiteOptions::default();
        let first = build_site(&capsules, &options);
        let second = build_site(&capsules, &options);
        assert_eq!(first, second);
        // Tag cloud is sorted by count then name: alpha (2) before zeta (1).
        let index_html = text_of(&first, "index.html");
        let alpha_at = index_html.find("data-tag-filter=\"alpha\"").unwrap();
        let zeta_at = index_html.find("data-tag-filter=\"zeta\"").unwrap();
        assert!(alpha_at < zeta_at);
    }

    #[test]
    fn empty_vault_builds_index_and_assets_only() {
        let site = build_site(&[], &SiteOptions::default());
        let keys: Vec<&str> = site.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "assets/search.js",
                "assets/site.css",
                "assets/site.js",
                "index.html",
            ]
        );
        let index_html = text_of(&site, "index.html");
        assert!(index_html.contains("<h1 class=\"site-title\">CapsuleCraft Wiki</h1>"));
        assert!(index_html.contains("No pages in this vault yet."));
        assert!(index_html.contains("id=\"site-search\""));
        assert!(!index_html.contains("class=\"tag-cloud\""));
        let search = text_of(&site, "assets/search.js");
        assert_eq!(search, "window.CAPSULE_SITE_SEARCH = [];\n");
    }

    #[test]
    fn sidebar_tree_follows_parent_id_and_guards_cycles_and_orphans() {
        let mut root = capsule("Root", vec![paragraph("Root body")]);
        root.message_id = "<root@vault.local>".into();
        let mut child = capsule("Child", vec![paragraph("Child body")]);
        child.message_id = "<child@vault.local>".into();
        child.parent_id = Some("<root@vault.local>".into());
        let mut orphan = capsule("Orphan", vec![paragraph("Orphan body")]);
        orphan.message_id = "<orphan@vault.local>".into();
        orphan.parent_id = Some("<does-not-exist@vault.local>".into());

        let capsules = vec![root, child, orphan];
        let site = build_site(&capsules, &SiteOptions::default());
        let child_html = text_of(&site, "pages/child.html");
        // Root link wraps a nested list containing the child, marked current.
        assert!(child_html.contains(
            "<li><a class=\"nav-link\" href=\"root.html\">Root</a><ul class=\"nav-tree\">"
        ));
        assert!(child_html.contains(
            "<a class=\"nav-link current\" aria-current=\"page\" href=\"child.html\">Child</a>"
        ));
        // Orphan is a root; root page lists all three somewhere in the nav.
        let root_html = text_of(&site, "pages/root.html");
        assert!(root_html.contains("href=\"orphan.html\""));
        assert!(root_html.contains("href=\"child.html\""));

        // Mutual parent references must not hang or recurse forever.
        let mut a = capsule("Cycle A", vec![paragraph("a")]);
        a.message_id = "<a@vault.local>".into();
        a.parent_id = Some("<b@vault.local>".into());
        let mut b = capsule("Cycle B", vec![paragraph("b")]);
        b.message_id = "<b@vault.local>".into();
        b.parent_id = Some("<a@vault.local>".into());
        let cyclic = build_site(&[a, b], &SiteOptions::default());
        assert_eq!(page_keys(&cyclic).len(), 2);
        let a_html = text_of(&cyclic, "pages/cycle-a.html");
        assert!(a_html.contains("aria-current=\"page\""));
        assert!(a_html.contains("href=\"cycle-b.html\""));
    }

    #[test]
    fn imported_email_plain_body_is_rendered_and_searchable() {
        let mut imported = capsule("Imported Mail", vec![]);
        imported.blocks = Vec::new();
        imported.native = false;
        imported.plain_body = Some("Hello <team>,\r\n\r\nShip it.".into());
        let site = build_site(&[imported], &SiteOptions::default());
        let page_html = text_of(&site, "pages/imported-mail.html");
        assert!(page_html.contains(
            "<div class=\"plain-body\">Hello &lt;team&gt;,\n\nShip it.</div>"
        ));
        let raw = text_of(&site, "assets/search.js");
        let json_text = raw
            .strip_prefix("window.CAPSULE_SITE_SEARCH = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap();
        let parsed: Value = serde_json::from_str(json_text).unwrap();
        assert_eq!(parsed[0]["text"], "Hello <team>, Ship it.");
    }

    #[test]
    fn attachments_and_blocks_reuse_export_helpers() {
        let mut page = capsule(
            "Rich Page",
            vec![json!({
                "id": "t",
                "type": "todo_list",
                "data": {"title": "Work", "items": [{"id": "1", "text": "Ship", "status": "done", "due": "2026-10-23"}]}
            })],
        );
        page.attachments = vec![crate::mime::Attachment {
            name: "data.csv".into(),
            mime_type: "text/csv".into(),
            cid: "data.csv".into(),
            content: "a,b\n1,2".into(),
            raw_b64: None,
            size_bytes: 7,
        }];
        let site = build_site(&[page], &SiteOptions::default());
        let html = text_of(&site, "pages/rich-page.html");
        assert!(html.contains("<h3 class=\"task-title\">Work</h3>"));
        assert!(html.contains("<span class=\"task-meta\">(due 2026-10-23)</span>"));
        assert!(html.contains("<section class=\"attachments\">"));
        assert!(html.contains("<code>data.csv</code> — text/csv · 7 bytes"));
    }

    #[test]
    fn export_site_writes_files_reports_counts_and_preserves_user_files() {
        let out = std::env::temp_dir().join(format!(
            "capsulecraft-site-export-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&out);
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("keep.txt"), "mine").unwrap();

        let capsules = vec![
            capsule("Home Page", vec![paragraph("Hello [[Second]]")]),
            capsule("Second Page", vec![paragraph("Body")]),
        ];
        let options = SiteOptions::default();
        let summary = export_site(&capsules, &out, &options).expect("export ok");
        assert_eq!(summary.pages, 2);
        assert_eq!(summary.files, 6);

        let expected = build_site(&capsules, &options);
        for (relative, bytes) in &expected {
            let written = fs::read(out.join(relative))
                .unwrap_or_else(|err| panic!("missing written file {relative}: {err}"));
            assert_eq!(&written, bytes, "on-disk bytes differ for {relative}");
        }
        // A pre-existing unrelated file is left untouched.
        assert_eq!(fs::read_to_string(out.join("keep.txt")).unwrap(), "mine");
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn export_site_refuses_a_file_target() {
        let base = std::env::temp_dir().join(format!(
            "capsulecraft-site-export-file-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let target = base.join("not-a-dir.txt");
        fs::write(&target, "file").unwrap();

        let err = export_site(&[], &target, &SiteOptions::default()).expect_err("must fail");
        assert!(err.contains("not a directory"), "unexpected error: {err}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "file");
        let _ = fs::remove_dir_all(&base);
    }
}
