#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! CapsuleCraft native egui prototype.
//!
//! A separate binary, not a rewrite of the React app. It opens the same `.eml`
//! vault folder, edits a small honest subset of the block model and writes the
//! same MIME shape back. Unsupported blocks are preserved in
//! `canvas_state.json`; external HTML emails are read-only.
//!
//! The shell follows ArtCraft's native visual system: undecorated window, a
//! custom title bar, a flush sidebar, a centred document panel and intentional
//! typography. The product remains CapsuleCraft: local folder, one `.eml` per
//! page, no telemetry.

mod ai;
mod audio_player;
mod audio_recorder;
mod blocks;
mod brand;
mod capture;
mod chrome;
mod cli;
mod components;
mod cothinker;
mod crypto;
mod daily;
mod export;
mod graph;
mod history;
mod i18n;
mod icons;
mod importers;
mod js_engine;
mod links;
mod mail;
mod mcp;
mod mime;
mod modals;
mod pdf;
mod planning;
mod page_bundle;
mod preview;
mod project_parser;
mod project_skill;
mod project_verify;
pub mod rich_text;
mod saved_views;
mod search;
mod site_export;
mod snapshot;
mod sync;
mod sync_imap;
mod templates;
mod theme;
mod ui_state;
mod util;
mod git_info;
mod git_sync;
mod vault;
mod viewer;
mod views;
mod watch;
mod widgets;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Frame, Margin, RichText, Sense, Stroke};
use i18n::{t, Key, Locale};
use icons::Icon;
use mime::Capsule;
use serde_json::{json, Value};
use ui_state::UiState;
pub(crate) use util::*;
use vault::{PageTree, Vault};
pub(crate) use views::document_view::{guess_mime, sanitize_cid};
use views::graph_view::GraphState;
use views::mail_view::MailState;
use views::palette::{Command as PaletteCommand, PaletteState};
use views::planning_view::PlanningState;
use views::threads_view::ThreadsState;
use views::{draw_document, EditorAction, LinkContext, View, ViewAction};
pub(crate) use widgets::*;

const CONTENT_MAX_WIDTH: f32 = 752.0;
const SIDEBAR_WIDTH: f32 = 262.0;
pub(crate) const GUTTER: f32 = 26.0;

/// Set once the `--snapshot` capture has been written, so the app can close.
static SNAPSHOT_WRITTEN: AtomicBool = AtomicBool::new(false);

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = cli::parse(&args);
    if launch.print_config {
        println!("{launch:#?}");
        return Ok(());
    }
    if launch.print_mcp_config {
        mcp::print_config(&launch);
        return Ok(());
    }
    if launch.mcp {
        mcp::run_server(launch.vault);
        return Ok(());
    }
    if let Some(obsidian_path) = launch.import_obsidian {
        let vault_dir = launch.vault.unwrap_or_else(vault::get_active_vault_dir);
        match importers::obsidian::import_obsidian_vault(&obsidian_path, &vault_dir) {
            Ok(summary) => {
                println!(
                    "Successfully imported Obsidian vault into {}",
                    vault_dir.display()
                );
                println!("- Pages imported: {}", summary.imported_pages);
                println!("- Folders created: {}", summary.created_folders);
                println!("- Attachments imported: {}", summary.imported_attachments);
                if !summary.errors.is_empty() {
                    eprintln!("Warnings/errors ({}):", summary.errors.len());
                    for err in &summary.errors {
                        eprintln!("  • {err}");
                    }
                }
                return Ok(());
            }
            Err(err) => {
                eprintln!("Error importing Obsidian vault: {err}");
                std::process::exit(1);
            }
        }
    }
    if let Some(out_dir) = launch.export_markdown {
        let vault_dir = launch.vault.unwrap_or_else(vault::get_active_vault_dir);
        let vault = Vault::load(vault_dir.clone());
        match export::export_vault_markdown(&vault.capsules, &out_dir) {
            Ok(summary) => {
                println!(
                    "Exported {} page(s) from {} to {}",
                    summary.exported_pages,
                    vault_dir.display(),
                    out_dir.display()
                );
                let warnings: Vec<&String> = vault
                    .load_errors
                    .iter()
                    .chain(summary.errors.iter())
                    .collect();
                if !warnings.is_empty() {
                    eprintln!("Warnings/errors ({}):", warnings.len());
                    for warning in warnings {
                        eprintln!("  • {warning}");
                    }
                }
                return Ok(());
            }
            Err(err) => {
                eprintln!("Error exporting Markdown: {err}");
                std::process::exit(1);
            }
        }
    }
    if let Some(out_dir) = launch.export_site.clone() {
        let vault_dir = launch
            .vault
            .clone()
            .unwrap_or_else(vault::get_active_vault_dir);
        let vault = Vault::load(vault_dir);
        let title = launch
            .site_title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("CapsuleCraft Wiki")
            .to_string();
        let raw_theme = launch.site_theme.as_deref().unwrap_or("paper");
        let Some(theme) = cli::parse_site_theme(raw_theme) else {
            eprintln!(
                "Error exporting wiki site: unknown theme '{}' (expected paper or slate)",
                raw_theme.trim()
            );
            std::process::exit(1);
        };
        let options = site_export::SiteOptions { title, theme };
        match site_export::export_site(&vault.capsules, &out_dir, &options) {
            Ok(summary) => {
                println!(
                    "Exported wiki site: {} page(s), {} file(s) to {}",
                    summary.pages,
                    summary.files,
                    out_dir.display()
                );
                if !vault.load_errors.is_empty() {
                    eprintln!("Warnings/errors ({}):", vault.load_errors.len());
                    for warning in &vault.load_errors {
                        eprintln!("  • {warning}");
                    }
                }
                return Ok(());
            }
            Err(err) => {
                eprintln!("Error exporting wiki site: {err}");
                std::process::exit(1);
            }
        }
    }
    // Roadmap A4: the flags were parsed since v2.14.0 but never handled —
    // `--verify-project <dir>` and `--ingest-project <dir>` now run headless.
    if let Some(path) = launch.verify_project.clone() {
        std::process::exit(project_verify::run_cli_verify(&path));
    }
    if let Some(path) = launch.ingest_project.clone() {
        let vault_dir = if path.file_name().and_then(|n| n.to_str()) == Some(".capsule") {
            path.clone()
        } else {
            path.join(".capsule")
        };
        let root = vault_dir.parent().unwrap_or(&path).to_path_buf();
        match project_parser::ingest_project(&root, &vault_dir) {
            Ok(summary) => {
                println!(
                    "Project {} indexed: {} modules ({} updated, {} removed) -> {}",
                    summary.project_name,
                    summary.modules_count,
                    summary.capsules_updated,
                    summary.capsules_removed,
                    vault_dir.display()
                );
                return Ok(());
            }
            Err(err) => {
                eprintln!("Error indexing project: {err}");
                std::process::exit(1);
            }
        }
    }
    // Window size from the previous run (ui_state.json); the CLI flag and the
    // snapshot preset win over it.
    let initial_ui_state = UiState::load();
    let window = launch.window_size.unwrap_or(if launch.snapshot.is_some() {
        [1440.0, 900.0]
    } else {
        initial_ui_state.window_size.unwrap_or([1380.0, 880.0])
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(window)
        .with_min_inner_size([980.0, 640.0])
        .with_decorations(false)
        .with_resizable(true)
        .with_title("CapsuleCraft");
    if let Some(icon) = brand::window_icon(
        initial_ui_state.icon_style,
        brand::custom_icon_path().as_deref(),
    ) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let result = eframe::run_native(
        "CapsuleCraft",
        options,
        Box::new(move |cc| {
            theme::load();
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(NativeApp::new(launch)))
        }),
    );
    if let Err(err) = result {
        eprintln!("CapsuleCraft error: {err}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// Android entry (scaffold, v2.9.0): the same `NativeApp` runs as a
/// NativeActivity. The vault lives in the app's internal data dir and syncs
/// outward through the folder-sync engine (see `sync.rs` and
/// docs/android.md) — no storage-permission prompts in this first cut.
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: android_activity::AndroidApp) {
    std::panic::set_hook(Box::new(|info| {
        log::error!("CapsuleCraft panic: {info}");
    }));
    if let Some(data) = app.internal_data_path() {
        vault::set_android_data_dir(std::path::PathBuf::from(data));
    }
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let launch = cli::parse(&[]);
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    let result = eframe::run_native(
        "CapsuleCraft",
        options,
        Box::new(move |cc| {
            theme::load();
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(NativeApp::new(launch)))
        }),
    );
    if let Err(err) = result {
        log::error!("CapsuleCraft error: {err}");
    }
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

/// Everything an undo step restores for one page.
#[derive(Clone)]
struct PageSnapshot {
    subject: String,
    tags: Vec<String>,
    status: String,
    blocks: Vec<Value>,
    /// A7: attachments and the full-page canvas are page state too — a
    /// deleted attachment or a canvas stroke must be undoable.
    attachments: Vec<mime::Attachment>,
    page_canvas: Option<Value>,
}

impl PageSnapshot {
    fn of(capsule: &Capsule) -> Self {
        Self {
            subject: capsule.subject.clone(),
            tags: capsule.tags.clone(),
            status: capsule.status.clone(),
            blocks: capsule.blocks.clone(),
            attachments: capsule.attachments.clone(),
            page_canvas: capsule.page_canvas.clone(),
        }
    }

    fn restore(&self, capsule: &mut Capsule) {
        capsule.subject = self.subject.clone();
        capsule.tags = self.tags.clone();
        capsule.status = self.status.clone();
        capsule.blocks = self.blocks.clone();
        capsule.attachments = self.attachments.clone();
        capsule.page_canvas = self.page_canvas.clone();
    }
}

/// Stock page templates for the palette ("Новая заметка о встрече" и др.).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageTemplate {
    Meeting,
    Todo,
    Journal,
    HobonichiDay,
    HobonichiWeek,
    HobonichiMonth,
    HobonichiYear,
    Evening,
    FutureLetter,
    Person,
}


fn tpl_heading(id: &str, level: u8, text: String) -> serde_json::Value {
    json!({"id": id, "type": "heading", "data": {"level": level, "text": text}})
}
fn tpl_para(id: &str, text: String) -> serde_json::Value {
    json!({"id": id, "type": "paragraph", "data": {"text": text}})
}
fn hobonichi_day(locale: Locale, date: &str) -> (String, Vec<serde_json::Value>) {
    (
        date.to_string(),
        vec![
            tpl_heading("tpl_h1", 1, date.to_string()),
            tpl_heading("tpl_mood", 2, t(locale, Key::TemplateMood).to_string()),
            tpl_para("tpl_mood_p", "○ ○ ○ ○ ○".to_string()),
            tpl_heading("tpl_line", 2, t(locale, Key::TemplateOneLine).to_string()),
            tpl_para("tpl_line_p", String::new()),
            json!({"id": "tpl_todo", "type": "todo_list", "data": {"title": t(locale, Key::TemplateTodoTitle), "items": []}}),
            tpl_heading("tpl_grat", 2, t(locale, Key::TemplateGratitude).to_string()),
            tpl_para("tpl_grat_p", String::new()),
        ],
    )
}
fn hobonichi_week(locale: Locale) -> (String, Vec<serde_json::Value>) {
    use chrono::Datelike;
    let today = chrono::Local::now().date_naive();
    let monday = today - chrono::Duration::days(today.weekday().num_days_from_monday() as i64);
    let mut blocks = vec![tpl_heading("tpl_h1", 1, format!("{} {}", t(locale, Key::TemplateHobonichiWeek), monday.format("%Y-%m-%d")))];
    for i in 0..7 {
        let day = monday + chrono::Duration::days(i);
        blocks.push(tpl_heading(&format!("tpl_d{i}"), 2, day.format("%a %Y-%m-%d").to_string()));
        blocks.push(tpl_para(&format!("tpl_dp{i}"), String::new()));
    }
    blocks.push(tpl_heading("tpl_review", 2, t(locale, Key::TemplateWeekReview).to_string()));
    blocks.push(tpl_para("tpl_review_p", String::new()));
    (format!("{} {}", t(locale, Key::TemplateHobonichiWeek), monday.format("%Y-%m-%d")), blocks)
}
fn hobonichi_month(locale: Locale) -> (String, Vec<serde_json::Value>) {
    use chrono::Datelike;
    let today = chrono::Local::now().date_naive();
    let days = if today.month() == 12 { 31 } else { (chrono::NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1).unwrap() - chrono::NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap()).num_days() };
    let header: String = (1..=days).map(|d| format!("{d:>3}")).collect();
    let row = |name: &str| format!("{name:<12}{}", "  ·".repeat(days as usize));
    let grid = format!("{:<12}{}\n{}\n{}\n{}", t(locale, Key::TemplateHabits), header, row(""), row(""), row(""));
    (
        today.format("%Y-%m").to_string(),
        vec![
            tpl_heading("tpl_h1", 1, format!("{} {}", t(locale, Key::TemplateHobonichiMonth), today.format("%Y-%m"))),
            tpl_para("tpl_grid", grid),
        ],
    )
}
fn hobonichi_year(locale: Locale) -> (String, Vec<serde_json::Value>) {
    use chrono::Datelike;
    let year = chrono::Local::now().year();
    let mut blocks = vec![tpl_heading("tpl_h1", 1, format!("{} {year}", t(locale, Key::TemplateYearGrid)))];
    for m in 1..=12 {
        blocks.push(tpl_heading(&format!("tpl_m{m}"), 2, format!("{year}-{m:02}")));
        blocks.push(tpl_para(&format!("tpl_mp{m}"), String::new()));
    }
    (format!("{} {year}", t(locale, Key::TemplateYearGrid)), blocks)
}

// ---- #81: create task from email ------------------------------------------

/// Stable provenance id written into the created task's `source` field.
///
/// The email's `Message-ID` is the natural identity and survives renames;
/// empty ids (hand-built capsules, malformed headers) fall back to the vault
/// relative file stem (`.eml` / `.eml.asc` stripped) and finally the capsule
/// timestamp, so `source` is always a non-empty deterministic string.
fn mail_task_source(capsule: &Capsule) -> String {
    let message_id = capsule.message_id.trim();
    if !message_id.is_empty() {
        return message_id.to_string();
    }
    let file = capsule.file_name.trim();
    for suffix in [".eml.asc", ".EML.ASC", ".eml", ".EML"] {
        if let Some(stem) = file.strip_suffix(suffix) {
            let stem = stem.trim();
            if !stem.is_empty() {
                return stem.to_string();
            }
            break;
        }
    }
    if !file.is_empty() {
        return file.to_string();
    }
    format!("page-{}", capsule.timestamp)
}

/// Readable body text for native and imported emails. Native pages walk their
/// blocks (paragraphs, headings, callouts, code, todo text); imported emails
/// prefer `text/plain`, then render `text/html` through the same reader the
/// Mail view uses. Never panics on missing/binary parts.
fn mail_body_text(capsule: &Capsule) -> String {
    if !capsule.native {
        if let Some(plain) = capsule.plain_body.as_deref() {
            let text = plain.replace("\r\n", "\n").replace('\r', "\n");
            if !text.trim().is_empty() {
                return text;
            }
        }
        if let Some(html) = capsule.html_body.as_deref() {
            return crate::mail::html_to_text(html);
        }
        return String::new();
    }
    let mut lines: Vec<String> = Vec::new();
    for block in &capsule.blocks {
        let data = block.get("data");
        match crate::mime::block_type(block) {
            "todo_list" => {
                if let Some(items) = data
                    .and_then(|d| d.get("items"))
                    .and_then(Value::as_array)
                {
                    for item in items {
                        if let Some(text) = item
                            .get("text")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                        {
                            lines.push(text.to_string());
                        }
                    }
                }
            }
            "callout" => {
                if let Some(text) = data
                    .and_then(|d| d.get("content").or_else(|| d.get("text")))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    lines.push(text.to_string());
                }
            }
            "code_repl" => {
                if let Some(text) = data
                    .and_then(|d| d.get("code"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    lines.push(text.to_string());
                }
            }
            _ => {
                let text = crate::mime::block_data_text(block);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_string());
                }
            }
        }
    }
    lines.join("\n")
}

