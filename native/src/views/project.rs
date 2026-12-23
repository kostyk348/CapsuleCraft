//! Project workspace dashboard (roadmap B1–B2).
//!
//! When the vault is a `.capsule` folder produced by the project parser, this
//! view answers "what does the knowledge base know about this repo?" from the
//! two files the parser already writes: `index.eml` (project meta, root path)
//! and `.index_state.json` (`IndexState`: modules, docs, TODO/FIXME counts).
//! Tasks come from the same planning aggregation the Planning view uses.
//!
//! The data builder is UI-free so the dashboard can be tested on a temporary
//! `.capsule` fixture; `draw` only paints a cached [`ProjectDashboard`] and
//! reports a [`ProjectAction`] for the shell to perform.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{vec2, Align, Layout, RichText, ScrollArea, Ui};

use crate::i18n::{plural, t, Key, Locale};
use crate::icons::Icon;
use crate::mime::{block_type, parse_eml, Capsule};
use crate::planning;
use crate::project_parser::{self, IndexState};
use crate::theme;
use crate::vault::{self, Vault};
use crate::{hud, primary_button, tag_chip, text_button, truncate_chars};

use super::{card, empty_state, header, section, View, ViewAction, VIEW_PAD};

/// Shell-side work the dashboard asks for; the view never touches disk itself
/// during a frame (the cache rebuild is read-only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAction {
    /// Re-run `project_parser::ingest_project` on the open project.
    Reindex,
    /// Run the S6 integrity verifier and open its report modal.
    Verify,
    /// Reveal the project root (parent of `.capsule`) in the file manager.
    RevealSource,
    /// Open the folder picker / ingest flow (empty state button).
    IndexProject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    New,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub rel_path: String,
    pub kind: ChangeKind,
}

#[derive(Clone, Debug, Default)]
pub struct ChangedSummary {
    pub items: Vec<ChangedFile>,
    pub new: usize,
    pub modified: usize,
    pub deleted: usize,
}

