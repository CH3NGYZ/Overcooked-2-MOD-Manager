//! Background map-resource conversion queue. Exit cancels work and joins active transactions.
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tauri::Emitter;

#[derive(Clone, Default, serde::Serialize)]
pub(crate) struct Progress {
    pub done: usize,
    pub total: usize,
    pub converted: usize,
    pub skipped: usize,
    pub failed: usize,
    pub percent: usize,
    pub current: String,
    pub running: bool,
    pub paused: bool,
    pub sets_done: usize,
    pub sets_total: usize,
    pub set_name: String,
    pub files_done: usize,
    pub files_total: usize,
}
pub(crate) mod common;
mod recovery;
mod replacement;
mod scheduler;
use recovery::blocks_conversion;
pub(crate) use recovery::{has_pending_recovery, ignore_recovery, list_recoveries, retry_recovery};
pub(super) use replacement::MAX_BUNDLE_BYTES;
use replacement::{hash, replace};
use scheduler::Lifecycle;
static LIFECYCLE: OnceLock<(Mutex<Lifecycle>, std::sync::Condvar)> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(0);
static CANCEL: AtomicBool = AtomicBool::new(false);
// Unknown startup state is conservative until the initial game probe completes.
static GAME_RUNNING: AtomicBool = AtomicBool::new(true);
static SCAN_REQUESTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn request_scan() {
    SCAN_REQUESTED.store(true, Ordering::SeqCst);
}

pub(crate) fn take_scan_request() -> bool {
    SCAN_REQUESTED.swap(false, Ordering::SeqCst)
}

fn lifecycle() -> &'static (Mutex<Lifecycle>, std::sync::Condvar) {
    LIFECYCLE.get_or_init(Default::default)
}

pub(crate) fn set_game_running(running: bool, app: Option<&tauri::AppHandle>) {
    let mut queue = lifecycle().0.lock().unwrap_or_else(|e| e.into_inner());
    let changed = GAME_RUNNING.swap(running, Ordering::SeqCst) != running;
    if !changed && queue.paused == running {
        return;
    }
    if running {
        queue.game_started();
        GENERATION.store(queue.generation, Ordering::SeqCst);
    }
    queue.paused = running;
    queue.progress.running = queue.running && !running && !queue.stopping();
    queue.progress.paused = queue.running && running && !queue.stopping();
    lifecycle().1.notify_all();
    if let Some(app) = app {
        let _ = app.emit("level-set-compression-progress", &queue.progress);
    }
}

fn may_convert(generation: u64) -> bool {
    !CANCEL.load(Ordering::SeqCst)
        && !GAME_RUNNING.load(Ordering::SeqCst)
        && GENERATION.load(Ordering::SeqCst) == generation
}

/// Let a failed relaunch leave the current window's compression queue usable.
pub(crate) struct ExitPause(());

impl Drop for ExitPause {
    fn drop(&mut self) {
        let (lock, wake) = lifecycle();
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.resume_after_exit() {
            CANCEL.store(false, Ordering::SeqCst);
        }
        wake.notify_all();
    }
}

/// Join workers before taking operation, which an active worker may still need.
pub(crate) fn quiesce_for_exit() -> ExitPause {
    let (lock, wake) = lifecycle();
    let guard = ExitPause(());
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    state.pause_for_exit();
    GENERATION.store(state.generation, Ordering::SeqCst);
    CANCEL.store(true, Ordering::SeqCst);
    // Idle workers may be waiting for an active set's follow-up. Cancellation
    // can leave unclaimed files in that set, so completion alone cannot wake them.
    wake.notify_all();
    while state.running {
        state = wake.wait(state).unwrap_or_else(|e| e.into_inner());
    }
    guard
}

/// The caller holds operation and keeps the pause alive through handoff.
impl ExitPause {
    pub(crate) fn restore(&self, state: &crate::app_state::AppState) -> Result<(), String> {
        if !recovery::any_pending() {
            return Ok(());
        }
        crate::mod_changes::guard::check_unscoped_write(state)?;
        let pending_count = recovery::restore_all();
        if pending_count > 0 {
            return Err(format!(
                "{} map files still require recovery; backups retained",
                pending_count
            ));
        }
        Ok(())
    }
}

struct Job {
    roots: super::LevelSetRoots,
    common: Option<common::Family>,
    valid_scan: Arc<AtomicBool>,
    cache: PathBuf,
    set: PathBuf,
    files: Vec<PathBuf>,
    signature: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
}