/// Wiki-link labels cannot contain brackets or line breaks (`links::spans`
/// ignores malformed `[[...]]`). Replace brackets with readable parentheses
/// and collapse whitespace; ordinary subjects pass through unchanged (and
/// `links::resolve` matches them case/space-insensitively). A bracket-bearing
/// subject is sanitized for the link text and therefore may not resolve by
/// title — the readable form stays in the paragraph instead.
fn sanitize_link_label(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '[' => out.push('('),
            ']' => out.push(')'),
            '\n' | '\r' | '\t' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pure builder for the task page created from an email capsule: page subject,
/// blocks (todo_list + linking paragraph + optional short body quote) and the
/// `source` id. `today` is `YYYY-MM-DD` local date; `nanos` seeds the task id.
fn build_task_from_mail_blocks(
    capsule: &Capsule,
    locale: Locale,
    today: &str,
    nanos: u128,
) -> (String, Vec<Value>, String) {
    let raw_subject = capsule
        .subject
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let email_subject = if raw_subject.is_empty() {
        t(locale, Key::Untitled)
    } else {
        raw_subject.as_str()
    };
    let body = mail_body_text(capsule);
    let item_text = if !raw_subject.is_empty() {
        raw_subject.clone()
    } else if let Some(line) = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
    {
        line.to_string()
    } else {
        t(locale, Key::TaskFromEmailFallbackItem).to_string()
    };
    let source = mail_task_source(capsule);
    let item = planning::TodoItem {
        id: format!("task_{nanos}"),
        text: item_text,
        done: false,
        status: Some("todo".to_string()),
        start: None,
        end: None,
        blocked_by: Vec::new(),
        due: Some(today.to_string()),
        priority: Some("normal".to_string()),
        remind_days_before: None,
        repeat: None,
        snooze_until: None,
        parent: None,
        source: Some(source.clone()),
    };
    let todo_block = json!({
        "id": crate::mime::new_block_id("todo_list"),
        "type": "todo_list",
        "data": { "title": "", "items": [item.to_json()] }
    });
    let link_label = sanitize_link_label(email_subject);
    let mut blocks = vec![
        todo_block,
        json!({
            "id": crate::mime::new_block_id("paragraph"),
            "type": "paragraph",
            "data": { "text": format!("From: [[{link_label}]]") }
        }),
    ];
    let quote = body.trim();
    if !quote.is_empty() {
        blocks.push(json!({
            "id": crate::mime::new_block_id("paragraph"),
            "type": "paragraph",
            "data": { "text": truncate_chars(quote, 400) }
        }));
    }
    let subject = t(locale, Key::TaskFromEmailSubject).replace("{subject}", email_subject);
    (subject, blocks, source)
}

struct NativeApp {
    vault: Vault,
    selected: Option<usize>,
    /// C6 multi-selection of sidebar tree rows (Message-IDs).
    multi_selected: views::sidebar::MultiSelect,
    collapsed: HashSet<String>,
    search: String,
    dirty: bool,
    last_edit: Instant,
    status: String,
    status_error: bool,
    locale: Locale,
    view: View,
    planning: PlanningState,
    project: views::project::ProjectState,
    graph: GraphState,
    mail: MailState,
    threads: ThreadsState,
    palette: PaletteState,
    history: history::HistoryStore,
    /// Recently focused pages (message ids), newest last — Alt+Left walks it.
    nav_stack: Vec<String>,
    /// Pages navigated away from via Alt+Left, newest last — Alt+Right walks
    /// it back. Cleared whenever a fresh navigation replaces the top.
    nav_forward: Vec<String>,
    nav_last: Option<String>,
    /// Per-page scroll offsets (Message-ID → px) remembered for the session.
    scroll_memory: std::collections::HashMap<String, f32>,
    /// Message-ID whose saved scroll offset should be restored on the next
    /// document draw (set exactly once per page switch).
    scroll_restore_for: Option<String>,
    window_title: String,
    /// Snapshot of the page as it was before the latest edit.
    snapshot: Option<(String, PageSnapshot)>,
    toast: Option<(String, Instant)>,
    confirm_delete: bool,
    /// Block index pending confirmation (None = no block delete in flight).
    confirm_block: Option<usize>,
    /// #80: palette "Paste as blocks" asked the OS for a clipboard paste; the
    /// next `Event::Paste` is forced through the block parser (plain text
    /// becomes one paragraph) instead of falling back to raw text paste.
    paste_as_blocks_pending: bool,
    /// B3: cached saved planning views keyed by `revision` (no per-frame scan).
    saved_views: Vec<saved_views::SavedView>,
    saved_views_rev: Option<u64>,
    /// B3: open "save planning view" name prompt (Some = modal open, text is
    /// the current input so an empty/whitespace name can be rejected).
    save_view_prompt: Option<String>,
    show_appearance: bool,
    show_onboarding: bool,
    onboarding_step: usize,
    show_mcp_modal: bool,
    mcp_tab: usize,
    show_imap_modal: bool,
    imap_config: sync_imap::ImapConfig,
    imap_status: sync_imap::SyncStatus,
    /// Result of the background sync thread, if one is running.
    imap_job: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    imap_last_sync: Option<Instant>,
    /// #84: git sync modal visibility + input state.
    show_git_modal: bool,
    git_modal: modals::GitSyncModalState,
    /// #84: cached offline git status for the sidebar/palette/modal.
    git_status: git_sync::SyncStatus,
    git_status_at: Option<Instant>,
    git_status_dir: Option<PathBuf>,
    show_cothink_modal: bool,
    show_faq_modal: bool,
    show_verify_modal: bool,
    /// Static wiki export modal (`--export-site` / palette "Export wiki site").
    show_site_export: bool,
    site_export_title: String,
    site_export_theme: site_export::SiteTheme,
    site_export_dir: String,
    site_export_error: Option<String>,
    verify_report: Option<Result<project_verify::VerificationReport, String>>,
    cothink_mode: cothinker::CoThinkMode,
    cothink_focus: String,
    encrypt: modals::EncryptState,
    /// Encrypted `.eml.asc` pages found on disk; refreshed on load, reload,
    /// vault switch, lock and unlock so the sidebar can show and decrypt them.
    locked_pages: Vec<vault::LockedPage>,
    /// `.eml.asc` picked for decryption, waiting for the passphrase modal.
    pending_decrypt_path: Option<PathBuf>,
    dragged_page: Option<usize>,
    /// `--snapshot`: render a few frames, write a PNG, then close.
    snapshot_job: Option<SnapshotJob>,
    /// `CAPSULECRAFT_FRAME_LOG=1`: frame-time logging (profiling aid).
    frame_log: bool,
    frame_ms: Vec<f32>,
    frame_log_since: Instant,
    /// Cached `[[link]]` resolution targets: (normalised subject, normalised
    /// Message-ID, index). Rebuilt when the vault or the selection changes, not
    /// every frame.
    link_index: Vec<(String, String, usize)>,
    /// Pages that link to the selected page.
    backlinks: Vec<(usize, String)>,
    /// Pages closest to this one by tf-idf cosine similarity.
    related: Vec<(usize, f32)>,
    /// Full-text index over the vault, rebuilt with the link index.
    search_index: search::Bm25Index,
    /// Lowercased-free page text per capsule, used for search snippets.
    page_texts: Vec<String>,
    /// Fixed document scroll offset (screenshots only).
    document_scroll: Option<f32>,
    /// Watches the vault folder so external edits show up without a restart.
    watcher: Option<watch::VaultWatch>,
    /// A watched change arrived while we had unsaved edits; reload when safe.
    external_pending: bool,
    /// When the app itself last wrote to the vault, to ignore its own events.
    last_write: Instant,
    /// Persistent UI state (zoom, sidebar geometry, canvas layout).
    ui_state: UiState,
    /// Zen focus mode (immersive document writing).
    zen_mode: bool,
    /// Downloadable integrations: catalog state + install markers.
    components: components::Manager,
    /// Integrations modal visibility.
    show_integrations: bool,
    /// Keyboard-shortcuts cheat sheet (Shift+/ or the palette command).
    show_shortcuts_modal: bool,
    inbox_open: bool,
    inbox_text: String,
    saved_search_cursor: usize,
    /// Open attachment viewer (image/PDF overlay).
    viewer: Option<viewer::ViewerState>,
    /// Cached pdfium library path (`None` = not probed yet, `Some(None)` =
    /// probe ran and the component is not installed). Probed once instead of
    /// walking the components directory on every frame of every page.
    pdfium_path: Option<Option<PathBuf>>,
    /// Inline page previews (images + PDF first pages), cached per session.
    previews: preview::PreviewCache,
    /// Running local OCR engine actor (process lives in a worker thread).
    ocr: Option<ai::ocr::OcrActor>,
    /// Model directory the running actor was spawned with; a custom-model
    /// change restarts the engine instead of silently ignoring the new path.
    ocr_model_dir: Option<PathBuf>,
    /// The single in-flight OCR job; progress is streamed as events and
    /// surfaced in the bottom-right status card.
    ocr_job: Option<OcrJob>,
    /// Last recognized text — a persistent result card ("куда оно добавилось?")
    /// that stays until dismissed, unlike the toast.
    ocr_result: Option<OcrResult>,
    /// (block id, since) of the paragraph OCR just appended: the page scrolls
    /// to it and strokes it until it expires.
    ocr_highlight: Option<(String, Instant)>,
    /// Speech-to-text jobs keyed by attachment cid.
    stt: ai::stt::SttJobs,
    /// TTS result receiver for the single in-flight speak job.
    tts_rx: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,
    /// Monotonic vault revision: bumped on every vault mutation (load, save,
    /// create, delete, reparent, reload, content edit, index refresh). All
    /// derived memos below are keyed on it and nothing rebuilds without it.
    revision: u64,
    /// Revision the memo block was last rebuilt for.
    memo_rev: Option<u64>,
    /// Memoized page hierarchy (`PageTree::build` runs once per revision).
    tree_cache: Option<Rc<PageTree>>,
    /// Memoized Message-ID → capsule index map.
    id_index_cache: Option<Rc<HashMap<String, usize>>>,
    /// Memoized (vault word count, thread count) for the sidebar footer.
    stats_cache: Option<(u64, (usize, usize))>,
    /// Memoized OS window title for (revision, selected).
    title_cache: Option<(u64, Option<usize>, String)>,
    /// Counters for the memo tests (how often derived data was recomputed).
    tree_builds: u64,
    stats_computes: u64,
    /// Cached `(page id, mtime)` for the "edited N minutes ago" meta label;
    /// the file is only stat'ed when the page changes or after a save/reload.
    edited_cache: Option<EditedHintCache>,
    edited_meta_reads: u64,
    /// Whether a relative-time field was actually drawn this frame; only then
    /// does the app wake once a second to refresh it.
    relative_time_shown: bool,
    /// Full link/backlink/related rebuild deferred after an autosave.
    links_dirty: bool,
    links_due: Option<Instant>,
    /// Number of full `refresh_links` rebuilds (memo tests assert debounce).
    link_refreshes: u64,
    /// Whether the watcher wake callback was attached to this ctx.
    watcher_wake_attached: bool,
    /// At least one STT job is still running (scanned in `poll_ai_jobs`).
    stt_running: bool,
}

struct SnapshotJob {
    path: PathBuf,
    frames_left: u32,
    requested: bool,
}

/// Memo entry for the document meta line's humanized mtime caption.
struct EditedHintCache {
    page_id: String,
    mtime: Option<std::time::SystemTime>,
}

/// One in-flight OCR recognition with everything the status card needs.
struct OcrJob {
    /// Page the recognized text must land on.
    target: String,
    /// Attachment file name, shown in the status card.
    file: String,
    started: Instant,
    /// Flips to true when the engine answered `/v1/models`.
    engine_ready: bool,
    rx: std::sync::mpsc::Receiver<ai::ocr::OcrEvent>,
}

/// The result card shown after a recognition finishes; stays until dismissed.
struct OcrResult {
    file: String,
    text: String,
    /// Localized note about where the text went (page block / clipboard).
    destination: String,
    #[allow(dead_code)]
    at: Instant,
    copied: bool,
}

/// Localized stopwatch for the OCR status card: "42 с" / "2 мин 05 с".
/// Synthetic vault for `--stress-graph N`: folder clusters of 500 chained
/// pages each, cross-folder references and a tag per cluster. Nothing is
/// written to disk — the in-memory capsules replace the vault for the run,
/// which is how the graph is exercised (and screenshotted) at any scale.
fn stress_capsules(count: usize) -> Vec<Capsule> {
    const PER_FOLDER: usize = 500;
    (0..count)
        .map(|index| {
            let folder = format!("g{}", index / PER_FOLDER);
            let mut capsule = Capsule::blank(
                format!("stress-{index}@capsulecraft.stress"),
                format!("{folder}/page_{index}.eml"),
                format!("Stress page {index} — cluster {}", index / PER_FOLDER),
            );
            if index % PER_FOLDER > 0 {
                capsule.parent_id = Some(format!("stress-{}@capsulecraft.stress", index - 1));
            }
            if index >= PER_FOLDER {
                capsule
                    .references
                    .push(format!("stress-{}@capsulecraft.stress", index - PER_FOLDER));
            }
            capsule.tags = vec![format!("#g{}", index / PER_FOLDER)];
            capsule
        })
        .collect()
}

/// Synthetic single page for `--stress-blocks N` (profiling aid): N blocks —
/// a heading, N-3 paragraphs, one 5000-row inline data grid and one math block
/// — built in memory, nothing is written to disk.
fn stress_blocks_capsules(count: usize, locale: Locale) -> Vec<Capsule> {
    let count = count.max(4);
    let mut capsule = Capsule::blank(
        "stress-blocks@capsulecraft.stress".to_string(),
        "stress/blocks.eml".to_string(),
        format!("Stress blocks — {count} blocks"),
    );
    let mut blocks: Vec<Value> = Vec::with_capacity(count);
    let mut heading = blocks::BlockKind::Heading.block(locale);
    heading["data"]["level"] = json!(1);
    heading["data"]["text"] = json!(format!("Stress page — {count} blocks"));
    blocks.push(heading);
    let prose = count - 3;
    for i in 0..prose {
        let mut p = blocks::BlockKind::Text.block(locale);
        p["data"]["text"] = json!(format!(
            "Paragraph {i}: local-first notes live in plain .eml files; this paragraph exists so the document view has {prose} blocks to lay out, wrap, measure and paint every frame. Word {} of the stress sample.",
            i * 7 + 3
        ));
        blocks.push(p);
    }
    let mut grid = blocks::BlockKind::Grid.block(locale);
    let mut rows: Vec<Value> = Vec::with_capacity(5001);
    rows.push(json!(["Item", "Qty", "Price", "Note", "A", "B", "C", "D"]));
    for r in 0..5000usize {
        rows.push(json!([
            format!("row-{r}"),
            r,
            (r % 977) as f64 * 0.25,
            format!("note {r}"),
            r % 7,
            r % 11,
            r % 13,
            r % 17
        ]));
    }
    grid["data"]["rows"] = Value::Array(rows);
    blocks.push(grid);
    let mut math = blocks::BlockKind::Math.block(locale);
    math["data"]["content"] = json!(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}");
    blocks.push(math);
    capsule.blocks = blocks;
    vec![capsule]
}

fn fmt_elapsed(elapsed: Duration, locale: Locale) -> String {
    let total = elapsed.as_secs();
    match locale {
        Locale::Ru => {
            if total < 60 {
                format!("{total} с")
            } else {
                format!("{} мин {:02} с", total / 60, total % 60)
            }
        }
        Locale::En => {
            if total < 60 {
                format!("{total} s")
            } else {
                format!("{} m {:02} s", total / 60, total % 60)
            }
        }
    }
}

impl NativeApp {
    fn new(launch: cli::Launch) -> Self {
        let dir = launch
            .vault
            .clone()
            .unwrap_or_else(vault::get_active_vault_dir);
        vault::set_active_vault_dir(&dir);
        let imap_config = sync_imap::ImapConfig::load_from_vault(&dir);
        let locale = launch.locale.unwrap_or_else(Locale::detect);
        let vault = Vault::load(dir);
        // --stress-graph / --stress-vault / --stress-blocks: swap the loaded
        // vault for synthetic pages (nothing is written to disk).
        let vault = match launch.stress_graph.or(launch.stress_vault) {
            Some(count) => Vault {
                dir: vault.dir,
                capsules: stress_capsules(count),
                load_errors: Vec::new(),
            },
            None => match launch.stress_blocks {
                Some(count) => Vault {
                    dir: vault.dir,
                    capsules: stress_blocks_capsules(count, locale),
                    load_errors: Vec::new(),
                },
                None => vault,
            },
        };
        // Session restore: unless the CLI pins a page/view explicitly, reopen
        // what the user had on the previous run (by Message-ID, so vault
        // reorders don't break the pointer; a deleted page falls back to the
        // vault root).
        let locked_pages = vault::scan_locked_pages(&vault.dir);
        let ui_state = UiState::load();
        let selected = launch
            .page
            .filter(|index| *index < vault.capsules.len())
            .or_else(|| {
                ui_state
                    .last_page_id
                    .as_deref()
                    .and_then(|id| vault.capsules.iter().position(|c| c.message_id == id))
            })
            .or_else(|| vault.selected_root());
        let snapshot_job = launch.snapshot.clone().map(|path| SnapshotJob {
            path,
            frames_left: launch.frames.max(1),
            requested: false,
        });
        let mut app = Self {
            frame_log: std::env::var("CAPSULECRAFT_FRAME_LOG").is_ok_and(|v| v == "1"),
            frame_ms: Vec::new(),
            frame_log_since: Instant::now(),
            vault,
            selected,
            multi_selected: views::sidebar::MultiSelect::default(),
            collapsed: HashSet::new(),
            search: launch.search.clone().unwrap_or_default(),
            dirty: false,
            last_edit: Instant::now(),
            status: t(locale, Key::Saved).to_string(),
            status_error: false,
            locale,
            view: if launch.stress_graph.is_some() {
                View::Graph
            } else {
                launch
                    .view
                    .filter(|value| !matches!(value, View::Faq))
                    .or_else(|| {
                        ui_state
                            .last_view
                            .as_deref()
                            .and_then(views::View::from_storage_key)
                    })
                    .unwrap_or(View::Page)
            },
            planning: PlanningState::from_persisted_ui(),
            project: views::project::ProjectState::default(),
            graph: GraphState::new(),
            mail: MailState::default(),
            threads: ThreadsState::default(),
            palette: PaletteState::default(),
            history: history::HistoryStore::default(),
            nav_stack: Vec::new(),
            nav_forward: Vec::new(),
            nav_last: None,
            scroll_memory: std::collections::HashMap::new(),
            scroll_restore_for: None,
            window_title: String::new(),
            snapshot: None,
            toast: None,
            confirm_delete: false,
            confirm_block: None,
            paste_as_blocks_pending: false,
            saved_views: Vec::new(),
            saved_views_rev: None,
            save_view_prompt: None,
            show_appearance: false,
            show_onboarding: false,
            onboarding_step: 0,
            show_mcp_modal: false,
            mcp_tab: 0,
            show_imap_modal: false,
            imap_config,
            imap_status: sync_imap::SyncStatus::Idle,
            imap_job: None,
            imap_last_sync: None,
            show_git_modal: false,
            git_modal: modals::GitSyncModalState::default(),
            git_status: git_sync::SyncStatus::default(),
            git_status_at: None,
            git_status_dir: None,
            show_cothink_modal: false,
            show_faq_modal: false,
            show_verify_modal: false,
            show_site_export: false,
            site_export_title: String::new(),
            site_export_theme: site_export::SiteTheme::Paper,
            site_export_dir: String::new(),
            site_export_error: None,
            verify_report: None,
            cothink_mode: cothinker::CoThinkMode::Critique,
            cothink_focus: String::new(),
            encrypt: modals::EncryptState::default(),
            locked_pages,
            pending_decrypt_path: None,
            dragged_page: None,
            snapshot_job,
            link_index: Vec::new(),
            backlinks: Vec::new(),
            related: Vec::new(),
            search_index: search::Bm25Index::default(),
            page_texts: Vec::new(),
            document_scroll: launch.scroll,
            watcher: None,
            external_pending: false,
            last_write: Instant::now(),
            ui_state,
            zen_mode: false,
            components: components::Manager::load(),
            show_integrations: false,
            show_shortcuts_modal: false,
            inbox_open: false,
            inbox_text: String::new(),
            saved_search_cursor: 0,
            viewer: None,
            previews: preview::PreviewCache::default(),
            pdfium_path: None,
            ocr: None,
            ocr_model_dir: None,
            ocr_job: None,
            ocr_result: None,
            ocr_highlight: None,
            stt: ai::stt::SttJobs::default(),
            tts_rx: None,
            revision: 0,
            memo_rev: None,
            tree_cache: None,
            id_index_cache: None,
            stats_cache: None,
            title_cache: None,
            tree_builds: 0,
            stats_computes: 0,
            edited_cache: None,
            edited_meta_reads: 0,
            relative_time_shown: false,
            links_dirty: false,
            links_due: None,
            link_refreshes: 0,
            watcher_wake_attached: false,
            stt_running: false,
        }
        .with_links();
        app.show_faq_modal = matches!(launch.view, Some(View::Faq));
        app.show_integrations = launch.modal.as_deref() == Some("integrations");
        if launch.onboarding {
            app.show_onboarding = true;
        }
        // `--zoom`: initial graph zoom — how docs screenshots reach the
        // cluster-overview LOD band without scripting wheel events.
        if let Some(zoom) = launch.zoom {
            app.graph.zoom = zoom.clamp(0.02, 3.0);
        }
        // First-run auto-open: never inside tests (the overlay would eat
        // synthetic clicks) and never in --snapshot captures.
        #[cfg(not(test))]
        if !launch.onboarding && app.snapshot_job.is_none() {
            if let Some(dir) = i18n::settings_dir() {
                app.show_onboarding = !modals::onboarding::is_done(&dir);
            }
        }
        #[cfg(target_os = "android")]
        {
            app.ui_state.sidebar_collapsed = true;
        }
        app.watcher = watch::VaultWatch::start(&app.vault.dir);
        app
    }

    fn with_links(mut self) -> Self {
        self.refresh_links();
        self
    }

    // -----------------------------------------------------------------------
    // Integrations: viewer, OCR, STT, TTS
    // -----------------------------------------------------------------------

    fn open_viewer(&mut self, name: &str, mime: &str, bytes: Vec<u8>) {
        if mime == "application/pdf" {
            match self
                .components
                .lib_path(components::ComponentId::PdfEngine, "pdfium")
            {
                Some(path) => {
                    self.viewer = Some(viewer::ViewerState::new_pdf(name, bytes, &path));
                }
                // Not just a toast: open the catalog where the fix lives.
                None => {
                    self.toast(t(self.locale, Key::PdfEngineMissing));
                    self.show_integrations = true;
                }
            }
        } else {
            self.viewer = Some(viewer::ViewerState::new_image(name, &bytes));
        }
    }

    /// Open the viewer at `page` (issue #77 — the PDF embed block's click
    /// asks for the same page the card was showing).
    fn open_viewer_at(&mut self, name: &str, mime: &str, bytes: Vec<u8>, page: usize) {
        self.open_viewer(name, mime, bytes);
        if let Some(state) = self.viewer.as_mut() {
            state.page = page.min(state.page_count().saturating_sub(1));
        }
    }

    fn start_ocr(&mut self, file: &str, image: Vec<u8>, ctx: &egui::Context) {
        if let Some(job) = &self.ocr_job {
            // One engine, one request: a second click must read as "already
            // working", not as a broken button that silently resets.
            self.toast(format!(
                "{} ({})",
                t(self.locale, Key::OcrAlreadyRunning),
                job.file
            ));
            return;
        }
        let Some((engine_bin, model_dir)) =
            ai::ocr::resolve_paths(&self.components, self.ui_state.custom_models.ocr.as_deref())
        else {
            // Point the user straight at the download, not just at a notice.
            self.toast(t(self.locale, Key::NeedComponentsToast));
            self.show_integrations = true;
            return;
        };
        let Some(target) = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone())
        else {
            return;
        };
        let mime = ai::ocr::sniff_image_mime(&image).to_string();
        // A different model folder means a different engine process: drop the
        // old actor (it kills its child on Drop) and spawn with the new path.
        if self.ocr_model_dir.as_deref() != Some(model_dir.as_path()) {
            self.ocr = None;
            self.ocr_model_dir = Some(model_dir.clone());
        }
        let actor = self.ocr.get_or_insert_with(|| {
            ai::ocr::OcrActor::start(engine_bin, model_dir, ai::ocr::DEFAULT_PORT)
        });
        let Some(rx) = actor.recognize(image, mime, t(self.locale, Key::OcrPrompt).to_string())
        else {
            return;
        };
        self.ocr_job = Some(OcrJob {
            target,
            file: file.to_string(),
            started: Instant::now(),
            engine_ready: false,
            rx,
        });
        self.toast(t(self.locale, Key::OcrRunning));
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    fn transcribe_audio(&mut self, cid: &str) {
        if self.stt.is_running(cid) {
            return;
        }
        let Some(model_dir) =
            ai::stt::best_model_dir(&self.components, self.ui_state.custom_models.stt.as_deref())
        else {
            self.toast(t(self.locale, Key::NeedComponentsToast));
            self.show_integrations = true;
            return;
        };
        let Some(bytes) = self.audio_attachment_bytes(cid) else {
            return;
        };
        if self
            .stt
            .start(
                model_dir,
                cid,
                bytes,
                ai::whisper::Language::from_locale(self.locale),
            )
            .is_ok()
        {
            self.toast(t(self.locale, Key::Transcribing));
        }
    }

    /// Auto-transcribe after a voice-note take: same local whisper, but a
    /// missing model is a plain honest toast (audio stays audio), not the
    /// Integrations modal hijacking the capture flow.
    fn transcribe_audio_auto(&mut self, cid: &str) {
        if ai::stt::best_model_dir(&self.components, self.ui_state.custom_models.stt.as_deref())
            .is_none()
        {
            self.toast(t(self.locale, Key::VoiceNoStt));
            return;
        }
        self.transcribe_audio(cid);
    }

    /// Palette / Ctrl+Shift+O: pick an image or screenshot and OCR it into
    /// the open page. Without the local OCR component, start_ocr opens the
    /// catalog instead of pretending.
    fn ocr_image_file(&mut self, ctx: &egui::Context) {
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::CmdOcrImage))
            .add_filter("image", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
            .pick_file()
        else {
            return;
        };
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_string();
        match std::fs::read(&path) {
            Ok(bytes) => self.start_ocr(&name, bytes, ctx),
            Err(err) => {
                self.status = err.to_string();
                self.status_error = true;
            }
        }
    }

    /// Palette / Ctrl+Shift+V: voice note into today's page. The block
    /// lands first (so the take has a home), recording starts immediately,
    /// stopping in the block attaches the WAV to the .eml and auto-runs
    /// local whisper when a model is installed.
    fn voice_note_today(&mut self) {
        self.open_today();
        let Some(index) = self.selected else { return };
        let id = format!("audio_{}", chrono::Local::now().timestamp_millis());
        let author = t(self.locale, Key::NativeBadge).to_lowercase();
        if let Some(capsule) = self.vault.capsules.get_mut(index) {
            capsule.blocks.push(capture::voice_block(&id, &author));
        }
        self.dirty = true;
        self.save_selected();
        self.refresh_links();
        audio_player::stop();
        match audio_recorder::record() {
            Ok(()) => self.toast(t(self.locale, Key::VoiceRecording)),
            Err(_) => self.toast(t(self.locale, Key::VoiceMicFailed)),
        }
    }

    fn audio_attachment_bytes(&self, cid: &str) -> Option<Vec<u8>> {
        use base64::Engine as _;
        self.selected
            .and_then(|index| self.vault.capsules.get(index))
            .and_then(|capsule| {
                capsule
                    .attachments
                    .iter()
                    .find(|attachment| attachment.cid == cid)
            })
            .and_then(|attachment| attachment.raw_b64.as_deref())
            .and_then(|raw| base64::engine::general_purpose::STANDARD.decode(raw).ok())
            .filter(|bytes| !bytes.is_empty())
    }

    fn speak_selected_page(&mut self) {
        if self.tts_rx.is_some() {
            return;
        }
        // Requirements first (runtime library + at least one voice, catalog or
        // user-supplied): "нет компонентов" must be answered with the download
        // modal, not with the later "empty page" toast.
        let Some(lib) = self
            .components
            .lib_path(components::ComponentId::TtsRuntime, "sherpa-onnx-c-api")
        else {
            self.toast(t(self.locale, Key::NeedComponentsToast));
            self.show_integrations = true;
            return;
        };
        let custom_voice = ai::custom::resolve(
            ui_state::CustomModelKind::Tts,
            self.ui_state.custom_models.tts.as_deref(),
        );
        let catalog_voice = [
            components::ComponentId::TtsVoiceIrina,
            components::ComponentId::TtsVoiceDmitri,
            components::ComponentId::TtsVoiceAmy,
        ]
        .into_iter()
        .any(|id| self.components.ready(id));
        if custom_voice.is_none() && !catalog_voice {
            self.toast(t(self.locale, Key::NeedComponentsToast));
            self.show_integrations = true;
            return;
        }
        let Some(index) = self.selected else { return };
        let text = links::page_text(&self.vault.capsules[index]);
        if text.trim().is_empty() {
            self.toast(t(self.locale, Key::TtsEmptyToast));
            return;
        }
        // v2.1.0: the voice follows the language of the page — a Cyrillic page
        // gets a Russian voice, a Latin one the English voice. A user-supplied
        // voice folder wins over the catalog, so "подключить свои модели"
        // never requires a download first.
        let voice_dir = match custom_voice {
            Some(dir) => dir,
            None => {
                let candidates: [components::ComponentId; 3] = if ai::tts::looks_russian(&text) {
                    [
                        components::ComponentId::TtsVoiceIrina,
                        components::ComponentId::TtsVoiceDmitri,
                        components::ComponentId::TtsVoiceAmy,
                    ]
                } else {
                    [
                        components::ComponentId::TtsVoiceAmy,
                        components::ComponentId::TtsVoiceIrina,
                        components::ComponentId::TtsVoiceDmitri,
                    ]
                };
                let Some(voice) = candidates.into_iter().find(|id| self.components.ready(*id))
                else {
                    self.toast(t(self.locale, Key::NeedComponentsToast));
                    self.show_integrations = true;
                    return;
                };
                self.components.dir(voice)
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.tts_rx = Some(rx);
        std::thread::spawn(move || {
            let result = ai::tts::synthesize(&lib, &voice_dir, &text, 1.0);
            let _ = tx.send(result);
        });
    }

    /// Land the recognized text where the user can see it: appended to a
    /// native page (scrolled to + stroked) or copied from a read-only email
    /// page — and always in the persistent result card. This is the answer to
    /// "куда оно добавится?" asked in words the user reads, not in toasts
    /// that vanish in two seconds.
    fn apply_ocr_text(&mut self, job: OcrJob, text: String, ctx: &egui::Context) {
        let Some(index) = self.capsule_index_by_id(&job.target) else {
            return;
        };
        let capsule = &mut self.vault.capsules[index];
        let (destination, block_id) = if capsule.native {
            let block = json!({
                "id": mime::new_block_id("paragraph"),
                "type": "paragraph",
                "data": { "text": text }
            });
            let id = block["id"].as_str().unwrap_or_default().to_string();
            capsule.blocks.push(block);
            self.record_change();
            (t(self.locale, Key::OcrAddedToEnd).to_string(), Some(id))
        } else {
            // Imported .eml pages never take blocks — the file is rendered
            // read-only — so the text goes to the clipboard, and the card
            // says exactly that instead of a generic "added to the page".
            ctx.copy_text(text.clone());
            (t(self.locale, Key::OcrCopiedReadonly).to_string(), None)
        };
        self.toast(destination.clone());
        self.ocr_result = Some(OcrResult {
            file: job.file,
            text,
            destination,
            at: Instant::now(),
            copied: false,
        });
        if let Some(id) = block_id {
            self.ocr_highlight = Some((id, Instant::now()));
        }
    }

    /// Persistent AI overlays, bottom-right: the running OCR job card and the
    /// recognition result card. Toasts vanish in seconds; a cold start of a
    /// 2 GB model takes minutes — this card is the honest signal that the
    /// engine is actually working (elapsed timer keeps moving).
    fn draw_ai_overlays(&mut self, ctx: &egui::Context) {
        if self.ocr_job.is_none() && self.ocr_result.is_none() {
            // No cards to show: don't create the floating Area at all, or its
            // fade-in animation would keep requesting extra frames in idle.
            return;
        }
        let mut close_result = false;
        egui::Area::new(egui::Id::new("ai-status"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
            .show(ctx, |ui| {
                if let Some(job) = &self.ocr_job {
                    let phase = if job.engine_ready {
                        t(self.locale, Key::OcrPhaseReady)
                    } else {
                        t(self.locale, Key::OcrPhaseStarting)
                    };
                    egui::Frame::new()
                        .fill(theme::panel())
                        .stroke(egui::Stroke::new(1.0, theme::accent()))
                        .corner_radius(theme::RADIUS)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(372.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(14.0));
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new("OCR")
                                        .family(theme::mono_bold())
                                        .size(10.5)
                                        .color(theme::accent()),
                                );
                                ui.label(
                                    egui::RichText::new(truncate_chars(&job.file, 26))
                                        .family(theme::medium())
                                        .size(12.0)
                                        .color(theme::ink()),
                                );
                            });
                            ui.add_space(7.0);
                            ui.label(egui::RichText::new(phase).size(11.5).color(theme::ink()));
                            if !job.engine_ready {
                                ui.add_space(2.0);
                                ui.label(
                                    egui::RichText::new(t(self.locale, Key::OcrFirstRunHint))
                                        .size(10.5)
                                        .color(theme::faint()),
                                );
                            }
                            ui.add_space(5.0);
                            ui.label(
                                egui::RichText::new(fmt_elapsed(
                                    job.started.elapsed(),
                                    self.locale,
                                ))
                                .family(theme::mono())
                                .size(10.5)
                                .color(theme::faint()),
                            );
                        });
                    ui.add_space(8.0);
                }
                if let Some(result) = self.ocr_result.as_mut() {
                    egui::Frame::new()
                        .fill(theme::panel())
                        .stroke(egui::Stroke::new(1.0, theme::line_strong()))
                        .corner_radius(theme::RADIUS)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(372.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(t(self.locale, Key::OcrResultTitle))
                                        .family(theme::medium())
                                        .size(12.0)
                                        .color(theme::ink()),
                                );
                                ui.label(
                                    egui::RichText::new(truncate_chars(&result.file, 20))
                                        .size(11.0)
                                        .color(theme::faint()),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if secondary_button(ui, Some(Icon::Close), "", 26.0)
                                            .clicked()
                                        {
                                            close_result = true;
                                        }
                                    },
                                );
                            });
                            ui.add_space(5.0);
                            ui.label(
                                egui::RichText::new(&result.destination)
                                    .size(11.0)
                                    .color(theme::accent()),
                            );
                            ui.add_space(7.0);
                            let max_h = (ctx.content_rect().height() * 0.35).max(90.0);
                            egui::ScrollArea::vertical()
                                .max_height(max_h)
                                .id_salt("ocr-result-text")
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&result.text)
                                                .size(11.5)
                                                .color(theme::ink()),
                                        )
                                        .wrap()
                                        .selectable(true),
                                    );
                                });
                            ui.add_space(9.0);
                            let copy_label = if result.copied {
                                t(self.locale, Key::OcrCopied)
                            } else {
                                t(self.locale, Key::OcrCopy)
                            };
                            if secondary_button(ui, None, copy_label, 26.0).clicked() {
                                ctx.copy_text(result.text.clone());
                                result.copied = true;
                            }
                        });
                }
            });
        if close_result {
            self.ocr_result = None;
        }
    }

    /// Drain finished AI jobs and apply their results to the vault/UI.
    fn poll_ai_jobs(&mut self, ctx: &egui::Context) {
        // STT: write transcripts back into the matching audio block.
        let mut finished: Vec<(String, ai::stt::SttPhase)> = Vec::new();
        let mut stt_running = false;
        for index in 0..self.vault.capsules.len() {
            let Some(capsule) = self.vault.capsules.get(index) else {
                continue;
            };
            for attachment in &capsule.attachments {
                if self.stt.is_running(&attachment.cid) {
                    stt_running = true;
                }
                if let Some(phase) = self.stt.take_finished(&attachment.cid) {
                    finished.push((attachment.cid.clone(), phase));
                }
            }
        }
        self.stt_running = stt_running;
        for (cid, phase) in finished {
            match phase {
                ai::stt::SttPhase::Done(text) => {
                    let mut applied = false;
                    for capsule in &mut self.vault.capsules {
                        for block in &mut capsule.blocks {
                            let block_cid = block
                                .get("data")
                                .and_then(|data| data.get("audioCid"))
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .trim_start_matches("cid:");
                            if block_cid == cid {
                                block["data"]["transcript"] = serde_json::json!(text);
                                applied = true;
                            }
                        }
                    }
                    if applied {
                        self.record_change();
                        self.toast(t(self.locale, Key::SttDoneToast));
                    }
                }
                ai::stt::SttPhase::Failed(message) => {
                    self.toast(format!(
                        "{}: {message}",
                        t(self.locale, Key::SttFailedToast)
                    ));
                }
                ai::stt::SttPhase::Running => {}
            }
        }

        // IMAP sync: drain the background thread and keep auto_sync ticking.
        self.poll_imap_sync();
        self.maybe_autosync();
        if self.imap_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        // OCR: stream engine progress into the status card, then land the
        // text where the user can actually see it (page block + highlight, or
        // clipboard for read-only email pages).
        let mut finished_ocr: Option<ai::ocr::OcrEvent> = None;
        if let Some(job) = self.ocr_job.as_mut() {
            while let Ok(event) = job.rx.try_recv() {
                match event {
                    ai::ocr::OcrEvent::Starting => job.engine_ready = false,
                    ai::ocr::OcrEvent::Ready => job.engine_ready = true,
                    ai::ocr::OcrEvent::Done(_) | ai::ocr::OcrEvent::Failed(_) => {
                        finished_ocr = Some(event);
                        break;
                    }
                }
            }
        }
        if let Some(event) = finished_ocr {
            let job = self.ocr_job.take().expect("ocr job present");
            match event {
                ai::ocr::OcrEvent::Done(text) => self.apply_ocr_text(job, text, ctx),
                ai::ocr::OcrEvent::Failed(message) => {
                    self.toast(format!(
                        "{}: {message}",
                        t(self.locale, Key::OcrFailedToast)
                    ));
                }
                _ => {}
            }
        }

        // TTS: play the generated WAV through the existing player.
        if let Some(rx) = &self.tts_rx {
            if let Ok(result) = rx.try_recv() {
                self.tts_rx = None;
                match result {
                    Ok(wav) => match audio_player::play("tts-preview", &wav) {
                        Ok(()) => self.toast(t(self.locale, Key::TtsDoneToast)),
                        Err(_) => self.toast(t(self.locale, Key::TtsFailedToast)),
                    },
                    Err(message) => {
                        self.toast(format!(
                            "{}: {message}",
                            t(self.locale, Key::TtsFailedToast)
                        ));
                    }
                }
            }
        }
    }

    /// Reload when a watched `.eml` changed and there is nothing unsaved.
    ///
    /// Our own writes also produce events, so anything within the debounce
    /// window after a save is ignored — otherwise autosave would reload the
    /// page under the cursor.
    fn poll_watcher(&mut self) {
        if let Some(watcher) = self.watcher.as_ref() {
            if watcher.changed() {
                self.external_pending = true;
            }
        }
        if self.external_pending
            && !self.dirty
            && self.last_write.elapsed() > Duration::from_millis(700)
        {
            self.external_pending = false;
            self.reload();
        }
    }

    /// Re-scan encrypted `.eml.asc`/`.asc` pages of the vault. Called on
    /// load, reload, vault switch, lock and unlock — not per frame.
    fn refresh_locked_pages(&mut self) {
        self.locked_pages = vault::scan_locked_pages(&self.vault.dir);
    }

    /// One vault mutation = one revision bump. Derived memos compare their
    /// stored revision against this and rebuild lazily on the next use.
    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        // Any vault mutation can add/remove a saved-view page: re-list lazily
        // on the next `ensure_saved_views`.
        self.saved_views_rev = None;
    }

    /// B3: re-list saved views only when the vault revision changed.
    fn ensure_saved_views(&mut self) {
        if self.saved_views_rev == Some(self.revision) {
            return;
        }
        self.saved_views = saved_views::list_saved_views(&self.vault);
        self.saved_views_rev = Some(self.revision);
    }

    /// Force a saved-view list refresh right after a save/delete action.
    fn refresh_saved_views(&mut self) {
        self.saved_views = saved_views::list_saved_views(&self.vault);
        self.saved_views_rev = Some(self.revision);
    }

    /// Rebuild the revision-keyed memos when (and only when) the revision
    /// changed since the last rebuild.
    fn ensure_memos(&mut self) {
        if self.memo_rev == Some(self.revision) && self.tree_cache.is_some() {
            return;
        }
        // C6: drop multi-selected ids whose pages disappeared (reload/delete/
        // vault switch) whenever the vault revision changed.
        self.multi_selected.prune(&self.vault.capsules);
        let tree = PageTree::build(&self.vault.capsules);
        self.tree_builds += 1;
        let id_map: HashMap<String, usize> = self
            .vault
            .capsules
            .iter()
            .enumerate()
            .map(|(index, capsule)| (capsule.message_id.clone(), index))
            .collect();
        let stats = self.compute_vault_stats();
        self.stats_computes += 1;
        self.tree_cache = Some(Rc::new(tree));
        self.id_index_cache = Some(Rc::new(id_map));
        self.stats_cache = Some((self.revision, stats));
        self.memo_rev = Some(self.revision);
    }

    fn compute_vault_stats(&self) -> (usize, usize) {
        let words = self
            .page_texts
            .iter()
            .map(|text| text.split_whitespace().count())
            .sum();
        let threads = self
            .vault
            .capsules
            .iter()
            .filter(|capsule| capsule.parent_id.is_some() || capsule.in_reply_to.is_some())
            .count();
        (words, threads)
    }

    fn vault_stats(&self) -> (usize, usize) {
        if let Some((rev, stats)) = self.stats_cache {
            if rev == self.revision {
                return stats;
            }
        }
        self.compute_vault_stats()
    }

    /// Look up a capsule index by Message-ID through the memoized map when it
    /// is fresh, falling back to a scan after a mutation not yet memoized.
    fn capsule_index_by_id(&self, id: &str) -> Option<usize> {
        if let Some(map) = &self.id_index_cache {
            if self.memo_rev == Some(self.revision) {
                return map.get(id).copied();
            }
        }
        self.vault
            .capsules
            .iter()
            .position(|capsule| capsule.message_id == id)
    }

    /// Defer the full link/backlink/related rebuild: autosave only updates
    /// page text + the BM25 doc for the saved page.
    fn mark_links_dirty(&mut self) {
        self.links_dirty = true;
        self.links_due = Some(Instant::now() + Duration::from_millis(500));
    }

    /// Flush the deferred link/backlink/related rebuild when its debounce
    /// window elapsed, or immediately while a search query is active.
    fn maybe_refresh_links(&mut self, now: Instant) {
        if !self.links_dirty || self.dirty {
            return;
        }
        let query_active = !self.search.trim().is_empty();
        let due = self.links_due.map(|at| now >= at).unwrap_or(true);
        if query_active || due {
            self.refresh_links();
        }
    }

    /// Incremental index update for one saved page: refresh its snippet text
    /// and replace its BM25 document without clearing the whole index.
    fn note_page_saved(&mut self, index: usize) {
        if self.page_texts.len() != self.vault.capsules.len() {
            self.refresh_links();
            return;
        }
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let text = links::page_text(capsule);
        if let Some(slot) = self.page_texts.get_mut(index) {
            *slot = text.clone();
        }
        let mut combined = String::with_capacity(text.len() + 32);
        for tag in &capsule.tags {
            combined.push_str(tag);
            combined.push(' ');
        }
        combined.push_str(&text);
        self.search_index.replace_doc(&capsule.message_id, &combined);
        self.mark_links_dirty();
        self.edited_cache = None;
    }

    /// Recompute the link index and this page's backlinks. CPU-bound (it reads
    /// every page's text), so callers do it on navigation rather than per frame.
    fn refresh_links(&mut self) {
        self.link_refreshes += 1;
        self.page_texts = self.vault.capsules.iter().map(links::page_text).collect();
        self.search_index.clear();
        for (index, capsule) in self.vault.capsules.iter().enumerate() {
            let text = self.page_texts.get(index).map(String::as_str).unwrap_or("");
            let tokens = search::capsule_tokens("", &capsule.tags, text, "");
            self.search_index.add(&capsule.message_id, tokens);
        }
        self.link_index = self
            .vault
            .capsules
            .iter()
            .enumerate()
            .map(|(index, capsule)| {
                (
                    links::normalise(&capsule.subject),
                    links::normalise(&capsule.message_id),
                    index,
                )
            })
            .collect();
        self.backlinks = self
            .selected
            .map(|index| links::backlinks(&self.vault.capsules, index))
            .unwrap_or_default()
            .into_iter()
            .map(|other| {
                let subject = self
                    .vault
                    .capsules
                    .get(other)
                    .map(|capsule| capsule.subject.clone())
                    .unwrap_or_default();
                (other, subject)
            })
            .collect();
        // "Related by meaning": tf-idf cosine over the same index that powers
        // search, so a page can point at neighbours it never linked to.
        let ids: Vec<&str> = self
            .vault
            .capsules
            .iter()
            .map(|capsule| capsule.message_id.as_str())
            .collect();
        self.related = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| search::related(&self.search_index, &capsule.message_id, &ids, 0.08, 5))
            .unwrap_or_default();
        self.links_dirty = false;
        self.links_due = None;
        self.edited_cache = None;
        self.bump_revision();
    }

    /// After a rename, rewrite every page that linked to the old title.
    ///
    /// Only pages CapsuleCraft owns are touched: an imported email is never
    /// rewritten, even if its text happens to look like a link.
    fn propagate_rename(&mut self, old: &str) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(new_title) = self.vault.capsules.get(index).map(|c| c.subject.clone()) else {
            return;
        };
        if new_title.trim().is_empty() || links::normalise(old) == links::normalise(&new_title) {
            return;
        }
        let mut pages = 0usize;
        let mut total = 0usize;
        for other in 0..self.vault.capsules.len() {
            if !self.vault.capsules[other].native {
                continue;
            }
            let count =
                links::rewrite_targets(&mut self.vault.capsules[other].blocks, old, &new_title);
            if count == 0 {
                continue;
            }
            total += count;
            pages += 1;
            if other != index {
                let _ = self.vault.save(other);
            }
        }
        if total > 0 {
            self.mark_dirty();
            self.save_selected();
            self.refresh_links();
            self.toast(format!(
                "{} · {} · {}",
                t(self.locale, Key::LinksUpdated),
                total,
                pages
            ));
        }
    }

    /// Snapshot of this page's outgoing links and backlinks for the document.
    fn current_link_context(&self) -> LinkContext {
        let mut context = LinkContext {
            backlinks: self.backlinks.clone(),
            ..LinkContext::default()
        };
        if let Some(index) = self.selected {
            if let Some(capsule) = self.vault.capsules.get(index) {
                context.outgoing = links::page_targets(capsule)
                    .into_iter()
                    .map(|title| {
                        let resolved = self.resolve_link(&title);
                        (title, resolved)
                    })
                    .collect();
            }
        }
        context.related = self
            .related
            .iter()
            .filter_map(|(index, score)| {
                self.vault
                    .capsules
                    .get(*index)
                    .map(|capsule| (*index, capsule.subject.clone(), *score))
            })
            .collect();
        context
    }

    /// Resolve a link target against the cached index.
    fn resolve_link(&self, target: &str) -> Option<usize> {
        let wanted = links::normalise(target);
        if wanted.is_empty() {
            return None;
        }
        self.link_index
            .iter()
            .find(|(_, id, _)| id == &wanted)
            .or_else(|| {
                self.link_index
                    .iter()
                    .find(|(subject, _, _)| subject == &wanted)
            })
            .map(|(_, _, index)| *index)
    }

    /// Clone the current page into a new one: same blocks, tags and body,
    /// fresh identity and file.
    fn duplicate_selected(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        self.duplicate_pages(&[index]);
    }

    /// C6 bulk duplicate: clone each target page (same blocks/tags/body, fresh
    /// identity and file). The last copy becomes the open page.
    fn duplicate_pages(&mut self, indices: &[usize]) {
        if !self.save_selected() {
            return;
        }
        let sources: Vec<Capsule> = indices
            .iter()
            .filter_map(|&index| self.vault.capsules.get(index).cloned())
            .collect();
        if sources.is_empty() {
            return;
        }
        let mut created = 0usize;
        let mut last_new = None;
        for source in sources {
            match self.vault.create_page(None) {
                Ok(new_index) => {
                    if let Some(capsule) = self.vault.capsules.get_mut(new_index) {
                        capsule.subject = format!("{} (copy)", source.subject);
                        capsule.blocks = source.blocks.clone();
                        capsule.tags = source.tags.clone();
                        capsule.plain_body = source.plain_body.clone();
                        capsule.html_body = source.html_body.clone();
                        capsule.in_reply_to = None;
                        capsule.parent_id = None;
                    }
                    if self.vault.save(new_index).is_ok() {
                        created += 1;
                        last_new = Some(new_index);
                    }
                }
                Err(err) => {
                    self.status = err;
                    self.status_error = true;
                    break;
                }
            }
        }
        if created > 0 {
            if let Some(new_index) = last_new {
                self.selected = Some(new_index);
                self.dirty = false;
            }
            self.refresh_links();
            if created == 1 {
                self.toast(t(self.locale, Key::Duplicated));
            } else {
                self.toast(format!(
                    "{} · {}",
                    t(self.locale, Key::DuplicatedMany),
                    created
                ));
            }
        }
    }

    /// Put a capsule:// link to the current page on the clipboard.
    fn copy_page_link(&mut self, ctx: &egui::Context) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let link = format!("capsule://{}", capsule.message_id);
        ctx.output_mut(|out| {
            out.commands
                .push(egui::OutputCommand::CopyText(link.clone()))
        });
        self.toast(t(self.locale, Key::CopiedToClipboard));
    }

    /// Plain text of the open page: the decoded plain part for imported
    /// emails, otherwise the block texts joined.
    fn page_body_text(&self, index: usize) -> Option<String> {
        let capsule = self.vault.capsules.get(index)?;
        if let Some(body) = capsule.plain_body.as_deref() {
            if !body.trim().is_empty() {
                return Some(body.to_string());
            }
        }
        let text = capsule
            .blocks
            .iter()
            .map(mime::block_data_text)
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        (!text.trim().is_empty()).then_some(text)
    }

    fn copy_page_markdown(&mut self, ctx: &egui::Context) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let markdown = export::page_markdown(capsule);
        ctx.copy_text(markdown);
        self.toast(t(self.locale, Key::CopiedMarkdown));
    }

    fn copy_page_body(&mut self, ctx: &egui::Context) {
        let Some(index) = self.selected else {
            return;
        };
        match self.page_body_text(index) {
            Some(text) => {
                ctx.copy_text(text);
                self.toast(t(self.locale, Key::CopiedBody));
            }
            None => self.toast(t(self.locale, Key::NoBody)),
        }
    }

    fn copy_vault_path(&mut self, ctx: &egui::Context) {
        let path = self.vault.dir.display().to_string();
        ctx.copy_text(path);
        self.toast(t(self.locale, Key::PathCopied));
    }

    fn reveal_vault_folder(&mut self) {
        let dir = self.vault.dir.clone();
        self.reveal_folder(dir, Key::CommandRevealVault);
    }

    /// B2: reveal the project root (the folder containing `.capsule`).
    fn reveal_project_source(&mut self) {
        let source = self
            .vault
            .dir
            .parent()
            .filter(|parent| parent.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.vault.dir.clone());
        self.reveal_folder(source, Key::ProjectSourceRevealed);
    }

    fn reveal_folder(&mut self, dir: PathBuf, toast_key: Key) {
        #[cfg(target_os = "android")]
        {
            let _ = (dir, toast_key);
            // A NativeActivity has no file-manager intent to reuse.
            self.toast(t(self.locale, Key::RevealFailed));
        }
        #[cfg(not(target_os = "android"))]
        {
            let opened = match std::env::consts::OS {
                "windows" => std::process::Command::new("explorer")
                    .arg(&dir)
                    .spawn()
                    .is_ok(),
                "macos" => std::process::Command::new("open").arg(&dir).spawn().is_ok(),
                _ => std::process::Command::new("xdg-open")
                    .arg(&dir)
                    .spawn()
                    .is_ok(),
            };
            if opened {
                self.toast(t(self.locale, toast_key));
            } else {
                self.status_error = true;
                self.status = t(self.locale, Key::RevealFailed).to_string();
            }
        }
    }

    fn toggle_pin_selected(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let id = capsule.message_id.clone();
        let pinned = self.ui_state.toggle_pin(&id);
        self.ui_state.save();
        self.toast(if pinned {
            t(self.locale, Key::PinnedToast)
        } else {
            t(self.locale, Key::UnpinnedToast)
        });
    }

    fn toggle_wrap_body(&mut self) {
        self.ui_state.wrap_body = !self.ui_state.wrap_body;
        self.ui_state.save();
        let key = if self.ui_state.wrap_body {
            Key::WrapOn
        } else {
            Key::WrapOff
        };
        self.toast(t(self.locale, key));
    }

    /// #80: palette "Paste as blocks" — arm the forced paste path and ask the
    /// viewport (winit) to read the clipboard. The block insertion happens on
    /// the frame that carries the resulting `Event::Paste`.
    fn begin_paste_as_blocks(&mut self, ctx: &egui::Context) {
        let has_native_page = self.view == View::Page
            && self
                .selected
                .and_then(|index| self.vault.capsules.get(index))
                .map(|capsule| capsule.native)
                .unwrap_or(false);
        if !has_native_page {
            self.paste_as_blocks_pending = false;
            self.toast(t(self.locale, Key::PasteBlocksNeedPage));
            return;
        }
        self.paste_as_blocks_pending = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }

    /// #80: turn a top-level egui `Event::Paste` into Capsule blocks when the
    /// open page is a native page in Page view.
    ///
    /// - Automatic path (no pending flag): only when no text edit / widget
    ///   owns the keyboard and no overlay is open. Text without Markdown /
    ///   CSV / TSV structure returns `None` from the parser and the event is
    ///   left untouched, so normal egui paste keeps working.
    /// - Forced path (palette command set the flag): any clipboard text is
    ///   inserted, plain prose falling back to one paragraph block; the
    ///   pending flag is consumed by the paste or cleared on navigation.
    ///
    /// Inserted blocks append after the existing ones in document order, and
    /// the edit goes through `record_change` (undo snapshot + dirty state)
    /// exactly like other block edits.
    fn handle_paste_event(&mut self, ctx: &egui::Context) {
        let forced = std::mem::replace(&mut self.paste_as_blocks_pending, false);
        if self.view != View::Page {
            return;
        }
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        if !capsule.native {
            return;
        }
        if !forced
            && (self.palette.open
                || ctx.memory(|m| m.focused().is_some())
                || ctx.egui_wants_keyboard_input())
        {
            // A widget owns the keyboard: its own paste handling must stay
            // intact, so do not touch the event list.
            return;
        }
        let text = ctx.input(|i| {
            let mut parts: Vec<String> = i
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
                .collect();
            parts.dedup();
            parts.join("\n")
        });
        if text.is_empty() && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))) {
            // `RequestPaste` is asynchronous: keep the forced mode armed until
            // the clipboard text actually arrives on a later frame.
            self.paste_as_blocks_pending = forced;
            return;
        }
        let blocks = match crate::importers::paste::parse_pasted_blocks(&text) {
            Some(blocks) if !blocks.is_empty() => blocks,
            _ if forced && !text.trim().is_empty() => vec![json!({
                "id": mime::new_block_id("paragraph"),
                "type": "paragraph",
                "data": { "text": text }
            })],
            // Plain text on the automatic path: leave the event alone so a
            // normal text paste (e.g. into the next focused field) still works.
            // An empty forced paste has nothing to insert.
            _ => return,
        };
        // The event became blocks: consume every paste event this frame so it
        // cannot be applied a second time as raw text.
        ctx.input_mut(|i| {
            i.events
                .retain(|event| !matches!(event, egui::Event::Paste(_)));
        });
        let count = blocks.len();
        if let Some(capsule) = self.vault.capsules.get_mut(index) {
            capsule.blocks.extend(blocks);
        }
        self.record_change();
        self.toast(
            t(self.locale, Key::PastedBlocks).replace("{n}", &count.to_string()),
        );
    }

    /// The order the sidebar shows pages in (pinned first, then the active
    /// sort; with a search query — the ranked results). Ctrl+1..9 and the
    /// sidebar share this so page numbers match what the user sees.
    fn sidebar_order(&self) -> Vec<usize> {
        if self.search.trim().is_empty() {
            return self.ui_state.order_pages(&self.vault.capsules);
        }
        self.search_index
            .rank(&self.search)
            .iter()
            .filter_map(|hit| self.capsule_index_by_id(&hit.id))
            .collect()
    }

    /// Total word count across the vault, for the sidebar footer.
    fn vault_words(&self) -> usize {
        self.vault_stats().0
    }

    /// Pages taking part in a reply chain, for the sidebar footer.
    fn vault_threads(&self) -> usize {
        self.vault_stats().1
    }

    /// Humanized "edited 5m ago" stamp for the page meta line, from the
    /// .eml file's mtime (hand edits on disk show up honestly).
    /// Absolute local stamp for a modification time — the hover text on
    /// the humanized "edited Nm ago" label (test: edited_stamp_format).
    pub(crate) fn edited_absolute_stamp(modified: std::time::SystemTime) -> String {
        chrono::DateTime::<chrono::Local>::from(modified)
            .format("%d.%m.%Y %H:%M")
            .to_string()
    }

    /// (humanized, absolute) pair for the document meta line.
    ///
    /// The `.eml` mtime is memoized per page id; repeated frames reuse the
    /// cached mtime and only re-format the relative label. The stat runs
    /// again after a page switch (id differs) or after save/reload clears the
    /// cache.
    fn page_edited_hint(&mut self, index: usize) -> Option<(String, String)> {
        let capsule = self.vault.capsules.get(index)?;
        let id = capsule.message_id.clone();
        let file_name = capsule.file_name.clone();
        if let Some(cache) = &self.edited_cache {
            if cache.page_id == id {
                return cache.mtime.and_then(|m| self.format_edited_hint(m));
            }
        }
        self.edited_meta_reads += 1;
        let modified = std::fs::metadata(self.vault.dir.join(&file_name))
            .ok()
            .and_then(|meta| meta.modified().ok());
        self.edited_cache = Some(EditedHintCache {
            page_id: id,
            mtime: modified,
        });
        modified.and_then(|m| self.format_edited_hint(m))
    }

    fn format_edited_hint(&self, modified: std::time::SystemTime) -> Option<(String, String)> {
        let elapsed = modified.elapsed().ok()?;
        let seconds = elapsed.as_secs();
        let (key, count) = if seconds < 60 {
            (Key::EditedNow, 0)
        } else if seconds < 3600 {
            (Key::EditedMinutes, seconds / 60)
        } else if seconds < 86400 {
            (Key::EditedHours, seconds / 3600)
        } else {
            (Key::EditedDays, seconds / 86400)
        };
        let hint = if seconds < 60 {
            t(self.locale, key).to_string()
        } else {
            t(self.locale, key).replace("{n}", &count.to_string())
        };
        Some((hint, Self::edited_absolute_stamp(modified)))
    }

    /// Create a page pre-filled with one of the stock templates.
    fn new_page_from_template(&mut self, template: PageTemplate) {
        if !self.save_selected() {
            return;
        }
        match self.vault.create_page(None) {
            Ok(index) => {
                let date = chrono::Local::now().format("%Y-%m-%d").to_string();
                let (subject, blocks) = match template {
                    PageTemplate::Meeting => (
                        t(self.locale, Key::TemplateMeetingH1).to_string(),
                        vec![
                            json!({"id": "tpl_h1", "type": "heading", "data": {"level": 1, "text": t(self.locale, Key::TemplateMeetingH1)}}),
                            json!({"id": "tpl_h2a", "type": "heading", "data": {"level": 2, "text": t(self.locale, Key::TemplateMeetingAgenda)}}),
                            json!({"id": "tpl_p1", "type": "paragraph", "data": {"text": ""}}),
                            json!({"id": "tpl_h2b", "type": "heading", "data": {"level": 2, "text": t(self.locale, Key::TemplateMeetingDecisions)}}),
                            json!({"id": "tpl_p2", "type": "paragraph", "data": {"text": ""}}),
                            json!({"id": "tpl_h2c", "type": "heading", "data": {"level": 2, "text": t(self.locale, Key::TemplateMeetingFollowUp)}}),
                            json!({"id": "tpl_todo", "type": "todo_list", "data": {"title": "", "items": []}}),
                        ],
                    ),
                    PageTemplate::Todo => (
                        t(self.locale, Key::TemplateTodoTitle).to_string(),
                        vec![
                            json!({"id": "tpl_h1", "type": "heading", "data": {"level": 1, "text": t(self.locale, Key::TemplateTodoTitle)}}),
                            json!({"id": "tpl_todo", "type": "todo_list", "data": {"title": "", "items": []}}),
                        ],
                    ),
                    PageTemplate::Journal => (
                        date.clone(),
                        vec![
                            json!({"id": "tpl_h1", "type": "heading", "data": {"level": 1, "text": date}}),
                            json!({"id": "tpl_p1", "type": "paragraph", "data": {"text": ""}}),
                        ],
                    ),
                    PageTemplate::HobonichiDay => hobonichi_day(self.locale, &date),
                    PageTemplate::HobonichiWeek => hobonichi_week(self.locale),
                    PageTemplate::HobonichiMonth => hobonichi_month(self.locale),
                    PageTemplate::HobonichiYear => hobonichi_year(self.locale),
                    PageTemplate::Evening => (
                        format!("{} {}", t(self.locale, Key::TemplateEvening), date),
                        vec![
                            tpl_heading("tpl_h1", 1, format!("{} {}", t(self.locale, Key::TemplateEvening), date)),
                            tpl_heading("tpl_done", 2, t(self.locale, Key::TemplateEveningDone).to_string()),
                            tpl_para("tpl_done_p", String::new()),
                            tpl_heading("tpl_tomorrow", 2, t(self.locale, Key::TemplateEveningTomorrow).to_string()),
                            json!({"id": "tpl_todo", "type": "todo_list", "data": {"title": "", "items": []}}),
                            tpl_heading("tpl_grat", 2, t(self.locale, Key::TemplateGratitude).to_string()),
                            tpl_para("tpl_grat_p", String::new()),
                        ],
                    ),
                    PageTemplate::FutureLetter => {
                        let open = (chrono::Local::now().date_naive() + chrono::Duration::days(365)).format("%Y-%m-%d").to_string();
                        (
                            format!("{} {}", t(self.locale, Key::TemplateFutureLetter), open),
                            vec![
                                tpl_heading("tpl_h1", 1, t(self.locale, Key::TemplateFutureLetter).to_string()),
                                tpl_para("tpl_open", format!("{}: {}", t(self.locale, Key::TemplateFutureOpen), open)),
                                tpl_para("tpl_p1", String::new()),
                            ],
                        )
                    }
                    PageTemplate::Person => (
                        t(self.locale, Key::TemplatePerson).to_string(),
                        vec![
                            tpl_heading("tpl_h1", 1, t(self.locale, Key::TemplatePerson).to_string()),
                            tpl_heading("tpl_dates", 2, t(self.locale, Key::TemplatePersonDates).to_string()),
                            tpl_para("tpl_dates_p", "01-01 \u{2014} ".to_string()),
                            tpl_heading("tpl_meet", 2, t(self.locale, Key::TemplatePersonMeetings).to_string()),
                            tpl_para("tpl_meet_p", String::new()),
                            tpl_heading("tpl_gifts", 2, t(self.locale, Key::TemplatePersonGifts).to_string()),
                            tpl_para("tpl_gifts_p", String::new()),
                        ],
                    ),
                };
                let Some(capsule) = self.vault.capsules.get_mut(index) else {
                    return;
                };
                capsule.subject = subject;
                capsule.blocks = blocks;
                self.selected = Some(index);
                self.dirty = true;
                self.status = t(self.locale, Key::TemplateCreated).to_string();
                self.status_error = false;
                self.save_selected();
                self.refresh_links();
                self.toast(t(self.locale, Key::TemplateCreated));
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
            }
        }
    }

    /// #81: create a task page from the selected email/page.
    ///
    /// Requires an open capsule and the Page or Mail view; otherwise shows a
    /// toast and does nothing. The new native page gets a `todo_list` with one
    /// task (due today, `source` = email Message-ID / file stem), a paragraph
    /// linking back to the email with `[[...]]`, and a short body quote. It is
    /// persisted as `.eml`, selected, and opened in Page view.
    fn create_task_from_mail(&mut self) {
        if !matches!(self.view, View::Page | View::Mail) {
            self.toast(t(self.locale, Key::TaskFromEmailNeedMail));
            return;
        }
        let Some(index) = self.selected else {
            self.toast(t(self.locale, Key::NoPageSelected));
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index).cloned() else {
            self.toast(t(self.locale, Key::NoPageSelected));
            return;
        };
        if !self.save_selected() {
            return;
        }
        let today = chrono::Local::now()
            .format(planning::DATE_FMT)
            .to_string();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let (subject, blocks, _source) =
            build_task_from_mail_blocks(&capsule, self.locale, &today, nanos);
        match self.vault.create_page(None) {
            Ok(new_index) => {
                if let Some(created) = self.vault.capsules.get_mut(new_index) {
                    created.subject = subject;
                    created.blocks = blocks;
                } else {
                    return;
                }
                self.selected = Some(new_index);
                self.multi_selected.clear();
                self.view = View::Page;
                self.dirty = true;
                self.status = t(self.locale, Key::TaskFromEmailCreated).to_string();
                self.status_error = false;
                // Record the new page in undo history baseline and persist it;
                // page creation itself has no delete/undo path in this app.
                self.record_change();
                self.save_selected();
                self.refresh_links();
                self.toast(t(self.locale, Key::TaskFromEmailCreated));
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
            }
        }
    }

    /// Open today's day page (subject = ISO date), creating it from the
    /// Hobonichi template on first use. Idempotent: pressing the chord
    /// again just re-selects the same page instead of duplicating it.
    fn open_today(&mut self) {
        self.open_day_offset(0);
    }

    /// Open the Hobonichi day page `offset` days from today (yesterday,
    /// tomorrow, ...), creating it on first use. Idempotent per date:
    /// an existing page for that date is re-selected, never duplicated.
    fn open_day_offset(&mut self, offset: i64) {
        let date = (chrono::Local::now().date_naive() + chrono::Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string();
        self.open_day(&date);
    }

    /// Step to the previous/next diary day relative to the open day page
    /// (or today when a non-day page is open): Ctrl+Alt+arrows walk the
    /// diary like turning pages.
    fn open_adjacent_day(&mut self, delta: i64) {
        let base = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .and_then(|capsule| {
                chrono::NaiveDate::parse_from_str(capsule.subject.trim(), "%Y-%m-%d").ok()
            })
            .unwrap_or_else(|| chrono::Local::now().date_naive());
        let date = (base + chrono::Duration::days(delta))
            .format("%Y-%m-%d")
            .to_string();
        self.open_day(&date);
    }

    fn open_day(&mut self, date: &str) {
        if let Some(index) = self
            .vault
            .capsules
            .iter()
            .position(|capsule| capsule.subject.trim() == date)
        {
            if self.save_selected() {
                self.selected = Some(index);
                self.refresh_links();
            }
            return;
        }
        if !self.save_selected() {
            return;
        }
        match self.vault.create_page(None) {
            Ok(index) => {
                let (subject, blocks) = hobonichi_day(self.locale, date);
                let Some(capsule) = self.vault.capsules.get_mut(index) else {
                    return;
                };
                capsule.subject = subject;
                capsule.blocks = blocks;
                self.selected = Some(index);
                self.dirty = true;
                self.status = t(self.locale, Key::TemplateCreated).to_string();
                self.status_error = false;
                self.save_selected();
                self.refresh_links();
                self.toast(t(self.locale, Key::TemplateCreated));
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
            }
        }
    }

    fn draw_inbox(&mut self, ctx: &egui::Context) {
        if !self.inbox_open { return; }
        let mut open = true;
        let mut submit = false;
        egui::Window::new(t(self.locale, Key::CmdInbox)).open(&mut open)
            .collapsible(false).resizable(false).show(ctx, |ui| {
                let resp = ui.add(egui::TextEdit::singleline(&mut self.inbox_text)
                    .hint_text(t(self.locale, Key::InboxHint)).desired_width(360.0));
                resp.request_focus();
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { submit = true; }
            });
        if !open { self.inbox_open = false; }
        if submit {
            let text = self.inbox_text.trim().to_string();
            self.inbox_text.clear();
            self.inbox_open = false;
            if !text.is_empty() { self.capture_inbox(&text); }
        }
    }

    /// Append one timestamped line to today's day page (creating it).
    fn capture_inbox(&mut self, text: &str) {
        self.open_today();
        let Some(index) = self.selected else { return };
        let time = chrono::Local::now().format("%H:%M").to_string();
        let id = format!("inbox_{}", chrono::Local::now().timestamp_millis());
        if let Some(capsule) = self.vault.capsules.get_mut(index) {
            capsule.blocks.push(tpl_para(&id, daily::inbox_line(&time, text)));
        }
        self.dirty = true;
        self.save_selected();
        self.refresh_links();
        self.toast(t(self.locale, Key::InboxSaved));
    }

    fn open_on_this_day(&mut self) {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let subjects: Vec<String> = self.vault.capsules.iter().map(|c| c.subject.clone()).collect();
        match daily::on_this_day(&subjects, &today).first() {
            Some(date) => { let date = date.clone(); self.open_day(&date); }
            None => self.toast(t(self.locale, Key::OnThisDayNone)),
        }
    }

    fn check_future_letters(&mut self) {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let due: Vec<usize> = self.vault.capsules.iter().enumerate()
            .filter(|(_, c)| c.subject.rsplit(' ').next().map(|d| daily::letter_due(d, &today)).unwrap_or(false)
                && (c.subject.contains("через год") || c.subject.contains("in a year")))
            .map(|(i, _)| i).collect();
        if let Some(index) = due.first() {
            self.selected = Some(*index);
            self.refresh_links();
        }
        self.toast(format!("{}: {}", t(self.locale, Key::FutureLettersDue), due.len()));
    }

    /// Collect mood scores from this month's day pages into the month page.
    fn save_mood_month(&mut self) {
        use chrono::Datelike;
        let today = chrono::Local::now().date_naive();
        let prefix = today.format("%Y-%m-").to_string();
        let mut scores = Vec::new();
        for (i, capsule) in self.vault.capsules.iter().enumerate() {
            if let Some(day) = capsule.subject.trim().strip_prefix(&prefix).and_then(|d| d.parse::<u32>().ok()) {
                let text = self.page_texts.get(i).cloned().unwrap_or_default();
                if let Some(score) = daily::mood_score(&text) { scores.push((day, score)); }
            }
        }
        let days = if today.month() == 12 { 31 } else {
            (chrono::NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1).unwrap()
                - chrono::NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap()).num_days() as u32
        };
        let strip = daily::mood_strip(days, &scores);
        let month = today.format("%Y-%m").to_string();
        self.open_day(&month);
        if let Some(index) = self.selected {
            if let Some(capsule) = self.vault.capsules.get_mut(index) {
                capsule.blocks.retain(|b| b.get("id").and_then(|v| v.as_str()) != Some("mood_strip"));
                capsule.blocks.push(tpl_para("mood_strip", format!("{}: {}", t(self.locale, Key::TemplateMood), strip)));
            }
            self.dirty = true;
            self.save_selected();
            self.refresh_links();
        }
        self.toast(t(self.locale, Key::MoodMonthSaved));
    }

    fn toggle_large_font(&mut self, ctx: &egui::Context) {
        self.ui_state.zoom_factor = if self.ui_state.zoom_factor >= 1.35 { 1.1 } else { 1.4 };
        ctx.set_zoom_factor(self.ui_state.zoom_factor);
        self.ui_state.save();
        self.toast(format!("{}: {}%", t(self.locale, Key::ZoomLevel), (self.ui_state.zoom_factor * 100.0).round() as u32));
    }

    fn reading_mode(&mut self, ctx: &egui::Context) {
        if !self.zen_mode { self.toggle_zen_mode(); }
        if self.ui_state.zoom_factor < 1.35 { self.toggle_large_font(ctx); }
    }

    fn export_week_eml(&mut self) {
        use chrono::Datelike;
        let today = chrono::Local::now().date_naive();
        let monday = today - chrono::Duration::days(today.weekday().num_days_from_monday() as i64);
        let mut pages = Vec::new();
        for i in 0..7 {
            let date = (monday + chrono::Duration::days(i)).format("%Y-%m-%d").to_string();
            if let Some(capsule) = self.vault.capsules.iter().find(|c| c.subject.trim() == date) {
                pages.push((date, export::page_markdown(capsule)));
            }
        }
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::CmdExportWeek))
            .set_file_name(&format!("week-{}.eml", monday.format("%Y-%m-%d")))
            .add_filter("email", &["eml"]).save_file() else { return };
        match std::fs::write(path, daily::week_eml(&monday.format("%Y-%m-%d").to_string(), &pages)) {
            Ok(()) => self.toast(t(self.locale, Key::WeekExported)),
            Err(err) => { self.status = err.to_string(); self.status_error = true; }
        }
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    /// Dim the window while files are held over it, so the drop target is
    /// explicit instead of a surprise import.
    fn draw_drop_hint(&self, ctx: &egui::Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("drop-hint"),
        ));
        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(180));
        painter.rect_stroke(
            rect.shrink(48.0),
            theme::RADIUS,
            Stroke::new(1.5, theme::accent()),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            t(self.locale, Key::DropHint),
            FontId::new(17.0, theme::display()),
            theme::ink(),
        );
        ctx.request_repaint();
    }

    /// `--snapshot`: let fonts and layout settle, capture the framebuffer, quit.
    fn drive_snapshot(&mut self, ctx: &egui::Context) {
        let Some(job) = self.snapshot_job.as_mut() else {
            return;
        };
        if !job.requested {
            if job.frames_left > 0 {
                job.frames_left -= 1;
                ctx.request_repaint();
                return;
            }
            job.requested = true;
            let path = job.path.clone();
            ctx.request_screenshot(move |image| {
                match snapshot::write_png(&path, &image) {
                    Ok(()) => println!("snapshot: {}", path.display()),
                    Err(err) => eprintln!("snapshot failed: {err}"),
                }
                SNAPSHOT_WRITTEN.store(true, Ordering::SeqCst);
            });
            ctx.request_repaint();
            return;
        }
        if SNAPSHOT_WRITTEN.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint();
        }
    }

    /// `CAPSULECRAFT_FRAME_LOG=1`: every 30 frames print avg / p50 / p95 / max
    /// frame ms to stderr so idle cost, scroll cost and the stress pages can
    /// be compared as numbers (ROADMAP §9).
    fn record_frame(&mut self, elapsed: Duration) {
        if !self.frame_log {
            return;
        }
        self.frame_ms.push(elapsed.as_secs_f32() * 1000.0);
        if self.frame_ms.len() >= 30 {
            let mut sorted = self.frame_ms.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let avg = sorted.iter().sum::<f32>() / sorted.len() as f32;
            eprintln!(
                "FRAME_LOG frames=30 avg_ms={:.2} p50_ms={:.2} p95_ms={:.2} max_ms={:.2} wall_s={:.1}",
                avg,
                sorted[sorted.len() / 2],
                sorted[(sorted.len() * 95) / 100],
                sorted[sorted.len() - 1],
                self.frame_log_since.elapsed().as_secs_f32()
            );
            self.frame_ms.clear();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.last_edit = Instant::now();
        self.bump_revision();
        self.mark_links_dirty();
    }

    /// Persists every capsule a view mutated, even when it is not the open
    /// one: the planning board writes tasks into the inbox page and
    /// reschedules them from the calendar while a different page (or none)
    /// is selected. Saving only the selected page used to drop those edits
    /// on the next reload, which looked like tasks losing ticks or
    /// disappearing entirely.
    fn persist_touched(&mut self, indices: Vec<usize>) {
        let mut seen: HashSet<usize> = HashSet::new();
        let mut saved = 0;
        let mut saved_indices: Vec<usize> = Vec::new();
        for index in indices {
            if !seen.insert(index) {
                continue;
            }
            let Some(capsule) = self.vault.capsules.get(index) else {
                continue;
            };
            let id = capsule.message_id.clone();
            let snapshot = PageSnapshot::of(capsule);
            if let Some((snapshot_id, previous)) = &self.snapshot {
                if snapshot_id == &id && !same_snapshot(previous, &snapshot) {
                    self.history
                        .maybe_push(&id, snapshot_to_string(previous), now_millis());
                }
            }
            if Some(index) == self.selected {
                self.snapshot = Some((id, snapshot));
            }
            match self.vault.save(index) {
                Ok(()) => {
                    saved += 1;
                    saved_indices.push(index);
                }
                Err(err) => {
                    self.status = err;
                    self.status_error = true;
                }
            }
        }
        if saved > 0 {
            self.last_write = Instant::now();
            self.status = format!("Saved {}", chrono::Local::now().format("%H:%M:%S"));
            self.status_error = false;
            // Keep search and snippets in sync incrementally; the full
            // link/backlink/related pass is deferred/debounced.
            for index in saved_indices {
                self.note_page_saved(index);
            }
            self.bump_revision();
        }
    }

    /// Returns `false` when a dirty page could not be saved. Callers must not
    /// navigate away in that case.
    fn save_selected(&mut self) -> bool {
        let Some(index) = self.selected else {
            return true;
        };
        if !self.dirty {
            return true;
        }
        match self.vault.save(index) {
            Ok(()) => {
                self.dirty = false;
                self.last_write = Instant::now();
                self.status = format!("Saved {}", chrono::Local::now().format("%H:%M:%S"));
                self.status_error = false;
                // Update BM25/snippet for this page incrementally; the full
                // link/backlink/related pass waits for the debounce window.
                self.note_page_saved(index);
                self.bump_revision();
                true
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
                false
            }
        }
    }

    fn select_page(&mut self, index: usize) {
        if self.selected == Some(index) || index >= self.vault.capsules.len() {
            return;
        }
        if !self.save_selected() {
            return;
        }
        self.selected = Some(index);
        self.dirty = false;
        self.refresh_links();
    }

    fn new_page(&mut self, parent: Option<String>) {
        if !self.save_selected() {
            return;
        }
        match self.vault.create_page(parent) {
            Ok(index) => {
                self.selected = Some(index);
                self.dirty = false;
                self.status = "New page".to_string();
                self.status_error = false;
                self.refresh_links();
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
            }
        }
    }

    /// Create a page whose subject is already known — used when clicking a
    /// `[[link]]` that points at a page which does not exist yet.
    fn create_page_titled(&mut self, title: &str) {
        if !self.save_selected() {
            return;
        }
        match self.vault.create_page(None) {
            Ok(index) => {
                if let Some(capsule) = self.vault.capsules.get_mut(index) {
                    capsule.subject = title.trim().to_string();
                }
                self.selected = Some(index);
                self.dirty = true;
                self.status = t(self.locale, Key::PageCreated).to_string();
                self.status_error = false;
                self.save_selected();
                self.refresh_links();
                self.toast(t(self.locale, Key::PageCreated));
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
            }
        }
    }

    fn reload(&mut self) {
        if !self.save_selected() {
            return;
        }
        let selected_id = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone());
        self.vault.reload();
        self.bump_revision();
        self.refresh_locked_pages();
        self.selected = selected_id
            .and_then(|id| self.capsule_index_by_id(&id))
            .or_else(|| self.vault.selected_root());
        self.dirty = false;
        self.status = "Reloaded".to_string();
        self.status_error = false;
        self.last_write = Instant::now();
        self.refresh_links();
    }

    fn switch_to_vault(&mut self, dir: PathBuf) {
        let dir = vault::resolve_vault_path(dir);
        vault::set_active_vault_dir(&dir);
        self.vault = Vault::load(dir);
        self.bump_revision();
        self.refresh_locked_pages();
        self.selected = self.vault.selected_root();
        self.collapsed.clear();
        // #84: force the git status cache to re-probe the new vault folder.
        self.git_status_at = None;
        self.git_status_dir = None;

        // For project vaults: keep root open, collapse all child subfolders by default
        if vault::is_project_vault(&self.vault.dir) {
            let tree = vault::PageTree::build(&self.vault.capsules);
            for idx in 0..self.vault.capsules.len() {
                if !tree.children_of(Some(idx)).is_empty() && !tree.roots().contains(&idx) {
                    self.collapsed
                        .insert(self.vault.capsules[idx].message_id.clone());
                }
            }
        }

        self.search.clear();
        self.dirty = false;
        self.snapshot = None;
        self.history = history::HistoryStore::default();
        self.status = t(self.locale, Key::VaultOpened).to_string();
        self.status_error = false;
        self.last_write = Instant::now();
        self.watcher = watch::VaultWatch::start(&self.vault.dir);
        self.watcher_wake_attached = false;
        self.refresh_links();
    }

    /// Two-way merge between the vault and a folder another device mirrors
    /// (Dropbox, Nextcloud, Syncthing, a USB drive). A remembered folder
    /// syncs on a plain click; Shift (or the first run) opens the picker.
    fn sync_folder_action(&mut self, force_pick: bool) {
        let pick = self
            .ui_state
            .sync_dir
            .as_deref()
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .is_none()
            || force_pick;
        let dir = if pick {
            crate::util::dialog::FileDialog::new()
                .set_title(t(self.locale, Key::SyncFolderPick))
                .set_directory(&self.vault.dir)
                .pick_folder()
        } else {
            self.ui_state
                .sync_dir
                .as_deref()
                .map(PathBuf::from)
                .filter(|dir| dir.is_dir())
        };
        let Some(dir) = dir else {
            return;
        };
        if !self.save_selected() {
            return;
        }
        match crate::sync::sync_now(&self.vault.dir, &dir) {
            Ok((pushed, pulled)) => {
                self.ui_state.sync_dir = Some(dir.to_string_lossy().to_string());
                self.ui_state.save();
                if pushed + pulled == 0 {
                    self.toast(format!(
                        "{} ({})",
                        t(self.locale, Key::SyncUpToDate),
                        dir.display()
                    ));
                } else {
                    // Pulled pages are on disk now; bring the vault in and
                    // keep the current selection by message id.
                    let selected_id = self
                        .selected
                        .and_then(|index| self.vault.capsules.get(index))
                        .map(|capsule| capsule.message_id.clone());
                    self.vault.reload();
                    self.bump_revision();
                    self.selected = selected_id
                        .and_then(|id| self.capsule_index_by_id(&id))
                        .or_else(|| self.vault.selected_root());
                    self.dirty = false;
                    self.last_write = Instant::now();
                    self.refresh_links();
                    self.toast(format!(
                        "{}: +{} / −{} ({})",
                        t(self.locale, Key::SyncDone),
                        pushed,
                        pulled,
                        dir.display()
                    ));
                }
            }
            Err(err) => {
                self.status = format!("{}: {err}", t(self.locale, Key::SyncFailed));
                self.status_error = true;
            }
        }
    }

    fn open_vault_dialog(&mut self) {
        if !self.save_selected() {
            return;
        }
        if let Some(dir) = crate::util::dialog::FileDialog::new()
            .set_title("Choose a CapsuleCraft .eml vault folder")
            .set_directory(&self.vault.dir)
            .pick_folder()
        {
            self.switch_to_vault(dir);
        }
    }

    fn open_project_dialog(&mut self) {
        if !self.save_selected() {
            return;
        }
        let default_dir = vault::get_active_vault_dir();
        if let Some(folder) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::OpenProjectAsVault))
            .set_directory(&default_dir)
            .pick_folder()
        {
            let target = folder.join(".capsule");
            match project_parser::ingest_project(&folder, &target) {
                Ok(summary) => {
                    self.switch_to_vault(target);
                    self.project.invalidate();
                    self.toast_project_sync(&summary);
                }
                Err(err) => {
                    self.toast(format!("{}: {err}", t(self.locale, Key::ProjectIndexError)));
                }
            }
        }
    }

    fn toast_project_sync(&mut self, summary: &project_parser::IngestSummary) {
        self.toast(format!(
            "{} {}: {} {} ({} / {}, {} / {})",
            t(self.locale, Key::ProjectSyncDone),
            summary.project_name,
            summary.modules_count,
            t(self.locale, Key::ProjectModulesWord),
            summary.capsules_updated,
            t(self.locale, Key::ProjectUpdatedWord),
            summary.capsules_removed,
            t(self.locale, Key::ProjectRemovedWord),
        ));
    }

    fn ingest_current_project(&mut self) {
        let root = self.vault.dir.parent().unwrap_or(&self.vault.dir);
        let target = if vault::is_project_vault(&self.vault.dir) {
            self.vault.dir.clone()
        } else {
            root.join(".capsule")
        };
        match project_parser::ingest_project(root, &target) {
            Ok(summary) => {
                self.switch_to_vault(target);
                self.project.invalidate();
                self.toast_project_sync(&summary);
            }
            Err(err) => {
                self.toast(format!("{}: {err}", t(self.locale, Key::ProjectSyncError)));
            }
        }
    }

    /// Runs the project vault verifier on the active vault and opens the
    /// report modal. A project vault is already `.capsule`; a plain vault is
    /// checked for its `.capsule` subfolder (the verifier reports a clear
    /// error when none exists).
    fn verify_vault_integrity(&mut self) {
        let target = self.vault.dir.clone();
        let result = project_verify::verify_project_vault(&target);
        if let Err(err) = &result {
            self.toast(err.clone());
        }
        self.verify_report = Some(result);
        self.show_verify_modal = true;
    }

    /// Open the static wiki export modal with the built-in defaults: the
    /// site title falls back to "CapsuleCraft Wiki", the Paper theme, and an
    /// output folder next to the vault (`CapsuleCraft-site`).
    fn open_site_export_modal(&mut self) {
        self.show_site_export = true;
        self.site_export_error = None;
        self.site_export_title = "CapsuleCraft Wiki".to_string();
        self.site_export_theme = site_export::SiteTheme::Paper;
        if self.site_export_dir.trim().is_empty() {
            let default_dir = self
                .vault
                .dir
                .parent()
                .unwrap_or(&self.vault.dir)
                .join("CapsuleCraft-site");
            self.site_export_dir = default_dir.to_string_lossy().to_string();
        }
    }

    /// Validate the modal fields and run the static wiki export. Success closes
    /// the modal and reports the page/file counts in the toast; failure keeps
    /// the modal open with the error shown inline.
    fn run_site_export(&mut self) {
        let dir_text = self.site_export_dir.trim().to_string();
        if dir_text.is_empty() {
            self.site_export_error =
                Some(t(self.locale, Key::SiteExportFolderRequired).to_string());
            return;
        }
        if !self.save_selected() {
            return;
        }
        let title_text = self.site_export_title.trim();
        let title = if title_text.is_empty() {
            "CapsuleCraft Wiki".to_string()
        } else {
            title_text.to_string()
        };
        let options = site_export::SiteOptions {
            title,
            theme: self.site_export_theme,
        };
        match site_export::export_site(&self.vault.capsules, Path::new(&dir_text), &options) {
            Ok(summary) => {
                self.site_export_error = None;
                self.show_site_export = false;
                self.toast(format!(
                    "{} · {} / {}",
                    t(self.locale, Key::SiteExported),
                    summary.pages,
                    summary.files
                ));
            }
            Err(err) => {
                self.site_export_error = Some(err);
            }
        }
    }

    /// Keep the undo baseline in sync with whatever page is selected.
    fn sync_snapshot(&mut self) {
        let Some(index) = self.selected else {
            self.snapshot = None;
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let id = capsule.message_id.clone();
        if self
            .snapshot
            .as_ref()
            .map(|(snapshot_id, _)| snapshot_id != &id)
            .unwrap_or(true)
        {
            self.snapshot = Some((id, PageSnapshot::of(capsule)));
        }
    }

    /// Push the pre-edit state onto the page's undo stack, then re-baseline.
    fn record_change(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let id = capsule.message_id.clone();
        let current = PageSnapshot::of(capsule);
        if let Some((snapshot_id, previous)) = &self.snapshot {
            if snapshot_id == &id && !same_snapshot(previous, &current) {
                self.history
                    .maybe_push(&id, snapshot_to_string(previous), now_millis());
            }
        }
        self.snapshot = Some((id, current));
        self.mark_dirty();
    }

    fn undo(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(id) = self.vault.capsules.get(index).map(|c| c.message_id.clone()) else {
            return;
        };
        let current = match self.vault.capsules.get(index) {
            Some(capsule) => snapshot_to_string(&PageSnapshot::of(capsule)),
            None => return,
        };
        let previous = self.history.undo(&id, &current);
        let Some(previous) = previous else {
            self.toast(t(self.locale, Key::UndoEmpty));
            return;
        };
        let Some(snapshot) = snapshot_from_string(&previous) else {
            self.toast(t(self.locale, Key::UndoEmpty));
            return;
        };
        if let Some(capsule) = self.vault.capsules.get_mut(index) {
            snapshot.restore(capsule);
        } else {
            return;
        }
        self.snapshot = Some((id, snapshot));
        self.mark_dirty();
        self.toast(t(self.locale, Key::Undone));
    }

    fn redo(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(id) = self.vault.capsules.get(index).map(|c| c.message_id.clone()) else {
            return;
        };
        let current = match self.vault.capsules.get(index) {
            Some(capsule) => snapshot_to_string(&PageSnapshot::of(capsule)),
            None => return,
        };
        let next = self.history.redo(&id, &current);
        let Some(next) = next else {
            self.toast(t(self.locale, Key::RedoEmpty));
            return;
        };
        let Some(snapshot) = snapshot_from_string(&next) else {
            self.toast(t(self.locale, Key::RedoEmpty));
            return;
        };
        if let Some(capsule) = self.vault.capsules.get_mut(index) {
            snapshot.restore(capsule);
        } else {
            return;
        }
        self.snapshot = Some((id, snapshot));
        self.mark_dirty();
        self.toast(t(self.locale, Key::Redone));
    }

    /// Palette: encrypt the selected capsule into an armored `.eml.asc`
    /// (roadmap: OpenPGP capsule encryption, fully offline via rPGP).
    fn begin_encrypt_capsule(&mut self) {
        if !self.save_selected() {
            return;
        }
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let file_name = capsule.file_name.clone();
        self.encrypt
            .open(modals::EncryptMode::Encrypt { file_name });
    }

    /// Called after the passphrase modal confirms in encrypt mode.
    fn finish_encrypt_capsule(&mut self, file_name: &str, passphrase: &str) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let armored = match crypto::encrypt_to_armored(capsule.export_eml().as_bytes(), passphrase)
        {
            Ok(text) => text,
            Err(err) => {
                self.status = err.to_string();
                self.status_error = true;
                return;
            }
        };
        let stem = file_name.trim_end_matches(".eml").trim_end_matches(".EML");
        let default_name = format!("{stem}.eml.asc");
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::EncryptCapsuleCmd))
            .set_file_name(&default_name)
            .add_filter("PGP armored message", &["asc"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, armored) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("capsule.eml.asc");
                self.toast(format!("{}: {name}", t(self.locale, Key::EncryptedDone)));
            }
            Err(err) => {
                self.status = err.to_string();
                self.status_error = true;
            }
        }
    }

    /// Palette: lock the selected page inside the vault.
    fn begin_lock_page(&mut self) {
        if let Some(index) = self.selected {
            self.begin_lock_page_at(index);
        }
    }

    /// Context menu / palette: open the passphrase modal for one page.
    fn begin_lock_page_at(&mut self, index: usize) {
        if !self.save_selected() {
            return;
        }
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let file_name = capsule.file_name.clone();
        self.encrypt.open(modals::EncryptMode::Lock { file_name });
    }

    /// Write `<page>.eml.asc` into the vault, prove it decrypts with the
    /// passphrase, and only then remove the plaintext .eml. Any failure
    /// leaves the page exactly as it was.
    fn finish_lock_page(&mut self, file_name: &str, passphrase: &str) {
        if !self.save_selected() {
            return;
        }
        let Some(index) = self
            .vault
            .capsules
            .iter()
            .position(|capsule| capsule.file_name == file_name)
        else {
            return;
        };
        let message_id = self.vault.capsules[index].message_id.clone();
        // Encrypt the bytes on disk (not a re-rendered capsule) so the
        // locked copy is exactly the file the user had.
        let plain = match std::fs::read(self.vault.dir.join(file_name)) {
            Ok(bytes) => bytes,
            Err(_) => self.vault.capsules[index].export_eml().into_bytes(),
        };
        let locked = (|| -> Result<PathBuf, String> {
            let armored = crypto::encrypt_to_armored(&plain, passphrase)
                .map_err(|e| e.to_string())?;
            // Roundtrip proof before anything is deleted.
            let back = crypto::decrypt_from_armored(&armored, passphrase)
                .map_err(|e| e.to_string())?;
            if back != plain {
                return Err("roundtrip mismatch".into());
            }
            let target = unique_path(&self.vault.dir, &capture::locked_name(file_name));
            std::fs::write(&target, armored).map_err(|e| e.to_string())?;
            Ok(target)
        })();
        match locked {
            Ok(target) => {
                let plain_path = self.vault.dir.join(file_name);
                if std::fs::remove_file(&plain_path).is_ok() {
                    self.history.forget(&message_id);
                    self.snapshot = None;
                    self.dirty = false;
                    self.vault.reload();
                    self.bump_revision();
                    self.refresh_locked_pages();
                    self.selected = self.vault.selected_root();
                    self.refresh_links();
                    let name = target
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("page.eml.asc");
                    self.toast(format!("{}: {name}", t(self.locale, Key::PageLocked)));
                } else {
                    let _ = std::fs::remove_file(&target);
                    self.toast(t(self.locale, Key::LockFailed));
                }
            }
            Err(err) => {
                let msg = t(self.locale, Key::EncryptFailed).replace("{err}", &err);
                self.toast(msg);
            }
        }
    }

    /// Palette: encrypt every plaintext page in the vault with one passphrase.
    fn begin_encrypt_all_pages(&mut self) {
        if !self.save_selected() {
            return;
        }
        let count = self.vault.capsules.len();
        if count == 0 {
            self.toast(t(self.locale, Key::EncryptAllNone));
            return;
        }
        self.encrypt.open(modals::EncryptMode::LockAll { count });
    }

    /// Encrypt every `.eml` page in the vault: each page is encrypted, proven
    /// by a decrypt roundtrip, written as `.eml.asc`, and only then its
    /// plaintext removed. A per-page failure leaves that page untouched.
    fn finish_encrypt_all_pages(&mut self, passphrase: &str) {
        if !self.save_selected() {
            return;
        }
        let file_names: Vec<String> = self
            .vault
            .capsules
            .iter()
            .map(|capsule| capsule.file_name.clone())
            .collect();
        let mut ok = 0usize;
        let mut fail = 0usize;
        for file_name in &file_names {
            let plain = match std::fs::read(self.vault.dir.join(file_name)) {
                Ok(bytes) => bytes,
                Err(_) => self
                    .vault
                    .capsules
                    .iter()
                    .find(|capsule| &capsule.file_name == file_name)
                    .map(|capsule| capsule.export_eml().into_bytes())
                    .unwrap_or_default(),
            };
            let result = (|| -> Result<PathBuf, String> {
                if plain.is_empty() {
                    return Err("empty file".into());
                }
                let armored = crypto::encrypt_to_armored(&plain, passphrase)
                    .map_err(|e| e.to_string())?;
                let back = crypto::decrypt_from_armored(&armored, passphrase)
                    .map_err(|e| e.to_string())?;
                if back != plain {
                    return Err("roundtrip mismatch".into());
                }
                let target =
                    unique_path(&self.vault.dir, &capture::locked_name(file_name));
                std::fs::write(&target, armored).map_err(|e| e.to_string())?;
                Ok(target)
            })();
            match result {
                Ok(target) => {
                    if std::fs::remove_file(self.vault.dir.join(file_name)).is_ok() {
                        ok += 1;
                    } else {
                        let _ = std::fs::remove_file(&target);
                        fail += 1;
                    }
                }
                Err(_) => fail += 1,
            }
        }
        if ok > 0 {
            self.history = history::HistoryStore::default();
            self.vault.reload();
            self.bump_revision();
            self.refresh_locked_pages();
            self.selected = self.vault.selected_root();
            self.snapshot = None;
            self.dirty = false;
            self.refresh_links();
        }
        let msg = if ok > 0 && fail == 0 {
            t(self.locale, Key::EncryptAllDone).replace("{n}", &ok.to_string())
        } else if ok > 0 {
            t(self.locale, Key::EncryptAllPartial)
                .replace("{ok}", &ok.to_string())
                .replace("{fail}", &fail.to_string())
        } else if fail > 0 {
            t(self.locale, Key::EncryptAllPartial)
                .replace("{ok}", &ok.to_string())
                .replace("{fail}", &fail.to_string())
        } else {
            t(self.locale, Key::EncryptAllNone).to_string()
        };
        self.toast(msg);
    }

    /// Open the decrypt modal for a known `.eml.asc` path (context menu,
    /// locked-page click, dropped file).
    fn begin_unlock_path(&mut self, path: PathBuf) {
        if !self.save_selected() {
            return;
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("capsule.eml.asc")
            .to_string();
        self.pending_decrypt_path = Some(path);
        self.encrypt
            .open(modals::EncryptMode::Decrypt { file_name });
    }

    /// Palette: pick an `.eml.asc`, then ask for the passphrase.
    fn begin_decrypt_asc(&mut self) {
        if !self.save_selected() {
            return;
        }
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::DecryptEmlCmd))
            .set_directory(&self.vault.dir)
            .add_filter("PGP armored message", &["asc"])
            .pick_file()
        else {
            return;
        };
        self.begin_unlock_path(path);
    }

    /// Called after the passphrase modal confirms in decrypt mode. A wrong
    /// passphrase reopens the modal with an error instead of giving up.
    fn finish_decrypt_asc(&mut self, file_name: &str, passphrase: &str) {
        let Some(path) = self.pending_decrypt_path.clone() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.status = t(self.locale, Key::CryptoFailed).to_string();
            self.status_error = true;
            return;
        };
        match crypto::decrypt_from_armored(&text, passphrase) {
            Ok(eml_bytes) => {
                let target = unique_path(&self.vault.dir, &capture::unlocked_name(file_name));
                match std::fs::write(&target, &eml_bytes) {
                    Ok(()) => {
                        // Unlocking a page locked inside this vault moves it
                        // back: the .asc goes away once the .eml is written.
                        // Subfolders count too, not just the vault root.
                        if path.starts_with(&self.vault.dir) {
                            let _ = std::fs::remove_file(&path);
                        }
                        self.pending_decrypt_path = None;
                        self.reload();
                        self.toast(t(self.locale, Key::DecryptDone));
                    }
                    Err(err) => {
                        self.status = err.to_string();
                        self.status_error = true;
                    }
                }
            }
            Err(_) => {
                // Keep the picked file and reopen the modal for another try.
                self.encrypt.open(modals::EncryptMode::Decrypt {
                    file_name: file_name.to_string(),
                });
                self.encrypt.error = Some(t(self.locale, Key::CryptoFailed).to_string());
            }
        }
    }

    fn export_page(&mut self) {
        if let Some(index) = self.selected {
            self.export_page_at(index);
        }
    }

    fn export_page_at(&mut self, index: usize) {
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ExportEml))
            .set_file_name(&capsule.file_name)
            .add_filter("email", &["eml"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(path, capsule.export_eml()) {
            Ok(()) => self.toast(t(self.locale, Key::ExportEml)),
            Err(err) => {
                self.status = err.to_string();
                self.status_error = true;
            }
        }
    }

    /// C6 bulk export: write every selected page's `.eml` into one folder.
    fn export_pages_to_folder(&mut self, indices: &[usize]) {
        let Some(dir) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ContextExport))
            .set_directory(&self.vault.dir)
            .pick_folder()
        else {
            return;
        };
        let mut written = 0usize;
        for &index in indices {
            let Some(capsule) = self.vault.capsules.get(index) else {
                continue;
            };
            if std::fs::write(dir.join(&capsule.file_name), capsule.export_eml()).is_ok() {
                written += 1;
            }
        }
        self.toast(format!(
            "{} · {} .eml",
            t(self.locale, Key::PagesExported),
            written
        ));
    }

    /// Wave 6 (C8): selected page id, if any.
    fn selected_page_message_id(&self) -> Option<String> {
        self.selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone())
    }

    /// Reload the current vault after an external mutation (bundle import,
    /// cross-vault move/copy). Crucially this never calls `save_selected`:
    /// the in-memory selection may name a page that was just moved out, and
    /// saving it would recreate the file in the source vault.
    fn reload_after_external_change(&mut self, keep_id: Option<String>) {
        self.dirty = false;
        self.vault.reload();
        self.bump_revision();
        self.edited_cache = None;
        self.selected = keep_id
            .and_then(|id| self.capsule_index_by_id(&id))
            .or_else(|| self.vault.selected_root());
        self.multi_selected.prune(&self.vault.capsules);
        self.refresh_links();
    }

    fn move_or_copy_selected_to_vault_dialog(&mut self, copy: bool) {
        if self.selected_page_message_id().is_none() {
            self.toast(t(self.locale, Key::NoPageSelected));
            return;
        }
        let title_key = if copy {
            Key::CommandCopyPageToVault
        } else {
            Key::CommandMovePageToVault
        };
        let Some(dest) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, title_key))
            .set_directory(&self.vault.dir)
            .pick_folder()
        else {
            return;
        };
        let result = if copy {
            self.copy_selected_page_to_dir(&dest)
        } else {
            self.move_selected_page_to_dir(&dest)
        };
        match result {
            Ok(pages) => {
                let done = if copy { Key::BundleCopied } else { Key::BundleMoved };
                let msg = format!("{}: {}", t(self.locale, done), pages);
                self.toast(msg);
            }
            Err(err) => {
                let msg = format!("{}: {err}", t(self.locale, Key::BundleFailed));
                self.toast(msg);
            }
        }
    }

    fn copy_selected_page_to_dir(&mut self, dest: &std::path::Path) -> Result<usize, String> {
        if !self.save_selected() {
            return Err("could not save the open page".to_string());
        }
        let id = self
            .selected_page_message_id()
            .ok_or_else(|| "no page selected".to_string())?;
        let report = crate::page_bundle::copy_subtree(&self.vault.dir, &id, dest)?;
        let pages = report.pages.len();
        self.reload_after_external_change(Some(id));
        Ok(pages)
    }

    fn move_selected_page_to_dir(&mut self, dest: &std::path::Path) -> Result<usize, String> {
        if !self.save_selected() {
            return Err("could not save the open page".to_string());
        }
        let id = self
            .selected_page_message_id()
            .ok_or_else(|| "no page selected".to_string())?;
        let report = crate::page_bundle::move_subtree(&self.vault.dir, &id, dest)?;
        let pages = report.pages.len();
        self.reload_after_external_change(None);
        Ok(pages)
    }

    fn export_selected_bundle_to(&mut self, zip: &std::path::Path) -> Result<usize, String> {
        if !self.save_selected() {
            return Err("could not save the open page".to_string());
        }
        let id = self
            .selected_page_message_id()
            .ok_or_else(|| "no page selected".to_string())?;
        let report = crate::page_bundle::export_bundle(&self.vault.dir, &id, zip)?;
        Ok(report.pages)
    }

    fn import_bundle_from_path(&mut self, zip: &std::path::Path) -> Result<usize, String> {
        if !self.save_selected() {
            return Err("could not save the open page".to_string());
        }
        let keep = self.selected_page_message_id();
        let report = crate::page_bundle::import_bundle(zip, &self.vault.dir)?;
        self.reload_after_external_change(keep);
        Ok(report.pages_imported)
    }

    fn export_selected_bundle_dialog(&mut self) {
        let Some(index) = self.selected else {
            self.toast(t(self.locale, Key::NoPageSelected));
            return;
        };
        let stem = self
            .vault
            .capsules
            .get(index)
            .map(|capsule| capsule.subject.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "capsule-bundle".to_string());
        let safe: String = stem
            .chars()
            .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') { c } else { '_' })
            .collect();
        let default_name = format!("{}.zip", safe.trim().replace(' ', "_"));
        let Some(zip) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::CommandExportPageBundle))
            .set_directory(&self.vault.dir)
            .set_file_name(&default_name)
            .add_filter("zip", &["zip"])
            .save_file()
        else {
            return;
        };
        match self.export_selected_bundle_to(&zip) {
            Ok(pages) => {
                let msg = format!("{}: {}", t(self.locale, Key::BundleExported), pages);
                self.toast(msg);
            }
            Err(err) => {
                let msg = format!("{}: {err}", t(self.locale, Key::BundleFailed));
                self.toast(msg);
            }
        }
    }

    fn import_bundle_dialog(&mut self) {
        let Some(zip) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::CommandImportPageBundle))
            .set_directory(&self.vault.dir)
            .add_filter("zip", &["zip"])
            .pick_file()
        else {
            return;
        };
        match self.import_bundle_from_path(&zip) {
            Ok(pages) => {
                let msg = format!("{}: {}", t(self.locale, Key::BundleImported), pages);
                self.toast(msg);
            }
            Err(err) => {
                let msg = format!("{}: {err}", t(self.locale, Key::BundleFailed));
                self.toast(msg);
            }
        }
    }

    /// Wave 6 (B5): turn the open page into a Templates-folder page.
    fn save_selected_page_as_template(&mut self) -> Result<String, String> {
        if !self.save_selected() {
            return Err("could not save the open page".to_string());
        }
        let index = self
            .selected
            .ok_or_else(|| "no page selected".to_string())?;
        let (name, blocks) = {
            let capsule = self
                .vault
                .capsules
                .get(index)
                .ok_or_else(|| "no page selected".to_string())?;
            (capsule.subject.trim().to_string(), capsule.blocks.clone())
        };
        let template = crate::templates::save_template(&mut self.vault, &name, &blocks)?;
        self.bump_revision();
        self.refresh_saved_views();
        Ok(template.name)
    }

    fn save_selected_as_template_action(&mut self) {
        match self.save_selected_page_as_template() {
            Ok(name) => {
                let msg = format!("{}: {}", t(self.locale, Key::TemplateSaved), name);
                self.toast(msg);
            }
            Err(err) => {
                let msg = format!("{}: {err}", t(self.locale, Key::TemplateSaveFailed));
                self.toast(msg);
            }
        }
    }

    fn new_page_from_user_template(&mut self, index: usize) {
        if !self.save_selected() {
            return;
        }
        let templates = crate::templates::list_templates(&self.vault);
        let Some(template) = templates.get(index).cloned() else {
            return;
        };
        match crate::templates::instantiate_template(&mut self.vault, &template, None) {
            Ok(page_index) => {
                self.bump_revision();
                self.selected = Some(page_index);
                self.dirty = false;
                self.view = View::Page;
                self.multi_selected.clear();
                self.edited_cache = None;
                self.refresh_links();
                self.toast(t(self.locale, Key::TemplatePageCreated));
            }
            Err(err) => {
                let msg = format!("{}: {err}", t(self.locale, Key::TemplateCreateFailed));
                self.toast(msg);
            }
        }
    }

    /// Wave 6 (B9) + #84: `git add -A && git commit` of the vault. Uses the
    /// sync engine's identity fallback so a fresh vault without `user.name` /
    /// `user.email` still commits instead of failing.
    fn commit_vault_action(&mut self) {
        if !self.save_selected() {
            return;
        }
        match crate::git_sync::commit_only(&self.vault.dir, None) {
            Ok(result) if result.committed => {
                let hash = result.commit_hash.unwrap_or_default();
                let msg = format!("{} · {}", t(self.locale, Key::CommitDone), hash);
                self.toast(msg);
            }
            Ok(_) => self.toast(t(self.locale, Key::CommitNoChanges)),
            Err(err) => {
                let msg = format!("{}: {err}", t(self.locale, Key::CommitFailed));
                self.toast(msg);
            }
        }
        self.refresh_git_status(true);
    }

    /// Refresh the cached offline git status (TTL 5 s, or immediately when
    /// `force` is set / the vault folder changed).
    fn refresh_git_status(&mut self, force: bool) {
        const TTL: Duration = Duration::from_secs(5);
        let changed_dir = self.git_status_dir.as_deref() != Some(self.vault.dir.as_path());
        let stale = force
            || changed_dir
            || self
                .git_status_at
                .map_or(true, |at| at.elapsed() >= TTL);
        if !stale {
            return;
        }
        self.git_status = crate::git_sync::sync_status(&self.vault.dir);
        self.git_status_at = Some(Instant::now());
        self.git_status_dir = Some(self.vault.dir.clone());
    }

    /// Open the git sync / remote setup modal.
    fn open_git_sync_modal(&mut self) {
        self.refresh_git_status(true);
        self.git_modal = modals::GitSyncModalState::default();
        self.git_modal.remote_input = self.git_status.remote_url.clone();
        self.show_git_modal = true;
    }

    /// #84: one-click sync — save the open page, then commit → fetch → merge
    /// → push. Conflicts abort the merge and keep local commits; a missing
    /// remote opens the modal instead of failing silently.
    fn git_sync_action(&mut self) {
        self.git_sync_action_with_remote(None);
    }

    fn git_sync_action_with_remote(&mut self, remote: Option<String>) {
        if !self.save_selected() {
            return;
        }
        match crate::git_sync::sync_vault(&self.vault.dir, remote.as_deref(), None) {
            Ok(outcome) => {
                let msg = if outcome.message.is_empty() {
                    t(self.locale, Key::GitSyncDone).to_string()
                } else {
                    format!("{} · {}", t(self.locale, Key::GitSyncDone), outcome.message)
                };
                self.toast(msg);
            }
            Err(crate::git_sync::SyncError::NeedsRemote) => {
                self.open_git_sync_modal();
                let msg = t(self.locale, Key::GitSyncNeedsRemote).to_string();
                self.git_modal.error = Some(msg.clone());
                self.toast(msg);
            }
            Err(crate::git_sync::SyncError::Conflict(files)) => {
                let msg = if files.is_empty() {
                    t(self.locale, Key::GitSyncConflict).to_string()
                } else {
                    format!("{}: {}", t(self.locale, Key::GitSyncConflict), files.join(", "))
                };
                self.toast(msg);
            }
            Err(crate::git_sync::SyncError::Git(err)) => {
                let msg = format!("{}: {err}", t(self.locale, Key::GitSyncFailed));
                self.toast(msg);
            }
        }
        self.refresh_git_status(true);
    }

    /// Export the selected page as Markdown — for pasting into a README, a
    /// ticket or a chat without dragging the block model along.
    fn export_markdown(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };
        let stem = capsule
            .file_name
            .trim_end_matches(".eml")
            .trim_end_matches(".EML");
        let default_name = format!("{stem}.md");
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ExportMarkdown))
            .set_file_name(&default_name)
            .add_filter("markdown", &["md"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(path, export::page_markdown(capsule)) {
            Ok(()) => self.toast(t(self.locale, Key::ExportMarkdown)),
            Err(err) => {
                self.status = err.to_string();
                self.status_error = true;
            }
        }
    }

    fn export_vault(&mut self) {
        if !self.save_selected() {
            return;
        }
        let Some(dir) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ExportVault))
            .set_directory(&self.vault.dir)
            .pick_folder()
        else {
            return;
        };
        let mut written = 0usize;
        for capsule in &self.vault.capsules {
            let path = dir.join(&capsule.file_name);
            if std::fs::write(path, capsule.export_eml()).is_ok() {
                written += 1;
            }
        }
        self.toast(format!(
            "{} · {} .eml",
            t(self.locale, Key::VaultExported),
            written
        ));
    }

    fn import_eml(&mut self) {
        if !self.save_selected() {
            return;
        }
        let Some(paths) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ImportEml))
            .add_filter("email", &["eml"])
            .pick_files()
        else {
            return;
        };
        self.import_paths(paths, None);
    }

    fn import_obsidian_dialog(&mut self) {
        if !self.save_selected() {
            return;
        }
        let Some(folder) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ImportObsidianTitle))
            .pick_folder()
        else {
            return;
        };
        match importers::obsidian::import_obsidian_vault(&folder, &self.vault.dir) {
            Ok(summary) => {
                self.reload();
                self.toast(format!(
                    "{} · {} .eml{}",
                    t(self.locale, Key::ObsidianImportSummary),
                    summary.imported_pages + summary.created_folders,
                    if summary.imported_attachments > 0 {
                        format!(
                            " · {} {}",
                            summary.imported_attachments,
                            t(self.locale, Key::Attachment)
                        )
                    } else {
                        String::new()
                    }
                ));
            }
            Err(err) => {
                self.toast(format!("Import error: {err}"));
            }
        }
    }

    /// Issue #77: one "Import document…" picker. Sniffs the extension and
    /// inserts the right block into the currently open page:
    /// PDF → pdf_embed (+ attachment), drawio → drawio (inline XML),
    /// CSV → data table (+ attachment), XLSX → one table per sheet,
    /// DOCX → native blocks, Markdown → blocks. The original file stays in
    /// `capsule.attachments` untouched (zero-database promise: the .eml still
    /// carries the bytes; the blocks are a native, editable expansion).
    fn import_document_dialog(&mut self) {
        if self.selected.is_none() {
            self.toast(t(self.locale, Key::NoPageForImport));
            return;
        }
        if !self.save_selected() {
            return;
        }
        let Some(path) = crate::util::dialog::FileDialog::new()
            .set_title(t(self.locale, Key::ImportDocumentTitle))
            .add_filter(
                t(self.locale, Key::CommandImportDocHint),
                &["pdf", "drawio", "docx", "pptx", "odt", "xlsx", "xls", "xlsb", "ods", "csv", "md", "markdown", "html", "htm"],
            )
            .pick_file()
        else {
            return;
        };
        let Ok(metadata) = std::fs::metadata(&path) else {
            self.toast(t(self.locale, Key::ImportDocFailed));
            return;
        };
        // Guard before reading: a huge file would be read whole and
        // base64-encoded (2.5× memory). 32 MiB covers real notes, decks
        // and PDFs without letting a stray archive freeze the app.
        if metadata.len() > 32 * 1024 * 1024 {
            self.toast(format!(
                "{}: file is larger than 32 MiB",
                t(self.locale, Key::ImportDocFailed)
            ));
            return;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            self.toast(t(self.locale, Key::ImportDocFailed));
            return;
        };
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document")
            .to_string();
        match self.insert_document(&name, &bytes) {
            Ok(()) => {
                self.save_selected();
                self.toast(t(self.locale, Key::ImportDocInserted));
            }
            Err(err) => self.toast(format!("{}: {err}", t(self.locale, Key::ImportDocFailed))),
        }
    }

    /// Expand one picked file into blocks on the open page (shared by the
    /// palette command). Returns a human-readable error on failure.
    fn insert_document(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        use crate::importers::office::{document_kind, DocumentKind};
        use base64::Engine as _;
        let locale = self.locale;
        let cid = format!(
            "{}@capsuleos",
            views::document_view::sanitize_cid(name)
        );
        let mime = views::document_view::guess_mime(name);
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        let source_attachment = |name: &str, cid: &str, mime: &str, bytes: &[u8]| {
            crate::mime::Attachment {
                name: name.to_string(),
                cid: cid.to_string(),
                mime_type: mime.to_string(),
                content: String::new(),
                size_bytes: bytes.len(),
                raw_b64: Some(b64.clone()),
            }
        };
        let mut new_blocks: Vec<Value> = Vec::new();
        let mut new_attachments: Vec<crate::mime::Attachment> = Vec::new();
        let mut replace_imported = false;
        match document_kind(name) {
            DocumentKind::Pdf => {
                let mut block = blocks::BlockKind::Pdf.block(locale);
                block["data"]["cid"] = json!(format!("cid:{cid}"));
                new_attachments.push(source_attachment(name, &cid, "application/pdf", bytes));
                new_blocks.push(block);
            }
            DocumentKind::Drawio => {
                let xml = blocks::drawio::decode_drawio_file(bytes)?;
                let mut block = blocks::BlockKind::Drawio.block(locale);
                block["data"]["content"] = json!(xml);
                block["data"]["source_name"] = json!(name);
                new_blocks.push(block);
            }
            DocumentKind::Csv => {
                let mut block = blocks::BlockKind::Grid.block(locale);
                block["data"]["source_cid"] = json!(format!("cid:{cid}"));
                let mut attachment = source_attachment(name, &cid, "text/csv", bytes);
                // CSV stays readable text in the MIME part, like a picked file.
                attachment.content = String::from_utf8_lossy(bytes).to_string();
                new_attachments.push(attachment);
                new_blocks.push(block);
            }
            DocumentKind::Xlsx => {
                new_attachments.push(source_attachment(
                    name,
                    &cid,
                    &mime,
                    bytes,
                ));
                let outcome = importers::office::xlsx_to_blocks(bytes, &cid)?;
                new_attachments.extend(outcome.attachments);
                new_blocks = outcome.blocks;
                replace_imported = true;
            }
            DocumentKind::Docx => {
                new_attachments.push(source_attachment(
                    name,
                    &cid,
                    &mime,
                    bytes,
                ));
                let outcome = importers::office::docx_to_blocks(bytes, &cid)?;
                new_attachments.extend(outcome.attachments);
                new_blocks = outcome.blocks;
                replace_imported = true;
            }
            DocumentKind::Pptx => {
                new_attachments.push(source_attachment(
                    name,
                    &cid,
                    &mime,
                    bytes,
                ));
                let outcome = importers::office::pptx_to_blocks(bytes, &cid)?;
                new_attachments.extend(outcome.attachments);
                new_blocks = outcome.blocks;
                replace_imported = true;
            }
            DocumentKind::Odt => {
                new_attachments.push(source_attachment(
                    name,
                    &cid,
                    &mime,
                    bytes,
                ));
                let outcome = importers::office::odt_to_blocks(bytes, &cid)?;
                new_attachments.extend(outcome.attachments);
                new_blocks = outcome.blocks;
                replace_imported = true;
            }
            DocumentKind::Markdown => {
                let text = String::from_utf8_lossy(bytes);
                new_blocks = importers::obsidian::parse_markdown_to_blocks(&text);
            }
            DocumentKind::Html => {
                // Issue #80 phase 2: a saved HTML page becomes native blocks
                // (headings, paragraphs with Markdown inline formatting,
                // callouts, lists/tasks, rules; tables flattened).
                let html = String::from_utf8_lossy(bytes);
                let converted = html_import_blocks(&html, &cid, locale);
                if converted.is_empty() {
                    return Err("document has no readable content".to_string());
                }
                let mut attachment = source_attachment(name, &cid, &mime, bytes);
                // HTML is text: keep the source readable in the MIME part,
                // like CSV, while raw_b64 still preserves the exact bytes.
                attachment.content = html.to_string();
                new_attachments.push(attachment);
                new_blocks = converted;
                replace_imported = true;
            }
            DocumentKind::Unknown => {
                return Err(t(locale, Key::ImportDocUnsupported).to_string());
            }
        }
        if new_blocks.is_empty() {
            // Nothing readable in the document: fail BEFORE touching the page,
            // so a re-import of an empty file never deletes earlier blocks.
            return Err("document has no readable content".to_string());
        }
        let Some(index) = self.selected else {
            return Err(t(locale, Key::NoPageForImport).to_string());
        };
        let Some(capsule) = self.vault.capsules.get_mut(index) else {
            return Err(t(locale, Key::NoPageForImport).to_string());
        };
        if replace_imported {
            // Re-importing the same file replaces its previous expansion
            // instead of duplicating it: imported blocks carry source_cid +
            // imported_from.
            capsule.blocks.retain(|block| {
                let data = block.get("data");
                let from_import = data
                    .and_then(|d| d.get("imported_from"))
                    .and_then(Value::as_str)
                    .is_some();
                let same_source = data
                    .and_then(|d| d.get("source_cid"))
                    .and_then(Value::as_str)
                    == Some(cid.as_str());
                !(from_import && same_source)
            });
        }
        capsule.blocks.extend(new_blocks);
        for attachment in new_attachments {
            match capsule
                .attachments
                .iter_mut()
                .find(|existing| existing.cid == attachment.cid)
            {
                Some(existing) => *existing = attachment,
                None => capsule.attachments.push(attachment),
            }
        }
        // The original file may have replaced an attachment in place (same
        // cid, new bytes): drop cached parsed documents/textures for it.
        crate::pdf::invalidate_doc(&cid);
        Ok(())
    }

    /// Expand an office attachment already in the page (.docx/.xlsx) into
    /// native blocks. The attachment itself stays untouched.
    fn import_office_attachment(&mut self, name: &str, cid: &str, bytes: &[u8]) {
        use crate::importers::office::{document_kind, DocumentKind};
        if !self.save_selected() {
            return;
        }
        let outcome = match document_kind(name) {
            DocumentKind::Docx => importers::office::docx_to_blocks(bytes, cid),
            DocumentKind::Xlsx => importers::office::xlsx_to_blocks(bytes, cid),
            DocumentKind::Pptx => importers::office::pptx_to_blocks(bytes, cid),
            DocumentKind::Odt => importers::office::odt_to_blocks(bytes, cid),
            DocumentKind::Html => {
                let html = String::from_utf8_lossy(bytes);
                Ok(importers::office::OfficeImport {
                    blocks: html_import_blocks(&html, cid, self.locale),
                    attachments: Vec::new(),
                })
            }
            _ => return,
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(err) => {
                self.toast(format!("{}: {err}", t(self.locale, Key::ImportDocFailed)));
                return;
            }
        };
        if outcome.blocks.is_empty() {
            // An empty document must not wipe an earlier import of the same
            // attachment: fail before the retain below touches the page.
            self.toast(format!(
                "{}: document has no readable content",
                t(self.locale, Key::ImportDocFailed)
            ));
            return;
        }
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get_mut(index) else {
            return;
        };
        capsule.blocks.retain(|block| {
            let data = block.get("data");
            let from_import = data
                .and_then(|d| d.get("imported_from"))
                .and_then(Value::as_str)
                .is_some();
            let same_source = data
                .and_then(|d| d.get("source_cid"))
                .and_then(Value::as_str)
                == Some(cid);
            !(from_import && same_source)
        });
        capsule.blocks.extend(outcome.blocks);
        for attachment in outcome.attachments {
            if !capsule
                .attachments
                .iter()
                .any(|existing| existing.cid == attachment.cid)
            {
                capsule.attachments.push(attachment);
            }
        }
        self.save_selected();
        self.toast(t(self.locale, Key::ImportDocInserted));
    }

    /// Copy `.eml` files into the vault. Dropped files and the import dialog
    /// share this path, so both behave the same and both keep the original
    /// bytes (an imported mail is never re-encoded on the way in).
    fn import_paths(&mut self, paths: Vec<PathBuf>, ctx: Option<&egui::Context>) {
        if !self.save_selected() {
            return;
        }
        let mut imported = 0usize;
        let mut skipped = 0usize;
        for path in paths {
            match capture::classify_drop(&path) {
                capture::DropKind::Encrypted => {
                    // Dropped locked page: passphrase modal, decrypt into vault.
                    let file_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("capsule.eml.asc")
                        .to_string();
                    self.pending_decrypt_path = Some(path);
                    self.encrypt
                        .open(modals::EncryptMode::Decrypt { file_name });
                    continue;
                }
                capture::DropKind::Image => {
                    // Dropped screenshot/photo: OCR into the open page.
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("image")
                        .to_string();
                    match (std::fs::read(&path), ctx) {
                        (Ok(bytes), Some(ctx)) => self.start_ocr(&name, bytes, ctx),
                        _ => skipped += 1,
                    }
                    continue;
                }
                capture::DropKind::Document => {
                    // Dropped document (issue #77): route through the same
                    // import flow as Ctrl+K "Import document…" so a dropped
                    // PDF/DOCX/XLSX/drawio/CSV/MD lands as native blocks on
                    // the open page instead of "attach failed".
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("document")
                        .to_string();
                    if self.selected.is_none() {
                        self.toast(t(self.locale, Key::NoPageForImport));
                        skipped += 1;
                        continue;
                    }
                    let too_big = std::fs::metadata(&path)
                        .map(|m| m.len() > 32 * 1024 * 1024)
                        .unwrap_or(true);
                    if too_big {
                        self.toast(format!(
                            "{}: file is larger than 32 MiB",
                            t(self.locale, Key::ImportDocFailed)
                        ));
                        skipped += 1;
                        continue;
                    }
                    let Ok(bytes) = std::fs::read(&path) else {
                        skipped += 1;
                        continue;
                    };
                    match self.insert_document(&name, &bytes) {
                        Ok(()) => {
                            self.save_selected();
                            self.toast(t(self.locale, Key::ImportDocInserted));
                        }
                        Err(err) => {
                            self.toast(format!(
                                "{}: {err}",
                                t(self.locale, Key::ImportDocFailed)
                            ));
                            skipped += 1;
                        }
                    }
                    continue;
                }
                capture::DropKind::Other => {
                    skipped += 1;
                    continue;
                }
                capture::DropKind::Eml => {}
            }
            let Ok(bytes) = std::fs::read(&path) else {
                skipped += 1;
                continue;
            };
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("imported.eml");
            let target = unique_path(&self.vault.dir, name);
            if std::fs::write(&target, &bytes).is_ok() {
                imported += 1;
            } else {
                skipped += 1;
            }
        }
        if imported > 0 {
            self.reload();
            self.toast(format!(
                "{} · {} .eml{}",
                t(self.locale, Key::Imported),
                imported,
                if skipped > 0 {
                    format!(" · {} {}", skipped, t(self.locale, Key::SkippedFiles))
                } else {
                    String::new()
                }
            ));
        } else {
            self.toast(t(self.locale, Key::AttachFailed));
        }
    }

    /// Send one page file to the OS trash (hard delete only when the trash is
    /// unavailable). One-way rm stays the fallback, never the default.
    fn trash_page_file(path: &Path) -> bool {
        #[cfg(target_os = "android")]
        {
            std::fs::remove_file(path).is_ok()
        }
        #[cfg(not(target_os = "android"))]
        {
            match trash::delete(path) {
                Ok(()) => true,
                Err(err) => {
                    eprintln!("trash::delete failed, falling back to rm: {err}");
                    std::fs::remove_file(path).is_ok()
                }
            }
        }
    }

    /// C6: delete every page in `ids`, reload the vault once and prune stale
    /// selection state. Returns how many files were removed.
    fn delete_pages_by_ids(&mut self, ids: &[String]) -> usize {
        let mut paths: Vec<PathBuf> = Vec::new();
        for id in ids {
            if let Some(capsule) = self.vault.capsules.iter().find(|c| &c.message_id == id) {
                paths.push(self.vault.dir.join(&capsule.file_name));
            }
        }
        let mut removed = 0usize;
        for path in &paths {
            if Self::trash_page_file(path) {
                removed += 1;
            }
        }
        if removed == 0 {
            self.status = "delete failed".to_string();
            self.status_error = true;
            return 0;
        }
        self.dirty = false;
        self.snapshot = None;
        self.vault.reload();
        self.bump_revision();
        self.selected = self.vault.selected_root();
        self.confirm_delete = false;
        self.last_write = Instant::now();
        self.multi_selected.clear();
        self.refresh_links();
        self.refresh_saved_views();
        if removed == 1 {
            self.toast(t(self.locale, Key::PageTrashed));
        } else {
            self.toast(format!("{} · {}", t(self.locale, Key::PagesTrashed), removed));
        }
        removed
    }

    fn delete_selected_page(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(id) = self
            .vault
            .capsules
            .get(index)
            .map(|capsule| capsule.message_id.clone())
        else {
            return;
        };
        self.delete_pages_by_ids(&[id]);
    }

    /// C6: bulk delete of the multi-selection (confirm modal already asked).
    fn delete_selected_pages(&mut self) {
        let ids = self.multi_selected.ids().to_vec();
        if ids.is_empty() {
            return;
        }
        self.delete_pages_by_ids(&ids);
    }

    /// Localized title/body for the confirm-delete modal: block delete, bulk
    /// multi-selection delete (with page count), or the single open page.
    fn delete_confirmation_texts(&self) -> (String, String) {
        if self.confirm_block.is_some() {
            (
                t(self.locale, Key::DeleteBlock).to_string(),
                t(self.locale, Key::DeleteBlockConfirm).to_string(),
            )
        } else if !self.multi_selected.is_empty() {
            let count = self.multi_selected.len();
            (
                format!("{} ({})", t(self.locale, Key::DeleteSelectedTitle), count),
                i18n::bulk_delete_body(self.locale, count),
            )
        } else {
            (
                t(self.locale, Key::DeletePage).to_string(),
                t(self.locale, Key::DeletePageConfirm).to_string(),
            )
        }
    }

    /// Confirmed delete: block, every multi-selected page, or the open page.
    fn confirm_delete_now(&mut self) {
        if let Some(block_index) = self.confirm_block.take() {
            self.delete_block_now(block_index);
        } else if !self.multi_selected.is_empty() {
            self.delete_selected_pages();
        } else {
            self.delete_selected_page();
        }
        self.confirm_delete = false;
    }

    // -----------------------------------------------------------------------
    // B3: saved planning views (sidebar Views section)
    // -----------------------------------------------------------------------

    fn open_save_view_prompt(&mut self, ctx: &egui::Context) {
        self.save_view_prompt = Some(String::new());
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new("focus-save-view-name"), true);
        });
    }

    /// Confirm the "save view" prompt: trims the name, rejects empty with a
    /// toast, otherwise persists the current planning mode+filters through
    /// `saved_views::save_view` and refreshes the sidebar list.
    fn confirm_save_view_prompt(&mut self) {
        let Some(raw) = self.save_view_prompt.clone() else {
            return;
        };
        let name = raw.trim().to_string();
        if name.is_empty() {
            self.toast(t(self.locale, Key::ViewNameEmpty));
            return;
        }
        match saved_views::save_view(&mut self.vault, &name, &self.planning) {
            Ok(view) => {
                self.save_view_prompt = None;
                self.bump_revision();
                self.refresh_links();
                self.refresh_saved_views();
                self.toast(format!("{}: {}", t(self.locale, Key::ViewSaved), view.name));
            }
            Err(_) => self.toast(t(self.locale, Key::ViewSaveFailed)),
        }
    }

    fn draw_save_view_modal(&mut self, ctx: &egui::Context) {
        let Some(mut text) = self.save_view_prompt.take() else {
            return;
        };
        let locale = self.locale;
        let mut confirm = false;
        let mut cancel = false;
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("save-planning-view"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, scrim) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_black_alpha(150));
                if scrim.clicked() {
                    cancel = true;
                }
                let panel = egui::Rect::from_center_size(
                    rect.center(),
                    egui::vec2((rect.width() - 24.0).clamp(260.0, 400.0), 178.0),
                );
                ui.painter().rect(
                    panel,
                    theme::RADIUS,
                    theme::panel(),
                    Stroke::new(1.0, theme::line_strong()),
                    egui::StrokeKind::Inside,
                );
                let mut body = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(panel.shrink(20.0))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                body.label(
                    RichText::new(t(locale, Key::SaveViewTitle))
                        .family(theme::medium())
                        .size(14.0)
                        .color(theme::ink()),
                );
                body.add_space(4.0);
                body.label(
                    RichText::new(t(locale, Key::SaveViewHint))
                        .size(11.0)
                        .color(theme::muted()),
                );
                body.add_space(8.0);
                body.label(
                    RichText::new(t(locale, Key::SaveViewName))
                        .size(11.0)
                        .color(theme::muted()),
                );
                let response = body.add(
                    egui::TextEdit::singleline(&mut text)
                        .id(egui::Id::new("save_view_name_input"))
                        .hint_text(t(locale, Key::SaveViewPlaceholder))
                        .desired_width(f32::INFINITY),
                );
                if body
                    .ctx()
                    .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("focus-save-view-name")))
                    == Some(true)
                {
                    response.request_focus();
                }
                if body.input(|i| i.key_pressed(egui::Key::Enter)) {
                    confirm = true;
                }
                if response.has_focus() && body.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                body.add_space(12.0);
                body.horizontal(|ui| {
                    if primary_button(ui, t(locale, Key::SaveView), 28.0).clicked() {
                        confirm = true;
                    }
                    if secondary_button(ui, None, t(locale, Key::Cancel), 28.0).clicked() {
                        cancel = true;
                    }
                });
            });
        if confirm {
            self.save_view_prompt = Some(text);
            self.confirm_save_view_prompt();
        } else if cancel {
            self.save_view_prompt = None;
        } else {
            self.save_view_prompt = Some(text);
        }
    }

    /// Click on a saved-view row: apply its mode + filters to the live
    /// planning state and switch to the Planning view.
    fn apply_saved_view_page(&mut self, page_id: &str) -> bool {
        self.ensure_saved_views();
        let Some(view) = self
            .saved_views
            .iter()
            .find(|view| view.page_id == page_id)
            .cloned()
        else {
            return false;
        };
        saved_views::apply_saved_view(&mut self.planning, &view);
        self.planning.mark_filters_restored();
        self.view = View::Planning;
        self.toast(format!("{}: {}", t(self.locale, Key::ViewApplied), view.name));
        true
    }

    /// Delete a saved view page and keep the open page valid by Message-ID.
    fn delete_saved_view_page(&mut self, page_id: &str) {
        let selected_id = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone());
        match saved_views::delete_saved_view(&mut self.vault, page_id) {
            Ok(()) => {
                if selected_id.as_deref() == Some(page_id) {
                    self.dirty = false;
                    self.snapshot = None;
                }
                self.selected = selected_id
                    .filter(|id| id != page_id)
                    .and_then(|id| {
                        self.vault
                            .capsules
                            .iter()
                            .position(|capsule| capsule.message_id == id)
                    })
                    .or_else(|| self.vault.selected_root());
                self.bump_revision();
                self.multi_selected.prune(&self.vault.capsules);
                self.refresh_links();
                self.refresh_saved_views();
                self.toast(t(self.locale, Key::ViewDeleted));
            }
            Err(_) => self.toast(t(self.locale, Key::ViewDeleteFailed)),
        }
    }

    // -----------------------------------------------------------------------
    // C6: page-tree context menu actions (single or whole multi-selection)
    // -----------------------------------------------------------------------

    /// Resolve a context-menu row to the pages the action applies to: the
    /// whole multi-selection when the row belongs to it, else just the row.
    fn menu_target_indices(&self, row: usize) -> Vec<usize> {
        let Some(capsule) = self.vault.capsules.get(row) else {
            return Vec::new();
        };
        if !self.multi_selected.is_empty() && self.multi_selected.contains(&capsule.message_id) {
            let mut indices: Vec<usize> = self
                .multi_selected
                .ids()
                .iter()
                .filter_map(|id| self.capsule_index_by_id(id))
                .collect();
            indices.sort_unstable();
            indices.dedup();
            indices
        } else {
            vec![row]
        }
    }

    fn rename_page_at(&mut self, ctx: &egui::Context, index: usize) {
        if index >= self.vault.capsules.len() {
            return;
        }
        self.select_page(index);
        self.view = View::Page;
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new("focus-page-subject"), true);
        });
    }

    fn copy_wiki_links(&mut self, ctx: &egui::Context, indices: &[usize]) {
        let links: Vec<String> = indices
            .iter()
            .filter_map(|&index| self.vault.capsules.get(index))
            .map(|capsule| format!("[[{}]]", capsule.subject))
            .collect();
        if links.is_empty() {
            return;
        }
        ctx.copy_text(links.join("\n"));
        self.toast(t(self.locale, Key::CopiedToClipboard));
    }

    fn toggle_pin_ids(&mut self, indices: &[usize]) {
        let ids: Vec<String> = indices
            .iter()
            .filter_map(|&index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let all_pinned = ids
            .iter()
            .all(|id| self.ui_state.pinned_ids.iter().any(|pinned| pinned == id));
        if all_pinned {
            self.ui_state
                .pinned_ids
                .retain(|pinned| !ids.iter().any(|id| id == pinned));
        } else {
            for id in &ids {
                if !self.ui_state.pinned_ids.iter().any(|pinned| pinned == id) {
                    self.ui_state.pinned_ids.push(id.clone());
                }
            }
        }
        self.ui_state.save();
        self.toast(if all_pinned {
            t(self.locale, Key::UnpinnedToast)
        } else {
            t(self.locale, Key::PinnedToast)
        });
    }

    fn handle_page_context_action(
        &mut self,
        ctx: &egui::Context,
        action: views::sidebar::PageContextAction,
        row: usize,
    ) {
        use views::sidebar::PageContextAction;
        match action {
            PageContextAction::Rename => self.rename_page_at(ctx, row),
            PageContextAction::Duplicate => {
                let targets = self.menu_target_indices(row);
                self.duplicate_pages(&targets);
            }
            PageContextAction::TogglePin => {
                let targets = self.menu_target_indices(row);
                self.toggle_pin_ids(&targets);
            }
            PageContextAction::CopyLink => {
                let targets = self.menu_target_indices(row);
                self.copy_wiki_links(ctx, &targets);
            }
            PageContextAction::Export => {
                let targets = self.menu_target_indices(row);
                if targets.len() == 1 {
                    self.export_page_at(targets[0]);
                } else if !targets.is_empty() {
                    self.export_pages_to_folder(&targets);
                }
            }
            PageContextAction::Encrypt => self.begin_lock_page_at(row),
            PageContextAction::Delete => {
                let in_multi = self
                    .vault
                    .capsules
                    .get(row)
                    .map(|capsule| self.multi_selected.contains(&capsule.message_id))
                    .unwrap_or(false);
                if in_multi && !self.multi_selected.is_empty() {
                    self.confirm_delete = true;
                } else {
                    self.multi_selected.clear();
                    self.select_page(row);
                    self.confirm_delete = true;
                }
            }
        }
    }

    /// Confirmed block removal (the modal has already asked).
    fn delete_block_now(&mut self, block_index: usize) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get_mut(index) else {
            return;
        };
        if block_index < capsule.blocks.len() {
            capsule.blocks.remove(block_index);
            self.dirty = true;
            self.last_write = Instant::now();
            self.bump_revision();
            self.mark_links_dirty();
            self.toast(t(self.locale, Key::BlockDeleted));
        }
        self.confirm_block = None;
    }

    fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        locale.persist();
    }
}

