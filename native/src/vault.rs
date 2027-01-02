//! Vault folder scanning, `.eml` persistence and the page tree.

use crate::capture;
use crate::crypto;
use crate::mime::{assemble_eml, parse_eml, Capsule};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Vault {
    pub dir: PathBuf,
    pub capsules: Vec<Capsule>,
    pub load_errors: Vec<String>,
}

fn collect_vault_eml_files(dir: &Path, base_dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // Skip hidden folders (.git, .capsule_backup, etc.) and build caches
            if name.starts_with('.')
                || name == "node_modules"
                || name == "target"
                || name == "build"
            {
                continue;
            }
            collect_vault_eml_files(&path, base_dir, out);
        } else if path.is_file() {
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("eml"))
                .unwrap_or(false)
            {
                let rel_path = path
                    .strip_prefix(base_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((path, rel_path));
            }
        }
    }
}

/// Normalize a vault-relative page folder (`"Templates"`, `"Templates/weekly"`).
/// Blank or `.`-only input is `None` (vault root). `..`, drive prefixes and
/// absolute paths are rejected: a page folder must stay inside the vault.
fn normalize_page_folder(folder: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = folder.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let normalized = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        let part = part.trim();
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err("Page folder may not contain '..'".to_string());
        }
        if part.contains(':') {
            return Err("Page folder may not contain a drive prefix".to_string());
        }
        parts.push(part);
    }
    if parts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(parts.join("/")))
    }
}

/// Vault-relative `file_name` for a page in `folder` (already normalized).
fn join_page_folder(folder: &Option<String>, file_name: &str) -> String {
    match folder {
        Some(folder) => format!("{folder}/{file_name}"),
        None => file_name.to_string(),
    }
}

impl Vault {
    pub fn load(dir: PathBuf) -> Self {
        let mut vault = Self {
            dir,
            capsules: Vec::new(),
            load_errors: Vec::new(),
        };
        vault.reload();
        vault
    }

    pub fn reload(&mut self) {
        self.capsules.clear();
        self.load_errors.clear();

        if let Err(err) = fs::create_dir_all(&self.dir) {
            self.load_errors.push(format!(
                "Cannot create vault folder {}: {err}",
                self.dir.display()
            ));
            return;
        }

        let mut files: Vec<(PathBuf, String)> = Vec::new();
        collect_vault_eml_files(&self.dir, &self.dir, &mut files);
        files.sort_by(|a, b| a.1.cmp(&b.1));

        for (path, rel_name) in files {
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    self.load_errors.push(format!("{rel_name}: {err}"));
                    continue;
                }
            };
            let raw = String::from_utf8_lossy(&bytes);
            let modified = fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            let mut capsule = parse_eml(&raw, &rel_name, modified);
            capsule.file_name = rel_name.clone();
            if let Some(note) = &capsule.parse_note {
                self.load_errors.push(format!("{rel_name}: {note}"));
            }
            self.capsules.push(capsule);
        }
    }

    pub fn save(&self, index: usize) -> Result<(), String> {
        let capsule = self
            .capsules
            .get(index)
            .ok_or_else(|| "No page selected".to_string())?;
        if !capsule.native {
            return Err("This .eml is read-only in the native prototype".to_string());
        }
        let raw = assemble_eml(capsule);
        let path = self.dir.join(&capsule.file_name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("Cannot create dir: {err}"))?;
        }
        // Small files: a direct write is acceptable for the prototype. The web
        // app remains the atomic-write path used in production.
        fs::write(&path, raw).map_err(|err| format!("Save failed: {err}"))
    }

    pub fn create_page(&mut self, parent: Option<String>) -> Result<usize, String> {
        self.create_page_in_folder(parent, None)
    }

    /// Create a blank page inside a vault-relative `folder` (for example
    /// `"Templates"`), creating the folder on save. `None` or a blank folder is
    /// identical to [`Vault::create_page`]: the page lands in the vault root.
    /// `..`, drive prefixes and absolute paths are dropped/rejected so a page
    /// can never be written outside the vault.
    pub fn create_page_in_folder(
        &mut self,
        parent: Option<String>,
        folder: Option<&str>,
    ) -> Result<usize, String> {
        let folder = normalize_page_folder(folder)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| format!("Clock error: {err}"))?;
        let stamp = now.as_nanos();
        let suffix = format!("{:x}", stamp & 0xfffff);

        let mut file_name = format!("capsule_native_{suffix}.eml");
        let mut counter = 1;
        while self
            .dir
            .join(join_page_folder(&folder, &file_name))
            .exists()
            || self
                .capsules
                .iter()
                .any(|capsule| capsule.file_name == join_page_folder(&folder, &file_name))
        {
            file_name = format!("capsule_native_{suffix}_{counter}.eml");
            counter += 1;
        }
        let file_name = join_page_folder(&folder, &file_name);
        let message_id = format!(
            "<capsule-native-{suffix}-{stamp}-{}@vault.local>",
            self.capsules.len()
        );

        let parent_capsule = parent
            .as_ref()
            .and_then(|id| self.capsules.iter().find(|c| &c.message_id == id));
        let mut capsule = Capsule::blank(message_id, file_name, "Untitled".to_string());
        capsule.parent_id = parent.clone();
        if let Some(parent_capsule) = parent_capsule {
            capsule.tags = parent_capsule.tags.clone();
        }

        self.capsules.push(capsule);
        let index = self.capsules.len() - 1;
        self.save(index)?;
        Ok(index)
    }

    /// Remove the page at `index` from the vault and delete its `.eml` file
    /// from disk. A missing file counts as removed; indices after `index`
    /// shift down. Used for disposable saved-view pages (ordinary page
    /// deletion in the UI still goes through the OS trash first).
    pub fn remove_page(&mut self, index: usize) -> Result<(), String> {
        let capsule = self
            .capsules
            .get(index)
            .ok_or_else(|| "No page selected".to_string())?;
        let path = self.dir.join(&capsule.file_name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("Delete failed: {err}")),
        }
        self.capsules.remove(index);
        Ok(())
    }

    pub fn reparent_page(
        &mut self,
        index: usize,
        new_parent_id: Option<String>,
    ) -> Result<(), String> {
        if index >= self.capsules.len() {
            return Err("Invalid page index".to_string());
        }

        // Cycle check: verify new_parent_id is not the page itself and not a descendant of the page
        if let Some(target_id) = new_parent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let this_id = &self.capsules[index].message_id;
            if target_id == this_id {
                return Err("Cannot reparent page to itself".to_string());
            }

            let tree = PageTree::build(&self.capsules);
            if let Some(target_idx) = self.capsules.iter().position(|c| c.message_id == target_id) {
                if tree.is_descendant_of(target_idx, index) {
                    return Err(
                        "Cannot reparent page inside its own subtree (cycle detected)".to_string(),
                    );
                }
            }
        }

        let capsule = &mut self.capsules[index];
        capsule.parent_id = new_parent_id.filter(|s| !s.trim().is_empty());
        self.save(index)?;
        Ok(())
    }

    pub fn selected_root(&self) -> Option<usize> {
        PageTree::build(&self.capsules).roots().first().copied()
    }
}