impl ChangedSummary {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProjectModule {
    pub rel_path: String,
    pub doc_preview: Option<String>,
    pub page_id: Option<String>,
    pub debt: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectSubsystem {
    pub name: String,
    pub page_id: Option<String>,
    pub modules: Vec<ProjectModule>,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectDoc {
    pub rel_path: String,
    pub title: String,
    pub page_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct DebtFile {
    pub rel_path: String,
    pub count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TaskSummary {
    pub total: usize,
    pub open: usize,
    pub done: usize,
    pub overdue: usize,
}

/// Everything the dashboard shows, built from disk without touching egui.
#[derive(Clone, Debug, Default)]
pub struct ProjectDashboard {
    pub is_project: bool,
    pub project_name: String,
    pub ecosystem: Option<String>,
    pub root_path: Option<String>,
    pub index_page_id: Option<String>,
    pub index_page_subject: Option<String>,
    pub subsystems: Vec<ProjectSubsystem>,
    pub docs: Vec<ProjectDoc>,
    pub debt_total: usize,
    pub debt_by_file: Vec<DebtFile>,
    pub debt_by_kind: Vec<(String, usize)>,
    pub tasks: TaskSummary,
    pub last_indexed_ms: Option<i64>,
    pub changed: ChangedSummary,
    pub index_state_loaded: bool,
    pub index_page_loaded: bool,
}

impl ProjectDashboard {
    pub fn module_count(&self) -> usize {
        self.subsystems.iter().map(|sub| sub.modules.len()).sum()
    }
}

/// Pure data builder: reads `index.eml` + `.index_state.json` (and stats the
/// project root for changed/new/deleted files) from the vault.
pub fn build_dashboard(vault: &Vault) -> ProjectDashboard {
    let mut dashboard = ProjectDashboard {
        is_project: vault::is_project_vault(&vault.dir),
        ..ProjectDashboard::default()
    };
    if !dashboard.is_project {
        return dashboard;
    }
    let dir = &vault.dir;
    let index_path = dir.join("index.eml");
    let state_path = dir.join(".index_state.json");

    let mut index_mtime = None;
    let mut index_timestamp = None;
    if let Ok(content) = fs::read_to_string(&index_path) {
        let capsule = parse_eml(&content, "index.eml", 0);
        apply_index_capsule(&capsule, &mut dashboard);
        if capsule.timestamp > 0 {
            index_timestamp = Some(capsule.timestamp);
        }
        index_mtime = file_mtime_ms(&index_path);
    }
    let state_mtime = file_mtime_ms(&state_path);

    let mut state: Option<IndexState> = None;
    if let Ok(raw) = fs::read_to_string(&state_path) {
        if let Ok(parsed) = serde_json::from_str::<IndexState>(&raw) {
            if dashboard.project_name.is_empty() {
                dashboard.project_name = parsed.project_name.clone();
            }
            build_from_state(&parsed, vault, &mut dashboard);
            state = Some(parsed);
        }
    }

    if dashboard.project_name.is_empty() {
        dashboard.project_name = vault::get_vault_display_info(dir).0;
    }
    dashboard.tasks = task_summary(vault);
    dashboard.changed = match state.as_ref() {
        Some(parsed) => scan_changed(dir.parent().unwrap_or(dir), parsed),
        None => ChangedSummary::default(),
    };
    dashboard.last_indexed_ms = [index_mtime, state_mtime]
        .into_iter()
        .flatten()
        .max()
        .or(index_timestamp);
    dashboard.index_state_loaded = state.is_some();
    dashboard.index_page_loaded = dashboard.index_page_id.is_some();
    dashboard
}

fn apply_index_capsule(capsule: &Capsule, dashboard: &mut ProjectDashboard) {
    dashboard.index_page_id = Some(capsule.message_id.clone());
    dashboard.index_page_subject = Some(capsule.subject.clone());
    if dashboard.project_name.is_empty() {
        dashboard.project_name = overview_name(&capsule.subject);
    }
    for block in &capsule.blocks {
        let text = if block_type(block) == "callout" || block_type(block) == "paragraph" {
            block
                .get("data")
                .and_then(|data| data.get("text"))
                .and_then(|text| text.as_str())
        } else {
            None
        };
        let Some(text) = text else {
            continue;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match key.trim() {
                "Ecosystem" if dashboard.ecosystem.is_none() => {
                    dashboard.ecosystem = Some(value.to_string());
                }
                "Root path" if dashboard.root_path.is_none() => {
                    dashboard.root_path = Some(value.to_string());
                }
                _ => {}
            }
        }
    }
}

fn overview_name(subject: &str) -> String {
    let trimmed = subject.trim();
    let trimmed = trimmed.strip_prefix("📦 ").unwrap_or(trimmed);
    trimmed
        .strip_suffix(" (Overview)")
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

fn build_from_state(state: &IndexState, vault: &Vault, dashboard: &mut ProjectDashboard) {
    let mut subsystems: BTreeMap<String, Vec<ProjectModule>> = BTreeMap::new();
    let mut docs: Vec<ProjectDoc> = Vec::new();
    let mut debt_by_file: Vec<DebtFile> = Vec::new();
    let mut debt_by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut debt_total = 0usize;

    let mut files: Vec<(&String, &project_parser::FileIndexMeta)> =
        state.files.iter().collect();
    files.sort_by(|a, b| a.0.cmp(b.0));

    for (rel_path, meta) in files {
        let todos = meta.todos.len();
        if todos > 0 {
            debt_total += todos;
            debt_by_file.push(DebtFile {
                rel_path: rel_path.clone(),
                count: todos,
            });
            for todo in &meta.todos {
                *debt_by_kind.entry(todo.kind.clone()).or_default() += 1;
            }
        }
        if meta.subsystem == "docs" {
            docs.push(ProjectDoc {
                rel_path: rel_path.clone(),
                title: meta.title.clone().unwrap_or_else(|| rel_path.clone()),
                page_id: page_id_for(vault, &meta.capsule_file, rel_path),
            });
        } else {
            subsystems
                .entry(meta.subsystem.clone())
                .or_default()
                .push(ProjectModule {
                    rel_path: rel_path.clone(),
                    doc_preview: meta.doc_preview.clone(),
                    page_id: page_id_for(vault, &meta.capsule_file, rel_path),
                    debt: todos,
                });
        }
    }

    debt_by_file.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    docs.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    dashboard.subsystems = subsystems
        .into_iter()
        .map(|(name, mut modules)| {
            modules.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
            let page_id = subsystem_page_id(vault, &state.project_name, &name);
            ProjectSubsystem {
                name,
                page_id,
                modules,
            }
        })
        .collect();
    dashboard.docs = docs;
    dashboard.debt_total = debt_total;
    dashboard.debt_by_file = debt_by_file;
    dashboard.debt_by_kind = debt_by_kind.into_iter().collect();
}

fn normalize_file(name: &str) -> String {
    name.replace('\\', "/")
}

fn page_id_for(vault: &Vault, capsule_file: &str, rel_path: &str) -> Option<String> {
    let wanted = normalize_file(capsule_file);
    if let Some(capsule) = vault
        .capsules
        .iter()
        .find(|capsule| normalize_file(&capsule.file_name) == wanted)
    {
        return Some(capsule.message_id.clone());
    }
    let suffix = format!(" / {rel_path}");
    vault
        .capsules
        .iter()
        .find(|capsule| capsule.subject.ends_with(&suffix))
        .map(|capsule| capsule.message_id.clone())
}

fn subsystem_page_id(vault: &Vault, project_name: &str, subsystem: &str) -> Option<String> {
    let subject = format!("📁 {project_name} / {subsystem}");
    vault
        .capsules
        .iter()
        .find(|capsule| capsule.subject == subject)
        .map(|capsule| capsule.message_id.clone())
        .or_else(|| {
            let suffix = format!(" / {subsystem}");
            vault
                .capsules
                .iter()
                .find(|capsule| {
                    capsule.tags.iter().any(|tag| tag == "subsystem")
                        && capsule.subject.ends_with(&suffix)
                })
                .map(|capsule| capsule.message_id.clone())
        })
}

fn file_mtime_ms(path: &Path) -> Option<i64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as i64)
}

fn is_skipped_rel(rel: &str) -> bool {
    rel.starts_with("target/")
        || rel.starts_with("node_modules/")
        || rel.starts_with("dist/")
        || rel.starts_with(".capsule/")
        || rel.starts_with(".dart_tool/")
        || rel.starts_with("build/")
}

/// Compare the project root against `.index_state.json`: mtime/size first, then
/// the stored content hash so a same-content rewrite (the ingest itself
/// rewrites AGENTS.md) is not reported as a change.
fn scan_changed(root: &Path, state: &IndexState) -> ChangedSummary {
    let mut summary = ChangedSummary::default();
    if !root.is_dir() {
        return summary;
    }
    let mut items: Vec<ChangedFile> = Vec::new();
    for (rel_path, meta) in &state.files {
        let path = root.join(rel_path);
        match fs::metadata(&path) {
            Ok(metadata) => {
                let mtime = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as i64)
                    .unwrap_or(0);
                let size = metadata.len();
                if mtime != meta.mtime || size != meta.size {
                    let same_content = fs::read(&path)
                        .map(|bytes| project_parser::compute_fast_hash(&bytes) == meta.hash)
                        .unwrap_or(false);
                    if !same_content {
                        items.push(ChangedFile {
                            rel_path: rel_path.clone(),
                            kind: ChangeKind::Modified,
                        });
                    }
                }
            }
            Err(_) => items.push(ChangedFile {
                rel_path: rel_path.clone(),
                kind: ChangeKind::Deleted,
            }),
        }
    }

    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .build();
    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if is_skipped_rel(&rel) || state.files.contains_key(&rel) {
            continue;
        }
        if project_parser::is_code_file(path) || project_parser::is_doc_file(path) {
            items.push(ChangedFile {
                rel_path: rel,
                kind: ChangeKind::New,
            });
        }
    }

    items.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    for item in &items {
        match item.kind {
            ChangeKind::New => summary.new += 1,
            ChangeKind::Modified => summary.modified += 1,
            ChangeKind::Deleted => summary.deleted += 1,
        }
    }
    summary.items = items;
    summary
}

fn task_summary(vault: &Vault) -> TaskSummary {
    let mut tasks = Vec::new();
    for capsule in &vault.capsules {
        tasks.extend(planning::tasks_in_capsule(
            &capsule.message_id,
            &capsule.subject,
            &capsule.tags,
            &capsule.blocks,
        ));
    }
    let stats = planning::task_stats(&tasks, &planning::today_key());
    TaskSummary {
        total: stats.total,
        open: stats.open,
        done: stats.done,
        overdue: stats.overdue,
    }
}

/// Local `dd.mm.yyyy hh:mm` stamp for a millisecond epoch, matching the
/// edited-hint format used elsewhere in the app.
pub fn format_timestamp_ms(ms: i64) -> Option<String> {
    let stamp = UNIX_EPOCH.checked_add(Duration::from_millis(ms.max(0) as u64))?;
    Some(
        chrono::DateTime::<chrono::Local>::from(stamp)
            .format("%d.%m.%Y %H:%M")
            .to_string(),
    )
}

/// Cached dashboard owned by the shell. Rebuilds when the vault revision, the
/// index files' mtime/size, the view entry or an explicit refresh ask for it;
/// the scan itself is bounded (one walk per rebuild, never per frame).
#[derive(Default)]
pub struct ProjectState {
    cache: Option<ProjectDashboard>,
    cache_key: u64,
    has_key: bool,
    active: bool,
    entered: bool,
    last_scan: Option<Instant>,
    /// Number of dashboard rebuilds (test/diagnostic counter).
    pub scan_count: u64,
}

impl ProjectState {
    /// Called once per frame before the view match so entering the Project
    /// tab always shows a fresh "changed since last index" list.
    pub fn observe_view(&mut self, view: View) {
        let active = view == View::Project;
        if active && !self.active {
            self.entered = true;
        }
        self.active = active;
    }