fn same_attachments(a: &[mime::Attachment], b: &[mime::Attachment]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(left, right)| {
            left.name == right.name
                && left.cid == right.cid
                && left.mime_type == right.mime_type
                && left.content == right.content
                && left.size_bytes == right.size_bytes
                && left.raw_b64 == right.raw_b64
        })
}

fn attachment_snapshot_json(attachments: &[mime::Attachment]) -> Value {
    Value::Array(
        attachments
            .iter()
            .map(|attachment| {
                json!({
                    "name": attachment.name,
                    "cid": attachment.cid,
                    "mime_type": attachment.mime_type,
                    "content": attachment.content,
                    "size_bytes": attachment.size_bytes,
                    "raw_b64": attachment.raw_b64,
                })
            })
            .collect(),
    )
}

fn same_snapshot(a: &PageSnapshot, b: &PageSnapshot) -> bool {
    a.subject == b.subject
        && a.tags == b.tags
        && a.status == b.status
        && Value::Array(a.blocks.clone()) == Value::Array(b.blocks.clone())
        && same_attachments(&a.attachments, &b.attachments)
        && a.page_canvas == b.page_canvas
}

fn snapshot_to_string(snapshot: &PageSnapshot) -> String {
    json!({
        "subject": snapshot.subject,
        "tags": snapshot.tags,
        "status": snapshot.status,
        "blocks": snapshot.blocks,
        "attachments": attachment_snapshot_json(&snapshot.attachments),
        "page_canvas": snapshot.page_canvas,
    })
    .to_string()
}

