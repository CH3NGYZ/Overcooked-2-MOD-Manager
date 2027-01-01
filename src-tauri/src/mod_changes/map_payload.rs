//! Map ZIPs use the existing installer inside a private game-shaped sandbox.
//! Only the resulting verified model and explicit transaction endpoints leave it.
use super::{
    downloaded_source::MapReleaseReceipt,
    inventory::*,
    model::*,
    mutations::{InstallBlock, LooseDllClaim, occupied_target},
    session::{MapImport, PlanSession},
    transaction::*,
};
use crate::{
    app_state::AppState,
    archive, level_sets,
    models::{DllRole, MapInstallOrigin},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

mod dependency;
mod output;
mod projection;
pub(super) mod release_refresh;
mod resources;
pub(super) use dependency::prepare;
pub(super) use output::{mutations, verify_external_commit};
pub(super) use resources::{overwrite_reviews, resource_backup_prefix};

type MapSource<'metadata, 'source> = (
    &'metadata crate::asset_bundle::LevelSetMetadata,
    &'source crate::models::MapRepositoryConfig,
);

#[derive(Default)]
pub(crate) struct MapPayload {
    pub(super) explicit: Option<MapBatch>,
    dependencies: Vec<MapBatch>,
}

impl MapPayload {
    pub(super) fn release_claim(&self) -> Option<&crate::map_sources::progress::MapReleaseClaim> {
        Some(&self.explicit.as_ref()?.map_release.as_ref()?.claim)
    }

    pub(super) fn verify_release(&self, state: &AppState) -> Result<(), String> {
        if let Some(claim) = self.release_claim() {
            claim.verify(state)?;
        }
        Ok(())
    }

    pub(super) fn batches(&self) -> impl Iterator<Item = &MapBatch> {
        self.explicit.iter().chain(&self.dependencies)
    }

    pub(super) fn selected<'a>(
        &'a self,
        solved: &'a Inventory,
    ) -> impl Iterator<Item = &'a MapBatch> {
        self.explicit
            .iter()
            .chain(self.dependencies.iter().filter(|batch| {
                let map = &batch.maps[0];
                solved.nodes.iter().any(|node| {
                    node.id == map.node_id
                        && node
                            .current
                            .as_ref()
                            .is_some_and(|candidate| candidate.id == map.candidate_id)
                })
            }))
    }
}

#[derive(Clone, Copy)]
enum LibraryClaimScope {
    None,
    VerifiedRelease,
    CatalogReplacement,
}

pub(crate) struct MapBatch {
    pub stage_root: PathBuf,
    pub manifests_root: PathBuf,
    pub source_path: PathBuf,
    pub source_fingerprint: Fingerprint,
    map_release: Option<Arc<MapReleaseReceipt>>,
    library_claim_scope: LibraryClaimScope,
    recycle_relative: String,
    downloaded: bool,
    pub node_ids: BTreeSet<String>,
    pub(crate) notices: Vec<String>,
    /// Candidate-specific roles for the staged maps and their registered DLLs.
    pub(super) member_roles: BTreeMap<String, BTreeMap<String, DllRole>>,
    pub(super) member_files: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) file_conflicts: BTreeMap<String, Vec<crate::models::MapFileConflict>>,
    previous_plugins: Vec<level_sets::RegisteredLevelSetPlugin>,
    maps: Vec<StagedMap>,
    external: Vec<StagedExternal>,
    pub(super) extra_files: Vec<String>,
    exclusive_resource_owner: Option<level_sets::LevelSetPluginOwner>,
}

