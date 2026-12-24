//! Planning view: one task board over every page's todo blocks.
//!
//! Ported from `src/components/PlanningView.tsx` + `src/engine/planning.ts`:
//! agenda buckets, kanban columns, a Gantt timeline, a month calendar, the
//! cross-project filter bar, quick add, dependencies and ICS export.
//!
//! The view never mutates while it draws: it collects `Edit`s and applies them
//! to the vault afterwards, so egui borrows stay simple and every change goes
//! through one auditable path.

use chrono::Datelike;
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Ui,
};

use crate::i18n::{t, Key, Locale};
use crate::icons::{self, Icon};
use crate::planning::{
    self, add_days, bucket_of, human_date, is_blocked, is_date_key, month_grid, month_label,
    task_bar, task_stats, tasks_on_day, today_key, weekday_labels, Bucket, GanttRange, PlannedTask,
    TaskFilters, TaskStats, TodoItem,
};
use crate::theme;
use crate::ui_state::{PlanningFilters, UiState};
use crate::vault::Vault;
use crate::{
    checkbox, ghost, hud, icon_button, menu_header, menu_row, menu_separator, popover_frame,
    status_pill, tag_chip, text_button, truncate_chars,
};

use super::{centred, empty_state, header, section, segments, stat, ViewAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Agenda,
    Kanban,
    Gantt,
    Calendar,
}

impl Mode {
    /// Board modes in toolbar order (matches the mode segments).
    pub const ALL: [Mode; 4] = [Mode::Agenda, Mode::Kanban, Mode::Gantt, Mode::Calendar];

    /// Stable persistence key used by saved views (`view` block `mode`).
    pub fn key(self) -> &'static str {
        match self {
            Mode::Agenda => "agenda",
            Mode::Kanban => "kanban",
            Mode::Gantt => "gantt",
            Mode::Calendar => "calendar",
        }
    }

    /// Decode a persisted key; unknown values are `None` (caller ignores the
    /// malformed saved view instead of guessing a mode).
    pub fn from_key(key: &str) -> Option<Mode> {
        match key.trim().to_ascii_lowercase().as_str() {
            "agenda" => Some(Mode::Agenda),
            "kanban" => Some(Mode::Kanban),
            "gantt" => Some(Mode::Gantt),
            "calendar" => Some(Mode::Calendar),
            _ => None,
        }
    }
}

pub struct PlanningState {
    pub mode: Mode,
    pub filters: TaskFilters,
    pub quick_text: String,
    pub quick_due: String,
    pub quick_priority: String,
    pub year: i32,
    pub month: u32,
    pub focus_day: Option<String>,
    pub show_filters: bool,
    /// Task key waiting for a blocker to be picked.
    pub linking: Option<String>,
    /// Draft text of the day-panel quick add in the calendar.
    pub day_text: String,
    /// Key of the task currently dragged between calendar day cells.
    pub drag_key: Option<String>,
    /// In-progress due-date typing, keyed by task key. The row rebuilds its
    /// item from the vault every frame; without this buffer any input that is
    /// not yet a valid date (every keystroke before the last) would be thrown
    /// away and the field would fight the keyboard.
    pub due_drafts: std::collections::HashMap<String, String>,
    /// Memoised `collect` / filters / stats, invalidated by a cheap vault
    /// fingerprint (and the local day for today-relative results).
    cache: PlanningMemo,
    /// Gantt horizontal scale multiplier (1.0 = fit-to-width base cell).
    pub gantt_zoom: f32,
    /// Active Gantt bar drag, if any.
    gantt_drag: Option<GanttDrag>,
    /// Whether persisted filters were restored on the first frame.
    filters_restored: bool,
    /// Last filter snapshot known to be stored in `ui_state.json`.
    persisted_filters: Option<FilterSnap>,
}

#[derive(Clone, Debug)]
struct GanttDrag {
    key: String,
    /// Pointer screen X at press time, so day delta is absolute.
    press_x: f32,
    /// Pixels per day that were in effect when the drag started.
    cell_w: f32,
    delta_days: i64,
}

/// Cached planning projection of the vault. All task lists are behind `Arc`
/// so a frame only bumps refcounts; no task string or block is cloned while
/// the vault fingerprint is unchanged.
#[derive(Default)]
struct PlanningMemo {
    fingerprint: Option<u64>,
    all: std::sync::Arc<Vec<PlannedTask>>,
    stats: Option<(String, TaskStats)>,
    visible: Option<VisibleMemo>,
}

struct VisibleMemo {
    today: String,
    filters: FilterSnap,
    tasks: std::sync::Arc<Vec<PlannedTask>>,
}

/// Allocation-free snapshot of `TaskFilters` for equality checks (the
/// planning module's struct does not derive `PartialEq`).
#[derive(PartialEq, Eq)]
struct FilterSnap {
    text: String,
    status: String,
    priority: String,
    due: String,
    capsule_id: Option<String>,
    tag: Option<String>,
}

impl FilterSnap {
    fn of(filters: &TaskFilters) -> Self {
        Self {
            text: filters.text.clone(),
            status: filters.status.clone(),
            priority: filters.priority.clone(),
            due: filters.due.clone(),
            capsule_id: filters.capsule_id.clone(),
            tag: filters.tag.clone(),
        }
    }

