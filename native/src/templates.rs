//! Wave 5 (B5): user templates as data, stored as ordinary `.eml` pages.
//!
//! # Storage convention
//!
//! A template **is** a page in the vault's `Templates` folder: an ordinary
//! native `.eml` file whose vault-relative `file_name` starts with the folder
//! component `Templates` (compared case-insensitively, because Windows and
//! macOS cannot tell `Templates` from `templates` on disk). Nested folders
//! under it (`Templates/weekly/x.eml`) count too — the folder is the marker,
//! there is no config file, database or side table. The page is the single
//! source of truth:
//!
//! * `name` is the page subject (trimmed). Renaming the page renames the
//!   template; the palette and `instantiate_template` see the new name.
//! * `description` is a preview derived from the page's blocks (first text
//!   lines joined with ` · `, truncated to [`DESCRIPTION_MAX_CHARS`]), never
//!   stored — so it can never go stale. See [`Template::description`].
//! * `blocks` are the page's blocks, verbatim. [`instantiate_template`] copies
//!   them as-is into a new page (block ids included, exactly like the app's
//!   own "Duplicate page", `main.rs::duplicate_selected`).
//! * `id` is the page `Message-ID`, the identity `capsule://` links and
//!   [`Vault::reparent_page`] already use. Capsule indices shift on reload, so
//!   they are never stored; use [`template_page_index`] to find the page.
//!
//! Pages are written through [`Vault::create_page_in_folder`] and
//! [`Vault::save`], so a reload from disk sees exactly what the in-memory
//! vault holds. Editing a template page (its blocks or its subject) and saving
//! changes what the next [`instantiate_template`] produces, because
//! instantiate re-reads the live page by id instead of trusting a stale
//! [`Template`] value. Deleting the page (in the UI, by trashing the `.eml`,
//! or via [`delete_template`]) removes it from [`list_templates`], and
//! instantiate refuses an id whose page is gone.
//!
//! Pages that are not native capsules (imported emails), carry a blank
//! subject, have no blocks, or hold a value in `blocks` that is not a block
//! object (`{ "type": "…", … }`) are skipped as malformed: never fatal, never
//! rewritten. A `Templates` folder that does not exist yet is simply an empty
//! template list.
//!
//! Duplicate names are refused: [`save_template`] returns an error when a
//! listed template already uses the name (case-insensitive, trimmed) instead
//! of silently creating `Name (2)`. [`seed_builtin_templates`] goes the other
//! way — it never touches an existing name and only creates the missing ones.
//!
//! No user-facing strings live here (palette labels and i18n are wave 6);
//! errors are plain technical strings. The built-in stock templates in
//! `main.rs` (`PageTemplate`, `new_page_from_template`) are untouched; wave 6
//! can seed them through [`seed_builtin_templates`] and list the result with
//! [`list_templates`].

use serde_json::Value;

use crate::mime::{block_data_text, block_type, Capsule};
use crate::vault::Vault;

/// Vault-relative folder (first path component, case-insensitive) that marks
/// a page as a template. `Vault::create_page_in_folder(parent, Some(TEMPLATES_FOLDER))`
/// is how [`save_template`] creates one.
pub const TEMPLATES_FOLDER: &str = "Templates";

/// Longest [`Template::description`] preview, in characters (including the
/// trailing `…` when truncated).
pub const DESCRIPTION_MAX_CHARS: usize = 80;

/// One page template: the identity of its `.eml` page plus what instantiate
/// copies out of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    /// `Message-ID` of the template page (stable across reloads).
    pub id: String,
    /// Display name: the page subject, trimmed. Never empty.
    pub name: String,
    /// Preview derived from `blocks` (never stored): `"Agenda · Decisions"`.
    /// Empty when the blocks carry no text.
    pub description: String,
    /// The page's blocks, verbatim. Instantiate clones these.
    pub blocks: Vec<Value>,
}