impl MapBatch {
    pub(super) fn projected_external_files<'a>(
        &'a self,
        solved: &'a Inventory,
    ) -> impl Iterator<Item = (String, PathBuf)> + 'a {
        self.external.iter().filter_map(move |external| {
            if external.is_registration_only() {
                // Filename/hash evaluation reads the unchanged live endpoint.
                return None;
            }
            let enabled = output::external_enabled(solved, external).ok()?;
            let canonical = crate::mods::canonical_dll_name(&external.target);
            let target = if enabled {
                canonical
            } else {
                crate::mods::disabled_dll_file(&canonical)
            };
            Some((target, self.stage_root.join(&external.stage_path)))
        })
    }

    pub(super) fn overwrites<'a>(
        &'a self,
        operation: &'a str,
    ) -> impl Iterator<Item = super::session::UntrackedOverwrite> + 'a {
        self.external.iter().filter_map(move |external| {
            let claim = external.claimed.as_ref()?;
            if claim.is_registration_only() {
                return None;
            }
            let backup_path = external
                .backup_target(operation)
                .map(|target| target.relative);
            Some(super::session::UntrackedOverwrite {
                node_id: external.node_id.clone(),
                path: claim.path.clone(),
                unverified_source: backup_path.is_some(),
                backup_path,
            })
        })
    }

    pub(super) fn guarded_originals(
        &self,
    ) -> impl Iterator<Item = (TransactionPath, crate::file_metadata::FileIdentity)> + '_ {
        self.external.iter().filter_map(|external| {
            let claim = external.claimed.as_ref()?;
            // The journal requires an actual write record for each guarded original.
            Some((
                output::game(&claim.path),
                claim.backup_original_identity()?.clone(),
            ))
        })
    }

    fn library_source(&self, staged: &str, same_map_replacement: bool) -> Option<PathBuf> {
        match self.library_claim_scope {
            LibraryClaimScope::VerifiedRelease => Some(self.stage_root.join(staged)),
            LibraryClaimScope::CatalogReplacement if same_map_replacement => {
                Some(self.stage_root.join(staged))
            }
            _ => None,
        }
    }

    pub(super) fn verify_claims(
        &self,
        roots: &TransactionRoots,
        session: &PlanSession,
    ) -> Result<(), String> {
        if !self.has_claims() {
            return Ok(());
        }
        let solved = session.solved.as_ref().ok_or("modChanges.notPrepared")?;
        for external in &self.external {
            let Some(expected) = &external.claimed else {
                continue;
            };
            let plugin = solved
                .nodes
                .iter()
                .find(|node| node.id == external.node_id)
                .and_then(|node| node.current.as_ref())
                .filter(|candidate| candidate.id == external.candidate_id)
                .and_then(|candidate| candidate.provides.first())
                .ok_or("modChanges.targetChanged")?;
            let library = expected.library.as_ref().and_then(|_| {
                self.library_source(&external.stage_path, external.same_map_replacement)
            });
            let actual = super::mutations::prove_loose_dll(
                session,
                roots.clone(),
                &external.node_id,
                &external.target,
                plugin,
                library.as_deref(),
            )?;
            if &actual != expected {
                return Err(
                    InstallBlock::VerificationChanged.report(&external.node_id, &expected.path)
                );
            }
        }
        Ok(())
    }

    pub(super) fn verify_registration_writes(
        &self,
        changes: &[super::application_progress::OwnedMutation],
    ) -> Result<(), String> {
        for external in self
            .external
            .iter()
            .filter(|external| external.is_registration_only())
        {
            let disabled = crate::mods::disabled_dll_file(&external.target);
            let overlaps = |path: &TransactionPath| {
                path.root == RootKind::Game
                    && [&external.target, &disabled]
                        .iter()
                        .any(|variant| super::mutations::paths_overlap(variant, &path.relative))
            };
            if changes.iter().any(|owned| match &owned.mutation {
                Mutation::File(change) => overlaps(&change.target),
                Mutation::Tree(change) => overlaps(&change.target),
                Mutation::Move(change) => overlaps(&change.from) || overlaps(&change.to),
            }) {
                return Err(InstallBlock::PathCollision.report(&external.node_id, &external.target));
            }
        }
        Ok(())
    }

    pub(super) fn has_claims(&self) -> bool {
        self.external
            .iter()
            .any(|external| external.claimed.is_some())
    }
    pub(super) fn keeps_all_maps_disabled(&self) -> bool {
        self.maps.iter().all(|map| !map.enabled)
    }

    pub(super) fn detached_active_members(&self) -> BTreeSet<&str> {
        self.external
            .iter()
            .filter(|member| member.detached_active)
            .map(|member| member.node_id.as_str())
            .collect()
    }

    pub(super) fn has_external_plugin(&self, id: &str) -> bool {
        self.external.iter().any(|plugin| plugin.node_id == id)
    }

    pub(super) fn target_directory(&self, id: &str) -> Option<&str> {
        self.maps
            .iter()
            .find(|map| map.node_id == id)
            .map(|map| map.target_dir.as_str())
    }

    pub(crate) fn registry_paths(&self, id: &str, target: &str) -> Vec<(String, String)> {
        self.maps
            .iter()
            .filter(|map| map.node_id == id)
            .flat_map(|map| {
                [
                    (map.stage_path.clone(), target.to_owned()),
                    (map.member_prefix.clone(), target.to_owned()),
                ]
            })
            .collect()
    }
}

