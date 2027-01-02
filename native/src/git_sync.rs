//! #84: one-click git sync for the vault.
//!
//! Shells out to the `git` binary on PATH (never a git crate, never a hard
//! dependency). Credentials are handled exclusively by git itself (credential
//! helper / SSH agent): this module never reads, stores or logs tokens.
//!
//! Contract (implemented by the sync engine child node):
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
use std::path::Path;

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

/// Reject empty / option-like / whitespace-bearing remote URLs.
pub fn validate_remote_url(url: &str) -> Result<(), String> {
    let _ = url;
    Err("git sync is not implemented yet".to_string())
}

/// Current `origin` remote URL (`None` when not a repo or no origin).
pub fn remote_url(dir: &Path) -> Option<String> {
    let _ = dir;
    None
}

/// Set (add or update) the `origin` remote; initialises the repo when missing.
/// Returns the stored URL. Validates with [`validate_remote_url`].
pub fn set_remote(dir: &Path, url: &str) -> Result<String, String> {
    let _ = dir;
    let _ = url;
    Err("git sync is not implemented yet".to_string())
}

/// Offline status snapshot (local refs only, no network fetch).
pub fn sync_status(dir: &Path) -> SyncStatus {
    let _ = dir;
    SyncStatus {
        error: Some("git sync is not implemented yet".to_string()),
        ..SyncStatus::default()
    }
}

/// Ensure repo + commit all local changes. Never touches remotes.
pub fn commit_only(dir: &Path, message: Option<&str>) -> Result<SyncOutcome, SyncError> {
    let _ = dir;
    let _ = message;
    Err(SyncError::Git("git sync is not implemented yet".to_string()))
}

/// Full sync: ensure repo → optional set remote → commit local changes →
/// fetch → merge (ff-only / safe no-rebase merge, abort on conflict) → push.
pub fn sync_vault(
    dir: &Path,
    remote_url: Option<&str>,
    message: Option<&str>,
) -> Result<SyncOutcome, SyncError> {
    let _ = dir;
    let _ = remote_url;
    let _ = message;
    Err(SyncError::Git("git sync is not implemented yet".to_string()))
}
