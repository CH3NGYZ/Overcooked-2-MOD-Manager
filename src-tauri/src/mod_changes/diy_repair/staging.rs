use crate::{
    app_state::AppState,
    mod_changes::{
        candidates, execution, inventory,
        model::{RootIntent, SolveStatus},
        mutations::{self, InstallRecords},
        planning, preparation,
        session::{PlanRequest, PlanSession, RootRequest, SessionLease},
        transaction::{Mutation, RootKind, TransactionPath, TransactionRoots, validate_path},
    },
    models::{
        AppConfig, InstalledMod, ModDownloadMode, ModRepositoryConfig, Provider, RelationKind,
    },
    mods::{
        self,
        file_state::PLUGINS_DIR,
        plugin_target::{DIYLEVEL_GUID, RUNTIME_WLOADER_GUID},
    },
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const INVALID_PACKAGE: &str = "modChanges.installationBlocked";
const DIYLEVEL: RepositoryIdentity = RepositoryIdentity {
    owner: "gua248",
    repository: "Overcooked2-LevelEditor",
    guid: DIYLEVEL_GUID,
};
const WEB: RepositoryIdentity = RepositoryIdentity {
    owner: "guojia99",
    repository: "OC2DIYLevelRuntimeWLoader",
    guid: RUNTIME_WLOADER_GUID,
};

struct RepositoryIdentity {
    owner: &'static str,
    repository: &'static str,
    guid: &'static str,
}

impl RepositoryIdentity {
    fn resolve<'a>(&self, config: &'a AppConfig) -> Result<&'a ModRepositoryConfig, String> {
        let mut matches = config.repositories.iter().filter(|repo| {
            repo.provider == Provider::Github
                && repo.username.eq_ignore_ascii_case(self.owner)
                && repo.repository.eq_ignore_ascii_case(self.repository)
                && repo.plugin_guid.eq_ignore_ascii_case(self.guid)
                && repo.download_mode == ModDownloadMode::Release
                && crate::config::mod_repository_is_available(config, repo, &config.region)
        });
        let first = matches.next().ok_or("source.repositoryMissing")?;
        if matches.next().is_some()
            || crate::config::unique_mod_repository_by_id(config, &first.id).is_none()
        {
            return Err(INVALID_PACKAGE.into());
        }
        Ok(first)
    }
}

pub(crate) struct StagedInstall {
    pub(crate) game_root: PathBuf,
    pub(crate) package_root: PathBuf,
    pub(crate) manifests_dir: PathBuf,
}

