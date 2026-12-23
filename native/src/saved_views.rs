//! Wave 4 (S11): saved planning views stored as `view` blocks in `.eml` pages.
//!
//! A saved view is a normal vault page whose only block has type `view`:
//!
//! ```json
//! { "id": "blk_native_view_…", "type": "view",
//!   "data": { "kind": "planning", "name": "This week", "mode": "kanban",
//!             "filters": { "text": "", "status": "open", "priority": "high",
//!                          "due": "week", "capsule_id": null, "tag": null } } }
//! ```
//!
//! The page is created and written through [`Vault::create_page`] and
//! [`Vault::save`], so a reload from disk sees exactly what the in-memory
//! vault holds. Deleting the page (in the UI, by trashing the `.eml`, or via
//! [`delete_saved_view`]) deletes the view. Malformed blocks and pages are
//! skipped, never fatal. The sidebar "Views" section is wired in wave 5.

use serde_json::{json, Value};

use crate::mime::{block_type, new_block_id, Capsule};
use crate::planning::TaskFilters;
use crate::ui_state::PlanningFilters;
use crate::vault::Vault;
use crate::views::planning_view::{Mode, PlanningState};

/// `type` of the block carrying a saved view.
pub const VIEW_BLOCK_TYPE: &str = "view";
/// `data.kind` marker; other kinds (future) are ignored by the planning reader
/// instead of being misread as a planning view.
pub const PLANNING_VIEW_KIND: &str = "planning";

/// One saved planning view: a page (identity + name) plus the board mode and
/// filters it restores. `filters` is the real [`TaskFilters`] used by
/// `PlanningState`; persistence goes through the serde twin
/// [`PlanningFilters`] (empty filter fields normalize to `"all"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedView {
    /// Message-ID of the page holding the `view` block.
    pub page_id: String,
    /// Display name: the page subject (renaming the page renames the view).
    pub name: String,
    pub mode: Mode,
    pub filters: TaskFilters,
}

impl SavedView {
    /// Index of this view's page in `vault.capsules` (`None` when the page is
    /// gone). Indices shift on reload, so it is computed, never stored.
    pub fn page_index(&self, vault: &Vault) -> Option<usize> {
        vault
            .capsules
            .iter()
            .position(|capsule| capsule.message_id == self.page_id)
    }
}

/// Every page in the vault carrying a usable planning `view` block, in vault
/// order. Malformed blocks and pages without one are skipped.
pub fn list_saved_views(vault: &Vault) -> Vec<SavedView> {
    vault.capsules.iter().filter_map(view_from_capsule).collect()
}

/// Read the saved view from one page, or `None` when the page has no `view`
/// block or the block is malformed.
pub fn view_from_capsule(capsule: &Capsule) -> Option<SavedView> {
    let block = capsule
        .blocks
        .iter()
        .find(|block| block_type(block) == VIEW_BLOCK_TYPE)?;
    let (mode, filters) = parse_view_block(block)?;
    let name = view_name(capsule, block);
    if name.is_empty() {
        return None;
    }
    Some(SavedView {
        page_id: capsule.message_id.clone(),
        name,
        mode,
        filters: filters.to_task_filters(),
    })
}

/// Create a new page holding exactly one `view` block for the state's current
/// mode and filters, write it through the vault's normal save path, and
/// return the saved view (including the new page id).
pub fn save_view(vault: &mut Vault, name: &str, state: &PlanningState) -> Result<SavedView, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("View name is empty".to_string());
    }
    let index = vault.create_page(None)?;
    let page_id = {
        let capsule = vault
            .capsules
            .get_mut(index)
            .ok_or_else(|| "New page is missing".to_string())?;
        capsule.subject = name.to_string();
        capsule.blocks = vec![view_block(name, state.mode, &state.filters)];
        capsule.message_id.clone()
    };
    vault.save(index)?;
    Ok(SavedView {
        page_id,
        name: name.to_string(),
        mode: state.mode,
        filters: state.filters.clone(),
    })
}

