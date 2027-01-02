//! #84: one-click git sync for the vault.
//!
//! Shells out to the `git` binary on PATH (never a git crate, never a hard
//! dependency). Credentials are handled exclusively by git itself (credential
//! helper / SSH agent): this module never reads, stores or logs tokens.
//!
//! Contract:
//! - [`sync_status`] is offline: it inspects local refs only, never the network.
//! - [`set_remote`] validates and writes the `origin` remote (initialises the
//!   repo when the vault is not one yet).
//! - [`commit_only`] ensures a repo and commits local changes with an
//!   identity fallback (never fails just because `user.email` is unset).
//! - [`sync_vault`] = commit → fetch → safe merge (ff-only or no-rebase merge,
//!   abort on conflict without touching local commits) → push. On any failure
//!   local notes stay intact and the report is written into the git dir.
//!
//! Every entry point degrades softly: git missing / not a repo / no remote are
//! returned as values or `Err`, never panics.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Marker file (inside the git dir) holding the unix time of the last
/// successful sync.
const LAST_SYNC_FILE: &str = "CAPSULECRAFT_LAST_SYNC";
/// Marker file (inside the git dir) holding a short human-readable report of
/// the last sync or conflict.
const SYNC_REPORT_FILE: &str = "CAPSULECRAFT_SYNC_REPORT.txt";
/// Error text used whenever the `git` binary cannot be spawned.
const GIT_MISSING_MSG: &str = "git is not available on PATH";
/// Default commit message for [`commit_only`].
const DEFAULT_COMMIT_MESSAGE: &str = "CapsuleCraft: vault snapshot";

/// Why a sync or commit could not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    /// No `origin` remote configured and no URL was supplied.
    NeedsRemote,
    /// Merge hit conflicts; merge was aborted, local commits are intact.
    /// Carries the conflicting vault-relative paths.
    Conflict(Vec<String>),
    /// Generic git failure (git missing, fetch/push failure, bad URL...).
    Git(String),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::NeedsRemote => write!(f, "no git remote configured"),
            SyncError::Conflict(files) => {
                if files.is_empty() {
                    write!(f, "merge conflict (merge aborted, local data intact)")
                } else {
                    write!(
                        f,
                        "merge conflict in {} (merge aborted, local data intact)",
                        files.join(", ")
                    )
                }
            }
            SyncError::Git(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SyncError {}

/// Offline snapshot of the vault repository state for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncStatus {
    pub is_repo: bool,
    pub has_remote: bool,
    pub remote_url: String,
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: bool,
    /// Unix seconds of the last successful sync (`None` = never).
    pub last_sync: Option<u64>,
    /// Last error encountered while probing (soft, never panics).
    pub error: Option<String>,
}

impl SyncStatus {
    /// Compact one-line ASCII indicator for the sidebar/palette, e.g.
    /// `git: main ↑1 ↓2 dirty` / `git: no remote` / `git: error: ...`.
    pub fn indicator(&self) -> String {
        if let Some(err) = &self.error {
            return format!("git: error: {err}");
        }
        if !self.is_repo {
            return "git: no repo".to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        parts.push(if self.branch.is_empty() {
            "HEAD".to_string()
        } else {
            self.branch.clone()
        });
        if self.ahead > 0 {
            parts.push(format!("↑{}", self.ahead));
        }
        if self.behind > 0 {
            parts.push(format!("↓{}", self.behind));
        }
        if self.dirty {
            parts.push("dirty".to_string());
        }
        if !self.has_remote {
            parts.push("no remote".to_string());
        }
        format!("git: {}", parts.join(" "))
    }
}

/// Outcome of a successful [`sync_vault`] / [`commit_only`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncOutcome {
    pub branch: String,
    pub committed: bool,
    pub commit_hash: Option<String>,
    /// Number of local commits brought in from the remote (pulled).
    pub pulled: usize,
    pub pushed: bool,
    /// Human-readable one-line summary (localised by the UI where needed).
    pub message: String,
}

// ---------------------------------------------------------------------------
// git process plumbing
// ---------------------------------------------------------------------------

/// Captured result of one git invocation.
struct GitOutput {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Cached answer to "is a usable git binary on PATH?" (one `git --version`).
pub fn git_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        run_git_full(None, &[], &["--version"])
            .map(|out| out.success)
            .unwrap_or(false)
    })
}