/// A locked (encrypted) page found inside a vault folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedPage {
    pub file_name: String,
    pub size: u64,
    pub modified: i64,
}

fn is_locked_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".eml.asc") || lower.ends_with(".asc")
}

fn collect_locked_files(dir: &Path, base_dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // Skip hidden folders (.git, .capsule_backup, etc.) and build caches
            if name.starts_with('.')
                || name == "node_modules"
                || name == "target"
                || name == "build"
            {
                continue;
            }
            collect_locked_files(&path, base_dir, out);
        } else if path.is_file() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if is_locked_file_name(name) {
                let rel_path = path
                    .strip_prefix(base_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((path, rel_path));
            }
        }
    }
}

/// Recursively list encrypted pages (`.eml.asc` / `.asc`) in a vault folder.
/// Hidden folders and build caches are skipped, mirroring `.eml` discovery.
/// Results are sorted by vault-relative `file_name` (forward slashes).
pub fn scan_locked_pages(vault_dir: &Path) -> Vec<LockedPage> {
    let mut files = Vec::new();
    collect_locked_files(vault_dir, vault_dir, &mut files);
    let mut pages: Vec<LockedPage> = files
        .into_iter()
        .map(|(path, file_name)| {
            let meta = fs::metadata(&path).ok();
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            LockedPage {
                file_name,
                size,
                modified,
            }
        })
        .collect();
    pages.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    pages
}

const MAX_UNIQUE_ATTEMPTS: u32 = 10_000;

fn unique_name_in_vault(vault_dir: &Path, desired: &str, tails: &[&str]) -> String {
    let desired = desired.replace('\\', "/");
    if !vault_dir.join(&desired).exists() {
        return desired;
    }
    let (dir_prefix, base_name) = match desired.rsplit_once('/') {
        Some((dir, name)) => (format!("{dir}/"), name.to_string()),
        None => (String::new(), desired.clone()),
    };
    let lower = base_name.to_ascii_lowercase();
    let (stem, tail) = tails
        .iter()
        .find_map(|tail| {
            lower.ends_with(tail).then(|| {
                let cut = base_name.len() - tail.len();
                (base_name[..cut].to_string(), base_name[cut..].to_string())
            })
        })
        .unwrap_or_else(|| (base_name.clone(), String::new()));
    let mut counter = 2u32;
    while counter < MAX_UNIQUE_ATTEMPTS {
        let candidate = format!("{dir_prefix}{stem}-{counter}{tail}");
        if !vault_dir.join(&candidate).exists() {
            return candidate;
        }
        counter += 1;
    }
    format!("{dir_prefix}{stem}-{MAX_UNIQUE_ATTEMPTS}{tail}")
}

