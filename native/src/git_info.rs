//! Wave 4 (B9): optional local git awareness.
//!
//! Shells out to the `git` binary already on the user's PATH via
//! [`std::process::Command`] — no git crate, no bundled libraries, and git is
//! never a required dependency. Every entry point degrades softly:
//!
//! - git missing / not a work tree → `None` (queries) or `Err(..)` (commit);
//! - clean tree / nothing staged → `Ok(CommitResult { committed: false, .. })`;
//! - unexpected git failure → `None` / `Err(..)` with captured output, never a panic.
//!
//! Used by wave 5 wiring (MIME view page history, "commit vault" palette
//! action, sidebar "changed since last commit" badge).

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Hard ceiling for the patch text returned by [`page_diff`] (bytes, before the
/// truncation marker). Keeps the MIME view responsive on huge diffs.
pub const MAX_DIFF_BYTES: usize = 64 * 1024;

/// Marker appended when a diff is cut at [`MAX_DIFF_BYTES`].
pub const DIFF_TRUNCATION_MARKER: &str = "\n... (diff truncated)\n";

/// One line of `git status --porcelain=v1`.
///
/// `code` is the raw two-character `XY` status (`X` = index/worktree side of
/// the change, e.g. `" M"`, `"??"`, `"R "`, `"A "`). For renames/copies `path`
/// is the new path and `orig_path` holds the old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusEntry {
    /// Two-character porcelain status code (`XY`), verbatim from git.
    pub code: String,
    /// Path relative to the repository root, lossy UTF-8 (forward slashes).
    pub path: String,
    /// Previous path for renames/copies (`old -> new`); `None` otherwise.
    pub orig_path: Option<String>,
    /// True when the index (staged) side `X` reports a change.
    pub staged: bool,
}

/// One commit from [`page_history`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    /// Full 40-char (or SHA-256) commit hash (`%H`).
    pub hash: String,
    /// Author name (`%an`).
    pub author: String,
    /// Author date, strict ISO 8601 (`%aI`).
    pub date: String,
    /// First line of the commit message (`%s`).
    pub subject: String,
}

/// Outcome of [`commit_vault`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitResult {
    /// False when there was nothing to commit (clean tree / nothing staged).
    pub committed: bool,
    /// Short `HEAD` hash after a successful commit (`git rev-parse --short HEAD`).
    pub hash: Option<String>,
    /// Captured stdout of `git commit` (empty when nothing was committed).
    pub stdout: String,
    /// Captured stderr of `git commit` (warnings, nothing-to-commit hints).
    pub stderr: String,
}

/// Result of running a git command with the module's safe environment.
struct GitOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

/// True when a usable `git` binary answers on PATH. Cached for the process
/// lifetime via [`OnceLock`]; the check is a single `git --version` call.
pub fn git_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        run_program("git", None, &["--version"])
            .map(|out| out.success)
            .unwrap_or(false)
    })
}

