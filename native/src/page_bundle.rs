//! Wave 4 (C8): vault move/copy subtree + page bundle export/import.
//!
//! Two related operations on the `.eml` vault:
//!
//! * [`copy_subtree`] / [`move_subtree`] — transfer a page together with every
//!   descendant between two vault folders (or re-root a subtree inside the same
//!   vault). Children keep their `X-Capsule-Page-Parent` hierarchy, the
//!   transferred root becomes a root in the destination on a move, colliding
//!   message ids and file paths are given fresh unique values, and the
//!   `page-canvas.json` payload inside each `.eml` rides along untouched.
//! * [`export_bundle`] / [`import_bundle`] — a zip bundle of a page + its
//!   descendants (the `.eml` files plus a small `capsule-bundle.json`
//!   manifest). Import validates every zip entry against path traversal
//!   (zip-slip), enforces size/count limits and reports what it renamed.
//!
//! `[[wiki links]]` are title-based or Message-ID based (`links.rs`). Both
//! operations therefore rewrite:
//!
//! * Message-ID links (`[[<id@vault.local>]]`) that point at a page whose id
//!   had to be renamed because of a destination collision (also `In-Reply-To`
//!   and `References` headers on the transferred pages).
//! * Title links (`[[Subject]]`) inside transferred pages when the subject is
//!   ambiguous in the destination (a page with the same subject already
//!   exists there, or the copy lands next to its original in the same vault).
//!   Those links become explicit Message-ID links to the transferred page.
//!
//! Cannot be rewritten (documented limitation): links in the *source* vault
//! that remain after a cross-vault move and pointed at moved pages. There is
//! no cross-vault link syntax, so those links simply dangle; the move report
//! counts them in `orphaned_source_links` and adds a warning. Links in pages
//! of the destination vault are never modified.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::links;
use crate::mime::{parse_eml, Capsule};
use crate::vault::{PageTree, Vault};

/// Manifest written into every bundle. Optional on import: any zip whose
/// entries are valid CapsuleCraft `.eml` files is accepted.
pub const BUNDLE_MANIFEST: &str = "capsule-bundle.json";

const MAX_BUNDLE_ENTRIES: usize = 10_000;
const MAX_BUNDLE_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BUNDLE_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SUBTREE_PAGES: usize = 10_000;

/// One page carried by a subtree transfer or a bundle import.
#[derive(Clone, Debug)]
pub struct PageTransfer {
    pub subject: String,
    pub old_message_id: String,
    pub new_message_id: String,
    /// Source-relative path (or zip entry name for imports).
    pub old_file: String,
    /// Destination-relative path (always `/`-separated, zip-slip safe).
    pub new_file: String,
    /// Final `X-Capsule-Page-Parent` value in the destination.
    pub final_parent: Option<String>,
    pub renamed_id: bool,
    pub renamed_file: bool,
    pub had_canvas: bool,
}

/// Result of [`copy_subtree`] / [`move_subtree`].
#[derive(Clone, Debug, Default)]
pub struct SubtreeReport {
    pub pages: Vec<PageTransfer>,
    /// Only ids that actually changed, keyed by the old message id.
    pub id_remap: BTreeMap<String, String>,
    /// `[[...]]` links rewritten because a target message id changed.
    pub links_rewritten: usize,
    /// `[[...]]` title links rewritten to explicit message-id links because
    /// the title became ambiguous in the destination.
    pub title_links_rewritten: usize,
    /// `In-Reply-To` / `References` tokens rewritten after an id change.
    pub references_rewritten: usize,
    /// Source-vault links left dangling after a cross-vault move (cannot be
    /// rewritten: there is no cross-vault link syntax).
    pub orphaned_source_links: usize,
    /// Source `.eml` files removed by a cross-vault move.
    pub source_files_removed: usize,
    pub warnings: Vec<String>,
}

/// Result of [`export_bundle`].
#[derive(Clone, Debug, Default)]
pub struct ExportReport {
    pub zip_path: PathBuf,
    pub pages: usize,
    pub with_canvas: usize,
    /// Entry names written to the zip, in order (manifest last).
    pub entries: Vec<String>,
    pub zip_bytes: u64,
}

/// Result of [`import_bundle`].
#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub pages_imported: usize,
    pub pages_with_canvas: usize,
    pub pages: Vec<PageTransfer>,
    /// Only ids that actually changed, keyed by the old message id.
    pub id_remap: BTreeMap<String, String>,
    pub renamed_ids: usize,
    pub renamed_files: usize,
    pub links_rewritten: usize,
    pub title_links_rewritten: usize,
    pub references_rewritten: usize,
    /// Valid, non-`.eml` entries that were ignored (e.g. the manifest).
    pub skipped_entries: Vec<String>,
    pub warnings: Vec<String>,
}

/// Copy `page_id` and all its descendants from `src_vault_dir` into
/// `dest_vault_dir`. The source vault is left untouched; the destination root
/// keeps its old parent only when that parent already exists in the
/// destination (otherwise the copied root becomes a root there).
///
/// When both paths point at the same vault the subtree is duplicated next to
/// its originals: every copied page gets a fresh message id and file name and
/// title links inside the copies are made explicit Message-ID links.
pub fn copy_subtree(
    src_vault_dir: impl AsRef<Path>,
    page_id: &str,
    dest_vault_dir: impl AsRef<Path>,
) -> Result<SubtreeReport, String> {
    transfer_subtree(
        TransferMode::Copy,
        src_vault_dir.as_ref(),
        page_id,
        dest_vault_dir.as_ref(),
    )
}

/// Move `page_id` and all its descendants from `src_vault_dir` into
/// `dest_vault_dir`. The transferred root always becomes a root in the
/// destination (`X-Capsule-Page-Parent` cleared); children keep their parent
/// chain. Source files are removed only after every destination file has been
/// written. When both paths point at the same vault the root is re-rooted in
/// place and no file is deleted.
pub fn move_subtree(
    src_vault_dir: impl AsRef<Path>,
    page_id: &str,
    dest_vault_dir: impl AsRef<Path>,
) -> Result<SubtreeReport, String> {
    transfer_subtree(
        TransferMode::Move,
        src_vault_dir.as_ref(),
        page_id,
        dest_vault_dir.as_ref(),
    )
}

/// Export `page_id` + all descendants from `vault_dir` into a zip at
/// `zip_path`. Each `.eml` is stored at its vault-relative path and carries
/// its own embedded `page-canvas.json` part when present. A
/// `capsule-bundle.json` manifest is written last.
pub fn export_bundle(
    vault_dir: impl AsRef<Path>,
    page_id: &str,
    zip_path: impl AsRef<Path>,
) -> Result<ExportReport, String> {
    let vault_dir = vault_dir.as_ref();
    let zip_path = zip_path.as_ref();
    if page_id.trim().is_empty() {
        return Err("Page id is empty".to_string());
    }
    if !vault_dir.is_dir() {
        return Err(format!(
            "Vault folder not found: {}",
            vault_dir.display()
        ));
    }
    let vault = Vault::load(vault_dir.to_path_buf());
    let root = find_page_index(&vault.capsules, page_id)
        .ok_or_else(|| format!("Page not found in vault: {page_id}"))?;
    let tree = PageTree::build(&vault.capsules);
    let subtree = collect_subtree(&tree, root)?;

    if let Some(parent) = zip_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "Cannot create bundle folder {}: {err}",
                    parent.display()
                )
            })?;
        }
    }
    let file = File::create(zip_path).map_err(|err| {
        format!(
            "Cannot create bundle {}: {err}",
            zip_path.display()
        )
    })?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut taken_entries: HashSet<String> = HashSet::new();
    let no_fs_ignore: HashSet<String> = HashSet::new();
    let mut entries: Vec<String> = Vec::new();
    let mut manifest_pages: Vec<serde_json::Value> = Vec::new();
    let mut with_canvas = 0usize;

    for (position, &index) in subtree.iter().enumerate() {
        let capsule = &vault.capsules[index];
        let desired = vault_rel_path(capsule, position);
        let (entry_name, _) =
            unique_rel_path(&desired, &mut taken_entries, None, &no_fs_ignore);
        let eml = capsule.export_eml();
        writer
            .start_file(entry_name.clone(), options)
            .map_err(|err| format!("Cannot start zip entry {entry_name}: {err}"))?;
        writer
            .write_all(eml.as_bytes())
            .map_err(|err| format!("Cannot write zip entry {entry_name}: {err}"))?;
        if capsule.page_canvas.is_some() {
            with_canvas += 1;
        }
        manifest_pages.push(serde_json::json!({
            "file": entry_name,
            "message_id": capsule.message_id,
            "parent_id": capsule.parent_id,
            "subject": capsule.subject,
            "has_canvas": capsule.page_canvas.is_some(),
        }));
        entries.push(entry_name);
    }

    let root_capsule = &vault.capsules[root];
    let manifest = serde_json::json!({
        "format": "capsulecraft-page-bundle",
        "version": 1,
        "root": {
            "message_id": root_capsule.message_id,
            "subject": root_capsule.subject,
            "file": entries.first(),
        },
        "pages": manifest_pages,
    });
    let manifest_text =
        serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string());
    writer
        .start_file(BUNDLE_MANIFEST, options)
        .map_err(|err| format!("Cannot start zip manifest: {err}"))?;
    writer
        .write_all(manifest_text.as_bytes())
        .map_err(|err| format!("Cannot write zip manifest: {err}"))?;
    writer
        .finish()
        .map_err(|err| format!("Cannot finish zip bundle: {err}"))?;
    let zip_bytes = fs::metadata(zip_path).map(|meta| meta.len()).unwrap_or(0);
    entries.push(BUNDLE_MANIFEST.to_string());

    Ok(ExportReport {
        zip_path: zip_path.to_path_buf(),
        pages: subtree.len(),
        with_canvas,
        entries,
        zip_bytes,
    })
}