    fn matches(&self, filters: &TaskFilters) -> bool {
        self.text == filters.text
            && self.status == filters.status
            && self.priority == filters.priority
            && self.due == filters.due
            && self.capsule_id == filters.capsule_id
            && self.tag == filters.tag
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[inline]
fn fnv_bytes(hash: u64, bytes: &[u8]) -> u64 {
    let mut h = hash;
    for &byte in bytes {
        h ^= byte as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

#[inline]
fn fnv_u64(hash: u64, value: u64) -> u64 {
    fnv_bytes(hash, &value.to_le_bytes())
}

#[inline]
fn fnv_str(hash: u64, value: &str) -> u64 {
    fnv_bytes(fnv_u64(hash, value.len() as u64), value.as_bytes())
}

/// Allocation-free structural hash of a JSON value (no `to_string`).
fn fnv_value(hash: u64, value: &serde_json::Value) -> u64 {
    use serde_json::Value;
    match value {
        Value::Null => fnv_bytes(hash, b"N"),
        Value::Bool(true) => fnv_bytes(hash, b"T"),
        Value::Bool(false) => fnv_bytes(hash, b"F"),
        Value::Number(n) => {
            let h = fnv_bytes(hash, b"#");
            if let Some(i) = n.as_i64() {
                fnv_bytes(fnv_u64(h, i as u64), b"i")
            } else if let Some(u) = n.as_u64() {
                fnv_bytes(fnv_u64(h, u), b"u")
            } else {
                fnv_u64(fnv_bytes(h, b"f"), n.as_f64().unwrap_or(f64::NAN).to_bits())
            }
        }
        Value::String(s) => fnv_str(fnv_bytes(hash, b"S"), s),
        Value::Array(items) => {
            let mut h = fnv_u64(fnv_bytes(hash, b"A"), items.len() as u64);
            for item in items {
                h = fnv_value(h, item);
            }
            h
        }
        Value::Object(map) => {
            let mut h = fnv_u64(fnv_bytes(hash, b"O"), map.len() as u64);
            for (key, val) in map {
                h = fnv_str(h, key);
                h = fnv_value(h, val);
            }
            h
        }
    }
}

/// Cheap allocation-free fingerprint of everything planning tasks depend on:
/// capsule identity/subject/tags, block count/type, and the full JSON of each
/// `todo_list` block (so add/toggle/reschedule/rename all invalidate it).
fn vault_fingerprint(vault: &Vault) -> u64 {
    let mut h = FNV_OFFSET;
    h = fnv_u64(h, vault.capsules.len() as u64);
    for capsule in &vault.capsules {
        h = fnv_str(h, &capsule.message_id);
        h = fnv_str(h, &capsule.subject);
        h = fnv_u64(h, capsule.tags.len() as u64);
        for tag in &capsule.tags {
            h = fnv_str(h, tag);
        }
        h = fnv_u64(h, capsule.blocks.len() as u64);
        for block in &capsule.blocks {
            let kind = crate::mime::block_type(block);
            h = fnv_str(h, kind);
            if kind == "todo_list" {
                h = fnv_value(h, block);
            }
        }
    }
    h
}

impl PlanningState {
    /// Wave 5 (B3): a saved view was applied from outside, so the first-frame
    /// `ui_state.json` restore must not overwrite the view's filters.
    pub fn mark_filters_restored(&mut self) {
        self.filters_restored = true;
    }

    /// On the first frame load the persisted planning filters unless the
    /// caller already set non-default filters in memory.
    fn restore_filters(&mut self) {
        if self.filters_restored {
            return;
        }
        self.filters_restored = true;
        let default = default_task_filters();
        if FilterSnap::of(&self.filters) == FilterSnap::of(&default) {
            self.filters = load_saved_filters();
            self.persisted_filters = Some(FilterSnap::of(&self.filters));
        } else {
            // Filters chosen programmatically before the first frame win;
            // persist them below only if they change afterwards.
            self.persisted_filters = Some(FilterSnap::of(&self.filters));
        }
    }

    /// Store the last used filters in `ui_state.json` when they changed.
    fn persist_filters(&mut self) {
        let current = FilterSnap::of(&self.filters);
        if self.persisted_filters.as_ref() != Some(&current) {
            save_planning_filters(&self.filters);
            self.persisted_filters = Some(current);
        }
    }

    /// Returns `(all tasks, filtered tasks, stats)` from the memo, rebuilding
    /// only the parts invalidated by the vault fingerprint, filters or day.
    fn memoized(
        &mut self,
        vault: &Vault,
        today: &str,
    ) -> (
        std::sync::Arc<Vec<PlannedTask>>,
        std::sync::Arc<Vec<PlannedTask>>,
        TaskStats,
    ) {
        let fingerprint = vault_fingerprint(vault);
        let memo = &mut self.cache;
        if memo.fingerprint != Some(fingerprint) {
            memo.fingerprint = Some(fingerprint);
            memo.all = std::sync::Arc::new(collect(vault));
            memo.visible = None;
            memo.stats = None;
        }
        let stats = match &memo.stats {
            Some((day, stats)) if day == today => stats.clone(),
            _ => {
                let stats = task_stats(&memo.all, today);
                memo.stats = Some((today.to_string(), stats.clone()));
                stats
            }
        };
        let hit = memo
            .visible
            .as_ref()
            .is_some_and(|v| v.today == today && v.filters.matches(&self.filters));
        let visible = if hit {
            memo.visible
                .as_ref()
                .expect("visible memo present")
                .tasks
                .clone()
        } else {
            let tasks = std::sync::Arc::new(planning::filter_tasks(
                &memo.all,
                &self.filters,
                today,
            ));
            memo.visible = Some(VisibleMemo {
                today: today.to_string(),
                filters: FilterSnap::of(&self.filters),
                tasks: tasks.clone(),
            });
            tasks
        };
        (memo.all.clone(), visible, stats)
    }
}

impl Default for PlanningState {
    /// Default planning state is **UI-free**: it never reads `ui_state.json`,
    /// so headless tests and direct `draw` callers get deterministic defaults
    /// regardless of what the user last persisted. The app opts in to the
    /// persisted filters explicitly through [`PlanningState::from_persisted_ui`].
    fn default() -> Self {
        let today = chrono::Local::now().date_naive();
        let filters = default_task_filters();
        let persisted_filters = Some(FilterSnap::of(&filters));
        Self {
            mode: Mode::Agenda,
            filters,
            quick_text: String::new(),
            quick_due: today_key(),
            quick_priority: "normal".into(),
            year: chrono::Datelike::year(&today),
            month: chrono::Datelike::month(&today),
            focus_day: None,
            show_filters: false,
            linking: None,
            day_text: String::new(),
            drag_key: None,
            due_drafts: std::collections::HashMap::new(),
            cache: PlanningMemo::default(),
            gantt_zoom: 1.0,
            gantt_drag: None,
            filters_restored: true,
            persisted_filters,
        }
    }
}

impl PlanningState {
    /// App startup constructor: load the filters saved in `ui_state.json`.
    pub fn from_persisted_ui() -> Self {
        let mut state = Self::default();
        let filters = load_saved_filters();
        state.persisted_filters = Some(FilterSnap::of(&filters));
        state.filters = filters;
        state
    }
}

fn default_task_filters() -> TaskFilters {
    TaskFilters {
        status: "all".into(),
        priority: "all".into(),
        due: "all".into(),
        ..TaskFilters::default()
    }
}

fn load_saved_filters() -> TaskFilters {
    UiState::load().planning_filters.to_task_filters()
}

fn save_planning_filters(filters: &TaskFilters) {
    let mut ui = UiState::load();
    let next = PlanningFilters::from_task_filters(filters);
    if ui.planning_filters != next {
        ui.planning_filters = next;
        ui.save();
    }
}

enum Edit {
    Toggle(String, String, TodoItem),
    Patch(String, String, TodoItem),
    Delete(String, String, String),
    Add {
        text: String,
        due: Option<String>,
        priority: String,
    },
}

pub fn draw(
    ui: &mut Ui,
    vault: &mut Vault,
    state: &mut PlanningState,
    locale: Locale,
    selected: Option<usize>,
) -> ViewAction {
    let mut action = ViewAction::default();
    let today = today_key();
    state.restore_filters();
    let (all_tasks, visible, stats) = state.memoized(vault, &today);
    let mut edits: Vec<Edit> = Vec::new();

    let subtitle = if stats.overdue > 0 {
        format!(
            "{} {} · {} {} · {} {}",
            stats.total,
            t(locale, Key::TasksTotal),
            stats.open,
            t(locale, Key::TasksOpen),
            stats.overdue,
            t(locale, Key::TasksOverdue),
        )
    } else {
        format!(
            "{} {} · {} {}",
            stats.total,
            t(locale, Key::TasksTotal),
            stats.open,
            t(locale, Key::TasksOpen),
        )
    };
    header(ui, t(locale, Key::PlanningTitle), &subtitle);

    // Toolbar: mode segments, stats, ICS export.
    let (_, bar_rect) = super::toolbar(ui);
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar_rect.shrink2(vec2(super::VIEW_PAD, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = 6.0;
    let options = [
        (t(locale, Key::Agenda), state.mode == Mode::Agenda),
        (t(locale, Key::Kanban), state.mode == Mode::Kanban),
        (t(locale, Key::Gantt), state.mode == Mode::Gantt),
        (t(locale, Key::Calendar), state.mode == Mode::Calendar),
    ];
    if let Some(index) = segments(&mut bar, &options) {
        state.mode = Mode::ALL[index];
    }
    bar.add_space(10.0);
    let filters_active = state.filters.is_active();
    if ghost(
        &mut bar,
        Icon::Filter,
        Some(t(locale, Key::Filters)),
        t(locale, Key::Filters),
        true,
        28.0,
    )
    .clicked()
    {
        state.show_filters = !state.show_filters;
    }
    if filters_active {
        bar.add_space(2.0);
        let _ = tag_chip(&mut bar, "filtered", theme::accent_ink());
        if text_button(&mut bar, None, t(locale, Key::ClearFilters), false).clicked() {
            state.filters.clear();
        }
    }

    // The right group gets its own right-to-left child anchored to the toolbar
    // edge on desktop. On compact viewports, avoid drawing it inside the same
    // rect to prevent text collisions with the segment tabs.
    if bar_rect.width() >= 600.0 {
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bar_rect.shrink2(vec2(super::VIEW_PAD, 4.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 0.0;
        if ghost(
            &mut right,
            Icon::Download,
            Some("ICS"),
            t(locale, Key::ExportIcs),
            !all_tasks.is_empty(),
            28.0,
        )
        .clicked()
        {
            export_ics(vault, locale);
        }
        right.add_space(12.0);
        stat(
            &mut right,
            &stats.overdue.to_string(),
            t(locale, Key::TasksOverdue),
            if stats.overdue > 0 {
                theme::bad()
            } else {
                theme::faint()
            },
        );
        right.add_space(10.0);
        stat(
            &mut right,
            &format!("{}%", stats.completion_rate),
            t(locale, Key::TasksDone),
            theme::ink(),
        );
        right.add_space(10.0);
        stat(
            &mut right,
            &stats.open.to_string(),
            t(locale, Key::TasksOpen),
            theme::ink(),
        );
    }

    if state.show_filters {
        filter_bar(ui, state, &all_tasks, locale);
    }

    // Always available: when the vault has no savable page yet, adding the
    // first task creates one instead of silently doing nothing.
    quick_add(ui, state, locale, &mut edits, true);

    let body = Rect::from_min_max(
        pos2(ui.max_rect().left(), ui.cursor().top()),
        ui.max_rect().right_bottom(),
    );
    let mut body_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(Layout::top_down(Align::Min)),
    );
    ScrollArea::vertical()
        .id_salt("planning-body")
        .auto_shrink([false, false])
        .show(&mut body_ui, |ui| {
            if all_tasks.is_empty() {
                empty_state(
                    ui,
                    Icon::Check,
                    t(locale, Key::PlanningTitle),
                    t(locale, Key::EmptyPlanning),
                );
                return;
            }
            if visible.is_empty() {
                empty_state(
                    ui,
                    Icon::Filter,
                    t(locale, Key::Filters),
                    t(locale, Key::EmptyFiltered),
                );
                return;
            }
            reminder_banner(ui, &all_tasks, &today, locale, &mut action, &mut edits);
            match state.mode {
                Mode::Agenda => agenda(
                    ui,
                    &visible,
                    &all_tasks,
                    &today,
                    locale,
                    state,
                    &mut edits,
                    &mut action,
                ),
                Mode::Kanban => kanban(
                    ui,
                    &visible,
                    &all_tasks,
                    &today,
                    locale,
                    &mut edits,
                    &mut action,
                ),
                Mode::Gantt => gantt(
                    ui,
                    &visible,
                    &today,
                    locale,
                    state,
                    &mut edits,
                    &mut action,
                ),
                Mode::Calendar => {
                    calendar(ui, &visible, &today, state, locale, &mut edits, &mut action)
                }
            }
            ui.add_space(60.0);
        });

    let _ = selected;
    apply(vault, &edits, locale, &mut action);
    state.persist_filters();
    action
}

/// Local deadline reminders: open tasks whose reminder window has started.
/// Clicking one opens its source page. No daemon or network is involved;
/// the lead time lives in the task inside its .eml capsule.
fn reminder_banner(
    ui: &mut Ui,
    all_tasks: &[PlannedTask],
    today: &str,
    locale: Locale,
    action: &mut ViewAction,
    edits: &mut Vec<Edit>,
) {
    let reminders = planning::due_reminders(all_tasks, today);
    if reminders.is_empty() {
        return;
    }
    section(
        ui,
        &format!("{} · {}", t(locale, Key::Reminders), reminders.len()),
    );
    for reminder in reminders.iter().take(5) {
        let task = &reminder.task;
        let when = if reminder.days_until_due < 0 {
            format!(
                "{} {} {}",
                t(locale, Key::ReminderOverdue),
                -reminder.days_until_due,
                t(locale, Key::SpanDays)
            )
        } else if reminder.days_until_due == 0 {
            t(locale, Key::ReminderDueToday).to_string()
        } else {
            format!(
                "{} {} {}",
                t(locale, Key::ReminderDueIn),
                reminder.days_until_due,
                t(locale, Key::SpanDays)
            )
        };
        let label = format!(
            "{} — {} · {}",
            truncate_chars(&task.item.text, 64),
            when,
            truncate_chars(&task.capsule_subject, 32)
        );
        if text_button(
            ui,
            Some(Icon::Calendar),
            &label,
            reminder.days_until_due < 0,
        )
        .clicked()
        {
            action.select = capsule_index(action, &task.capsule_id);
        }
        if text_button(ui, None, t(locale, Key::ReminderSnooze), false).clicked() {
            let mut item = task.item.clone();
            item.snooze_tomorrow(today);
            edits.push(Edit::Patch(task.capsule_id.clone(), task.block_id.clone(), item));
        }
    }
    ui.add_space(8.0);
}

fn collect(vault: &Vault) -> Vec<PlannedTask> {
    let mut tasks = Vec::new();
    for capsule in &vault.capsules {
        tasks.extend(planning::tasks_in_capsule(
            &capsule.message_id,
            &capsule.subject,
            &capsule.tags,
            &capsule.blocks,
        ));
    }
    tasks
}

fn apply(vault: &mut Vault, edits: &[Edit], locale: Locale, action: &mut ViewAction) {
    for edit in edits {
        let changed = match edit {
            Edit::Toggle(capsule_id, block_id, item) => {
                patch_item(vault, capsule_id, block_id, item)
            }
            Edit::Patch(capsule_id, block_id, item) => {
                patch_item(vault, capsule_id, block_id, item)
            }
            Edit::Delete(capsule_id, block_id, item_id) => {
                delete_item(vault, capsule_id, block_id, item_id)
            }
            Edit::Add {
                text,
                due,
                priority,
            } => add_task(vault, text, due.clone(), priority),
        };
        if let Some(index) = changed {
            action.changed = true;
            action.touched.push(index);
            if matches!(edit, Edit::Add { .. }) {
                action.toast = Some(t(locale, Key::TaskAdded).to_string());
            }
        }
    }
}

/// Applies the item patch and returns the touched capsule's index.
fn patch_item(
    vault: &mut Vault,
    capsule_id: &str,
    block_id: &str,
    item: &TodoItem,
) -> Option<usize> {
    let index = vault
        .capsules
        .iter()
        .position(|capsule| capsule.message_id == capsule_id)?;
    let block = vault
        .capsules
        .get_mut(index)?
        .blocks
        .iter_mut()
        .find(|block| block.get("id").and_then(|id| id.as_str()) == Some(block_id))?;
    planning::patch_item(block, &item.id, item).then_some(index)
}

/// Removes the item and returns the touched capsule's index.
fn delete_item(
    vault: &mut Vault,
    capsule_id: &str,
    block_id: &str,
    item_id: &str,
) -> Option<usize> {
    let index = vault
        .capsules
        .iter()
        .position(|capsule| capsule.message_id == capsule_id)?;
    let block = vault
        .capsules
        .get_mut(index)?
        .blocks
        .iter_mut()
        .find(|block| block.get("id").and_then(|id| id.as_str()) == Some(block_id))?;
    let Some(items) = block
        .get_mut("data")
        .and_then(|data| data.get_mut("items"))
        .and_then(|items| items.as_array_mut())
    else {
        return None;
    };
    let before = items.len();
    items.retain(|item| item.get("id").and_then(|id| id.as_str()) != Some(item_id));
    (items.len() != before).then_some(index)
}

/// Appends the task to a page that can actually be saved and returns its
/// index: a native inbox page first, then any native page. Tasks dropped
/// onto an imported read-only .eml used to sit in memory only and vanish on
/// the next reload; when the vault has no native page at all, a fresh one is
/// created so the task always has a home.
fn add_task(vault: &mut Vault, text: &str, due: Option<String>, priority: &str) -> Option<usize> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let item = serde_json::json!({
        "id": format!("item_{}", crate::now_nanos()),
        "text": text,
        "done": false,
        "status": "todo",
        "due": due,
        "priority": priority,
    });
    let target = vault
        .capsules
        .iter()
        .position(|capsule| capsule.native && capsule.tags.iter().any(|tag| tag == "#inbox"))
        .or_else(|| vault.capsules.iter().position(|capsule| capsule.native));
    if let Some(index) = target {
        push_task_item(&mut vault.capsules[index], item);
        return Some(index);
    }
    let index = vault.create_page(None).ok()?;
    let capsule = &mut vault.capsules[index];
    capsule.subject = "Tasks".to_string();
    capsule.tags.push("#inbox".to_string());
    capsule.blocks.push(serde_json::json!({
        "id": crate::mime::new_block_id("todo_list"),
        "type": "todo_list",
        "data": { "items": [item] }
    }));
    Some(index)
}

/// Puts the item into the page's first todo block, creating the block when
/// the page does not have one yet.
fn push_task_item(capsule: &mut crate::mime::Capsule, item: serde_json::Value) {
    let block = capsule
        .blocks
        .iter_mut()
        .find(|block| crate::mime::block_type(block) == "todo_list");
    match block {
        Some(block) => {
            if !block.get("data").is_some_and(|data| data.is_object()) {
                block["data"] = serde_json::json!({ "items": [] });
            }
            if !block["data"]
                .get("items")
                .is_some_and(|items| items.is_array())
            {
                block["data"]["items"] = serde_json::json!([]);
            }
            block["data"]["items"]
                .as_array_mut()
                .expect("items is an array")
                .push(item);
        }
        None => capsule.blocks.push(serde_json::json!({
            "id": crate::mime::new_block_id("todo_list"),
            "type": "todo_list",
            "data": { "items": [item] }
        })),
    }
}

fn export_ics(vault: &Vault, locale: Locale) {
    let tasks = collect(vault);
    if tasks.is_empty() {
        return;
    }
    let name = planning::ics_file_name(&today_key());
    let Some(path) = crate::util::dialog::FileDialog::new()
        .set_title(t(locale, Key::ExportIcs))
        .set_file_name(&name)
        .add_filter("iCalendar", &["ics"])
        .save_file()
    else {
        return;
    };
    let ics = planning::build_ics(
        &tasks,
        &planning::IcsOptions {
            lang: locale,
            ..planning::IcsOptions::default()
        },
        chrono::Utc::now(),
    );
    let _ = std::fs::write(path, ics);
}

// ---------------------------------------------------------------------------
// Filters and quick add
// ---------------------------------------------------------------------------

fn filter_bar(ui: &mut Ui, state: &mut PlanningState, all: &[PlannedTask], locale: Locale) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::sunken());
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(super::VIEW_PAD, 9.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut bar;
    ui.spacing_mut().item_spacing.x = 6.0;

    // Text
    let width = 150.0;
    Frame::new()
        .fill(theme::controls())
        .corner_radius(theme::RADIUS)
        .stroke(theme::hairline())
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(&mut state.filters.text)
                    .frame(Frame::NONE)
                    .margin(Margin::same(0))
                    .desired_width(width)
                    .font(FontId::new(12.0, egui::FontFamily::Proportional))
                    .hint_text(t(locale, Key::FilterText)),
            );
        });

    let status_options = [
        ("all", t(locale, Key::All)),
        ("open", t(locale, Key::Open)),
        ("todo", t(locale, Key::StatusTodo)),
        ("doing", t(locale, Key::StatusDoing)),
        ("done", t(locale, Key::Done)),
    ];
    if let Some(pick) = menu_choice(ui, &state.filters.status, &status_options) {
        state.filters.status = pick;
    }
    let priority_options = [
        ("all", t(locale, Key::All)),
        ("high", t(locale, Key::PriorityHigh)),
        ("normal", t(locale, Key::PriorityNormal)),
        ("low", t(locale, Key::PriorityLow)),
    ];
    if let Some(pick) = menu_choice(ui, &state.filters.priority, &priority_options) {
        state.filters.priority = pick;
    }
    let due_options = [
        ("all", t(locale, Key::All)),
        ("overdue", t(locale, Key::Overdue)),
        ("today", t(locale, Key::Today)),
        ("week", t(locale, Key::ThisWeek)),
        ("none", t(locale, Key::NoDate)),
    ];
    if let Some(pick) = menu_choice(ui, &state.filters.due, &due_options) {
        state.filters.due = pick;
    }

    let mut capsules: Vec<(String, String)> = {
        let mut seen: Vec<(String, String)> = Vec::new();
        for task in all {
            if !seen.iter().any(|(id, _)| id == &task.capsule_id) {
                seen.push((task.capsule_id.clone(), task.capsule_subject.clone()));
            }
        }
        seen.sort_by(|a, b| a.1.cmp(&b.1));
        seen
    };
    capsules.truncate(12);
    let capsule_current = state.filters.capsule_id.clone().unwrap_or_default();
    let capsule_label = capsules
        .iter()
        .find(|(id, _)| id == &capsule_current)
        .map(|(_, subject)| truncate_chars(subject, 18))
        .unwrap_or_else(|| t(locale, Key::FilterCapsule).to_string());
    let response = ghost(
        ui,
        Icon::Doc,
        Some(&capsule_label),
        t(locale, Key::FilterCapsule),
        true,
        26.0,
    );
    egui::Popup::menu(&response)
        .frame(popover_frame())
        .align(egui::RectAlign::BOTTOM_START)
        .show(|ui| {
            ui.set_min_width(200.0);
            if menu_row(
                ui,
                None,
                t(locale, Key::All),
                None,
                capsule_current.is_empty(),
                true,
                false,
            )
            .clicked()
            {
                state.filters.capsule_id = None;
            }
            for (id, subject) in &capsules {
                if menu_row(
                    ui,
                    Some(Icon::Doc),
                    &truncate_chars(subject, 34),
                    None,
                    &capsule_current == id,
                    true,
                    false,
                )
                .clicked()
                {
                    state.filters.capsule_id = Some(id.clone());
                }
            }
        });

    let mut tags = planning::task_tags(all);
    tags.truncate(12);
    let tag_label = state
        .filters
        .tag
        .clone()
        .unwrap_or_else(|| t(locale, Key::FilterTag).to_string());
    let response = ghost(
        ui,
        Icon::Tag,
        Some(&tag_label),
        t(locale, Key::FilterTag),
        true,
        26.0,
    );
    egui::Popup::menu(&response)
        .frame(popover_frame())
        .align(egui::RectAlign::BOTTOM_START)
        .show(|ui| {
            ui.set_min_width(180.0);
            if menu_row(
                ui,
                None,
                t(locale, Key::All),
                None,
                state.filters.tag.is_none(),
                true,
                false,
            )
            .clicked()
            {
                state.filters.tag = None;
            }
            for tag in &tags {
                if menu_row(
                    ui,
                    Some(Icon::Tag),
                    tag,
                    None,
                    state.filters.tag.as_deref() == Some(tag.as_str()),
                    true,
                    false,
                )
                .clicked()
                {
                    state.filters.tag = Some(tag.clone());
                }
            }
        });
}

fn menu_choice(ui: &mut Ui, current: &str, options: &[(&str, &str)]) -> Option<String> {
    let label = options
        .iter()
        .find(|(id, _)| *id == current)
        .map(|(_, label)| *label)
        .unwrap_or(current);
    let response = ghost(ui, Icon::ChevronDown, Some(label), label, true, 26.0);
    let mut picked = None;
    egui::Popup::menu(&response)
        .frame(popover_frame())
        .align(egui::RectAlign::BOTTOM_START)
        .show(|ui| {
            ui.set_min_width(170.0);
            for (id, label) in options {
                if menu_row(ui, None, label, None, *id == current, true, false).clicked() {
                    picked = Some((*id).to_string());
                }
            }
        });
    picked
}

fn quick_add(
    ui: &mut Ui,
    state: &mut PlanningState,
    locale: Locale,
    edits: &mut Vec<Edit>,
    enabled: bool,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::sunken());
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, theme::hairline());
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(super::VIEW_PAD, 11.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut bar;
    ui.spacing_mut().item_spacing.x = 6.0;
    icons::paint(
        ui.painter(),
        Rect::from_min_size(ui.cursor().min + vec2(2.0, 5.0), vec2(13.0, 13.0)),
        Icon::Plus,
        theme::faint(),
    );
    ui.add_space(20.0);

    let response = ui.add_sized(
        vec2((ui.available_width() - 300.0).max(160.0), 28.0),
        TextEdit::singleline(&mut state.quick_text)
            .frame(Frame::NONE)
            .margin(Margin::same(0))
            .font(FontId::new(13.5, egui::FontFamily::Proportional))
            .hint_text(t(locale, Key::QuickAdd)),
    );
    let submit = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

    let mut due = state.quick_due.clone();
    let due_invalid = !is_date_key(&due);
    let due_response = ui.add_sized(
        vec2(92.0, 24.0),
        TextEdit::singleline(&mut due)
            .frame(Frame::NONE)
            .margin(Margin::same(2))
            .font(FontId::new(10.5, theme::mono()))
            .text_color(if due_invalid {
                theme::bad()
            } else {
                theme::muted()
            }),
    );
    if due_response.changed() {
        state.quick_due = due.clone();
    }

    let priority = match state.quick_priority.as_str() {
        "high" => t(locale, Key::PriorityHigh),
        "low" => t(locale, Key::PriorityLow),
        _ => t(locale, Key::PriorityNormal),
    };
    let priority_response = ghost(
        ui,
        Icon::ChevronDown,
        Some(priority),
        t(locale, Key::Priority),
        true,
        26.0,
    );
    egui::Popup::menu(&priority_response)
        .frame(popover_frame())
        .align(egui::RectAlign::BOTTOM_END)
        .show(|ui| {
            for (id, label) in [
                ("high", t(locale, Key::PriorityHigh)),
                ("normal", t(locale, Key::PriorityNormal)),
                ("low", t(locale, Key::PriorityLow)),
            ] {
                if menu_row(
                    ui,
                    None,
                    label,
                    None,
                    state.quick_priority == id,
                    true,
                    false,
                )
                .clicked()
                {
                    state.quick_priority = id.to_string();
                }
            }
        });

    if ui
        .add_enabled(
            enabled,
            egui::Button::new(RichText::new(t(locale, Key::AddTask)).size(11.5)),
        )
        .clicked()
        || submit
    {
        if !state.quick_text.trim().is_empty() {
            edits.push(Edit::Add {
                text: state.quick_text.trim().to_string(),
                due: Some(state.quick_due.clone()).filter(|due| is_date_key(due)),
                priority: state.quick_priority.clone(),
            });
            state.quick_text.clear();
        }
    }
}

// ---------------------------------------------------------------------------
// Agenda
// ---------------------------------------------------------------------------

fn agenda(
    ui: &mut Ui,
    visible: &[PlannedTask],
    all: &[PlannedTask],
    today: &str,
    locale: Locale,
    state: &mut PlanningState,
    edits: &mut Vec<Edit>,
    action: &mut ViewAction,
) {
    for (bucket, tasks) in planning::group_tasks(visible, today) {
        section(ui, bucket.title(locale));
        for task in &tasks {
            task_row(ui, task, all, today, locale, state, edits, action);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn task_row(
    ui: &mut Ui,
    task: &PlannedTask,
    all: &[PlannedTask],
    today: &str,
    locale: Locale,
    state: &mut PlanningState,
    edits: &mut Vec<Edit>,
    action: &mut ViewAction,
) {
    let mut item = task.item.clone();
    let mut touched = false;
    let blocked = is_blocked(task, all);

    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    // The row itself is clickable and opens the plan's source page; widgets
    // drawn after it (checkbox, edits, pills) sit on top and win the pointer.
    let row_hit = ui
        .interact(
            rect,
            egui::Id::unique(("plan-row", task.key())),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::wash());
    }
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(8.0, 4.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut row;
    ui.spacing_mut().item_spacing.x = 8.0;

    let mut done = item.is_done();
    if checkbox(ui, &mut done).changed() {
        if done && item.complete_recurring(today) {
            // Recurring task rolled to its next due day, stays open.
        } else {
            item.done = done;
            item.status = Some(if done { "done".into() } else { "todo".into() });
        }
        edits.push(Edit::Toggle(
            task.capsule_id.clone(),
            task.block_id.clone(),
            item.clone(),
        ));
    }

    // Text: inline edit.
    let width = (ui.available_width() - 250.0).max(120.0);
    let response = ui.add_sized(
        vec2(width, 24.0),
        TextEdit::singleline(&mut item.text)
            .frame(Frame::NONE)
            .margin(Margin::same(0))
            .font(FontId::new(13.0, egui::FontFamily::Proportional))
            .text_color(if done { theme::faint() } else { theme::ink() }),
    );
    if response.changed() {
        touched = true;
    }

    if blocked {
        let _ = tag_chip(ui, t(locale, Key::BlockedShort), theme::badge_beta());
    }

    // Due date edit. While the text is not a complete date yet it lives in
    // the draft buffer, so the field keeps what the user typed between
    // frames instead of snapping back to the stored value.
    let task_key = task.key();
    let mut due = state
        .due_drafts
        .get(&task_key)
        .cloned()
        .unwrap_or_else(|| item.due.clone().unwrap_or_default());
    let shown_overdue = is_date_key(&due) && planning::days_between(today, &due) < 0;
    let due_color = if due.is_empty() {
        theme::faint()
    } else if is_date_key(&due) {
        if shown_overdue {
            theme::bad()
        } else {
            theme::muted()
        }
    } else {
        theme::bad()
    };
    let due_response = ui
        .add_sized(
            vec2(84.0, 22.0),
            TextEdit::singleline(&mut due)
                .frame(Frame::NONE)
                .margin(Margin::same(0))
                .font(FontId::new(9.5, theme::mono()))
                .text_color(due_color)
                .id(egui::Id::unique(("due-edit", &task_key)))
                // A quiet em dash for «no date»; the full format lives in the
                // hover tooltip — the 84 px cell clips «YYYY-MM-DD» to noise.
                .hint_text("—"),
        )
        .on_hover_text(t(locale, Key::DueDateHint));
    if due_response.changed() {
        let trimmed = due.trim().to_string();
        if trimmed.is_empty() {
            item.due = None;
            touched = true;
            state.due_drafts.remove(&task_key);
        } else if is_date_key(&trimmed) {
            item.due = Some(trimmed);
            touched = true;
            state.due_drafts.remove(&task_key);
        } else {
            state.due_drafts.insert(task_key.clone(), due.clone());
        }
    }
    if due_response.lost_focus() {
        if let Some(raw) = state.due_drafts.remove(&task_key) {
            let trimmed = raw.trim().to_string();
            if is_date_key(&trimmed) && item.due.as_deref() != Some(trimmed.as_str()) {
                item.due = Some(trimmed);
                touched = true;
            }
        }
    }

    let status = status_pill(ui, &item.status());
    egui::Popup::menu(&status)
        .frame(popover_frame())
        .align(egui::RectAlign::BOTTOM_END)
        .show(|ui| {
            ui.set_min_width(190.0);
            menu_header(ui, t(locale, Key::Status));
            for (id, label) in [
                ("todo", t(locale, Key::StatusTodo)),
                ("doing", t(locale, Key::StatusDoing)),
                ("done", t(locale, Key::StatusDone)),
            ] {
                if menu_row(ui, None, label, None, item.status() == id, true, false).clicked() {
                    item.status = Some(id.to_string());
                    item.done = id == "done";
                    touched = true;
                }
            }
            menu_separator(ui);
            menu_header(ui, t(locale, Key::Priority));
            for (id, label) in [
                ("high", t(locale, Key::PriorityHigh)),
                ("normal", t(locale, Key::PriorityNormal)),
                ("low", t(locale, Key::PriorityLow)),
            ] {
                if menu_row(ui, None, label, None, item.priority() == id, true, false).clicked() {
                    item.priority = Some(id.to_string());
                    touched = true;
                }
            }
            menu_separator(ui);
            menu_header(ui, t(locale, Key::Reminder));
            for (days, label) in [
                (-1, t(locale, Key::ReminderOff)),
                (0, t(locale, Key::ReminderOnDue)),
                (1, t(locale, Key::Reminder1Day)),
                (3, t(locale, Key::Reminder3Days)),
                (7, t(locale, Key::Reminder7Days)),
            ] {
                let current = item.remind_days_before.unwrap_or(1);
                if menu_row(ui, None, label, None, current == days, true, false).clicked() {
                    item.remind_days_before = Some(days);
                    touched = true;
                }
            }
            menu_separator(ui);
            menu_header(ui, t(locale, Key::Repeat));
            for (id, label) in [
                (None, t(locale, Key::RepeatOff)),
                (Some("daily"), t(locale, Key::RepeatDaily)),
                (Some("weekly"), t(locale, Key::RepeatWeekly)),
                (Some("monthly"), t(locale, Key::RepeatMonthly)),
                (Some("yearly"), t(locale, Key::RepeatYearly)),
            ] {
                if menu_row(ui, None, label, None, item.repeat.as_deref() == id, true, false).clicked() {
                    item.repeat = id.map(str::to_string);
                    touched = true;
                }
            }
            menu_separator(ui);
            menu_header(ui, t(locale, Key::BlockedBy));
            if menu_row(
                ui,
                None,
                t(locale, Key::NoDependency),
                None,
                item.blocked_by.is_empty(),
                true,
                false,
            )
            .clicked()
            {
                item.blocked_by.clear();
                touched = true;
            }
            for other in all {
                if other.key() == task.key() {
                    continue;
                }
                let label = truncate_chars(&other.item.text, 28);
                let checked = item.blocked_by.contains(&other.key());
                if menu_row(ui, None, &label, None, checked, true, false).clicked() {
                    let target = other.key();
                    if checked {
                        item.blocked_by.retain(|key| key != &target);
                    } else if !planning::would_create_cycle(all, &task.key(), &target) {
                        item.blocked_by.push(target);
                    }
                    touched = true;
                }
            }
            menu_separator(ui);
            if menu_row(
                ui,
                Some(Icon::Trash),
                t(locale, Key::Remove),
                None,
                false,
                true,
                true,
            )
            .clicked()
            {
                edits.push(Edit::Delete(
                    task.capsule_id.clone(),
                    task.block_id.clone(),
                    task.item.id.clone(),
                ));
            }
        });

    // Capsule link.
    let capsule = truncate_chars(&task.capsule_subject, 20);
    let link = text_button(ui, Some(Icon::Doc), &capsule, false);
    if link.clicked() {
        if let Some(index) = capsule_index(action, &task.capsule_id) {
            action.select = Some(index);
        }
    }
    link.on_hover_text(&task.capsule_subject);

    if touched {
        edits.push(Edit::Patch(
            task.capsule_id.clone(),
            task.block_id.clone(),
            item,
        ));
    }
    if row_hit.clicked() {
        action.select_id = Some(task.capsule_id.clone());
    }

    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::fade(theme::line(), 0.5)),
    );
}

/// The shell resolves the message id to a page index after drawing; the view
/// never needs to know the vault ordering.
fn capsule_index(action: &mut ViewAction, id: &str) -> Option<usize> {
    action.select_id = Some(id.to_string());
    None
}

// ---------------------------------------------------------------------------
// Kanban
// ---------------------------------------------------------------------------

fn kanban(
    ui: &mut Ui,
    visible: &[PlannedTask],
    all: &[PlannedTask],
    today: &str,
    locale: Locale,
    edits: &mut Vec<Edit>,
    action: &mut ViewAction,
) {
    let columns = planning::group_by_status(visible);
    let labels = [
        t(locale, Key::StatusTodo),
        t(locale, Key::StatusDoing),
        t(locale, Key::StatusDone),
    ];
    let available = ui.available_width() - super::VIEW_PAD * 2.0 - 20.0;
    let width = (available / 3.0).max(180.0);
    ui.add_space(14.0);
    ui.horizontal_top(|ui| {
        ui.add_space(super::VIEW_PAD);
        ui.spacing_mut().item_spacing.x = 10.0;
        for (index, column) in columns.iter().enumerate() {
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                Frame::new()
                    .fill(theme::wash())
                    .corner_radius(theme::RADIUS)
                    .stroke(theme::hairline())
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let _ = hud(ui, labels[index], theme::muted());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(column.len().to_string())
                                        .family(theme::mono())
                                        .size(9.5)
                                        .color(theme::faint()),
                                );
                            });
                        });
                        ui.add_space(6.0);
                        ScrollArea::vertical()
                            .id_salt(("kanban", index))
                            .max_height(ui.available_height() - 40.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for task in column {
                                    kanban_card(ui, task, all, today, locale, edits, action, index);
                                }
                            });
                    });
            });
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn kanban_card(
    ui: &mut Ui,
    task: &PlannedTask,
    all: &[PlannedTask],
    today: &str,
    locale: Locale,
    edits: &mut Vec<Edit>,
    action: &mut ViewAction,
    column: usize,
) {
    let blocked = is_blocked(task, all);
    let overdue = bucket_of(task, today) == Bucket::Overdue;
    let card = Frame::new()
        .fill(theme::bg())
        .corner_radius(theme::RADIUS)
        .stroke(theme::hairline())
        .inner_margin(Margin {
            left: 9,
            right: 7,
            top: 7,
            bottom: 7,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut item = task.item.clone();
            let mut touched = false;
            let mut done = item.is_done();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if checkbox(ui, &mut done).changed() {
                    item.done = done;
                    item.status = Some(if done { "done".into() } else { "todo".into() });
                    touched = true;
                }
                let response = ui.add_sized(
                    vec2(ui.available_width() - 8.0, 20.0),
                    TextEdit::multiline(&mut item.text)
                        .frame(Frame::NONE)
                        .margin(Margin::same(0))
                        .desired_rows(1)
                        .font(FontId::new(12.5, egui::FontFamily::Proportional))
                        .text_color(if done { theme::faint() } else { theme::ink() }),
                );
                if response.changed() {
                    touched = true;
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(due) = &item.due {
                    ui.label(
                        RichText::new(if is_date_key(due) {
                            human_date(due, locale)
                        } else {
                            due.clone()
                        })
                        .family(theme::mono())
                        .size(9.0)
                        .color(if overdue {
                            theme::bad()
                        } else {
                            theme::faint()
                        }),
                    );
                }
                if blocked {
                    let _ = tag_chip(ui, t(locale, Key::BlockedShort), theme::badge_beta());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if column < 2 {
                        if icon_button(ui, Icon::ChevronRight, "→", true, false).clicked() {
                            item.status = Some(if column == 0 { "doing" } else { "done" }.into());
                            item.done = column == 1;
                            touched = true;
                        }
                    }
                    if column > 0 {
                        if icon_button(ui, Icon::ChevronLeft, "←", true, false).clicked() {
                            item.status = Some(if column == 2 { "doing" } else { "todo" }.into());
                            item.done = false;
                            touched = true;
                        }
                    }
                });
            });
            if text_button(
                ui,
                Some(Icon::Doc),
                &truncate_chars(&task.capsule_subject, 24),
                false,
            )
            .clicked()
            {
                action.select = capsule_index(action, &task.capsule_id);
            }
            if touched {
                edits.push(Edit::Patch(
                    task.capsule_id.clone(),
                    task.block_id.clone(),
                    item,
                ));
            }
        });
    let _ = card;
    ui.add_space(6.0);
}