/// Every template in the vault, sorted by name (case-insensitive) then id so
/// the order is stable across reloads and independent of file names. Pages
/// outside the `Templates` folder and malformed pages are skipped.
pub fn list_templates(vault: &Vault) -> Vec<Template> {
    let mut templates: Vec<Template> = vault
        .capsules
        .iter()
        .filter_map(template_from_capsule)
        .collect();
    templates.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    templates
}

/// Read the template from one page, or `None` when the page is not a template:
/// not a native capsule, not inside the `Templates` folder, blank subject, no
/// blocks, or a value in `blocks` that is not a block object.
pub fn template_from_capsule(capsule: &Capsule) -> Option<Template> {
    if !capsule.native || !in_templates_folder(&capsule.file_name) {
        return None;
    }
    let name = capsule.subject.trim();
    if name.is_empty() || capsule.blocks.is_empty() {
        return None;
    }
    if !capsule.blocks.iter().all(is_block) {
        return None;
    }
    Some(Template {
        id: capsule.message_id.clone(),
        name: name.to_string(),
        description: template_description(&capsule.blocks, name),
        blocks: capsule.blocks.clone(),
    })
}

/// Create a new page in the `Templates` folder holding `blocks`, write it
/// through the vault's normal save path, and return the saved template.
///
/// `name` is trimmed; a blank name, a name with control characters (newlines),
/// an empty block list, a value that is not a block object, or a name already
/// used by a listed template (case-insensitive) are rejected with an error and
/// create no page and no file.
pub fn save_template(vault: &mut Vault, name: &str, blocks: &[Value]) -> Result<Template, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Template name is empty".to_string());
    }
    if name.chars().any(char::is_control) {
        return Err("Template name must be a single line".to_string());
    }
    if blocks.is_empty() {
        return Err("Template has no blocks".to_string());
    }
    if !blocks.iter().all(is_block) {
        return Err("Template blocks must be objects with a non-empty type".to_string());
    }
    let key = name.to_lowercase();
    if let Some(existing) = list_templates(vault)
        .into_iter()
        .find(|template| template.name.to_lowercase() == key)
    {
        return Err(format!(
            "A template named \"{}\" already exists",
            existing.name
        ));
    }

    let index = vault.create_page_in_folder(None, Some(TEMPLATES_FOLDER))?;
    {
        let capsule = vault
            .capsules
            .get_mut(index)
            .ok_or_else(|| "New template page is missing".to_string())?;
        capsule.subject = name.to_string();
        capsule.blocks = blocks.to_vec();
    }
    if let Err(err) = vault.save(index) {
        let _ = vault.remove_page(index);
        return Err(err);
    }
    template_from_capsule(&vault.capsules[index])
        .ok_or_else(|| "Template page could not be read back".to_string())
}

/// Delete the template page `id` from the vault and from disk. Refuses a
/// missing id and a page that is not a template, so an ordinary page is never
/// removed by mistake.
pub fn delete_template(vault: &mut Vault, id: &str) -> Result<(), String> {
    let index = vault
        .capsules
        .iter()
        .position(|capsule| capsule.message_id == id)
        .ok_or_else(|| "No template page with that id".to_string())?;
    if template_from_capsule(&vault.capsules[index]).is_none() {
        return Err("Page is not a template".to_string());
    }
    vault.remove_page(index)
}

/// Create a normal page in the vault root from `template` and return its index
/// in `vault.capsules`.
///
/// The blocks and the subject come from the **live template page** found by
/// `template.id`, not from the passed struct's copies: a palette entry cached
/// before the template page was edited still produces the edited content, and
/// an id whose page was deleted or emptied is an error instead of a surprise
/// page. `parent` (trimmed; blank counts as `None`) is applied through
/// [`Vault::reparent_page`] so the new page hangs under it in the page tree.
/// The new page is not itself a template: it lands in the vault root.
pub fn instantiate_template(
    vault: &mut Vault,
    template: &Template,
    parent: Option<String>,
) -> Result<usize, String> {
    let page = vault
        .capsules
        .iter()
        .find(|capsule| capsule.message_id == template.id)
        .ok_or_else(|| "No template page with that id".to_string())?;
    let live =
        template_from_capsule(page).ok_or_else(|| "Template page is malformed".to_string())?;
    let parent = parent
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());

    let index = vault.create_page(None)?;
    {
        let capsule = vault
            .capsules
            .get_mut(index)
            .ok_or_else(|| "New page is missing".to_string())?;
        capsule.subject = live.name;
        capsule.blocks = live.blocks;
    }
    if let Err(err) = vault.save(index) {
        let _ = vault.remove_page(index);
        return Err(err);
    }
    if parent.is_some() {
        if let Err(err) = vault.reparent_page(index, parent) {
            let _ = vault.remove_page(index);
            return Err(err);
        }
    }
    Ok(index)
}