/// Import a page bundle zip into `target_vault_dir`.
///
/// The whole archive is validated and parsed before the first file is
/// written: unsafe entry names (absolute paths, `..`, backslashes, drive
/// letters) reject the bundle, size/count limits guard against zip bombs, and
/// non-Capsule `.eml` entries reject the bundle. Valid non-`.eml` entries
/// (the manifest) are skipped. Colliding message ids and file names get fresh
/// unique values; the same link-rewriting rules as [`copy_subtree`] apply.
pub fn import_bundle(
    zip_path: impl AsRef<Path>,
    target_vault_dir: impl AsRef<Path>,
) -> Result<ImportReport, String> {
    let zip_path = zip_path.as_ref();
    let target_dir = target_vault_dir.as_ref();

    let file = File::open(zip_path).map_err(|err| {
        format!(
            "Cannot open bundle {}: {err}",
            zip_path.display()
        )
    })?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| format!("Not a valid zip bundle: {err}"))?;
    let entry_count = archive.len();
    if entry_count == 0 {
        return Err("Bundle zip is empty".to_string());
    }
    if entry_count > MAX_BUNDLE_ENTRIES {
        return Err(format!(
            "Bundle has too many entries ({entry_count} > {MAX_BUNDLE_ENTRIES})"
        ));
    }

    struct RawEntry {
        rel: String,
        capsule: Capsule,
    }
    let mut parsed: Vec<RawEntry> = Vec::new();
    let mut skipped_entries: Vec<String> = Vec::new();
    let mut declared_total: u64 = 0;
    let mut actual_total: u64 = 0;

    for index in 0..entry_count {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| format!("Cannot read zip entry #{index}: {err}"))?;
        let raw_name = entry
            .name()
            .map_err(|err| format!("Zip entry #{index} has an unreadable name: {err}"))?
            .to_string();
        let safe = validate_rel_path(&raw_name)
            .map_err(|err| format!("Unsafe zip entry name {raw_name:?}: {err}"))?;
        if raw_name.ends_with('/') || entry.is_dir() {
            continue;
        }
        if !safe.to_ascii_lowercase().ends_with(".eml") {
            skipped_entries.push(safe);
            continue;
        }
        if parsed.len() >= MAX_SUBTREE_PAGES {
            return Err(format!(
                "Bundle contains more than {MAX_SUBTREE_PAGES} pages"
            ));
        }
        let declared = entry.size();
        if declared > MAX_BUNDLE_ENTRY_BYTES {
            return Err(format!(
                "Bundle entry {safe} is too large ({declared} bytes)"
            ));
        }
        declared_total = declared_total.saturating_add(declared);
        if declared_total > MAX_BUNDLE_TOTAL_BYTES {
            return Err("Bundle is too large when decompressed".to_string());
        }
        let mut bytes: Vec<u8> = Vec::new();
        {
            let mut limited = (&mut entry).take(MAX_BUNDLE_ENTRY_BYTES + 1);
            limited
                .read_to_end(&mut bytes)
                .map_err(|err| format!("Cannot read bundle entry {safe}: {err}"))?;
        }
        if bytes.len() as u64 > MAX_BUNDLE_ENTRY_BYTES {
            return Err(format!("Bundle entry {safe} exceeds the size limit"));
        }
        actual_total = actual_total.saturating_add(bytes.len() as u64);
        if actual_total > MAX_BUNDLE_TOTAL_BYTES {
            return Err("Bundle is too large when decompressed".to_string());
        }
        let raw = String::from_utf8_lossy(&bytes);
        let capsule = parse_eml(&raw, &safe, 0);
        if !capsule.native {
            let detail = capsule
                .parse_note
                .map(|note| format!(" ({note})"))
                .unwrap_or_default();
            return Err(format!(
                "Bundle entry {safe} is not a CapsuleCraft page{detail}"
            ));
        }
        parsed.push(RawEntry { rel: safe, capsule });
    }
    if parsed.is_empty() {
        return Err("Bundle contains no CapsuleCraft .eml pages".to_string());
    }

    fs::create_dir_all(target_dir).map_err(|err| {
        format!(
            "Cannot create destination vault {}: {err}",
            target_dir.display()
        )
    })?;
    let target_capsules = Vault::load(target_dir.to_path_buf()).capsules;
    let mut used_ids: HashSet<String> = target_capsules
        .iter()
        .map(|capsule| links::normalise(&capsule.message_id))
        .collect();
    let mut taken_paths: HashSet<String> = target_capsules
        .iter()
        .map(vault_file_key)
        .collect();
    let existing_target_ids: HashMap<String, String> = target_capsules
        .iter()
        .fold(HashMap::new(), |mut map, capsule| {
            map.entry(links::normalise(&capsule.message_id))
                .or_insert_with(|| capsule.message_id.trim().to_string());
            map
        });
    let existing_target_subjects = subject_counts(&target_capsules);

    let seed = now_nanos();
    struct Assigned {
        old_id: String,
        new_id: String,
        new_file: String,
        renamed_id: bool,
        renamed_file: bool,
    }
    let no_fs_ignore: HashSet<String> = HashSet::new();
    let mut assigned: Vec<Assigned> = Vec::new();
    for (position, entry) in parsed.iter().enumerate() {
        let old_id = entry.capsule.message_id.trim().to_string();
        let norm = links::normalise(&old_id);
        let renamed_id = old_id.is_empty() || used_ids.contains(&norm);
        let new_id = if renamed_id {
            fresh_message_id(&used_ids, position, seed)
        } else {
            old_id.clone()
        };
        used_ids.insert(links::normalise(&new_id));
        let (new_file, renamed_file) =
            unique_rel_path(&entry.rel, &mut taken_paths, Some(target_dir), &no_fs_ignore);
        assigned.push(Assigned {
            old_id,
            new_id,
            new_file,
            renamed_id,
            renamed_file,
        });
    }

    let mut bundle_ids: HashMap<String, Vec<String>> = HashMap::new();
    for item in &assigned {
        bundle_ids
            .entry(links::normalise(&item.old_id))
            .or_default()
            .push(item.new_id.clone());
    }
    let mut remap_for_links: HashMap<String, String> = HashMap::new();
    let mut id_remap: BTreeMap<String, String> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut renamed_ids = 0usize;
    let mut renamed_files = 0usize;
    for item in &assigned {
        if item.renamed_id {
            renamed_ids += 1;
            id_remap
                .entry(item.old_id.clone())
                .or_insert_with(|| item.new_id.clone());
            let norm = links::normalise(&item.old_id);
            let group_len = bundle_ids.get(&norm).map(Vec::len).unwrap_or(0);
            if group_len == 1 && links::normalise(&item.new_id) != norm {
                remap_for_links.insert(norm, item.new_id.clone());
            } else if group_len > 1 {
                warnings.push(format!(
                    "Duplicate message id {} in bundle; links to it were left unchanged",
                    item.old_id
                ));
            }
        }
        if item.renamed_file {
            renamed_files += 1;
        }
    }

    let mut final_parents: Vec<Option<String>> = Vec::new();
    for (position, entry) in parsed.iter().enumerate() {
        let parent = entry
            .capsule
            .parent_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(|value| {
                let norm = links::normalise(value);
                let candidate = match bundle_ids.get(&norm) {
                    Some(group) => group.first().cloned(),
                    None => existing_target_ids.get(&norm).cloned(),
                };
                candidate.filter(|candidate| candidate != &assigned[position].new_id)
            });
        final_parents.push(parent);
    }

    let mut imported_subjects: HashMap<String, Vec<usize>> = HashMap::new();
    for (position, entry) in parsed.iter().enumerate() {
        let norm = links::normalise(&entry.capsule.subject);
        if !norm.is_empty() {
            imported_subjects.entry(norm).or_default().push(position);
        }
    }
    let mut title_rewrites: Vec<(String, String)> = Vec::new();
    for (norm_subject, positions) in &imported_subjects {
        let existing = existing_target_subjects
            .get(norm_subject)
            .copied()
            .unwrap_or(0);
        if existing == 0 {
            continue;
        }
        if positions.len() == 1 {
            let position = positions[0];
            let subject = parsed[position].capsule.subject.clone();
            title_rewrites.push((subject.clone(), assigned[position].new_id.clone()));
            warnings.push(format!(
                "Subject collision in destination for \"{subject}\": title links inside imported pages now use the message id"
            ));
        } else {
            let subject = parsed[positions[0]].capsule.subject.clone();
            warnings.push(format!(
                "Subject collision in destination for \"{subject}\": multiple imported pages share it; title links left ambiguous"
            ));
        }
    }

    let mut prepared: Vec<Capsule> = Vec::new();
    let mut links_rewritten = 0usize;
    let mut title_links_rewritten = 0usize;
    let mut references_rewritten = 0usize;
    for (position, entry) in parsed.iter().enumerate() {
        let mut capsule = entry.capsule.clone();
        let item = &assigned[position];
        capsule.message_id = item.new_id.clone();
        capsule.file_name = item.new_file.clone();
        capsule.parent_id = final_parents[position].clone();
        for (old_norm, new_id) in &remap_for_links {
            links_rewritten += links::rewrite_targets(&mut capsule.blocks, old_norm, new_id);
        }
        references_rewritten +=
            rewrite_capsule_reply_references(&mut capsule, &remap_for_links);
        for (subject, new_id) in &title_rewrites {
            title_links_rewritten +=
                links::rewrite_targets(&mut capsule.blocks, subject, new_id);
        }
        prepared.push(capsule);
    }

    for capsule in &prepared {
        let path = target_dir.join(&capsule.file_name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "Cannot create folder {}: {err}",
                    parent.display()
                )
            })?;
        }
        fs::write(&path, capsule.export_eml())
            .map_err(|err| format!("Cannot write {}: {err}", path.display()))?;
    }

    let pages: Vec<PageTransfer> = parsed
        .iter()
        .enumerate()
        .map(|(position, entry)| PageTransfer {
            subject: entry.capsule.subject.clone(),
            old_message_id: assigned[position].old_id.clone(),
            new_message_id: assigned[position].new_id.clone(),
            old_file: entry.rel.clone(),
            new_file: assigned[position].new_file.clone(),
            final_parent: final_parents[position].clone(),
            renamed_id: assigned[position].renamed_id,
            renamed_file: assigned[position].renamed_file,
            had_canvas: entry.capsule.page_canvas.is_some(),
        })
        .collect();
    let pages_with_canvas = pages.iter().filter(|page| page.had_canvas).count();

    Ok(ImportReport {
        pages_imported: pages.len(),
        pages_with_canvas,
        pages,
        id_remap,
        renamed_ids,
        renamed_files,
        links_rewritten,
        title_links_rewritten,
        references_rewritten,
        skipped_entries,
        warnings,
    })
}

