use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tessel_core::SceneState;
use tessel_io::{encode_tessel_project, load_tessel_project};

use crate::ui::AsyncJobSlot;

const AUTOSAVE_DEBOUNCE: Duration = Duration::from_secs(5);
const AUTOSAVE_MIN_INTERVAL: Duration = Duration::from_secs(30);

struct AutosaveOutcome {
    revision: u64,
    generation: u64,
    result: Result<(), String>,
}

fn unique_recovery_temp_suffix() -> String {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut h = RandomState::new().build_hasher();
    h.write_u64(seq);
    h.write_u32(pid);
    h.write_u128(nanos);
    format!("{pid}.{seq}.{:016x}", h.finish())
}

/// Rejects any existing symlink along `parent` (and all ancestors beneath `std::env::temp_dir()`)
/// so `create_dir_all` / `canonicalize` cannot traverse a symlinked recovery folder (`F-07`, `N-01`).
fn reject_symlink_parent(parent: &Path) -> Result<(), String> {
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    let stop_at = std::env::temp_dir();
    let under_temp = parent.starts_with(&stop_at);
    let mut probe = parent;
    let mut checked_any_existing = false;
    loop {
        if under_temp && probe == stop_at && checked_any_existing {
            break;
        }
        match fs::symlink_metadata(probe) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing to write recovery snapshot through symlink directory '{}'",
                        probe.display()
                    ));
                }
                checked_any_existing = true;
                if !under_temp {
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.to_string()),
        }
        let Some(next) = probe.parent() else {
            break;
        };
        if next == probe || next.as_os_str().is_empty() {
            break;
        }
        probe = next;
    }
    Ok(())
}

fn write_recovery_bytes_atomic_guarded(
    path: &Path,
    bytes: &[u8],
    autosave_gen: &AtomicU64,
    expected_gen: u64,
    io_lock: &Mutex<()>,
) -> Result<bool, String> {
    if autosave_gen.load(Ordering::Acquire) != expected_gen {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            reject_symlink_parent(parent)?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            reject_symlink_parent(parent)?;
        }
    }
    let parent_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => fs::canonicalize(p).map_err(|e| e.to_string())?,
        _ => fs::canonicalize(".").map_err(|e| e.to_string())?,
    };
    let stem = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("autosave.tessel");
    let final_target = parent_dir.join(stem);
    let tmp_path = parent_dir.join(format!(".{stem}.tmp.{}", unique_recovery_temp_suffix()));

    // Write & fsync the temporary file completely outside `io_lock` so UI calls
    // (`finish_save` / `clear_recovery_snapshot`) never wait on disk flush.
    let write_tmp_res: Result<(), String> = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(err) = write_tmp_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    // Short critical section: re-check generation & symlink safety, then atomically rename.
    let committed = {
        let _guard = io_lock.lock().unwrap_or_else(|p| p.into_inner());
        if autosave_gen.load(Ordering::Acquire) != expected_gen {
            let _ = fs::remove_file(&tmp_path);
            return Ok(false);
        }
        if let Ok(meta) = fs::symlink_metadata(&final_target) {
            if meta.file_type().is_symlink() {
                let _ = fs::remove_file(&tmp_path);
                return Err("cannot overwrite symlink recovery destination".into());
            }
            if meta.is_dir() {
                let _ = fs::remove_file(&tmp_path);
                return Err("recovery destination is a directory".into());
            }
        }
        if let Err(err) = fs::rename(&tmp_path, &final_target) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.to_string());
        }
        true
    };

    #[cfg(unix)]
    if committed {
        if let Ok(dir) = fs::File::open(&parent_dir) {
            let _ = dir.sync_all();
        }
    }
    Ok(committed)
}