fn fingerprint(
    game: &Path,
    set: &Path,
    common: Option<common::Family>,
) -> Result<Vec<(PathBuf, u64, Option<std::time::SystemTime>)>, String> {
    let mut result = Vec::new();
    let files = if let Some(family) = common {
        common::paths(set, family)?
    } else {
        super::paths::collect_files(game, set)?
            .into_iter()
            .map(|relative| game.join(relative))
            .collect()
    };
    for path in files {
        let meta = fs::metadata(&path).map_err(|e| e.to_string())?;
        result.push((path, meta.len(), meta.modified().ok()));
    }
    result.sort();
    Ok(result)
}

pub(crate) fn snapshot() -> Progress {
    lifecycle()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .progress
        .clone()
}

/// Enumerate installed bundles after a completed scan or a filesystem change.
pub(crate) fn enqueue_installed(
    state: &crate::app_state::AppState,
    app: &tauri::AppHandle,
) -> Result<bool, String> {
    {
        let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
        crate::mod_changes::guard::check_unscoped_write(state)?;
    }
    let config = state.config.load_or_default();
    let info = crate::game::detect_game(&config);
    let generation = GENERATION.load(Ordering::SeqCst);
    let game = PathBuf::from(info.path.ok_or("game.notFound")?);
    if info.kitchen_running {
        request_scan();
        return Err("game.running".into());
    }
    let (snapshot, roots) = crate::mods::snapshot::level_roots(state, &game)?;
    let valid_scan = state
        .local_mod_snapshot
        .lock()
        .map_err(|_| "lock.poisoned")?
        .lease(snapshot.generation, roots.game_root())?;
    let game = roots.game_root();
    let mut sets = Vec::new();
    let mut map_roots = vec![super::disabled_root(game)];
    if let Ok(enabled) = super::levels_root(&roots) {
        map_roots.insert(0, enabled);
    }
    for root in map_roots {
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(set) = entry.path().canonicalize() else {
                continue;
            };
            if !set.starts_with(&root)
                || !set.is_dir()
                || super::scan::locate_info_file(&set).is_none()
            {
                continue;
            }
            sets.push(set);
        }
    }
    sets.sort();
    sets.dedup();
    // Enumerate outside the queue lock; no directory IO while workers publish progress.
    let common_dirs = common::directories(game, &snapshot.mods);
    log::info!(
        "地图资源优化扫描：地图目录={}，公共资源目录={:?}",
        sets.len(),
        common_dirs.iter().map(|(_, path)| path).collect::<Vec<_>>()
    );
    let jobs = sets
        .into_iter()
        .map(|set| (None, set))
        .chain(
            common_dirs
                .into_iter()
                .map(|(family, set)| (Some(family), set)),
        )
        .filter_map(|(common, set)| {
            if !may_convert(generation) || !valid_scan.load(Ordering::SeqCst) {
                return None;
            }
            let signature = fingerprint(game, &set, common).ok()?;
            let files = signature
                .iter()
                .map(|(path, _, _)| path.clone())
                .filter(|path| {
                    if blocks_conversion(path) {
                        return false;
                    }
                    let mut magic = [0u8; 8];
                    fs::File::open(path)
                        .and_then(|mut file| file.read_exact(&mut magic))
                        .is_ok()
                        && &magic == b"UnityFS\0"
                })
                .collect::<Vec<_>>();
            if files.is_empty() {
                return None;
            }
            Some((
                Job {
                    roots: roots.clone(),
                    common,
                    valid_scan: valid_scan.clone(),
                    cache: state.config.cache_dir().join("level-compression"),
                    set,
                    files,
                    signature: signature.clone(),
                },
                signature,
            ))
        })
        .collect::<Vec<_>>();
    log::info!(
        "地图资源优化入队：目录={}，UnityFS文件={}，流式转换=true",
        jobs.len(),
        jobs.iter().map(|(job, _)| job.files.len()).sum::<usize>()
    );
    let (lock, _) = lifecycle();
    let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
    if queue.stopping() || crate::archive::app_update_in_progress() {
        return Err("update.inProgress".into());
    }
    if queue.paused {
        request_scan();
        return Err("game.running".into());
    }
    if !queue.accepts(generation) || !valid_scan.load(Ordering::SeqCst) {
        if !queue.accepts(generation) {
            request_scan();
        }
        return Err("diychef.staleScan".into());
    }
    let workers = crate::concurrency::workers_from(config.map_compression_concurrency);
    for (job, signature) in jobs {
        queue.enqueue(job, signature);
    }
    if queue.running {
        return Ok(true);
    }
    if queue.pending.is_empty() {
        return Ok(false);
    }
    queue.running = true;
    queue.progress.running = true;
    let _ = app.emit("level-set-compression-progress", &queue.progress);
    drop(queue);
    let app = app.clone();
    let state = state.clone();
    tauri::async_runtime::spawn_blocking(move || {
        struct Finish(bool);
        impl Drop for Finish {
            fn drop(&mut self) {
                if !self.0 {
                    return;
                }
                let (lock, wake) = lifecycle();
                let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
                queue.running = false;
                queue.progress.running = false;
                queue.progress.paused = false;
                wake.notify_all();
            }
        }
        let mut finish = Finish(true);
        loop {
            let generation = GENERATION.load(Ordering::SeqCst);
            run_workers(&state, workers, generation, &|progress| {
                let _ = app.emit("level-set-compression-progress", progress);
            });
            let (lock, wake) = lifecycle();
            let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !queue.stopping()
                && queue.paused
                && (!queue.pending.is_empty() || queue.has_active())
            {
                queue = wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
            if !queue.stopping() && (!queue.pending.is_empty() || queue.has_active()) {
                continue;
            }
            finish.0 = false;
            queue.running = false;
            queue.progress.running = false;
            queue.progress.paused = false;
            wake.notify_all();
            let _ = app.emit("level-set-compression-progress", &queue.progress);
            break;
        }
    });
    Ok(true)
}