// ---------------------------------------------------------------------------
// Gantt
// ---------------------------------------------------------------------------

const GANTT_LABEL_W: f32 = 230.0;
const GANTT_MIN_CELL: f32 = 14.0;
const GANTT_MAX_CELL: f32 = 96.0;
const GANTT_ZOOM_MIN: f32 = 0.5;
const GANTT_ZOOM_MAX: f32 = 3.0;
const GANTT_ZOOM_STEP: f32 = 0.25;

fn clamp_gantt_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(GANTT_ZOOM_MIN, GANTT_ZOOM_MAX)
    } else {
        1.0
    }
}

/// Pixels per day for the Gantt scale: fit-to-width base cell scaled by the
/// zoom multiplier, never below the minimum readable column (14 px).
fn gantt_cell_width(available_width: f32, days: usize, zoom: f32) -> f32 {
    let days = days.max(1) as f32;
    let fit = ((available_width - super::VIEW_PAD * 2.0 - GANTT_LABEL_W) / days)
        .clamp(GANTT_MIN_CELL, 40.0);
    (fit * clamp_gantt_zoom(zoom)).clamp(GANTT_MIN_CELL, GANTT_MAX_CELL)
}

/// Shift a `YYYY-MM-DD` date, or the date prefix of a floating time key, by
/// whole local calendar days.
fn shift_date_value(value: &str, days: i64) -> Option<String> {
    if is_date_key(value) {
        return Some(add_days(value, days));
    }
    if value.len() > 10 && value.as_bytes()[10] == b'T' && is_date_key(&value[..10]) {
        return Some(format!("{}{}", add_days(&value[..10], days), &value[10..]));
    }
    None
}