/// Manages native OS Save/Open `.tessel` dialogs and non-blocking debounced crash-recovery snapshots.
pub struct ProjectFileManager {
    pub current_path: Option<PathBuf>,
    pub recovery_path: PathBuf,
    last_saved_revision: u64,
    last_autosaved_revision: u64,
    last_observed_revision: u64,
    last_change_at: Instant,
    last_autosave_at: Instant,
    autosave_paused: bool,
    autosave_job: AsyncJobSlot<AutosaveOutcome>,
    autosave_gen: Arc<AtomicU64>,
    recovery_io_lock: Arc<Mutex<()>>,
}

impl Default for ProjectFileManager {
    fn default() -> Self {
        let recovery_path = std::env::temp_dir()
            .join("tessel_recovery")
            .join("autosave.tessel");
        Self::with_recovery_path(recovery_path)
    }
}

impl Drop for ProjectFileManager {
    fn drop(&mut self) {
        self.invalidate_in_flight_autosave();
    }
}

impl ProjectFileManager {
    pub fn with_recovery_path(recovery_path: PathBuf) -> Self {
        let now = Instant::now();
        Self {
            current_path: None,
            recovery_path,
            last_saved_revision: 0,
            last_autosaved_revision: 0,
            last_observed_revision: 0,
            last_change_at: now,
            last_autosave_at: now,
            autosave_paused: false,
            autosave_job: AsyncJobSlot::default(),
            autosave_gen: Arc::new(AtomicU64::new(0)),
            recovery_io_lock: Arc::new(Mutex::new(())),
        }
    }

    fn invalidate_in_flight_autosave(&self) {
        self.autosave_gen.fetch_add(1, Ordering::AcqRel);
    }

    fn remove_recovery_file_locked(&self) {
        self.invalidate_in_flight_autosave();
        let _guard = self
            .recovery_io_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _ = fs::remove_file(&self.recovery_path);
    }

    pub fn mark_baseline_revision(&mut self, revision: u64) {
        self.invalidate_in_flight_autosave();
        self.last_saved_revision = revision;
        self.last_autosaved_revision = revision;
        self.last_observed_revision = revision;
        self.last_change_at = Instant::now();
    }

    pub fn has_unsaved_changes(&self, scene_revision: u64) -> bool {
        scene_revision != self.last_saved_revision
    }

    pub fn set_autosave_paused(&mut self, paused: bool) {
        if paused && !self.autosave_paused {
            self.invalidate_in_flight_autosave();
        }
        self.autosave_paused = paused;
    }

    pub fn is_autosave_busy(&self) -> bool {
        self.autosave_job.is_busy()
    }

    pub fn has_recovery_snapshot(&self) -> bool {
        self.recovery_path.exists()
    }

    pub fn clear_recovery_snapshot(&mut self) {
        self.remove_recovery_file_locked();
    }

    pub fn load_recovery_snapshot(&mut self) -> Result<SceneState, String> {
        self.invalidate_in_flight_autosave();
        let loaded = {
            let _guard = self
                .recovery_io_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            load_tessel_project(&self.recovery_path).map_err(|e| e.to_string())?
        };
        // A recovered session has not been explicitly saved to a user file yet.
        self.current_path = None;
        self.last_saved_revision = loaded.revision.wrapping_sub(1);
        self.last_autosaved_revision = loaded.revision;
        self.last_observed_revision = loaded.revision;
        self.last_change_at = Instant::now();
        Ok(loaded)
    }

    /// Returns the remaining duration until the next debounced autosave should run,
    /// or `None` if no autosave is pending or one is already running in the background.
    pub fn next_autosave_wakeup(&self, scene_revision: u64) -> Option<Duration> {
        if self.autosave_paused
            || self.autosave_job.is_busy()
            || scene_revision == self.last_saved_revision
            || scene_revision == self.last_autosaved_revision
        {
            return None;
        }
        let now = Instant::now();
        let debounce_rem =
            AUTOSAVE_DEBOUNCE.saturating_sub(now.duration_since(self.last_change_at));
        let interval_rem =
            AUTOSAVE_MIN_INTERVAL.saturating_sub(now.duration_since(self.last_autosave_at));
        Some(debounce_rem.max(interval_rem))
    }

