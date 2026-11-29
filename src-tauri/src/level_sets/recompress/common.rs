use super::replacement::{MAX_BUNDLE_BYTES, is_current, open_existing};
use crate::{
    app_state::AppState,
    asset_bundle::recompress::content_digest,
    display_path::display_path,
    file_metadata::FileIdentity,
    game,
    mod_changes::{
        guard,
        transaction::{
            self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, TransactionPath,
            TransactionRoots,
        },
    },
    models::InstalledMod,
    mods::{self, plugin_target},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const STALE: &str = "modChanges.targetChanged";

#[derive(Clone, Copy)]
pub(super) enum Family {
    Diy,
    Web,
}

impl Family {
    pub(super) fn matches(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        name.starts_with("common")
            && !name.ends_with(".dll")
            && !name.ends_with(".disabled")
            && name.starts_with("commonw") == matches!(self, Self::Web)
    }

    fn guid(self) -> &'static str {
        match self {
            Self::Diy => plugin_target::DIYLEVEL_GUID,
            Self::Web => plugin_target::RUNTIME_WLOADER_GUID,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Selection {
    directory: PathBuf,
    dll: PathBuf,
    identity: FileIdentity,
    fingerprint: Fingerprint,
}

fn selected(game: &Path, mods: &[InstalledMod], family: Family) -> Option<Selection> {
    let item = plugin_target::unique(mods, family.guid())?;
    let relative = if item.enabled {
        item.dll_file.clone()
    } else {
        mods::disabled_dll_file(&item.dll_file)
    };
    transaction::validate_relative(&relative).ok()?;
    let dll = game.join(&relative);
    transaction::validate_path(&dll).ok()?;
    let dll = game::safe_game_path(game, &relative).ok()?;
    let directory = plugin_target::directory(game, &item.dll_file, item.enabled).ok()?;
    let plugins = game::safe_game_path(game, "BepInEx/plugins").ok()?;
    if dll.parent()? != directory || directory == plugins {
        return None;
    }
    let (_, identity) = open_existing(&dll, false).ok()?;
    let fingerprint = Fingerprint::capture(&dll).ok()?;
    Some(Selection {
        directory,
        dll,
        identity,
        fingerprint,
    })
}

fn selections(game: &Path, mods: &[InstalledMod]) -> [Option<Selection>; 2] {
    let dirs = [
        selected(game, mods, Family::Diy),
        selected(game, mods, Family::Web),
    ];
    if let [Some(diy), Some(web)] = &dirs
        && (diy.directory.starts_with(&web.directory) || web.directory.starts_with(&diy.directory))
    {
        return [None, None];
    }
    dirs
}

pub(super) fn directories(game: &Path, mods: &[InstalledMod]) -> Vec<(Family, PathBuf)> {
    [Family::Diy, Family::Web]
        .into_iter()
        .zip(selections(game, mods))
        .filter_map(|(family, item)| item.map(|item| (family, item.directory)))
        .collect()
}

pub(super) fn bundle_file(path: &Path) -> bool {
    transaction::validate_path(path).is_ok()
        && open_existing(path, false).is_ok_and(|(mut file, _)| {
            let mut magic = [0u8; 8];
            file.read_exact(&mut magic).is_ok() && &magic == b"UnityFS\0"
        })
}

pub(super) fn paths(directory: &Path, family: Family) -> Result<Vec<PathBuf>, String> {
    transaction::validate_path(directory)?;
    let mut paths = fs::read_dir(directory)
        .map_err(|error| error.to_string())?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| family.matches(path) && bundle_file(path))
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

#[derive(Serialize)]
struct Asset {
    path: PathBuf,
    identity: FileIdentity,
    fingerprint: Fingerprint,
    content: [u8; 32],
}

impl Asset {
    fn read(path: &Path) -> Option<Self> {
        transaction::validate_path(path).ok()?;
        let (file, identity) = open_existing(path, false).ok()?;
        let mut bytes = Vec::new();
        let mut reader = file.take(MAX_BUNDLE_BYTES + 1);
        reader.read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_BUNDLE_BYTES {
            return None;
        }
        let content = content_digest(&bytes).ok()?;
        let fingerprint = Fingerprint::capture(path).ok()?;
        let Fingerprint::File { sha256, .. } = &fingerprint else {
            return None;
        };
        if *sha256 != format!("{:x}", Sha256::digest(&bytes))
            || !is_current(path, &reader.into_inner(), &identity)
        {
            return None;
        }
        Some(Self {
            path: path.to_path_buf(),
            identity,
            fingerprint,
            content,
        })
    }

    fn verify(&self) -> Result<(), String> {
        transaction::validate_path(&self.path)?;
        let (_, identity) = open_existing(&self.path, false).map_err(|_| STALE)?;
        if identity != self.identity || Fingerprint::capture(&self.path)? != self.fingerprint {
            return Err(STALE.into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct PathPair {
    misplaced: String,
    canonical: String,
    duplicate: bool,
}

#[derive(Serialize)]
pub(crate) struct Preview {
    revision: String,
    game_running: bool,
    pairs: Vec<PathPair>,
}

struct Scene {
    game: PathBuf,
    selected: [Option<Selection>; 2],
    preview: Preview,
    misplaced: Vec<(Asset, Option<Asset>)>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Cleanup {
    removed: usize,
    backup_path: String,
}

fn collect(
    misplaced_dir: &Path,
    canonical_dir: &Path,
    family: Family,
    scene: &mut Scene,
) -> Result<(), String> {
    for misplaced in paths(misplaced_dir, family)? {
        let Some(old) = Asset::read(&misplaced) else {
            continue;
        };
        let canonical = canonical_dir.join(misplaced.file_name().ok_or(STALE)?);
        let kept = Asset::read(&canonical)
            .filter(|kept| kept.identity != old.identity && kept.content == old.content);
        scene.preview.pairs.push(PathPair {
            misplaced: display_path(&misplaced),
            canonical: display_path(&canonical),
            duplicate: kept.is_some(),
        });
        scene.misplaced.push((old, kept));
    }
    Ok(())
}

fn inspect_directories(
    game: PathBuf,
    selected: [Option<Selection>; 2],
    game_running: bool,
) -> Result<Scene, String> {
    let mut scene = Scene {
        game,
        selected,
        misplaced: Vec::new(),
        preview: Preview {
            revision: String::new(),
            game_running,
            pairs: Vec::new(),
        },
    };
    if let [Some(diy), Some(web)] = &scene.selected {
        let (diy, web) = (diy.directory.clone(), web.directory.clone());
        collect(&diy, &web, Family::Web, &mut scene)?;
        collect(&web, &diy, Family::Diy, &mut scene)?;
    }
    let proof = serde_json::to_vec(&(
        &scene.game,
        &scene.selected,
        &scene.preview.pairs,
        &scene.misplaced,
    ))
    .map_err(|error| error.to_string())?;
    scene.preview.revision = format!("{:x}", Sha256::digest(proof));
    Ok(scene)
}

fn scene(state: &AppState) -> Result<Scene, String> {
    let config = state.config.load().map_err(|error| error.to_string())?;
    let game = game::detect_game_root(&config.game).ok_or("game.notFound")?;
    let (snapshot, roots) = mods::snapshot::level_roots(state, &game)?;
    let game = roots.game_root().to_path_buf();
    let selected = selections(&game, &snapshot.mods);
    let game_running = game::is_game_running(&game);
    inspect_directories(game, selected, game_running)
}

pub(crate) fn inspect(state: &AppState) -> Result<Preview, String> {
    let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
    Ok(scene(state)?.preview)
}

fn apply_scene(state: &AppState, current: &Scene) -> Result<Cleanup, String> {
    guard::ensure_game_stopped(state, &current.game)?;
    guard::check_unscoped_write(state)?;
    if super::has_pending_recovery(&current.game) {
        return Err("levelSet.recoveryRequired".into());
    }
    if current.misplaced.is_empty() {
        return Err(STALE.into());
    }
    let roots = TransactionRoots {
        game_root: current.game.clone(),
        data_root: state
            .config
            .config_path()
            .parent()
            .ok_or(STALE)?
            .to_path_buf(),
    };
    let backup = state
        .config
        .backups_dir()
        .join("level-common")
        .join(uuid::Uuid::new_v4().to_string());
    let backup_relative = relative_path(&roots.data_root, &backup)?;
    let mut copies = Vec::new();
    let mut removals = Vec::new();
    let mut identities = Vec::new();
    for (old, _) in &current.misplaced {
        let relative = relative_path(&current.game, &old.path)?;
        copies.push(Mutation::File(FileChange {
            target: TransactionPath {
                root: RootKind::Data,
                relative: format!("{backup_relative}/{relative}"),
            },
            source: Some(StagedFile {
                path: old.path.clone(),
                fingerprint: old.fingerprint.clone(),
            }),
            expected: Fingerprint::Missing,
            require_single_link: false,
        }));
        let target = TransactionPath {
            root: RootKind::Game,
            relative,
        };
        identities.push((target.clone(), old.identity.clone()));
        removals.push(Mutation::File(FileChange {
            target,
            source: None,
            expected: old.fingerprint.clone(),
            require_single_link: true,
        }));
    }
    let removed = removals.len();
    copies.extend(removals);
    let verify = || {
        guard::ensure_game_stopped(state, &current.game)?;
        for selection in current.selected.iter().flatten() {
            transaction::validate_path(&selection.dll)?;
            let (_, identity) = open_existing(&selection.dll, false).map_err(|_| STALE)?;
            if identity != selection.identity
                || Fingerprint::capture(&selection.dll)? != selection.fingerprint
            {
                return Err(STALE.into());
            }
        }
        for canonical in current
            .misplaced
            .iter()
            .filter_map(|(_, canonical)| canonical.as_ref())
        {
            canonical.verify()?;
        }
        Ok(())
    };
    let applied = transaction::prepare_for_operation(
        &state.config.mod_change_transactions_dir(),
        &roots,
        copies,
        Some("level-common-cleanup"),
        identities,
    )?
    .apply_checked(|| false, verify, verify, |_| {});
    guard::notify(state, false);
    state.committed_watch_paths.publish(applied?);
    Ok(Cleanup {
        removed,
        backup_path: display_path(&backup),
    })
}

fn relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| STALE)?
        .to_str()
        .ok_or(STALE)?
        .replace('\\', "/");
    transaction::validate_relative(&relative)?;
    Ok(relative)
}

pub(crate) fn apply(state: &AppState, revision: &str) -> Result<Cleanup, String> {
    let _operation = state.operation.lock().map_err(|_| "lock.poisoned")?;
    let current = scene(state)?;
    apply_revision(state, &current, revision)
}

fn apply_revision(state: &AppState, current: &Scene, revision: &str) -> Result<Cleanup, String> {
    if current.preview.revision != revision {
        return Err(STALE.into());
    }
    apply_scene(state, current)
}

#[cfg(test)]
mod tests;