// ── transfer implementation ──────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransferMode {
    Copy,
    Move,
}

struct AssignedTransfer {
    old_id: String,
    new_id: String,
    old_file: String,
    new_file: String,
    renamed_id: bool,
    renamed_file: bool,
}

fn transfer_subtree(
    mode: TransferMode,
    src_dir: &Path,
    page_id: &str,
    dest_dir: &Path,
) -> Result<SubtreeReport, String> {
    if page_id.trim().is_empty() {
        return Err("Page id is empty".to_string());
    }
    if !src_dir.is_dir() {
        return Err(format!(
            "Source vault folder not found: {}",
            src_dir.display()
        ));
    }
    fs::create_dir_all(dest_dir).map_err(|err| {
        format!(
            "Cannot create destination vault {}: {err}",
            dest_dir.display()
        )
    })?;
    let same_vault = same_directory(src_dir, dest_dir);
    let src_vault = Vault::load(src_dir.to_path_buf());
    let root_index = find_page_index(&src_vault.capsules, page_id)
        .ok_or_else(|| format!("Page not found in source vault: {page_id}"))?;
    let tree = PageTree::build(&src_vault.capsules);
    let subtree = collect_subtree(&tree, root_index)?;
    let subtree_set: HashSet<usize> = subtree.iter().copied().collect();

    let dest_capsules = if same_vault {
        src_vault.capsules.clone()
    } else {
        Vault::load(dest_dir.to_path_buf()).capsules
    };
    // Moving inside one vault re-roots the subtree in place: the subtree's own
    // pages are not "collisions" and their files are overwritten deliberately.
    let move_in_place = same_vault && mode == TransferMode::Move;
    let excluded_paths: HashSet<String> = if move_in_place {
        subtree
            .iter()
            .map(|&index| vault_rel_path(&src_vault.capsules[index], index).to_ascii_lowercase())
            .collect()
    } else {
        HashSet::new()
    };
    let existing_dest: Vec<&Capsule> = dest_capsules
        .iter()
        .enumerate()
        .filter(|(index, _)| !(move_in_place && subtree_set.contains(index)))
        .map(|(_, capsule)| capsule)
        .collect();

    let mut used_ids: HashSet<String> = existing_dest
        .iter()
        .map(|capsule| links::normalise(&capsule.message_id))
        .collect();
    let mut taken_paths: HashSet<String> = existing_dest
        .iter()
        .map(|capsule| vault_file_key(capsule))
        .collect();
    let existing_dest_ids: HashMap<String, String> = existing_dest
        .iter()
        .fold(HashMap::new(), |mut map, capsule| {
            map.entry(links::normalise(&capsule.message_id))
                .or_insert_with(|| capsule.message_id.trim().to_string());
            map
        });
    let existing_dest_subjects = subject_counts_refs(&existing_dest);

    let seed = now_nanos();
    let no_fs_ignore: HashSet<String> = HashSet::new();
    let mut assigned: Vec<AssignedTransfer> = Vec::new();
    for (position, &index) in subtree.iter().enumerate() {
        let capsule = &src_vault.capsules[index];
        let old_id = capsule.message_id.trim().to_string();
        let norm = links::normalise(&old_id);
        let renamed_id = old_id.is_empty() || used_ids.contains(&norm);
        let new_id = if renamed_id {
            fresh_message_id(&used_ids, position, seed)
        } else {
            old_id.clone()
        };
        used_ids.insert(links::normalise(&new_id));
        let desired = vault_rel_path(capsule, position);
        let (new_file, renamed_file) = unique_rel_path(
            &desired,
            &mut taken_paths,
            Some(dest_dir),
            if move_in_place {
                &excluded_paths
            } else {
                &no_fs_ignore
            },
        );
        assigned.push(AssignedTransfer {
            old_id,
            new_id,
            old_file: desired,
            new_file,
            renamed_id,
            renamed_file,
        });
    }

    let mut subtree_ids: HashMap<String, Vec<String>> = HashMap::new();
    for item in &assigned {
        subtree_ids
            .entry(links::normalise(&item.old_id))
            .or_default()
            .push(item.new_id.clone());
    }
    let mut remap_for_links: HashMap<String, String> = HashMap::new();
    let mut id_remap: BTreeMap<String, String> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();
    for item in &assigned {
        if item.renamed_id {
            id_remap
                .entry(item.old_id.clone())
                .or_insert_with(|| item.new_id.clone());
            let norm = links::normalise(&item.old_id);
            let group_len = subtree_ids.get(&norm).map(Vec::len).unwrap_or(0);
            if group_len == 1 && links::normalise(&item.new_id) != norm {
                remap_for_links.insert(norm, item.new_id.clone());
            } else if group_len > 1 {
                warnings.push(format!(
                    "Duplicate message id {} in subtree; links to it were left unchanged",
                    item.old_id
                ));
            }
        }
    }

    let mut final_parents: Vec<Option<String>> = Vec::new();
    for (position, &index) in subtree.iter().enumerate() {
        let capsule = &src_vault.capsules[index];
        let raw_parent = capsule
            .parent_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if position == 0 {
            match mode {
                TransferMode::Move => final_parents.push(None),
                TransferMode::Copy => {
                    let parent = raw_parent.and_then(|value| {
                        let norm = links::normalise(value);
                        // A parent inside the subtree is never adopted as the
                        // copied root's parent (would create a cycle).
                        if subtree_ids.contains_key(&norm) {
                            return None;
                        }
                        existing_dest_ids.get(&norm).cloned()
                    });
                    final_parents.push(parent);
                }
            }
        } else {
            let parent = raw_parent.and_then(|value| {
                let norm = links::normalise(value);
                if let Some(group) = subtree_ids.get(&norm) {
                    group.first().cloned()
                } else {
                    existing_dest_ids.get(&norm).cloned()
                }
            });
            final_parents.push(parent.filter(|candidate| candidate != &assigned[position].new_id));
        }
    }

    let mut subtree_subjects: HashMap<String, Vec<usize>> = HashMap::new();
    for (position, &index) in subtree.iter().enumerate() {
        let norm = links::normalise(&src_vault.capsules[index].subject);
        if !norm.is_empty() {
            subtree_subjects.entry(norm).or_default().push(position);
        }
    }
    let mut title_rewrites: Vec<(String, String)> = Vec::new();
    for (norm_subject, positions) in &subtree_subjects {
        let existing = existing_dest_subjects
            .get(norm_subject)
            .copied()
            .unwrap_or(0);
        if existing == 0 {
            continue;
        }
        if positions.len() == 1 {
            let position = positions[0];
            let subject = src_vault.capsules[subtree[position]].subject.clone();
            title_rewrites.push((subject.clone(), assigned[position].new_id.clone()));
            warnings.push(format!(
                "Subject collision in destination for \"{subject}\": title links inside transferred pages now use the message id"
            ));
        } else {
            let subject = src_vault.capsules[subtree[positions[0]]].subject.clone();
            warnings.push(format!(
                "Subject collision in destination for \"{subject}\": multiple transferred pages share it; title links left ambiguous"
            ));
        }
    }

    let mut prepared: Vec<Capsule> = Vec::new();
    let mut links_rewritten = 0usize;
    let mut title_links_rewritten = 0usize;
    let mut references_rewritten = 0usize;
    for (position, &index) in subtree.iter().enumerate() {
        let mut capsule = src_vault.capsules[index].clone();
        let item = &assigned[position];
        capsule.message_id = item.new_id.clone();
        capsule.file_name = item.new_file.clone();
        capsule.parent_id = final_parents[position].clone();
        for (old_norm, new_id) in &remap_for_links {
            links_rewritten += links::rewrite_targets(&mut capsule.blocks, old_norm, new_id);
        }
        references_rewritten +=
            rewrite_capsule_reply_references(&mut capsule, &remap_for_links);
        for (subject, new_id) in &title_rewrites {
            title_links_rewritten +=
                links::rewrite_targets(&mut capsule.blocks, subject, new_id);
        }
        prepared.push(capsule);
    }

    for capsule in &prepared {
        let path = dest_dir.join(&capsule.file_name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                format!("Cannot create folder {}: {err}", parent.display())
            })?;
        }
        fs::write(&path, capsule.export_eml())
            .map_err(|err| format!("Cannot write {}: {err}", path.display()))?;
    }

    let mut source_files_removed = 0usize;
    let mut orphaned_source_links = 0usize;
    if mode == TransferMode::Move && !same_vault {
        orphaned_source_links =
            count_orphaned_source_links(&src_vault.capsules, &subtree, &subtree_set);
        if orphaned_source_links > 0 {
            warnings.push(format!(
                "{orphaned_source_links} link(s) in the source vault pointed at moved pages and now dangle (cross-vault links cannot be rewritten)"
            ));
        }
        for item in &assigned {
            let source_path = src_dir.join(&item.old_file);
            match fs::remove_file(&source_path) {
                Ok(()) => source_files_removed += 1,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(format!(
                        "Moved pages were copied to the destination, but removing {} failed: {err}",
                        source_path.display()
                    ));
                }
            }
        }
    }

    let pages: Vec<PageTransfer> = subtree
        .iter()
        .enumerate()
        .map(|(position, &index)| {
            let capsule = &src_vault.capsules[index];
            let item = &assigned[position];
            PageTransfer {
                subject: capsule.subject.clone(),
                old_message_id: item.old_id.clone(),
                new_message_id: item.new_id.clone(),
                old_file: item.old_file.clone(),
                new_file: item.new_file.clone(),
                final_parent: final_parents[position].clone(),
                renamed_id: item.renamed_id,
                renamed_file: item.renamed_file,
                had_canvas: capsule.page_canvas.is_some(),
            }
        })
        .collect();

    Ok(SubtreeReport {
        pages,
        id_remap,
        links_rewritten,
        title_links_rewritten,
        references_rewritten,
        orphaned_source_links,
        source_files_removed,
        warnings,
    })
}