    pub fn finish_save(&mut self, path: PathBuf, saved_revision: u64) {
        self.current_path = Some(path);
        self.last_saved_revision = saved_revision;
        self.remove_recovery_file_locked();
    }

    pub fn finish_open(&mut self, path: PathBuf, loaded_revision: u64) {
        self.current_path = Some(path);
        self.mark_baseline_revision(loaded_revision);
    }

    /// Polls any completed background autosave and spawns a new non-blocking atomic recovery
    /// snapshot off the UI/render thread after edits settle (`AUTOSAVE_DEBOUNCE`) and at most
    /// once per `AUTOSAVE_MIN_INTERVAL`.
    pub fn tick_autosave(&mut self, scene: &SceneState) {
        match self.autosave_job.poll() {
            Ok(Some(outcome)) => {
                if outcome.generation == self.autosave_gen.load(Ordering::Acquire) {
                    match outcome.result {
                        Ok(()) => {
                            self.last_autosaved_revision = outcome.revision;
                        }
                        Err(err) => {
                            tracing::warn!("Autosave recovery snapshot failed: {err}");
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!("Autosave background task failed: {err}");
            }
        }

        let now = Instant::now();
        if scene.revision != self.last_observed_revision {
            self.last_observed_revision = scene.revision;
            self.last_change_at = now;
        }
        if self.autosave_paused
            || self.autosave_job.is_busy()
            || scene.revision == self.last_saved_revision
            || scene.revision == self.last_autosaved_revision
        {
            return;
        }
        if now.duration_since(self.last_change_at) < AUTOSAVE_DEBOUNCE {
            return;
        }
        if now.duration_since(self.last_autosave_at) < AUTOSAVE_MIN_INTERVAL {
            return;
        }

        self.last_autosave_at = now;
        let revision = scene.revision;
        let expected_gen = self.autosave_gen.load(Ordering::Acquire);
        let recovery_path = self.recovery_path.clone();
        let autosave_gen = Arc::clone(&self.autosave_gen);
        let io_lock = Arc::clone(&self.recovery_io_lock);
        let scene_snapshot = scene.clone();

        self.autosave_job.spawn(move || {
            let result = (|| -> Result<(), String> {
                if autosave_gen.load(Ordering::Acquire) != expected_gen {
                    return Ok(());
                }
                let bytes = encode_tessel_project(&scene_snapshot).map_err(|e| e.to_string())?;
                let _ = write_recovery_bytes_atomic_guarded(
                    &recovery_path,
                    &bytes,
                    &autosave_gen,
                    expected_gen,
                    &io_lock,
                )?;
                Ok(())
            })();
            AutosaveOutcome {
                revision,
                generation: expected_gen,
                result,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_io::save_tessel_project_atomic;

    fn wait_for_autosave_idle(mgr: &mut ProjectFileManager, scene: &SceneState) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while mgr.is_autosave_busy() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            mgr.tick_autosave(scene);
        }
        assert!(
            !mgr.is_autosave_busy(),
            "background autosave did not finish within timeout"
        );
    }

    #[test]
    fn paused_or_baseline_autosave_never_overwrites_existing_recovery_snapshot() {
        let dir = std::env::temp_dir().join("tessel_recovery_guard_test");
        let _ = std::fs::create_dir_all(&dir);
        let recovery_path = dir.join("autosave.tessel");
        std::fs::write(&recovery_path, b"PREVIOUS_CRASH_SNAPSHOT").unwrap();

        let mut scene = SceneState::new();
        scene.mark_modified();
        scene.mark_modified();

        let mut mgr = ProjectFileManager::with_recovery_path(recovery_path.clone());
        mgr.mark_baseline_revision(scene.revision);
        mgr.set_autosave_paused(true);
        mgr.last_autosave_at = Instant::now() - Duration::from_secs(120);

        scene.mark_modified();
        mgr.tick_autosave(&scene);
        assert!(!mgr.is_autosave_busy());
        assert_eq!(
            std::fs::read(&recovery_path).unwrap(),
            b"PREVIOUS_CRASH_SNAPSHOT"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_debounces_active_edits_and_writes_asynchronously_after_idle_delay() {
        let dir = std::env::temp_dir().join("tessel_autosave_debounce_test");
        let _ = std::fs::create_dir_all(&dir);
        let recovery_path = dir.join("autosave.tessel");
        let _ = std::fs::remove_file(&recovery_path);

        let mut scene = SceneState::new();
        let mut mgr = ProjectFileManager::with_recovery_path(recovery_path.clone());
        mgr.mark_baseline_revision(scene.revision);
        mgr.last_autosave_at = Instant::now() - Duration::from_secs(60);

        scene.mark_modified();
        mgr.tick_autosave(&scene);
        assert!(!mgr.is_autosave_busy());
        assert!(!recovery_path.exists());

        mgr.last_change_at = Instant::now() - (AUTOSAVE_DEBOUNCE + Duration::from_secs(1));
        mgr.tick_autosave(&scene);
        wait_for_autosave_idle(&mut mgr, &scene);
        assert!(recovery_path.exists());
        assert!(mgr.has_unsaved_changes(scene.revision));
        assert!(mgr.next_autosave_wakeup(scene.revision).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_generation_never_resurrects_cleared_recovery_snapshot() {
        let dir = std::env::temp_dir().join(format!(
            "tessel_autosave_stale_guard_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let recovery_path = dir.join("autosave.tessel");
        let _ = std::fs::remove_file(&recovery_path);

        let gen = AtomicU64::new(1);
        let io_lock = Mutex::new(());
        gen.store(2, Ordering::Release);
        let committed =
            write_recovery_bytes_atomic_guarded(&recovery_path, b"STALE", &gen, 1, &io_lock)
                .unwrap();
        assert!(!committed);
        assert!(!recovery_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn recovery_writer_rejects_symlink_parent_directory() {
        let base = std::env::temp_dir().join(format!(
            "tessel_autosave_symlink_parent_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let target_dir = base.join("outside");
        std::fs::create_dir_all(&target_dir).unwrap();
        let link_dir = base.join("recovery_link");
        std::os::unix::fs::symlink(&target_dir, &link_dir).unwrap();

        let recovery_path = link_dir.join("autosave.tessel");
        let gen = AtomicU64::new(0);
        let io_lock = Mutex::new(());
        let res = write_recovery_bytes_atomic_guarded(&recovery_path, b"DATA", &gen, 0, &io_lock);
        assert!(res.is_err());
        assert!(!target_dir.join("autosave.tessel").exists());

        // Also reject nested real subdirectories under a symlinked grandparent (`N-01`).
        std::fs::create_dir_all(target_dir.join("cache/recovery")).unwrap();
        let nested_recovery = link_dir.join("cache/recovery/autosave.tessel");
        let res_nested =
            write_recovery_bytes_atomic_guarded(&nested_recovery, b"DATA", &gen, 0, &io_lock);
        assert!(res_nested.is_err());
        assert!(!target_dir.join("cache/recovery/autosave.tessel").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn load_recovery_snapshot_marks_scene_unsaved_and_clears_current_path() {
        let dir = std::env::temp_dir().join("tessel_recovery_unsaved_test");
        let _ = std::fs::create_dir_all(&dir);
        let recovery_path = dir.join("autosave.tessel");

        let mut scene = SceneState::new();
        scene.mark_modified();
        save_tessel_project_atomic(&recovery_path, &scene).unwrap();

        let mut mgr = ProjectFileManager::with_recovery_path(recovery_path.clone());
        mgr.current_path = Some(dir.join("old.tessel"));
        let loaded = mgr.load_recovery_snapshot().unwrap();

        assert!(mgr.current_path.is_none());
        assert!(mgr.has_unsaved_changes(loaded.revision));
        assert!(mgr.next_autosave_wakeup(loaded.revision).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