    pub fn invalidate(&mut self) {
        self.cache = None;
        self.has_key = false;
    }

    pub fn dashboard(&mut self, vault: &Vault, revision: u64, force: bool) -> &ProjectDashboard {
        let key = dashboard_key(vault, revision);
        let stale = self
            .last_scan
            .map(|at| at.elapsed() > Duration::from_secs(15))
            .unwrap_or(true);
        let rebuild = self.cache.is_none()
            || !self.has_key
            || self.cache_key != key
            || force
            || stale;
        if rebuild {
            self.cache = Some(build_dashboard(vault));
            self.cache_key = key;
            self.has_key = true;
            self.last_scan = Some(Instant::now());
            self.scan_count += 1;
        }
        self.cache.as_ref().expect("project dashboard cache")
    }
}

fn dashboard_key(vault: &Vault, revision: u64) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    vault.dir.to_string_lossy().hash(&mut hasher);
    revision.hash(&mut hasher);
    for name in ["index.eml", ".index_state.json"] {
        let path = vault.dir.join(name);
        match fs::metadata(&path) {
            Ok(metadata) => {
                metadata.len().hash(&mut hasher);
                let modified = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_nanos())
                    .unwrap_or(0);
                modified.hash(&mut hasher);
            }
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// Draw the dashboard inside the content card.
pub fn draw(
    ui: &mut Ui,
    vault: &Vault,
    state: &mut ProjectState,
    locale: Locale,
    revision: u64,
) -> ViewAction {
    let mut action = ViewAction::default();
    let force = std::mem::take(&mut state.entered);
    let mut refresh_requested = false;
    {
        let dashboard = state.dashboard(vault, revision, force);
        if !dashboard.is_project {
            header(ui, t(locale, Key::ProjectTitle), t(locale, Key::ProjectVaultBadge));
            empty_state(
                ui,
                Icon::Folder,
                t(locale, Key::ProjectEmptyTitle),
                t(locale, Key::ProjectEmptyBody),
            );
            ui.vertical_centered(|ui| {
                if primary_button(ui, t(locale, Key::ProjectIndexCta), 30.0).clicked() {
                    action.project = Some(ProjectAction::IndexProject);
                }
            });
            return action;
        }

        let subtitle = format!(
            "{} · {}",
            dashboard.project_name,
            t(locale, Key::ProjectVaultBadge)
        );
        header(ui, t(locale, Key::ProjectTitle), &subtitle);
        refresh_requested = draw_toolbar(ui, dashboard, locale, &mut action);

        ScrollArea::vertical()
            .id_salt("project-dashboard")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(12.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(VIEW_PAD);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - VIEW_PAD).max(320.0));
                        draw_meta(ui, dashboard, locale, &mut action);
                        draw_stats(ui, dashboard, locale);
                        draw_changed(ui, dashboard, locale);
                        draw_subsystems(ui, dashboard, locale, &mut action);
                        draw_docs(ui, dashboard, locale, &mut action);
                        draw_debt(ui, dashboard, locale);
                        draw_tasks(ui, dashboard, locale, &mut action);
                        ui.add_space(60.0);
                    });
                });
            });
    }
    if refresh_requested {
        state.invalidate();
    }
    action
}