/// Spawn `program` with the environment this module always wants:
/// `GIT_TERMINAL_PROMPT=0` (never block on credentials), `GIT_OPTIONAL_LOCKS=0`
/// (read-only commands take no locks), `LC_ALL=C` (stable, parseable output),
/// stdin closed, and no console window on Windows. Returns `None` when the
/// process cannot be spawned at all (binary missing).
fn run_program(program: &str, cwd: Option<&Path>, args: &[&str]) -> Option<GitOutput> {
    let mut cmd = Command::new(program);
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
    if let Some(dir) = cwd {
        cmd.arg("-C").arg(dir);
    }
    // `core.quotepath=false` keeps non-ASCII paths unquoted in status/log.
    cmd.arg("-c").arg("core.quotepath=false").args(args);
    let output: Output = cmd.output().ok()?;
    Some(GitOutput {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Run `git -C <dir> <args>`; `None` only when git cannot be spawned.
fn run_git(dir: &Path, args: &[&str]) -> Option<GitOutput> {
    run_program("git", Some(dir), args)
}

/// True when `dir` exists and is inside a git work tree
/// (`git rev-parse --is-inside-work-tree` → `true`). Bare repositories and
/// non-repositories answer false; never panics.
pub fn is_repo(dir: &Path) -> bool {
    if !git_available() || !dir.is_dir() {
        return false;
    }
    match run_git(dir, &["rev-parse", "--is-inside-work-tree"]) {
        Some(out) => out.success && out.stdout.trim() == "true",
        None => false,
    }
}

/// Working-tree status (`git status --porcelain=v1 --untracked-files=all`).
/// `None` when git is unavailable, `dir` is not a work tree, or git fails.
pub fn status(dir: &Path) -> Option<Vec<GitStatusEntry>> {
    if !is_repo(dir) {
        return None;
    }
    let out = run_git(dir, &["status", "--porcelain=v1", "--untracked-files=all"])?;
    if !out.success {
        return None;
    }
    Some(parse_status_porcelain(&out.stdout))
}

/// Parse `git status --porcelain=v1` text. Handles CRLF, rename/copy lines
/// (`old -> new`) and skips blank/malformed lines. Paths stay lossy UTF-8.
pub fn parse_status_porcelain(text: &str) -> Vec<GitStatusEntry> {
    let mut entries = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let bytes = line.as_bytes();
        // "XY path": two ASCII status chars, a space, then the path.
        if bytes.len() < 4 || bytes[2] != b' ' {
            continue;
        }
        let x = bytes[0];
        let y = bytes[1];
        let code = String::from_utf8_lossy(&bytes[..2]).into_owned();
        let rest = &line[3..];
        let (path, orig_path) =
            if matches!(x, b'R' | b'C' | b'r' | b'c') || matches!(y, b'R' | b'C' | b'r' | b'c') {
                match rest.split_once(" -> ") {
                    Some((old, new)) => (new.to_string(), Some(old.to_string())),
                    None => (rest.to_string(), None),
                }
            } else {
                (rest.to_string(), None)
            };
        // Untracked (`??`) and ignored (`!!`) entries are not staged.
        let staged = x != b' ' && x != b'?' && x != b'!';
        entries.push(GitStatusEntry {
            code,
            path,
            orig_path,
            staged,
        });
    }
    entries
}

/// Commit history for one file (`git log --follow --format=%H%x1f%an%x1f%aI%x1f%s -- <path>`).
///
/// The path is relative to the repository root. At most `limit` commits are
/// returned (git itself is bounded with `--max-count`); `limit == 0` yields an
/// empty list in a repo. `None` when git is unavailable / not a repo / the
/// command fails; a repo with no commits yet yields `Some(vec![])`.
pub fn page_history(dir: &Path, rel_path: &Path, limit: usize) -> Option<Vec<GitCommit>> {
    if !is_repo(dir) {
        return None;
    }
    if limit == 0 {
        return Some(Vec::new());
    }
    let rel = git_path(rel_path);
    if rel.is_empty() {
        return None;
    }
    // Bound git's work too, and cap absurd caller values.
    let max_count = limit.min(10_000).to_string();
    let out = run_git(
        dir,
        &[
            "log",
            "--follow",
            "--no-color",
            "--max-count",
            &max_count,
            "--format=%H%x1f%an%x1f%aI%x1f%s",
            "--",
            &rel,
        ],
    )?;
    if !out.success {
        // An unborn HEAD (fresh repo, no commits yet) is not an error for us.
        let err = out.stderr.to_ascii_lowercase();
        if err.contains("does not have any commits yet") || err.contains("unknown revision") {
            return Some(Vec::new());
        }
        return None;
    }
    Some(parse_log(&out.stdout, limit))
}

/// Parse `%H%x1f%an%x1f%aI%x1f%s` log lines; malformed lines are skipped.
fn parse_log(text: &str, limit: usize) -> Vec<GitCommit> {
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\x1f');
            let hash = parts.next()?.trim().to_string();
            let author = parts.next()?.to_string();
            let date = parts.next()?.to_string();
            let subject = parts.next()?.to_string();
            if hash.is_empty() || author.is_empty() && date.is_empty() {
                return None;
            }
            Some(GitCommit {
                hash,
                author,
                date,
                subject,
            })
        })
        .take(limit)
        .collect()
}

/// Patch for one file at one commit:
/// `git show --stat --patch --no-color --format= <commit> -- <path>`.
///
/// The commit header is suppressed (`--format=`), output is truncated to
/// [`MAX_DIFF_BYTES`] on a char boundary, and invalid/missing revisions or
/// paths yield `None` instead of panicking.
pub fn page_diff(dir: &Path, rel_path: &Path, commit: &str) -> Option<String> {
    if !is_repo(dir) {
        return None;
    }
    let commit = commit.trim();
    if !is_safe_revision(commit) {
        return None;
    }
    let rel = git_path(rel_path);
    if rel.is_empty() {
        return None;
    }
    let out = run_git(
        dir,
        &[
            "show",
            "--stat",
            "--patch",
            "--no-color",
            "--format=",
            commit,
            "--",
            &rel,
        ],
    )?;
    if !out.success {
        return None;
    }
    Some(truncate_diff(&out.stdout))
}