#[cfg(test)]
pub(crate) struct PendingRecoveryFixture {
    id: String,
}

#[cfg(test)]
impl PendingRecoveryFixture {
    pub(crate) fn new(game_root: &Path, source: &Path, backup: &Path) -> Self {
        let game_root = game_root.canonicalize().unwrap();
        let source = source.canonicalize().unwrap();
        let identity = crate::file_metadata::FileIdentity::capture(&source)
            .unwrap()
            .unwrap();
        let id = recovery::register(
            (&game_root, &source),
            backup,
            identity,
            &hash(backup).unwrap(),
            hash(&source).ok(),
            "fixture rollback failure",
        );
        Self { id }
    }
}

#[cfg(test)]
impl Drop for PendingRecoveryFixture {
    fn drop(&mut self) {
        recovery::remove_fixture(&self.id);
    }
}

fn convert(
    path: &Path,
    roots: &super::LevelSetRoots,
    common_scope: Option<(&Path, common::Family)>,
    valid_scan: &AtomicBool,
    cache: &Path,
    state: &crate::app_state::AppState,
    progress: &dyn Fn(usize, usize),
    generation: u64,
) -> Result<Option<bool>, String> {
    let game = roots.game_root();
    let may_convert = || may_convert(generation) && valid_scan.load(Ordering::SeqCst);
    if !may_convert() || blocks_conversion(path) {
        return Ok(None);
    }
    if common_scope.is_some() {
        crate::mod_changes::transaction::validate_path(path)?;
    }
    let (mut file, _) = replacement::open_existing(path, false).map_err(|e| e.to_string())?;
    let mut magic = [0u8; 8];
    if file.read_exact(&mut magic).is_err() || &magic != b"UnityFS\0" {
        return Ok(Some(false));
    }
    use crate::asset_bundle::{Recompression, recompress as bundle};
    let target = Recompression::Lz4Hc3;
    if !bundle::needs_conversion(path, target).map_err(|e| e.to_string())? {
        return Ok(Some(false));
    }
    if !may_convert() {
        return Ok(None);
    }
    fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let work = cache.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&work).map_err(|e| e.to_string())?;
    let backup = work.join("original-bundle");
    let output_path = work.join("converted-bundle");
    let staged = (|| -> Result<Option<_>, crate::asset_bundle::ParseError> {
        // Record recovery coordinates before any source modification.
        fs::write(work.join("source.txt"), path.to_string_lossy().as_bytes())?;
        let mut original = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)?;
        file.rewind()?;
        std::io::copy(&mut file, &mut original)?;
        original.sync_all()?;
        drop(original);
        let source_hash = hash(&backup)?;
        let mut output = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&output_path)?;
        if !bundle::convert_file(&backup, &mut output, target, progress, &may_convert)? {
            return Ok(None);
        }
        output.sync_all()?;
        Ok(Some((source_hash, hash(&output_path)?)))
    })();
    drop(file);
    let (source_hash, output_hash) = match staged {
        Ok(Some(hashes)) => hashes,
        Ok(None) => {
            fs::remove_dir_all(&work).map_err(|e| e.to_string())?;
            return Ok(None);
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&work);
            return Err(error.to_string());
        }
    };
    // Shutdown can discard work before replacement; once copying begins rollback must finish.
    if !may_convert() {
        fs::remove_file(&output_path).map_err(|e| e.to_string())?;
        fs::remove_file(&backup).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(work.join("source.txt"));
        let _ = fs::remove_dir(&work);
        return Ok(None);
    }
    {
        let _guard = state.operation.lock().map_err(|_| "lock.poisoned")?;
        if crate::mod_changes::guard::check_unscoped_write(state).is_err() {
            fs::remove_dir_all(&work).map_err(|error| error.to_string())?;
            return Ok(None);
        }
        if blocks_conversion(path) {
            fs::remove_dir_all(&work).map_err(|error| error.to_string())?;
            return Ok(None);
        }
        // Installation may have held this lock while shutdown was requested.
        if !may_convert() {
            let _ = fs::remove_file(&output_path);
            let _ = fs::remove_file(&backup);
            let _ = fs::remove_file(work.join("source.txt"));
            let _ = fs::remove_dir(&work);
            return Ok(None);
        }
        let canonical = path.canonicalize().map_err(|e| e.to_string())?;
        let inside = if let Some((directory, family)) = common_scope {
            crate::mod_changes::transaction::validate_path(path)?;
            let plugins = crate::game::safe_game_path(game, "BepInEx/plugins")?;
            canonical.parent() == Some(directory)
                && directory.starts_with(&plugins)
                && directory != plugins
                && family.matches(path)
        } else {
            let mut map_roots = vec![super::disabled_root(game)];
            if let Ok(enabled) = super::levels_root(roots) {
                map_roots.insert(0, enabled);
            }
            map_roots
                .iter()
                .filter_map(|root| root.canonicalize().ok())
                .any(|root| {
                    game.canonicalize().is_ok_and(|game| root.starts_with(game))
                        && canonical.starts_with(root)
                })
        };
        if !inside {
            return Err("source moved outside map roots".into());
        }
        // Refresh the real process state at the write boundary, covering observer latency.
        if crate::game::is_game_running(game) {
            set_game_running(true, None);
            fs::remove_dir_all(&work).map_err(|e| e.to_string())?;
            return Ok(None);
        }
        if !replace(
            (game, path),
            &output_path,
            &backup,
            &source_hash,
            &output_hash,
            &may_convert,
        )? {
            fs::remove_dir_all(&work).map_err(|e| e.to_string())?;
            return Ok(None);
        }
    }
    for item in [&output_path, &backup, &work.join("source.txt")] {
        fs::remove_file(item).map_err(|e| e.to_string())?;
    }
    fs::remove_dir(&work).map_err(|e| e.to_string())?;
    Ok(Some(true))
}