fn draw_toolbar(
    ui: &mut Ui,
    dashboard: &ProjectDashboard,
    locale: Locale,
    action: &mut ViewAction,
) -> bool {
    let (_, bar_rect) = super::toolbar(ui);
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar_rect.shrink2(vec2(VIEW_PAD, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = 8.0;
    if text_button(&mut bar, Some(Icon::Reload), t(locale, Key::ProjectReindex), false).clicked() {
        action.project = Some(ProjectAction::Reindex);
    }
    if text_button(&mut bar, Some(Icon::Check), t(locale, Key::ProjectVerify), false).clicked() {
        action.project = Some(ProjectAction::Verify);
    }
    if text_button(
        &mut bar,
        Some(Icon::Folder),
        t(locale, Key::ProjectRevealSource),
        false,
    )
    .clicked()
    {
        action.project = Some(ProjectAction::RevealSource);
    }
    let refresh = text_button(
        &mut bar,
        Some(Icon::Reload),
        t(locale, Key::ProjectRefresh),
        false,
    )
    .clicked();
    bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let color = if dashboard.changed.is_empty() {
            theme::ok()
        } else {
            theme::badge_beta()
        };
        let _ = hud(ui, &changed_badge_text(dashboard, locale), color);
    });
    refresh
}

fn changed_badge_text(dashboard: &ProjectDashboard, locale: Locale) -> String {
    if dashboard.changed.is_empty() {
        t(locale, Key::ProjectChangedEmpty).to_string()
    } else {
        format!(
            "{} {} · −{}",
            t(locale, Key::ProjectChangedSection),
            dashboard.changed.items.len(),
            dashboard.changed.deleted
        )
    }
}

fn meta_line(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal_wrapped(|ui| {
        let _ = hud(ui, label, theme::faint());
        ui.label(RichText::new(value).size(12.0).color(theme::muted()));
    });
}

fn draw_meta(
    ui: &mut Ui,
    dashboard: &ProjectDashboard,
    locale: Locale,
    action: &mut ViewAction,
) {
    section(ui, t(locale, Key::ProjectMetaSection));
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(&dashboard.project_name)
                    .family(theme::medium())
                    .size(14.0)
                    .color(theme::ink()),
            );
            if let Some(ecosystem) = &dashboard.ecosystem {
                let _ = tag_chip(ui, ecosystem, theme::accent_ink());
            }
        });
        if let Some(root) = &dashboard.root_path {
            meta_line(ui, t(locale, Key::ProjectRootPath), root);
        }
        let last_indexed = dashboard
            .last_indexed_ms
            .and_then(format_timestamp_ms)
            .unwrap_or_else(|| t(locale, Key::ProjectNeverIndexed).to_string());
        meta_line(ui, t(locale, Key::ProjectLastIndexed), &last_indexed);
        if let Some(page_id) = &dashboard.index_page_id {
            let label = format!(
                "{}: {}",
                t(locale, Key::ProjectOverviewPage),
                dashboard
                    .index_page_subject
                    .as_deref()
                    .unwrap_or("index.eml")
            );
            if text_button(ui, Some(Icon::Doc), &truncate_chars(&label, 72), false).clicked() {
                action.select_id = Some(page_id.clone());
            }
        }
    });
}