fn snapshot_from_string(raw: &str) -> Option<PageSnapshot> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let attachments = value
        .get("attachments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| mime::Attachment {
                    name: item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    cid: item
                        .get("cid")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    mime_type: item
                        .get("mime_type")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    content: item
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    size_bytes: item.get("size_bytes").and_then(Value::as_u64).unwrap_or(0)
                        as usize,
                    raw_b64: item
                        .get("raw_b64")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(PageSnapshot {
        subject: value.get("subject")?.as_str()?.to_string(),
        tags: value
            .get("tags")?
            .as_array()?
            .iter()
            .filter_map(|tag| tag.as_str().map(str::to_string))
            .collect(),
        status: value.get("status")?.as_str()?.to_string(),
        blocks: value.get("blocks")?.as_array()?.clone(),
        attachments,
        page_canvas: value
            .get("page_canvas")
            .filter(|canvas| !canvas.is_null())
            .cloned(),
    })
}

fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}

/// Pick `name`, or `name-2.eml`, `name-3.eml`, … so an import never overwrites
/// an existing page.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("imported");
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("eml");
    for suffix in 2..1000 {
        let candidate = dir.join(format!("{stem}-{suffix}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}.{ext}", now_millis()))
}

#[derive(Default)]
pub(crate) struct ShellAction {
    pub(crate) select: Option<usize>,
    pub(crate) open_vault: bool,
    pub(crate) new_page: bool,
    /// Create a page with this subject (sidebar no-results search:
    /// type a title, press Enter or click the create row).
    pub(crate) create_page_named: Option<String>,
    pub(crate) reload: bool,
    pub(crate) save: bool,
    pub(crate) view: Option<View>,
    pub(crate) toggle_locale: bool,
    pub(crate) palette: bool,
    pub(crate) connect_mcp: bool,
    pub(crate) open_integrations: bool,
    pub(crate) faq: bool,
    pub(crate) open_imap: bool,
    pub(crate) sync_imap: bool,
    /// #84: sidebar git status line clicked → open sync/remote modal.
    pub(crate) open_git_sync: bool,
    pub(crate) import: bool,
    pub(crate) export_vault: bool,
    pub(crate) export_page: bool,
    pub(crate) delete_page: bool,
    pub(crate) reparent: Option<(usize, Option<String>)>,
    pub(crate) toggle_icon_style: bool,
    pub(crate) set_icon_style: Option<brand::BrandIconStyle>,
    pub(crate) pick_custom_icon: bool,
    pub(crate) toggle_sidebar: bool,
    pub(crate) toggle_zen: bool,
    pub(crate) ingest_project: bool,
    pub(crate) open_project_dialog: bool,
    pub(crate) sync_project: bool,
    pub(crate) switch_vault: Option<PathBuf>,
    /// Two-way folder sync was requested from the sidebar footer.
    pub(crate) sync_folder: bool,
    pub(crate) appearance: bool,
    /// Sidebar sort mode chosen in the sort popup (persisted in ui_state).
    pub(crate) set_sort: Option<crate::ui_state::PageSort>,
    /// B3: apply the saved view with this page id (sidebar Views list).
    pub(crate) apply_saved_view: Option<String>,
    /// B3: delete the saved view with this page id.
    pub(crate) delete_saved_view: Option<String>,
    /// B3: open the "save current planning view" name prompt.
    pub(crate) save_view: bool,
    /// C6: page-tree context menu choice (row index at click time).
    pub(crate) context_action: Option<(views::sidebar::PageContextAction, usize)>,
    /// C6: a sidebar row/menu interaction handled the primary click this
    /// frame — clicking anywhere else clears the multi-selection.
    pub(crate) row_click: bool,
    /// Sidebar: click on a locked (`.eml.asc`) row — ask the passphrase for
    /// this file path (absolute; may live in a vault subfolder).
    pub(crate) unlock_path: Option<PathBuf>,
}