/// Reject revision strings that could be parsed as options or smuggle extra
/// arguments (leading `-`, whitespace, control chars, empty).
fn is_safe_revision(rev: &str) -> bool {
    if rev.is_empty() || rev.len() > 256 {
        return false;
    }
    let mut chars = rev.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    rev.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '-' | '_' | '.' | '/' | '^' | '~' | '@' | '{' | '}' | ':')
    })
}

/// Cut `text` to at most [`MAX_DIFF_BYTES`] bytes on a UTF-8 char boundary and
/// append [`DIFF_TRUNCATION_MARKER`]. Short text is returned unchanged.
pub fn truncate_diff(text: &str) -> String {
    if text.len() <= MAX_DIFF_BYTES {
        return text.to_string();
    }
    let mut end = MAX_DIFF_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + DIFF_TRUNCATION_MARKER.len());
    out.push_str(&text[..end]);
    out.push_str(DIFF_TRUNCATION_MARKER);
    out
}

/// Relative path in git's slash form (lossy UTF-8). On Windows backslashes
/// from `Path` are normalised; on Unix a backslash is a valid filename byte
/// and is preserved.
fn git_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    {
        s.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        s.into_owned()
    }
}

/// Convenience: paths (relative to the repo root) that are new, modified,
/// renamed, deleted, or untracked. Same soft semantics as [`status`].
pub fn changed_paths(dir: &Path) -> Option<Vec<String>> {
    status(dir).map(|entries| entries.into_iter().map(|e| e.path).collect())
}

/// Stage everything (`git add -A`) and commit with `message`.
///
/// - Nothing to commit (clean tree, or nothing left staged after `add -A`) →
///   `Ok(CommitResult { committed: false, .. })`.
/// - Git missing / `dir` not a work tree / empty message / git failure →
///   `Err(String)` carrying git's stdout+stderr where available.
/// - Success → `Ok(CommitResult { committed: true, hash: Some(short_hash), .. })`.
///
/// Only touches the index and `HEAD` of `dir`; never pushes or fetches.
pub fn commit_vault(dir: &Path, message: &str) -> Result<CommitResult, String> {
    if !git_available() {
        return Err("git is not available on PATH".to_string());
    }
    if !is_repo(dir) {
        return Err(format!("not a git work tree: {}", dir.display()));
    }
    if message.trim().is_empty() {
        return Err("commit message is empty".to_string());
    }
    let entries = status(dir).ok_or_else(|| format!("git status failed in {}", dir.display()))?;
    if entries.is_empty() {
        return Ok(CommitResult {
            committed: false,
            hash: None,
            stdout: String::new(),
            stderr: String::new(),
        });
    }
    let add = run_git(dir, &["add", "-A"]).ok_or_else(|| "failed to spawn git add".to_string())?;
    if !add.success {
        return Err(format!(
            "git add -A failed: {}",
            format_output(&add.stdout, &add.stderr)
        ));
    }
    // `git diff --cached --quiet`: exit 0 = nothing staged, exit 1 = staged diff.
    if let Some(diff) = run_git(dir, &["diff", "--cached", "--quiet"]) {
        if diff.success {
            return Ok(CommitResult {
                committed: false,
                hash: None,
                stdout: String::new(),
                stderr: String::new(),
            });
        }
    }
    let commit = run_git(dir, &["commit", "-m", message])
        .ok_or_else(|| "failed to spawn git commit".to_string())?;
    if !commit.success {
        let combined = format_output(&commit.stdout, &commit.stderr);
        let lower = combined.to_ascii_lowercase();
        // Race / ignored-content fallbacks: treat "nothing to commit" as soft Ok.
        if lower.contains("nothing to commit") || lower.contains("no changes added to commit") {
            return Ok(CommitResult {
                committed: false,
                hash: None,
                stdout: commit.stdout,
                stderr: commit.stderr,
            });
        }
        return Err(format!("git commit failed: {}", combined.trim()));
    }
    let hash = run_git(dir, &["rev-parse", "--short", "HEAD"])
        .filter(|o| o.success)
        .map(|o| o.stdout.trim().to_string())
        .filter(|h| !h.is_empty());
    Ok(CommitResult {
        committed: true,
        hash,
        stdout: commit.stdout,
        stderr: commit.stderr,
    })
}

