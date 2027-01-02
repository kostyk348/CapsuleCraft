//! Live vault folder watching.
//!
//! The Tauri build watches the vault so files edited outside the app appear
//! without a restart; the native shell needs the same courtesy. The watcher
//! runs on its own thread and only reports *that* something changed — the
//! shell decides when a reload is safe (never while there are unsaved edits,
//! and never immediately after its own writes).

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use notify::{RecursiveMode, Watcher};

type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// A running watcher over one vault folder.
pub struct VaultWatch {
    receiver: Receiver<()>,
    /// UI wake callback: called from the watcher thread when an `.eml`
    /// changed, so an idle window repaints without polling.
    wake: Arc<Mutex<Option<WakeCallback>>>,
    /// Dropping this stops the watcher thread.
    _watcher: notify::RecommendedWatcher,
}

impl VaultWatch {
    /// Watch `dir` for `.eml` changes. `None` when the platform refuses to
    /// watch the folder (network shares, permission problems) — the app then
    /// behaves exactly as before, with the manual Reload button.
    pub fn start(dir: &Path) -> Option<Self> {
        Self::start_inner(dir, None)
    }

    /// Like [`Self::start`], but wakes the UI immediately when a change
    /// arrives (usually `move || ctx.request_repaint()`).
    #[allow(dead_code)]
    pub fn start_with_wake<F>(dir: &Path, wake: F) -> Option<Self>
    where
        F: Fn() + Send + Sync + 'static,
    {
        Self::start_inner(dir, Some(Arc::new(wake)))
    }

    fn start_inner(dir: &Path, wake: Option<WakeCallback>) -> Option<Self> {
        let (sender, receiver) = channel();
        let wake_slot: Arc<Mutex<Option<WakeCallback>>> = Arc::new(Mutex::new(wake));
        let wake_for_watcher = Arc::clone(&wake_slot);
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let Ok(event) = result else {
                    return;
                };
                if event.paths.iter().any(|path| is_eml(path)) {
                    let _ = sender.send(());
                    let wake = wake_for_watcher
                        .lock()
                        .ok()
                        .and_then(|guard| guard.clone());
                    if let Some(wake) = wake {
                        wake();
                    }
                }
            })
            .ok()?;
        watcher.watch(dir, RecursiveMode::Recursive).ok()?;
        Some(Self {
            receiver,
            wake: wake_slot,
            _watcher: watcher,
        })
    }

    /// Attach (or replace) the UI wake callback without restarting the
    /// watcher thread. Safe to call repeatedly; the latest callback wins.
    pub fn set_wake<F>(&self, wake: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        if let Ok(mut slot) = self.wake.lock() {
            *slot = Some(Arc::new(wake));
        }
    }

    /// Drain pending events; `true` when at least one `.eml` changed.
    pub fn changed(&self) -> bool {
        let mut changed = false;
        loop {
            match self.receiver.try_recv() {
                Ok(()) => changed = true,
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        changed
    }
}

/// Page files matter: plaintext `.eml` and encrypted `.eml.asc`/`.asc`
/// (locks and unlocks must refresh the tree even when done outside the app);
/// editor temp files and `.DS_Store` do not.
pub fn is_eml(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("eml") || ext.eq_ignore_ascii_case("asc"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_eml_files_count() {
        assert!(is_eml(Path::new("C:/vault/page.eml")));
        assert!(is_eml(Path::new("C:/vault/PAGE.EML")));
        assert!(is_eml(Path::new("C:/vault/page.eml.asc")));
        assert!(!is_eml(Path::new("C:/vault/page.txt")));
        assert!(!is_eml(Path::new("C:/vault/.DS_Store")));
        assert!(!is_eml(Path::new("C:/vault/page")));
    }

    #[test]
    fn reports_a_file_written_after_start() {
        let dir = std::env::temp_dir().join(format!("capsuleos-watch-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let Some(watcher) = VaultWatch::start(&dir) else {
            // Some CI containers cannot watch the filesystem; the fallback is
            // the manual reload, so this is not a failure.
            return;
        };
        assert!(!watcher.changed());
        std::fs::write(dir.join("new-page.eml"), b"Subject: test\r\n").expect("write");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut seen = false;
        while std::time::Instant::now() < deadline {
            if watcher.changed() {
                seen = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(seen, "the watcher never reported the new .eml");
    }
}