// ── helpers ──────────────────────────────────────────────────────────────────

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn same_directory(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn find_page_index(capsules: &[Capsule], page_id: &str) -> Option<usize> {
    let wanted = page_id.trim();
    if wanted.is_empty() {
        return None;
    }
    if let Some(index) = capsules
        .iter()
        .position(|capsule| capsule.message_id.trim() == wanted)
    {
        return Some(index);
    }
    let norm = links::normalise(wanted);
    if let Some(index) = capsules
        .iter()
        .position(|capsule| links::normalise(&capsule.message_id) == norm)
    {
        return Some(index);
    }
    let wanted_file = wanted.replace('\\', "/");
    capsules.iter().position(|capsule| {
        capsule.file_name == wanted || capsule.file_name.replace('\\', "/") == wanted_file
    })
}

/// Pre-order (root first, then breadth-first children) list of the subtree
/// rooted at `root`. `PageTree` already breaks parent cycles; the `seen` set
/// and page cap keep the walk bounded even on a hand-edited vault.
fn collect_subtree(tree: &PageTree, root: usize) -> Result<Vec<usize>, String> {
    let mut order = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    let mut seen = HashSet::new();
    queue.push_back(root);
    seen.insert(root);
    while let Some(index) = queue.pop_front() {
        if order.len() >= MAX_SUBTREE_PAGES {
            return Err(format!(
                "Subtree exceeds {MAX_SUBTREE_PAGES} pages; refusing to transfer it"
            ));
        }
        order.push(index);
        for &child in tree.children_of(Some(index)) {
            if seen.insert(child) {
                queue.push_back(child);
            }
        }
    }
    Ok(order)
}

/// Validate a `/`-separated relative path and return its normalised form.
/// Rejects absolute paths, `..`, backslashes (Windows separator smuggling),
/// drive/ADS colons, NUL/control characters and components ending in a dot
/// or space.
fn validate_rel_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("empty name".to_string());
    }
    if raw.contains('\0') {
        return Err("NUL byte in name".to_string());
    }
    if raw.contains('\\') {
        return Err("backslash in name".to_string());
    }
    if raw.starts_with('/') {
        return Err("absolute path".to_string());
    }
    if raw.contains(':') {
        return Err("colon or drive prefix in name".to_string());
    }
    let mut parts: Vec<&str> = Vec::new();
    for component in raw.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return Err("parent-directory component".to_string());
        }
        if component.chars().any(|ch| ch.is_control()) {
            return Err("control character in name".to_string());
        }
        if component.ends_with('.') || component.ends_with(' ') {
            return Err("component ends with a dot or space".to_string());
        }
        parts.push(component);
    }
    if parts.is_empty() {
        return Err("no path components".to_string());
    }
    Ok(parts.join("/"))
}