/// Seed built-in templates from `(name, blocks)` definitions supplied by the
/// caller (so localized stock templates stay in `main.rs` / `i18n`, not here).
///
/// Idempotent per name: a definition whose name (trimmed, case-insensitive)
/// already has a listed template is skipped, leaving the existing page — and
/// any user edits to it — alone. Definitions with a blank name or no blocks
/// are skipped. Returns how many templates were created. A vault write error
/// stops the run and is returned; templates created before it stay (the next
/// call skips them).
pub fn seed_builtin_templates(
    vault: &mut Vault,
    defs: &[(String, Vec<Value>)],
) -> Result<usize, String> {
    let mut existing: Vec<String> = list_templates(vault)
        .into_iter()
        .map(|template| template.name.to_lowercase())
        .collect();
    let mut created = 0;
    for (name, blocks) in defs {
        let name = name.trim();
        if name.is_empty() || blocks.is_empty() {
            continue;
        }
        let key = name.to_lowercase();
        if existing.iter().any(|taken| *taken == key) {
            continue;
        }
        save_template(vault, name, blocks)?;
        existing.push(key);
        created += 1;
    }
    Ok(created)
}

/// Index of the template page `id` in `vault.capsules` (`None` when the page
/// is gone). For the wave-6 palette: selecting a template for editing opens
/// this page. Indices shift on reload, so compute it, never store it.
pub fn template_page_index(vault: &Vault, id: &str) -> Option<usize> {
    vault
        .capsules
        .iter()
        .position(|capsule| capsule.message_id == id)
}

/// True when a vault-relative `file_name` lives under the `Templates` folder
/// (first path component, either slash, case-insensitive).
fn in_templates_folder(file_name: &str) -> bool {
    file_name
        .split(['/', '\\'])
        .find(|part| !part.is_empty())
        .is_some_and(|first| first.eq_ignore_ascii_case(TEMPLATES_FOLDER))
}

/// A block value the app can render: a JSON object with a non-empty string
/// `type` (`block_type` alone would report "unknown" for a missing one).
fn is_block(block: &Value) -> bool {
    block.is_object()
        && block
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| !kind.trim().is_empty())
}

/// Preview of the template body: text of heading/paragraph blocks and the
/// titles of todo lists, whitespace-collapsed, the leading heading skipped when
/// it just repeats the name (the editor hides that duplicate title too),
/// joined with ` · ` and truncated to [`DESCRIPTION_MAX_CHARS`] characters.
fn template_description(blocks: &[Value], name: &str) -> String {
    let name_key = name.trim().to_lowercase();
    let mut parts: Vec<String> = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let kind = block_type(block);
        let raw = match kind {
            "heading" | "paragraph" => block_data_text(block),
            "todo_list" => block
                .get("data")
                .and_then(|data| data.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            _ => continue,
        };
        let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        if index == 0 && kind == "heading" && text.to_lowercase() == name_key {
            continue;
        }
        parts.push(text);
    }
    truncate_chars(&parts.join(" · "), DESCRIPTION_MAX_CHARS)
}