struct StagedMap {
    node_id: String,
    candidate_id: String,
    enabled: bool,
    stage_path: String,
    stage_fingerprint: Fingerprint,
    member_prefix: String,
    target_dir: String,
    old_path: Option<String>,
}

struct StagedExternal {
    node_id: String,
    candidate_id: String,
    stage_path: String,
    target: String,
    claimed: Option<LooseDllClaim>,
    same_map_replacement: bool,
    detached_active: bool,
}

impl StagedExternal {
    fn is_registration_only(&self) -> bool {
        self.claimed
            .as_ref()
            .is_some_and(LooseDllClaim::is_registration_only)
    }

    fn backup_target(&self, operation: &str) -> Option<TransactionPath> {
        let claim = self.claimed.as_ref()?;
        claim.backup_original_identity()?;
        Some(super::mutations::data(&format!(
            "backups/map-reinstall/{operation}/{}",
            claim.path
        )))
    }
}

pub(crate) fn attach(state: &AppState, session: &mut PlanSession) -> Result<(), String> {
    let request = session
        .wire_request
        .map_import
        .clone()
        .ok_or("modChanges.targetChanged")?;
    let batch = stage(state, session, request, None)?;
    session
        .map_payload
        .get_or_insert_with(Default::default)
        .explicit = Some(batch);
    Ok(())
}