fn draw_stats(ui: &mut Ui, dashboard: &ProjectDashboard, locale: Locale) {
    section(ui, t(locale, Key::ProjectStatsSection));
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            super::stat(
                ui,
                &dashboard.subsystems.len().to_string(),
                t(locale, Key::ProjectSubsystemsLabel),
                theme::ink(),
            );
            super::stat(
                ui,
                &dashboard.module_count().to_string(),
                t(locale, Key::ProjectModulesLabel),
                theme::accent_ink(),
            );
            super::stat(
                ui,
                &dashboard.docs.len().to_string(),
                t(locale, Key::ProjectDocsLabel),
                theme::ink(),
            );
            super::stat(
                ui,
                &dashboard.debt_total.to_string(),
                t(locale, Key::ProjectDebtLabel),
                if dashboard.debt_total == 0 {
                    theme::ok()
                } else {
                    theme::badge_beta()
                },
            );
            super::stat(
                ui,
                &dashboard.tasks.open.to_string(),
                t(locale, Key::ProjectOpenTasksLabel),
                if dashboard.tasks.overdue > 0 {
                    theme::bad()
                } else {
                    theme::ink()
                },
            );
        });
    });
}

fn change_tag(kind: ChangeKind, locale: Locale) -> (&'static str, egui::Color32) {
    match kind {
        ChangeKind::New => (t(locale, Key::ProjectChangedNew), theme::ok()),
        ChangeKind::Modified => (t(locale, Key::ProjectChangedModified), theme::badge_beta()),
        ChangeKind::Deleted => (t(locale, Key::ProjectChangedDeleted), theme::bad()),
    }
}

fn draw_changed(ui: &mut Ui, dashboard: &ProjectDashboard, locale: Locale) {
    section(
        ui,
        &format!(
            "{} ({})",
            t(locale, Key::ProjectChangedSection),
            dashboard.changed.items.len()
        ),
    );
    if dashboard.changed.is_empty() {
        let _ = hud(ui, t(locale, Key::ProjectChangedEmpty), theme::ok());
        return;
    }
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let _ = tag_chip(
                ui,
                &format!(
                    "{} {}",
                    t(locale, Key::ProjectChangedModified),
                    dashboard.changed.modified
                ),
                theme::badge_beta(),
            );
            let _ = tag_chip(
                ui,
                &format!(
                    "{} {}",
                    t(locale, Key::ProjectChangedNew),
                    dashboard.changed.new
                ),
                theme::ok(),
            );
            let _ = tag_chip(
                ui,
                &format!(
                    "{} {}",
                    t(locale, Key::ProjectChangedDeleted),
                    dashboard.changed.deleted
                ),
                theme::bad(),
            );
        });
        for item in &dashboard.changed.items {
            let (label, color) = change_tag(item.kind, locale);
            ui.horizontal(|ui| {
                let _ = tag_chip(ui, label, color);
                ui.label(
                    RichText::new(&item.rel_path)
                        .family(theme::mono())
                        .size(11.5)
                        .color(theme::muted()),
                );
            });
        }
    });
}

fn draw_subsystems(
    ui: &mut Ui,
    dashboard: &ProjectDashboard,
    locale: Locale,
    action: &mut ViewAction,
) {
    section(
        ui,
        &format!(
            "{} ({})",
            t(locale, Key::ProjectSubsystemsSection),
            dashboard.subsystems.len()
        ),
    );
    if dashboard.subsystems.is_empty() {
        let _ = hud(ui, t(locale, Key::ProjectNoModules), theme::faint());
        return;
    }
    for subsystem in &dashboard.subsystems {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(page_id) = &subsystem.page_id {
                    if text_button(ui, Some(Icon::Folder), &subsystem.name, false).clicked() {
                        action.select_id = Some(page_id.clone());
                    }
                } else {
                    ui.label(
                        RichText::new(&subsystem.name)
                            .family(theme::medium())
                            .size(12.5)
                            .color(theme::ink()),
                    );
                }
                let _ = hud(
                    ui,
                    &plural(
                        locale,
                        subsystem.modules.len(),
                        Key::ProjectModuleOne,
                        Key::ProjectModuleFew,
                        Key::ProjectModuleMany,
                    ),
                    theme::faint(),
                );
            });
            for module in &subsystem.modules {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(14.0);
                    let short = truncate_chars(&module.rel_path, 64);
                    if let Some(page_id) = &module.page_id {
                        if text_button(ui, Some(Icon::Doc), &short, false)
                            .on_hover_text(&module.rel_path)
                            .clicked()
                        {
                            action.select_id = Some(page_id.clone());
                        }
                    } else {
                        ui.label(
                            RichText::new(&short)
                                .family(theme::mono())
                                .size(11.5)
                                .color(theme::muted()),
                        );
                    }
                    if module.debt > 0 {
                        let _ = tag_chip(
                            ui,
                            &format!("{} {}", module.debt, t(locale, Key::ProjectDebtShort)),
                            theme::badge_beta(),
                        );
                    }
                    if let Some(preview) = &module.doc_preview {
                        let preview = preview.trim();
                        if !preview.is_empty() {
                            ui.label(
                                RichText::new(truncate_chars(preview, 60))
                                    .size(11.0)
                                    .color(theme::faint()),
                            );
                        }
                    }
                });
            }
        });
    }
}