fn run_workers(
    state: &crate::app_state::AppState,
    workers: usize,
    generation: u64,
    emit: &(dyn Fn(&Progress) + Sync),
) {
    crate::concurrency::run_queue(
        workers,
        || (),
        || {
            let (lock, wake) = lifecycle();
            let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if !queue.accepts(generation) {
                    return None;
                }
                if let Some(work) = queue.claim() {
                    return Some(work);
                }
                if !queue.has_active() {
                    return None;
                }
                queue = wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        },
        |_, work| {
            let job = &work.job;
            work.index.map(|index| {
                let path = &job.files[index];
                convert(
                    path,
                    &job.roots,
                    job.common.map(|family| (job.set.as_path(), family)),
                    &job.valid_scan,
                    &job.cache,
                    state,
                    &|done, total| {
                        let mut queue = lifecycle().0.lock().unwrap_or_else(|e| e.into_inner());
                        if !queue.accepts(work.generation) {
                            return;
                        }
                        queue.progress.percent = done.saturating_mul(100) / total.max(1);
                        queue.progress.current = crate::display_path::display_path(path);
                        emit(&queue.progress);
                    },
                    work.generation,
                )
            })
        },
        |work, result| {
            let job = &work.job;
            let mut finished = work.index.is_none();
            if let Some(index) = work.index {
                let path = &job.files[index];
                let result = result.flatten().unwrap_or_else(|| {
                    Err("conversion worker panicked; recovery materials retained".into())
                });
                let stamp = result
                    .as_ref()
                    .ok()
                    .filter(|result| result.is_some())
                    .and_then(|_| fs::metadata(path).ok())
                    .map(|meta| (meta.len(), meta.modified().ok()));
                {
                    let mut queue = lifecycle().0.lock().unwrap_or_else(|e| e.into_inner());
                    if !queue.accepts(work.generation) {
                        emit(&queue.progress);
                        return;
                    }
                    match result {
                        Ok(Some(true)) => queue.progress.converted += 1,
                        Ok(Some(false)) => queue.progress.skipped += 1,
                        Ok(None) => queue.progress.skipped += 1,
                        Err(error) => {
                            queue.progress.failed += 1;
                            log::warn!("地图转换失败，保留恢复材料：{}: {error}", path.display());
                        }
                    }
                    queue.progress.done += 1;
                    queue.progress.current = crate::display_path::display_path(path);
                    queue.progress.percent = 100;
                    finished = queue.file_finished(job, index, stamp);
                    emit(&queue.progress);
                }
            }
            if finished {
                let fingerprint = job
                    .valid_scan
                    .load(Ordering::SeqCst)
                    .then(|| fingerprint(job.roots.game_root(), &job.set, job.common).ok())
                    .flatten();
                let mut queue = lifecycle().0.lock().unwrap_or_else(|e| e.into_inner());
                if !queue.accepts(work.generation) {
                    return;
                }
                queue.set_finished(job, fingerprint);
                lifecycle().1.notify_all();
                emit(&queue.progress);
            }
        },
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    fn workspace() -> PathBuf {
        let path = std::env::temp_dir().join(format!("oc2-compress-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        path
    }
    #[test]
    fn busy_queue_keeps_new_sets_and_replaces_only_pending_duplicates() {
        fn job(set: &str, count: usize) -> Job {
            Job {
                roots: super::super::LevelSetRoots::new("game".into(), None),
                common: None,
                valid_scan: Arc::new(AtomicBool::new(true)),
                cache: PathBuf::from("cache"),
                set: PathBuf::from(set),
                files: (0..count).map(|i| PathBuf::from(i.to_string())).collect(),
                signature: vec![],
            }
        }
        let mut queue = Lifecycle::default();
        queue.enqueue(job("first", 2), vec![]);
        queue.running = true;
        let active = queue.pending.pop_front().unwrap();
        queue.enqueue(job("second", 3), vec![]);
        queue.enqueue(job("second", 5), vec![]);
        queue.enqueue(job("first", 4), vec![]);
        assert_eq!(queue.pending.len(), 2);
        assert_eq!(queue.progress.total, 11); // active 2 + pending 5 + follow-up 4
        assert_eq!(queue.progress.sets_total, 3);
        assert_eq!(active.files.len(), 2);
        assert_eq!(queue.pending[0].set, PathBuf::from("second"));
        queue.completed.insert(PathBuf::from("unchanged"), vec![]);
        queue.enqueue(job("unchanged", 9), vec![]);
        assert_eq!(queue.progress.total, 11);
        assert_eq!(queue.pending.len(), 2);
        queue.pause_for_exit();
        queue.enqueue(job("after-exit", 10), vec![]);
        assert!(queue.pending.is_empty());
    }
    #[test]
    fn replacement_verifies_hash_and_rolls_back_corrupt_output() {
        let dir = workspace();
        let path = dir.join("source");
        let backup = dir.join("backup");
        let output = dir.join("output");
        fs::write(&path, b"original").unwrap();
        fs::write(&backup, b"original").unwrap();
        fs::write(&output, b"corrupt").unwrap();
        let old = hash(&path).unwrap();
        let expected = Sha256::digest(b"expected").to_vec();
        assert!(replace((&dir, &path), &output, &backup, &old, &expected, &|| true).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert!(backup.exists());
        fs::write(&output, b"expected").unwrap();
        assert!(!replace((&dir, &path), &output, &backup, &old, &expected, &|| false).unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        replace((&dir, &path), &output, &backup, &old, &expected, &|| true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"expected");
        fs::remove_file(path).unwrap();
        fs::remove_file(backup).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn target_open_failure_does_not_attempt_rollback_or_create_recovery() {
        let dir = workspace();
        let path = dir.join("source");
        let backup = dir.join("backup");
        let output = dir.join("output");
        fs::write(&path, b"original").unwrap();
        fs::write(&backup, b"original").unwrap();
        fs::write(&output, b"converted").unwrap();
        let source_hash = hash(&path).unwrap();
        let output_hash = hash(&output).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        let result = replace(
            (&dir, &path),
            &output,
            &backup,
            &source_hash,
            &output_hash,
            &|| true,
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert!(!has_pending_recovery(&dir));
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        #[cfg(windows)]
        permissions.set_readonly(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o600);
        }
        fs::set_permissions(&path, permissions).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_file(backup).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn changed_source_is_never_overwritten() {
        let dir = workspace();
        let path = dir.join("source");
        let backup = dir.join("backup");
        let output = dir.join("output");
        fs::write(&path, b"new user data").unwrap();
        fs::write(&backup, b"old").unwrap();
        fs::write(&output, b"converted").unwrap();
        assert!(
            replace(
                (&dir, &path),
                &output,
                &backup,
                &Sha256::digest(b"old"),
                &hash(&output).unwrap(),
                &|| true
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"new user data");
        fs::remove_file(path).unwrap();
        fs::remove_file(backup).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn pending_recovery_blocks_automatic_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let path = dir.join("source");
        let backup = dir.join("backup");
        let output = dir.join("output");
        fs::write(&path, b"interrupted conversion").unwrap();
        fs::write(&backup, b"original").unwrap();
        fs::write(&output, b"next conversion").unwrap();
        let _pending = PendingRecoveryFixture::new(&dir, &path, &backup);
        assert!(
            !replace(
                (&dir, &path),
                &output,
                &backup,
                &hash(&path).unwrap(),
                &hash(&output).unwrap(),
                &|| true
            )
            .unwrap()
        );
        assert_eq!(fs::read(&path).unwrap(), b"interrupted conversion");
        assert_eq!(fs::read(&backup).unwrap(), b"original");
    }
    #[test]
    #[ignore = "requires installed map fixtures; writes only a temporary copy"]
    fn real_map_resource_conversion_transaction() {
        set_game_running(false, None);
        let source = std::env::var_os("OC2_LZMA_SCENE_FIXTURE").map(PathBuf::from).unwrap_or_else(||
            "E:/SteamLibrary/steamapps/common/Overcooked! 2/BepInEx/plugins/OC2DIYLevel/levels/blni_v2.1(小NO)/s_blni_1".into()
        );
        let bytes = fs::read(&source).expect("real LZMA resource");
        let dir = workspace();
        let roots = super::super::paths::test_roots(&dir);
        let set = super::super::levels_root(&roots).unwrap().join("fixture");
        fs::create_dir_all(&set).unwrap();
        let path = set.join("scene");
        fs::write(&path, &bytes).unwrap();
        let cache = dir.join("cache");
        let state = crate::app_state::AppState::with_config(
            crate::config::ConfigService::for_test(dir.join("manager")),
        );
        assert_eq!(
            convert(
                &path,
                &roots,
                None,
                &AtomicBool::new(true),
                &cache,
                &state,
                &|_, _| {
                    set_game_running(true, None);
                    // Even a rapid exit must not revive this old conversion.
                    set_game_running(false, None);
                },
                GENERATION.load(Ordering::SeqCst)
            )
            .unwrap(),
            None
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
        set_game_running(false, None);
        assert_eq!(
            convert(
                &path,
                &roots,
                None,
                &AtomicBool::new(true),
                &cache,
                &state,
                &|_, _| {},
                GENERATION.load(Ordering::SeqCst)
            )
            .unwrap(),
            Some(true)
        );
        let result = fs::read(&path).unwrap();
        assert_eq!(
            crate::asset_bundle::read_bundle_entries(&bytes).unwrap(),
            crate::asset_bundle::read_bundle_entries(&result).unwrap()
        );
        assert_eq!(
            convert(
                &path,
                &roots,
                None,
                &AtomicBool::new(true),
                &cache,
                &state,
                &|_, _| {},
                GENERATION.load(Ordering::SeqCst)
            )
            .unwrap(),
            Some(false)
        );
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }
}