/// Delete the saved-view page `page_id` from the vault and from disk. Refuses
/// missing pages and pages without a usable planning `view` block, so an
/// ordinary page is never removed by mistake.
pub fn delete_saved_view(vault: &mut Vault, page_id: &str) -> Result<(), String> {
    let index = vault
        .capsules
        .iter()
        .position(|capsule| capsule.message_id == page_id)
        .ok_or_else(|| "No saved view with that page id".to_string())?;
    if view_from_capsule(&vault.capsules[index]).is_none() {
        return Err("Page is not a saved view".to_string());
    }
    vault.remove_page(index)
}

/// Apply a saved view to the live planning board: mode and filters. The next
/// drawn frame recomputes the filtered task list (the planning memo keys on
/// the filters), and wave-3 persistence stores them as the last-used filters.
pub fn apply_saved_view(state: &mut PlanningState, view: &SavedView) {
    state.mode = view.mode;
    state.filters = view.filters.clone();
}

/// The `view` block written for a planning state. `filters` is serialized via
/// `PlanningFilters` so the JSON shape matches `ui_state.json`.
fn view_block(name: &str, mode: Mode, filters: &TaskFilters) -> Value {
    json!({
        "id": new_block_id(VIEW_BLOCK_TYPE),
        "type": VIEW_BLOCK_TYPE,
        "data": {
            "kind": PLANNING_VIEW_KIND,
            "name": name,
            "mode": mode.key(),
            "filters": PlanningFilters::from_task_filters(filters),
        }
    })
}

/// Decode `(mode, filters)` from a `view` block. `None` when the block is not
/// a planning view or is malformed: `data` is not an object, the kind is a
/// different one, `mode` is missing/unknown, or `filters` has wrong types.
fn parse_view_block(block: &Value) -> Option<(Mode, PlanningFilters)> {
    let data = block.get("data")?.as_object()?;
    if let Some(kind) = data.get("kind").and_then(Value::as_str) {
        if kind != PLANNING_VIEW_KIND {
            return None;
        }
    }
    let mode = Mode::from_key(data.get("mode")?.as_str()?)?;
    let filters = match data.get("filters") {
        None | Some(Value::Null) => PlanningFilters::default(),
        Some(value) => serde_json::from_value::<PlanningFilters>(value.clone()).ok()?,
    };
    Some((mode, filters))
}