/// Vault-relative path for a loaded capsule; falls back to a generated name
/// if a hand-edited `file_name` is not a safe relative path.
fn vault_rel_path(capsule: &Capsule, position: usize) -> String {
    let normalised = capsule.file_name.replace('\\', "/");
    match validate_rel_path(&normalised) {
        Ok(path) if path.to_ascii_lowercase().ends_with(".eml") => path,
        Ok(path) if !path.is_empty() && !path.contains('/') => format!("{path}.eml"),
        _ => format!("page_{}.eml", position + 1),
    }
}

fn vault_file_key(capsule: &Capsule) -> String {
    capsule
        .file_name
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_ascii_lowercase()
}

fn subject_counts(capsules: &[Capsule]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for capsule in capsules {
        let norm = links::normalise(&capsule.subject);
        if !norm.is_empty() {
            *map.entry(norm).or_insert(0) += 1;
        }
    }
    map
}

fn subject_counts_refs(capsules: &[&Capsule]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for capsule in capsules {
        let norm = links::normalise(&capsule.subject);
        if !norm.is_empty() {
            *map.entry(norm).or_insert(0) += 1;
        }
    }
    map
}

fn path_blocked(
    candidate: &str,
    taken: &HashSet<String>,
    vault_dir: Option<&Path>,
    fs_ignore: &HashSet<String>,
) -> bool {
    let low = candidate.to_ascii_lowercase();
    if taken.contains(&low) {
        return true;
    }
    if fs_ignore.contains(&low) {
        return false;
    }
    match vault_dir {
        Some(dir) => dir.join(candidate).exists(),
        None => false,
    }
}

/// Keep the desired relative path unless it is already taken (case-insensitive)
/// or exists in `vault_dir`; then append `_2`, `_3`, … to the stem in the same
/// folder. Returns the chosen path and whether it had to be renamed.
fn unique_rel_path(
    desired: &str,
    taken: &mut HashSet<String>,
    vault_dir: Option<&Path>,
    fs_ignore: &HashSet<String>,
) -> (String, bool) {
    let desired = desired.trim_start_matches('/').to_string();
    if !path_blocked(&desired, taken, vault_dir, fs_ignore) {
        taken.insert(desired.to_ascii_lowercase());
        return (desired, false);
    }
    let (folder, file_name) = match desired.rfind('/') {
        Some(pos) => (&desired[..pos + 1], &desired[pos + 1..]),
        None => ("", desired.as_str()),
    };
    let (stem, extension) = match file_name.rfind('.') {
        Some(pos) if pos > 0 => (&file_name[..pos], &file_name[pos..]),
        _ => (file_name, ""),
    };
    for counter in 2..=10_000u32 {
        let candidate = format!("{folder}{stem}_{counter}{extension}");
        if !path_blocked(&candidate, taken, vault_dir, fs_ignore) {
            taken.insert(candidate.to_ascii_lowercase());
            return (candidate, true);
        }
    }
    let candidate = format!("{folder}{stem}_{}{extension}", now_nanos());
    taken.insert(candidate.to_ascii_lowercase());
    (candidate, true)
}

fn fresh_message_id(used: &HashSet<String>, sequence: usize, seed: u128) -> String {
    for attempt in 0..10_000u32 {
        let candidate = format!(
            "<capsule-bundle-{seed:x}-{sequence}-{attempt}@vault.local>"
        );
        if !used.contains(&links::normalise(&candidate)) {
            return candidate;
        }
    }
    format!("<capsule-bundle-{:x}-{sequence}@vault.local>", now_nanos())
}

/// Rewrite `In-Reply-To` / `References` tokens after a message-id remap and
/// count each changed token.
fn rewrite_capsule_reply_references(
    capsule: &mut Capsule,
    remap: &HashMap<String, String>,
) -> usize {
    let mut changed = 0usize;
    if let Some(reply) = capsule.in_reply_to.clone() {
        if let Some(new_id) = remap.get(&links::normalise(&reply)) {
            if new_id != &reply {
                capsule.in_reply_to = Some(new_id.clone());
                changed += 1;
            }
        }
    }
    let refs: Vec<String> = capsule
        .references
        .iter()
        .map(|reference| {
            remap
                .get(&links::normalise(reference))
                .cloned()
                .unwrap_or_else(|| reference.clone())
        })
        .collect();
    for (old, new) in capsule.references.iter().zip(refs.iter()) {
        if old != new {
            changed += 1;
        }
    }
    capsule.references = refs;
    changed
}