fn stage(
    state: &AppState,
    session: &mut PlanSession,
    mut request: MapImport,
    dependency: Option<(
        &str,
        &Candidate,
        super::downloaded_source::DownloadInspection,
    )>,
) -> Result<MapBatch, String> {
    let source = PathBuf::from(&request.zip_path);
    log::info!(
        "开始规划地图安装 op={} zip={} selected={} origin={}",
        session.operation_id(),
        crate::http_diagnostics::redact_text(&format!("{:?}", source.file_name())),
        crate::http_diagnostics::redact_text(&format!("{:?}", request.selected)),
        crate::http_diagnostics::redact_text(&format!("{:?}", request.origin)),
    );
    let source_fingerprint = Fingerprint::capture(&source)?;
    let (dependency, inspection, map_release) = if let Some((id, candidate, inspected)) = dependency
    {
        (Some((id, candidate)), Some(inspected), None)
    } else if let Some(id) = request.download_id {
        let (inspection, receipt) = state
            .downloaded_sources
            .verify_with_map_release(
                id,
                &source,
                &source_fingerprint,
                &super::downloaded_source::Source::Map(request.origin.clone()),
                true,
            )?
            .ok_or("modChanges.targetChanged")?;
        (None, Some(inspection), receipt)
    } else {
        (None, None, None)
    };
    let downloaded = inspection.is_some();
    let (size, sha256) = match &source_fingerprint {
        Fingerprint::Missing => return Err("mods.fileMissing".into()),
        Fingerprint::Directory { .. } => return Err("modPreview.unsupportedType".into()),
        Fingerprint::File { size, sha256 } => (*size, sha256),
    };
    log::info!(
        "地图 ZIP 指纹 op={} size={size} sha256={sha256}",
        session.operation_id()
    );
    let mut map_config = None;
    let mut library_claim_scope = LibraryClaimScope::None;
    if let Some(receipt) = &map_release {
        let claim = &receipt.claim;
        claim.verify(state)?;
        let parts = archive::release_download::asset_set(&claim.asset, &claim.release.assets)?;
        // A missing single-asset digest is not a failed digest or a partial split proof.
        let scope = match (parts.as_slice(), receipt.split_proof.as_ref()) {
            ([asset], None) => {
                let expected_size = (asset.size > 0).then_some(asset.size);
                archive::validate_download_size(size, expected_size)?;
                if let Some(digest) = asset.digest.as_deref() {
                    archive::validate_download_digest(sha256, digest)?;
                    LibraryClaimScope::VerifiedRelease
                } else {
                    LibraryClaimScope::CatalogReplacement
                }
            }
            (parts, Some(proof)) if parts.len() > 1 => {
                if proof.validate(parts, size, sha256)? {
                    LibraryClaimScope::VerifiedRelease
                } else {
                    LibraryClaimScope::None
                }
            }
            _ => return Err("modChanges.targetChanged".into()),
        };
        if !crate::models::is_developer_source(claim.map.source_id.as_deref()) {
            library_claim_scope = scope;
        }
        // Only sandbox resolution sees the selected declaration; it is not a catalog update.
        let mut config = session.trusted.config.clone();
        config.map_repositories.retain(|map| map.id != claim.map.id);
        config.map_repositories.push(claim.map.clone());
        map_config = Some(config);
    }
    let config = map_config.as_ref().unwrap_or(&session.trusted.config);
    let sets = match inspection {
        Some(super::downloaded_source::DownloadInspection {
            maps: Some(sets), ..
        }) => sets,
        inspection => {
            level_sets::require_map_only_zip(&source)?;
            level_sets::inspect_zip_with_progress(
                &source,
                inspection.as_ref().map(|result| result.file_name.as_str()),
                crate::concurrency::workers_from(config.map_info_concurrency),
                crate::concurrency::workers_from(config.mod_metadata_concurrency),
                &|_, _, _| {},
            )?
        }
    };
    let selected = request.selected.iter().collect::<BTreeSet<_>>();
    if selected.is_empty()
        || selected.len() != request.selected.len()
        || selected.iter().any(|name| {
            sets.iter()
                .filter(|set| set.dir_name.as_str() == name.as_str())
                .count()
                != 1
        })
    {
        return Err("levelSet.nothingSelected".into());
    }
    let chosen = sets
        .iter()
        .filter(|set| selected.contains(&set.dir_name))
        .collect::<Vec<_>>();
    let metadata = chosen.iter().map(|set| &set.metadata).collect::<Vec<_>>();
    let primary = validate_origin(&metadata, request.origin.as_ref(), config)?;
    if let (Some((_, map)), Some(origin)) = (primary, request.origin.as_mut()) {
        // An old caller did not send an ID; resolve it only if the source was unique.
        origin.repository_id = Some(map.id.clone());
        log::info!(
            "在线地图安装来源：操作={}，仓库={}，资产版本={}，暂存文件={}",
            session.operation_id(),
            crate::http_diagnostics::redact_text(&format!("{:?}", map.id)),
            crate::http_diagnostics::redact_text(&format!("{:?}", origin.mapset_version)),
            crate::http_diagnostics::redact_text(&format!("{:?}", source.file_name())),
        );
    }
    let stage = if dependency.is_some() {
        create_sandbox(
            state,
            session,
            &session
                .staging
                .join(format!("map-asset-{}", uuid::Uuid::new_v4())),
        )?
    } else {
        session.staging.clone()
    };
    let stage_root = create_sandbox(state, session, &stage.join("map-game"))?;
    let manifests_root = create_sandbox(state, session, &stage.join("map-manifests"))?;
    copy_metadata(&state.config.manifests_dir(), &manifests_root)?;
    let notices = projection::seed_snapshots(
        config,
        &metadata,
        primary,
        &manifests_root,
        session.operation_id(),
    )?;
    let roots = level_sets::LevelSetRoots::new(
        stage_root.clone(),
        Some(stage_root.join(crate::framework::DIYLEVEL_DIR)),
    );
    level_sets::install_parsed_sets(
        &sets,
        &source,
        &roots,
        &manifests_root,
        &request.selected,
        request.origin.as_ref(),
    )?;
    verify_staged_source(&manifests_root, primary)?;
    super::level_trees::convert_staged_map_tree(&stage_root)?;
    if request.origin.is_none() {
        let snapshots = archive::read_map_relation_snapshots(&manifests_root);
        for metadata in metadata {
            if !metadata.name.trim().is_empty()
                && !level_sets::is_local_import(
                    &snapshots,
                    &metadata.name,
                    metadata.name_zh.as_deref(),
                    &metadata.author,
                )
            {
                return Err(InstallBlock::MapRecordsUnreadable
                    .report("map-import", "manifests/map-relations.json"));
            }
        }
    }
    let mut inventory = Inventory::default();
    let mut files = BTreeMap::new();
    super::inventory_maps::append_at(
        &manifests_root,
        config,
        &stage_root,
        &roots,
        &mut inventory,
        &mut files,
    )?;
    let transaction_roots = super::mutations::transaction_roots(state, session)?;
    let registered = level_sets::checked_registered_plugins(&state.config.manifests_dir(), true)
        .map_err(|_| {
            InstallBlock::MapRecordsUnreadable.report(
                "map-import",
                &format!("manifests/{}", level_sets::LEVEL_SET_PLUGIN_REGISTRY),
            )
        })?;
    let mut batch = MapBatch {
        stage_root,
        manifests_root,
        source_path: source,
        source_fingerprint,
        map_release,
        library_claim_scope,
        recycle_relative: relative(
            &transaction_roots.data_root,
            &state.config.mod_recycle_bin_dir(),
        )?,
        downloaded,
        node_ids: BTreeSet::new(),
        notices,
        member_roles: BTreeMap::new(),
        member_files: BTreeMap::new(),
        file_conflicts: BTreeMap::new(),
        previous_plugins: registered.clone(),
        maps: vec![],
        external: vec![],
        extra_files: vec![],
        exclusive_resource_owner: None,
    };
    let primary = primary.map(|(metadata, source)| (metadata, source.clone()));
    // A rejected archive must not alter the graph used to try another release.
    let original = dependency.map(|_| session.trusted.clone());
    let result = (|| {
        projection::merge(
            session,
            &transaction_roots,
            &mut batch,
            inventory,
            files,
            &registered,
            &chosen,
            primary
                .as_ref()
                .map(|(metadata, source)| (*metadata, source)),
            dependency,
        )?;
        batch.extra_files = loose_files(&batch)?;
        if !batch.extra_files.is_empty() {
            batch.exclusive_resource_owner = resources::exclusive_owner(&batch.source_path, &sets)?;
        }
        if Fingerprint::capture(&batch.source_path)? != batch.source_fingerprint {
            return Err("modChanges.payloadChanged".into());
        }
        Ok(batch)
    })();
    if result.is_err()
        && let Some(original) = original
    {
        session.trusted = original;
    }
    result
}