pub(crate) async fn install(state: &AppState, workspace: &Path) -> Result<StagedInstall, String> {
    let (selection, config) = {
        let _cache = state.repository_cache.lock().await;
        let selection = state.config.data_selection();
        let config = state.config.load().map_err(|error| error.to_string())?;
        if state.config.data_selection() != selection {
            return Err("modChanges.targetChanged".into());
        }
        (selection, config)
    };
    let real = state.clone();
    let workspace = workspace.to_path_buf();
    let (_lease, isolated, plan_id) = tauri::async_runtime::spawn_blocking(move || {
        let lease = SessionLease::creating(&real)?;
        let (isolated, request) = isolated_plan(&real, &workspace, config)?;
        let plan = planning::create(&isolated, request)?;
        if plan.result.status != SolveStatus::Ready {
            return Err(INVALID_PACKAGE.into());
        }
        Ok::<_, String>((lease, isolated, plan.plan_id))
    })
    .await
    .map_err(|error| error.to_string())??;

    let prepared = preparation::prepare(isolated.clone(), plan_id, |_| {}).await;
    let plan = prepared
        .plan
        .filter(|plan| plan.prepared && plan.result.status == SolveStatus::Ready)
        .ok_or_else(|| prepared.error.unwrap_or_else(|| INVALID_PACKAGE.into()))?;

    let real = state.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if real.config.data_selection() != selection {
            return Err("modChanges.targetChanged".into());
        }
        let mut lease = SessionLease::take(&isolated, &plan.plan_id)?;
        let session = lease.session.as_mut().ok_or("modChanges.planExpired")?;
        let roots = mutations::transaction_roots(&isolated, session)?;
        let plugin_trees = staged_mutations(session, &roots)?;
        execution::commit_with_recovery(&isolated, session, None, |_| {})?;
        let manifests_dir = isolated.config.manifests_dir();
        let package_root = verify_output(
            &roots,
            &manifests_dir,
            &plugin_trees,
            &session.trusted.config,
            session.operation_id(),
        )?;
        Ok(StagedInstall {
            game_root: roots.game_root,
            package_root,
            manifests_dir,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

fn isolated_plan(
    state: &AppState,
    workspace: &Path,
    mut config: AppConfig,
) -> Result<(AppState, PlanRequest), String> {
    let framework_id = DIYLEVEL.resolve(&config)?.id.clone();
    let web_id = WEB.resolve(&config)?.id.clone();
    config.repositories.retain(|repo| {
        (!repo.plugin_guid.eq_ignore_ascii_case(DIYLEVEL.guid) || repo.id == framework_id)
            && (!repo.plugin_guid.eq_ignore_ascii_case(WEB.guid) || repo.id == web_id)
    });
    let web = WEB.resolve(&config)?;
    let chosen = candidates::for_repository(web, None, false, &config)
        .into_iter()
        .find(|candidate| candidate.installable)
        .ok_or("source.noInstallableRelease")?;
    if !chosen.relations.iter().any(|owned| {
        let relation = &owned.relation;
        relation.kind == RelationKind::Requires
            && !relation.optional
            && relation.guid.eq_ignore_ascii_case(DIYLEVEL.guid)
    }) {
        return Err("modChanges.missingMetadata".into());
    }
    let request = PlanRequest {
        roots: vec![RootRequest {
            intent: RootIntent {
                node_id: format!("mod:{web_id}"),
                candidate_id: Some(chosen.id),
                enabled: true,
                member_key: None,
            },
            asset_name: None,
        }],
        ..Default::default()
    };

    validate_path(workspace)?;
    let workspace = fs::canonicalize(workspace).map_err(|error| error.to_string())?;
    let game = workspace.join("game");
    let data = workspace.join("data");
    fs::create_dir(&game).map_err(|error| error.to_string())?;
    fs::create_dir(&data).map_err(|error| error.to_string())?;
    config.game.path = game.to_str().ok_or(INVALID_PACKAGE)?.into();
    let isolated = AppState::with_config(state.config.for_isolated_mod_install(data, config));
    Ok((isolated, request))
}

fn staged_mutations(
    session: &PlanSession,
    roots: &TransactionRoots,
) -> Result<Vec<PathBuf>, String> {
    let changes = session.mutations.as_ref().ok_or(INVALID_PACKAGE)?;
    if changes.is_empty() {
        return Err(INVALID_PACKAGE.into());
    }
    let manifests_dir = roots.data_root.join("manifests");
    let mut plugin_trees = Vec::new();
    for change in changes {
        match &change.mutation {
            Mutation::File(change) if change.source.is_some() => {
                let path = change.target.resolve(roots)?;
                match change.target.root {
                    RootKind::Game if is_staged_plugin(&path, &roots.game_root) => (),
                    RootKind::Data
                        if path.parent() == Some(manifests_dir.as_path())
                            && path.extension().is_some_and(|ext| ext == "toml") =>
                    {
                        ()
                    }
                    _ => return Err(INVALID_PACKAGE.into()),
                }
            }
            Mutation::Tree(change)
                if change.source.is_some() && change.target.root == RootKind::Game =>
            {
                let path = change.target.resolve(roots)?;
                if !is_staged_plugin(&path, &roots.game_root) {
                    return Err(INVALID_PACKAGE.into());
                }
                plugin_trees.push(path);
            }
            _ => return Err(INVALID_PACKAGE.into()),
        }
    }
    Ok(plugin_trees)
}

fn is_staged_plugin(path: &Path, root: &Path) -> bool {
    inventory::relative(root, path).is_ok_and(|relative| {
        inventory::key(&relative) != inventory::key(PLUGINS_DIR)
            && mutations::within(&relative, PLUGINS_DIR)
    })
}

fn verify_output(
    roots: &TransactionRoots,
    manifests_dir: &Path,
    plugin_trees: &[PathBuf],
    config: &AppConfig,
    operation: &str,
) -> Result<PathBuf, String> {
    let mut claims = BTreeSet::new();
    let records =
        InstallRecords::read_with_owner(roots, operation, |record| record.repository_id.clone())?;
    let entry_count = fs::read_dir(manifests_dir)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?
        .len();
    if entry_count != records.iter().count() {
        return Err(INVALID_PACKAGE.into());
    }
    for record in records.iter() {
        let manifest = &record.manifest;
        if record.relative != format!("manifests/{}.toml", manifest.repository_id)
            || manifest.files.is_empty()
        {
            return Err(INVALID_PACKAGE.into());
        }
        for relative in &manifest.files {
            let path = TransactionPath {
                root: RootKind::Game,
                relative: relative.clone(),
            }
            .resolve(roots)?;
            if !is_staged_plugin(&path, &roots.game_root)
                || !path.is_file()
                || !claims.insert(inventory::key(&path.to_string_lossy()))
            {
                return Err(INVALID_PACKAGE.into());
            }
        }
    }
    for entry in walkdir::WalkDir::new(&roots.game_root) {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        validate_path(path)?;
        if entry.file_type().is_dir() {
            continue;
        }
        if !entry.file_type().is_file()
            || (!claims.remove(&inventory::key(&path.to_string_lossy()))
                && !plugin_trees.iter().any(|tree| {
                    mutations::within(&path.to_string_lossy(), &tree.to_string_lossy())
                }))
        {
            return Err(INVALID_PACKAGE.into());
        }
    }
    if !claims.is_empty() {
        return Err(INVALID_PACKAGE.into());
    }

    let installed = mods::scan_mods_with_manifests(&roots.game_root, config, Some(manifests_dir));
    verify_installed(&installed, config, &WEB)?;
    let framework = verify_installed(&installed, config, &DIYLEVEL)?;
    let dll = TransactionPath {
        root: RootKind::Game,
        relative: framework.dll_file.clone(),
    }
    .resolve(roots)?;
    dll.parent()
        .map(Path::to_path_buf)
        .ok_or(INVALID_PACKAGE.into())
}

fn verify_installed<'a>(
    installed: &'a [InstalledMod],
    config: &AppConfig,
    identity: &RepositoryIdentity,
) -> Result<&'a InstalledMod, String> {
    let repository = identity.resolve(config)?;
    let mut matches = installed.iter().filter(|item| {
        item.guid
            .as_deref()
            .is_some_and(|guid| guid.eq_ignore_ascii_case(identity.guid))
    });
    let item = matches.next().ok_or(INVALID_PACKAGE)?;
    if matches.next().is_some()
        || !item.enabled
        || item.is_dependency
        || item.version.is_none()
        || item.package_id.as_deref() != Some(repository.id.as_str())
        || !item
            .repository_binding
            .as_ref()
            .is_some_and(|binding| binding.matches_repository(repository))
    {
        return Err(INVALID_PACKAGE.into());
    }
    Ok(item)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::replay::exact_assets_state;