/// Unique vault-relative name for a decrypted `.eml`: inserts `-2`, `-3`, …
/// before `.eml` when the desired name is already taken.
pub fn unique_plain_name(vault_dir: &Path, desired: &str) -> String {
    unique_name_in_vault(vault_dir, desired, &[".eml"])
}

/// Unique vault-relative name for a locked page: inserts `-2`, `-3`, … before
/// `.eml.asc` (or `.asc`) when the desired name is already taken.
pub fn unique_locked_name(vault_dir: &Path, desired: &str) -> String {
    unique_name_in_vault(vault_dir, desired, &[".eml.asc", ".asc"])
}

fn normalize_relative_vault_name(file_name: &str) -> Result<String, String> {
    let normalized = file_name.trim().replace('\\', "/");
    if normalized.is_empty() {
        return Err("Empty file name".to_string());
    }
    if Path::new(&normalized).is_absolute() {
        return Err("File name must be relative to the vault".to_string());
    }
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err("File name may not contain '..'".to_string());
        }
        if part.contains(':') {
            return Err("File name may not contain a drive prefix".to_string());
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err("Empty file name".to_string());
    }
    Ok(parts.join("/"))
}

/// Encrypt one open vault page into its unique `.asc` sibling and only then
/// remove the plaintext `.eml`. The input bytes are read straight from disk
/// (never reassembled from a Capsule), the armored output is proven to
/// decrypt back byte-for-byte (`crypto::seal_and_verify`), and any failure
/// leaves the vault untouched. If input name already ends in `.asc`, it is
/// rejected. Returns the vault-relative name of the written encrypted file.
pub fn lock_page_file(
    vault_dir: &Path,
    file_name: &str,
    passphrase: &str,
) -> Result<String, String> {
    let rel = normalize_relative_vault_name(file_name)?;
    if rel.to_ascii_lowercase().ends_with(".asc") {
        return Err("File is already locked (.asc)".to_string());
    }
    let source = vault_dir.join(&rel);
    let plain =
        fs::read(&source).map_err(|err| format!("Cannot read {}: {err}", source.display()))?;
    let armored = crypto::seal_and_verify(&plain, passphrase).map_err(|err| err.to_string())?;
    let desired = capture::locked_name(&rel);
    let target_rel = unique_locked_name(vault_dir, &desired);
    let target = vault_dir.join(&target_rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("Cannot create dir: {err}"))?;
    }
    if let Err(err) = fs::write(&target, armored) {
        let _ = fs::remove_file(&target);
        return Err(format!("Write failed: {err}"));
    }
    if let Err(err) = fs::remove_file(&source) {
        let _ = fs::remove_file(&target);
        return Err(format!("Remove failed: {err}"));
    }
    Ok(target_rel)
}

/// Decrypt an armored page into the vault under a unique `.eml` name.
/// On a wrong passphrase / corrupted input the source is left untouched and an
/// error is returned. The source file is deleted only when it lies inside
/// `vault_dir` (canonicalized `starts_with` check); files picked from outside
/// the vault stay where they are. Returns the vault-relative name written.
pub fn unlock_page_file(
    vault_dir: &Path,
    source: &Path,
    passphrase: &str,
) -> Result<String, String> {
    let text = fs::read_to_string(source)
        .map_err(|err| format!("Cannot read {}: {err}", source.display()))?;
    let plain = crypto::decrypt_from_armored(&text, passphrase).map_err(|err| err.to_string())?;
    let source_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Source has no file name".to_string())?;
    let desired = capture::unlocked_name(source_name);
    let target_rel = unique_plain_name(vault_dir, &desired);
    let target = vault_dir.join(&target_rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("Cannot create dir: {err}"))?;
    }
    if let Err(err) = fs::write(&target, &plain) {
        let _ = fs::remove_file(&target);
        return Err(format!("Write failed: {err}"));
    }
    let canon_source = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let canon_vault = fs::canonicalize(vault_dir).unwrap_or_else(|_| vault_dir.to_path_buf());
    if canon_source.starts_with(&canon_vault) {
        let _ = fs::remove_file(source);
    }
    Ok(target_rel)
}

/// Lock every page in `file_names` inside `vault_dir`. Returns the source
/// names that were locked and a list of `(name, error)` failures; partial
/// success is allowed. An empty passphrase fails every entry without touching
/// any file.
pub fn lock_all_pages(
    vault_dir: &Path,
    file_names: &[String],
    passphrase: &str,
) -> (Vec<String>, Vec<(String, String)>) {
    let mut locked = Vec::new();
    let mut errors = Vec::new();
    if passphrase.is_empty() {
        for name in file_names {
            errors.push((name.clone(), "empty passphrase".to_string()));
        }
        return (locked, errors);
    }
    for name in file_names {
        match lock_page_file(vault_dir, name, passphrase) {
            Ok(_) => locked.push(name.clone()),
            Err(err) => errors.push((name.clone(), err)),
        }
    }
    (locked, errors)
}