/// Cut `text` to at most `max` characters on a char boundary, marking the cut
/// with `…`.
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_vault(tag: &str) -> (PathBuf, Vault) {
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-templates-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vault = Vault::load(dir.clone());
        (dir, vault)
    }

    fn sample_blocks() -> Vec<Value> {
        vec![
            json!({"id": "tpl_h1", "type": "heading", "data": {"level": 1, "text": "Meeting notes"}}),
            json!({"id": "tpl_h2", "type": "heading", "data": {"level": 2, "text": "Agenda"}}),
            json!({"id": "tpl_p1", "type": "paragraph", "data": {"text": ""}}),
            json!({"id": "tpl_todo", "type": "todo_list", "data": {"title": "Decisions", "items": []}}),
        ]
    }

    fn file_of(vault: &Vault, id: &str) -> String {
        vault
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == id)
            .expect("page in vault")
            .file_name
            .clone()
    }

    #[test]
    fn save_reload_and_list_round_trip() {
        let (dir, mut vault) = temp_vault("roundtrip");
        let saved = save_template(&mut vault, "  Meeting notes  ", &sample_blocks()).expect("save");
        assert_eq!(saved.name, "Meeting notes");
        assert_eq!(saved.blocks, sample_blocks());
        assert_eq!(saved.description, "Agenda · Decisions");

        // The page lives in the Templates folder as an ordinary native .eml.
        let file_name = file_of(&vault, &saved.id);
        assert_eq!(
            file_name,
            format!("Templates/{}", file_name.rsplit('/').next().unwrap())
        );
        assert!(
            dir.join(&file_name).is_file(),
            "page written under Templates/"
        );
        let raw = fs::read_to_string(dir.join(&file_name)).expect("template page on disk");
        assert!(
            raw.contains("Subject: Meeting notes"),
            "name is the page subject"
        );
        assert!(
            raw.contains("\"type\": \"todo_list\""),
            "blocks are the page blocks"
        );
        assert!(raw.contains("\"type\": \"paragraph\""));

        // A fresh Vault on the same folder sees the same template.
        let reloaded = Vault::load(dir.clone());
        let listed = list_templates(&reloaded);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], saved);
        assert_eq!(listed[0].id, reloaded.capsules[0].message_id);

        // The in-memory vault agrees with the reloaded one.
        assert_eq!(list_templates(&vault), listed);
        assert_eq!(template_page_index(&vault, &saved.id), Some(0));
        assert_eq!(template_page_index(&vault, "<missing@vault.local>"), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn instantiating_copies_blocks_and_parent() {
        let (dir, mut vault) = temp_vault("instantiate");
        let saved = save_template(&mut vault, "Meeting notes", &sample_blocks()).unwrap();
        let parent_index = vault.create_page(None).unwrap();
        vault.capsules[parent_index].subject = "Project".into();
        vault.save(parent_index).unwrap();
        let parent_id = vault.capsules[parent_index].message_id.clone();

        let index =
            instantiate_template(&mut vault, &saved, Some(parent_id.clone())).expect("instantiate");
        let page = vault.capsules[index].clone();
        assert_eq!(page.subject, "Meeting notes");
        assert_eq!(page.blocks, sample_blocks(), "blocks copied verbatim");
        assert_eq!(page.parent_id, Some(parent_id.clone()), "parent honored");
        assert_ne!(page.message_id, saved.id, "a new page, not the template");
        assert!(dir.join(&page.file_name).is_file());
        assert!(
            !page.file_name.contains("Templates/"),
            "an instance is an ordinary root page, not a template: {}",
            page.file_name
        );

        // A blank parent string is the same as no parent.
        let root = instantiate_template(&mut vault, &saved, Some("   ".into())).unwrap();
        assert_eq!(vault.capsules[root].parent_id, None);
        let no_parent = instantiate_template(&mut vault, &saved, None).unwrap();
        assert_eq!(vault.capsules[no_parent].parent_id, None);

        // Instances never show up as templates.
        assert_eq!(list_templates(&vault).len(), 1);
        assert_eq!(template_page_index(&vault, &saved.id), Some(0));

        // Blocks, subject and parent survive a reload from disk.
        let reloaded = Vault::load(dir.clone());
        let on_disk = reloaded
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == page.message_id)
            .expect("instance on disk");
        assert_eq!(on_disk.blocks, sample_blocks());
        assert_eq!(on_disk.subject, "Meeting notes");
        assert_eq!(on_disk.parent_id, Some(parent_id));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_the_template_page_changes_the_next_instantiate() {
        let (dir, mut vault) = temp_vault("edit");
        let saved = save_template(&mut vault, "Meeting notes", &sample_blocks()).unwrap();
        let first = instantiate_template(&mut vault, &saved, None).unwrap();
        assert_eq!(vault.capsules[first].blocks.len(), 4);

        // Edit the template page itself: append a paragraph and rename it.
        let template_index = template_page_index(&vault, &saved.id).expect("template page");
        vault.capsules[template_index].blocks.push(json!({
            "id": "tpl_p2",
            "type": "paragraph",
            "data": {"text": "Edited in the template page"}
        }));
        vault.capsules[template_index].subject = "Weekly meeting".into();
        vault.save(template_index).unwrap();

        // The stale `saved` value must not win: instantiate reads the live page.
        let second = instantiate_template(&mut vault, &saved, None).unwrap();
        let page = &vault.capsules[second];
        assert_eq!(page.blocks.len(), 5);
        assert_eq!(
            block_data_text(page.blocks.last().unwrap()),
            "Edited in the template page"
        );
        assert_eq!(page.subject, "Weekly meeting");
        // The page created before the edit is untouched.
        assert_eq!(vault.capsules[first].blocks.len(), 4);
        assert_eq!(vault.capsules[first].subject, "Meeting notes");

        // Listing reflects the rename and the new body; a reload agrees.
        let listed = list_templates(&vault);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, saved.id);
        assert_eq!(listed[0].name, "Weekly meeting");
        assert_eq!(listed[0].blocks.len(), 5);
        assert_eq!(
            listed[0].description,
            "Meeting notes · Agenda · Decisions · Edited in the template page"
        );
        let reloaded = Vault::load(dir.clone());
        assert_eq!(list_templates(&reloaded), listed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_removes_the_template_and_instantiate_refuses_it() {
        let (dir, mut vault) = temp_vault("delete");
        let alpha = save_template(&mut vault, "Alpha", &sample_blocks()).unwrap();
        let beta = save_template(&mut vault, "Beta", &sample_blocks()).unwrap();
        assert_eq!(list_templates(&vault).len(), 2);
        let alpha_file = file_of(&vault, &alpha.id);

        delete_template(&mut vault, &alpha.id).unwrap();
        assert!(!vault.capsules.iter().any(|c| c.message_id == alpha.id));
        assert!(!dir.join(&alpha_file).exists(), "page file is gone");
        let remaining = list_templates(&vault);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, beta.id);

        // Instantiate refuses a deleted template instead of resurrecting it.
        let err = instantiate_template(&mut vault, &alpha, None).unwrap_err();
        assert!(err.contains("No template page"), "{err}");
        assert!(delete_template(&mut vault, &alpha.id).is_err());

        // An ordinary page is never removed by delete_template.
        let plain = vault.create_page(None).unwrap();
        let plain_id = vault.capsules[plain].message_id.clone();
        assert!(vault.capsules.iter().any(|c| c.message_id == plain_id));
        assert!(delete_template(&mut vault, &plain_id).is_err());
        assert!(vault.capsules.iter().any(|c| c.message_id == plain_id));
        assert!(delete_template(&mut vault, "<missing@vault.local>").is_err());

        // Trashing the .eml outside the API removes the template too, so the
        // palette command disappears on the next reload.
        let beta_file = file_of(&vault, &beta.id);
        fs::remove_file(dir.join(&beta_file)).unwrap();
        vault.reload();
        assert!(list_templates(&vault).is_empty());
        let reloaded = Vault::load(dir.clone());
        assert!(list_templates(&reloaded).is_empty());
        assert_eq!(reloaded.capsules.len(), 1, "only the ordinary page is left");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_names_duplicates_and_bad_bodies_are_rejected() {
        let (dir, mut vault) = temp_vault("validate");

        // No page is created for a rejected definition.
        assert!(save_template(&mut vault, "   ", &sample_blocks()).is_err());
        assert!(save_template(&mut vault, "", &sample_blocks()).is_err());
        assert!(save_template(&mut vault, "Two\nlines", &sample_blocks()).is_err());
        assert!(save_template(&mut vault, "Empty body", &[]).is_err());
        assert!(save_template(&mut vault, "Bad block", &[json!("not a block")]).is_err());
        assert!(save_template(&mut vault, "No type", &[json!({"id": "b", "data": {}})]).is_err());
        assert!(save_template(
            &mut vault,
            "Blank type",
            &[json!({"id": "b", "type": "  "})]
        )
        .is_err());
        assert!(vault.capsules.is_empty(), "rejected saves create no page");
        assert!(!dir.join("Templates").exists(), "and no folder");

        let first = save_template(&mut vault, "Meeting notes", &sample_blocks()).unwrap();

        // A duplicate name, differently cased/spaced, is an explicit error and
        // never overwrites or duplicates the existing template.
        let dup = save_template(&mut vault, "  meeting NOTES ", &sample_blocks()).unwrap_err();
        assert!(dup.contains("already exists"), "{dup}");
        assert_eq!(vault.capsules.len(), 1);
        assert_eq!(list_templates(&vault).len(), 1);
        assert_eq!(list_templates(&vault)[0], first);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_template_pages_are_ignored() {
        let (dir, mut vault) = temp_vault("malformed");
        let good = save_template(&mut vault, "Good", &sample_blocks()).unwrap();

        // Native pages in the Templates folder that are not valid templates.
        let empty = vault
            .create_page_in_folder(None, Some("Templates"))
            .unwrap();
        vault.capsules[empty].subject = "Empty template".into();
        vault.capsules[empty].blocks = Vec::new();
        vault.save(empty).unwrap();

        let junk = vault
            .create_page_in_folder(None, Some("Templates"))
            .unwrap();
        vault.capsules[junk].subject = "Junk template".into();
        vault.capsules[junk].blocks = vec![json!("junk"), json!({"id": "x", "type": ""})];
        vault.save(junk).unwrap();

        let nameless = vault
            .create_page_in_folder(None, Some("templates/misc"))
            .unwrap();
        vault.capsules[nameless].subject = "   ".into();
        vault.save(nameless).unwrap();

        // A template-shaped page outside the folder is an ordinary page.
        let root = vault.create_page(None).unwrap();
        vault.capsules[root].subject = "Meeting notes".into();
        vault.capsules[root].blocks = sample_blocks();
        vault.save(root).unwrap();

        // A non-capsule .eml (imported email / garbage) dropped into the folder.
        fs::write(
            dir.join("Templates").join("newsletter.eml"),
            "Subject: newsletter\r\n\r\nhello\r\n",
        )
        .unwrap();

        // A nested folder under Templates/ still counts (case-insensitive).
        let weekly = vault
            .create_page_in_folder(None, Some("templates/weekly"))
            .unwrap();
        vault.capsules[weekly].subject = "Weekly".into();
        vault.capsules[weekly].blocks = sample_blocks();
        vault.save(weekly).unwrap();
        let weekly_id = vault.capsules[weekly].message_id.clone();

        let reloaded = Vault::load(dir.clone());
        let listed = list_templates(&reloaded);
        let names: Vec<&str> = listed.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Good", "Weekly"],
            "only the valid templates: {listed:?}"
        );
        assert_eq!(listed[0], good);
        assert_eq!(listed[1].id, weekly_id);
        assert_eq!(listed[1].blocks, sample_blocks());

        // A malformed page in the folder is not deletable as a template either.
        let mut vault = reloaded;
        let junk_id = vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Junk template")
            .unwrap()
            .message_id
            .clone();
        assert!(delete_template(&mut vault, &junk_id).is_err());
        assert!(vault.capsules.iter().any(|c| c.message_id == junk_id));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn seeding_creates_only_missing_names() {
        let (dir, mut vault) = temp_vault("seed");
        let daily_blocks =
            vec![json!({"id": "d1", "type": "heading", "data": {"level": 1, "text": "Daily"}})];
        let defs = vec![
            ("Meeting notes".to_string(), sample_blocks()),
            ("Daily".to_string(), daily_blocks.clone()),
        ];
        assert_eq!(seed_builtin_templates(&mut vault, &defs).unwrap(), 2);
        assert_eq!(
            seed_builtin_templates(&mut vault, &defs).unwrap(),
            0,
            "second seed is a no-op"
        );
        let listed = list_templates(&vault);
        assert_eq!(listed.len(), 2);
        let names: Vec<&str> = listed.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["Daily", "Meeting notes"]);

        // A user edit of a seeded template is never overwritten by a re-seed.
        let daily_id = listed
            .iter()
            .find(|t| t.name == "Daily")
            .unwrap()
            .id
            .clone();
        let daily_index = template_page_index(&vault, &daily_id).unwrap();
        vault.capsules[daily_index].blocks = sample_blocks();
        vault.save(daily_index).unwrap();
        assert_eq!(seed_builtin_templates(&mut vault, &defs).unwrap(), 0);
        let daily = list_templates(&vault)
            .into_iter()
            .find(|t| t.name == "Daily")
            .unwrap();
        assert_eq!(
            daily.blocks,
            sample_blocks(),
            "existing template wins, edits kept"
        );

        // One new built-in is added; blank names and in-batch duplicates are skipped.
        let week_blocks = vec![json!({"id": "w1", "type": "paragraph", "data": {"text": "Week"}})];
        let more = vec![
            ("   ".to_string(), sample_blocks()),
            ("Empty".to_string(), Vec::new()),
            ("Weekly".to_string(), week_blocks.clone()),
            ("  weekly ".to_string(), week_blocks),
        ];
        assert_eq!(seed_builtin_templates(&mut vault, &more).unwrap(), 1);
        assert_eq!(list_templates(&vault).len(), 3);

        // Everything seeded survives a reload; seeding a reloaded vault again is idempotent.
        let reloaded = Vault::load(dir.clone());
        assert_eq!(list_templates(&reloaded), list_templates(&vault));
        let mut reloaded = reloaded;
        assert_eq!(seed_builtin_templates(&mut reloaded, &defs).unwrap(), 0);
        assert_eq!(seed_builtin_templates(&mut reloaded, &more).unwrap(), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_order_is_stable_and_description_is_a_preview() {
        let (dir, mut vault) = temp_vault("order");
        let para =
            |id: &str, text: &str| json!({"id": id, "type": "paragraph", "data": {"text": text}});
        save_template(&mut vault, "Zeta", &[para("z", "last")]).unwrap();
        let alpha = save_template(&mut vault, "alpha", &[para("a", "  first   line ")]).unwrap();
        save_template(&mut vault, "Beta", &[para("b", "middle")]).unwrap();

        let names: Vec<String> = list_templates(&vault).into_iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            vec!["alpha", "Beta", "Zeta"],
            "sorted case-insensitively"
        );
        assert_eq!(alpha.description, "first line", "whitespace collapsed");

        // Same order and content after a reload from disk.
        let reloaded = Vault::load(dir.clone());
        assert_eq!(list_templates(&reloaded), list_templates(&vault));

        // No text blocks -> empty description, never a panic.
        let silent = save_template(
            &mut vault,
            "Silent",
            &[json!({"id": "t", "type": "todo_list", "data": {"title": "", "items": []}})],
        )
        .unwrap();
        assert_eq!(silent.description, "");

        // The preview is truncated on a char boundary with an ellipsis.
        let long: String = "слово ".repeat(40);
        let long_tpl = save_template(&mut vault, "Long", &[para("l", &long)]).unwrap();
        assert!(long_tpl.description.chars().count() <= DESCRIPTION_MAX_CHARS);
        assert!(
            long_tpl.description.ends_with('…'),
            "{}",
            long_tpl.description
        );
        assert!(!long_tpl.description.contains("  "));
        // The template itself keeps the full text; only the preview is cut.
        assert_eq!(block_data_text(&long_tpl.blocks[0]), long);

        let _ = fs::remove_dir_all(&dir);
    }
}