fn draw_docs(
    ui: &mut Ui,
    dashboard: &ProjectDashboard,
    locale: Locale,
    action: &mut ViewAction,
) {
    section(
        ui,
        &format!(
            "{} ({})",
            t(locale, Key::ProjectDocsSection),
            dashboard.docs.len()
        ),
    );
    if dashboard.docs.is_empty() {
        let _ = hud(ui, t(locale, Key::ProjectNoDocs), theme::faint());
        return;
    }
    card(ui, |ui| {
        for doc in &dashboard.docs {
            ui.horizontal_wrapped(|ui| {
                if let Some(page_id) = &doc.page_id {
                    if text_button(ui, Some(Icon::Doc), &truncate_chars(&doc.title, 56), false)
                        .on_hover_text(&doc.rel_path)
                        .clicked()
                    {
                        action.select_id = Some(page_id.clone());
                    }
                } else {
                    ui.label(
                        RichText::new(&truncate_chars(&doc.title, 56))
                            .family(theme::medium())
                            .size(12.0)
                            .color(theme::ink()),
                    );
                }
                ui.label(
                    RichText::new(&doc.rel_path)
                        .family(theme::mono())
                        .size(11.0)
                        .color(theme::faint()),
                );
            });
        }
    });
}

fn draw_debt(ui: &mut Ui, dashboard: &ProjectDashboard, locale: Locale) {
    section(
        ui,
        &format!(
            "{} ({})",
            t(locale, Key::ProjectDebtSection),
            dashboard.debt_total
        ),
    );
    if dashboard.debt_by_file.is_empty() {
        let _ = hud(ui, t(locale, Key::ProjectNoDebt), theme::faint());
        return;
    }
    card(ui, |ui| {
        if !dashboard.debt_by_kind.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (kind, count) in &dashboard.debt_by_kind {
                    let _ = tag_chip(ui, &format!("{kind}: {count}"), theme::muted());
                }
            });
        }
        for file in &dashboard.debt_by_file {
            ui.horizontal_wrapped(|ui| {
                let _ = tag_chip(ui, &file.count.to_string(), theme::badge_beta());
                ui.label(
                    RichText::new(&file.rel_path)
                        .family(theme::mono())
                        .size(11.5)
                        .color(theme::muted()),
                );
            });
        }
    });
}

fn draw_tasks(
    ui: &mut Ui,
    dashboard: &ProjectDashboard,
    locale: Locale,
    action: &mut ViewAction,
) {
    section(ui, t(locale, Key::ProjectTasksSection));
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            super::stat(
                ui,
                &dashboard.tasks.total.to_string(),
                t(locale, Key::TasksTotal),
                theme::ink(),
            );
            super::stat(
                ui,
                &dashboard.tasks.open.to_string(),
                t(locale, Key::TasksOpen),
                theme::accent_ink(),
            );
            super::stat(
                ui,
                &dashboard.tasks.done.to_string(),
                t(locale, Key::TasksDone),
                theme::ok(),
            );
            super::stat(
                ui,
                &dashboard.tasks.overdue.to_string(),
                t(locale, Key::TasksOverdue),
                if dashboard.tasks.overdue > 0 {
                    theme::bad()
                } else {
                    theme::faint()
                },
            );
        });
        if text_button(ui, Some(Icon::Check), t(locale, Key::ProjectOpenPlanning), false)
            .clicked()
        {
            action.view = Some(View::Planning);
        }
    });
}