/// Android's app-private data dir, handed over by `android_main` before any
/// UI exists. Desktop targets never touch it.
static ANDROID_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_android_data_dir(dir: PathBuf) {
    let _ = ANDROID_DATA_DIR.set(dir);
}

pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = ANDROID_DATA_DIR.get() {
        return dir.join("capsulecraft");
    }
    resolve_data_dir(
        std::env::var("CAPSULECRAFT_DATA_DIR").ok(),
        std::env::var("APPDATA").ok(),
        std::env::var("XDG_DATA_HOME").ok(),
        std::env::var("HOME").ok(),
    )
}

/// The data root resolution, parameterized so tests never touch the process
/// environment. Priority: explicit override → Windows APPDATA → XDG_DATA_HOME
/// → HOME (platform layout) → absolute temp dir (never a CWD-relative path).
fn resolve_data_dir(
    override_dir: Option<String>,
    appdata: Option<String>,
    xdg_data_home: Option<String>,
    home: Option<String>,
) -> PathBuf {
    if let Some(dir) = override_dir.filter(|d| !d.trim().is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(appdata) = appdata {
        return PathBuf::from(appdata).join("com.capsuleos.app");
    }
    if let Some(data_home) = xdg_data_home {
        return PathBuf::from(data_home).join("com.capsuleos.app");
    }
    if let Some(home) = home {
        #[cfg(target_os = "macos")]
        {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("com.capsuleos.app");
        }
        #[cfg(not(target_os = "macos"))]
        {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("com.capsuleos.app");
        }
    }
    // No APPDATA / XDG_DATA_HOME / HOME at all (exotic launchers, stripped
    // containers). The old last resort was a RELATIVE path, which silently
    // resolved against the process CWD — an AppImage started from different
    // folders wrote the OCR model to a different, arbitrary location and
    // never found it again on the next launch. An absolute temp dir is the
    // only honest answer; the env override above is the real escape hatch.
    std::env::temp_dir().join("com.capsuleos.app")
}

pub fn active_vault_file() -> PathBuf {
    app_data_dir().join("active-vault.txt")
}

pub fn get_active_vault_dir() -> PathBuf {
    let file = active_vault_file();
    if let Ok(content) = fs::read_to_string(&file) {
        let trimmed = content.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.exists() {
                return path;
            }
        }
    }
    default_vault_dir()
}

pub fn set_active_vault_dir(dir: &std::path::Path) {
    let app_dir = app_data_dir();
    let _ = fs::create_dir_all(&app_dir);
    let _ = fs::write(active_vault_file(), format!("{}\n", dir.display()));
    add_recent_vault(dir);
}

pub fn recent_vaults_file() -> PathBuf {
    app_data_dir().join("recent-vaults.json")
}

pub fn get_recent_vaults() -> Vec<PathBuf> {
    let file = recent_vaults_file();
    if let Ok(content) = fs::read_to_string(&file) {
        if let Ok(paths) = serde_json::from_str::<Vec<String>>(&content) {
            return paths
                .into_iter()
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .collect();
        }
    }
    vec![default_vault_dir()]
}

pub fn add_recent_vault(dir: &std::path::Path) {
    let mut list = get_recent_vaults();
    list.retain(|p| p != dir);
    list.insert(0, dir.to_path_buf());
    list.truncate(10);

    let strings: Vec<String> = list
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    if let Ok(json) = serde_json::to_string_pretty(&strings) {
        let _ = fs::create_dir_all(app_data_dir());
        let _ = fs::write(recent_vaults_file(), json);
    }
}

/// Auto-diverts project roots into a dedicated `.capsule` sub-folder
/// to keep project codebases clean and isolated.
pub fn resolve_vault_path(candidate: PathBuf) -> PathBuf {
    if candidate.file_name().map_or(false, |n| n == ".capsule") {
        return candidate;
    }
    let sub = candidate.join(".capsule");
    if sub.is_dir() {
        return sub;
    }
    if is_project_root(&candidate) {
        return sub;
    }
    candidate
}

/// Check if directory looks like a software project root.
pub fn is_project_root(path: &std::path::Path) -> bool {
    path.join(".git").exists()
        || path.join("Cargo.toml").exists()
        || path.join("package.json").exists()
        || path.join("pyproject.toml").exists()
        || path.join("go.mod").exists()
        || path.join(".capsule").exists()
}

/// Check if a vault directory is a project-bound `.capsule` vault.
pub fn is_project_vault(path: &std::path::Path) -> bool {
    path.file_name().map_or(false, |n| n == ".capsule")
}

/// Get display name and project badge for a vault folder.
pub fn get_vault_display_info(path: &std::path::Path) -> (String, bool) {
    if is_project_vault(path) {
        let parent_name = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Project");
        (parent_name.to_string(), true)
    } else {
        let folder_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("vault");
        (folder_name.to_string(), false)
    }
}