impl ShellAction {
    pub(crate) fn absorb(&mut self, other: ShellAction) {
        self.select = other.select.or(self.select);
        self.open_vault |= other.open_vault;
        self.new_page |= other.new_page;
        self.create_page_named = other.create_page_named.or(self.create_page_named.take());
        self.reload |= other.reload;
        self.save |= other.save;
        self.view = other.view.or(self.view);
        self.toggle_locale |= other.toggle_locale;
        self.palette |= other.palette;
        self.connect_mcp |= other.connect_mcp;
        // The v1.12.0 branch added the field and the button but never wired it
        // through absorb — the ⚙ chip set `action.open_integrations`, the value
        // was dropped here, and the modal never opened ("nothing happens").
        self.open_integrations |= other.open_integrations;
        self.faq |= other.faq;
        self.open_imap |= other.open_imap;
        self.sync_imap |= other.sync_imap;
        self.open_git_sync |= other.open_git_sync;
        self.appearance |= other.appearance;
        self.import |= other.import;
        self.export_vault |= other.export_vault;
        self.export_page |= other.export_page;
        self.delete_page |= other.delete_page;
        self.reparent = other.reparent.or_else(|| self.reparent.take());
        self.toggle_icon_style |= other.toggle_icon_style;
        self.set_icon_style = other.set_icon_style.or(self.set_icon_style.take());
        self.pick_custom_icon |= other.pick_custom_icon;
        self.toggle_sidebar |= other.toggle_sidebar;
        self.toggle_zen |= other.toggle_zen;
        self.ingest_project |= other.ingest_project;
        self.open_project_dialog |= other.open_project_dialog;
        self.sync_project |= other.sync_project;
        self.switch_vault = other.switch_vault.or_else(|| self.switch_vault.take());
        self.sync_folder |= other.sync_folder;
        self.set_sort = other.set_sort.or(self.set_sort.take());
        self.apply_saved_view = other.apply_saved_view.or(self.apply_saved_view.take());
        self.delete_saved_view = other.delete_saved_view.or(self.delete_saved_view.take());
        self.save_view |= other.save_view;
        self.context_action = other.context_action.or(self.context_action.take());
        self.row_click |= other.row_click;
        self.unlock_path = other.unlock_path.or_else(|| self.unlock_path.take());
    }
}

impl eframe::App for NativeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let started = Instant::now();
        self.frame_ui(ui);
        self.record_frame(started.elapsed());
    }
}

impl NativeApp {
    /// The whole UI frame, split out of `eframe::App::ui` so headless tests
    /// can drive the real app with synthetic input (no window required).
    fn frame_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.sync_snapshot();
        // #80: claim structured pastes before widgets draw. Runs after the
        // undo baseline is synced; a focused widget keeps its own paste.
        self.handle_paste_event(&ctx);
        self.drive_snapshot(&ctx);
        self.poll_watcher();
        if !self.watcher_wake_attached {
            if let Some(watcher) = self.watcher.as_ref() {
                let wake_ctx = ctx.clone();
                watcher.set_wake(move || wake_ctx.request_repaint());
            }
            self.watcher_wake_attached = true;
        }
        self.maybe_refresh_links(Instant::now());
        self.ensure_memos();
        // #84: keep the sidebar git indicator fresh (cached, 5 s TTL).
        self.refresh_git_status(false);

        // Share the cached locked-page listing with the sidebar for this frame
        // (the sidebar is drawn deep inside egui closures with only the vault).
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("locked-pages"),
                self.locked_pages.clone(),
            );
        });

        // Apply persistent zoom factor
        ctx.set_zoom_factor(self.ui_state.zoom_factor);

        // Drag and drop: `.eml` files land in the vault folder untouched.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.import_paths(dropped, Some(&ctx));
        }
        self.draw_drop_hint(&ctx);

        let (cmd, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        if ctx.input(|i| i.key_pressed(egui::Key::F11))
            || (cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::F)))
        {
            self.toggle_zen_mode();
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::Backslash)) {
            self.toggle_sidebar();
        }
        // «/» focuses the sidebar search from anywhere (Gmail-style) — and
        // un-collapses the sidebar first if it was hidden. Skipped while a
        // text field or the palette owns the keyboard.
        if ctx.input(|i| i.key_pressed(egui::Key::Slash))
            && !self.palette.open
            && !ctx.input(|i| i.modifiers.any())
            && ctx.memory(|m| m.focused().is_none())
        {
            if self.ui_state.sidebar_collapsed {
                self.toggle_sidebar();
            }
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("sidebar_search")));
        }
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::W)) {
            self.toggle_wide_canvas();
        }
        if cmd
            && (ctx.input(|i| i.key_pressed(egui::Key::Plus))
                || ctx.input(|i| i.key_pressed(egui::Key::Equals)))
        {
            self.zoom_in(&ctx);
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::Minus)) {
            self.zoom_out(&ctx);
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::Num0)) {
            self.reset_zoom(&ctx);
        }

        let modals_open = self.palette.open
            || self.confirm_delete
            || self.confirm_block.is_some()
            || self.save_view_prompt.is_some()
            || self.show_appearance
            || self.show_onboarding
            || self.show_mcp_modal
            || self.show_imap_modal
            || self.show_git_modal
            || self.show_cothink_modal
            || self.show_faq_modal
            || self.show_verify_modal
            || self.show_site_export
            || self.show_integrations
            || self.show_shortcuts_modal
            || self.encrypt.open;
        // Escape closes the simple modals (text fields blur first: the key is
        // only handled when nothing owns focus).
        if modals_open
            && !self.palette.open
            && ctx.memory(|m| m.focused().is_none())
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            if self.save_view_prompt.is_some() {
                self.save_view_prompt = None;
            } else if self.confirm_delete {
                self.confirm_delete = false;
            } else if self.show_shortcuts_modal {
                self.show_shortcuts_modal = false;
            } else if self.show_appearance {
                self.show_appearance = false;
            } else if self.show_faq_modal {
                self.show_faq_modal = false;
            } else if self.show_verify_modal {
                self.show_verify_modal = false;
            } else if self.show_site_export {
                self.show_site_export = false;
                self.site_export_error = None;
            } else if self.show_integrations {
                self.show_integrations = false;
            } else if self.show_git_modal {
                self.show_git_modal = false;
            }
        }
        if self.zen_mode && !modals_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.toggle_zen_mode();
        }
        // Shift+/ opens the shortcut cheat sheet (plain "/" focuses search).
        if shift && !self.palette.open && ctx.input(|i| i.key_pressed(egui::Key::Slash)) {
            self.show_shortcuts_modal = true;
        }

        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::A)) {
            self.show_cothink_modal = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
            self.show_faq_modal = true;
        }
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::S)) {
            self.trigger_imap_sync();
        }
        // #84: Ctrl+Shift+G = git sync (commit + fetch + merge + push).
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::G)) && !self.palette.open {
            self.git_sync_action();
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::S)) {
            self.save_selected();
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::N)) {
            self.new_page(None);
        }
        // Ctrl+Shift+T: today's Hobonichi page — open it if it exists,
        // create it from the template otherwise. Daily capture in one chord.
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::T)) && !self.palette.open {
            self.open_today();
        }
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::I)) && !self.palette.open {
            self.inbox_open = true;
        }
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::R)) && !self.palette.open {
            self.reading_mode(&ctx);
        }
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::O)) && !self.palette.open {
            self.ocr_image_file(&ctx);
        }
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::V)) && !self.palette.open {
            self.voice_note_today();
        }
        self.draw_inbox(&ctx);
        // Ctrl+Alt+arrows: previous/next diary day page.
        let alt = ctx.input(|i| i.modifiers.alt);
        if cmd && alt && !self.palette.open {
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.open_adjacent_day(-1);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.open_adjacent_day(1);
            }
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::D)) && !self.palette.open {
            self.duplicate_selected();
        }
        // Ctrl+P pins/unpins the open page (no print dialog in this shell, so
        // the print slot is free for it).
        if cmd && !shift && ctx.input(|i| i.key_pressed(egui::Key::P)) && !self.palette.open {
            self.toggle_pin_selected();
        }
        // Ctrl+Shift+L toggles paragraph word wrap.
        if cmd && shift && ctx.input(|i| i.key_pressed(egui::Key::L)) && !self.palette.open {
            self.toggle_wrap_body();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.save_selected();
            let count = self.vault.capsules.len();
            self.vault.reload();
            self.bump_revision();
            self.refresh_links();
            self.toast(format!(
                "{}: {}",
                t(self.locale, Key::Reloaded),
                self.vault.capsules.len().max(count)
            ));
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::F)) && !self.palette.open {
            // Focus the sidebar search on the next frame; the sidebar picks
            // the flag up from egui temp storage.
            ctx.data_mut(|data| data.insert_temp(egui::Id::new("focus-sidebar-search"), true));
        }
        // J/K walk the page list without touching the mouse — only when no
        // text field is eating the keyboard.
        if !self.palette.open
            && !ctx.egui_wants_keyboard_input()
            && !ctx.input(|i| i.modifiers.any())
        {
            let step = ctx.input(|i| {
                (i.key_pressed(egui::Key::J) as i32) - (i.key_pressed(egui::Key::K) as i32)
            });
            if step != 0 && !self.vault.capsules.is_empty() {
                let count = self.vault.capsules.len();
                let current = self.selected.unwrap_or(0);
                self.selected = Some((current as i32 + step).rem_euclid(count as i32) as usize);
            }
        }
        // Alt+Left returns to the previously focused page; Alt+Right goes
        // forward again (browser-style back/forward pair).
        if !self.palette.open
            && ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft))
        {
            if let Some(previous) = self.nav_stack.pop() {
                if let Some(index) = self.capsule_index_by_id(&previous) {
                    if let Some(current_id) = self
                        .selected
                        .and_then(|index| self.vault.capsules.get(index))
                        .map(|capsule| capsule.message_id.clone())
                    {
                        self.nav_forward.push(current_id);
                        if self.nav_forward.len() > 64 {
                            self.nav_forward.remove(0);
                        }
                    }
                    self.selected = Some(index);
                    self.nav_last = Some(previous.clone());
                    self.scroll_restore_for = Some(previous);
                }
            }
        }
        if !self.palette.open
            && ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight))
        {
            if let Some(next) = self.nav_forward.pop() {
                if let Some(index) = self.capsule_index_by_id(&next) {
                    if let Some(current_id) = self
                        .selected
                        .and_then(|index| self.vault.capsules.get(index))
                        .map(|capsule| capsule.message_id.clone())
                    {
                        self.nav_stack.push(current_id);
                        if self.nav_stack.len() > 64 {
                            self.nav_stack.remove(0);
                        }
                    }
                    self.selected = Some(index);
                    self.nav_last = Some(next.clone());
                    self.scroll_restore_for = Some(next);
                }
            }
        }
        // Ctrl+Tab cycles the views, Ctrl+Shift+Tab cycles backwards.
        if cmd && !self.palette.open && ctx.input(|i| i.key_pressed(egui::Key::Tab)) {
            let views = View::all();
            let current = views
                .iter()
                .position(|view| *view == self.view)
                .unwrap_or(0);
            let step = if shift { views.len() - 1 } else { 1 };
            self.view = views[(current + step) % views.len()];
        }
        // Ctrl+1..9 jumps to the Nth page of the sidebar order (pinned pages
        // first, then the active sort; with a search query — the results).
        if cmd && !shift && !self.palette.open {
            for (position, key) in [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
                egui::Key::Num6,
                egui::Key::Num7,
                egui::Key::Num8,
                egui::Key::Num9,
            ]
            .into_iter()
            .enumerate()
            {
                if ctx.input(|i| i.key_pressed(key)) {
                    if let Some(index) = self.sidebar_order().get(position).copied() {
                        self.select_page(index);
                        self.view = View::Page;
                    }
                }
            }
        }
        // Single-letter shortcuts only fire when no text field owns the
        // keyboard and no overlay is open.
        let keyboard_free = ctx.memory(|m| m.focused().is_none())
            && !self.palette.open
            && !ctx.egui_wants_keyboard_input();
        if keyboard_free {
            // N — quick capture: a fresh page with the cursor in the subject.
            if ctx.input(|i| i.key_pressed(egui::Key::N)) {
                self.new_page(None);
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("page_subject")));
            }
            // F2 — rename: focus the subject of the open page.
            if ctx.input(|i| i.key_pressed(egui::Key::F2)) && self.selected.is_some() {
                if self.ui_state.sidebar_collapsed {
                    self.toggle_sidebar();
                }
                if self.view != View::Page {
                    self.view = View::Page;
                }
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("page_subject")));
            }
            // Delete — the standard confirm-then-delete flow.
            if ctx.input(|i| i.key_pressed(egui::Key::Delete)) && self.selected.is_some() {
                self.confirm_delete = true;
            }
        }
        if cmd && ctx.input(|i| i.key_pressed(egui::Key::K)) && ctx.memory(|m| m.focused().is_none()) {
            self.palette.open = !self.palette.open;
            self.palette.just_opened = self.palette.open;
            self.palette.query.clear();
            self.palette.cursor = 0;
        }
        if !self.palette.open {
            if cmd && ctx.input(|i| i.key_pressed(egui::Key::Z)) {
                if shift {
                    self.redo();
                } else {
                    self.undo();
                }
            }
            if cmd && ctx.input(|i| i.key_pressed(egui::Key::Y)) {
                self.redo();
            }
            // Ctrl+E exports the page — unless a text field owns the keyboard,
            // where the chord is inline-code (`code`) in the rich editor.
            if cmd
                && ctx.memory(|m| m.focused().is_none())
                && ctx.input(|i| i.key_pressed(egui::Key::E))
            {
                self.export_page();
            }
            if ctx.input(|i| i.modifiers.alt) {
                for (index, key) in [
                    egui::Key::Num1,
                    egui::Key::Num2,
                    egui::Key::Num3,
                    egui::Key::Num4,
                    egui::Key::Num5,
                    egui::Key::Num6,
                ]
                .into_iter()
                .enumerate()
                {
                    if ctx.input(|i| i.key_pressed(key)) {
                        self.view = View::all()[index];
                    }
                }
            }
        }
        let is_compact = ctx.content_rect().width() < 640.0 || cfg!(target_os = "android");
        if ctx.input(|i| i.viewport().close_requested()) {
            let content = ui.ctx().content_rect();
            self.ui_state.window_size = Some([content.width(), content.height()]);
            self.ui_state.save();
            #[cfg(target_os = "android")]
            {
                if is_compact && self.ui_state.sidebar_collapsed {
                    self.ui_state.sidebar_collapsed = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                } else {
                    let _ = self.save_selected();
                }
            }
            #[cfg(not(target_os = "android"))]
            {
                if !self.save_selected() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                } else {
                    std::process::exit(0);
                }
            }
        }

        // Track page navigation for Alt+Left and keep the OS window title in
        // sync with what the user is looking at.
        self.ensure_memos();
        self.ensure_saved_views();
        let id_index = Rc::clone(
            self.id_index_cache
                .as_ref()
                .expect("memoized id index"),
        );
        let tree = Rc::clone(self.tree_cache.as_ref().expect("memoized page tree"));
        let current_id = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone());
        if current_id != self.nav_last {
            if let Some(previous) = self.nav_last.take() {
                if self.nav_stack.last() != Some(&previous) {
                    // A fresh navigation invalidates the forward history, and
                    // the page being left keeps its scroll offset (read from
                    // the ScrollArea state of the previous frame).
                    self.nav_forward.clear();
                    if let Some(state) =
                        egui::scroll_area::State::load(&ctx, egui::Id::new("document"))
                    {
                        self.scroll_memory
                            .insert(previous.clone(), state.offset().y);
                    }
                    self.nav_stack.push(previous);
                    if self.nav_stack.len() > 64 {
                        self.nav_stack.remove(0);
                    }
                }
            }
            self.scroll_restore_for = current_id.clone();
            self.nav_last = current_id.clone();
        }
        let cached_title = match &self.title_cache {
            Some((rev, selected, title))
                if *rev == self.revision && *selected == self.selected =>
            {
                Some(title.clone())
            }
            _ => None,
        };
        let wanted_title = match cached_title {
            Some(title) => title,
            None => {
                let title = match current_id
                    .as_deref()
                    .and_then(|id| id_index.get(id).copied())
                    .and_then(|index| self.vault.capsules.get(index))
                {
                    Some(capsule) => format!("{} — CapsuleCraft", capsule.subject),
                    None => "CapsuleCraft".to_string(),
                };
                self.title_cache = Some((self.revision, self.selected, title.clone()));
                title
            }
        };
        if self.window_title != wanted_title {
            self.window_title = wanted_title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(wanted_title));
        }

        let mut shell = ShellAction::default();
        // Links are resolved before the document borrows its page mutably.
        let link_context = self.current_link_context();
        // Relative "edited Nm ago" label: computed once per frame from the
        // memoized mtime; only drawn in the page view.
        let edited_hint = if self.view == View::Page {
            self.selected.and_then(|index| self.page_edited_hint(index))
        } else {
            None
        };
        self.relative_time_shown = edited_hint
            .as_ref()
            .map(|(hint, _)| !hint.trim().is_empty())
            .unwrap_or(false);

        let top_inset = if cfg!(target_os = "android") { 28.0 } else { 0.0 };
        let bottom_inset = if cfg!(target_os = "android") { 36.0 } else { 0.0 };

        if top_inset > 0.0 {
            egui::Panel::top("safe_area_top")
                .exact_size(top_inset)
                .frame(Frame::new().fill(theme::chrome()).inner_margin(Margin::same(0)))
                .show(ui, |_ui| {});
        }
        if bottom_inset > 0.0 {
            egui::Panel::bottom("safe_area_bottom")
                .exact_size(bottom_inset)
                .frame(Frame::new().fill(theme::chrome()).inner_margin(Margin::same(0)))
                .show(ui, |_ui| {});
        }

        if is_compact && !self.zen_mode {
            egui::Panel::bottom("mobile_bottom_nav")
                .exact_size(48.0)
                .frame(Frame::new().fill(theme::chrome()).inner_margin(Margin::same(0)))
                .show(ui, |ui| {
                    let nav_action = widgets::draw_mobile_bottom_nav(
                        ui,
                        self.view,
                        self.ui_state.sidebar_collapsed,
                        self.locale,
                    );
                    match nav_action {
                        widgets::MobileNavAction::None => {}
                        widgets::MobileNavAction::ToggleSidebar => {
                            self.toggle_sidebar();
                        }
                        widgets::MobileNavAction::SwitchView(v) => {
                            self.view = v;
                            if v == View::Page {
                                self.ui_state.sidebar_collapsed = true;
                            }
                        }
                        widgets::MobileNavAction::OpenSearch => {
                            self.palette.open = true;
                            self.palette.just_opened = true;
                            self.palette.query.clear();
                            self.palette.cursor = 0;
                        }
                    }
                });
        }

        let hover_top = ctx
            .input(|i| i.pointer.hover_pos())
            .map(|p| p.y < chrome::TITLEBAR_HEIGHT + top_inset)
            .unwrap_or(false);
        let show_titlebar = !self.zen_mode || hover_top;

        if show_titlebar {
            egui::Panel::top("titlebar")
                .exact_size(chrome::TITLEBAR_HEIGHT)
                .frame(
                    Frame::new()
                        .fill(theme::chrome())
                        .inner_margin(Margin::same(0)),
                )
                .show(ui, |ui| {
                    shell.absorb(draw_titlebar(
                        ui,
                        &self.vault,
                        self.dirty,
                        &self.status,
                        self.status_error,
                        &self.imap_config,
                        &self.imap_status,
                        self.locale,
                        self.ui_state.sidebar_collapsed,
                        self.zen_mode,
                        self.ui_state.icon_style,
                    ));
                });
        }

        let mut editor = EditorAction::default();

        if !self.zen_mode && !is_compact {
            egui::Panel::top("workspace_strip")
                .exact_size(chrome::WORKSPACE_STRIP_HEIGHT)
                .frame(
                    Frame::new()
                        .fill(theme::chrome())
                        .inner_margin(Margin::same(0)),
                )
                .show(ui, |ui| {
                    let (chosen, strip_editor) = draw_workspace_strip(
                        ui,
                        self.view,
                        self.locale,
                        self.selected,
                        &self.vault.capsules,
                        self.ui_state.wide_canvas,
                    );
                    if let Some(v) = chosen {
                        shell.view = Some(v);
                    }
                    editor.absorb(strip_editor);
                });
        }

        let (vault_words, vault_threads) = self.vault_stats();
        let git_status_line = self.git_status.indicator();
        let sidebar_action = if !self.zen_mode && !self.ui_state.sidebar_collapsed && !is_compact {
            let sidebar_resp = egui::Panel::left("sidebar")
                .default_size(self.ui_state.sidebar_width)
                .size_range(220.0..=480.0)
                .resizable(true)
                .frame(
                    Frame::new()
                        .fill(theme::chrome())
                        .inner_margin(Margin::same(0)),
                )
                .show(ui, |ui| {
                    views::draw_sidebar(
                        ui,
                        &self.vault,
                        &tree,
                        self.selected,
                        &mut self.multi_selected,
                        &mut self.dragged_page,
                        &mut self.search,
                        &mut self.collapsed,
                        &self.search_index,
                        &self.page_texts,
                        &id_index,
                        &self.saved_views,
                        self.watcher.is_some(),
                        &self.ui_state,
                        vault_words,
                        vault_threads,
                        &git_status_line,
                        self.locale,
                    )
                });
            let new_w = sidebar_resp.response.rect.width();
            if (new_w - self.ui_state.sidebar_width).abs() > 0.5 {
                self.ui_state.sidebar_width = new_w.clamp(220.0, 480.0);
                self.ui_state.save();
            }
            sidebar_resp.inner
        } else {
            ShellAction::default()
        };
        shell.absorb(sidebar_action);

        let mut view_action = ViewAction::default();
        self.project.observe_view(self.view);
        let central_margin = if is_compact { 0 } else { 8 };
        let central_corner = if is_compact { 0 } else { 8 };
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::chrome())
                    .inner_margin(Margin::same(central_margin)),
            )
            .show(ui, |ui| {
                if is_compact && !self.zen_mode && !self.ui_state.sidebar_collapsed {
                    let act = views::draw_sidebar(
                        ui,
                        &self.vault,
                        &tree,
                        self.selected,
                        &mut self.multi_selected,
                        &mut self.dragged_page,
                        &mut self.search,
                        &mut self.collapsed,
                        &self.search_index,
                        &self.page_texts,
                        &id_index,
                        &self.saved_views,
                        self.watcher.is_some(),
                        &self.ui_state,
                        vault_words,
                        vault_threads,
                        &git_status_line,
                        self.locale,
                    );
                    shell.absorb(act);
                } else {
                    Frame::new()
                        .fill(theme::bg())
                        .corner_radius(central_corner)
                        .stroke(if is_compact { Stroke::NONE } else { theme::hairline() })
                        .inner_margin(Margin::same(0))
                        .show(ui, |ui| match self.view {
                            View::Page => match self.selected {
                            Some(index) if index < self.vault.capsules.len() => {
                                let ancestors: Vec<(usize, String)> = tree
                                    .ancestors(index)
                                    .into_iter()
                                    .filter_map(|idx| {
                                        self.vault
                                            .capsules
                                            .get(idx)
                                            .map(|c| (idx, c.subject.clone()))
                                    })
                                    .collect();
                                // Restore the remembered scroll offset exactly
                                // once, on the first draw after a page switch
                                // (snapshot mode keeps its fixed offset).
                                let edited_hint = edited_hint
                                    .as_ref()
                                    .map(|(hint, stamp)| (hint.as_ref() as &str, stamp.as_ref() as &str));
                                let scroll_initial = if self.scroll_restore_for.as_deref()
                                    == Some(self.vault.capsules[index].message_id.as_str())
                                {
                                    self.scroll_restore_for = None;
                                    self.scroll_memory
                                        .get(&self.vault.capsules[index].message_id)
                                        .copied()
                                } else {
                                    self.document_scroll
                                };
                                editor.absorb(draw_document(
                                    ui,
                                    &mut self.vault.capsules[index],
                                    &ancestors,
                                    self.locale,
                                    &link_context,
                                    scroll_initial,
                                    self.ui_state.wide_canvas,
                                    &mut self.previews,
                                    {
                                        if self.pdfium_path.is_none() {
                                            self.pdfium_path = Some(
                                                self.components
                                                    .lib_path(components::ComponentId::PdfEngine, "pdfium"),
                                            );
                                        }
                                        self.pdfium_path.as_ref().and_then(|p| p.as_deref())
                                    },
                                    self.ocr_highlight.as_ref().map(|(id, _)| id.as_str()),
                                    self.ui_state.wrap_body,
                                    edited_hint,
                                ));

                                // Page-mode canvas: a clicked, already-selected
                                // page node asks to open its page (title-based,
                                // exactly like a [[wiki-link]]).
                                if let Some(target) = ui.ctx().data_mut(|data| {
                                    data.remove_temp::<String>(egui::Id::new("page-canvas-nav"))
                                }) {
                                    if let Some(index) =
                                        links::resolve(&target, &self.vault.capsules)
                                    {
                                        editor.select = Some(index);
                                    } else {
                                        editor.create_page = Some(target);
                                    }
                                }
                                // Paragraph wiki-links ask for the same navigation as
                                // canvas page nodes (title/id resolved after the pass;
                                // external URLs open directly via the OS browser).
                                if let Some(target) = ui.ctx().data_mut(|data| {
                                    data.remove_temp::<String>(egui::Id::new("document-link-nav"))
                                }) {
                                    if let Some(index) =
                                        links::resolve(&target, &self.vault.capsules)
                                    {
                                        editor.select = Some(index);
                                    } else {
                                        editor.create_page = Some(target);
                                    }
                                }
                            }
                            _ => views::draw_empty_state(ui, &mut editor, self.locale),
                        },
                        View::Planning => view_action.absorb(views::planning_view::draw(
                            ui,
                            &mut self.vault,
                            &mut self.planning,
                            self.locale,
                            self.selected,
                        )),
                        View::Graph => view_action.absorb(views::graph_view::draw(
                            ui,
                            &self.vault.capsules,
                            &mut self.graph,
                            self.locale,
                            self.selected,
                        )),
                        View::Threads => view_action.absorb(views::threads_view::draw(
                            ui,
                            &self.vault.capsules,
                            &mut self.threads,
                            self.locale,
                            self.selected,
                        )),
                        View::Mime => {
                            let selected = self
                                .selected
                                .and_then(|index| self.vault.capsules.get(index));
                            match selected {
                                Some(capsule) => view_action.absorb(views::mime_view::draw(
                                    ui,
                                    capsule,
                                    self.locale,
                                    &self.vault.dir,
                                )),
                                None => views::empty_state(
                                    ui,
                                    Icon::Code,
                                    t(self.locale, Key::MimeTitle),
                                    t(self.locale, Key::NoPageSelected),
                                ),
                            }
                        }
                        View::Mail => {
                            let selected = self
                                .selected
                                .and_then(|index| self.vault.capsules.get(index));
                            match selected {
                                Some(capsule) => view_action.absorb(views::mail_view::draw(
                                    ui,
                                    capsule,
                                    &mut self.mail,
                                    self.locale,
                                )),
                                None => views::empty_state(
                                    ui,
                                    Icon::Mail,
                                    t(self.locale, Key::ExternalPreview),
                                    t(self.locale, Key::NoPageSelected),
                                ),
                            }
                        }
                        View::Project => view_action.absorb(views::project::draw(
                            ui,
                            &self.vault,
                            &mut self.project,
                            self.locale,
                            self.revision,
                        )),
                        View::Faq => {
                            // The content area stays empty; the FAQ overlay carries the view.
                        }
                    });
                }
            });

        if let Some(message) = editor.toast.take() {
            self.toast(message);
        }
        if editor.changed {
            self.record_change();
        }
        if let Some(old_title) = editor.rename_from.clone() {
            self.propagate_rename(&old_title);
        }
        if !view_action.touched.is_empty() {
            // Views that mutate pages other than the open one (the planning
            // board) must have those pages saved themselves; snapshotting the
            // selected page here would write undo history for a page nobody
            // changed.
            let touched = std::mem::take(&mut view_action.touched);
            self.persist_touched(touched);
        } else if view_action.changed {
            self.record_change();
        }
        if let Some(toast) = view_action.toast.clone() {
            self.toast(toast);
        }
        if view_action.create_task_from_mail {
            self.create_task_from_mail();
        }
        if let Some(id) = view_action.select_id.clone() {
            self.select_by_id(&id);
        }
        if let Some(title) = editor.create_page.clone() {
            // Clicking a link to a page that does not exist yet creates it with
            // that title, so a wiki can grow from the text instead of a menu.
            self.create_page_titled(&title);
        } else if let Some(index) = view_action.select.or(editor.select).or(shell.select) {
            self.select_page(index);
            if is_compact {
                self.ui_state.sidebar_collapsed = true;
            }
        }
        if let Some(title) = shell.create_page_named.take() {
            self.create_page_titled(&title);
            if is_compact {
                self.ui_state.sidebar_collapsed = true;
            }
            // Put the caret straight into the title: the page came from a
            // typed query, so renaming is the next thing the user does.
            ctx.data_mut(|data| {
                data.insert_temp(egui::Id::new("focus-page-subject"), true);
            });
        }
        if let Some((dragged_idx, new_parent_id)) = shell.reparent {
            if let Err(err) = self.vault.reparent_page(dragged_idx, new_parent_id) {
                self.toast(err);
            } else {
                self.toast(t(self.locale, Key::Reparented));
                self.refresh_links();
            }
        }
        if let Some(view) = view_action.view.or(shell.view) {
            self.view = view;
        }
        // B3: saved planning views from the sidebar section.
        if let Some(page_id) = shell.apply_saved_view.take() {
            self.apply_saved_view_page(&page_id);
        }
        if let Some(page_id) = shell.delete_saved_view.take() {
            self.delete_saved_view_page(&page_id);
        }
        if shell.save_view {
            self.open_save_view_prompt(&ctx);
        }
        // C6: page-tree context menu actions (right-click / Menu key).
        if let Some((page_action, row)) = shell.context_action.take() {
            self.handle_page_context_action(&ctx, page_action, row);
        }
        // Click on a locked page row: open the passphrase modal for it.
        if let Some(path) = shell.unlock_path.take() {
            self.begin_unlock_path(path);
        }
        if !modals_open && ctx.input(|i| i.pointer.primary_clicked()) && !shell.row_click {
            // Clicking elsewhere (main content, sidebar chrome, search field)
            // clears the multi-selection; row and menu clicks keep it.
            self.multi_selected.clear();
        }
        if view_action.request_palette || shell.palette {
            self.palette.open = true;
            self.palette.just_opened = true;
            self.palette.query.clear();
            self.palette.cursor = 0;
        }
        if editor.new_page || shell.new_page {
            self.new_page(None);
            if is_compact {
                self.ui_state.sidebar_collapsed = true;
            }
        }
        if editor.open_vault || shell.open_vault {
            self.open_vault_dialog();
        }
        if shell.sync_folder {
            let force_pick = ui.input(|i| i.modifiers.shift);
            self.sync_folder_action(force_pick);
        }
        if shell.open_git_sync {
            self.open_git_sync_modal();
        }
        if let Some(sort) = shell.set_sort {
            self.ui_state.sort_mode = sort;
            self.ui_state.save();
            self.toast(format!(
                "{}: {}",
                t(self.locale, Key::PageSort),
                t(self.locale, sort.key())
            ));
        }
        if editor.new_subpage {
            let parent = self
                .selected
                .and_then(|index| self.vault.capsules.get(index))
                .map(|capsule| capsule.message_id.clone());
            self.new_page(parent);
        }
        if editor.cothink {
            self.show_cothink_modal = true;
        }
        if editor.faq {
            self.show_faq_modal = true;
        }
        if editor.integrations {
            self.show_integrations = true;
        }
        for attachment_action in editor.attachments {
            match attachment_action {
                views::document_view::AttachmentAction::View { name, mime, bytes } => {
                    self.open_viewer(&name, &mime, bytes);
                }
                views::document_view::AttachmentAction::ViewAt {
                    name,
                    mime,
                    bytes,
                    page,
                } => {
                    self.open_viewer_at(&name, &mime, bytes, page);
                }
                views::document_view::AttachmentAction::Ocr { name, bytes } => {
                    self.start_ocr(&name, bytes, &ctx);
                }
                views::document_view::AttachmentAction::ImportOffice {
                    name,
                    cid,
                    mime: _,
                    bytes,
                } => {
                    self.import_office_attachment(&name, &cid, &bytes);
                }
            }
        }
        if editor.speak {
            self.speak_selected_page();
        }
        if let Some(cid) = editor.transcribe {
            if editor.transcribe_auto {
                self.transcribe_audio_auto(&cid);
            } else {
                self.transcribe_audio(&cid);
            }
        }
        self.poll_ai_jobs(&ctx);
        // Attachment viewer overlay: may ask to OCR the open image.
        let viewer_outcome =
            viewer::draw(&mut self.viewer, self.locale, &ctx, self.ocr_job.is_some());
        if let Some((name, bytes)) = viewer_outcome.ocr {
            self.start_ocr(&name, bytes, &ctx);
        }
        if shell.save || view_action.request_save {
            self.save_selected();
        }
        if shell.reload {
            self.reload();
        }
        if shell.toggle_locale {
            let locale = self.locale.other();
            self.set_locale(locale);
        }
        if shell.import {
            self.import_eml();
        }
        if shell.export_vault {
            self.export_vault();
        }
        if shell.export_page {
            self.export_page();
        }
        if shell.delete_page {
            self.confirm_delete = true;
        }
        if let Some(block_index) = editor.delete_block {
            self.confirm_block = Some(block_index);
        }
        if shell.connect_mcp {
            self.show_mcp_modal = true;
        }
        if shell.open_integrations {
            self.show_integrations = true;
        }
        if shell.faq {
            self.show_faq_modal = true;
        }
        if shell.appearance {
            self.show_appearance = true;
        }
        if shell.open_imap {
            self.show_imap_modal = true;
        }
        if shell.sync_imap {
            self.trigger_imap_sync();
        }
        if shell.toggle_sidebar {
            self.toggle_sidebar();
        }
        if shell.toggle_icon_style {
            self.toggle_icon_style(&ctx);
        }
        if let Some(style) = shell.set_icon_style {
            self.set_icon_style(&ctx, style);
        }
        if shell.pick_custom_icon {
            self.pick_custom_icon(&ctx);
        }
        if shell.toggle_zen {
            self.toggle_zen_mode();
        }
        if shell.open_project_dialog {
            self.open_project_dialog();
        }
        if shell.sync_project || shell.ingest_project {
            self.ingest_current_project();
        }
        if let Some(path) = shell.switch_vault {
            self.switch_to_vault(path);
        }
        if let Some(project_action) = view_action.project.take() {
            match project_action {
                views::project::ProjectAction::Reindex => self.ingest_current_project(),
                views::project::ProjectAction::Verify => self.verify_vault_integrity(),
                views::project::ProjectAction::RevealSource => self.reveal_project_source(),
                views::project::ProjectAction::IndexProject => self.open_project_dialog(),
            }
        }
        if editor.toggle_wide {
            self.toggle_wide_canvas();
        }

        // Command palette: a pure overlay; the shell performs whatever it picks.
        // User templates (Templates-folder pages) are listed dynamically.
        let user_templates = crate::templates::list_templates(&self.vault);
        if let Some(command) = views::palette::draw(
            &ctx,
            &self.vault.capsules,
            self.locale,
            &mut self.palette,
            &self.ui_state.palette_recents,
            &user_templates,
        ) {
            self.run_command(&ctx, command);
        }

        let (del_title, del_body) = self.delete_confirmation_texts();
        match modals::draw_confirm_delete(
            self.confirm_delete || self.confirm_block.is_some(),
            del_title,
            del_body,
            self.locale,
            &ctx,
        ) {
            modals::ConfirmDeleteAction::Confirm => {
                self.confirm_delete_now();
            }
            modals::ConfirmDeleteAction::Cancel => {
                self.confirm_delete = false;
                self.confirm_block = None;
            }
            modals::ConfirmDeleteAction::None => {}
        }

        self.draw_save_view_modal(&ctx);

        match modals::draw_appearance(self.show_appearance, self.locale, &ctx) {
            modals::AppearanceAction::Close => self.show_appearance = false,
            modals::AppearanceAction::None => {}
        }

        match modals::draw_mcp_modal(
            self.show_mcp_modal,
            &mut self.mcp_tab,
            &self.vault.dir,
            self.locale,
            &ctx,
        ) {
            modals::McpModalAction::Close => self.show_mcp_modal = false,
            modals::McpModalAction::CopyConfig(text) => {
                ctx.copy_text(text);
                self.toast(t(self.locale, Key::ConfigCopied));
            }
            modals::McpModalAction::None => {}
        }

        match modals::integrations::draw_integrations_modal(
            self.show_integrations,
            &self.components,
            &mut self.ui_state.custom_models,
            self.locale,
            &ctx,
        ) {
            modals::integrations::IntegrationsAction::Close => self.show_integrations = false,
            modals::integrations::IntegrationsAction::Changed => {
                // A component may have been installed or removed: re-probe the
                // pdfium path on the next page draw instead of trusting the
                // cached value forever.
                self.pdfium_path = None;
                self.ui_state.save();
            }
            modals::integrations::IntegrationsAction::None => {}
        }

        match modals::draw_imap_modal(
            self.show_imap_modal,
            &mut self.imap_config,
            &self.imap_status,
            self.locale,
            &ctx,
        ) {
            modals::ImapModalAction::Close => self.show_imap_modal = false,
            modals::ImapModalAction::SaveSettings => {
                let _ = self.imap_config.save_to_vault(&self.vault.dir);
                self.toast(t(self.locale, Key::Saved));
            }
            modals::ImapModalAction::TestConnection => {
                let engine = sync_imap::ImapSyncEngine::new(
                    self.imap_config.clone(),
                    self.vault.dir.clone(),
                );
                match engine.test_connection() {
                    Ok(msg) => self.imap_status = sync_imap::SyncStatus::Success(msg),
                    Err(err) => self.imap_status = sync_imap::SyncStatus::Error(err),
                }
            }
            modals::ImapModalAction::SyncNow => {
                let _ = self.imap_config.save_to_vault(&self.vault.dir);
                self.trigger_imap_sync();
            }
            modals::ImapModalAction::None => {}
        }

        match modals::draw_git_sync_modal(
            self.show_git_modal,
            &mut self.git_modal,
            &self.git_status,
            &self.vault.dir,
            self.locale,
            &ctx,
        ) {
            modals::GitSyncModalAction::Close => self.show_git_modal = false,
            modals::GitSyncModalAction::SaveRemote => {
                self.git_modal.remote_input = self.git_modal.remote_input.trim().to_string();
                self.refresh_git_status(true);
            }
            modals::GitSyncModalAction::SyncNow => {
                let url = self.git_modal.remote_input.trim().to_string();
                self.show_git_modal = false;
                // Use the URL typed in the modal even if "Save remote" was not
                // clicked first: sync is a one-click action.
                let remote = if url.is_empty() { None } else { Some(url) };
                self.git_sync_action_with_remote(remote);
            }
            modals::GitSyncModalAction::None => {}
        }

        match modals::draw_cothink_modal(
            self.show_cothink_modal,
            &mut self.cothink_mode,
            &mut self.cothink_focus,
            self.locale,
            &ctx,
        ) {
            modals::CoThinkModalAction::Close => self.show_cothink_modal = false,
            modals::CoThinkModalAction::Run => {
                self.execute_cothink();
                self.show_cothink_modal = false;
            }
            modals::CoThinkModalAction::None => {}
        }

        match modals::draw_onboarding(
            self.show_onboarding,
            self.onboarding_step,
            self.locale,
            &ctx,
        ) {
            modals::OnboardingAction::Next => {
                self.onboarding_step = (self.onboarding_step + 1).min(modals::STEP_COUNT - 1);
            }
            modals::OnboardingAction::Prev => {
                self.onboarding_step = self.onboarding_step.saturating_sub(1);
            }
            modals::OnboardingAction::Complete => {
                self.show_onboarding = false;
                self.onboarding_step = 0;
                if let Some(dir) = i18n::settings_dir() {
                    modals::onboarding::mark_done(&dir);
                }
            }
            modals::OnboardingAction::Try(try_action) => {
                // Close the tour so the feature is front and centre; the
                // tour resumes from the palette with its step preserved.
                self.show_onboarding = false;
                match try_action {
                    modals::TryAction::Palette => self.palette.open = true,
                    modals::TryAction::Appearance => self.show_appearance = true,
                    modals::TryAction::Graph => self.view = View::Graph,
                    modals::TryAction::Planning => self.view = View::Planning,
                    modals::TryAction::Integrations => self.show_integrations = true,
                    modals::TryAction::Mcp => self.show_mcp_modal = true,
                    modals::TryAction::Faq => self.show_faq_modal = true,
                }
            }
            modals::OnboardingAction::None => {}
        }

        if modals::draw_faq_modal(self.show_faq_modal, self.locale, &ctx) {
            self.show_faq_modal = false;
        }
        if modals::draw_verify_modal(
            self.show_verify_modal,
            self.verify_report.as_ref(),
            self.locale,
            &ctx,
        ) {
            self.show_verify_modal = false;
        }
        let site_export_action = modals::draw_site_export_modal(
            self.show_site_export,
            &mut self.site_export_title,
            &mut self.site_export_theme,
            &mut self.site_export_dir,
            &mut self.site_export_error,
            self.locale,
            &ctx,
        );
        match site_export_action {
            modals::SiteExportAction::Cancel => {
                self.show_site_export = false;
                self.site_export_error = None;
            }
            modals::SiteExportAction::Export => self.run_site_export(),
            modals::SiteExportAction::None => {}
        }
        if modals::draw_shortcuts_modal(self.show_shortcuts_modal, self.locale, &ctx) {
            self.show_shortcuts_modal = false;
        }

        let encrypt_action = modals::draw_encrypt_modal(&mut self.encrypt, self.locale, &ctx);
        match encrypt_action {
            modals::EncryptAction::Confirm(mut passphrase) => {
                let mode = self.encrypt.mode.take();
                self.encrypt.error = None;
                if let Some(mode) = mode {
                    match mode {
                        modals::EncryptMode::Encrypt { file_name } => {
                            self.finish_encrypt_capsule(&file_name, &passphrase);
                        }
                        modals::EncryptMode::Decrypt { file_name } => {
                            self.finish_decrypt_asc(&file_name, &passphrase);
                        }
                        modals::EncryptMode::Lock { file_name } => {
                            self.finish_lock_page(&file_name, &passphrase);
                        }
                        modals::EncryptMode::LockAll { .. } => {
                            self.finish_encrypt_all_pages(&passphrase);
                        }
                    }
                }
                crate::modals::encrypt::wipe_secret(&mut passphrase);
                // A wrong passphrase reopens the modal with an error from
                // inside the flow; keep it open in that case.
                if self.encrypt.error.is_none() {
                    self.encrypt.close();
                }
            }
            modals::EncryptAction::Cancel | modals::EncryptAction::None => {}
        }

        modals::draw_toast(&mut self.toast, &ctx);

        // The OCR highlight expires on its own; the status/result cards live
        // in the bottom-right corner until the job finishes / user dismisses.
        if let Some((_, since)) = &self.ocr_highlight {
            if since.elapsed() > Duration::from_secs(4) {
                self.ocr_highlight = None;
            }
        }
        self.draw_ai_overlays(&ctx);

        if self.dirty && self.last_edit.elapsed() > Duration::from_millis(750) {
            self.save_selected();
        }

        self.persist_session();

        chrome::window_edges(&ctx);
        self.schedule_repaint(&ctx);
    }

    /// Conditional repaint: stay asleep when nothing is changing, and wake
    /// only for the things that actually need a future frame — background
    /// jobs, active toast, autosave/edit debounce, pending external changes,
    /// deferred link rebuild, OCR highlight expiry, or a relative-time label
    /// that is on screen (once a second, never 5 FPS in idle).
    fn schedule_repaint(&self, ctx: &egui::Context) {
        if self.memo_rev != Some(self.revision) {
            // A mutation landed after the memos were refreshed this frame;
            // paint the derived state once.
            ctx.request_repaint();
        }
        let mut wake_after: Option<Duration> = None;
        let mut wake = |duration: Duration| {
            wake_after = Some(match wake_after {
                Some(current) => current.min(duration),
                None => duration,
            });
        };
        if self.ocr_job.is_some() || self.stt_running || self.tts_rx.is_some() {
            wake(Duration::from_millis(250));
        }
        if self.imap_job.is_some() {
            wake(Duration::from_millis(500));
        }
        if self.imap_config.enabled
            && self.imap_config.auto_sync
            && self.imap_job.is_none()
        {
            let interval = Duration::from_secs(15 * 60);
            let remaining = self
                .imap_last_sync
                .map(|at| interval.saturating_sub(at.elapsed()))
                .unwrap_or(Duration::ZERO);
            if remaining.is_zero() {
                ctx.request_repaint();
            } else {
                wake(remaining);
            }
        }
        if self.dirty {
            let remaining =
                Duration::from_millis(750).saturating_sub(self.last_edit.elapsed());
            if remaining.is_zero() {
                // The autosave attempt already ran this frame and failed;
                // retry in a second rather than spinning.
                wake(Duration::from_secs(1));
            } else {
                wake(remaining);
            }
        }
        if self.external_pending && !self.dirty {
            let remaining = Duration::from_millis(700)
                .saturating_sub(self.last_write.elapsed());
            if remaining.is_zero() {
                wake(Duration::from_millis(50));
            } else {
                wake(remaining);
            }
        }
        if self.links_dirty && !self.dirty {
            if let Some(due) = self.links_due {
                let remaining = due.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    ctx.request_repaint();
                } else {
                    wake(remaining);
                }
            }
        }
        if let Some((_, since)) = &self.ocr_highlight {
            let remaining = Duration::from_secs(4).saturating_sub(since.elapsed());
            if remaining.is_zero() {
                ctx.request_repaint();
            } else {
                wake(remaining);
            }
        }
        if self.relative_time_shown {
            wake(Duration::from_secs(1));
        }
        if self.toast.is_some() {
            ctx.request_repaint();
        }
        if let Some(after) = wake_after {
            ctx.request_repaint_after(after);
        }
    }
}