// ---------------------------------------------------------------------------
// Tests (UI-free builder + fixture)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::assemble_eml;
    use crate::project_parser::{ExtractedTodo, FileIndexMeta};
    use serde_json::json;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cc_project_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_capsule(dir: &Path, rel: &str, message_id: &str, subject: &str, blocks: Vec<serde_json::Value>) {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut capsule = Capsule::blank(message_id.to_string(), rel.to_string(), subject.to_string());
        capsule.blocks = blocks;
        fs::write(&path, assemble_eml(&capsule)).unwrap();
    }

    fn stat_ms(path: &Path) -> (i64, u64) {
        let metadata = fs::metadata(path).unwrap();
        let mtime = metadata
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        (mtime, metadata.len())
    }

    fn file_meta(root: &Path, rel: &str, capsule_file: &str, subsystem: &str, todos: Vec<ExtractedTodo>) -> FileIndexMeta {
        let path = root.join(rel);
        let bytes = fs::read(&path).unwrap();
        let (mtime, size) = stat_ms(&path);
        FileIndexMeta {
            hash: project_parser::compute_fast_hash(&bytes),
            mtime,
            size,
            capsule_file: capsule_file.to_string(),
            subsystem: subsystem.to_string(),
            doc_preview: Some("Entry point".to_string()),
            title: None,
            todos,
        }
    }

    /// Minimal `.capsule` fixture: real source files on disk + hand-written
    /// `index.eml` and `.index_state.json` (no ingestion needed).
    #[test]
    fn dashboard_builds_meta_modules_debt_tasks_and_changed() {
        let root = temp_dir("fixture");
        let vault_dir = root.join(".capsule");
        fs::create_dir_all(vault_dir.join("modules")).unwrap();
        fs::create_dir_all(vault_dir.join("subsystems")).unwrap();
        fs::create_dir_all(vault_dir.join("docs")).unwrap();

        // Project files on disk.
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n// TODO: wire cli\n").unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn lib() {}\n").unwrap();
        fs::write(root.join("src/extra.rs"), "pub fn extra() {}\n").unwrap();
        fs::write(root.join("README.md"), "# Demo\n").unwrap();

        let todo = ExtractedTodo {
            file_path: "src/main.rs".to_string(),
            line: 2,
            kind: "TODO".to_string(),
            text: "wire cli".to_string(),
        };
        let fixme = ExtractedTodo {
            file_path: "src/main.rs".to_string(),
            line: 1,
            kind: "FIXME".to_string(),
            text: "handle error".to_string(),
        };

        let mut main_meta = file_meta(
            &root,
            "src/main.rs",
            "modules/module_src-main-rs.eml",
            "src",
            vec![todo, fixme],
        );
        main_meta.doc_preview = Some("Entry point".to_string());
        let lib_meta = file_meta(&root, "src/lib.rs", "modules/module_src-lib-rs.eml", "src", Vec::new());
        let gone_meta = FileIndexMeta {
            hash: "deadbeefdeadbeef".to_string(),
            mtime: 0,
            size: 10,
            capsule_file: "modules/module_src-gone-rs.eml".to_string(),
            subsystem: "src".to_string(),
            doc_preview: None,
            title: None,
            todos: Vec::new(),
        };
        let mut readme_meta = file_meta(
            &root,
            "README.md",
            "docs/doc_README-md.eml",
            "docs",
            Vec::new(),
        );
        readme_meta.title = Some("Demo".to_string());

        // index.eml from the parser shape (callout with meta lines).
        let info = "Ecosystem: Rust (Cargo)\nRoot path: /tmp/demo\nSubsystems: 1\nModules indexed: 2\nDocumentation guides: 1\nPending code tasks: 2";
        write_capsule(
            &vault_dir,
            "index.eml",
            "<project-index-demo@capsuleos.local>",
            "📦 demo (Overview)",
            vec![
                json!({"id": "h1", "type": "heading", "data": {"level": 1, "text": "🦀 Project: demo"}}),
                json!({"id": "c1", "type": "callout", "data": {"icon": "info", "text": info}}),
            ],
        );
        // Subsystem, module and doc capsules so links resolve to a page.
        write_capsule(
            &vault_dir,
            "subsystems/subsystem_src.eml",
            "<subsystem-demo-src@capsuleos.local>",
            "📁 demo / src",
            vec![json!({"id": "p", "type": "paragraph", "data": {"text": "Subsystem src"}})],
        );
        write_capsule(
            &vault_dir,
            "modules/module_src-main-rs.eml",
            "<module-demo-src-main-rs@capsuleos.local>",
            "📄 demo / src/main.rs",
            vec![
                json!({"id": "p", "type": "paragraph", "data": {"text": "main module"}}),
                json!({
                    "id": "todo1",
                    "type": "todo_list",
                    "data": {"title": "Tasks", "items": [{"id": "t1", "text": "wire cli", "done": false}]}
                }),
            ],
        );
        write_capsule(
            &vault_dir,
            "modules/module_src-lib-rs.eml",
            "<module-demo-src-lib-rs@capsuleos.local>",
            "📄 demo / src/lib.rs",
            vec![json!({"id": "p", "type": "paragraph", "data": {"text": "lib module"}})],
        );
        write_capsule(
            &vault_dir,
            "docs/doc_README-md.eml",
            "<doc-demo-readme-md@capsuleos.local>",
            "📚 demo / Demo",
            vec![json!({"id": "p", "type": "paragraph", "data": {"text": "readme"}})],
        );

        // `.index_state.json`: main.rs changed on disk (append), gone.rs deleted,
        // extra.rs is untracked/new, lib.rs and README stay untouched.
        let modified_bytes = b"fn main() {}\n// TODO: wire cli\n// edited\n";
        fs::write(root.join("src/main.rs"), modified_bytes).unwrap();

        let mut files = HashMap::new();
        files.insert("src/main.rs".to_string(), main_meta);
        files.insert("src/lib.rs".to_string(), lib_meta);
        files.insert("src/gone.rs".to_string(), gone_meta);
        files.insert("README.md".to_string(), readme_meta);
        let state = IndexState {
            version: 1,
            project_name: "demo".to_string(),
            files,
        };
        fs::write(
            vault_dir.join(".index_state.json"),
            serde_json::to_string_pretty(&state).unwrap(),
        )
        .unwrap();

        let vault = Vault::load(vault_dir.clone());
        let dashboard = build_dashboard(&vault);

        assert!(dashboard.is_project, "`.capsule` vault is a project vault");
        assert_eq!(dashboard.project_name, "demo");
        assert_eq!(dashboard.ecosystem.as_deref(), Some("Rust (Cargo)"));
        assert_eq!(dashboard.root_path.as_deref(), Some("/tmp/demo"));
        assert_eq!(
            dashboard.index_page_id.as_deref(),
            Some("<project-index-demo@capsuleos.local>")
        );
        assert!(dashboard.last_indexed_ms.is_some(), "last indexed timestamp");
        assert!(dashboard.index_state_loaded);
        assert!(dashboard.index_page_loaded);

        // Subsystem tree and clickable page ids.
        assert_eq!(dashboard.subsystems.len(), 1);
        let src = &dashboard.subsystems[0];
        assert_eq!(src.name, "src");
        assert_eq!(
            src.page_id.as_deref(),
            Some("<subsystem-demo-src@capsuleos.local>")
        );
        assert_eq!(src.modules.len(), 3, "index_state modules plus the deleted one");
        let lib = src
            .modules
            .iter()
            .find(|module| module.rel_path == "src/lib.rs")
            .expect("lib module");
        assert_eq!(
            lib.page_id.as_deref(),
            Some("<module-demo-src-lib-rs@capsuleos.local>")
        );
        let main = src
            .modules
            .iter()
            .find(|module| module.rel_path == "src/main.rs")
            .expect("main module");
        assert_eq!(
            main.page_id.as_deref(),
            Some("<module-demo-src-main-rs@capsuleos.local>")
        );
        assert_eq!(main.debt, 2);
        let gone = src
            .modules
            .iter()
            .find(|module| module.rel_path == "src/gone.rs")
            .expect("deleted module still in index state");
        assert!(gone.page_id.is_none(), "deleted module has no capsule page");

        // Doc registry.
        assert_eq!(dashboard.docs.len(), 1);
        assert_eq!(dashboard.docs[0].rel_path, "README.md");
        assert_eq!(dashboard.docs[0].title, "Demo");
        assert_eq!(
            dashboard.docs[0].page_id.as_deref(),
            Some("<doc-demo-readme-md@capsuleos.local>")
        );

        // Tech debt: 2 comment tasks in one file, split TODO/FIXME.
        assert_eq!(dashboard.debt_total, 2);
        assert_eq!(dashboard.debt_by_file.len(), 1);
        assert_eq!(dashboard.debt_by_file[0].rel_path, "src/main.rs");
        assert_eq!(dashboard.debt_by_file[0].count, 2);
        assert_eq!(
            dashboard.debt_by_kind,
            vec![("FIXME".to_string(), 1), ("TODO".to_string(), 1)]
        );

        // Tasks from the planning aggregation.
        assert_eq!(dashboard.tasks.total, 1);
        assert_eq!(dashboard.tasks.open, 1);
        assert_eq!(dashboard.tasks.done, 0);

        // Changed since last index.
        let changed: Vec<(String, ChangeKind)> = dashboard
            .changed
            .items
            .iter()
            .map(|item| (item.rel_path.clone(), item.kind))
            .collect();
        assert_eq!(
            changed,
            vec![
                ("src/extra.rs".to_string(), ChangeKind::New),
                ("src/gone.rs".to_string(), ChangeKind::Deleted),
                ("src/main.rs".to_string(), ChangeKind::Modified),
            ]
        );
        assert_eq!(dashboard.changed.new, 1);
        assert_eq!(dashboard.changed.deleted, 1);
        assert_eq!(dashboard.changed.modified, 1);
        assert!(!dashboard.changed.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dashboard_empty_state_for_plain_vault() {
        let root = temp_dir("plain");
        let vault = Vault::load(root.join(".not-project"));
        let dashboard = build_dashboard(&vault);
        assert!(!dashboard.is_project);
        assert!(dashboard.subsystems.is_empty());
        assert!(dashboard.docs.is_empty());
        assert_eq!(dashboard.debt_total, 0);
        assert!(dashboard.debt_by_file.is_empty());
        assert!(dashboard.changed.is_empty());
        assert_eq!(dashboard.tasks.total, 0);
        assert!(dashboard.last_indexed_ms.is_none());
        let _ = fs::remove_dir_all(root);
    }

    /// After editing a source file the builder lists it; re-running the real
    /// ingest path clears the list (B2 acceptance).
    #[test]
    fn reindex_clears_changed_since_last_index() {
        let root = temp_dir("reindex");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"demo-reindex\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main.rs"),
            "fn main() {}\n// TODO: first\n",
        )
        .unwrap();
        fs::write(root.join("src/util.rs"), "pub fn util() {}\n").unwrap();

        let vault_dir = root.join(".capsule");
        project_parser::ingest_project(&root, &vault_dir).expect("ingest project");
        // Second pass tracks everything ingest itself scaffolds (AGENTS.md).
        project_parser::ingest_project(&root, &vault_dir).expect("second ingest");

        let vault = Vault::load(vault_dir.clone());
        let baseline = build_dashboard(&vault);
        assert!(
            baseline.changed.is_empty(),
            "fresh index has no changes: {:?}",
            baseline.changed.items
        );
        assert!(baseline.debt_total >= 1, "TODO comment extracted");
        assert!(!baseline.subsystems.is_empty(), "modules indexed");
        assert!(baseline.last_indexed_ms.is_some());

        // Touch a source file, add a new one and delete another.
        fs::write(
            root.join("src/main.rs"),
            "fn main() {}\n// TODO: first\n// changed\n",
        )
        .unwrap();
        fs::write(root.join("src/added.rs"), "pub fn added() {}\n").unwrap();
        fs::remove_file(root.join("src/util.rs")).unwrap();

        let vault = Vault::load(vault_dir.clone());
        let changed = build_dashboard(&vault);
        let kinds: Vec<(String, ChangeKind)> = changed
            .changed
            .items
            .iter()
            .map(|item| (item.rel_path.clone(), item.kind))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("src/added.rs".to_string(), ChangeKind::New),
                ("src/main.rs".to_string(), ChangeKind::Modified),
                ("src/util.rs".to_string(), ChangeKind::Deleted),
            ]
        );

        // Re-index: the changed list clears.
        project_parser::ingest_project(&root, &vault_dir).expect("reindex");
        let vault = Vault::load(vault_dir);
        let after = build_dashboard(&vault);
        assert!(
            after.changed.is_empty(),
            "re-index clears changed: {:?}",
            after.changed.items
        );

        let _ = fs::remove_dir_all(root);
    }

}