pub fn default_vault_dir() -> PathBuf {
    app_data_dir().join("vault")
}

/// Effective page tree. Dangling parents and cycle participants become roots;
/// nothing is hidden just because a hand-edited file is malformed.
pub struct PageTree {
    parents: Vec<Option<usize>>,
    children: BTreeMap<Option<usize>, Vec<usize>>,
}

impl PageTree {
    pub fn build(capsules: &[Capsule]) -> Self {
        let by_id: HashMap<&str, usize> = capsules
            .iter()
            .enumerate()
            .map(|(index, capsule)| (capsule.message_id.as_str(), index))
            .collect();

        let raw_parents: Vec<Option<usize>> = capsules
            .iter()
            .enumerate()
            .map(|(index, capsule)| {
                let id = capsule
                    .parent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())?;
                let parent = *by_id.get(id)?;
                (parent != index).then_some(parent)
            })
            .collect();

        let parents: Vec<Option<usize>> = (0..capsules.len())
            .map(|index| effective_parent(index, &raw_parents))
            .collect();

        let mut children: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        for (index, parent) in parents.iter().enumerate() {
            children.entry(*parent).or_default().push(index);
        }
        for bucket in children.values_mut() {
            bucket.sort_by(|a, b| {
                let a = &capsules[*a];
                let b = &capsules[*b];
                a.subject
                    .to_lowercase()
                    .cmp(&b.subject.to_lowercase())
                    .then(a.timestamp.cmp(&b.timestamp))
            });
        }

        Self { parents, children }
    }

    pub fn roots(&self) -> &[usize] {
        self.children.get(&None).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn children_of(&self, parent: Option<usize>) -> &[usize] {
        self.children.get(&parent).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn parent_of(&self, index: usize) -> Option<usize> {
        self.parents.get(index).copied().flatten()
    }

    pub fn ancestors(&self, index: usize) -> Vec<usize> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(index);
        let mut current = self.parent_of(index);
        while let Some(parent) = current {
            if !seen.insert(parent) {
                break;
            }
            result.push(parent);
            current = self.parent_of(parent);
        }
        result.reverse();
        result
    }

    /// Returns `true` if `node` is a descendant of `ancestor`.
    pub fn is_descendant_of(&self, node: usize, ancestor: usize) -> bool {
        if node == ancestor {
            return false;
        }
        let mut current = self.parent_of(node);
        let mut seen = HashSet::new();
        seen.insert(node);
        while let Some(parent) = current {
            if parent == ancestor {
                return true;
            }
            if !seen.insert(parent) {
                break;
            }
            current = self.parent_of(parent);
        }
        false
    }
}