/// Links remaining in the source vault that pointed at moved pages and no
/// longer resolve to any remaining source page.
fn count_orphaned_source_links(
    capsules: &[Capsule],
    subtree: &[usize],
    subtree_set: &HashSet<usize>,
) -> usize {
    let mut moved_ids: HashSet<String> = HashSet::new();
    let mut moved_subjects: HashSet<String> = HashSet::new();
    for &index in subtree {
        if let Some(capsule) = capsules.get(index) {
            moved_ids.insert(links::normalise(&capsule.message_id));
            let subject = links::normalise(&capsule.subject);
            if !subject.is_empty() {
                moved_subjects.insert(subject);
            }
        }
    }
    let mut remaining_ids: HashSet<String> = HashSet::new();
    let mut remaining_subjects: HashSet<String> = HashSet::new();
    for (index, capsule) in capsules.iter().enumerate() {
        if subtree_set.contains(&index) {
            continue;
        }
        remaining_ids.insert(links::normalise(&capsule.message_id));
        let subject = links::normalise(&capsule.subject);
        if !subject.is_empty() {
            remaining_subjects.insert(subject);
        }
    }
    let mut orphaned = 0usize;
    for (index, capsule) in capsules.iter().enumerate() {
        if subtree_set.contains(&index) {
            continue;
        }
        for target in links::page_targets(capsule) {
            let norm = links::normalise(&target);
            let pointed_at_moved = moved_ids.contains(&norm) || moved_subjects.contains(&norm);
            if pointed_at_moved
                && !remaining_ids.contains(&norm)
                && !remaining_subjects.contains(&norm)
            {
                orphaned += 1;
            }
        }
    }
    orphaned
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::assemble_eml;
    use serde_json::json;
    use std::io::Write as _;

    struct TempVault {
        path: PathBuf,
    }

    impl TempVault {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "capsuleos-c8-{tag}-{}-{}",
                std::process::id(),
                now_nanos()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn dir(&self) -> &Path {
            &self.path
        }

        fn write_page(&self, capsule: &Capsule) {
            let path = self.path.join(&capsule.file_name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, assemble_eml(capsule)).unwrap();
        }
    }

    impl Drop for TempVault {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn page(
        id: &str,
        subject: &str,
        parent: Option<&str>,
        file: &str,
        body: &str,
    ) -> Capsule {
        let mut capsule = Capsule::blank(
            id.to_string(),
            file.to_string(),
            subject.to_string(),
        );
        capsule.parent_id = parent.map(str::to_string);
        capsule.blocks = vec![json!({
            "id": "p1",
            "type": "paragraph",
            "data": { "text": body }
        })];
        capsule
    }

    fn para_text(capsule: &Capsule) -> String {
        capsule
            .blocks
            .iter()
            .filter_map(|block| {
                block
                    .get("data")
                    .and_then(|data| data.get("text"))
                    .and_then(|text| text.as_str())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &str)]) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn copy_subtree_across_vaults_keeps_children_links_and_canvas() {
        let src = TempVault::new("copy-src");
        let dst = TempVault::new("copy-dst");
        src.write_page(&page(
            "<root@v>",
            "Root",
            None,
            "root.eml",
            "Root body links [[Child]]",
        ));
        let mut child = page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "nested/child.eml",
            "Child links [[Grandchild]]",
        );
        child.page_canvas = Some(json!({
            "elements": [{ "id": "c1", "text": "canvas" }],
            "snap": true
        }));
        src.write_page(&child);
        src.write_page(&page(
            "<grand@v>",
            "Grandchild",
            Some("<child@v>"),
            "nested/grand.eml",
            "grand",
        ));
        src.write_page(&page(
            "<other@v>",
            "Other",
            None,
            "other.eml",
            "not copied",
        ));

        let report = copy_subtree(src.dir(), "<root@v>", dst.dir()).unwrap();
        assert_eq!(report.pages.len(), 3);
        assert!(report.id_remap.is_empty());
        assert_eq!(report.links_rewritten, 0);
        assert_eq!(report.title_links_rewritten, 0);
        assert_eq!(report.source_files_removed, 0);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);

        let dest_vault = Vault::load(dst.dir().to_path_buf());
        assert_eq!(dest_vault.capsules.len(), 3);
        let find = |subject: &str| {
            dest_vault
                .capsules
                .iter()
                .find(|capsule| capsule.subject == subject)
                .unwrap()
        };
        assert_eq!(find("Root").parent_id, None);
        assert_eq!(find("Root").file_name, "root.eml");
        assert_eq!(find("Child").parent_id.as_deref(), Some("<root@v>"));
        assert_eq!(find("Child").file_name, "nested/child.eml");
        assert_eq!(find("Child").page_canvas, child.page_canvas);
        assert_eq!(
            find("Grandchild").parent_id.as_deref(),
            Some("<child@v>")
        );
        assert_eq!(find("Grandchild").file_name, "nested/grand.eml");
        assert_eq!(para_text(find("Child")), "Child links [[Grandchild]]");
        assert_eq!(
            links::resolve("Grandchild", &dest_vault.capsules)
                .map(|index| dest_vault.capsules[index].subject.as_str()),
            Some("Grandchild")
        );

        // Source vault is untouched.
        let source_vault = Vault::load(src.dir().to_path_buf());
        assert_eq!(source_vault.capsules.len(), 4);
    }

    #[test]
    fn move_subtree_across_vaults_reroots_root_and_reports_orphans() {
        let src = TempVault::new("move-src");
        let dst = TempVault::new("move-dst");
        src.write_page(&page(
            "<outside@v>",
            "Outside",
            None,
            "outside.eml",
            "outside",
        ));
        let mut root = page(
            "<root@v>",
            "Root",
            Some("<outside@v>"),
            "tree/root.eml",
            "Root text",
        );
        root.page_canvas = Some(json!({ "elements": [], "view": { "x": 1 } }));
        src.write_page(&root);
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "tree/child.eml",
            "see [[Root]]",
        ));
        src.write_page(&page(
            "<other@v>",
            "Other",
            None,
            "other.eml",
            "mentions [[Root]] and [[<child@v>]]",
        ));

        let report = move_subtree(src.dir(), "<root@v>", dst.dir()).unwrap();
        assert_eq!(report.pages.len(), 2);
        assert!(report.id_remap.is_empty());
        assert_eq!(report.source_files_removed, 2);
        assert_eq!(report.orphaned_source_links, 2);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("dangle")),
            "{:?}",
            report.warnings
        );

        let src_after = Vault::load(src.dir().to_path_buf());
        let subjects: Vec<&str> = src_after
            .capsules
            .iter()
            .map(|capsule| capsule.subject.as_str())
            .collect();
        assert!(subjects.contains(&"Outside"));
        assert!(subjects.contains(&"Other"));
        assert!(!subjects.contains(&"Root"));
        assert!(!subjects.contains(&"Child"));

        let dest_vault = Vault::load(dst.dir().to_path_buf());
        assert_eq!(dest_vault.capsules.len(), 2);
        let root_dst = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Root")
            .unwrap();
        let child_dst = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Child")
            .unwrap();
        assert_eq!(root_dst.parent_id, None);
        assert_eq!(root_dst.file_name, "tree/root.eml");
        assert_eq!(root_dst.page_canvas, root.page_canvas);
        assert_eq!(root_dst.message_id, "<root@v>");
        assert_eq!(root_dst.message_id, report.pages[0].new_message_id);
        assert_eq!(
            child_dst.parent_id.as_deref(),
            Some(root_dst.message_id.as_str())
        );
        assert_eq!(
            links::resolve("Root", &dest_vault.capsules)
                .map(|index| dest_vault.capsules[index].subject.as_str()),
            Some("Root")
        );
    }

    #[test]
    fn copy_subtree_reassigns_colliding_ids_and_rewrites_id_links() {
        let src = TempVault::new("coll-src");
        let dst = TempVault::new("coll-dst");
        // Destination already holds a different page with the same id and path.
        dst.write_page(&page(
            "<root@v>",
            "Existing",
            None,
            "root.eml",
            "existing page",
        ));
        src.write_page(&page("<root@v>", "Root", None, "root.eml", "root"));
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "child.eml",
            "points at [[<root@v>]] and [[root@v]]",
        ));

        let report = copy_subtree(src.dir(), "<root@v>", dst.dir()).unwrap();
        assert_eq!(report.pages.len(), 2);
        assert_eq!(report.id_remap.len(), 1);
        let new_root_id = report.id_remap.get("<root@v>").unwrap().clone();
        assert_ne!(new_root_id, "<root@v>");
        let root_xfer = report
            .pages
            .iter()
            .find(|page| page.subject == "Root")
            .unwrap();
        assert!(root_xfer.renamed_id);
        assert!(root_xfer.renamed_file);
        assert_eq!(root_xfer.new_message_id, new_root_id);
        assert_eq!(root_xfer.new_file, "root_2.eml");
        assert_eq!(report.links_rewritten, 2);

        let dest_vault = Vault::load(dst.dir().to_path_buf());
        assert_eq!(dest_vault.capsules.len(), 3);
        let existing = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Existing")
            .unwrap();
        assert_eq!(existing.message_id, "<root@v>");
        assert_eq!(existing.file_name, "root.eml");
        assert_eq!(para_text(existing), "existing page");
        let copied_root = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Root")
            .unwrap();
        assert_eq!(copied_root.message_id, new_root_id);
        let copied_child = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Child")
            .unwrap();
        assert_eq!(
            copied_child.parent_id.as_deref(),
            Some(new_root_id.as_str())
        );
        let body = para_text(copied_child);
        assert!(body.contains(&format!("[[{new_root_id}]]")), "{body}");
        assert!(!body.contains("[[<root@v>]]"), "{body}");
        let target = links::spans(&body)[0].target.clone();
        let resolved = links::resolve(&target, &dest_vault.capsules).unwrap();
        assert_eq!(dest_vault.capsules[resolved].subject, "Root");
    }

    #[test]
    fn move_subtree_with_collision_rewrites_links_and_removes_source() {
        let src = TempVault::new("move-coll-src");
        let dst = TempVault::new("move-coll-dst");
        dst.write_page(&page(
            "<root@v>",
            "Existing",
            None,
            "old-root.eml",
            "existing",
        ));
        src.write_page(&page("<root@v>", "Root", None, "root.eml", "root"));
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "child.eml",
            "link [[<root@v>]]",
        ));

        let report = move_subtree(src.dir(), "<root@v>", dst.dir()).unwrap();
        assert_eq!(report.pages.len(), 2);
        assert_eq!(report.id_remap.len(), 1);
        let new_root_id = report.id_remap.get("<root@v>").unwrap().clone();
        assert_ne!(new_root_id, "<root@v>");
        assert_eq!(report.links_rewritten, 1);
        assert_eq!(report.source_files_removed, 2);

        assert_eq!(Vault::load(src.dir().to_path_buf()).capsules.len(), 0);
        let dest_vault = Vault::load(dst.dir().to_path_buf());
        assert_eq!(dest_vault.capsules.len(), 3);
        let existing = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Existing")
            .unwrap();
        assert_eq!(existing.message_id, "<root@v>");
        assert_eq!(existing.file_name, "old-root.eml");
        let copied_root = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Root")
            .unwrap();
        assert_eq!(copied_root.message_id, new_root_id);
        assert_eq!(copied_root.file_name, "root.eml");
        let child = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Child")
            .unwrap();
        assert_eq!(child.parent_id.as_deref(), Some(new_root_id.as_str()));
        assert_eq!(para_text(child), format!("link [[{new_root_id}]]"));
    }

    #[test]
    fn copy_subtree_within_same_vault_duplicates_without_overwriting_originals() {
        let vault = TempVault::new("same-copy");
        vault.write_page(&page("<root@v>", "Root", None, "root.eml", "root"));
        vault.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "child.eml",
            "child links [[Root]]",
        ));

        let report = copy_subtree(vault.dir(), "<root@v>", vault.dir()).unwrap();
        assert_eq!(report.pages.len(), 2);
        assert_eq!(report.id_remap.len(), 2);
        assert!(report
            .pages
            .iter()
            .all(|page| page.renamed_id && page.renamed_file));
        // Duplicate lands next to the original: `[[Root]]` inside the copy was
        // rewritten to an explicit id link to the copied root.
        assert_eq!(report.title_links_rewritten, 1);

        let loaded = Vault::load(vault.dir().to_path_buf());
        assert_eq!(loaded.capsules.len(), 4);
        let original_root = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == "<root@v>")
            .unwrap();
        assert_eq!(original_root.subject, "Root");
        assert_eq!(original_root.file_name, "root.eml");
        assert_eq!(original_root.parent_id, None);
        let original_child = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == "<child@v>")
            .unwrap();
        assert_eq!(para_text(original_child), "child links [[Root]]");
        let copied_child = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Child" && capsule.message_id != "<child@v>")
            .unwrap();
        assert_ne!(copied_child.file_name, "child.eml");
        assert_ne!(
            copied_child.parent_id.as_deref(),
            Some("<root@v>")
        );
        let copied_root = loaded
            .capsules
            .iter()
            .find(|capsule| {
                Some(capsule.message_id.as_str()) == copied_child.parent_id.as_deref()
            })
            .unwrap();
        assert_eq!(copied_root.subject, "Root");
        assert_ne!(copied_root.message_id, "<root@v>");
        assert_ne!(copied_root.file_name, "root.eml");
        let body = para_text(copied_child);
        assert!(
            body.contains(&format!("[[{}]]", copied_root.message_id)),
            "{body}"
        );
    }

    #[test]
    fn move_subtree_within_same_vault_reroots_in_place() {
        let vault = TempVault::new("same-move");
        vault.write_page(&page(
            "<outside@v>",
            "Outside",
            None,
            "outside.eml",
            "outside",
        ));
        vault.write_page(&page(
            "<root@v>",
            "Root",
            Some("<outside@v>"),
            "root.eml",
            "root",
        ));
        vault.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "child.eml",
            "child",
        ));

        let report = move_subtree(vault.dir(), "<root@v>", vault.dir()).unwrap();
        assert_eq!(report.pages.len(), 2);
        assert!(report.id_remap.is_empty());
        assert_eq!(report.source_files_removed, 0);
        assert_eq!(report.orphaned_source_links, 0);
        assert!(report
            .pages
            .iter()
            .all(|page| !page.renamed_id && !page.renamed_file));

        let loaded = Vault::load(vault.dir().to_path_buf());
        assert_eq!(loaded.capsules.len(), 3);
        let root = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Root")
            .unwrap();
        let child = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Child")
            .unwrap();
        assert_eq!(root.parent_id, None);
        assert_eq!(root.file_name, "root.eml");
        assert_eq!(child.parent_id.as_deref(), Some("<root@v>"));
        assert!(loaded
            .capsules
            .iter()
            .any(|capsule| capsule.subject == "Outside"));
    }

    #[test]
    fn copy_subtree_rewrites_ambiguous_title_links_to_ids() {
        let src = TempVault::new("amb-src");
        let dst = TempVault::new("amb-dst");
        dst.write_page(&page(
            "<existing@v>",
            "Child",
            None,
            "existing.eml",
            "existing child",
        ));
        src.write_page(&page(
            "<root@v>",
            "Root",
            None,
            "root.eml",
            "see [[Child]]",
        ));
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "child.eml",
            "child",
        ));

        let report = copy_subtree(src.dir(), "<root@v>", dst.dir()).unwrap();
        assert_eq!(report.title_links_rewritten, 1);
        assert_eq!(report.links_rewritten, 0);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Subject collision")),
            "{:?}",
            report.warnings
        );

        let dest_vault = Vault::load(dst.dir().to_path_buf());
        let copied_root = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Root")
            .unwrap();
        let body = para_text(copied_root);
        assert_eq!(body, "see [[<child@v>]]");
        let target = links::spans(&body)[0].target.clone();
        let resolved = links::resolve(&target, &dest_vault.capsules).unwrap();
        assert_eq!(dest_vault.capsules[resolved].message_id, "<child@v>");
        assert_eq!(dest_vault.capsules[resolved].subject, "Child");
        // The destination's pre-existing page is untouched.
        let existing = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == "<existing@v>")
            .unwrap();
        assert_eq!(para_text(existing), "existing child");
    }

    #[test]
    fn export_import_round_trip_preserves_hierarchy_body_and_canvas() {
        let src = TempVault::new("rt-src");
        let dst = TempVault::new("rt-dst");
        let zip_dir = TempVault::new("rt-zip");
        let zip_path = zip_dir.dir().join("pages.zip");

        let mut root = page(
            "<root@v>",
            "Root",
            None,
            "root.eml",
            "Root body [[Child]]",
        );
        root.page_canvas = Some(json!({
            "elements": [{ "id": "e1", "text": "diagram" }],
            "snap": true
        }));
        root.tags = vec!["alpha".to_string()];
        src.write_page(&root);
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "folder/child.eml",
            "Child body [[Grandchild]]",
        ));
        src.write_page(&page(
            "<grand@v>",
            "Grandchild",
            Some("<child@v>"),
            "folder/grand.eml",
            "Grand body",
        ));
        src.write_page(&page(
            "<unrelated@v>",
            "Unrelated",
            None,
            "unrelated.eml",
            "not in bundle",
        ));

        let export = export_bundle(src.dir(), "<root@v>", &zip_path).unwrap();
        assert_eq!(export.pages, 3);
        assert_eq!(export.with_canvas, 1);
        assert!(export.zip_bytes > 0);
        assert!(export.entries.iter().any(|entry| entry == "root.eml"));
        assert!(export
            .entries
            .iter()
            .any(|entry| entry == "folder/child.eml"));
        assert!(export
            .entries
            .iter()
            .any(|entry| entry == BUNDLE_MANIFEST));

        let import = import_bundle(&zip_path, dst.dir()).unwrap();
        assert_eq!(import.pages_imported, 3);
        assert_eq!(import.pages_with_canvas, 1);
        assert_eq!(import.pages.len(), 3);
        assert_eq!(import.renamed_ids, 0);
        assert_eq!(import.renamed_files, 0);
        assert!(import.id_remap.is_empty());
        assert_eq!(import.links_rewritten, 0);
        assert!(import
            .skipped_entries
            .iter()
            .any(|entry| entry == BUNDLE_MANIFEST));

        let dest_vault = Vault::load(dst.dir().to_path_buf());
        assert_eq!(dest_vault.capsules.len(), 3);
        assert!(!dest_vault
            .capsules
            .iter()
            .any(|capsule| capsule.subject == "Unrelated"));
        let find = |subject: &str| {
            dest_vault
                .capsules
                .iter()
                .find(|capsule| capsule.subject == subject)
                .unwrap()
        };
        let root_dst = find("Root");
        let child_dst = find("Child");
        let grand_dst = find("Grandchild");
        assert_eq!(root_dst.message_id, "<root@v>");
        assert_eq!(root_dst.parent_id, None);
        assert_eq!(root_dst.file_name, "root.eml");
        assert_eq!(root_dst.page_canvas, root.page_canvas);
        assert_eq!(root_dst.tags, vec!["alpha".to_string()]);
        assert_eq!(para_text(root_dst), "Root body [[Child]]");
        assert_eq!(child_dst.parent_id.as_deref(), Some("<root@v>"));
        assert_eq!(child_dst.file_name, "folder/child.eml");
        assert_eq!(para_text(child_dst), "Child body [[Grandchild]]");
        assert_eq!(
            grand_dst.parent_id.as_deref(),
            Some("<child@v>")
        );
        assert_eq!(grand_dst.file_name, "folder/grand.eml");
        assert_eq!(para_text(grand_dst), "Grand body");
        assert_eq!(
            links::resolve("Grandchild", &dest_vault.capsules)
                .map(|index| dest_vault.capsules[index].message_id.as_str()),
            Some("<grand@v>")
        );
    }

    #[test]
    fn import_bundle_twice_reassigns_ids_and_files_and_rewrites_id_links() {
        let src = TempVault::new("imp2-src");
        let dst = TempVault::new("imp2-dst");
        let zip_dir = TempVault::new("imp2-zip");
        let zip_path = zip_dir.dir().join("bundle.zip");
        src.write_page(&page("<root@v>", "Root", None, "root.eml", "root"));
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<root@v>"),
            "child.eml",
            "link [[<root@v>]]",
        ));
        export_bundle(src.dir(), "<root@v>", &zip_path).unwrap();

        let first = import_bundle(&zip_path, dst.dir()).unwrap();
        assert_eq!(first.pages_imported, 2);
        assert_eq!(first.renamed_ids, 0);

        let second = import_bundle(&zip_path, dst.dir()).unwrap();
        assert_eq!(second.pages_imported, 2);
        assert_eq!(second.renamed_ids, 2);
        assert_eq!(second.renamed_files, 2);
        assert_eq!(second.id_remap.len(), 2);
        let new_root_id = second.id_remap.get("<root@v>").unwrap().clone();
        let new_child_id = second.id_remap.get("<child@v>").unwrap().clone();
        assert_eq!(second.links_rewritten, 1);

        let loaded = Vault::load(dst.dir().to_path_buf());
        assert_eq!(loaded.capsules.len(), 4);
        let second_root = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == new_root_id)
            .unwrap();
        assert_eq!(second_root.subject, "Root");
        assert_eq!(second_root.file_name, "root_2.eml");
        let second_child = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == new_child_id)
            .unwrap();
        assert_eq!(
            second_child.parent_id.as_deref(),
            Some(new_root_id.as_str())
        );
        assert_eq!(
            para_text(second_child),
            format!("link [[{new_root_id}]]")
        );
        // The first import stays untouched.
        let first_child = loaded
            .capsules
            .iter()
            .find(|capsule| capsule.message_id == "<child@v>")
            .unwrap();
        assert_eq!(para_text(first_child), "link [[<root@v>]]");
        assert_eq!(first_child.parent_id.as_deref(), Some("<root@v>"));
    }

    #[test]
    fn import_rejects_zip_slip_and_absolute_entry_names() {
        let zip_dir = TempVault::new("slip-zip");
        let target = TempVault::new("slip-target");
        let bad_eml = assemble_eml(&page(
            "<evil@v>",
            "Evil",
            None,
            "evil.eml",
            "evil",
        ));
        let names = [
            "../evil.eml",
            "nested/../../evil.eml",
            "/evil.eml",
            "..\\evil.eml",
            "C:/evil.eml",
        ];
        for (index, name) in names.iter().enumerate() {
            let zip_path = zip_dir.dir().join(format!("bad-{index}.zip"));
            write_test_zip(&zip_path, &[(name, bad_eml.as_str())]);
            let err = import_bundle(&zip_path, target.dir()).unwrap_err();
            assert!(
                err.contains("Unsafe zip entry name"),
                "{name} -> {err}"
            );
        }
        assert!(!zip_dir.dir().parent().unwrap().join("evil.eml").exists());
        assert!(!target.dir().parent().unwrap().join("evil.eml").exists());
        assert!(Vault::load(target.dir().to_path_buf())
            .capsules
            .is_empty());
    }

    #[test]
    fn import_rejects_malformed_zip_and_bad_pages_without_writing() {
        let work = TempVault::new("bad-zip");
        let target = TempVault::new("bad-target");
        let garbage = work.dir().join("garbage.zip");
        fs::write(&garbage, b"this is definitely not a zip archive").unwrap();
        let err = import_bundle(&garbage, target.dir()).unwrap_err();
        assert!(err.contains("Not a valid zip bundle"), "{err}");
        assert!(import_bundle(work.dir().join("missing.zip"), target.dir()).is_err());

        let not_capsule = work.dir().join("not-capsule.zip");
        write_test_zip(
            &not_capsule,
            &[(
                "nested/broken.eml",
                "From: a@b\r\nSubject: plain\r\n\r\nhello",
            )],
        );
        let err = import_bundle(&not_capsule, target.dir()).unwrap_err();
        assert!(err.contains("not a CapsuleCraft page"), "{err}");

        let empty_bundle = work.dir().join("empty.zip");
        write_test_zip(&empty_bundle, &[("readme.txt", "nothing here")]);
        let err = import_bundle(&empty_bundle, target.dir()).unwrap_err();
        assert!(err.contains("no CapsuleCraft"), "{err}");
        assert!(Vault::load(target.dir().to_path_buf())
            .capsules
            .is_empty());
    }

    #[test]
    fn move_and_copy_guard_missing_source_and_missing_page() {
        let work = TempVault::new("guard");
        let dest = TempVault::new("guard-dest");
        let missing = work.dir().join("does-not-exist");
        let err = copy_subtree(&missing, "<x@v>", dest.dir()).unwrap_err();
        assert!(err.contains("Source vault folder not found"), "{err}");

        let src = TempVault::new("guard-src");
        src.write_page(&page("<a@v>", "Alpha", None, "a.eml", "a"));
        let err = move_subtree(src.dir(), "<missing@v>", dest.dir()).unwrap_err();
        assert!(err.contains("Page not found"), "{err}");

        let blocker = work.dir().join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let err = copy_subtree(src.dir(), "<a@v>", &blocker).unwrap_err();
        assert!(err.contains("Cannot create destination vault"), "{err}");
        assert!(export_bundle(src.dir(), "<missing@v>", work.dir().join("x.zip")).is_err());
    }

    #[test]
    fn subtree_operations_terminate_on_parent_cycles() {
        let src = TempVault::new("cycle-src");
        let dst = TempVault::new("cycle-dst");
        src.write_page(&page("<a@v>", "A", Some("<b@v>"), "a.eml", "a"));
        src.write_page(&page("<b@v>", "B", Some("<a@v>"), "b.eml", "b"));
        src.write_page(&page(
            "<child@v>",
            "Child",
            Some("<a@v>"),
            "child.eml",
            "child",
        ));

        let report = copy_subtree(src.dir(), "<a@v>", dst.dir()).unwrap();
        let subjects: Vec<&str> = report
            .pages
            .iter()
            .map(|page| page.subject.as_str())
            .collect();
        assert!(subjects.contains(&"A"));
        assert!(subjects.contains(&"Child"));
        assert!(!subjects.contains(&"B"));
        assert_eq!(report.pages.len(), 2);

        let dest_vault = Vault::load(dst.dir().to_path_buf());
        assert_eq!(dest_vault.capsules.len(), 2);
        let child = dest_vault
            .capsules
            .iter()
            .find(|capsule| capsule.subject == "Child")
            .unwrap();
        assert_eq!(child.parent_id.as_deref(), Some("<a@v>"));
    }
}