impl NativeApp {
    fn toggle_zen_mode(&mut self) {
        self.zen_mode = !self.zen_mode;
        if self.zen_mode {
            self.toast(t(self.locale, Key::ZenModeEntered));
        } else {
            self.toast(t(self.locale, Key::ZenModeExited));
        }
    }

    fn toggle_sidebar(&mut self) {
        self.ui_state.toggle_sidebar();
        self.ui_state.save();
    }

    fn toggle_icon_style(&mut self, ctx: &egui::Context) {
        let style = self.ui_state.toggle_icon_style();
        self.ui_state.save();
        self.apply_window_icon(ctx, style);
        self.toast(t(self.locale, Key::IconStyleToast));
    }

    fn set_icon_style(&mut self, ctx: &egui::Context, style: brand::BrandIconStyle) {
        self.ui_state.icon_style = style;
        self.ui_state.save();
        self.apply_window_icon(ctx, style);
        self.toast(t(self.locale, Key::IconStyleToast));
    }

    /// Custom icon: pick a PNG, copy it next to `ui_state.json` (so the
    /// original can move or vanish), switch to the Custom style live.
    fn pick_custom_icon(&mut self, ctx: &egui::Context) {
        let Some(path) = crate::util::dialog::FileDialog::new()
            .add_filter("PNG", &["png"])
            .set_title(t(self.locale, Key::CommandIconCustom))
            .pick_file()
        else {
            return;
        };
        let Some(target) = brand::custom_icon_path() else {
            return;
        };
        if std::fs::copy(&path, &target).is_err() {
            self.toast(t(self.locale, Key::IconCustomFailed));
            return;
        }
        self.set_icon_style(ctx, brand::BrandIconStyle::Custom);
        self.toast(t(self.locale, Key::IconCustomToast));
    }

    /// Push the current style's bitmap to the OS: the taskbar icon switches
    /// without a restart (the titlebar mark redraws from the same bytes).
    fn apply_window_icon(&self, ctx: &egui::Context, style: brand::BrandIconStyle) {
        if let Some(icon) = brand::window_icon(style, brand::custom_icon_path().as_deref()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(icon))));
        }
    }

    fn zoom_in(&mut self, ctx: &egui::Context) {
        let zoom = self.ui_state.zoom_in();
        ctx.set_zoom_factor(zoom);
        self.ui_state.save();
        let pct = (zoom * 100.0).round() as u32;
        self.toast(format!("{}: {}%", t(self.locale, Key::ZoomLevel), pct));
    }

    fn zoom_out(&mut self, ctx: &egui::Context) {
        let zoom = self.ui_state.zoom_out();
        ctx.set_zoom_factor(zoom);
        self.ui_state.save();
        let pct = (zoom * 100.0).round() as u32;
        self.toast(format!("{}: {}%", t(self.locale, Key::ZoomLevel), pct));
    }

    fn reset_zoom(&mut self, ctx: &egui::Context) {
        let zoom = self.ui_state.reset_zoom();
        ctx.set_zoom_factor(zoom);
        self.ui_state.save();
        let pct = (zoom * 100.0).round() as u32;
        self.toast(format!("{}: {}%", t(self.locale, Key::ZoomLevel), pct));
    }

    fn toggle_wide_canvas(&mut self) {
        let wide = self.ui_state.toggle_wide_canvas();
        self.ui_state.save();
        let label = if wide { "Wide" } else { "Standard (960px)" };
        self.toast(format!(
            "{}: {}",
            t(self.locale, Key::CommandWideCanvas),
            label
        ));
    }

    fn run_command(&mut self, ctx: &egui::Context, command: PaletteCommand) {
        // Remember the command for the palette-recents ranking.
        self.ui_state.note_palette_command(command.key());
        self.ui_state.save();
        match command {
            PaletteCommand::NewPage => self.new_page(None),
            PaletteCommand::SavePage => {
                self.save_selected();
            }
            PaletteCommand::Undo => self.undo(),
            PaletteCommand::Redo => self.redo(),
            PaletteCommand::ExportPage => self.export_page(),
            PaletteCommand::ExportMarkdown => self.export_markdown(),
            PaletteCommand::ExportSite => self.open_site_export_modal(),
            PaletteCommand::ExportVault => self.export_vault(),
            PaletteCommand::ImportEml => self.import_eml(),
            PaletteCommand::ImportObsidian => self.import_obsidian_dialog(),
            PaletteCommand::ImportDocument => self.import_document_dialog(),
            PaletteCommand::SyncFolderNow => self.sync_folder_action(false),
            PaletteCommand::ReloadVault => {
                self.save_selected();
                let count = self.vault.capsules.len();
                self.vault.reload();
                self.bump_revision();
                self.refresh_links();
                self.toast(format!(
                    "{}: {}",
                    t(self.locale, Key::Reloaded),
                    self.vault.capsules.len().max(count)
                ));
            }
            PaletteCommand::DuplicatePage => self.duplicate_selected(),
            PaletteCommand::CopyPageLink => self.copy_page_link(ctx),
            PaletteCommand::CopyPageMarkdown => self.copy_page_markdown(ctx),
            PaletteCommand::CopyPageBody => self.copy_page_body(ctx),
            PaletteCommand::ToggleWrapBody => self.toggle_wrap_body(),
            PaletteCommand::PasteAsBlocks => self.begin_paste_as_blocks(ctx),
            PaletteCommand::CreateTaskFromMail => self.create_task_from_mail(),
            PaletteCommand::NewMeetingNote => self.new_page_from_template(PageTemplate::Meeting),
            PaletteCommand::NewTodoList => self.new_page_from_template(PageTemplate::Todo),
            PaletteCommand::NewJournalPage => self.new_page_from_template(PageTemplate::Journal),
            PaletteCommand::NewHobonichiDay => self.new_page_from_template(PageTemplate::HobonichiDay),
            PaletteCommand::NewHobonichiWeek => self.new_page_from_template(PageTemplate::HobonichiWeek),
            PaletteCommand::NewHobonichiMonth => self.new_page_from_template(PageTemplate::HobonichiMonth),
            PaletteCommand::NewHobonichiYear => self.new_page_from_template(PageTemplate::HobonichiYear),
            PaletteCommand::OpenToday => self.open_today(),
            PaletteCommand::OpenYesterday => self.open_day_offset(-1),
            PaletteCommand::OpenTomorrow => self.open_day_offset(1),
            PaletteCommand::Inbox => self.inbox_open = true,
            PaletteCommand::OnThisDay => self.open_on_this_day(),
            PaletteCommand::NewEveningReview => self.new_page_from_template(PageTemplate::Evening),
            PaletteCommand::NewFutureLetter => self.new_page_from_template(PageTemplate::FutureLetter),
            PaletteCommand::CheckFutureLetters => self.check_future_letters(),
            PaletteCommand::NewPersonPage => self.new_page_from_template(PageTemplate::Person),
            PaletteCommand::MoodMonth => self.save_mood_month(),
            PaletteCommand::SaveSearch => {
                daily::add_saved_search(&mut self.ui_state.saved_searches, &self.search.clone());
                self.ui_state.save();
                self.toast(t(self.locale, Key::SearchSaved));
            }
            PaletteCommand::CycleSavedSearch => {
                if self.ui_state.saved_searches.is_empty() {
                    self.toast(t(self.locale, Key::NoSavedSearches));
                } else {
                    let list = self.ui_state.saved_searches.clone();
                    self.search = list[self.saved_search_cursor % list.len()].clone();
                    self.saved_search_cursor += 1;
                }
            }
            PaletteCommand::ToggleLargeFont => self.toggle_large_font(ctx),
            PaletteCommand::ReadingMode => self.reading_mode(ctx),
            PaletteCommand::ExportWeekEml => self.export_week_eml(),
            PaletteCommand::OcrImageFile => self.ocr_image_file(ctx),
            PaletteCommand::VoiceNoteToday => self.voice_note_today(),
            PaletteCommand::LockPage => self.begin_lock_page(),
            PaletteCommand::UnlockPage => self.begin_decrypt_asc(),
            PaletteCommand::EncryptAllPages => self.begin_encrypt_all_pages(),
            PaletteCommand::CopyVaultPath => self.copy_vault_path(ctx),
            PaletteCommand::RevealVaultFolder => self.reveal_vault_folder(),
            PaletteCommand::TogglePin => self.toggle_pin_selected(),
            PaletteCommand::ShowShortcuts => self.show_shortcuts_modal = true,
            PaletteCommand::SortPages(sort) => {
                self.ui_state.sort_mode = sort;
                self.ui_state.save();
                self.toast(format!(
                    "{}: {}",
                    t(self.locale, Key::PageSort),
                    t(self.locale, sort.key())
                ));
            }
            PaletteCommand::ToggleLocale => {
                let locale = self.locale.other();
                self.set_locale(locale);
            }
            PaletteCommand::ToggleTheme => {
                theme::toggle();
                theme::persist();
                theme::apply(ctx);
            }
            PaletteCommand::Appearance => self.show_appearance = true,
            PaletteCommand::Onboarding => {
                self.onboarding_step = 0;
                self.show_onboarding = true;
            }
            PaletteCommand::SetView(view) => self.view = view,
            PaletteCommand::OpenPage(index) => {
                self.select_page(index);
                self.view = View::Page;
            }
            PaletteCommand::DeletePage => self.confirm_delete = true,
            PaletteCommand::SavePlanningView => self.open_save_view_prompt(ctx),
            PaletteCommand::MovePageToVault => self.move_or_copy_selected_to_vault_dialog(false),
            PaletteCommand::CopyPageToVault => self.move_or_copy_selected_to_vault_dialog(true),
            PaletteCommand::ExportPageBundle => self.export_selected_bundle_dialog(),
            PaletteCommand::ImportPageBundle => self.import_bundle_dialog(),
            PaletteCommand::SaveAsTemplate => self.save_selected_as_template_action(),
            PaletteCommand::NewUserTemplate(index) => self.new_page_from_user_template(index),
            PaletteCommand::CommitVault => self.commit_vault_action(),
            PaletteCommand::SyncVault => self.git_sync_action(),
            PaletteCommand::ConnectMcp => self.show_mcp_modal = true,
            PaletteCommand::Integrations => self.show_integrations = true,
            PaletteCommand::SpeakPage => self.speak_selected_page(),
            PaletteCommand::Faq => self.show_faq_modal = true,
            PaletteCommand::CoThink => self.show_cothink_modal = true,
            PaletteCommand::CoThinkMode(mode) => {
                self.cothink_mode = mode;
                self.show_cothink_modal = true;
            }
            PaletteCommand::OpenImapSync => self.show_imap_modal = true,
            PaletteCommand::SyncImapNow => self.trigger_imap_sync(),
            PaletteCommand::ExportEncrypted => self.begin_encrypt_capsule(),
            PaletteCommand::ImportEncrypted => self.begin_decrypt_asc(),
            PaletteCommand::ToggleZenMode => self.toggle_zen_mode(),
            PaletteCommand::ToggleSidebar => self.toggle_sidebar(),
            PaletteCommand::ZoomIn => self.zoom_in(ctx),
            PaletteCommand::ZoomOut => self.zoom_out(ctx),
            PaletteCommand::ResetZoom => self.reset_zoom(ctx),
            PaletteCommand::ToggleWideCanvas => self.toggle_wide_canvas(),
            PaletteCommand::IconNova => self.set_icon_style(ctx, brand::BrandIconStyle::Nova),
            PaletteCommand::IconDocument => {
                self.set_icon_style(ctx, brand::BrandIconStyle::Document)
            }
            PaletteCommand::IconCapsule => self.set_icon_style(ctx, brand::BrandIconStyle::Capsule),
            PaletteCommand::IconCustom => self.pick_custom_icon(ctx),
            PaletteCommand::IndexProject => self.ingest_current_project(),
            PaletteCommand::VerifyVault => self.verify_vault_integrity(),
        }
    }

    fn select_by_id(&mut self, id: &str) {
        if let Some(index) = self.capsule_index_by_id(id) {
            self.select_page(index);
            self.view = View::Page;
        }
    }

    /// Runs IMAP sync in the background: the network round-trip (TLS connect,
    /// folder scan, body fetches) takes seconds to minutes, and v2.3 ran it
    /// Remembers the open page (by Message-ID) and the active view so the
    /// next launch reopens the same session. Writes at most once per change,
    /// never per frame.
    fn persist_session(&mut self) {
        let page_id = self
            .selected
            .and_then(|index| self.vault.capsules.get(index))
            .map(|capsule| capsule.message_id.clone());
        let view_key = self.view.storage_key().to_string();
        if self.ui_state.last_page_id.as_deref() != page_id.as_deref()
            || self.ui_state.last_view.as_deref() != Some(view_key.as_str())
        {
            self.ui_state.last_page_id = page_id;
            self.ui_state.last_view = Some(view_key);
            self.ui_state.save();
        }
    }

    /// Dispatches the IMAP sync to a worker thread instead of running it
    /// on the UI thread — the whole interface froze mid-sync. The result
    /// lands through a channel polled in [`Self::poll_imap_sync`].
    fn trigger_imap_sync(&mut self) {
        if !self.imap_config.enabled {
            self.show_imap_modal = true;
            return;
        }
        if self.imap_job.is_some() {
            self.toast(t(self.locale, Key::ImapSyncing));
            return;
        }

        self.imap_status = sync_imap::SyncStatus::Syncing;
        self.imap_last_sync = Some(Instant::now());
        let engine =
            sync_imap::ImapSyncEngine::new(self.imap_config.clone(), self.vault.dir.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("imap-sync".into())
            .spawn(move || {
                let _ = tx.send(engine.run_sync());
            })
            .map_err(|e| format!("spawn sync: {e}"))
            .ok();
        self.imap_job = Some(rx);
    }

    /// Drains the background sync channel and lands the outcome on the UI
    /// thread: status pill, toast, vault reload.
    fn poll_imap_sync(&mut self) {
        let Some(rx) = &self.imap_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("sync thread died".into()),
        };
        self.imap_job = None;
        match result {
            Ok(msg) => {
                self.imap_status = sync_imap::SyncStatus::Success(msg.clone());
                self.toast(msg);
                self.reload();
            }
            Err(err) => {
                self.imap_status = sync_imap::SyncStatus::Error(err.clone());
                self.toast(format!("{}: {err}", t(self.locale, Key::ImapErrorToast)));
            }
        }
    }

    /// `auto_sync`: sync once shortly after startup, then every 15 minutes
    /// while the setting stays on. Manual "Sync Now" ignores this entirely.
    fn maybe_autosync(&mut self) {
        if !self.imap_config.enabled || !self.imap_config.auto_sync {
            return;
        }
        if self.imap_job.is_some() {
            return;
        }
        let interval = Duration::from_secs(15 * 60);
        if self
            .imap_last_sync
            .map(|t| t.elapsed() < interval)
            .unwrap_or(false)
        {
            return;
        }
        self.trigger_imap_sync();
    }

    fn execute_cothink(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(capsule) = self.vault.capsules.get(index) else {
            return;
        };

        let mut csv_data = Vec::new();
        for att in &capsule.attachments {
            if att.name.ends_with(".csv") || att.mime_type.contains("csv") {
                csv_data.push((att.name.as_str(), att.content.as_str()));
            }
        }

        let outcome = cothinker::generate_cothink(
            self.cothink_mode,
            &capsule.subject,
            &capsule.blocks,
            &csv_data,
            &self.cothink_focus,
        );

        match outcome {
            cothinker::CoThinkOutcome::OpponentBlock(b) => {
                let capsule = &mut self.vault.capsules[index];
                if let Some(pos) = capsule
                    .blocks
                    .iter()
                    .position(|blk| blk["type"] == "ai_opponent_block")
                {
                    capsule.blocks[pos] = b;
                } else {
                    capsule.blocks.insert(0, b);
                }
                self.dirty = true;
                self.last_edit = Instant::now();
                self.bump_revision();
                self.mark_links_dirty();
                self.toast(t(self.locale, Key::CoThinkWorked));
            }
            cothinker::CoThinkOutcome::CalloutBlock(b) => {
                let capsule = &mut self.vault.capsules[index];
                capsule.blocks.insert(0, b);
                self.dirty = true;
                self.last_edit = Instant::now();
                self.bump_revision();
                self.mark_links_dirty();
                self.toast(t(self.locale, Key::CoThinkWorked));
            }
            cothinker::CoThinkOutcome::ReplyCapsule {
                subject, blocks, ..
            } => {
                let parent_id = Some(capsule.message_id.clone());
                self.create_reply_capsule(parent_id, &subject, blocks);
            }
        }
    }

    fn create_reply_capsule(
        &mut self,
        parent_id: Option<String>,
        subject: &str,
        blocks: Vec<Value>,
    ) {
        if !self.save_selected() {
            return;
        }
        match self.vault.create_page(parent_id) {
            Ok(index) => {
                if let Some(capsule) = self.vault.capsules.get_mut(index) {
                    capsule.subject = subject.trim().to_string();
                    capsule.blocks = blocks;
                }
                self.selected = Some(index);
                self.dirty = true;
                self.status = t(self.locale, Key::ReplyCapsuleCreated).to_string();
                self.status_error = false;
                self.save_selected();
                self.refresh_links();
                self.toast(t(self.locale, Key::ReplyCapsuleCreated));
            }
            Err(err) => {
                self.status = err;
                self.status_error = true;
            }
        }
    }
}

/// Issue #80 phase 2: convert HTML page source into native blocks, tag each
/// with its source cid (so re-importing the same file replaces the earlier
/// expansion instead of duplicating it) and prepend a localized notice that
/// the import is simplified. Empty or script/style-only HTML yields an empty
/// vector, letting callers fail before touching the page.
fn html_import_blocks(html: &str, source_cid: &str, locale: Locale) -> Vec<Value> {
    let mut native_blocks = importers::html::html_to_blocks(html);
    if native_blocks.is_empty() {
        return native_blocks;
    }
    for block in &mut native_blocks {
        if let Some(data) = block.get_mut("data").and_then(Value::as_object_mut) {
            data.insert("source_cid".to_string(), json!(source_cid));
            data.insert("imported_from".to_string(), json!("html"));
        }
    }
    let mut notice = blocks::BlockKind::Callout.block(locale);
    notice["data"]["title"] = json!("HTML");
    notice["data"]["content"] = json!(t(locale, Key::HtmlPageImportNotice));
    notice["data"]["icon"] = json!("info");
    notice["data"]["tone"] = json!("amber");
    notice["data"]["source_cid"] = json!(source_cid);
    notice["data"]["imported_from"] = json!("html");
    native_blocks.insert(0, notice);
    native_blocks
}