fn create_sandbox(state: &AppState, session: &PlanSession, path: &Path) -> Result<PathBuf, String> {
    let data = state
        .config
        .config_path()
        .parent()
        .ok_or("archive.pathEscape")?
        .to_path_buf();
    if !path.is_absolute() || Fingerprint::capture(path)? != Fingerprint::Missing {
        return Err("archive.pathEscape".into());
    }
    // The scanner returns canonical paths, including the Windows verbatim
    // prefix. Normalize the approved sandbox before using it as a scan root.
    // Check physical scope too: the same path can have different spellings.
    let resolve = crate::game::resolve_existing_ancestor;
    let data = resolve(&data)?;
    let staging = resolve(&session.staging)?;
    let game = resolve(&session.trusted.game_root)?;
    let sandbox = resolve(path)?;
    if staging == data
        || !staging.starts_with(&data)
        || sandbox == staging
        || !sandbox.starts_with(&staging)
        || sandbox.starts_with(&game)
        || game.starts_with(&sandbox)
    {
        return Err("archive.pathEscape".into());
    }
    fs::create_dir(&sandbox).map_err(|error| error.to_string())?;
    Ok(sandbox)
}

fn copy_metadata(from: &Path, to: &Path) -> Result<(), String> {
    for name in [level_sets::LEVEL_SET_PLUGIN_REGISTRY, "map-relations.json"] {
        let source = from.join(name);
        match Fingerprint::capture(&source)? {
            Fingerprint::Missing => continue,
            Fingerprint::File { .. } => (),
            _ => {
                return Err(InstallBlock::MapRecordsUnreadable
                    .report("map-import", &format!("manifests/{name}")));
            }
        }
        let unreadable = || {
            InstallBlock::MapRecordsUnreadable.report("map-import", &format!("manifests/{name}"))
        };
        let bytes = fs::read(&source).map_err(|_| unreadable())?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
        let valid = if name == level_sets::LEVEL_SET_PLUGIN_REGISTRY {
            value
                .get("version")
                .and_then(|value| value.as_u64())
                .is_some_and(|version| version <= 1)
                && value
                    .get("entries")
                    .is_some_and(serde_json::Value::is_array)
        } else {
            value
                .get("schema_version")
                .and_then(|value| value.as_u64())
                .is_none_or(|version| version <= 1)
                && value
                    .get("entries")
                    .is_some_and(serde_json::Value::is_object)
                && serde_json::from_slice::<crate::models::MapRelationSnapshots>(&bytes).is_ok()
        };
        if !valid {
            return Err(unreadable());
        }
        fs::write(to.join(name), bytes).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn validate_origin<'metadata, 'source>(
    metadata: &[&'metadata crate::asset_bundle::LevelSetMetadata],
    origin: Option<&MapInstallOrigin>,
    config: &'source crate::models::AppConfig,
) -> Result<Option<MapSource<'metadata, 'source>>, String> {
    let Some(origin) = origin else {
        return Ok(None);
    };
    let matches = |name: &str, zh: Option<&str>, author: &str| {
        level_sets::level_set_identity_matches(
            name,
            zh,
            author,
            &origin.level_set_name,
            Some(&origin.level_set_name_zh),
            &origin.author,
        )
    };
    let mut chosen = metadata.iter().copied().filter(|m| {
        level_sets::installed_map_identity_matches(
            &m.name,
            m.name_zh.as_deref(),
            &m.author,
            &origin.level_set_name,
            Some(&origin.level_set_name_zh),
            &origin.author,
        )
    });
    let primary = chosen
        .next()
        .filter(|_| chosen.next().is_none())
        .ok_or_else(|| {
            log::warn!("地图更新拒绝：ZIP 里没有唯一的主地图");
            "modChanges.targetChanged".to_owned()
        })?;
    let source = if let Some(id) = origin.repository_id.as_deref() {
        level_sets::map_repository_by_id(&config.map_repositories, id)
    } else {
        let mut sources = config.map_repositories.iter().filter(|m| {
            !crate::models::is_developer_source(m.source_id.as_deref())
                && crate::map_sources::map_is_available(m, &config.region)
                && matches(&m.level_set_name, Some(&m.level_set_name_zh), &m.author)
        });
        sources
            .next()
            .filter(|_| sources.next().is_none())
            .and_then(|map| level_sets::map_repository_by_id(&config.map_repositories, &map.id))
    };
    let Some(source) = source.filter(|map| {
        let mut matching = metadata.iter().copied().filter(|m| {
            level_sets::level_set_identity_matches(
                &m.name,
                m.name_zh.as_deref(),
                &m.author,
                &map.level_set_name,
                Some(&map.level_set_name_zh),
                &map.author,
            )
        });
        crate::map_sources::alternatives::map_is_selectable(config, map)
            && crate::map_sources::alternatives::same_mapid(
                map.mapid.as_deref(),
                origin.mapid.as_deref(),
            )
            && matches(
                &map.level_set_name,
                Some(&map.level_set_name_zh),
                &map.author,
            )
            && matching
                .next()
                .is_some_and(|candidate| std::ptr::eq(candidate, primary))
            && matching.next().is_none()
    }) else {
        log::warn!("地图更新拒绝：已选地图源不存在、重复或与 ZIP 主地图身份不一致");
        return Err("modChanges.targetChanged".into());
    };
    Ok(Some((primary, source)))
}

fn verify_staged_source(
    manifests: &Path,
    primary: Option<MapSource<'_, '_>>,
) -> Result<(), String> {
    if let Some((metadata, source)) = primary {
        let snapshots = archive::read_map_relation_snapshots(manifests);
        let persisted = level_sets::installed_repository_id(
            &snapshots,
            &metadata.name,
            metadata.name_zh.as_deref(),
            &metadata.author,
        );
        // Existing importers log snapshot write errors. A planner must not use
        // a different channel's relations if the chosen source was not recorded.
        if persisted != Some(source.id.as_str()) {
            log::warn!("地图更新拒绝：暂存未保存已选地图源");
            return Err("modChanges.targetChanged".into());
        }
    }
    Ok(())
}

fn loose_files(batch: &MapBatch) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for entry in walkdir::WalkDir::new(&batch.stage_root).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_symlink() {
            return Err("archive.pathEscape".into());
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = relative(&batch.stage_root, entry.path())?;
        if batch.maps.iter().any(|map| within(&path, &map.stage_path))
            || batch
                .external
                .iter()
                .any(|external| key(&path) == key(&external.stage_path))
        {
            continue;
        }
        // Every loader input must participate in the same evaluated graph.
        if crate::mods::file_state::is_mod_file(entry.path()) {
            return Err(InstallBlock::Unrecognized.report("map-import", &path));
        }
        result.push(path);
    }
    result.sort();
    Ok(result)
}

fn within(path: &str, parent: &str) -> bool {
    let path = key(path);
    let parent = key(parent);
    path == parent
        || path
            .strip_prefix(&parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests;