/// Page subject wins (renaming the page renames the view); the name copy in
/// the block is the fallback for pages whose subject was cleared.
fn view_name(capsule: &Capsule, block: &Value) -> String {
    let subject = capsule.subject.trim();
    if !subject.is_empty() {
        return subject.to_string();
    }
    block
        .get("data")
        .and_then(|data| data.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_vault(tag: &str) -> (PathBuf, Vault) {
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-saved-views-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vault = Vault::load(dir.clone());
        (dir, vault)
    }

    fn sample_filters() -> TaskFilters {
        TaskFilters {
            text: "план".into(),
            status: "open".into(),
            priority: "high".into(),
            due: "week".into(),
            capsule_id: Some("<plan@vault.local>".into()),
            tag: Some("#work".into()),
        }
    }

    #[test]
    fn saved_view_round_trips_through_disk() {
        let (dir, mut vault) = temp_vault("roundtrip");
        let mut state = PlanningState::default();
        state.mode = Mode::Gantt;
        state.filters = sample_filters();

        let saved = save_view(&mut vault, "  This week  ", &state).expect("save");
        assert_eq!(saved.name, "This week");
        assert_eq!(saved.mode, Mode::Gantt);
        assert_eq!(saved.filters, sample_filters());

        // On disk: a normal .eml page with one `view` block carrying the mode.
        let file_name = vault
            .capsules
            .iter()
            .find(|c| c.message_id == saved.page_id)
            .expect("page in vault")
            .file_name
            .clone();
        let raw = std::fs::read_to_string(dir.join(&file_name)).expect("page written");
        assert!(raw.contains("\"type\": \"view\""), "view block type in .eml");
        assert!(raw.contains("\"mode\": \"gantt\""), "mode stored in block");
        assert!(raw.contains("Subject: This week"), "name is the page subject");

        // Reload from disk: a fresh Vault sees the same view.
        let reloaded = Vault::load(dir.clone());
        let views = list_saved_views(&reloaded);
        assert_eq!(views.len(), 1);
        let view = &views[0];
        assert_eq!(view.page_id, saved.page_id);
        assert_eq!(view.name, "This week");
        assert_eq!(view.mode, Mode::Gantt);
        assert_eq!(view.filters, sample_filters());
        assert_eq!(view.page_index(&reloaded), Some(0));

        let page = &reloaded.capsules[0];
        assert_eq!(page.blocks.len(), 1, "view page holds exactly one block");
        assert_eq!(block_type(&page.blocks[0]), "view");
        assert_eq!(page.blocks[0]["data"]["kind"], "planning");

        // Applying the reloaded view restores mode and filters on a clean state.
        let mut target = PlanningState::default();
        target.mode = Mode::Agenda;
        target.filters = TaskFilters::default();
        apply_saved_view(&mut target, view);
        assert_eq!(target.mode, Mode::Gantt);
        assert_eq!(target.filters, sample_filters());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_the_page_removes_the_view() {
        let (dir, mut vault) = temp_vault("delete");
        let mut state = PlanningState::default();
        state.mode = Mode::Kanban;
        state.filters.status = "doing".into();
        let saved = save_view(&mut vault, "Doing", &state).unwrap();
        let other = save_view(&mut vault, "Other", &state).unwrap();
        assert_eq!(list_saved_views(&vault).len(), 2);

        let file_name = vault
            .capsules
            .iter()
            .find(|c| c.message_id == saved.page_id)
            .unwrap()
            .file_name
            .clone();
        delete_saved_view(&mut vault, &saved.page_id).unwrap();
        assert!(!vault.capsules.iter().any(|c| c.message_id == saved.page_id));
        assert!(!dir.join(&file_name).exists(), "page file is gone");
        let remaining = list_saved_views(&vault);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].page_id, other.page_id);

        // Trashing the page outside the API (sidebar delete) removes the view too.
        let other_file = vault
            .capsules
            .iter()
            .find(|c| c.message_id == other.page_id)
            .unwrap()
            .file_name
            .clone();
        std::fs::remove_file(dir.join(&other_file)).unwrap();
        vault.reload();
        assert!(list_saved_views(&vault).is_empty());

        // And nothing comes back from disk either.
        let reloaded = Vault::load(dir.clone());
        assert!(list_saved_views(&reloaded).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_view_blocks_and_pages_are_ignored() {
        let (dir, mut vault) = temp_vault("malformed");

        // The one well-formed view: the only entry that may be listed.
        let mut state = PlanningState::default();
        state.mode = Mode::Calendar;
        state.filters = sample_filters();
        let good = save_view(&mut vault, "Good", &state).unwrap();

        let junk: Vec<(&str, Value)> = vec![
            (
                "data-not-object",
                json!({ "id": "b1", "type": "view", "data": "oops" }),
            ),
            ("data-missing", json!({ "id": "b2", "type": "view" })),
            (
                "unknown-mode",
                json!({ "id": "b3", "type": "view", "data": { "mode": "timeline" } }),
            ),
            (
                "mode-not-string",
                json!({ "id": "b4", "type": "view", "data": { "mode": 7 } }),
            ),
            (
                "filters-not-object",
                json!({ "id": "b5", "type": "view",
                        "data": { "mode": "kanban", "filters": 42 } }),
            ),
            (
                "filters-bad-field",
                json!({ "id": "b6", "type": "view",
                        "data": { "mode": "kanban", "filters": { "status": 5 } } }),
            ),
            (
                "other-kind",
                json!({ "id": "b7", "type": "view",
                        "data": { "kind": "gallery", "mode": "kanban" } }),
            ),
        ];
        for (tag, block) in junk {
            let index = vault.create_page(None).unwrap();
            vault.capsules[index].subject = format!("Broken {tag}");
            vault.capsules[index].blocks = vec![block];
            vault.save(index).unwrap();
        }

        // A plain non-capsule .eml (no canvas payload) in the same folder.
        std::fs::write(
            dir.join("garbage.eml"),
            "Subject: not a capsule\r\n\r\nhello\r\n",
        )
        .unwrap();

        let reloaded = Vault::load(dir.clone());
        let views = list_saved_views(&reloaded);
        assert_eq!(views.len(), 1, "only the valid view survives: {views:?}");
        assert_eq!(views[0].page_id, good.page_id);
        assert_eq!(views[0].mode, Mode::Calendar);
        assert_eq!(views[0].filters, sample_filters());

        // A malformed view block also makes its page non-deletable as a view.
        let broken_id = reloaded
            .capsules
            .iter()
            .find(|c| c.subject == "Broken unknown-mode")
            .unwrap()
            .message_id
            .clone();
        let mut vault = reloaded;
        assert!(delete_saved_view(&mut vault, &broken_id).is_err());
        assert!(vault.capsules.iter().any(|c| c.message_id == broken_id));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_requires_a_name_and_delete_refuses_foreign_pages() {
        let (dir, mut vault) = temp_vault("validate");
        let state = PlanningState::default();
        assert!(save_view(&mut vault, "   ", &state).is_err());
        assert!(vault.capsules.is_empty(), "no page for an empty name");
        assert!(list_saved_views(&vault).is_empty());

        let plain = vault.create_page(None).unwrap();
        let plain_id = vault.capsules[plain].message_id.clone();
        assert!(delete_saved_view(&mut vault, &plain_id).is_err());
        assert!(
            vault.capsules.iter().any(|c| c.message_id == plain_id),
            "an ordinary page must survive delete_saved_view"
        );
        assert!(delete_saved_view(&mut vault, "<missing@vault.local>").is_err());
        assert!(vault.remove_page(99).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_filters_normalize_to_all_and_multiple_views_survive() {
        let (dir, mut vault) = temp_vault("defaults");
        let mut everything = PlanningState::default();
        everything.filters = TaskFilters::default(); // empty strings on purpose
        save_view(&mut vault, "Everything", &everything).unwrap();

        let mut work = PlanningState::default();
        work.mode = Mode::Kanban;
        work.filters = sample_filters();
        save_view(&mut vault, "Work", &work).unwrap();

        let reloaded = Vault::load(dir.clone());
        let views = list_saved_views(&reloaded);
        assert_eq!(views.len(), 2);

        let all = views.iter().find(|v| v.name == "Everything").unwrap();
        assert_eq!(all.mode, Mode::Agenda);
        assert_eq!(all.filters.text, "");
        assert_eq!(all.filters.status, "all");
        assert_eq!(all.filters.priority, "all");
        assert_eq!(all.filters.due, "all");
        assert_eq!(all.filters.capsule_id, None);
        assert_eq!(all.filters.tag, None);

        let work_view = views.iter().find(|v| v.name == "Work").unwrap();
        assert_eq!(work_view.mode, Mode::Kanban);
        assert_eq!(work_view.filters, sample_filters());

        for mode in Mode::ALL {
            assert_eq!(Mode::from_key(mode.key()), Some(mode));
        }
        assert_eq!(Mode::from_key(" KANBAN "), Some(Mode::Kanban));
        assert_eq!(Mode::from_key("timeline"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