#[cfg(test)]
mod app_tests {
    use super::*;

    #[test]
    fn hobonichi_templates_have_expected_blocks() {
        let (subject, blocks) = hobonichi_day(Locale::En, "2026-12-16");
        assert_eq!(subject, "2026-12-16");
        assert_eq!(blocks.len(), 8);
        assert_eq!(hobonichi_week(Locale::Ru).1.len(), 17);
        assert_eq!(hobonichi_month(Locale::En).1.len(), 2);
        assert_eq!(hobonichi_year(Locale::En).1.len(), 25);
    }

    #[test]
    fn open_today_creates_once_and_reselects() {
        let (mut app, dir) = test_app();
        app.open_today();
        let first = app.selected.expect("today page selected");
        let count = app.vault.capsules.len();
        app.open_today();
        assert_eq!(app.selected, Some(first));
        assert_eq!(app.vault.capsules.len(), count, "no duplicate day page");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn adjacent_day_walks_the_diary_without_duplicates() {
        let (mut app, dir) = test_app();
        app.open_today();
        let today = app.selected.expect("today selected");
        app.open_adjacent_day(1);
        let tomorrow = app.selected.expect("tomorrow selected");
        assert_ne!(today, tomorrow);
        let count = app.vault.capsules.len();
        app.open_adjacent_day(-1);
        assert_eq!(app.selected, Some(today), "back to the same today page");
        app.open_day_offset(1);
        assert_eq!(app.selected, Some(tomorrow), "tomorrow re-selected");
        assert_eq!(app.vault.capsules.len(), count, "no duplicate day pages");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn test_app() -> (NativeApp, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "cc_ui_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = NativeApp::new(cli::Launch {
            vault: Some(dir.clone()),
            // Pin the view: `ui_state.last_view` lives in the shared user
            // data dir, so parallel tests would otherwise race each other
            // through it (one opens Planning, another asserts Page).
            view: Some(View::Page),
            ..Default::default()
        });
        // Tests run many headless frames in parallel on a loaded machine. A
        // background vault watcher can see the test's own writes and, once
        // 700 ms elapse between frames, reload mid-test and bump the revision
        // (making idle-frame assertions flaky). Watcher behaviour has its own
        // unit tests in watch.rs; app tests need a deterministic vault.
        app.watcher = None;
        app.external_pending = false;
        (app, dir)
    }

    /// One full app frame driven headlessly, exactly like eframe does it
    /// (`Context::run_ui` → `App::ui`).
    fn run_frame(ctx: &egui::Context, app: &mut NativeApp, raw: egui::RawInput) {
        let mut out = ctx.run_ui(raw, |ui| app.frame_ui(ui));
        // Headless: drop texture updates instead of painting them.
        out.textures_delta.clear();
    }

    /// Move, press and release the primary button at `pos`.
    fn click(ctx: &egui::Context, app: &mut NativeApp, raw: &mut egui::RawInput, pos: egui::Pos2) {
        raw.events.push(egui::Event::PointerMoved(pos));
        run_frame(ctx, app, raw.clone());
        raw.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        run_frame(ctx, app, raw.clone());
        raw.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        run_frame(ctx, app, raw.clone());
        raw.events.clear();
    }

    fn close_overlays(app: &mut NativeApp) {
        app.palette.open = false;
        app.confirm_delete = false;
        app.show_mcp_modal = false;
        app.show_imap_modal = false;
        app.show_cothink_modal = false;
        app.show_faq_modal = false;
        app.show_verify_modal = false;
        app.show_integrations = false;
    }