fn effective_parent(index: usize, raw_parents: &[Option<usize>]) -> Option<usize> {
    let first = raw_parents.get(index).copied().flatten()?;
    let mut current = Some(first);
    let mut seen = HashSet::new();
    while let Some(parent) = current {
        if parent == index {
            return None;
        }
        if !seen.insert(parent) {
            break;
        }
        current = raw_parents.get(parent).copied().flatten();
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capsule(id: &str, subject: &str, parent: Option<&str>) -> Capsule {
        let mut capsule = Capsule::blank(id.to_string(), format!("{id}.eml"), subject.to_string());
        capsule.parent_id = parent.map(str::to_string);
        capsule
    }

    #[test]
    fn builds_nested_tree_and_promotes_orphans() {
        let capsules = vec![
            capsule("<root>", "Root", None),
            capsule("<a>", "Alpha", Some("<root>")),
            capsule("<b>", "Beta", Some("<root>")),
            capsule("<a1>", "Alpha one", Some("<a>")),
            capsule("<orphan>", "Orphan", Some("<missing>")),
        ];
        let tree = PageTree::build(&capsules);

        assert_eq!(tree.roots(), &[4, 0]);
        assert_eq!(tree.children_of(Some(0)), &[1, 2]);
        assert_eq!(tree.children_of(Some(1)), &[3]);
        assert_eq!(tree.ancestors(3), vec![0, 1]);
    }

    #[test]
    fn breaks_parent_cycles_without_hiding_pages() {
        let capsules = vec![
            capsule("<a>", "A", Some("<b>")),
            capsule("<b>", "B", Some("<a>")),
            capsule("<child>", "Child", Some("<a>")),
        ];
        let tree = PageTree::build(&capsules);

        assert_eq!(tree.roots(), &[0, 1]);
        assert_eq!(tree.children_of(Some(0)), &[2]);
        assert!(tree.parent_of(2).is_some());
    }

    #[test]
    fn test_is_descendant_of() {
        let capsules = vec![
            capsule("<root>", "Root", None),
            capsule("<a>", "Alpha", Some("<root>")),
            capsule("<a1>", "Alpha one", Some("<a>")),
            capsule("<a2>", "Alpha two", Some("<a1>")),
            capsule("<b>", "Beta", Some("<root>")),
        ];
        let tree = PageTree::build(&capsules);

        // a1 is descendant of a (1) and root (0)
        assert!(tree.is_descendant_of(2, 1));
        assert!(tree.is_descendant_of(2, 0));
        assert!(tree.is_descendant_of(3, 1));
        assert!(tree.is_descendant_of(3, 0));

        // root is not descendant of a1
        assert!(!tree.is_descendant_of(0, 2));
        // beta is not descendant of alpha
        assert!(!tree.is_descendant_of(4, 1));
        // node is not descendant of itself
        assert!(!tree.is_descendant_of(1, 1));
    }

    #[test]
    fn test_reparent_page() {
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-reparent-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut vault = Vault::load(dir.clone());

        let p1 = vault.create_page(None).unwrap();
        let p2 = vault.create_page(None).unwrap();
        let p3 = vault.create_page(None).unwrap();

        let id1 = vault.capsules[p1].message_id.clone();
        let id2 = vault.capsules[p2].message_id.clone();

        // Make p2 child of p1
        vault.reparent_page(p2, Some(id1.clone())).unwrap();
        assert_eq!(vault.capsules[p2].parent_id, Some(id1.clone()));

        // Make p3 child of p2
        vault.reparent_page(p3, Some(id2.clone())).unwrap();
        assert_eq!(vault.capsules[p3].parent_id, Some(id2.clone()));

        // Cycle check: attempt to make p1 child of p3 (which is descendant of p1) must fail
        let id3 = vault.capsules[p3].message_id.clone();
        let err = vault.reparent_page(p1, Some(id3)).unwrap_err();
        assert!(err.contains("cycle detected"));

        // Reparent p2 to root (None)
        vault.reparent_page(p2, None).unwrap();
        assert_eq!(vault.capsules[p2].parent_id, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_resolve_vault_path_project() {
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-proj-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname=\"foo\"\n").unwrap();

        let resolved = resolve_vault_path(dir.clone());
        assert_eq!(resolved, dir.join(".capsule"));
        assert!(is_project_root(&dir));
        assert!(is_project_vault(&resolved));

        let (name, is_p) = get_vault_display_info(&resolved);
        assert!(is_p);
        assert_eq!(name, dir.file_name().unwrap().to_str().unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_recursive_vault_loading() {
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-vault-rec-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let modules_dir = dir.join("modules");
        let docs_dir = dir.join("docs");
        fs::create_dir_all(&modules_dir).unwrap();
        fs::create_dir_all(&docs_dir).unwrap();

        let cap1 = Capsule::blank(
            "<root-index@capsuleos.local>".into(),
            "index.eml".into(),
            "Root".into(),
        );
        let cap2 = Capsule::blank(
            "<mod-main@capsuleos.local>".into(),
            "modules/module_main.eml".into(),
            "Module Main".into(),
        );
        let cap3 = Capsule::blank(
            "<doc-guide@capsuleos.local>".into(),
            "docs/doc_guide.eml".into(),
            "Doc Guide".into(),
        );

        fs::write(dir.join("index.eml"), assemble_eml(&cap1)).unwrap();
        fs::write(modules_dir.join("module_main.eml"), assemble_eml(&cap2)).unwrap();
        fs::write(docs_dir.join("doc_guide.eml"), assemble_eml(&cap3)).unwrap();

        let vault = Vault::load(dir.clone());
        assert_eq!(vault.capsules.len(), 3);
        assert!(vault.capsules.iter().any(|c| c.file_name == "index.eml"));
        assert!(vault
            .capsules
            .iter()
            .any(|c| c.file_name == "modules/module_main.eml"));
        assert!(vault
            .capsules
            .iter()
            .any(|c| c.file_name == "docs/doc_guide.eml"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_page_in_folder_places_the_page_in_a_subfolder() {
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-vault-folder-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut vault = Vault::load(dir.clone());

        // A page in a folder: written under `<vault>/Templates/…`, never at the root.
        let in_folder = vault
            .create_page_in_folder(None, Some("Templates"))
            .unwrap();
        let file_name = vault.capsules[in_folder].file_name.clone();
        assert!(file_name.starts_with("Templates/"), "{file_name}");
        assert!(dir.join(&file_name).is_file());
        assert!(dir.join("Templates").is_dir());

        // Blank / `none` folder and `create_page` stay in the vault root.
        let root_page = vault.create_page(None).unwrap();
        assert!(!vault.capsules[root_page].file_name.contains('/'));
        let dotted = vault.create_page_in_folder(None, Some("./")).unwrap();
        assert!(!vault.capsules[dotted].file_name.contains('/'));

        // Nested folders are normalized with forward slashes.
        let nested = vault
            .create_page_in_folder(None, Some("Templates\\weekly/"))
            .unwrap();
        assert_eq!(
            vault.capsules[nested].file_name,
            format!(
                "Templates/weekly/{}",
                vault.capsules[nested].file_name.rsplit('/').next().unwrap()
            )
        );

        // Escaping the vault is refused.
        assert!(vault
            .create_page_in_folder(None, Some("../outside"))
            .is_err());
        assert!(vault
            .create_page_in_folder(None, Some("C:/Windows"))
            .is_err());
        assert_eq!(vault.capsules.len(), 4, "rejected folders create no page");

        // A reload walks the subfolders and keeps the vault-relative names.
        let reloaded = Vault::load(dir.clone());
        assert_eq!(reloaded.capsules.len(), 4);
        assert!(reloaded
            .capsules
            .iter()
            .any(|capsule| capsule.file_name == file_name));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_dir_prefers_the_explicit_override() {
        let dir = resolve_data_dir(
            Some("/srv/capsulecraft".into()),
            Some("C:\\AppData".into()),
            Some("/xdg/data".into()),
            Some("/home/user".into()),
        );
        assert_eq!(dir, PathBuf::from("/srv/capsulecraft"));
        // A blank override is ignored, not treated as a real path.
        let dir = resolve_data_dir(
            Some("   ".into()),
            None,
            Some("/xdg/data".into()),
            Some("/home/user".into()),
        );
        assert_eq!(dir, PathBuf::from("/xdg/data/com.capsuleos.app"));
    }

    #[test]
    fn data_dir_without_home_is_absolute() {
        // Regression: the old last resort was the RELATIVE
        // "com.capsuleos.app", which resolved against the process CWD — an
        // AppImage launched from different folders wrote the 1.75 GB OCR
        // model to a different place on every launch.
        let dir = resolve_data_dir(None, None, None, None);
        assert!(dir.is_absolute(), "relative fallback: {dir:?}");
        assert!(dir.ends_with("com.capsuleos.app"));
    }

    fn temp_vault_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "capsuleos-lock-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_eml(file_name: &str, subject: &str) -> String {
        let capsule = Capsule::blank(
            format!(
                "<{}@capsuleos.local>",
                subject.to_ascii_lowercase().replace(' ', "-")
            ),
            file_name.to_string(),
            subject.to_string(),
        );
        assemble_eml(&capsule)
    }

    #[test]
    fn lock_then_unlock_page_roundtrips_and_hides_plaintext() {
        let dir = temp_vault_dir("roundtrip");
        let raw = sample_eml("page.eml", "TOP SECRET LOCK TEST");
        fs::write(dir.join("page.eml"), &raw).unwrap();
        assert_eq!(Vault::load(dir.clone()).capsules.len(), 1);

        let pass = "пароль-ёж";
        let locked = lock_page_file(&dir, "page.eml", pass).expect("lock");
        assert_eq!(locked, "page.eml.asc");
        assert!(!dir.join("page.eml").exists());
        assert!(dir.join("page.eml.asc").is_file());
        let armored = fs::read_to_string(dir.join("page.eml.asc")).unwrap();
        assert!(!armored.contains("TOP SECRET LOCK TEST"));
        assert!(Vault::load(dir.clone()).capsules.is_empty());
        let scanned = scan_locked_pages(&dir);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].file_name, "page.eml.asc");
        assert_eq!(scanned[0].size, armored.len() as u64);

        let unlocked = unlock_page_file(&dir, &dir.join("page.eml.asc"), pass).expect("unlock");
        assert_eq!(unlocked, "page.eml");
        assert_eq!(fs::read(dir.join("page.eml")).unwrap(), raw.as_bytes());
        assert!(!dir.join("page.eml.asc").exists());
        assert_eq!(Vault::load(dir.clone()).capsules.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unlock_with_wrong_password_leaves_asc_intact() {
        let dir = temp_vault_dir("wrongpass");
        fs::write(dir.join("page.eml"), sample_eml("page.eml", "Wrong Pass")).unwrap();
        assert_eq!(
            lock_page_file(&dir, "page.eml", "right").unwrap(),
            "page.eml.asc"
        );
        let err = unlock_page_file(&dir, &dir.join("page.eml.asc"), "wrong").unwrap_err();
        assert!(!err.is_empty());
        assert!(dir.join("page.eml.asc").is_file());
        assert!(!dir.join("page.eml").exists());
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(entries.len(), 1, "only the .asc may remain: {entries:?}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn locking_does_not_overwrite_existing_asc() {
        let dir = temp_vault_dir("unique");
        let first = sample_eml("page.eml", "First Version");
        fs::write(dir.join("page.eml"), &first).unwrap();
        assert_eq!(
            lock_page_file(&dir, "page.eml", "p1").unwrap(),
            "page.eml.asc"
        );
        let original_asc = fs::read_to_string(dir.join("page.eml.asc")).unwrap();

        let second = sample_eml("page.eml", "Second Version");
        fs::write(dir.join("page.eml"), &second).unwrap();
        assert_eq!(
            lock_page_file(&dir, "page.eml", "p2").unwrap(),
            "page-2.eml.asc"
        );
        assert_eq!(
            fs::read_to_string(dir.join("page.eml.asc")).unwrap(),
            original_asc,
            "existing encrypted page must stay untouched"
        );
        assert!(!dir.join("page.eml").exists());
        let second_asc = fs::read_to_string(dir.join("page-2.eml.asc")).unwrap();
        assert_ne!(second_asc, original_asc);
        assert_eq!(
            crypto::decrypt_from_armored(&second_asc, "p2").unwrap(),
            second.as_bytes()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn locking_missing_source_leaves_no_debris() {
        let dir = temp_vault_dir("missing");
        assert!(lock_page_file(&dir, "nope.eml", "pass").is_err());
        assert!(lock_page_file(&dir, "already.eml.asc", "pass").is_err());
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(entries.is_empty(), "unexpected files: {entries:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_all_pages_locks_each_and_reports_partial_failures() {
        let dir = temp_vault_dir("lockall");
        let a = sample_eml("a.eml", "Alpha Page");
        let b = sample_eml("b.eml", "Beta Page");
        fs::write(dir.join("a.eml"), &a).unwrap();
        fs::write(dir.join("b.eml"), &b).unwrap();

        let names = vec!["a.eml".to_string(), "b.eml".to_string()];
        let (locked, errors) = lock_all_pages(&dir, &names, "мастер-пароль");
        assert_eq!(locked, names);
        assert!(errors.is_empty());
        assert!(!dir.join("a.eml").exists());
        assert!(!dir.join("b.eml").exists());
        assert!(dir.join("a.eml.asc").is_file());
        assert!(dir.join("b.eml.asc").is_file());
        let back_a = crypto::decrypt_from_armored(
            &fs::read_to_string(dir.join("a.eml.asc")).unwrap(),
            "мастер-пароль",
        )
        .unwrap();
        assert_eq!(back_a, a.as_bytes());
        let back_b = crypto::decrypt_from_armored(
            &fs::read_to_string(dir.join("b.eml.asc")).unwrap(),
            "мастер-пароль",
        )
        .unwrap();
        assert_eq!(back_b, b.as_bytes());

        // One valid + one missing: partial success, one error.
        let c = sample_eml("c.eml", "Gamma Page");
        fs::write(dir.join("c.eml"), &c).unwrap();
        let mixed = vec!["c.eml".to_string(), "ghost.eml".to_string()];
        let (locked, errors) = lock_all_pages(&dir, &mixed, "мастер-пароль");
        assert_eq!(locked, vec!["c.eml".to_string()]);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, "ghost.eml");
        assert!(!dir.join("c.eml").exists());
        assert!(dir.join("c.eml.asc").is_file());

        // Empty passphrase: nothing is locked or deleted.
        let d = sample_eml("d.eml", "Delta Page");
        fs::write(dir.join("d.eml"), &d).unwrap();
        let (locked, errors) = lock_all_pages(&dir, &["d.eml".to_string()], "");
        assert!(locked.is_empty());
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, "d.eml");
        assert!(dir.join("d.eml").is_file());
        assert!(!dir.join("d.eml.asc").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_locked_pages_recurses_and_ignores_plain_and_hidden() {
        let dir = temp_vault_dir("scan");
        fs::create_dir_all(dir.join("nested/deep")).unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join("root.eml.asc"), b"aaaa").unwrap();
        fs::write(dir.join("nested/inner.asc"), b"bbbbbb").unwrap();
        fs::write(dir.join("nested/deep/deep.eml.asc"), b"cc").unwrap();
        fs::write(dir.join("plain.eml"), b"plain").unwrap();
        fs::write(dir.join(".git/hidden.eml.asc"), b"hidden").unwrap();

        let pages = scan_locked_pages(&dir);
        let names: Vec<&str> = pages.iter().map(|p| p.file_name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "nested/deep/deep.eml.asc",
                "nested/inner.asc",
                "root.eml.asc"
            ]
        );
        assert_eq!(pages[0].size, 2);
        assert_eq!(pages[1].size, 6);
        assert_eq!(pages[2].size, 4);
        assert!(pages.iter().all(|p| p.modified > 0));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unlock_keeps_source_outside_the_vault() {
        let dir = temp_vault_dir("outside-dst");
        let outside_dir = temp_vault_dir("outside-src");
        let source = outside_dir.join("external.eml.asc");
        let raw = sample_eml("external.eml", "External Page");
        let armored = crypto::seal_and_verify(raw.as_bytes(), "pass").unwrap();
        fs::write(&source, armored).unwrap();

        let written = unlock_page_file(&dir, &source, "pass").expect("unlock");
        assert_eq!(written, "external.eml");
        assert_eq!(fs::read(dir.join("external.eml")).unwrap(), raw.as_bytes());
        assert!(source.is_file(), "source outside the vault must stay");

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside_dir);
    }
}