/// Join stdout and stderr for error messages without losing either stream.
fn format_output(stdout: &str, stderr: &str) -> String {
    match (stdout.trim(), stderr.trim()) {
        ("", "") => String::new(),
        ("", err) => err.to_string(),
        (out, "") => out.to_string(),
        (out, err) => format!("{out}\n{err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_ID: AtomicU32 = AtomicU32::new(0);

    /// Self-cleaning temp directory with a unique name.
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "capsule_git_info_{}_{}_{}_{}",
                tag,
                std::process::id(),
                nanos,
                id
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn git_ok(dir: &Path, args: &[&str]) -> String {
        let out = run_git(dir, args).expect("git spawns");
        assert!(
            out.success,
            "git {:?} failed: stdout={:?} stderr={:?}",
            args, out.stdout, out.stderr
        );
        out.stdout
    }

    #[test]
    fn diff_truncation_is_char_safe() {
        assert_eq!(truncate_diff("short"), "short");
        let exact = "a".repeat(MAX_DIFF_BYTES);
        assert_eq!(truncate_diff(&exact), exact);

        // 2-byte Cyrillic chars: a naive byte cut would split a codepoint.
        let big = "ж".repeat(MAX_DIFF_BYTES / 2 + 100);
        assert!(big.len() > MAX_DIFF_BYTES);
        let cut = truncate_diff(&big);
        assert!(cut.ends_with(DIFF_TRUNCATION_MARKER));
        let body = cut.strip_suffix(DIFF_TRUNCATION_MARKER).unwrap();
        assert!(body.len() <= MAX_DIFF_BYTES);
        assert!(body.len() >= MAX_DIFF_BYTES - 2);
        assert!(body.chars().all(|c| c == 'ж'));
        assert!(!body.is_empty());

        // Odd-length prefix forces the boundary walk back one byte.
        let odd = format!("a{}", "ж".repeat(MAX_DIFF_BYTES / 2 + 100));
        let cut = truncate_diff(&odd);
        let body = cut.strip_suffix(DIFF_TRUNCATION_MARKER).unwrap();
        assert!(body.len() <= MAX_DIFF_BYTES);
        assert!(body.is_char_boundary(body.len()));
    }

    #[test]
    fn porcelain_parser_handles_crlf_renames_and_garbage() {
        let text = " M b.txt\r\n?? new file.txt\nR  old.txt -> renamed.txt\nA  staged.txt\n\nshort\n?? \u{00e9}\u{00e8}.txt\n";
        let entries = parse_status_porcelain(text);
        assert_eq!(entries.len(), 5);
        assert_eq!(
            entries[0],
            GitStatusEntry {
                code: " M".into(),
                path: "b.txt".into(),
                orig_path: None,
                staged: false,
            }
        );
        assert_eq!(
            entries[1],
            GitStatusEntry {
                code: "??".into(),
                path: "new file.txt".into(),
                orig_path: None,
                staged: false,
            }
        );
        assert_eq!(
            entries[2],
            GitStatusEntry {
                code: "R ".into(),
                path: "renamed.txt".into(),
                orig_path: Some("old.txt".into()),
                staged: true,
            }
        );
        assert_eq!(
            entries[3],
            GitStatusEntry {
                code: "A ".into(),
                path: "staged.txt".into(),
                orig_path: None,
                staged: true,
            }
        );
        assert_eq!(entries[4].path, "\u{00e9}\u{00e8}.txt");
        assert!(!entries[4].staged);
        assert!(parse_status_porcelain("").is_empty());
        assert!(parse_status_porcelain("\n\n").is_empty());
    }

    #[test]
    fn revision_guard_rejects_options_and_junk() {
        for bad in [
            "",
            "   ",
            "-n",
            "--output=x",
            "HEAD --all",
            "HEAD\n",
            "dead beef",
        ] {
            assert!(!is_safe_revision(bad), "should reject {:?}", bad);
        }
        for good in [
            "HEAD",
            "HEAD~1",
            "HEAD@{1}",
            "v2.14.0",
            "8d2bfac",
            "abc123^{commit}",
            "main",
        ] {
            assert!(is_safe_revision(good), "should accept {:?}", good);
        }
    }

    #[test]
    fn missing_git_binary_yields_none_not_panic() {
        let out = run_program("capsulecraft-no-such-git-binary", None, &["--version"]);
        assert!(out.is_none());
        let tmp = TempDir::new("missingbin");
        assert!(!is_repo(tmp.path()));
    }

    #[test]
    fn non_repo_and_missing_dirs_degrade_softly() {
        let tmp = TempDir::new("nonrepo");
        assert!(!is_repo(tmp.path()));
        assert!(status(tmp.path()).is_none());
        assert!(page_history(tmp.path(), Path::new("page.eml"), 10).is_none());
        assert!(page_diff(tmp.path(), Path::new("page.eml"), "HEAD").is_none());
        assert!(changed_paths(tmp.path()).is_none());
        assert!(commit_vault(tmp.path(), "msg").is_err());

        let missing = tmp.path().join("does-not-exist");
        assert!(!is_repo(&missing));
        assert!(status(&missing).is_none());
        assert!(page_history(&missing, Path::new("page.eml"), 10).is_none());
        assert!(page_diff(&missing, Path::new("page.eml"), "HEAD").is_none());
        assert!(changed_paths(&missing).is_none());
        assert!(commit_vault(&missing, "msg").is_err());
    }

    #[test]
    fn local_repo_status_history_diff_and_commit() {
        if !git_available() {
            // Soft contract without git: everything degrades, nothing panics.
            let tmp = TempDir::new("nogit");
            assert!(status(tmp.path()).is_none());
            assert!(page_history(tmp.path(), Path::new("a.txt"), 5).is_none());
            assert!(page_diff(tmp.path(), Path::new("a.txt"), "HEAD").is_none());
            assert!(changed_paths(tmp.path()).is_none());
            assert!(commit_vault(tmp.path(), "msg").is_err());
            return;
        }

        let tmp = TempDir::new("repo");
        let dir = tmp.path();
        git_ok(dir, &["init", "-q"]);
        for (key, value) in [
            ("user.name", "Capsule Test"),
            ("user.email", "capsule@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.quotepath", "false"),
        ] {
            git_ok(dir, &["config", "--local", key, value]);
        }
        assert!(is_repo(dir));

        // Fresh repo: no entries, no commits yet → empty history, no diff.
        assert!(status(dir).expect("status in fresh repo").is_empty());
        assert_eq!(page_history(dir, Path::new("a.txt"), 5), Some(Vec::new()));
        assert!(page_diff(dir, Path::new("a.txt"), "HEAD").is_none());
        assert!(commit_vault(dir, "   ").is_err(), "empty message rejected");
        let clean = commit_vault(dir, "nothing yet").expect("clean tree is soft Ok");
        assert!(!clean.committed);
        assert!(clean.hash.is_none());

        // First commit through commit_vault.
        fs::write(dir.join("a.txt"), "alpha\n").unwrap();
        fs::write(dir.join("b.txt"), "beta\n").unwrap();
        let first = commit_vault(dir, "initial commit").expect("first commit");
        assert!(
            first.committed,
            "stdout={:?} stderr={:?}",
            first.stdout, first.stderr
        );
        let first_short = first.hash.clone().expect("short hash after commit");
        assert!(first_short.len() >= 7);
        assert!(status(dir).unwrap().is_empty());
        let noop = commit_vault(dir, "nothing changed").expect("clean tree is soft Ok");
        assert!(!noop.committed);

        // Modify b, add untracked c, stage a rename.
        fs::write(dir.join("b.txt"), "beta changed\n").unwrap();
        fs::write(dir.join("c.txt"), "untracked\n").unwrap();
        git_ok(dir, &["mv", "a.txt", "renamed.txt"]);

        let entries = status(dir).expect("status after edits");
        let find = |path: &str| -> &GitStatusEntry {
            entries
                .iter()
                .find(|e| e.path == path)
                .unwrap_or_else(|| panic!("missing {path} in {entries:?}"))
        };
        let b = find("b.txt");
        assert_eq!(b.code, " M");
        assert!(!b.staged);
        assert_eq!(b.orig_path, None);
        let c = find("c.txt");
        assert_eq!(c.code, "??");
        assert!(!c.staged);
        let ren = find("renamed.txt");
        assert!(ren.staged);
        assert!(ren.code.starts_with('R'), "code={:?}", ren.code);
        assert_eq!(ren.orig_path.as_deref(), Some("a.txt"));
        assert!(!entries.iter().any(|e| e.path == "a.txt"));

        let changed = changed_paths(dir).expect("changed paths");
        for want in ["b.txt", "c.txt", "renamed.txt"] {
            assert!(
                changed.iter().any(|p| p == want),
                "expected {want} in {changed:?}"
            );
        }

        // History: one commit for b.txt, full hash, author, ISO date, subject.
        let hist = page_history(dir, Path::new("b.txt"), 10).expect("history");
        assert_eq!(hist.len(), 1, "hist={hist:?}");
        assert_eq!(hist[0].hash.len(), 40);
        assert!(hist[0].hash.starts_with(&first_short));
        assert_eq!(hist[0].author, "Capsule Test");
        assert_eq!(hist[0].subject, "initial commit");
        assert!(hist[0].date.starts_with("20"));
        assert!(hist[0].date.contains('T'), "ISO date: {:?}", hist[0].date);

        // Diff: stat + patch for the file, no commit header (--format=).
        let diff = page_diff(dir, Path::new("b.txt"), &hist[0].hash).expect("diff");
        assert!(diff.contains("+beta"), "diff={diff}");
        assert!(diff.contains("b.txt"), "diff={diff}");
        assert!(
            diff.contains("1 file changed"),
            "stat header missing: {diff}"
        );
        assert!(
            !diff.contains("initial commit"),
            "commit header leaked: {diff}"
        );

        // Commit pending changes, then verify history order and limit.
        let second = commit_vault(dir, "update beta and rename").expect("second commit");
        assert!(
            second.committed,
            "stdout={:?} stderr={:?}",
            second.stdout, second.stderr
        );
        assert!(status(dir).unwrap().is_empty());

        let hist = page_history(dir, Path::new("b.txt"), 10).expect("history after 2nd");
        assert_eq!(hist.len(), 2, "hist={hist:?}");
        assert_eq!(hist[0].subject, "update beta and rename");
        assert_eq!(hist[1].subject, "initial commit");
        let latest = page_history(dir, Path::new("b.txt"), 1).expect("limited history");
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].subject, "update beta and rename");
        assert_eq!(page_history(dir, Path::new("b.txt"), 0), Some(Vec::new()));

        // --follow walks the rename: renamed.txt sees both commits.
        let renamed_hist = page_history(dir, Path::new("renamed.txt"), 10).expect("rename history");
        assert_eq!(
            renamed_hist.len(),
            2,
            "--follow should include the pre-rename commit: {renamed_hist:?}"
        );
        assert_eq!(renamed_hist[1].subject, "initial commit");

        // Unknown paths are soft, not errors.
        assert_eq!(
            page_history(dir, Path::new("missing.txt"), 5),
            Some(Vec::new())
        );
        match page_diff(dir, Path::new("missing.txt"), &hist[0].hash) {
            None => {}
            Some(text) => assert!(text.is_empty(), "unexpected diff: {text:?}"),
        }

        // Bad revisions never panic and never reach git as options.
        assert!(page_diff(dir, Path::new("b.txt"), "").is_none());
        assert!(page_diff(dir, Path::new("b.txt"), "--output=x").is_none());
        assert!(page_diff(
            dir,
            Path::new("b.txt"),
            "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
        )
        .is_none());

        // A subdirectory inside the work tree is still a repo.
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        assert!(is_repo(&sub));
        assert!(!is_repo(&sub.join("nope")));
    }
}