    fn tiny_test_png() -> Vec<u8> {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 3, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9, 1, 2, 3])
                .unwrap();
        }
        png
    }

    /// v1.12.3: OCR with nothing installed must not dead-end in a toast — it
    /// opens the Integrations modal where the fix (a download) lives.
    #[test]
    fn missing_ocr_opens_integrations() {
        let (mut app, dir) = test_app();
        let ctx = egui::Context::default();
        if app
            .components
            .ready(crate::components::ComponentId::OcrEngine)
            && app
                .components
                .ready(crate::components::ComponentId::OcrModel)
        {
            // Real components installed on this machine — the branch is
            // unreachable here; skip rather than lie.
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        app.start_ocr("scan.png", vec![0xFF; 64], &ctx);
        assert!(
            app.show_integrations,
            "OCR without components must open Integrations"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// v1.12.3: the same contract for TTS ("Озвучить страницу").
    #[test]
    fn missing_tts_opens_integrations() {
        let (mut app, dir) = test_app();
        if app
            .components
            .ready(crate::components::ComponentId::TtsVoiceIrina)
            && app
                .components
                .ready(crate::components::ComponentId::TtsRuntime)
        {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        app.speak_selected_page();
        assert!(
            app.show_integrations,
            "TTS without components must open Integrations"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// v1.12.3: opening a PDF without the pdfium component opens Integrations.
    #[test]
    fn missing_pdf_engine_opens_integrations() {
        let (mut app, dir) = test_app();
        if app
            .components
            .ready(crate::components::ComponentId::PdfEngine)
        {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        app.open_viewer("doc.pdf", "application/pdf", b"%PDF-".to_vec());
        assert!(app.viewer.is_none(), "no engine - no overlay");
        assert!(app.show_integrations);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// v1.12.3: an imported .eml page shows its image attachments inline —
    /// the draw pass must populate the preview cache for the PNG.
    #[test]
    fn imported_page_previews_attachments() {
        use base64::Engine as _;
        let ctx = egui::Context::default();
        let mut capsule = Capsule::blank("preview-test".into(), "x.eml".into(), "Scan".into());
        capsule.native = false;
        let png = tiny_test_png();
        capsule.attachments.push(crate::mime::Attachment {
            name: "scan.png".into(),
            cid: "scan@capsuleos".into(),
            mime_type: "image/png".into(),
            content: String::new(),
            size_bytes: png.len(),
            raw_b64: Some(base64::engine::general_purpose::STANDARD.encode(&png)),
        });
        let mut previews = crate::preview::PreviewCache::default();
        let key = crate::preview::preview_key(&capsule.message_id, &capsule.attachments[0]);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(raw, |ui| {
            let action = draw_document(
                ui,
                &mut capsule,
                &[],
                Locale::En,
                &LinkContext::default(),
                None,
                false,
                &mut previews,
                None,
                None,
                true,
                None,
            );
            assert!(action.attachments.is_empty());
        });
        // Headless: the preview texture upload has nowhere to go.
        frame.textures_delta.clear();
        assert!(
            previews.get(&key).is_some(),
            "PNG attachment must get an inline preview"
        );
    }

    /// Regression for "clicking Integrations does nothing at all": sweeping
    /// the title bar with a synthetic mouse must find the ⚙ chip and open the
    /// integrations modal. Runs the REAL `frame_ui` end to end.
    #[test]
    fn titlebar_chip_click_opens_integrations() {
        let (mut app, dir) = test_app();
        let ctx = egui::Context::default();
        let width = 1280.0;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0));
        let mut raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        for _ in 0..4 {
            run_frame(&ctx, &mut app, raw.clone());
        }
        assert!(!app.show_integrations);

        // Title bar right block (right-to-left): [caption buttons][6][Info][⌘]
        // [⚙ Integrations][MCP]… — sweep past the captions until something opens
        // the integrations modal.
        let y = crate::chrome::TITLEBAR_HEIGHT / 2.0;
        let mut found_at = None;
        for offset in (140..=266).step_by(2) {
            close_overlays(&mut app);
            run_frame(&ctx, &mut app, raw.clone());
            let pos = egui::pos2(width - offset as f32, y);
            click(&ctx, &mut app, &mut raw, pos);
            if app.show_integrations {
                found_at = Some(pos);
                break;
            }
        }
        assert!(
            found_at.is_some(),
            "no click in the title bar opened the Integrations modal"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn compact_mobile_viewport_single_column_drawer_mode() {
        let (mut app, dir) = test_app();
        app.view = View::Page;
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(380.0, 800.0),
            )),
            ..Default::default()
        };

        // 1. Initial frame in compact mobile portrait
        app.ui_state.sidebar_collapsed = false;
        run_frame(&ctx, &mut app, raw.clone());
        assert!(!app.ui_state.sidebar_collapsed);

        // 2. Creating or selecting a page in compact mode auto-collapses sidebar into drawer
        app.new_page(None);
        app.ui_state.sidebar_collapsed = true;
        run_frame(&ctx, &mut app, raw.clone());

        assert!(app.ui_state.sidebar_collapsed);
        assert_eq!(app.view, View::Page);
        assert!(app.selected.is_some());

        // 3. Document view renders cleanly headlessly without panic
        run_frame(&ctx, &mut app, raw.clone());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn verify_vault_command_shows_broken_link_report() {
        let (mut app, dir) = test_app();
        let capsule_dir = dir.join(".capsule");
        std::fs::create_dir_all(&capsule_dir).unwrap();
        let eml = concat!(
            "Message-ID: <root@test.local>\r\n",
            "Subject: Root Overview\r\n",
            "Content-Type: multipart/alternative; boundary=\"X\"\r\n",
            "\r\n",
            "--X\r\n",
            "Content-Type: application/json; name=\"canvas_state.json\"\r\n",
            "Content-Disposition: inline; filename=\"canvas_state.json\"\r\n",
            "\r\n",
            "{\"blocks\":[{\"type\":\"paragraph\",\"data\":{\"text\":\"See [[Missing Page]]\"}}]}\r\n",
            "--X--\r\n",
        );
        std::fs::write(capsule_dir.join("root.eml"), eml).unwrap();

        let ctx = egui::Context::default();
        app.run_command(&ctx, PaletteCommand::VerifyVault);

        assert!(app.show_verify_modal, "verify command opens the report modal");
        let report = app
            .verify_report
            .as_ref()
            .expect("verify result stored")
            .as_ref()
            .expect("verification succeeded");
        assert_eq!(report.total_capsules, 1);
        assert_eq!(report.broken_links.len(), 1, "broken [[Missing Page]] detected");
        assert!(!report.is_success());

        // The report modal must render headlessly without panicking.
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        run_frame(&ctx, &mut app, raw);

        let _ = std::fs::remove_dir_all(dir);
    }

    fn frame_input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        }
    }

    /// C2: an empty idle window must not ask egui for another frame; an
    /// active toast or a running OCR job must.
    #[test]
    fn idle_frame_requests_no_repaint_but_toast_and_job_do() {
        let (mut app, dir) = test_app();
        let ctx = egui::Context::default();
        let raw = frame_input();
        // Warm up fonts/layout/zoom/title once; immediate repaint requests
        // make egui settle over two passes, so assert a steady idle frame.
        for _ in 0..4 {
            run_frame(&ctx, &mut app, raw.clone());
        }
        assert!(
            !ctx.has_requested_repaint(),
            "empty idle frame must not schedule a repaint: {:?}",
            ctx.repaint_causes()
        );

        app.toast("hello");
        run_frame(&ctx, &mut app, raw.clone());
        assert!(
            ctx.has_requested_repaint(),
            "active toast must schedule a repaint"
        );

        app.toast = None;
        // Let the toast's immediate repaint settle before asserting idle.
        run_frame(&ctx, &mut app, raw.clone());
        run_frame(&ctx, &mut app, raw.clone());
        assert!(
            !ctx.has_requested_repaint(),
            "cleared toast returns to idle: {:?}",
            ctx.repaint_causes()
        );

        let (_tx, rx) = std::sync::mpsc::channel();
        app.ocr_job = Some(OcrJob {
            target: String::new(),
            file: "scan.png".to_string(),
            started: Instant::now(),
            engine_ready: false,
            rx,
        });
        run_frame(&ctx, &mut app, raw.clone());
        assert!(
            ctx.has_requested_repaint(),
            "running OCR job must schedule a repaint"
        );
        app.ocr_job = None;
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C3: the "edited Nm ago" caption stat'ed the .eml every frame before;
    /// repeated frames now reuse the cached mtime, and page switch / save
    /// refresh it once.
    #[test]
    fn edited_hint_metadata_is_cached_between_frames() {
        let (mut app, dir) = test_app();
        app.open_today();
        let ctx = egui::Context::default();
        let raw = frame_input();
        run_frame(&ctx, &mut app, raw.clone());
        assert!(app.relative_time_shown, "edited caption is on screen");
        let first_reads = app.edited_meta_reads;
        assert!(first_reads >= 1);

        for _ in 0..4 {
            run_frame(&ctx, &mut app, raw.clone());
        }
        assert_eq!(
            app.edited_meta_reads, first_reads,
            "idle frames must not re-stat the .eml"
        );

        // Typing changes blocks, not the file mtime: no new stat.
        app.record_change();
        run_frame(&ctx, &mut app, raw.clone());
        assert_eq!(app.edited_meta_reads, first_reads);

        // Saving writes the file: one fresh stat on the next frame.
        assert!(app.save_selected());
        run_frame(&ctx, &mut app, raw.clone());
        assert_eq!(app.edited_meta_reads, first_reads + 1);
        run_frame(&ctx, &mut app, raw.clone());
        assert_eq!(app.edited_meta_reads, first_reads + 1);

        // Switching to another page re-reads its mtime once.
        app.new_page(None);
        run_frame(&ctx, &mut app, raw.clone());
        assert_eq!(app.edited_meta_reads, first_reads + 2);

        let _ = std::fs::remove_dir_all(dir);
    }

    /// C1: derived memos (PageTree, word/thread stats, id→index, title) are
    /// rebuilt once per revision, not per frame.
    #[test]
    fn revision_memos_rebuild_once_per_mutation() {
        let (mut app, dir) = test_app();
        app.open_today();
        let ctx = egui::Context::default();
        let raw = frame_input();
        run_frame(&ctx, &mut app, raw.clone());
        run_frame(&ctx, &mut app, raw.clone());
        let builds = app.tree_builds;
        let stats = app.stats_computes;

        for _ in 0..4 {
            run_frame(&ctx, &mut app, raw.clone());
        }
        assert_eq!(app.tree_builds, builds, "no PageTree rebuild on idle frames");
        assert_eq!(
            app.stats_computes, stats,
            "no word/thread recount on idle frames"
        );

        let index = app.selected.expect("page selected");
        let id = app.vault.capsules[index].message_id.clone();
        assert_eq!(app.capsule_index_by_id(&id), Some(index));
        assert_eq!(app.vault_words(), app.vault_stats().0);

        let before_rev = app.revision;
        app.record_change();
        assert!(app.revision > before_rev, "mutation bumps revision");
        run_frame(&ctx, &mut app, raw.clone());
        run_frame(&ctx, &mut app, raw.clone());
        assert_eq!(app.tree_builds, builds + 1);
        assert_eq!(app.stats_computes, stats + 1);

        // Title memo follows the revision, not a per-frame linear scan.
        app.vault.capsules[index].subject = "Memo Title Check".to_string();
        app.record_change();
        run_frame(&ctx, &mut app, raw.clone());
        assert!(
            app.window_title.contains("Memo Title Check"),
            "window title refreshes after the subject change: {}",
            app.window_title
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    /// C4: autosave updates only the saved page's BM25 doc + snippet text;
    /// the full link/backlink/related rebuild is debounced (or triggered by
    /// an active search query), so typing does not rebuild the index per save.
    #[test]
    fn incremental_autosave_debounces_full_link_rebuild() {
        let (mut app, dir) = test_app();
        app.open_today();
        let ctx = egui::Context::default();
        let raw = frame_input();
        run_frame(&ctx, &mut app, raw.clone());
        let base = app.link_refreshes;
        let index = app.selected.expect("page selected");
        let page_id = app.vault.capsules[index].message_id.clone();

        // Simulate ten seconds of typing with autosave after each burst.
        for i in 0..20 {
            let text = format!("typing burst {i} zebraquux");
            app.vault.capsules[index].blocks.push(json!({
                "id": format!("s8_p{i}"),
                "type": "paragraph",
                "data": { "text": text }
            }));
            app.record_change();
            assert!(app.save_selected());
            app.maybe_refresh_links(Instant::now());
        }
        assert_eq!(
            app.link_refreshes, base,
            "full link rebuild must stay deferred while typing"
        );

        // BM25 was updated incrementally for the saved page.
        let hits = app.search_index.rank("zebraquux");
        assert!(
            hits.iter().any(|hit| hit.id == page_id),
            "saved page searchable without a full index rebuild"
        );
        assert_eq!(app.search_index.doc_count(), app.vault.capsules.len());
        assert!(app.vault_words() > 0);

        // After the 500 ms debounce window the single full rebuild runs.
        let due = app.links_due.expect("debounce deadline scheduled");
        app.maybe_refresh_links(due + Duration::from_millis(1));
        assert_eq!(app.link_refreshes, base + 1);
        app.maybe_refresh_links(due + Duration::from_millis(200));
        assert_eq!(app.link_refreshes, base + 1, "no extra rebuild");

        // An active search query flushes a pending rebuild immediately.
        app.vault.capsules[index].blocks.push(json!({
            "id": "s8_p_extra",
            "type": "paragraph",
            "data": { "text": "another token orion" }
        }));
        app.record_change();
        assert!(app.save_selected());
        app.search = "orion".to_string();
        app.maybe_refresh_links(Instant::now());
        assert_eq!(app.link_refreshes, base + 2);
        app.search.clear();

        let _ = std::fs::remove_dir_all(dir);
    }

    /// A7: attaching a file is an undo step; Ctrl+Z removes the attachment and
    /// redo brings it back.
    #[test]
    fn attach_then_undo_removes_attachment() {
        let (mut app, dir) = test_app();
        app.new_page(None);
        app.sync_snapshot();
        let index = app.selected.expect("page selected");
        assert!(app.vault.capsules[index].attachments.is_empty());
        app.vault.capsules[index]
            .attachments
            .push(mime::Attachment {
                name: "spec.pdf".into(),
                cid: "spec-pdf@capsuleos".into(),
                mime_type: "application/pdf".into(),
                content: String::new(),
                size_bytes: 128,
                raw_b64: Some("JVBERi0=".into()),
            });
        app.record_change();
        assert_eq!(app.vault.capsules[index].attachments.len(), 1);
        app.undo();
        assert!(
            app.vault.capsules[index].attachments.is_empty(),
            "undo must remove the attached file"
        );
        app.redo();
        assert_eq!(
            app.vault.capsules[index].attachments.len(),
            1,
            "redo must restore the attachment"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A7: a canvas stroke is an undo step; Ctrl+Z restores the previous canvas.
    #[test]
    fn canvas_edit_then_undo_reverts_the_edit() {
        let (mut app, dir) = test_app();
        app.new_page(None);
        app.sync_snapshot();
        let index = app.selected.expect("page selected");
        assert!(app.vault.capsules[index].page_canvas.is_none());
        app.vault.capsules[index].page_canvas = Some(json!({
            "elements": [{"kind": "stroke", "points": [[1.0, 2.0], [3.0, 4.0]]}],
            "snap": false
        }));
        app.record_change();
        assert_eq!(
            app.vault.capsules[index].page_canvas.as_ref().unwrap()["elements"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        app.undo();
        assert!(
            app.vault.capsules[index].page_canvas.is_none(),
            "undo must revert the canvas stroke"
        );
        app.redo();
        assert_eq!(
            app.vault.capsules[index].page_canvas.as_ref().unwrap()["elements"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "redo must restore the stroke"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A7 snapshot JSON round-trip: attachments and page_canvas survive the
    /// serialization the history store persists between steps.
    #[test]
    fn page_snapshot_round_trips_attachments_and_canvas() {
        let mut capsule = Capsule::blank("snap@test".into(), "snap.eml".into(), "Snap".into());
        capsule.attachments.push(mime::Attachment {
            name: "scan.pdf".into(),
            cid: "scan-pdf@capsuleos".into(),
            mime_type: "application/pdf".into(),
            content: "lossy".into(),
            size_bytes: 42,
            raw_b64: Some("JVBERi0=".into()),
        });
        capsule.page_canvas = Some(json!({"elements": [{"kind": "stroke"}], "snap": true}));
        let snapshot = PageSnapshot::of(&capsule);
        let raw = snapshot_to_string(&snapshot);
        let restored = snapshot_from_string(&raw).expect("snapshot parses");
        assert!(same_snapshot(&snapshot, &restored));
        assert_eq!(restored.attachments.len(), 1);
        assert_eq!(restored.attachments[0].name, "scan.pdf");
        assert_eq!(restored.attachments[0].raw_b64.as_deref(), Some("JVBERi0="));
        assert!(restored.page_canvas.is_some());

        // Legacy history entries without the new keys still parse.
        let legacy = json!({
            "subject": "Snap",
            "tags": [],
            "status": "Active",
            "blocks": []
        })
        .to_string();
        let parsed = snapshot_from_string(&legacy).expect("legacy snapshot parses");
        assert!(parsed.attachments.is_empty());
        assert!(parsed.page_canvas.is_none());
    }

    /// B1: the Project view renders a project vault (index.eml + state) and a
    /// plain vault (empty state) headlessly without panicking; the shell wires
    /// the palette/nav view switch.
    #[test]
    fn project_view_renders_project_and_empty_state() {
        let root = std::env::temp_dir().join(format!(
            "cc_project_view_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let vault_dir = root.join(".capsule");
        std::fs::create_dir_all(&vault_dir).unwrap();
        let mut index = Capsule::blank(
            "<project-index-demo@capsuleos.local>".into(),
            "index.eml".into(),
            "📦 demo (Overview)".into(),
        );
        index.blocks = vec![json!({
            "id": "c1",
            "type": "callout",
            "data": {"icon": "info", "text": "Ecosystem: Rust (Cargo)\nRoot path: /tmp/demo"}
        })];
        std::fs::write(vault_dir.join("index.eml"), mime::assemble_eml(&index)).unwrap();
        let state = project_parser::IndexState {
            version: 1,
            project_name: "demo".into(),
            files: HashMap::new(),
        };
        std::fs::write(
            vault_dir.join(".index_state.json"),
            serde_json::to_string(&state).unwrap(),
        )
        .unwrap();

        // The shell accepts `--view project` without entering a frame (frames
        // persist the active view into the user's ui_state.json).
        let app = NativeApp::new(cli::Launch {
            vault: Some(vault_dir.clone()),
            view: Some(View::Project),
            ..Default::default()
        });
        assert_eq!(app.view, View::Project);
        drop(app);

        // Render the dashboard through the real draw pass on a scratch state.
        let vault = Vault::load(vault_dir.clone());
        let mut project_state = views::project::ProjectState::default();
        project_state.observe_view(View::Project);
        let ctx = egui::Context::default();
        let raw = frame_input();
        {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let action = views::project::draw(
                    ui,
                    &vault,
                    &mut project_state,
                    Locale::En,
                    0,
                );
                assert!(action.project.is_none(), "no action without a click");
            });
            out.textures_delta.clear();
        }
        assert!(project_state.scan_count >= 1, "project dashboard built");
        {
            let dashboard = project_state.dashboard(&vault, 0, false);
            assert!(dashboard.is_project);
            assert_eq!(dashboard.project_name, "demo");
        }
        let _ = std::fs::remove_dir_all(root);

        // Plain vault: same view must show the empty state, not a panic.
        let plain_root = std::env::temp_dir().join(format!(
            "cc_project_view_plain_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&plain_root).unwrap();
        let plain = Vault::load(plain_root.join("plain-vault"));
        let mut plain_state = views::project::ProjectState::default();
        plain_state.observe_view(View::Project);
        {
            let mut out = ctx.run_ui(raw, |ui| {
                let _ = views::project::draw(ui, &plain, &mut plain_state, Locale::En, 0);
            });
            out.textures_delta.clear();
        }
        let dashboard = plain_state.dashboard(&plain, 0, false);
        assert!(!dashboard.is_project);
        let _ = std::fs::remove_dir_all(plain_root);
    }

    /// #79 regression: confirmed block deletion goes through
    /// `confirm_block` -> `confirm_delete_now` -> `delete_block_now` and
    /// really removes the block from the open page (the v2.14 bug was that
    /// `EditorAction::absorb` dropped `delete_block` before this point).
    #[test]
    fn confirming_block_delete_removes_the_block() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        app.new_page(None);
        let page_index = app.selected.expect("new page is selected");
        app.vault.capsules[page_index].blocks.push(serde_json::json!({
            "id": "blk_delete_regression",
            "type": "paragraph",
            "data": { "text": "second block" }
        }));
        let before = app.vault.capsules[page_index].blocks.len();
        assert!(before >= 2);
        let target = before - 1; // the block we just pushed (last)

        // What the document view delivers after the trash button is clicked.
        app.confirm_block = Some(target);
        assert!(app.confirm_delete || app.confirm_block.is_some());
        let (title, body) = app.delete_confirmation_texts();
        assert!(!title.is_empty() && !body.is_empty(), "confirm modal has text");

        app.confirm_delete_now();
        assert!(!app.confirm_delete, "confirm flag cleared");
        assert!(app.confirm_block.is_none(), "block confirm cleared");
        let after = app.vault.capsules[page_index].blocks.len();
        assert_eq!(after, before - 1, "block removed from the page");
        assert!(app.dirty, "page marked dirty");
        assert!(
            !app.vault.capsules[page_index].blocks.iter().any(|b| b
                .get("id")
                .and_then(|v| v.as_str())
                == Some("blk_delete_regression")),
            "removed block is gone"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C6: bulk delete goes through the existing confirm-delete flow, shows
    /// the selection count in localized text, and Confirm removes every
    /// selected page (not just the open one) and clears the selection.
    #[test]
    fn bulk_delete_confirm_deletes_every_selected_page() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        for _ in 0..3 {
            app.new_page(None);
        }
        assert_eq!(app.vault.capsules.len(), 3);
        let ids: Vec<String> = app
            .vault
            .capsules
            .iter()
            .map(|capsule| capsule.message_id.clone())
            .collect();
        let files: Vec<std::path::PathBuf> = app
            .vault
            .capsules
            .iter()
            .map(|capsule| dir.join(&capsule.file_name))
            .collect();

        // No multi-selection: the modal keeps the single-page wording.
        app.multi_selected.clear();
        assert_eq!(
            app.delete_confirmation_texts().0,
            t(Locale::En, Key::DeletePage)
        );

        app.multi_selected.toggle(&ids[0]);
        app.multi_selected.toggle(&ids[2]);
        let ctx = egui::Context::default();
        app.run_command(&ctx, PaletteCommand::DeletePage);
        assert!(app.confirm_delete, "palette delete opens confirm modal");
        let (title, body) = app.delete_confirmation_texts();
        assert_eq!(title, "Delete selected pages (2)");
        assert_eq!(body, "2 pages. Files will be moved to the trash.");
        assert!(!title.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)));

        app.confirm_delete_now();
        assert!(!app.confirm_delete);
        assert_eq!(app.vault.capsules.len(), 1, "only the unselected page stays");
        assert_eq!(app.vault.capsules[0].message_id, ids[1]);
        assert!(app.multi_selected.is_empty(), "selection cleared after delete");
        assert!(!files[0].exists(), "selected file 1 removed");
        assert!(!files[2].exists(), "selected file 2 removed");
        assert!(files[1].exists(), "unselected file untouched");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C6: a reload drops ids of pages that vanished from the vault.
    #[test]
    fn multi_selection_is_pruned_after_reload() {
        let (mut app, dir) = test_app();
        app.new_page(None);
        app.new_page(None);
        let ids: Vec<String> = app
            .vault
            .capsules
            .iter()
            .map(|capsule| capsule.message_id.clone())
            .collect();
        app.multi_selected.toggle(&ids[0]);
        app.multi_selected.toggle(&ids[1]);
        let file = dir.join(&app.vault.capsules[0].file_name);
        std::fs::remove_file(file).unwrap();
        app.reload();
        app.ensure_memos();
        assert_eq!(
            app.multi_selected.ids(),
            &[ids[1].clone()],
            "vanished pages are pruned after reload"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C6: context menu bulk actions apply to the whole multi-selection when
    /// the clicked row belongs to it.
    #[test]
    fn context_menu_bulk_duplicate_and_pin_apply_to_whole_selection() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        app.new_page(None);
        app.new_page(None);
        let ids: Vec<String> = app
            .vault
            .capsules
            .iter()
            .map(|capsule| capsule.message_id.clone())
            .collect();
        app.multi_selected.toggle(&ids[0]);
        app.multi_selected.toggle(&ids[1]);
        assert_eq!(app.menu_target_indices(0), vec![0, 1]);
        assert_eq!(app.menu_target_indices(1), vec![0, 1]);

        // TogglePin pins both; a second toggle unpins both.
        app.handle_page_context_action(&egui::Context::default(), views::sidebar::PageContextAction::TogglePin, 0);
        assert!(app.ui_state.pinned_ids.contains(&ids[0]));
        assert!(app.ui_state.pinned_ids.contains(&ids[1]));
        app.handle_page_context_action(&egui::Context::default(), views::sidebar::PageContextAction::TogglePin, 1);
        assert!(!app.ui_state.pinned_ids.contains(&ids[0]));
        assert!(!app.ui_state.pinned_ids.contains(&ids[1]));

        // Duplicate copies both selected pages and selects the last copy.
        app.handle_page_context_action(&egui::Context::default(), views::sidebar::PageContextAction::Duplicate, 0);
        assert_eq!(app.vault.capsules.len(), 4);
        assert!(app
            .vault
            .capsules
            .iter()
            .filter(|capsule| capsule.subject.ends_with("(copy)"))
            .count()
            == 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// B3 pipeline: save the current planning view from the palette prompt
    /// (empty names rejected with a toast) → sidebar list shows it → clicking
    /// the row applies mode+filters and opens Planning → trash deletes it.
    #[test]
    fn saved_view_save_list_apply_delete_pipeline() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        app.ui_state.sidebar_collapsed = false;
        app.view = View::Page;
        let ctx = egui::Context::default();

        app.planning.mode = views::planning_view::Mode::Gantt;
        app.planning.filters.status = "open".into();
        app.planning.filters.text = "roadmap".into();

        app.run_command(&ctx, PaletteCommand::SavePlanningView);
        assert!(app.save_view_prompt.is_some(), "palette opens name prompt");

        // Whitespace name is rejected with a toast and creates no page.
        app.save_view_prompt = Some("   ".into());
        app.confirm_save_view_prompt();
        assert!(app.save_view_prompt.is_some(), "prompt stays open on empty");
        assert!(app.saved_views.is_empty());
        assert!(app.vault.capsules.is_empty());
        assert_eq!(
            app.toast.as_ref().map(|(text, _)| text.as_str()),
            Some(t(Locale::En, Key::ViewNameEmpty))
        );

        // A trimmed name saves a view page and refreshes the sidebar list.
        app.save_view_prompt = Some("  Roadmap now  ".into());
        app.confirm_save_view_prompt();
        assert!(app.save_view_prompt.is_none());
        assert_eq!(app.saved_views.len(), 1);
        let saved = app.saved_views[0].clone();
        assert_eq!(saved.name, "Roadmap now");
        assert_eq!(saved.mode, views::planning_view::Mode::Gantt);
        assert_eq!(saved.filters.status, "open");
        assert_eq!(saved.filters.text, "roadmap");
        assert_eq!(saved_views::list_saved_views(&app.vault).len(), 1);

        // Draw the real sidebar; the Views section lists the saved view.
        let raw = frame_input();
        for _ in 0..4 {
            run_frame(&ctx, &mut app, raw.clone());
        }
        let row = ctx
            .read_response(egui::Id::new(("saved-view-row", saved.page_id.clone())))
            .expect("saved view row drawn in the sidebar")
            .rect;

        // Mutate the live state, then click the view row to apply the view.
        app.planning.mode = views::planning_view::Mode::Agenda;
        app.planning.filters = crate::planning::TaskFilters {
            text: String::new(),
            status: "all".into(),
            priority: "all".into(),
            due: "all".into(),
            capsule_id: None,
            tag: None,
        };
        app.view = View::Page;
        let mut raw = frame_input();
        click(&ctx, &mut app, &mut raw, row.center());
        assert_eq!(app.view, View::Planning, "view click opens Planning");
        assert_eq!(app.planning.mode, views::planning_view::Mode::Gantt);
        assert_eq!(app.planning.filters.status, "open");
        assert_eq!(app.planning.filters.text, "roadmap");

        // Click the trash icon on the view row: the view and page are gone.
        let trash = ctx
            .read_response(egui::Id::new(("saved-view-delete", saved.page_id.clone())))
            .expect("saved view delete button drawn")
            .rect;
        let mut raw = frame_input();
        click(&ctx, &mut app, &mut raw, trash.center());
        assert!(app.saved_views.is_empty(), "sidebar list refreshes after delete");
        assert!(saved_views::list_saved_views(&app.vault).is_empty());
        assert!(
            !app.vault
                .capsules
                .iter()
                .any(|capsule| capsule.message_id == saved.page_id),
            "view page removed from the vault"
        );
        assert_eq!(
            app.toast.as_ref().map(|(text, _)| text.as_str()),
            Some(t(Locale::En, Key::ViewDeleted))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Wave 6: C8 move/copy/export/import through the app helpers + B5 user
    /// template save/list/instantiate.
    #[test]
    fn wave6_bundle_copy_move_export_import_and_user_template() {
        let (mut app, dir) = test_app();
        app.create_page_titled("Bundle Root");
        let root_id = app.selected_page_message_id().expect("root selected");
        let child_index = app
            .vault
            .create_page(Some(root_id.clone()))
            .expect("child page");
        app.vault.capsules[child_index].subject = "Bundle Child".into();
        app.vault.capsules[child_index]
            .blocks
            .push(json!({"id": "blk-child", "type": "paragraph", "data": {"text": "child body"}}));
        app.vault.save(child_index).expect("save child");
        app.selected = app.capsule_index_by_id(&root_id);
        app.bump_revision();

        // Vaults are siblings, never nested inside the source vault scanner.
        let outer = std::env::temp_dir().join(format!(
            "cc_wave6_bundle_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let other = outer.join("other-vault");
        std::fs::create_dir_all(&other).unwrap();
        let copied = app.copy_selected_page_to_dir(&other).expect("copy subtree");
        assert_eq!(copied, 2, "root + child copied");
        let copied_eml = std::fs::read_dir(&other)
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .map(|e| e.file_name().to_string_lossy().ends_with(".eml"))
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(copied_eml, 2, "two .eml files landed in the other vault");
        assert!(app.vault.capsules.iter().any(|c| c.subject == "Bundle Root"));

        let zip = outer.join("bundle.zip");
        let exported = app.export_selected_bundle_to(&zip).expect("export bundle");
        assert_eq!(exported, 2);
        assert!(zip.is_file());

        let fourth = outer.join("fourth-vault");
        std::fs::create_dir_all(&fourth).unwrap();
        let moved = app.move_selected_page_to_dir(&fourth).expect("move subtree");
        assert_eq!(moved, 2);
        assert!(
            !app.vault.capsules.iter().any(|c| c.subject == "Bundle Root"),
            "root and child left the source vault"
        );

        let imported = app.import_bundle_from_path(&zip).expect("import bundle");
        assert_eq!(imported, 2);
        assert!(app.vault.capsules.iter().any(|c| c.subject == "Bundle Root"));
        assert!(app.vault.capsules.iter().any(|c| c.subject == "Bundle Child"));

        app.create_page_titled("Recipe");
        let recipe_index = app.selected.expect("recipe selected");
        app.vault.capsules[recipe_index].blocks =
            vec![json!({"id": "blk-step", "type": "paragraph", "data": {"text": "Step 1"}})];
        app.dirty = true;
        assert!(app.save_selected());
        let name = app
            .save_selected_page_as_template()
            .expect("template saved");
        assert_eq!(name, "Recipe");
        let templates = crate::templates::list_templates(&app.vault);
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].name, "Recipe");
        let recipe_blocks = app.vault.capsules[recipe_index].blocks.clone();
        let before = app.vault.capsules.len();
        app.new_page_from_user_template(0);
        assert_eq!(app.vault.capsules.len(), before + 1);
        let created = app.selected.expect("created page selected");
        assert_eq!(app.vault.capsules[created].subject, "Recipe");
        assert_eq!(app.vault.capsules[created].blocks, recipe_blocks);
        assert_eq!(app.view, View::Page);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outer);
    }

    // ---- #80: paste -> blocks wiring ---------------------------------------

    /// Run one frame whose only input is an egui clipboard paste event.
    fn paste_frame(ctx: &egui::Context, app: &mut NativeApp, text: &str) {
        let mut raw = frame_input();
        raw.events.push(egui::Event::Paste(text.to_string()));
        run_frame(ctx, app, raw);
    }

    fn toast_text(app: &NativeApp) -> String {
        app.toast
            .as_ref()
            .map(|(text, _)| text.clone())
            .unwrap_or_default()
    }

    /// Fresh native page in Page view, warmed up so the undo baseline, link
    /// memo and keyboard focus state are settled like a real idle frame.
    fn paste_ready_app(ctx: &egui::Context) -> (NativeApp, std::path::PathBuf, usize) {
        let (mut app, dir) = test_app();
        app.new_page(None);
        app.view = View::Page;
        app.dirty = false;
        for _ in 0..2 {
            run_frame(ctx, &mut app, frame_input());
        }
        let index = app.selected.expect("new page selected");
        (app, dir, index)
    }

    #[test]
    fn structured_markdown_paste_appends_blocks_and_marks_dirty() {
        let ctx = egui::Context::default();
        let (mut app, dir, index) = paste_ready_app(&ctx);
        let before_blocks = app.vault.capsules[index].blocks.clone();
        let before_rev = app.revision;
        assert!(!app.dirty);

        let markdown = "# Title\n\n- [ ] one\n- [x] two\n\n```rust\nfn main() {}\n```";
        paste_frame(&ctx, &mut app, markdown);

        let blocks = &app.vault.capsules[index].blocks;
        assert_eq!(blocks.len(), before_blocks.len() + 3, "heading + todo + code");
        assert_eq!(blocks[..before_blocks.len()], before_blocks[..], "existing blocks stay");
        let appended = &blocks[before_blocks.len()..];
        assert_eq!(
            appended.iter().map(|b| b["type"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["heading", "todo_list", "code_repl"]
        );
        assert_eq!(appended[0]["data"]["text"], "Title");
        assert_eq!(appended[1]["data"]["items"].as_array().unwrap().len(), 2);
        assert_eq!(appended[2]["data"]["language"], "rust");
        for block in appended {
            assert!(
                block["id"].as_str().map(|id| !id.is_empty()).unwrap_or(false),
                "pasted block must carry an id"
            );
        }

        assert!(app.dirty, "paste marks the page dirty");
        assert!(app.revision > before_rev, "paste bumps the vault revision");
        assert!(app.selected == Some(index), "selection stays on the same page");
        let expected_toast = t(app.locale, Key::PastedBlocks).replace("{n}", "3");
        assert_eq!(toast_text(&app), expected_toast);
        assert!(
            !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))),
            "a consumed structured paste must not stay as raw text paste"
        );

        // Same undo path as every other block edit: one snapshot pushed.
        app.undo();
        assert_eq!(
            app.vault.capsules[index].blocks, before_blocks,
            "undo removes the pasted blocks"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn plain_text_paste_without_pending_is_left_alone() {
        let ctx = egui::Context::default();
        let (mut app, dir, index) = paste_ready_app(&ctx);
        let before_blocks = app.vault.capsules[index].blocks.clone();
        let before_rev = app.revision;

        paste_frame(&ctx, &mut app, "Just a plain sentence without any structure.");

        assert_eq!(app.vault.capsules[index].blocks, before_blocks);
        assert!(!app.dirty, "plain text paste is not a block edit");
        assert_eq!(app.revision, before_rev);
        assert!(app.toast.is_none(), "no blocks toast for untouched paste");
        assert!(!app.paste_as_blocks_pending);
        assert!(
            ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))),
            "the paste event must stay available to normal egui text handling"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn palette_paste_as_blocks_forces_plain_text_into_one_paragraph() {
        let ctx = egui::Context::default();
        let (mut app, dir, index) = paste_ready_app(&ctx);
        let before_blocks = app.vault.capsules[index].blocks.clone();

        // The palette command itself arms the forced path.
        app.run_command(&ctx, PaletteCommand::PasteAsBlocks);
        assert!(app.paste_as_blocks_pending, "command arms the pending paste");

        // RequestPaste is asynchronous: a frame without the clipboard event
        // must keep the forced mode armed.
        run_frame(&ctx, &mut app, frame_input());
        assert!(app.paste_as_blocks_pending);
        assert_eq!(app.vault.capsules[index].blocks, before_blocks);

        let raw_text = "Просто абзац без разметки.";
        paste_frame(&ctx, &mut app, raw_text);

        assert!(!app.paste_as_blocks_pending, "pending flag clears after the paste");
        let blocks = &app.vault.capsules[index].blocks;
        assert_eq!(blocks.len(), before_blocks.len() + 1);
        assert_eq!(blocks[..before_blocks.len()], before_blocks[..]);
        let last = blocks.last().unwrap();
        assert_eq!(last["type"], "paragraph");
        assert_eq!(last["data"]["text"], raw_text);
        assert!(last["id"].as_str().map(|id| !id.is_empty()).unwrap_or(false));
        assert!(app.dirty);
        assert!(app.revision > 0);
        assert_eq!(
            toast_text(&app),
            t(app.locale, Key::PastedBlocks).replace("{n}", "1")
        );
        assert!(!ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))));

        // An empty clipboard paste in forced mode clears the flag and adds
        // nothing instead of inserting an empty paragraph.
        app.run_command(&ctx, PaletteCommand::PasteAsBlocks);
        assert!(app.paste_as_blocks_pending);
        let before_empty = app.vault.capsules[index].blocks.clone();
        paste_frame(&ctx, &mut app, "   ");
        assert!(!app.paste_as_blocks_pending);
        assert_eq!(app.vault.capsules[index].blocks, before_empty);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn forced_paste_uses_structured_parser_when_markers_exist() {
        let ctx = egui::Context::default();
        let (mut app, dir, index) = paste_ready_app(&ctx);
        let before = app.vault.capsules[index].blocks.len();

        app.run_command(&ctx, PaletteCommand::PasteAsBlocks);
        paste_frame(&ctx, &mut app, "| Name | Qty |\n| --- | --- |\n| Bolt | 12 |");

        assert!(!app.paste_as_blocks_pending);
        let blocks = &app.vault.capsules[index].blocks;
        assert_eq!(blocks.len(), before + 1);
        assert_eq!(blocks.last().unwrap()["type"], "data_grid_view");
        assert_eq!(blocks.last().unwrap()["data"]["format"], "markdown");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn focused_palette_text_edit_keeps_its_paste() {
        let ctx = egui::Context::default();
        let (mut app, dir, index) = paste_ready_app(&ctx);
        let before_blocks = app.vault.capsules[index].blocks.clone();

        // Open the palette so its query TextEdit owns the keyboard focus.
        app.palette.open = true;
        app.palette.just_opened = true;
        app.palette.query.clear();
        run_frame(&ctx, &mut app, frame_input());

        paste_frame(&ctx, &mut app, "# Heading\n\n- [ ] task");

        assert_eq!(
            app.vault.capsules[index].blocks, before_blocks,
            "a focused TextEdit's paste must not become page blocks"
        );
        assert!(!app.dirty);
        assert!(
            app.palette.query.contains("Heading"),
            "the paste landed in the palette query: {:?}",
            app.palette.query
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paste_appends_only_to_the_selected_native_page_in_page_view() {
        let ctx = egui::Context::default();
        let (mut app, dir) = test_app();

        app.new_page(None);
        let first = app.selected.expect("first page");
        app.vault.capsules[first].subject = "First".into();
        app.new_page(None);
        let second = app.selected.expect("second page");
        assert_ne!(first, second);
        app.view = View::Page;
        for _ in 0..2 {
            run_frame(&ctx, &mut app, frame_input());
        }
        let first_blocks = app.vault.capsules[first].blocks.clone();
        let second_blocks = app.vault.capsules[second].blocks.clone();

        paste_frame(&ctx, &mut app, "## Heading\n\nBody paragraph.");

        assert_eq!(app.selected, Some(second), "selection is unaffected");
        assert_eq!(app.vault.capsules[first].blocks, first_blocks, "other page untouched");
        assert_eq!(app.vault.capsules[second].blocks.len(), second_blocks.len() + 2);
        assert_eq!(app.vault.capsules[second].blocks[..second_blocks.len()], second_blocks[..]);

        // Another view never consumes the paste, and a pending forced paste
        // is dropped when the user leaves Page view.
        app.view = View::Faq;
        let second_after = app.vault.capsules[second].blocks.clone();
        run_frame(&ctx, &mut app, frame_input());
        app.paste_as_blocks_pending = true;
        paste_frame(&ctx, &mut app, "# Ignored");
        assert!(!app.paste_as_blocks_pending, "pending clears outside Page view");
        assert_eq!(app.vault.capsules[second].blocks, second_after);

        // Read-only imported pages never take blocks; the palette command
        // refuses to arm instead of silently dropping the paste.
        app.view = View::Page;
        app.vault.capsules[second].native = false;
        app.run_command(&ctx, PaletteCommand::PasteAsBlocks);
        assert!(!app.paste_as_blocks_pending);
        assert_eq!(toast_text(&app), t(app.locale, Key::PasteBlocksNeedPage));
        paste_frame(&ctx, &mut app, "# Still ignored");
        assert_eq!(app.vault.capsules[second].blocks, second_after);

        // i18n spot checks for the new keys.
        assert_eq!(t(Locale::Ru, Key::PastedBlocks), "Вставлено блоков: {n}");
        assert_eq!(t(Locale::En, Key::PastedBlocks), "Pasted {n} blocks");
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- #81: create task from email ---------------------------------------

    #[test]
    fn mail_task_builder_emits_expected_task_json() {
        let mut capsule = Capsule::blank(
            "<inv42@example.com>".into(),
            "inbox/invoice.eml".into(),
            "Invoice 42".into(),
        );
        capsule.blocks = vec![json!({
            "id": "p1",
            "type": "paragraph",
            "data": { "text": "Please pay by Friday.\nThanks" }
        })];
        let (subject, blocks, source) =
            build_task_from_mail_blocks(&capsule, Locale::En, "2026-12-24", 12345);
        assert_eq!(subject, "Task: Invoice 42");
        assert_eq!(source, "<inv42@example.com>");
        assert_eq!(blocks.len(), 3);

        assert_eq!(blocks[0]["type"], "todo_list");
        assert_eq!(blocks[0]["data"]["title"], "");
        assert!(blocks[0]["id"].as_str().is_some_and(|id| !id.is_empty()));
        let item = &blocks[0]["data"]["items"][0];
        assert_eq!(
            item,
            &json!({
                "id": "task_12345",
                "text": "Invoice 42",
                "done": false,
                "status": "todo",
                "due": "2026-12-24",
                "priority": "normal",
                "source": "<inv42@example.com>"
            }),
            "exact task JSON shape (parent None omitted by TodoItem::to_json)"
        );
        assert!(item.get("parent").is_none());
        let parsed = planning::TodoItem::from_json(item).expect("todo item parses");
        assert_eq!(parsed.parent, None);
        assert_eq!(parsed.source.as_deref(), Some("<inv42@example.com>"));
        assert_eq!(parsed.due.as_deref(), Some("2026-12-24"));
        assert_eq!(parsed.status(), "todo");
        assert_eq!(parsed.priority(), "normal");

        assert_eq!(blocks[1]["type"], "paragraph");
        assert_eq!(blocks[1]["data"]["text"], "From: [[Invoice 42]]");
        assert_eq!(blocks[2]["type"], "paragraph");
        assert_eq!(
            blocks[2]["data"]["text"],
            "Please pay by Friday.\nThanks"
        );
    }

    #[test]
    fn mail_task_builder_fallbacks_and_sanitizing() {
        // Empty subject + empty message id: body line names the task, page
        // subject falls back to Untitled, source falls back to file stem.
        let mut capsule =
            Capsule::blank(String::new(), "inbox/note.eml".into(), String::new());
        capsule.message_id.clear();
        capsule.blocks = vec![json!({
            "id": "p1",
            "type": "paragraph",
            "data": { "text": "  \nFirst body line\nSecond line" }
        })];
        let (subject, blocks, source) =
            build_task_from_mail_blocks(&capsule, Locale::En, "2026-12-24", 7);
        assert_eq!(subject, "Task: Untitled");
        assert_eq!(source, "inbox/note");
        assert_eq!(blocks[0]["data"]["items"][0]["text"], "First body line");
        assert_eq!(blocks[0]["data"]["items"][0]["id"], "task_7");
        assert_eq!(blocks[1]["data"]["text"], "From: [[Untitled]]");
        assert!(
            blocks[2]["data"]["text"]
                .as_str()
                .unwrap()
                .contains("First body line")
        );

        // Completely empty body: task text falls back to "Task".
        let empty = Capsule::blank(
            "<empty@example.com>".into(),
            "inbox/empty.eml".into(),
            String::new(),
        );
        let (_, blocks, _) =
            build_task_from_mail_blocks(&empty, Locale::En, "2026-12-24", 8);
        assert_eq!(blocks[0]["data"]["items"][0]["text"], "Task");
        assert_eq!(blocks.len(), 2, "no quote paragraph for empty body");

        // Bracket/newline subject is sanitized for the wiki link; imported
        // HTML-only email body is rendered through mail::html_to_text.
        let mut imported = Capsule::blank(
            "<html@example.com>".into(),
            "inbox/html.eml".into(),
            "Re: [urgent]\nneed".into(),
        );
        imported.native = false;
        imported.plain_body = None;
        imported.html_body = Some("<p>Hello <b>world</b></p>".into());
        let (subject, blocks, source) =
            build_task_from_mail_blocks(&imported, Locale::En, "2026-12-24", 9);
        assert_eq!(subject, "Task: Re: [urgent] need");
        assert_eq!(source, "<html@example.com>");
        let link = blocks[1]["data"]["text"].as_str().unwrap();
        assert_eq!(link, "From: [[Re: (urgent) need]]");
        assert_eq!(blocks[2]["data"]["text"], "Hello world");
    }

    fn mail_test_email(app: &mut NativeApp, subject: &str, message_id: &str, body: &str) -> usize {
        app.create_page_titled(subject);
        let index = app.selected.expect("seeded email selected");
        let capsule = &mut app.vault.capsules[index];
        capsule.message_id = message_id.to_string();
        capsule.blocks = vec![json!({
            "id": "seed_body",
            "type": "paragraph",
            "data": { "text": body }
        })];
        app.vault.save(index).expect("seed email saved");
        app.dirty = false;
        index
    }

    #[test]
    fn create_task_from_mail_command_builds_linked_task_page() {
        let ctx = egui::Context::default();
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let email_index = mail_test_email(
            &mut app,
            "Invoice 42",
            "<inv42@example.com>",
            "Please pay by Friday.",
        );
        app.view = View::Mail;
        let today = chrono::Local::now().format(planning::DATE_FMT).to_string();
        let before = app.vault.capsules.len();
        let before_revision = app.revision;

        app.run_command(&ctx, PaletteCommand::CreateTaskFromMail);

        assert_eq!(app.vault.capsules.len(), before + 1, "task page created");
        let new_index = app.selected.expect("new task page selected");
        assert_ne!(new_index, email_index);
        assert_eq!(app.view, View::Page);
        assert_eq!(toast_text(&app), "Task created");
        assert!(
            app.revision > before_revision,
            "record_change/save path bumps the vault revision"
        );
        assert!(
            app.snapshot
                .as_ref()
                .is_some_and(|(id, _)| id == &app.vault.capsules[new_index].message_id),
            "undo baseline tracks the new task page"
        );

        let task = &app.vault.capsules[new_index];
        assert_eq!(task.subject, "Task: Invoice 42");
        assert!(task.native);
        assert_eq!(task.blocks[0]["type"], "todo_list");
        assert_eq!(task.blocks[0]["data"]["title"], "");
        let item = &task.blocks[0]["data"]["items"][0];
        assert_eq!(item["text"], "Invoice 42");
        assert_eq!(item["done"], false);
        assert_eq!(item["status"], "todo");
        assert_eq!(item["priority"], "normal");
        assert_eq!(item["source"], "<inv42@example.com>");
        assert_eq!(item["due"], today);
        assert!(item.get("parent").is_none());
        assert!(
            item["id"].as_str().map(|id| id.starts_with("task_")).unwrap_or(false),
            "task id prefixed task_: {:?}",
            item["id"]
        );
        assert_eq!(task.blocks[1]["type"], "paragraph");
        assert_eq!(task.blocks[1]["data"]["text"], "From: [[Invoice 42]]");
        assert_eq!(task.blocks[2]["type"], "paragraph");
        assert_eq!(task.blocks[2]["data"]["text"], "Please pay by Friday.");
        assert_eq!(
            links::resolve("Invoice 42", &app.vault.capsules),
            Some(email_index),
            "From link resolves back to the email page"
        );

        // Persisted as .eml and surviving a reload proves the source/due shape.
        let path = dir.join(&task.file_name);
        let raw = std::fs::read_to_string(&path).expect("task .eml written");
        assert!(raw.contains("todo_list"));
        let reloaded = Vault::load(dir.clone());
        let saved = reloaded
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Task: Invoice 42")
            .expect("task page reloaded from disk");
        let saved_item = &saved.blocks[0]["data"]["items"][0];
        assert_eq!(saved_item["source"], "<inv42@example.com>");
        assert_eq!(saved_item["due"], today);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_task_from_mail_handles_imported_external_email() {
        let ctx = egui::Context::default();
        let (mut app, dir) = test_app();
        app.locale = Locale::En;

        let mut imported = Capsule::blank(
            "<ignored@vault.local>".into(),
            "inbox/ext.eml".into(),
            "External note".into(),
        );
        imported.native = false;
        imported.message_id = "<ext@example.com>".into();
        imported.plain_body = Some("Hello team,\r\n\r\nShip it.\r\n".into());
        imported.blocks.clear();
        app.vault.capsules.push(imported);
        let email_index = app.vault.capsules.len() - 1;
        app.selected = Some(email_index);
        app.view = View::Mail;
        app.dirty = false;
        let today = chrono::Local::now().format(planning::DATE_FMT).to_string();

        app.run_command(&ctx, PaletteCommand::CreateTaskFromMail);

        assert_eq!(app.vault.capsules.len(), 2);
        let new_index = app.selected.expect("task page selected");
        assert_ne!(new_index, email_index);
        let task = &app.vault.capsules[new_index];
        assert_eq!(task.subject, "Task: External note");
        let item = &task.blocks[0]["data"]["items"][0];
        assert_eq!(item["text"], "External note");
        assert_eq!(item["source"], "<ext@example.com>");
        assert_eq!(item["due"], today);
        assert_eq!(item["status"], "todo");
        assert_eq!(task.blocks[1]["data"]["text"], "From: [[External note]]");
        let quote = task.blocks[2]["data"]["text"].as_str().unwrap();
        assert!(quote.contains("Hello team,"));
        assert!(quote.contains("Ship it."));
        assert_eq!(app.view, View::Page);
        assert_eq!(toast_text(&app), "Task created");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_task_from_mail_without_page_or_in_wrong_view_is_safe() {
        let ctx = egui::Context::default();
        let (mut app, dir) = test_app();
        app.locale = Locale::En;

        // No capsule at all: toast, no crash, no page created.
        app.view = View::Mail;
        app.run_command(&ctx, PaletteCommand::CreateTaskFromMail);
        assert!(app.vault.capsules.is_empty());
        assert_eq!(toast_text(&app), "No page selected");

        // Wrong view: toast, no page created, selection intact.
        app.view = View::Page;
        app.create_page_titled("Email");
        let before = app.vault.capsules.len();
        let selected = app.selected;
        app.view = View::Graph;
        app.run_command(&ctx, PaletteCommand::CreateTaskFromMail);
        assert_eq!(app.vault.capsules.len(), before);
        assert_eq!(app.selected, selected);
        assert_eq!(
            toast_text(&app),
            t(Locale::En, Key::TaskFromEmailNeedMail)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mail_view_create_task_button_reaches_the_shell_command() {
        let ctx = egui::Context::default();
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let email_index = mail_test_email(
            &mut app,
            "Button Mail",
            "<btn@example.com>",
            "Body for button test.",
        );
        app.view = View::Mail;
        for _ in 0..3 {
            run_frame(&ctx, &mut app, frame_input());
        }
        let rect: egui::Rect = ctx
            .data(|data| data.get_temp(egui::Id::new("mail-create-task-rect")))
            .expect("Mail view drew the create-task button");
        assert!(rect.width() > 0.0 && rect.height() > 0.0);

        let mut raw = frame_input();
        click(&ctx, &mut app, &mut raw, rect.center());

        assert_eq!(app.vault.capsules.len(), 2, "button creates the task page");
        let new_index = app.selected.expect("new page selected");
        assert_ne!(new_index, email_index);
        assert_eq!(app.view, View::Page);
        assert_eq!(
            app.vault.capsules[new_index].subject,
            "Task: Button Mail"
        );
        let item = &app.vault.capsules[new_index].blocks[0]["data"]["items"][0];
        assert_eq!(item["source"], "<btn@example.com>");
        assert_eq!(toast_text(&app), "Task created");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn html_document_import_appends_native_blocks_and_keeps_original() {
        let (mut app, dir) = test_app();
        app.new_page(None);
        app.locale = Locale::En;
        let index = app.selected.expect("new page selected");
        let before = app.vault.capsules[index].blocks.clone();
        let html = "<html><head><style>p{color:red}</style>\
                    <script>alert('secret')</script></head><body>\
                    <h1>Page title</h1>\
                    <p>Hello <b>bold</b> <a href=\"https://example.com\">link</a></p>\
                    <blockquote>Quoted</blockquote>\
                    <ul><li>one</li><li>two</li></ul>\
                    <table><tr><td>A</td><td>B</td></tr></table></body></html>";

        app.insert_document("page.html", html.as_bytes())
            .expect("html import");
        let capsule = &app.vault.capsules[index];
        assert_eq!(capsule.blocks[..before.len()], before[..], "existing blocks stay");
        let appended = &capsule.blocks[before.len()..];
        assert_eq!(appended.len(), 7, "notice + heading + p + quote + list + 2 cells");
        assert_eq!(appended[0]["type"], "callout");
        assert_eq!(
            appended[0]["data"]["content"],
            t(Locale::En, Key::HtmlPageImportNotice)
        );
        assert_eq!(appended[1]["type"], "heading");
        assert_eq!(appended[1]["data"]["level"], 1);
        assert_eq!(appended[1]["data"]["text"], "Page title");
        assert_eq!(appended[2]["type"], "paragraph");
        assert_eq!(
            appended[2]["data"]["text"],
            "Hello **bold** [link](https://example.com)"
        );
        assert_eq!(appended[3]["type"], "callout");
        assert_eq!(appended[3]["data"]["content"], "Quoted");
        assert_eq!(appended[4]["type"], "paragraph");
        assert_eq!(appended[4]["data"]["text"], "- one\n- two");
        assert_eq!(appended[5]["data"]["text"], "A");
        assert_eq!(appended[6]["data"]["text"], "B");
        for block in appended {
            assert_eq!(block["data"]["imported_from"], "html");
            assert_eq!(block["data"]["source_cid"], "page.html@capsuleos");
        }
        let dump = serde_json::to_string(&capsule.blocks).unwrap();
        assert!(!dump.contains("alert"), "script must not leak");
        assert!(!dump.contains("color:red"), "style must not leak");

        // The original page stays attached, ticked as text/html with exact bytes.
        let attachment = capsule
            .attachments
            .iter()
            .find(|att| att.name == "page.html")
            .expect("original html attached");
        assert_eq!(attachment.mime_type, "text/html");
        assert_eq!(attachment.content, html);
        assert_eq!(attachment.size_bytes, html.len());
        assert!(attachment.raw_b64.is_some());

        // Re-importing the same file replaces its earlier expansion.
        let after_first = capsule.blocks.len();
        app.insert_document("page.html", html.as_bytes())
            .expect("re-import");
        let capsule = &app.vault.capsules[index];
        assert_eq!(capsule.blocks.len(), after_first, "re-import replaces");
        let notices = capsule
            .blocks
            .iter()
            .filter(|block| {
                block["data"]["content"] == t(Locale::En, Key::HtmlPageImportNotice)
            })
            .count();
        assert_eq!(notices, 1);

        // Empty / script-only HTML fails before touching existing blocks.
        let before_empty = capsule.blocks.clone();
        let err = app
            .insert_document("empty.html", b"<script>alert(1)</script>")
            .expect_err("no readable content");
        assert!(err.contains("no readable content"));
        assert_eq!(app.vault.capsules[index].blocks, before_empty);

        // The attachment "import into page" path expands HTML the same way.
        app.import_office_attachment("page.html", "page.html@capsuleos", html.as_bytes());
        let capsule = &app.vault.capsules[index];
        assert_eq!(capsule.blocks.len(), after_first, "attachment re-import replaces");
        assert_eq!(
            capsule.blocks[before.len()]["type"], "callout",
            "notice comes first"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn export_site_command_opens_modal_and_renders_headlessly() {
        let (mut app, dir) = test_app();
        let ctx = egui::Context::default();
        app.run_command(&ctx, PaletteCommand::ExportSite);
        assert!(app.show_site_export, "ExportSite opens the modal");
        assert_eq!(app.site_export_title, "CapsuleCraft Wiki");
        assert_eq!(app.site_export_theme, site_export::SiteTheme::Paper);
        assert!(app.site_export_error.is_none());
        let expected_dir = dir.parent().unwrap().join("CapsuleCraft-site");
        assert_eq!(app.site_export_dir, expected_dir.to_string_lossy());

        // The modal must render headlessly without panicking and stay open.
        let raw = frame_input();
        run_frame(&ctx, &mut app, raw);
        assert!(app.show_site_export);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn export_site_modal_export_writes_site_closes_and_toasts() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        app.vault.capsules.push(Capsule::blank(
            "<alpha@test.local>".into(),
            "alpha.eml".into(),
            "Alpha".into(),
        ));
        let ctx = egui::Context::default();
        app.run_command(&ctx, PaletteCommand::ExportSite);
        let out = dir.join("site-out");
        app.site_export_dir = out.to_string_lossy().to_string();
        app.site_export_title = "  Team Wiki  ".into();
        app.site_export_theme = site_export::SiteTheme::Paper;

        app.run_site_export();

        assert!(!app.show_site_export, "success closes the modal");
        assert!(app.site_export_error.is_none());
        assert!(out.join("index.html").is_file());
        assert!(out.join("pages").join("alpha.html").is_file());
        assert!(out.join("assets").join("site.css").is_file());
        let index = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(index.contains("Team Wiki"), "custom title reaches the site");
        let css = std::fs::read_to_string(out.join("assets").join("site.css")).unwrap();
        assert!(css.contains("theme: paper"));
        let toast = app.toast.as_ref().expect("export toast").0.clone();
        assert!(
            toast.contains(t(Locale::En, Key::SiteExported)),
            "toast: {toast}"
        );
        assert!(toast.contains("1 / 5"), "toast counts pages/files: {toast}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn export_site_empty_folder_keeps_modal_open_and_reports_error() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let ctx = egui::Context::default();
        app.run_command(&ctx, PaletteCommand::ExportSite);
        app.site_export_dir = "   ".into();

        app.run_site_export();

        assert!(app.show_site_export, "modal stays open on validation error");
        assert_eq!(
            app.site_export_error.as_deref(),
            Some(t(Locale::En, Key::SiteExportFolderRequired))
        );
        // Draw again with the inline error visible.
        let raw = frame_input();
        run_frame(&ctx, &mut app, raw);
        assert!(app.show_site_export);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn export_site_slate_theme_writes_slate_css() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let ctx = egui::Context::default();

        app.run_command(&ctx, PaletteCommand::ExportSite);
        let paper_out = dir.join("paper-site");
        app.site_export_dir = paper_out.to_string_lossy().to_string();
        app.site_export_theme = site_export::SiteTheme::Paper;
        app.run_site_export();
        assert!(!app.show_site_export);
        assert!(app.site_export_error.is_none());

        app.run_command(&ctx, PaletteCommand::ExportSite);
        let slate_out = dir.join("slate-site");
        app.site_export_dir = slate_out.to_string_lossy().to_string();
        app.site_export_theme = site_export::SiteTheme::Slate;
        app.run_site_export();
        assert!(!app.show_site_export);
        assert!(app.site_export_error.is_none());

        let paper_css = std::fs::read_to_string(paper_out.join("assets").join("site.css")).unwrap();
        let slate_css = std::fs::read_to_string(slate_out.join("assets").join("site.css")).unwrap();
        assert_ne!(paper_css, slate_css);
        assert!(slate_css.contains("theme: slate"));
        assert!(slate_css.contains("--bg: #0e1319"));
        let index = std::fs::read_to_string(slate_out.join("index.html")).unwrap();
        assert!(index.contains("data-theme=\"slate\""));

        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- #83: encrypted page UX ------------------------------------------

    fn page_with_secret(app: &mut NativeApp, secret: &str) -> (String, String) {
        app.new_page(None);
        let idx = app.selected.expect("new page selected");
        app.vault.capsules[idx].blocks = vec![serde_json::json!({
            "id": "p1",
            "type": "paragraph",
            "data": { "text": secret }
        })];
        app.dirty = true;
        let capsule = &app.vault.capsules[idx];
        (capsule.file_name.clone(), capsule.message_id.clone())
    }

    #[test]
    fn lock_page_writes_encrypted_and_removes_plaintext() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        // Keep one plaintext page in the vault so a valid page can be selected
        // after the target is locked away.
        app.new_page(None);
        let (file_name, message_id) = page_with_secret(&mut app, "TOPSECRET");
        app.finish_lock_page(&file_name, "pass-123");
        let eml = dir.join(&file_name);
        let asc = dir.join(format!("{file_name}.asc"));
        assert!(!eml.exists(), "plaintext .eml must be removed");
        assert!(asc.exists(), "encrypted .eml.asc must exist");
        let cipher = std::fs::read_to_string(&asc).unwrap();
        assert!(!cipher.contains("TOPSECRET"));
        app.vault.reload();
        assert!(!app.vault.capsules.iter().any(|c| c.file_name == file_name));
        assert!(!app.history.can_undo(&message_id));
        let selected = app.selected.expect("a remaining page stays selected");
        assert!(selected < app.vault.capsules.len());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unlock_with_wrong_password_keeps_locked_page() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let (file_name, _) = page_with_secret(&mut app, "TOPSECRET-LOCK");
        app.finish_lock_page(&file_name, "pass-123");
        let asc_name = format!("{file_name}.asc");
        let asc = dir.join(&asc_name);
        app.begin_unlock_path(asc.clone());
        assert!(app.encrypt.open);
        app.finish_decrypt_asc(&asc_name, "wrong");
        assert!(app.encrypt.open, "modal reopens for another try");
        assert_eq!(
            app.encrypt.error.as_deref(),
            Some(t(Locale::En, Key::CryptoFailed))
        );
        assert!(asc.exists(), ".asc stays in place");
        assert!(!dir.join(&file_name).exists(), "no .eml appears");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unlock_with_right_password_restores_page() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let (file_name, message_id) = page_with_secret(&mut app, "TOPSECRET-OPEN");
        app.finish_lock_page(&file_name, "pass-123");
        let asc_name = format!("{file_name}.asc");
        let asc = dir.join(&asc_name);
        app.begin_unlock_path(asc.clone());
        app.finish_decrypt_asc(&asc_name, "pass-123");
        assert!(dir.join(&file_name).exists(), ".eml restored");
        assert!(!asc.exists(), ".asc removed");
        let capsule = app
            .vault
            .capsules
            .iter()
            .find(|c| c.message_id == message_id)
            .expect("page back in vault");
        assert!(capsule
            .blocks
            .iter()
            .any(|b| b.to_string().contains("TOPSECRET-OPEN")));
        assert!(app.page_texts.iter().any(|text| text.contains("TOPSECRET-OPEN")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encrypt_all_pages_locks_every_page() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let (first, _) = page_with_secret(&mut app, "SECRET-ONE");
        let (second, _) = page_with_secret(&mut app, "SECRET-TWO");
        assert_eq!(app.vault.capsules.len(), 2);
        app.begin_encrypt_all_pages();
        assert!(app.encrypt.open);
        assert_eq!(app.encrypt.mode, Some(modals::EncryptMode::LockAll { count: 2 }));
        app.finish_encrypt_all_pages("all-pass");
        for name in [&first, &second] {
            assert!(!dir.join(name).exists(), "{name} plaintext removed");
            let asc = dir.join(format!("{name}.asc"));
            assert!(asc.exists(), "{name}.asc written");
            let cipher = std::fs::read_to_string(&asc).unwrap();
            assert!(!cipher.contains("SECRET-ONE"));
            assert!(!cipher.contains("SECRET-TWO"));
        }
        let mut plains = Vec::new();
        for name in [&first, &second] {
            let asc = dir.join(format!("{name}.asc"));
            let cipher = std::fs::read_to_string(&asc).unwrap();
            let plain = crypto::decrypt_from_armored(&cipher, "all-pass").expect("decrypts back");
            plains.push(String::from_utf8(plain).unwrap());
        }
        assert!(plains.iter().any(|p| p.contains("SECRET-ONE")));
        assert!(plains.iter().any(|p| p.contains("SECRET-TWO")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn palette_encrypt_all_command_opens_modal() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let ctx = egui::Context::default();
        app.run_command(&ctx, PaletteCommand::EncryptAllPages);
        assert!(!app.encrypt.open);
        assert_eq!(
            toast_text(&app),
            t(Locale::En, Key::EncryptAllNone).to_string()
        );
        app.new_page(None);
        app.run_command(&ctx, PaletteCommand::EncryptAllPages);
        assert!(app.encrypt.open);
        assert_eq!(app.encrypt.mode, Some(modals::EncryptMode::LockAll { count: 1 }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn context_menu_encrypt_opens_lock_modal() {
        let (mut app, dir) = test_app();
        app.new_page(None);
        let file_name = app.vault.capsules[0].file_name.clone();
        app.handle_page_context_action(
            &egui::Context::default(),
            views::sidebar::PageContextAction::Encrypt,
            0,
        );
        assert!(app.encrypt.open);
        assert_eq!(
            app.encrypt.mode,
            Some(modals::EncryptMode::Lock { file_name })
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decrypt_from_subfolder_vault_removes_asc() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        let (file_name, _) = page_with_secret(&mut app, "NESTED-SECRET");
        app.finish_lock_page(&file_name, "pass-123");
        let asc = dir.join(format!("{file_name}.asc"));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let sub_asc = sub.join(asc.file_name().unwrap());
        std::fs::rename(&asc, &sub_asc).unwrap();
        let asc_name = sub_asc.file_name().unwrap().to_str().unwrap().to_string();
        app.begin_unlock_path(sub_asc.clone());
        app.finish_decrypt_asc(&asc_name, "pass-123");
        assert!(dir.join(&file_name).exists(), ".eml restored in vault");
        assert!(!sub_asc.exists(), "nested .asc removed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn locked_page_leaks_nothing_and_survives_restart() {
        let (mut app, dir) = test_app();
        app.locale = Locale::En;
        // A keeper page so the vault is never empty after locking.
        app.new_page(None);
        let (file_name, message_id) = page_with_secret(&mut app, "TOPSECRET-LEAK");
        app.finish_lock_page(&file_name, "pass-leak");
        let asc_name = format!("{file_name}.asc");
        let asc = dir.join(&asc_name);
        assert!(asc.exists(), "encrypted file written");

        // Search index, snippets and page list only carry plaintext capsules.
        assert!(
            app.search_index.rank("TOPSECRET-LEAK").is_empty(),
            "locked plaintext must not be searchable"
        );
        assert!(!app.page_texts.iter().any(|t| t.contains("TOPSECRET-LEAK")));
        assert!(!app.vault.capsules.iter().any(|c| c.message_id == message_id));
        assert!(
            app.locked_pages.iter().any(|p| p.file_name == asc_name),
            "locked page listed for the sidebar"
        );

        // Markdown and site exports only iterate loaded capsules.
        let md_out = dir.join("md-out");
        export::export_vault_markdown(&app.vault.capsules, &md_out).unwrap();
        for entry in std::fs::read_dir(&md_out).unwrap().flatten() {
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            assert!(!text.contains("TOPSECRET-LEAK"), "markdown export leaked plaintext");
        }
        let site = site_export::build_site(&app.vault.capsules, &site_export::SiteOptions::default());
        for (name, bytes) in &site {
            assert!(
                !String::from_utf8_lossy(bytes).contains("TOPSECRET-LEAK"),
                "site export {name} leaked plaintext"
            );
        }
        // The raw file on disk is armored ciphertext.
        let cipher = std::fs::read_to_string(&asc).unwrap();
        assert!(!cipher.contains("TOPSECRET-LEAK"));

        // Restart: a fresh app on the same vault sees the lock, not the page.
        let mut restarted = NativeApp::new(cli::Launch {
            vault: Some(dir.clone()),
            view: Some(View::Page),
            ..Default::default()
        });
        restarted.watcher = None;
        assert!(restarted.vault.capsules.iter().all(|c| c.message_id != message_id));
        assert!(restarted.locked_pages.iter().any(|p| p.file_name == asc_name));
        assert!(!restarted.page_texts.iter().any(|t| t.contains("TOPSECRET-LEAK")));

        // Unlock with the same passphrase restores the searchable page.
        app.begin_unlock_path(asc.clone());
        app.finish_decrypt_asc(&asc_name, "pass-leak");
        assert!(app.locked_pages.is_empty(), "locked list refreshed after unlock");
        assert!(app.page_texts.iter().any(|t| t.contains("TOPSECRET-LEAK")));
        assert!(!app.search_index.rank("TOPSECRET-LEAK").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod qol_tests {
    /// The hover stamp on "edited Nm ago" must read as a fixed-width local
    /// datetime (dd.mm.yyyy hh:mm) whatever the timezone offset is.
    #[test]
    fn edited_stamp_format() {
        let stamp = crate::NativeApp::edited_absolute_stamp(std::time::SystemTime::UNIX_EPOCH);
        let digits: String = stamp.chars().filter(|c| c.is_ascii_digit()).collect();
        assert_eq!(stamp.len(), 16, "dd.mm.yyyy hh:mm is 16 chars: {stamp}");
        assert_eq!(digits.len(), 12, "12 digits: {stamp}");
        assert_eq!(stamp.as_bytes()[2], b'.');
        assert_eq!(stamp.as_bytes()[5], b'.');
        assert_eq!(stamp.as_bytes()[10], b' ');
        assert_eq!(stamp.as_bytes()[13], b':');
    }
}