/// Spawn `git` with the environment this module always wants:
/// `GIT_TERMINAL_PROMPT=0` (never block on credentials), `GIT_OPTIONAL_LOCKS=0`,
/// `LC_ALL=C` (stable output), stdin closed, no console window on Windows.
/// `dir` adds `-C <dir>`, `configs` adds `-c k=v` pairs. `core.quotepath=false`
/// is always set so non-ASCII vault paths are not escaped.
fn run_git_full(dir: Option<&Path>, configs: &[(&str, &str)], args: &[&str]) -> Option<GitOutput> {
    let mut cmd = Command::new("git");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: the app is a GUI subsystem binary; without this a
        // console window flashes for every git invocation.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if let Some(d) = dir {
        cmd.arg("-C").arg(d);
    }
    cmd.arg("-c").arg("core.quotepath=false");
    for (key, value) in configs {
        cmd.arg("-c").arg(format!("{key}={value}"));
    }
    cmd.args(args);
    let output: Output = cmd.output().ok()?;
    Some(GitOutput {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Flatten stdout/stderr of a failed git call into one trimmed line.
fn failure_text(out: &GitOutput) -> String {
    let err = out.stderr.trim();
    let std = out.stdout.trim();
    match (err.is_empty(), std.is_empty()) {
        (false, false) => format!("{err}\n{std}"),
        (false, true) => err.to_string(),
        (true, false) => std.to_string(),
        (true, true) => format!("git exited with status {:?}", out.code),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// True when `dir` exists and is inside a git work tree.
fn is_repo(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    match run_git_full(Some(dir), &[], &["rev-parse", "--is-inside-work-tree"]) {
        Some(out) => out.success && out.stdout.trim() == "true",
        None => false,
    }
}

/// `git init -q` the directory when it is not a repo yet.
fn ensure_repo(dir: &Path) -> Result<(), SyncError> {
    if is_repo(dir) {
        return Ok(());
    }
    let out = run_git_full(Some(dir), &[], &["init", "-q"])
        .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
    if !out.success {
        return Err(SyncError::Git(format!(
            "git init failed: {}",
            failure_text(&out)
        )));
    }
    Ok(())
}

/// Current branch short name; `None` on detached HEAD or failure.
fn current_branch(dir: &Path) -> Option<String> {
    let out = run_git_full(Some(dir), &[], &["symbolic-ref", "--short", "HEAD"])?;
    if !out.success {
        return None;
    }
    let name = out.stdout.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Value of a repository/global git config key (`None` when unset/empty).
fn git_config_value(dir: &Path, key: &str) -> Option<String> {
    let out = run_git_full(Some(dir), &[], &["config", "--get", key])?;
    if !out.success {
        return None;
    }
    let value = out.stdout.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Config overrides for commit/merge: never sign automatically, and only fill
/// in the identity fallback for keys the user has not configured.
fn commit_configs(dir: &Path) -> Vec<(&'static str, &'static str)> {
    let mut configs: Vec<(&'static str, &'static str)> = vec![("commit.gpgsign", "false")];
    if git_config_value(dir, "user.name").is_none() {
        configs.push(("user.name", "CapsuleCraft"));
    }
    if git_config_value(dir, "user.email").is_none() {
        configs.push(("user.email", "capsule@localhost"));
    }
    configs
}

/// Resolve the git dir for `dir` (`git rev-parse --git-dir`, relative paths
/// resolved against `dir`; worktree git dirs may already be absolute).
fn resolve_git_dir(dir: &Path) -> Option<PathBuf> {
    let out = run_git_full(Some(dir), &[], &["rev-parse", "--git-dir"])?;
    if !out.success {
        return None;
    }
    let raw = out.stdout.trim();
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(dir.join(path))
    }
}

/// Resolve the commit message, falling back to the default when empty/blank.
fn resolve_message<'a>(message: Option<&'a str>, fallback: &'a str) -> &'a str {
    match message {
        Some(msg) => {
            let trimmed = msg.trim();
            if trimmed.is_empty() {
                fallback
            } else {
                trimmed
            }
        }
        None => fallback,
    }
}

/// Stage everything and commit with identity/signing fallbacks. Shared by
/// [`commit_only`] and [`sync_vault`]. Never touches remotes.
fn commit_all(
    dir: &Path,
    fallback_message: &str,
    message: Option<&str>,
) -> Result<SyncOutcome, SyncError> {
    if !git_available() {
        return Err(SyncError::Git(GIT_MISSING_MSG.to_string()));
    }
    if !dir.is_dir() {
        return Err(SyncError::Git(format!(
            "vault directory does not exist: {}",
            dir.display()
        )));
    }
    ensure_repo(dir)?;

    let msg = resolve_message(message, fallback_message).to_string();
    let branch_name = current_branch(dir).unwrap_or_default();
    let display_branch = if branch_name.is_empty() {
        "HEAD".to_string()
    } else {
        branch_name
    };

    let add = run_git_full(Some(dir), &[], &["add", "-A"])
        .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
    if !add.success {
        return Err(SyncError::Git(format!(
            "git add failed: {}",
            failure_text(&add)
        )));
    }

    let staged = run_git_full(Some(dir), &[], &["diff", "--cached", "--quiet"])
        .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
    let has_staged = match staged.code {
        Some(0) => false,
        Some(1) => true,
        _ => {
            // Fall back to porcelain status when diff cannot answer (e.g. an
            // unusual unborn-HEAD state).
            match run_git_full(Some(dir), &[], &["status", "--porcelain"]) {
                Some(st) => st.success && !st.stdout.trim().is_empty(),
                None => false,
            }
        }
    };
    if !has_staged {
        return Ok(SyncOutcome {
            branch: display_branch,
            committed: false,
            commit_hash: None,
            pulled: 0,
            pushed: false,
            message: "nothing to commit".to_string(),
        });
    }

    let configs = commit_configs(dir);
    let commit = run_git_full(Some(dir), &configs, &["commit", "-m", &msg])
        .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
    if !commit.success {
        let combined = format!("{}\n{}", commit.stdout, commit.stderr).to_lowercase();
        if combined.contains("nothing to commit")
            || combined.contains("nothing added to commit")
            || combined.contains("no changes added to commit")
        {
            return Ok(SyncOutcome {
                branch: display_branch,
                committed: false,
                commit_hash: None,
                pulled: 0,
                pushed: false,
                message: "nothing to commit".to_string(),
            });
        }
        return Err(SyncError::Git(format!(
            "git commit failed: {}",
            failure_text(&commit)
        )));
    }

    let hash = run_git_full(Some(dir), &[], &["rev-parse", "--short", "HEAD"])
        .filter(|out| out.success)
        .map(|out| out.stdout.trim().to_string())
        .filter(|h| !h.is_empty());
    let message = match &hash {
        Some(h) => format!("committed {h}"),
        None => "committed".to_string(),
    };
    Ok(SyncOutcome {
        branch: display_branch,
        committed: true,
        commit_hash: hash,
        pulled: 0,
        pushed: false,
        message,
    })
}

// ---------------------------------------------------------------------------
// public API
// ---------------------------------------------------------------------------

/// Reject empty / option-like / whitespace-bearing remote URLs.
pub fn validate_remote_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("remote URL must not be empty".to_string());
    }
    if url.len() > 2048 {
        return Err("remote URL is too long (max 2048 characters)".to_string());
    }
    if url.starts_with('-') {
        return Err("remote URL must not start with '-'".to_string());
    }
    if url.chars().any(|c| c.is_whitespace()) {
        return Err("remote URL must not contain whitespace".to_string());
    }
    if url.chars().any(|c| c.is_control()) {
        return Err("remote URL must not contain control characters".to_string());
    }
    Ok(())
}

/// Current `origin` remote URL (`None` when not a repo or no origin).
pub fn remote_url(dir: &Path) -> Option<String> {
    if !git_available() || !dir.is_dir() {
        return None;
    }
    let out = run_git_full(Some(dir), &[], &["remote", "get-url", "origin"])?;
    if !out.success {
        return None;
    }
    let url = out.stdout.trim();
    if url.is_empty() {
        None
    } else {
        Some(url.to_string())
    }
}

/// Set (add or update) the `origin` remote; initialises the repo when missing.
/// Returns the stored URL. Validates with [`validate_remote_url`].
pub fn set_remote(dir: &Path, url: &str) -> Result<String, String> {
    validate_remote_url(url)?;
    if !git_available() {
        return Err(GIT_MISSING_MSG.to_string());
    }
    if !dir.is_dir() {
        return Err(format!("vault directory does not exist: {}", dir.display()));
    }
    if !is_repo(dir) {
        let out = run_git_full(Some(dir), &[], &["init", "-q"])
            .ok_or_else(|| GIT_MISSING_MSG.to_string())?;
        if !out.success {
            return Err(format!("git init failed: {}", failure_text(&out)));
        }
    }
    let stored = url.trim();
    let existing = remote_url(dir);
    if existing.as_deref() == Some(stored) {
        return Ok(stored.to_string());
    }
    let result = if existing.is_some() {
        run_git_full(Some(dir), &[], &["remote", "set-url", "origin", stored])
    } else {
        run_git_full(Some(dir), &[], &["remote", "add", "origin", stored])
    }
    .ok_or_else(|| GIT_MISSING_MSG.to_string())?;
    if !result.success {
        return Err(format!("git remote failed: {}", failure_text(&result)));
    }
    Ok(remote_url(dir).unwrap_or_else(|| stored.to_string()))
}

/// Offline status snapshot (local refs only, no network fetch).
pub fn sync_status(dir: &Path) -> SyncStatus {
    if !git_available() {
        return SyncStatus {
            error: Some(GIT_MISSING_MSG.to_string()),
            ..SyncStatus::default()
        };
    }
    if !dir.is_dir() || !is_repo(dir) {
        return SyncStatus::default();
    }

    let mut status = SyncStatus {
        is_repo: true,
        branch: current_branch(dir).unwrap_or_default(),
        ..SyncStatus::default()
    };

    if let Some(out) = run_git_full(Some(dir), &[], &["status", "--porcelain"]) {
        if out.success {
            status.dirty = !out.stdout.trim().is_empty();
        }
    }

    if let Some(url) = remote_url(dir) {
        status.has_remote = true;
        status.remote_url = url;
    }

    if status.has_remote && !status.branch.is_empty() {
        let head_ok = run_git_full(Some(dir), &[], &["rev-parse", "--verify", "HEAD"])
            .map(|out| out.success)
            .unwrap_or(false);
        if head_ok {
            let range = format!("HEAD...refs/remotes/origin/{}", status.branch);
            if let Some(out) = run_git_full(
                Some(dir),
                &[],
                &["rev-list", "--left-right", "--count", &range],
            ) {
                if out.success {
                    let mut parts = out.stdout.split_whitespace();
                    if let (Some(ahead), Some(behind)) = (parts.next(), parts.next()) {
                        status.ahead = ahead.parse::<u32>().unwrap_or(0);
                        status.behind = behind.parse::<u32>().unwrap_or(0);
                    }
                }
            }
        }
    }

    if let Some(git_dir) = resolve_git_dir(dir) {
        status.last_sync = fs::read_to_string(git_dir.join(LAST_SYNC_FILE))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok());
    }

    status
}

/// Ensure repo + commit all local changes. Never touches remotes.
pub fn commit_only(dir: &Path, message: Option<&str>) -> Result<SyncOutcome, SyncError> {
    commit_all(dir, DEFAULT_COMMIT_MESSAGE, message)
}

/// Merge `FETCH_HEAD` as a regular merge commit (unrelated histories allowed).
/// `git merge` never rebases, so no `--no-rebase` flag is needed (git merge
/// rejects it as an unknown option).
fn merge_fallback(dir: &Path) -> Option<GitOutput> {
    let configs = commit_configs(dir);
    run_git_full(
        Some(dir),
        &configs,
        &[
            "merge",
            "--no-edit",
            "--allow-unrelated-histories",
            "FETCH_HEAD",
        ],
    )
}

/// Unmerged paths from the index after a failed merge.
fn conflict_files(dir: &Path) -> Vec<String> {
    let out = match run_git_full(Some(dir), &[], &["diff", "--name-only", "--diff-filter=U"]) {
        Some(out) => out,
        None => return Vec::new(),
    };
    if !out.success {
        return Vec::new();
    }
    out.stdout
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.to_string())
        .collect()
}

/// Abort an in-progress conflicted merge; falls back to `reset --merge`.
fn abort_merge(dir: &Path) {
    let aborted = run_git_full(Some(dir), &[], &["merge", "--abort"])
        .map(|out| out.success)
        .unwrap_or(false);
    if !aborted {
        let _ = run_git_full(Some(dir), &[], &["reset", "--merge"]);
    }
    // Make sure no MERGE_HEAD lingers even if both attempts behaved oddly.
    let merge_head = run_git_full(
        Some(dir),
        &[],
        &["rev-parse", "-q", "--verify", "MERGE_HEAD"],
    )
    .map(|out| out.success)
    .unwrap_or(false);
    if merge_head {
        if let Some(git_dir) = resolve_git_dir(dir) {
            let _ = fs::remove_file(git_dir.join("MERGE_HEAD"));
        }
    }
}

fn write_git_dir_file(git_dir: &Path, name: &str, content: &str) {
    let _ = fs::create_dir_all(git_dir);
    let _ = fs::write(git_dir.join(name), content);
}

fn conflict_report(branch: &str, files: &[String], now: u64, merge_failure: &str) -> String {
    let mut report = String::new();
    report.push_str("CapsuleCraft git sync report\n");
    report.push_str(&format!("time: {now}\n"));
    report.push_str(&format!("branch: {branch}\n"));
    report.push_str("status: conflict\n");
    report.push_str("conflicts:\n");
    if files.is_empty() {
        report.push_str("  (none reported)\n");
    } else {
        for file in files {
            report.push_str(&format!("  {file}\n"));
        }
    }
    let failure = merge_failure.trim();
    if !failure.is_empty() {
        report.push_str(&format!("merge output: {failure}\n"));
    }
    report.push_str("merge aborted, local commits intact\n");
    report
}

fn success_report(
    branch: &str,
    committed: bool,
    commit_hash: Option<&str>,
    pulled: usize,
    message: &str,
    now: u64,
) -> String {
    format!(
        "CapsuleCraft git sync report\n\
         time: {now}\n\
         branch: {branch}\n\
         committed: {committed} ({})\n\
         pulled: {pulled}\n\
         pushed: true\n\
         result: {message}\n",
        commit_hash.unwrap_or("none")
    )
}

/// Full sync: ensure repo → optional set remote → commit local changes →
/// fetch → merge (ff-only / safe no-rebase merge, abort on conflict) → push.
pub fn sync_vault(
    dir: &Path,
    remote_url: Option<&str>,
    message: Option<&str>,
) -> Result<SyncOutcome, SyncError> {
    if !git_available() {
        return Err(SyncError::Git(GIT_MISSING_MSG.to_string()));
    }
    if !dir.is_dir() {
        return Err(SyncError::Git(format!(
            "vault directory does not exist: {}",
            dir.display()
        )));
    }
    ensure_repo(dir)?;

    // Optional remote update supplied by the caller.
    if let Some(url) = remote_url {
        let trimmed = url.trim();
        if !trimmed.is_empty() {
            validate_remote_url(trimmed).map_err(SyncError::Git)?;
            let existing = self::remote_url(dir);
            if existing.as_deref() != Some(trimmed) {
                set_remote(dir, trimmed).map_err(SyncError::Git)?;
            }
        }
    }
    if self::remote_url(dir).is_none() {
        return Err(SyncError::NeedsRemote);
    }

    let branch = current_branch(dir)
        .ok_or_else(|| SyncError::Git("detached HEAD is not supported".to_string()))?;

    // Local commit first so local notes are safe even if the network fails.
    let now = unix_now();
    let fallback_message = format!("CapsuleCraft: vault sync {now}");
    let commit = commit_all(dir, &fallback_message, message)?;
    let committed = commit.committed;
    let commit_hash = commit.commit_hash.clone();

    let remote_ref = format!("refs/heads/{branch}");
    let ls = run_git_full(
        Some(dir),
        &[],
        &["ls-remote", "--heads", "origin", &remote_ref],
    )
    .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
    if !ls.success {
        return Err(SyncError::Git(format!(
            "git ls-remote failed: {}",
            failure_text(&ls)
        )));
    }
    let remote_has_branch = ls.stdout.lines().any(|line| !line.trim().is_empty());

    let mut pulled: usize = 0;
    if remote_has_branch {
        let refspec = format!("refs/heads/{branch}:refs/remotes/origin/{branch}");
        let fetch = run_git_full(Some(dir), &[], &["fetch", "--no-tags", "origin", &refspec])
            .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
        if !fetch.success {
            return Err(SyncError::Git(format!(
                "git fetch failed: {}",
                failure_text(&fetch)
            )));
        }

        let head_exists = run_git_full(Some(dir), &[], &["rev-parse", "--verify", "HEAD"])
            .map(|out| out.success)
            .unwrap_or(false);

        let (ahead, behind) = if head_exists {
            let behind = run_git_full(Some(dir), &[], &["rev-list", "--count", "HEAD..FETCH_HEAD"])
                .filter(|out| out.success)
                .and_then(|out| out.stdout.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let ahead = run_git_full(Some(dir), &[], &["rev-list", "--count", "FETCH_HEAD..HEAD"])
                .filter(|out| out.success)
                .and_then(|out| out.stdout.trim().parse::<usize>().ok())
                .unwrap_or(0);
            (ahead, behind)
        } else {
            let behind = run_git_full(Some(dir), &[], &["rev-list", "--count", "FETCH_HEAD"])
                .filter(|out| out.success)
                .and_then(|out| out.stdout.trim().parse::<usize>().ok())
                .unwrap_or(0);
            (0usize, behind)
        };

        if behind > 0 {
            let merge_configs = commit_configs(dir);
            let ff = if !head_exists || ahead == 0 {
                run_git_full(
                    Some(dir),
                    &merge_configs,
                    &["merge", "--ff-only", "--no-edit", "FETCH_HEAD"],
                )
                .filter(|out| out.success)
            } else {
                None
            };
            let merged = match ff {
                Some(out) => Some(out),
                None => merge_fallback(dir),
            };
            match merged {
                Some(out) if out.success => {
                    pulled = behind;
                }
                Some(out) => {
                    let files = conflict_files(dir);
                    abort_merge(dir);
                    let failure = failure_text(&out);
                    if let Some(git_dir) = resolve_git_dir(dir) {
                        let report = conflict_report(&branch, &files, unix_now(), &failure);
                        write_git_dir_file(&git_dir, SYNC_REPORT_FILE, &report);
                    }
                    return Err(SyncError::Conflict(files));
                }
                None => {
                    let files = conflict_files(dir);
                    abort_merge(dir);
                    if let Some(git_dir) = resolve_git_dir(dir) {
                        let report = conflict_report(&branch, &files, unix_now(), GIT_MISSING_MSG);
                        write_git_dir_file(&git_dir, SYNC_REPORT_FILE, &report);
                    }
                    return Err(SyncError::Git(GIT_MISSING_MSG.to_string()));
                }
            }
        }
    }

    let push_spec = format!("HEAD:refs/heads/{branch}");
    let push = run_git_full(Some(dir), &[], &["push", "-u", "origin", &push_spec])
        .ok_or_else(|| SyncError::Git(GIT_MISSING_MSG.to_string()))?;
    if !push.success {
        return Err(SyncError::Git(format!(
            "git push failed: {}",
            failure_text(&push)
        )));
    }

    let done = unix_now();
    let hash_display = commit_hash.clone().unwrap_or_else(|| "none".to_string());
    let outcome_message = format!("{branch}: committed {hash_display}, pulled {pulled}, pushed");
    if let Some(git_dir) = resolve_git_dir(dir) {
        write_git_dir_file(&git_dir, LAST_SYNC_FILE, &format!("{done}\n"));
        let report = success_report(
            &branch,
            committed,
            commit_hash.as_deref(),
            pulled,
            &outcome_message,
            done,
        );
        write_git_dir_file(&git_dir, SYNC_REPORT_FILE, &report);
    }

    Ok(SyncOutcome {
        branch,
        committed,
        commit_hash,
        pulled,
        pushed: true,
        message: outcome_message,
    })
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Serialize tests that mutate process-wide git environment variables.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Isolate tests from the machine's global/system git config so the
    /// identity fallback is genuinely exercised.
    fn isolated_env() -> MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        static EMPTY_GLOBAL: OnceLock<PathBuf> = OnceLock::new();
        let empty_global = EMPTY_GLOBAL.get_or_init(|| {
            let dir = std::env::temp_dir()
                .join(format!("tfw_gitsync_empty_global_{}", std::process::id()));
            let _ = fs::create_dir_all(&dir);
            let path = dir.join("gitconfig");
            let _ = fs::write(&path, "");
            path
        });
        std::env::set_var("GIT_CONFIG_GLOBAL", empty_global);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        for key in [
            "EMAIL",
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
        ] {
            std::env::remove_var(key);
        }
        guard
    }

    /// Self-cleaning unique temp directory.
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let base = std::env::temp_dir();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mut attempt = 0u32;
            loop {
                let path = base.join(format!(
                    "tfw_git_sync_{tag}_{}_{nanos}_{attempt}",
                    std::process::id()
                ));
                if fs::create_dir_all(&path).is_ok() {
                    return TempDir { path };
                }
                attempt += 1;
                if attempt > 100 {
                    panic!("could not create temp dir for git_sync test");
                }
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn test_git(args: &[&str], cwd: Option<&Path>) -> std::process::Output {
        let mut cmd = Command::new("git");
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C");
        if let Some(dir) = cwd {
            cmd.arg("-C").arg(dir);
        }
        cmd.args(args);
        cmd.output().expect("failed to spawn git in test")
    }

    fn git_stdout(args: &[&str], cwd: Option<&Path>) -> String {
        let out = test_git(args, cwd);
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_bare(root: &Path, name: &str) -> (PathBuf, String) {
        let bare = root.join(name);
        let bare_s = bare.to_str().expect("temp path is utf-8").to_string();
        let out = test_git(&["init", "--bare", "-q", &bare_s], Some(root));
        assert!(
            out.status.success(),
            "git init --bare failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (bare, bare_s)
    }

    fn path_str(path: &Path) -> String {
        path.to_str().expect("temp path is utf-8").to_string()
    }

    #[test]
    fn git_sync_bare_roundtrip_two_devices() {
        let _env = isolated_env();
        let tmp = TempDir::new("roundtrip");
        let (_bare, bare_s) = init_bare(&tmp.path, "remote.git");

        // Device 1: plain directory with files, never initialised as a repo and
        // no configured user identity (fallback path).
        let d1 = tmp.path.join("vault1");
        fs::create_dir_all(&d1).unwrap();
        fs::write(d1.join("note.md"), "hello from device1\n").unwrap();
        fs::write(d1.join("second.txt"), "two\n").unwrap();
        assert!(git_config_value(&d1, "user.email").is_none());
        assert!(git_config_value(&d1, "user.name").is_none());

        let saved = set_remote(&d1, &bare_s).expect("set_remote should init + add origin");
        assert_eq!(saved, bare_s);
        assert_eq!(remote_url(&d1), Some(bare_s.clone()));

        let out1 = sync_vault(&d1, Some(&bare_s), None).expect("first sync");
        assert!(out1.committed, "first sync must commit files");
        assert!(out1.pushed, "first sync must push");
        assert!(out1.commit_hash.is_some());
        let branch = out1.branch.clone();
        assert!(!branch.is_empty());
        let verify = test_git(
            &[
                "--git-dir",
                &bare_s,
                "rev-parse",
                "--verify",
                &format!("refs/heads/{branch}"),
            ],
            None,
        );
        assert!(
            verify.status.success(),
            "branch missing in bare remote: {}",
            String::from_utf8_lossy(&verify.stderr)
        );
        let log = git_stdout(&["--git-dir", &bare_s, "log", "-1", "--pretty=%s"], None);
        assert!(!log.is_empty());

        // Device 2: empty directory gets the files.
        let d2 = tmp.path.join("vault2");
        fs::create_dir_all(&d2).unwrap();
        set_remote(&d2, &bare_s).expect("d2 set_remote");
        let out2 = sync_vault(&d2, Some(&bare_s), None).expect("d2 first sync");
        assert!(out2.pulled >= 1, "d2 should pull >=1, got {}", out2.pulled);
        assert!(out2.pushed);
        assert_eq!(
            fs::read_to_string(d2.join("note.md")).unwrap(),
            "hello from device1\n"
        );
        assert_eq!(fs::read_to_string(d2.join("second.txt")).unwrap(), "two\n");

        // Device 2 modifies one file and pushes.
        fs::write(d2.join("note.md"), "hello from device2\n").unwrap();
        let out3 = sync_vault(&d2, None, None).expect("d2 change sync");
        assert!(out3.committed && out3.pushed);

        // Device 1 modifies another file, pulls device2's change and pushes.
        fs::write(d1.join("second.txt"), "two from device1\n").unwrap();
        let out4 = sync_vault(&d1, None, None).expect("d1 change sync");
        assert!(out4.pushed);
        assert!(out4.pulled >= 1, "d1 should pull >=1, got {}", out4.pulled);
        assert_eq!(
            fs::read_to_string(d1.join("note.md")).unwrap(),
            "hello from device2\n"
        );
        assert_eq!(
            fs::read_to_string(d1.join("second.txt")).unwrap(),
            "two from device1\n"
        );

        let st = sync_status(&d1);
        assert!(st.is_repo);
        assert!(st.has_remote);
        assert_eq!(st.remote_url, bare_s);
        assert_eq!(st.branch, branch);
        assert!(
            !st.dirty,
            "expected clean tree, indicator: {}",
            st.indicator()
        );
        assert_eq!((st.ahead, st.behind), (0, 0));
        assert!(st.last_sync.is_some());
        assert!(st.error.is_none());
    }

    #[test]
    fn git_sync_conflict_aborts_then_recovers() {
        let _env = isolated_env();
        let tmp = TempDir::new("conflict");
        let (_bare, bare_s) = init_bare(&tmp.path, "remote.git");

        let d1 = tmp.path.join("vault1");
        fs::create_dir_all(&d1).unwrap();
        fs::write(d1.join("shared.md"), "line one\nshared\n").unwrap();
        set_remote(&d1, &bare_s).unwrap();
        let first = sync_vault(&d1, None, None).expect("d1 initial sync");
        let branch = first.branch.clone();

        let d2 = tmp.path.join("vault2");
        fs::create_dir_all(&d2).unwrap();
        set_remote(&d2, &bare_s).unwrap();
        let pulled = sync_vault(&d2, None, None).expect("d2 initial sync");
        assert!(pulled.pulled >= 1);
        assert_eq!(
            fs::read_to_string(d2.join("shared.md")).unwrap(),
            "line one\nshared\n"
        );

        // Both devices change the same line differently; device 2 pushes first.
        fs::write(d1.join("shared.md"), "line one\nLOCAL1\n").unwrap();
        fs::write(d2.join("shared.md"), "line one\nLOCAL2\n").unwrap();
        let out2 = sync_vault(&d2, None, None).expect("d2 push");
        assert!(out2.committed && out2.pushed);

        let err = sync_vault(&d1, None, None).expect_err("expected conflict");
        match &err {
            SyncError::Conflict(files) => {
                assert!(
                    files
                        .iter()
                        .any(|f| f == "shared.md" || f.ends_with("shared.md")),
                    "conflict files: {:?}",
                    files
                );
            }
            other => panic!("expected Conflict, got {:?}", other),
        }

        // Local data and local commit survive; merge state is clean.
        assert_eq!(
            fs::read_to_string(d1.join("shared.md")).unwrap(),
            "line one\nLOCAL1\n"
        );
        let head_tree = git_stdout(&["show", "HEAD:shared.md"], Some(&d1));
        assert_eq!(head_tree, "line one\nLOCAL1");
        let subject = git_stdout(&["log", "-1", "--pretty=%s"], Some(&d1));
        assert!(
            subject.contains("CapsuleCraft: vault sync"),
            "unexpected HEAD subject: {subject}"
        );
        let merge_head = test_git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"], Some(&d1));
        assert!(
            !merge_head.status.success(),
            "MERGE_HEAD must be absent after abort"
        );
        let porcelain = git_stdout(&["status", "--porcelain"], Some(&d1));
        assert!(porcelain.is_empty(), "status not clean: {porcelain}");

        let git_dir = resolve_git_dir(&d1).expect("git dir");
        let report = fs::read_to_string(git_dir.join(SYNC_REPORT_FILE))
            .expect("conflict report should exist");
        assert!(report.contains("shared.md"), "report: {report}");
        assert!(
            report.contains("merge aborted, local commits intact"),
            "report: {report}"
        );

        // Manual resolution: overwrite with remote content and sync again.
        fs::write(d1.join("shared.md"), "line one\nLOCAL2\n").unwrap();
        let ok = sync_vault(&d1, None, None).expect("recovery sync");
        assert!(ok.pushed);
        let remote_content = git_stdout(
            &[
                "--git-dir",
                &bare_s,
                "show",
                &format!("refs/heads/{branch}:shared.md"),
            ],
            None,
        );
        assert_eq!(remote_content, "line one\nLOCAL2");
    }

    #[test]
    fn git_sync_needs_remote_and_url_validation() {
        let _env = isolated_env();
        let tmp = TempDir::new("needsremote");
        let dir = tmp.path.join("repo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.md"), "data\n").unwrap();

        let err = sync_vault(&dir, None, None).expect_err("no origin should fail");
        assert_eq!(err, SyncError::NeedsRemote);
        let err_ws = sync_vault(&dir, Some("   "), None).expect_err("blank url ignored");
        assert_eq!(err_ws, SyncError::NeedsRemote);

        assert!(validate_remote_url("").is_err());
        assert!(validate_remote_url("   ").is_err());
        assert!(validate_remote_url("-x").is_err());
        assert!(validate_remote_url("--upload-pack=evil").is_err());
        assert!(validate_remote_url(" --x").is_err());
        assert!(validate_remote_url("https://example.com/a b.git").is_err());
        assert!(validate_remote_url("https://example.com/\u{0001}.git").is_err());
        assert!(validate_remote_url("https://example.com/\n.git").is_err());
        let long = format!("https://example.com/{}.git", "a".repeat(2050));
        assert!(validate_remote_url(&long).is_err());

        for ok in [
            "https://example.com/vault.git",
            "http://example.com/vault.git",
            "ssh://git@example.com/vault.git",
            "git://example.com/vault.git",
            "file:///tmp/vault.git",
            "git@github.com:user/vault.git",
            "/tmp/some/vault.git",
            "./relative/vault",
        ] {
            assert!(validate_remote_url(ok).is_ok(), "expected valid: {ok}");
        }

        let target = path_str(&tmp.path.join("target.git"));
        let saved = set_remote(&dir, &target).expect("set_remote");
        assert_eq!(saved, target);
        assert_eq!(remote_url(&dir), Some(target.clone()));

        let target2 = path_str(&tmp.path.join("target2.git"));
        let saved2 = set_remote(&dir, &target2).expect("update remote");
        assert_eq!(saved2, target2);
        assert_eq!(remote_url(&dir), Some(target2));
    }

    #[test]
    fn git_sync_idempotent_second_run() {
        let _env = isolated_env();
        let tmp = TempDir::new("idempotent");
        let (_bare, bare_s) = init_bare(&tmp.path, "remote.git");
        let dir = tmp.path.join("vault");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("note.md"), "one\n").unwrap();
        set_remote(&dir, &bare_s).unwrap();

        let first = sync_vault(&dir, None, None).expect("first sync");
        assert!(first.committed && first.pushed);

        let second = sync_vault(&dir, None, None).expect("second sync");
        assert!(!second.committed, "nothing changed, must not commit");
        assert!(second.pushed, "push of up-to-date branch should succeed");
        assert_eq!(second.pulled, 0);
        assert!(!second.message.is_empty());
    }

    #[test]
    fn git_sync_commit_only_behaviour() {
        let _env = isolated_env();
        let tmp = TempDir::new("commiton");
        let dir = tmp.path.join("vault");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("x.md"), "x\n").unwrap();
        assert!(!is_repo(&dir), "fresh dir must not be a repo yet");

        // Non-repo directory is initialised and committed.
        let out = commit_only(&dir, None).expect("commit_only init");
        assert!(out.committed);
        assert!(!out.pushed);
        assert_eq!(out.pulled, 0);
        let hash = out.commit_hash.clone().expect("commit hash");
        assert!(!hash.is_empty());
        assert!(is_repo(&dir));
        assert_eq!(
            git_stdout(&["log", "-1", "--pretty=%s"], Some(&dir)),
            "CapsuleCraft: vault snapshot"
        );
        assert_eq!(
            git_stdout(&["log", "-1", "--pretty=%an <%ae>"], Some(&dir)),
            "CapsuleCraft <capsule@localhost>"
        );

        // Clean tree: nothing to commit.
        let clean = commit_only(&dir, Some("ignored")).expect("clean run");
        assert!(!clean.committed);
        assert!(clean.commit_hash.is_none());
        assert_eq!(clean.message, "nothing to commit");

        // Empty message falls back to default.
        fs::write(dir.join("x.md"), "y\n").unwrap();
        let empty_msg = commit_only(&dir, Some("")).expect("empty message");
        assert!(empty_msg.committed);
        assert!(empty_msg.commit_hash.is_some());
        assert_eq!(
            git_stdout(&["log", "-1", "--pretty=%s"], Some(&dir)),
            "CapsuleCraft: vault snapshot"
        );

        // Whitespace-only message also falls back to default.
        fs::write(dir.join("x.md"), "w\n").unwrap();
        let blank_msg = commit_only(&dir, Some("   ")).expect("blank message");
        assert!(blank_msg.committed);
        assert_eq!(
            git_stdout(&["log", "-1", "--pretty=%s"], Some(&dir)),
            "CapsuleCraft: vault snapshot"
        );

        // Custom message is preserved.
        fs::write(dir.join("x.md"), "z\n").unwrap();
        let custom = commit_only(&dir, Some("my custom message")).expect("custom message");
        assert!(custom.committed);
        assert_eq!(
            git_stdout(&["log", "-1", "--pretty=%s"], Some(&dir)),
            "my custom message"
        );

        // Missing directory: soft Err, no panic.
        let missing = tmp.path.join("does-not-exist");
        let err = commit_only(&missing, None).expect_err("missing dir must error");
        match err {
            SyncError::Git(msg) => assert!(!msg.is_empty()),
            other => panic!("expected Git error, got {:?}", other),
        }
    }

    #[test]
    fn git_sync_fetch_failure_keeps_local_commit() {
        let _env = isolated_env();
        let tmp = TempDir::new("failfetch");
        let dir = tmp.path.join("vault");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("note.md"), "valuable\n").unwrap();
        let missing_remote = path_str(&tmp.path.join("missing-remote.git"));
        set_remote(&dir, &missing_remote).expect("set unreachable remote");

        let err = sync_vault(&dir, None, None).expect_err("unreachable remote must fail");
        match err {
            SyncError::Git(msg) => assert!(!msg.is_empty()),
            other => panic!("expected Git error, got {:?}", other),
        }

        // The local commit with the change must already exist.
        let subject = git_stdout(&["log", "-1", "--pretty=%s"], Some(&dir));
        assert!(
            subject.contains("CapsuleCraft: vault sync"),
            "unexpected subject: {subject}"
        );
        assert_eq!(
            git_stdout(&["show", "HEAD:note.md"], Some(&dir)),
            "valuable"
        );
        let porcelain = git_stdout(&["status", "--porcelain"], Some(&dir));
        assert!(
            porcelain.is_empty(),
            "worktree should be clean: {porcelain}"
        );
    }

    #[test]
    fn git_sync_status_offline_and_after_sync() {
        let _env = isolated_env();
        let tmp = TempDir::new("status");

        let plain = tmp.path.join("plain");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("a.md"), "a\n").unwrap();
        let st = sync_status(&plain);
        assert!(!st.is_repo);
        assert!(st.error.is_none());

        let missing = tmp.path.join("missing");
        let st_missing = sync_status(&missing);
        assert!(!st_missing.is_repo);
        assert!(st_missing.error.is_none());

        let (_bare, bare_s) = init_bare(&tmp.path, "remote.git");
        let dir = tmp.path.join("vault");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("note.md"), "v1\n").unwrap();
        set_remote(&dir, &bare_s).unwrap();

        let before = sync_status(&dir);
        assert!(before.is_repo);
        assert!(before.has_remote);
        assert_eq!(before.remote_url, bare_s);
        assert!(before.dirty, "untracked file should mark dirty");

        let out = sync_vault(&dir, None, None).expect("sync");
        let after = sync_status(&dir);
        assert!(after.is_repo);
        assert!(after.has_remote);
        assert_eq!(after.remote_url, bare_s);
        assert_eq!(after.branch, out.branch);
        assert!(!after.dirty);
        assert_eq!(after.ahead, 0);
        assert_eq!(after.behind, 0);
        assert!(after.last_sync.is_some());
        assert!(after.error.is_none());
        let indicator = after.indicator();
        assert!(indicator.starts_with("git: "), "indicator: {indicator}");
        assert!(indicator.is_ascii(), "indicator must be ascii: {indicator}");

        fs::write(dir.join("note.md"), "v2\n").unwrap();
        let edited = sync_status(&dir);
        assert!(edited.dirty);
        assert!(edited.indicator().contains("dirty"));

        // Offline status with an unreachable remote must not error or hang.
        let bad = tmp.path.join("bad");
        fs::create_dir_all(&bad).unwrap();
        let missing_remote = path_str(&tmp.path.join("no-such.git"));
        set_remote(&bad, &missing_remote).unwrap();
        fs::write(bad.join("b.md"), "b\n").unwrap();
        let st_bad = sync_status(&bad);
        assert!(st_bad.is_repo);
        assert!(st_bad.has_remote);
        assert!(st_bad.dirty);
        assert!(st_bad.error.is_none());

        // Detached HEAD must not panic and yields empty/HEAD branch.
        git_stdout(&["checkout", "--detach", "-q", "HEAD"], Some(&dir));
        let detached = sync_status(&dir);
        assert!(detached.is_repo);
        assert!(detached.branch.is_empty() || detached.branch == "HEAD");
        assert!(detached.error.is_none());
    }
}