/// New `(start, due)` after moving a Gantt bar by `days`. A task with `start`
/// moves its whole `start..due` interval; a task without `start` moves only
/// `due`. Returns `None` when there is nothing to shift.
fn shift_task_dates(item: &TodoItem, days: i64) -> Option<(Option<String>, Option<String>)> {
    if days == 0 {
        return None;
    }
    let due = match item.due.as_deref() {
        Some(value) => Some(shift_date_value(value, days)?),
        None => None,
    };
    if let Some(start) = item.start.as_deref() {
        let shifted_start = shift_date_value(start, days)?;
        return Some((Some(shifted_start), due));
    }
    let due = due?;
    Some((None, Some(due)))
}

/// Queue the same `Edit::Patch` a calendar-chip drop uses, so the edit goes
/// through `apply` and the shell's undo snapshot path.
fn reschedule_task_dates(task: &PlannedTask, days: i64, edits: &mut Vec<Edit>) -> Option<String> {
    let (start, due) = shift_task_dates(&task.item, days)?;
    let mut item = task.item.clone();
    item.start = start;
    if let Some(due) = due {
        item.due = Some(due);
    }
    let day = item.due.clone().or_else(|| item.start.clone())?;
    edits.push(Edit::Patch(
        task.capsule_id.clone(),
        task.block_id.clone(),
        item,
    ));
    Some(day)
}