/// Five-second memo of [`page_history`] for the MIME view: a frame loop must
/// not spawn `git log` on every repaint, but a fresh commit should show up
/// almost immediately. Keyed by (vault dir, vault-relative path, limit).
pub fn page_history_cached(dir: &Path, rel_path: &Path, limit: usize) -> Option<Vec<GitCommit>> {
    const TTL: Duration = Duration::from_secs(5);
    static CACHE: OnceLock<Mutex<Vec<(PathBuf, PathBuf, usize, Instant, Vec<GitCommit>)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let now = Instant::now();
    if let Ok(mut guard) = cache.lock() {
        if let Some((_, _, _, at, commits)) = guard.iter().find(|(d, p, l, at, _)| {
            d == dir && p == rel_path && *l == limit && now.saturating_duration_since(*at) < TTL
        }) {
            return Some(commits.clone());
        }
        guard.retain(|(_, _, _, at, _)| now.saturating_duration_since(*at) < TTL);
    }
    let commits = page_history(dir, rel_path, limit)?;
    if let Ok(mut guard) = cache.lock() {
        guard.retain(|(d, p, l, _, _)| !(d == dir && p == rel_path && *l == limit));
        guard.push((dir.to_path_buf(), rel_path.to_path_buf(), limit, now, commits.clone()));
        if guard.len() > 32 {
            guard.remove(0);
        }
    }
    Some(commits)
}
