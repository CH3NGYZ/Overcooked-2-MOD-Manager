use super::*;
use crate::mod_changes::{
    downloaded_source::DownloadInspection,
    inventory_maps::map_candidates,
    progress::{PreparationError, PreparationReporter, PreparationStage},
    session::SessionLease,
};

pub(in crate::mod_changes) async fn prepare(
    state: &AppState,
    lease: &mut SessionLease,
    node_id: String,
    candidate: Candidate,
    progress: &PreparationReporter,
) -> Result<(), PreparationError> {
    let session = lease.session.as_ref().ok_or("modChanges.planExpired")?;
    let config = &session.trusted.config;
    let source = candidate
        .source_id
        .as_deref()
        .ok_or("modChanges.missingMetadata")?;
    let map = level_sets::map_repository_by_id(&config.map_repositories, source)
        .ok_or("mapSource.mapMissing")?;
    let tag = candidate
        .tag
        .as_deref()
        .ok_or("modChanges.missingMetadata")?;
    let release = map
        .cached_releases
        .iter()
        .find(|release| release.tag_name == tag && map_candidates::eligible(map, release))
        .ok_or("mapSource.releaseMissing")?;
    let asset = crate::map_sources::select_map_stage_asset(map, release, None)
        .ok_or("source.noMatchingAsset")?;
    let name = asset.name.clone();
    let policy = config
        .network_policy
        .clone()
        .map(Ok)
        .unwrap_or_else(crate::network_policy::NetworkPolicy::active)?;
    progress.stage(PreparationStage::Downloading, Some(&node_id));
    let (reporter, node, id) = (progress.clone(), node_id.clone(), candidate.id.clone());
    let download = crate::network_policy::NetworkPolicy::in_snapshot(
        policy,
        archive::observe_download_progress(
            true,
            move |download| reporter.download(&node, &id, download),
            level_sets::staging::download_map_release(state, config, map, release, asset, None),
        ),
    )
    .await?;
    progress.stage(PreparationStage::Verifying, Some(&node_id));
    let state = state.clone();
    let mut session = lease.session.take().ok_or("modChanges.planExpired")?;
    let (verified_node, verified_id) = (node_id.clone(), candidate.id.clone());
    let (owned, result) = tauri::async_runtime::spawn_blocking(move || {
        let result = verify(
            &state,
            &mut session,
            &node_id,
            &candidate,
            &name,
            download.path(),
        );
        (session, result)
    })
    .await
    .map_err(|error| error.to_string())?;
    lease.session = Some(owned);
    if result? {
        progress.verified(&verified_node, &verified_id);
    }
    Ok(())
}

fn verify(
    state: &AppState,
    session: &mut PlanSession,
    node_id: &str,
    candidate: &Candidate,
    file_name: &str,
    downloaded: &Path,
) -> Result<bool, String> {
    if archive::is_download_cancelled() {
        return Err("download.cancelled".into());
    }
    let zip = session
        .staging
        .join(format!("map-asset-{}.zip", uuid::Uuid::new_v4()));
    let before = StagedFile::capture(downloaded.to_owned())?.fingerprint;
    // Keep the downloaded archive under the same scoped lifetime as the rest of this plan.
    fs::rename(downloaded, &zip).map_err(|error| error.to_string())?;
    let result = (|| {
        let config = &session.trusted.config;
        let map_id = candidate
            .map_identity
            .as_ref()
            .ok_or("modChanges.missingMetadata")?;
        level_sets::require_map_only_zip(&zip)?;
        let sets = level_sets::inspect_zip_with_progress(
            &zip,
            Some(file_name),
            crate::concurrency::workers_from(config.map_info_concurrency),
            crate::concurrency::workers_from(config.mod_metadata_concurrency),
            &|_, _, _| {},
        )?;
        if Fingerprint::capture(&zip)? != before {
            return Err("modChanges.payloadChanged".into());
        }
        let mut matches = sets.iter().filter(|set| {
            level_sets::map_identity(
                &set.metadata.name,
                set.metadata.name_zh.as_deref(),
                &set.metadata.author,
            )
            .is_some_and(|id| id.eq_ignore_ascii_case(&map_id.guid))
        });
        let Some(primary) = matches.next().filter(|_| matches.next().is_none()) else {
            log::warn!(
                "地图依赖 ZIP 中没有唯一的声明身份 op={} {}",
                session.operation_id(),
                crate::mod_changes::session::log_detail(format_args!(
                    "node={node_id:?} candidate={:?}",
                    candidate.id
                ))
            );
            let rejected = session
                .trusted
                .inventory
                .nodes
                .iter_mut()
                .find(|node| node.id == node_id)
                .and_then(|node| {
                    node.candidates
                        .iter_mut()
                        .find(|tested| tested.id == candidate.id)
                })
                .ok_or("modChanges.targetChanged")?;
            rejected.installable = false;
            return Ok(false);
        };
        let request = MapImport {
            zip_path: zip.to_string_lossy().into_owned(),
            download_id: None,
            selected: vec![primary.dir_name.clone()],
            origin: Some(MapInstallOrigin {
                repository_id: candidate.source_id.clone(),
                mapid: candidate.mapid.clone(),
                level_set_name: primary.metadata.name.clone(),
                level_set_name_zh: primary.metadata.name_zh.clone().unwrap_or_default(),
                author: primary.metadata.author.clone(),
                mapset_version: candidate.tag.clone().ok_or("mapSource.releaseMissing")?,
                release_published_at: candidate.source_id.as_ref().and_then(|id| {
                    let map = session
                        .trusted
                        .config
                        .map_repositories
                        .iter()
                        .find(|map| &map.id == id)?;
                    crate::map_sources::independent_published_at(map, candidate.tag.as_deref()?)
                }),
            }),
        };
        let inspection = DownloadInspection {
            file_name: file_name.to_owned(),
            maps: Some(sets),
        };
        let batch = stage(
            state,
            session,
            request,
            Some((node_id, candidate, inspection)),
        )?;
        session.trusted.map_release_members.insert(
            candidate.id.clone(),
            batch
                .external
                .iter()
                .map(|external| (external.node_id.clone(), external.candidate_id.clone()))
                .collect(),
        );
        session
            .map_payload
            .get_or_insert_with(Default::default)
            .dependencies
            .push(batch);
        crate::mod_changes::planning::remember_payloads(session)?;
        Ok(true)
    })();
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_file(zip);
    }
    result
}