fn gantt(
    ui: &mut Ui,
    visible: &[PlannedTask],
    today: &str,
    locale: Locale,
    state: &mut PlanningState,
    edits: &mut Vec<Edit>,
    action: &mut ViewAction,
) {
    let range = planning::gantt_range(visible, today);
    let days = planning::days_between(&range.start, &range.end).max(1) + 1;

    // Zoom toolbar: +/- buttons and reset to 100% (fit-to-width).
    let mut zoom = clamp_gantt_zoom(state.gantt_zoom);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(super::VIEW_PAD);
        if icon_button(
            ui,
            Icon::Minus,
            t(locale, Key::CommandZoomOut),
            zoom > GANTT_ZOOM_MIN,
            false,
        )
        .clicked()
        {
            zoom = clamp_gantt_zoom(zoom - GANTT_ZOOM_STEP);
        }
        ui.label(
            RichText::new(format!("{}%", (zoom * 100.0).round() as i32))
                .family(theme::mono())
                .size(10.0)
                .color(theme::muted()),
        );
        if icon_button(
            ui,
            Icon::Plus,
            t(locale, Key::CommandZoomIn),
            zoom < GANTT_ZOOM_MAX,
            false,
        )
        .clicked()
        {
            zoom = clamp_gantt_zoom(zoom + GANTT_ZOOM_STEP);
        }
        if text_button(ui, None, "100%", false).clicked() {
            zoom = 1.0;
        }
    });
    state.gantt_zoom = zoom;

    let cell_w = gantt_cell_width(ui.available_width(), days as usize, state.gantt_zoom);
    let graph_w = cell_w * days as f32;

    ui.add_space(4.0);
    let mut header_rect = Rect::NOTHING;
    let scroll_output = ScrollArea::horizontal()
        .id_salt("gantt-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(super::VIEW_PAD);
                ui.vertical(|ui| {
                    ui.set_width(GANTT_LABEL_W + graph_w);
                    // Header: day numbers.
                    let header = ui.horizontal(|ui| {
                        ui.add_space(GANTT_LABEL_W);
                        for i in 0..days {
                            let day = add_days(&range.start, i);
                            let is_today = day == today;
                            ui.allocate_ui_with_layout(
                                vec2(cell_w, 20.0),
                                Layout::top_down(Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(&day[8..10])
                                            .family(theme::mono())
                                            .size(8.5)
                                            .color(if is_today {
                                                theme::accent_ink()
                                            } else {
                                                theme::faint()
                                            }),
                                    );
                                },
                            );
                        }
                    });
                    header_rect = header.response.rect;
                    ui.painter().hline(
                        ui.cursor().min.x..=(ui.cursor().min.x + GANTT_LABEL_W + graph_w),
                        ui.cursor().min.y,
                        theme::hairline(),
                    );
                    ui.add_space(6.0);

                    for task in visible {
                        let (rect, _) = ui
                            .allocate_exact_size(vec2(GANTT_LABEL_W + graph_w, 32.0), Sense::hover());
                        let hovered = ui.rect_contains_pointer(rect);
                        if hovered {
                            ui.painter().rect_filled(rect, theme::RADIUS, theme::wash());
                        }
                        // Today column wash.
                        let today_offset = planning::days_between(&range.start, today);
                        if today_offset >= 0 && today_offset < days {
                            let x = rect.left() + GANTT_LABEL_W + today_offset as f32 * cell_w;
                            ui.painter().rect_filled(
                                Rect::from_min_max(pos2(x, rect.top()), pos2(x + cell_w, rect.bottom())),
                                0.0,
                                theme::fade(theme::accent(), 0.08),
                            );
                        }
                        let mut label = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(Rect::from_min_size(
                                    rect.min,
                                    vec2(GANTT_LABEL_W, rect.height()),
                                ))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let mut done = task.item.is_done();
                        if checkbox(&mut label, &mut done).clicked() {
                            // Toggling from the Gantt uses the same patch path as agenda.
                            let mut item = task.item.clone();
                            item.done = !task.item.is_done();
                            item.status = Some(if item.done { "done" } else { "todo" }.into());
                            edits.push(Edit::Patch(
                                task.capsule_id.clone(),
                                task.block_id.clone(),
                                item,
                            ));
                        }
                        let text = truncate_chars(&task.item.text, 24);
                        let response = label.add(
                            egui::Label::new(RichText::new(text).size(11.5).color(
                                if task.item.is_done() {
                                    theme::faint()
                                } else {
                                    theme::ink()
                                },
                            ))
                            .truncate()
                            .sense(Sense::click()),
                        );
                        if response.clicked() {
                            action.select = capsule_index(action, &task.capsule_id);
                        }
                        if let Some((left, span)) = task_bar(
                            task,
                            &GanttRange {
                                start: range.start.clone(),
                                end: range.end.clone(),
                            },
                        ) {
                            let x = rect.left() + GANTT_LABEL_W + left as f32 * cell_w + 1.0;
                            let w = (span as f32 * cell_w - 2.0).max(4.0);
                            let bar =
                                Rect::from_min_size(pos2(x, rect.center().y - 6.0), vec2(w, 12.0));
                            let key = task.key();
                            // A click opens the plan; a drag past egui's click
                            // threshold moves the bar by whole day columns.
                            let hit = ui.interact(
                                bar,
                                egui::Id::unique(("gantt-bar", key.clone())),
                                Sense::click_and_drag(),
                            );
                            if hit.drag_started() {
                                let fallback = hit
                                    .interact_pointer_pos()
                                    .or_else(|| ui.input(|i| i.pointer.latest_pos()))
                                    .map(|p| p.x)
                                    .unwrap_or(bar.center().x);
                                let total = hit.total_drag_delta().map(|d| d.x).unwrap_or(0.0);
                                let press_x = ui
                                    .input(|i| i.pointer.press_origin().map(|p| p.x))
                                    .unwrap_or(fallback - total);
                                state.gantt_drag = Some(GanttDrag {
                                    key: key.clone(),
                                    press_x,
                                    cell_w,
                                    delta_days: 0,
                                });
                            }
                            if let Some(drag) =
                                state.gantt_drag.as_mut().filter(|drag| drag.key == key)
                            {
                                if hit.dragged() || hit.drag_stopped() {
                                    if let Some(pointer_x) =
                                        ui.input(|i| i.pointer.latest_pos().map(|p| p.x))
                                    {
                                        drag.delta_days = ((pointer_x - drag.press_x)
                                            / drag.cell_w.max(GANTT_MIN_CELL))
                                        .round() as i64;
                                    }
                                }
                            }
                            if hit.drag_stopped()
                                && state
                                    .gantt_drag
                                    .as_ref()
                                    .is_some_and(|drag| drag.key == key)
                            {
                                if let Some(drag) = state.gantt_drag.take() {
                                    if drag.delta_days != 0 {
                                        if let Some(day) =
                                            reschedule_task_dates(task, drag.delta_days, edits)
                                        {
                                            action.toast = Some(format!(
                                                "{} {}",
                                                t(locale, Key::Rescheduled),
                                                human_date(&day, locale)
                                            ));
                                        }
                                    }
                                }
                            }
                            if hit.clicked() {
                                action.select_id = Some(task.capsule_id.clone());
                            }
                            let active =
                                state.gantt_drag.as_ref().is_some_and(|drag| drag.key == key);
                            let delta_days = state
                                .gantt_drag
                                .as_ref()
                                .filter(|drag| drag.key == key)
                                .map(|drag| drag.delta_days)
                                .unwrap_or(0);
                            if active {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            } else if hit.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                            }
                            let color = if task.item.is_done() {
                                theme::fade(theme::muted(), 0.5)
                            } else {
                                match task.item.priority() {
                                    "high" => theme::bad(),
                                    "low" => theme::accent_ink(),
                                    _ => theme::accent(),
                                }
                            };
                            let preview =
                                bar.translate(vec2(delta_days as f32 * cell_w, 0.0));
                            if active {
                                // Ghost of the original slot plus the live preview.
                                ui.painter().rect_filled(
                                    bar,
                                    theme::RADIUS,
                                    theme::fade(color, 0.10),
                                );
                                ui.painter().rect_stroke(
                                    bar,
                                    theme::RADIUS,
                                    Stroke::new(1.0, theme::fade(color, 0.35)),
                                    egui::StrokeKind::Inside,
                                );
                                ui.painter().rect_filled(
                                    preview,
                                    theme::RADIUS,
                                    theme::fade(color, 0.60),
                                );
                                ui.painter().rect_stroke(
                                    preview,
                                    theme::RADIUS,
                                    Stroke::new(1.5, color),
                                    egui::StrokeKind::Inside,
                                );
                            } else {
                                ui.painter().rect_filled(
                                    bar,
                                    theme::RADIUS,
                                    theme::fade(color, 0.35),
                                );
                                ui.painter().rect_stroke(
                                    bar,
                                    theme::RADIUS,
                                    Stroke::new(1.0, theme::fade(color, 0.7)),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if active {
                                if let Some((_, Some(day))) =
                                    shift_task_dates(&task.item, delta_days)
                                {
                                    ui.painter().text(
                                        pos2(preview.right() + 6.0, preview.center().y),
                                        Align2::LEFT_CENTER,
                                        format!(
                                            "{:+} · {}",
                                            delta_days,
                                            human_date(&day, locale)
                                        ),
                                        FontId::new(9.0, theme::mono()),
                                        theme::ink(),
                                    );
                                }
                            } else if hovered {
                                ui.painter().text(
                                    pos2(bar.right() + 6.0, bar.center().y),
                                    Align2::LEFT_CENTER,
                                    format!(
                                        "{} {}{}",
                                        task.item.text,
                                        span,
                                        t(locale, Key::SpanDays)
                                    ),
                                    FontId::new(9.0, theme::mono()),
                                    theme::muted(),
                                );
                            }
                        }
                        ui.painter().hline(
                            rect.x_range(),
                            rect.bottom(),
                            Stroke::new(1.0, theme::fade(theme::line(), 0.5)),
                        );
                    }
                });
            });
        });

    // Ctrl+wheel over the chart (or plain wheel over the day header) zooms.
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let over_graph = pointer.is_some_and(|p| scroll_output.inner_rect.contains(p));
    let over_header = pointer.is_some_and(|p| header_rect.contains(p));
    let ctrl = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
    let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
    if scroll_y != 0.0 && (over_header || (over_graph && ctrl)) {
        let direction = if scroll_y > 0.0 { 1.0 } else { -1.0 };
        let next = clamp_gantt_zoom(state.gantt_zoom + direction * GANTT_ZOOM_STEP);
        if (next - state.gantt_zoom).abs() > 1e-6 {
            state.gantt_zoom = next;
            ui.ctx().request_repaint();
        }
    }

    // Safety net: a drag whose release was missed still commits its day delta.
    if state.gantt_drag.is_some() && !ui.input(|i| i.pointer.primary_down()) {
        if let Some(drag) = state.gantt_drag.take() {
            if drag.delta_days != 0 {
                if let Some(task) = visible.iter().find(|task| task.key() == drag.key) {
                    if let Some(day) = reschedule_task_dates(task, drag.delta_days, edits) {
                        action.toast = Some(format!(
                            "{} {}",
                            t(locale, Key::Rescheduled),
                            human_date(&day, locale)
                        ));
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Calendar
// ---------------------------------------------------------------------------

fn calendar(
    ui: &mut Ui,
    visible: &[PlannedTask],
    today: &str,
    state: &mut PlanningState,
    locale: Locale,
    edits: &mut Vec<Edit>,
    action: &mut ViewAction,
) {
    ui.add_space(12.0);
    centred(ui, 1220.0, |ui| {
        ui.horizontal(|ui| {
            if icon_button(ui, Icon::ChevronLeft, "←", true, false).clicked() {
                if state.month == 1 {
                    state.month = 12;
                    state.year -= 1;
                } else {
                    state.month -= 1;
                }
            }
            if icon_button(ui, Icon::ChevronRight, "→", true, false).clicked() {
                if state.month == 12 {
                    state.month = 1;
                    state.year += 1;
                } else {
                    state.month += 1;
                }
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(month_label(state.year, state.month, locale))
                    .family(theme::display())
                    .size(16.0)
                    .color(theme::ink()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_button(ui, None, t(locale, Key::Today), false).clicked() {
                    let today_date = chrono::Local::now().date_naive();
                    state.year = chrono::Datelike::year(&today_date);
                    state.month = chrono::Datelike::month(&today_date);
                    state.focus_day = Some(today_key());
                }
            });
        });
        ui.add_space(2.0);
        ui.label(
            RichText::new(t(locale, Key::CalendarHint))
                .size(10.5)
                .color(theme::faint()),
        );
        ui.add_space(8.0);

        // Two panes: the month grid on the left, the focused day with full
        // task rows and a quick add on the right.
        let width = ui.available_width();
        let grid_w = (width * 0.60).floor().clamp(300.0, 740.0);
        let day_w = (width - grid_w - super::VIEW_PAD).max(220.0);
        let released = ui.input(|i| i.pointer.any_released());
        let focus = state.focus_day.clone().unwrap_or_else(today_key);

        ui.horizontal_top(|ui| {
            // ------------------------------------------------ left: grid ---
            ui.allocate_ui_with_layout(vec2(grid_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(grid_w);
                let grid = month_grid(state.year, state.month);
                ui.horizontal(|ui| {
                    let cell = (grid_w - 6.0 * 6.0) / 7.0;
                    for label in weekday_labels(locale) {
                        ui.allocate_ui_with_layout(
                            vec2(cell, 18.0),
                            Layout::top_down(Align::Center),
                            |ui| {
                                let _ = hud(ui, label, theme::faint());
                            },
                        );
                    }
                });
                ui.add_space(4.0);

                for week in 0..6 {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let cell_w = (grid_w - 6.0 * 6.0) / 7.0;
                        for day_index in 0..7 {
                            let key = &grid[week * 7 + day_index];
                            let date = planning::parse_key(key);
                            let in_month = date.map(|d| d.month() == state.month).unwrap_or(false);
                            let tasks = tasks_on_day(visible, key, true);
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(cell_w, 84.0), Sense::click());
                            let cell_hit = ui.interact(
                                rect,
                                egui::Id::unique(("day-cell", key.clone())),
                                Sense::click(),
                            );
                            let is_today = key == today;
                            let focused = state.focus_day.as_deref() == Some(key.as_str());
                            let drag_active = state.drag_key.is_some();
                            let drop_target = drag_active && response.contains_pointer();
                            let fill = if focused || drop_target {
                                theme::fade(theme::accent(), 0.12)
                            } else if is_today {
                                theme::wash()
                            } else {
                                Color32::TRANSPARENT
                            };
                            ui.painter().rect(
                                rect,
                                theme::RADIUS,
                                fill,
                                if is_today || drop_target {
                                    Stroke::new(1.0, theme::fade(theme::accent(), 0.5))
                                } else {
                                    Stroke::new(1.0, theme::fade(theme::line(), 0.6))
                                },
                                egui::StrokeKind::Inside,
                            );
                            if response.hovered() && !drop_target {
                                ui.painter().rect_filled(rect, theme::RADIUS, theme::wash());
                            }
                            let day_number = date.map(|d| d.day()).unwrap_or(0);
                            ui.painter().text(
                                rect.min + vec2(7.0, 6.0),
                                Align2::LEFT_TOP,
                                day_number.to_string(),
                                FontId::new(10.0, theme::mono_bold()),
                                if in_month {
                                    theme::muted()
                                } else {
                                    theme::fade(theme::faint(), 0.5)
                                },
                            );

                            // Task chips: a click opens the plan's page, a drag
                            // moves the plan to the day it is dropped on.
                            let mut y = rect.top() + 22.0;
                            for (index, task) in tasks.iter().take(3).enumerate() {
                                if y + 13.0 > rect.bottom() - 4.0 {
                                    break;
                                }
                                let chip_rect = Rect::from_min_size(
                                    pos2(rect.left() + 6.0, y),
                                    vec2(cell_w - 10.0, 13.0),
                                );
                                let dragging =
                                    state.drag_key.as_deref() == Some(task.key().as_str());
                                let chip = ui
                                    .interact(
                                        chip_rect,
                                        egui::Id::unique(("day-chip", key.clone(), index)),
                                        Sense::click_and_drag(),
                                    )
                                    .on_hover_cursor(if dragging {
                                        egui::CursorIcon::Grabbing
                                    } else {
                                        egui::CursorIcon::PointingHand
                                    });
                                let color = match task.item.priority() {
                                    "high" => theme::bad(),
                                    _ => theme::accent_ink(),
                                };
                                let ink = if dragging {
                                    Color32::WHITE
                                } else if task.item.is_done() {
                                    theme::faint()
                                } else {
                                    theme::muted()
                                };
                                if dragging || chip.hovered() {
                                    ui.painter().rect_filled(
                                        chip_rect,
                                        4.0,
                                        if dragging {
                                            theme::accent()
                                        } else {
                                            theme::wash()
                                        },
                                    );
                                }
                                ui.painter().circle_filled(
                                    pos2(chip_rect.left() + 6.0, chip_rect.center().y),
                                    2.0,
                                    if dragging { Color32::WHITE } else { color },
                                );
                                ui.painter().text(
                                    pos2(chip_rect.left() + 12.0, chip_rect.center().y),
                                    Align2::LEFT_CENTER,
                                    truncate_chars(&task.item.text, 14),
                                    FontId::new(9.0, egui::FontFamily::Proportional),
                                    ink,
                                );
                                if chip.drag_started() {
                                    state.drag_key = Some(task.key());
                                }
                                if chip.clicked() {
                                    action.select_id = Some(task.capsule_id.clone());
                                }
                                y += 14.0;
                            }
                            if tasks.len() > 3 && y + 12.0 <= rect.bottom() - 2.0 {
                                let more_rect = Rect::from_min_size(
                                    pos2(rect.left() + 6.0, y),
                                    vec2(cell_w - 10.0, 12.0),
                                );
                                let more = ui
                                    .interact(
                                        more_rect,
                                        egui::Id::unique(("day-more", key.clone())),
                                        Sense::click(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(t(locale, Key::ShowAllDay));
                                ui.painter().text(
                                    pos2(more_rect.left() + 2.0, more_rect.center().y),
                                    Align2::LEFT_CENTER,
                                    format!("+{}", tasks.len() - 3),
                                    FontId::new(8.5, theme::mono()),
                                    theme::faint(),
                                );
                                if more.clicked() {
                                    state.focus_day = Some(key.clone());
                                }
                            }

                            // Landing a drag reschedules the plan to this day.
                            if released && drop_target {
                                let drag_key = state.drag_key.clone().unwrap_or_default();
                                if let Some(task) = visible.iter().find(|t| t.key() == drag_key) {
                                    if task.item.due.as_deref() != Some(key.as_str()) {
                                        let mut item = task.item.clone();
                                        item.due = Some(key.clone());
                                        edits.push(Edit::Patch(
                                            task.capsule_id.clone(),
                                            task.block_id.clone(),
                                            item,
                                        ));
                                        action.toast = Some(format!(
                                            "{} {}",
                                            t(locale, Key::Rescheduled),
                                            human_date(key, locale)
                                        ));
                                    }
                                }
                            } else if cell_hit.clicked() {
                                state.focus_day = Some(key.clone());
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
            });

            ui.add_space(super::VIEW_PAD);

            // ----------------------------------------------- right: day ---
            ui.allocate_ui_with_layout(vec2(day_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(day_w);
                section(
                    ui,
                    &format!("{} {}", t(locale, Key::TasksOn), human_date(&focus, locale)),
                );
                if planning::days_between(&today, &focus) < 0 {
                    // A task due in the past is overdue by definition; saying
                    // so stops the «why is my new task overdue» surprise.
                    ui.label(
                        RichText::new(t(locale, Key::PastDayHint))
                            .size(10.0)
                            .color(theme::bad()),
                    );
                    ui.add_space(2.0);
                }
                let day_tasks = tasks_on_day(visible, &focus, true);
                if day_tasks.is_empty() {
                    ui.label(RichText::new("—").size(12.0).color(theme::faint()));
                }
                let all = visible.to_vec();
                for task in &day_tasks {
                    task_row(ui, task, &all, today, locale, state, edits, action);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let mut day_edit = None;
                    Frame::new()
                        .fill(theme::controls())
                        .corner_radius(theme::RADIUS)
                        .stroke(theme::hairline())
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            let w = (ui.available_width() - 84.0).max(90.0);
                            day_edit = Some(
                                ui.add_sized(
                                    vec2(w, 22.0),
                                    TextEdit::singleline(&mut state.day_text)
                                        .frame(Frame::NONE)
                                        .margin(Margin::same(0))
                                        .font(FontId::new(12.5, egui::FontFamily::Proportional))
                                        .hint_text(t(locale, Key::QuickAdd)),
                                ),
                            );
                        });
                    let submit = day_edit.is_some_and(|response| {
                        response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    });
                    if ui
                        .add(egui::Button::new(
                            RichText::new(t(locale, Key::AddTask)).size(11.5),
                        ))
                        .clicked()
                        || submit
                    {
                        if !state.day_text.trim().is_empty() {
                            edits.push(Edit::Add {
                                text: state.day_text.trim().to_string(),
                                due: Some(focus.clone()),
                                priority: "normal".into(),
                            });
                            state.day_text.clear();
                        }
                    }
                });
            });
        });

        if released {
            state.drag_key = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::Capsule;
    use std::cell::RefCell;
    use std::rc::Rc;

    const KEY: &str = "blk-1:item-1";

    fn capsule_with_task(due: &str) -> Vault {
        Vault {
            dir: std::path::PathBuf::new(),
            capsules: vec![Capsule {
                message_id: "msg-1".into(),
                subject: "План спринта".into(),
                from: String::new(),
                to: String::new(),
                date: String::new(),
                timestamp: 0,
                in_reply_to: None,
                parent_id: None,
                references: Vec::new(),
                tags: vec!["#inbox".into()],
                status: String::new(),
                file_name: "plan.eml".into(),
                blocks: vec![serde_json::json!({
                    "id": "blk-1",
                    "type": "todo_list",
                    "data": {"items": [{
                        "id": "item-1",
                        "text": "Написать план",
                        "done": false,
                        "due": due,
                        "priority": "normal"
                    }]}
                })],
                page_canvas: None,
                attachments: Vec::new(),
                native: true,
                parse_note: None,
                plain_body: None,
                html_body: None,
                raw_eml: None,
            }],
            load_errors: Vec::new(),
        }
    }

    fn press(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }
    }

    fn release(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }
    }

    fn item_due(vault: &Vault) -> String {
        vault.capsules[0].blocks[0]["data"]["items"][0]["due"]
            .as_str()
            .expect("due")
            .to_string()
    }

    /// Clicking the empty part of a plan row opens the plan's source page.
    #[test]
    fn plan_row_click_opens_the_page() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let state = Rc::new(RefCell::new(PlanningState::default()));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let row = ctx
            .read_response(egui::Id::unique(("plan-row", KEY)))
            .expect("plan row response");
        // The top edge of the row: child widgets (whose interact radius
        // reaches ~5px beyond their rects) do not cover it.
        let p = pos2(row.rect.center().x, row.rect.top() + 2.5);
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        let action = action.borrow_mut().take().expect("action");
        assert_eq!(
            action.select_id.as_deref(),
            Some("msg-1"),
            "row background click must open the plan's page"
        );
        assert!(
            vault.borrow().capsules[0].blocks[0]["data"]["items"][0]["done"]
                .as_bool()
                .unwrap()
                == false
        );
    }

    /// Clicking a task chip inside a calendar day cell opens the page.
    #[test]
    fn calendar_chip_click_opens_the_page() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let mut state = PlanningState::default();
        state.mode = Mode::Calendar;
        let state = Rc::new(RefCell::new(state));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let chip = ctx
            .read_response(egui::Id::unique(("day-chip", today_key(), 0usize)))
            .expect("day chip response");
        let p = chip.rect.center();
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        let action = action.borrow_mut().take().expect("action");
        assert_eq!(
            action.select_id.as_deref(),
            Some("msg-1"),
            "chip click must open the plan's page"
        );
    }

    /// Minimal egui-semantics check: hover-rect + full-row click overlay,
    /// then a checkbox registered later in a child UI — who gets the click?
    #[test]
    fn minimal_overlay_vs_checkbox_semantics() {
        let ctx = egui::Context::default();
        let done = Rc::new(RefCell::new(false));
        let row_clicked = Rc::new(RefCell::new(false));
        let rect_cell: Rc<RefCell<Option<egui::Rect>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let done = done.clone();
            let row_clicked = row_clicked.clone();
            let rect_cell = rect_cell.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut body = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(1400.0, 900.0),
                                ))
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(&mut body, |ui| {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(400.0, 34.0), egui::Sense::hover());
                                *rect_cell.borrow_mut() = Some(rect);
                                let row_hit = ui.interact(
                                    rect,
                                    egui::Id::unique(("scratch-row")),
                                    egui::Sense::click(),
                                );
                                if row_hit.clicked() {
                                    *row_clicked.borrow_mut() = true;
                                }
                                let mut child = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(rect.shrink2(vec2(8.0, 4.0)))
                                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                );
                                let mut value = done.borrow_mut();
                                crate::widgets::controls::checkbox(&mut child, &mut value);
                            });
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let rect = rect_cell.borrow().expect("row rect");
        let p = pos2(rect.left() + 16.0, rect.center().y);
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        run(vec![]);
        assert!(
            *done.borrow(),
            "checkbox must win the click over the later-registered row overlay"
        );
        assert!(!*row_clicked.borrow(), "row must not steal the click");
    }

    /// Clicking the checkbox toggles the task even though the full-row
    /// click overlay covers the line (egui must give the click to the
    /// later, smaller widget under the pointer).
    #[test]
    fn checkbox_click_toggles_the_task() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let state = Rc::new(RefCell::new(PlanningState::default()));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let row = ctx
            .read_response(egui::Id::unique(("plan-row", KEY)))
            .expect("plan row response");
        // The 16×16 checkbox is the first widget of the row child: its
        // center sits 16 px from the row's left edge, vertically centered.
        let p = pos2(row.rect.left() + 16.0, row.rect.center().y);
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        run(vec![]);
        let done = vault.borrow().capsules[0].blocks[0]["data"]["items"][0]["done"]
            .as_bool()
            .unwrap();
        assert!(done, "checkbox click must toggle the task");
    }

    /// Dropping a chip on another day cell reschedules the plan.
    #[test]
    fn calendar_drag_chip_reschedules() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let mut state = PlanningState::default();
        state.mode = Mode::Calendar;
        let state = Rc::new(RefCell::new(state));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let target = add_days(&today_key(), 3);
        let chip = ctx
            .read_response(egui::Id::unique(("day-chip", today_key(), 0usize)))
            .expect("day chip response")
            .rect;
        let cell = ctx
            .read_response(egui::Id::unique(("day-cell", target.as_str())))
            .expect("target cell response")
            .rect;
        let from = chip.center();
        let to = pos2(cell.center().x, cell.bottom() - 4.0);
        run(vec![egui::Event::PointerMoved(from)]);
        run(vec![press(from)]);
        run(vec![egui::Event::PointerMoved(to)]);
        run(vec![release(to)]);
        assert_eq!(
            item_due(&vault.borrow()),
            target,
            "dropping the chip on a day must reschedule the plan"
        );
        let action = action.borrow_mut().take().expect("action");
        assert!(action.changed, "the reschedule must mark the vault changed");
        assert!(
            action.toast.is_some(),
            "the reschedule must toast the new date"
        );
        assert_eq!(state.borrow().drag_key, None, "drag state must be cleared");
    }

    /// Clicking a day cell focuses it; the day panel then lists its tasks.
    #[test]
    fn calendar_cell_click_focuses_day() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let mut state = PlanningState::default();
        state.mode = Mode::Calendar;
        let state = Rc::new(RefCell::new(state));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let target = add_days(&today_key(), 3);
        let cell = ctx
            .read_response(egui::Id::unique(("day-cell", target.as_str())))
            .expect("target cell response")
            .rect;
        let p = pos2(cell.center().x, cell.bottom() - 4.0);
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        assert_eq!(
            state.borrow().focus_day.as_deref(),
            Some(target.as_str()),
            "cell click must focus the day"
        );
        assert_eq!(action.borrow().as_ref().expect("action").select_id, None);
    }

    /// A planning edit must report the capsule it changed so the shell saves
    /// that page — not whichever page happens to be open. Saving only the
    /// selected page used to drop planning edits on the next reload, which
    /// showed up as tasks losing their tick or vanishing entirely.
    #[test]
    fn toggle_reports_the_touched_capsule() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let state = Rc::new(RefCell::new(PlanningState::default()));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        // Absorb instead of overwrite: settle frames after
                        // the click must not erase the click's action.
                        let mut acc = action.borrow_mut();
                        match acc.as_mut() {
                            Some(existing) => existing.absorb(act),
                            None => *acc = Some(act),
                        }
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let row = ctx
            .read_response(egui::Id::unique(("plan-row", KEY)))
            .expect("plan row response");
        let p = pos2(row.rect.left() + 16.0, row.rect.center().y);
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        run(vec![]);
        let action = action.borrow_mut().take().expect("action");
        assert!(action.changed, "the toggle must mark the vault changed");
        assert_eq!(
            action.touched,
            vec![0usize],
            "the toggled capsule must be reported for persistence"
        );
        assert!(
            vault.borrow().capsules[0].blocks[0]["data"]["items"][0]["done"]
                .as_bool()
                .unwrap()
        );
    }

    /// Tasks go to a page that can be saved: a native inbox page first, then
    /// any native page — never onto an imported read-only .eml, where the
    /// task would sit in memory only and vanish on the next reload.
    #[test]
    fn add_task_prefers_a_native_inbox_page() {
        let mut vault = capsule_with_task(&today_key());
        let mut imported = vault.capsules[0].clone();
        imported.message_id = "msg-imported".into();
        imported.file_name = "imported.eml".into();
        imported.native = false;
        imported.tags = vec!["#inbox".into()];
        imported.blocks = vec![serde_json::json!({
            "id": "blk-p",
            "type": "paragraph",
            "data": {"text": "imported letter"}
        })];
        vault.capsules.insert(0, imported);
        let target = add_task(&mut vault, "Write the tests", None, "normal");
        assert_eq!(
            target,
            Some(1),
            "the task must skip the read-only import and land on the native page"
        );
        let added = vault.capsules[1]
            .blocks
            .iter()
            .find(|block| crate::mime::block_type(block) == "todo_list")
            .and_then(|block| block["data"]["items"].as_array())
            .map(|items| {
                items
                    .iter()
                    .any(|item| item["text"].as_str() == Some("Write the tests"))
            })
            .expect("todo block");
        assert!(added, "the new task must be in the native page's list");
    }

    /// When the vault has no savable page at all, the first task creates one
    /// instead of silently doing nothing.
    #[test]
    fn add_task_creates_a_page_when_none_is_native() {
        let dir = std::env::temp_dir().join(format!("capsule_planning_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp vault dir");
        let mut vault = capsule_with_task(&today_key());
        vault.dir = dir.clone();
        vault.capsules[0].native = false;
        let target = add_task(&mut vault, "First task", None, "normal");
        let index = target.expect("a page must be created");
        let page = &vault.capsules[index];
        assert!(page.native, "the created page must be savable");
        assert!(page.tags.iter().any(|tag| tag == "#inbox"));
        let text = page
            .blocks
            .iter()
            .find(|block| crate::mime::block_type(block) == "todo_list")
            .and_then(|block| block["data"]["items"][0]["text"].as_str())
            .expect("todo item");
        assert_eq!(text, "First task");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The added task survives a full disk round-trip: save the touched page,
    /// re-parse the .eml, find the task again. This is the reload half of the
    /// «tasks disappear» report.
    #[test]
    fn added_task_survives_save_and_reload() {
        let dir = std::env::temp_dir().join(format!("capsule_roundtrip_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp vault dir");
        let mut vault = capsule_with_task(&today_key());
        vault.dir = dir.clone();
        let index = add_task(
            &mut vault,
            "Позвонить домой",
            Some(add_days(&today_key(), 1)),
            "high",
        )
        .expect("task lands on the native page");
        assert_eq!(index, 0);
        vault.save(index).expect("save the touched page");
        let raw = std::fs::read_to_string(dir.join("plan.eml")).expect("saved .eml");
        let capsule = crate::mime::parse_eml(&raw, "plan.eml", 0);
        let tasks = planning::tasks_in_capsule(
            &capsule.message_id,
            &capsule.subject,
            &capsule.tags,
            &capsule.blocks,
        );
        assert!(
            tasks.iter().any(|task| task.item.text == "Позвонить домой"),
            "the task must be readable back from the saved page"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Typing a due date must not fight the keyboard: while the text is not
    /// yet a valid date it stays in the draft buffer, and the full date
    /// commits. Before the buffer, every keystroke that was not a complete
    /// date was thrown away and the field snapped back to the stored value.
    #[test]
    fn due_draft_keeps_typing_and_commits_the_date() {
        let ctx = egui::Context::default();
        // An empty due keeps the field blank, so the test does not depend on
        // headless key-repeat delivery for clearing the prefilled date.
        let vault = Rc::new(RefCell::new(capsule_with_task("")));
        let state = Rc::new(RefCell::new(PlanningState::default()));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        let mut acc = action.borrow_mut();
                        match acc.as_mut() {
                            Some(existing) => existing.absorb(act),
                            None => *acc = Some(act),
                        }
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let due = ctx
            .read_response(egui::Id::unique(("due-edit", KEY)))
            .expect("due field response")
            .rect;
        let p = due.center();
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        run(vec![egui::Event::Text("2026-".into())]);
        run(vec![]);
        assert!(
            state.borrow().due_drafts.contains_key(KEY),
            "the partial date must survive in the draft buffer"
        );
        {
            let vault = vault.borrow();
            let stored = vault.capsules[0].blocks[0]["data"]["items"][0]["due"]
                .as_str()
                .unwrap_or("")
                .to_string();
            assert!(
                !planning::is_date_key(&stored),
                "a partial date must not overwrite the stored due date (got {stored})"
            );
        }
        run(vec![egui::Event::Text("12-01".into())]);
        run(vec![]);
        assert_eq!(
            item_due(&vault.borrow()),
            "2026-12-01",
            "the completed date must commit"
        );
        assert!(
            !state.borrow().due_drafts.contains_key(KEY),
            "the draft must be dropped once the date commits"
        );
    }

    /// Kanban and Gantt still draw headless with the new interactions.
    #[test]
    fn kanban_and_gantt_draw_headless() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let mut state = PlanningState::default();
        state.mode = Mode::Kanban;
        let state = Rc::new(RefCell::new(state));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let _ = draw(ui, &mut vault, &mut state, Locale::En, None);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        state.borrow_mut().mode = Mode::Gantt;
        run(vec![]);
        assert_eq!(item_due(&vault.borrow()), today_key());
    }

    /// Unchanged vault: the memo hands back the same Arc buffers — no
    /// re-collect, no filter rebuild, no task/string clones. A filter change
    /// rebuilds only the filtered view; collect stays cached.
    #[test]
    fn memo_reuses_collect_filters_and_stats_when_vault_is_unchanged() {
        use std::sync::Arc;
        let vault = capsule_with_task(&today_key());
        let today = today_key();
        let mut state = PlanningState::default();
        let (all1, visible1, stats1) = state.memoized(&vault, &today);
        let (all2, visible2, stats2) = state.memoized(&vault, &today);
        assert!(Arc::ptr_eq(&all1, &all2), "collect must be memoised");
        assert!(
            Arc::ptr_eq(&visible1, &visible2),
            "filtered tasks must be memoised"
        );
        assert_eq!(all1.len(), 1);
        assert_eq!(visible1.len(), 1);
        assert_eq!(
            (stats1.total, stats1.open, stats1.done),
            (stats2.total, stats2.open, stats2.done)
        );
        // Same content, separate vault value: still the same fingerprint.
        let rebuilt = capsule_with_task(&today);
        assert_eq!(vault_fingerprint(&vault), vault_fingerprint(&rebuilt));
        // Filter change: only the visible list rebuilds.
        state.filters.status = "done".into();
        let (all3, visible3, stats3) = state.memoized(&vault, &today);
        assert!(
            Arc::ptr_eq(&all1, &all3),
            "filter change must not re-collect tasks"
        );
        assert!(!Arc::ptr_eq(&visible2, &visible3));
        assert!(visible3.is_empty(), "open task must be filtered out");
        assert_eq!(stats3.total, 1, "stats are over all tasks, not visible");
    }

    /// Every task edit variant (text/done/due/priority/add/title/subject/tag)
    /// changes the fingerprint.
    #[test]
    fn vault_fingerprint_tracks_every_task_edit() {
        let base_fp = vault_fingerprint(&capsule_with_task(&today_key()));
        let edits: Vec<(&str, fn(&mut Vault))> = vec![
            ("text", |v| {
                v.capsules[0].blocks[0]["data"]["items"][0]["text"] =
                    serde_json::json!("Новый текст")
            }),
            ("done", |v| {
                v.capsules[0].blocks[0]["data"]["items"][0]["done"] = serde_json::json!(true)
            }),
            ("due", |v| {
                v.capsules[0].blocks[0]["data"]["items"][0]["due"] = serde_json::json!("2030-01-01")
            }),
            ("priority", |v| {
                v.capsules[0].blocks[0]["data"]["items"][0]["priority"] =
                    serde_json::json!("high")
            }),
            ("add item", |v| {
                v.capsules[0].blocks[0]["data"]["items"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!({
                        "id": "item-2",
                        "text": "Вторая",
                        "done": false
                    }))
            }),
            ("block title", |v| {
                v.capsules[0].blocks[0]["data"]["title"] = serde_json::json!("План")
            }),
            ("subject", |v| v.capsules[0].subject = "Другой план".into()),
            ("tag", |v| v.capsules[0].tags.push("#work".into())),
        ];
        for (label, edit) in edits {
            let mut vault = capsule_with_task(&today_key());
            edit(&mut vault);
            assert_ne!(
                vault_fingerprint(&vault),
                base_fp,
                "edit `{label}` must change the fingerprint"
            );
        }
    }

    /// Editing a task invalidates collect/filters/stats: the new task state
    /// shows up and the stats are recomputed instead of reused.
    #[test]
    fn memo_rebuilds_results_and_stats_after_task_edit() {
        use std::sync::Arc;
        let today = today_key();
        let mut vault = capsule_with_task(&today);
        let mut state = PlanningState::default();
        let (all1, visible1, stats1) = state.memoized(&vault, &today);
        assert_eq!((stats1.total, stats1.open, stats1.done), (1, 1, 0));
        assert_eq!(visible1.len(), 1);

        vault.capsules[0].blocks[0]["data"]["items"][0]["done"] = serde_json::json!(true);
        let (all2, visible2, stats2) = state.memoized(&vault, &today);
        assert!(!Arc::ptr_eq(&all1, &all2), "edit must rebuild collect");
        assert_eq!(all2.len(), 1);
        assert!(all2[0].item.done, "edited task must be re-read");
        assert_eq!(visible2.len(), 1);
        assert_eq!((stats2.total, stats2.open, stats2.done), (1, 0, 1));
        assert_eq!(stats2.completion_rate, 100);
    }

    /// A task added after the first frame (quick add) is visible to the memo
    /// on the next frame; the fingerprint covers the whole todo block.
    #[test]
    fn memo_sees_a_task_added_after_the_first_frame() {
        use std::sync::Arc;
        let today = today_key();
        let mut vault = capsule_with_task(&add_days(&today, 1));
        let mut state = PlanningState::default();
        let (all1, visible1, stats1) = state.memoized(&vault, &today);
        assert_eq!(stats1.total, 1);
        assert_eq!(visible1.len(), 1);

        add_task(&mut vault, "Позвонить", Some(today.clone()), "high")
            .expect("task lands on the native page");
        let (all2, visible2, stats2) = state.memoized(&vault, &today);
        assert!(!Arc::ptr_eq(&all1, &all2));
        assert_eq!(stats2.total, 2);
        assert!(all2.iter().any(|task| task.item.text == "Позвонить"));
        assert!(visible2.iter().any(|task| task.item.text == "Позвонить"));
    }

    fn todo_item(start: Option<&str>, due: Option<&str>) -> TodoItem {
        TodoItem {
            id: "item-1".into(),
            text: "Задача".into(),
            done: false,
            status: None,
            start: start.map(str::to_string),
            end: None,
            blocked_by: Vec::new(),
            due: due.map(str::to_string),
            priority: None,
            remind_days_before: None,
            repeat: None,
            snooze_until: None,
            parent: None,
            source: None,
        }
    }

    #[test]
    fn shift_task_dates_without_start_moves_due() {
        let item = todo_item(None, Some("2026-12-22"));
        assert_eq!(
            shift_task_dates(&item, 3),
            Some((None, Some("2026-12-25".into())))
        );
        assert_eq!(
            shift_task_dates(&item, -2),
            Some((None, Some("2026-12-20".into())))
        );
        assert_eq!(shift_task_dates(&item, 0), None);
        assert_eq!(shift_task_dates(&todo_item(None, None), 2), None);
    }

    #[test]
    fn shift_task_dates_with_start_moves_interval() {
        let interval = todo_item(Some("2026-12-20"), Some("2026-12-24"));
        assert_eq!(
            shift_task_dates(&interval, 4),
            Some((Some("2026-12-24".into()), Some("2026-12-28".into())))
        );
        // Start-only bar moves its first day.
        let start_only = todo_item(Some("2026-12-20"), None);
        assert_eq!(
            shift_task_dates(&start_only, 2),
            Some((Some("2026-12-22".into()), None))
        );
        // Single-day bar (start == due) stays single-day.
        let single = todo_item(Some("2026-12-22"), Some("2026-12-22"));
        assert_eq!(
            shift_task_dates(&single, 5),
            Some((Some("2026-12-27".into()), Some("2026-12-27".into())))
        );
        // Inverted interval: both ends shift, so start/due never cross.
        let inverted = todo_item(Some("2026-12-26"), Some("2026-12-24"));
        assert_eq!(
            shift_task_dates(&inverted, -3),
            Some((Some("2026-12-23".into()), Some("2026-12-21".into())))
        );
    }

    #[test]
    fn gantt_zoom_clamps_and_keeps_minimum_column_width() {
        assert_eq!(clamp_gantt_zoom(0.1), GANTT_ZOOM_MIN);
        assert_eq!(clamp_gantt_zoom(10.0), GANTT_ZOOM_MAX);
        assert_eq!(clamp_gantt_zoom(f32::NAN), 1.0);
        let base = gantt_cell_width(1400.0, 30, 1.0);
        assert!(gantt_cell_width(1400.0, 30, 1.5) > base);
        assert_eq!(gantt_cell_width(1400.0, 30, 10.0), GANTT_MAX_CELL);
        // Narrow viewport with many days stays at the readable minimum.
        assert_eq!(gantt_cell_width(200.0, 90, 0.5), GANTT_MIN_CELL);
    }

    #[test]
    fn gantt_bar_click_opens_page_without_rescheduling() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let mut state = PlanningState::default();
        state.mode = Mode::Gantt;
        let state = Rc::new(RefCell::new(state));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let bar = ctx
            .read_response(egui::Id::unique(("gantt-bar", KEY)))
            .expect("gantt bar response")
            .rect;
        let p = bar.center();
        run(vec![egui::Event::PointerMoved(p)]);
        run(vec![press(p)]);
        run(vec![release(p)]);
        let action = action.borrow_mut().take().expect("action");
        assert_eq!(
            action.select_id.as_deref(),
            Some("msg-1"),
            "clicking a Gantt bar must open the plan's page"
        );
        assert_eq!(
            item_due(&vault.borrow()),
            today_key(),
            "a click without movement must not reschedule"
        );
        assert!(state.borrow().gantt_drag.is_none());
    }

    #[test]
    fn gantt_drag_bar_reschedules_by_whole_days() {
        let ctx = egui::Context::default();
        let vault = Rc::new(RefCell::new(capsule_with_task(&today_key())));
        let mut state = PlanningState::default();
        state.mode = Mode::Gantt;
        let state = Rc::new(RefCell::new(state));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let bar = ctx
            .read_response(egui::Id::unique(("gantt-bar", KEY)))
            .expect("gantt bar response")
            .rect;
        // Single-day bar: bar width = cell_w - 2.
        let cell_w = bar.width() + 2.0;
        let from = bar.center();
        let to = pos2(from.x + cell_w * 2.0, from.y);
        run(vec![egui::Event::PointerMoved(from)]);
        run(vec![press(from)]);
        run(vec![egui::Event::PointerMoved(to)]);
        run(vec![release(to)]);
        assert_eq!(
            item_due(&vault.borrow()),
            add_days(&today_key(), 2),
            "dragging a Gantt bar two columns right must move due by 2 days"
        );
        let action = action.borrow_mut().take().expect("action");
        assert!(action.changed, "the reschedule must mark the vault changed");
        assert!(
            action.toast.is_some(),
            "the reschedule must toast the new date"
        );
        assert!(state.borrow().gantt_drag.is_none(), "drag state cleared");
    }

    #[test]
    fn gantt_drag_task_with_start_moves_interval() {
        let ctx = egui::Context::default();
        let today = today_key();
        let mut vault = capsule_with_task(&add_days(&today, 1));
        let start = add_days(&today, -2);
        vault.capsules[0].blocks[0]["data"]["items"][0]["start"] = serde_json::json!(start);
        let vault = Rc::new(RefCell::new(vault));
        let mut state = PlanningState::default();
        state.mode = Mode::Gantt;
        let state = Rc::new(RefCell::new(state));
        let action: Rc<RefCell<Option<ViewAction>>> = Rc::new(RefCell::new(None));

        let run = {
            let ctx = ctx.clone();
            let vault = vault.clone();
            let state = state.clone();
            let action = action.clone();
            move |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_pass(raw, |ctx| {
                    ctx.root_ui(|ui| {
                        let mut vault = vault.borrow_mut();
                        let mut state = state.borrow_mut();
                        let act = draw(ui, &mut vault, &mut state, Locale::En, None);
                        *action.borrow_mut() = Some(act);
                    });
                });
                out.textures_delta.clear();
            }
        };

        run(vec![]);
        let bar = ctx
            .read_response(egui::Id::unique(("gantt-bar", KEY)))
            .expect("gantt bar response")
            .rect;
        // start..due spans 4 days: bar width = span * cell_w - 2.
        let cell_w = (bar.width() + 2.0) / 4.0;
        let from = bar.center();
        let to = pos2(from.x + cell_w * 3.0, from.y);
        run(vec![egui::Event::PointerMoved(from)]);
        run(vec![press(from)]);
        run(vec![egui::Event::PointerMoved(to)]);
        run(vec![release(to)]);
        let item = &vault.borrow().capsules[0].blocks[0]["data"]["items"][0];
        assert_eq!(
            item["start"].as_str(),
            Some(add_days(&start, 3).as_str()),
            "dragging an interval bar shifts start by the same delta"
        );
        assert_eq!(
            item["due"].as_str(),
            Some(add_days(&add_days(&today, 1), 3).as_str()),
            "dragging an interval bar shifts due by the same delta"
        );
    }
}
