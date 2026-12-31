use super::{
    inventory, live_game, mutations, session::PlanSession, transaction::verify_frozen_targets,
};
use crate::{
    app_state::AppState,
    game,
    models::{AppConfig, ReleaseInfo},
    mods,
};
use std::path::{Path, PathBuf};

const TARGET_CHANGED: &str = "modChanges.targetChanged";

pub(super) fn configured_game_root(state: &AppState, config: &AppConfig) -> Option<PathBuf> {
    if state.config.is_isolated_mod_install() {
        let staged = Path::new(&config.game.path);
        return staged.is_absolute().then(|| staged.to_path_buf());
    }
    game::detect_game_root(&config.game)
}

pub(super) fn current_target(state: &AppState) -> Result<(PathBuf, AppConfig), String> {
    let config = state.config.load().map_err(|_| TARGET_CHANGED)?;
    let detected = configured_game_root(state, &config).ok_or(TARGET_CHANGED)?;
    let root = game::resolve_existing_ancestor(&detected).map_err(|_| TARGET_CHANGED)?;
    Ok((root, config))
}

pub(super) fn check_scope(
    state: &AppState,
    session: &PlanSession,
    root: &Path,
    config: &AppConfig,
) -> Result<String, String> {
    if root != session.trusted.game_root {
        return Err(TARGET_CHANGED.into());
    }
    let scope = inventory::replan_scope(state, root, config)?;
    if session.trusted.replan_scope.as_deref() == Some(scope.as_str()) {
        return Ok(scope);
    }
    if let Some(claim) = session
        .map_payload
        .as_ref()
        .and_then(|maps| maps.release_claim())
    {
        // The selected map can move from a live single-map snapshot into config.
        // All other settings still use the ordinary scope guard.
        claim.verify(state)?;
        let current_scope = without_selected_map(state, root, config, &claim.map.id)?;
        crate::map_sources::progress::check_catalog_download(
            config,
            &claim.map,
            &claim.release,
            &claim.asset,
        )?;
        if session.plan.replan_scope.as_deref() == Some(current_scope.as_str()) {
            return session
                .trusted
                .replan_scope
                .clone()
                .ok_or_else(|| TARGET_CHANGED.into());
        }
    }
    Err(TARGET_CHANGED.into())
}

pub(super) fn without_selected_map(
    state: &AppState,
    root: &Path,
    config: &AppConfig,
    map_id: &str,
) -> Result<String, String> {
    let mut config = config.clone();
    config.map_repositories.retain(|map| map.id != map_id);
    inventory::replan_scope(state, root, &config)
}

pub(super) fn check_revision(
    state: &AppState,
    session: &PlanSession,
    root: &Path,
    scope: &str,
    recovered: bool,
    frozen: Option<&[super::application_progress::OwnedMutation]>,
) -> Result<(), String> {
    let disk = inventory::disk_revision(state, root, scope)?;
    let (current_root, config) = current_target(state)?;
    check_scope(state, session, &current_root, &config)?;
    let revision = inventory::revision_for_disk(&config, disk)?;
    if revision == session.trusted.revision {
        return Ok(());
    }
    // The session solves and downloads against its frozen catalog. A refresh may
    // add unrelated releases, but it must not change the approved inputs or disk.
    if !recovered
        && inventory::revision_for_disk(&session.trusted.config, disk)? == session.trusted.revision
        && release_evidence_unchanged(session, &config)?
    {
        return Ok(());
    }
    live_game::check_plan(state, session)?;
    if recovered || !session.may_replan_inventory() {
        return Err(TARGET_CHANGED.into());
    }
    let roots = mutations::transaction_roots(state, session)?;
    if let Some(solved) = &session.solved {
        for batch in session.selected_map_batches(solved) {
            batch.verify_claims(&roots, session)?;
        }
    }
    if !session.release_target_claims.is_empty() {
        let solved = session.solved.as_ref().ok_or(TARGET_CHANGED)?;
        session
            .release_target_claims
            .verify(state, session, solved)?;
    }
    if let Some(changes) = frozen {
        verify_frozen_targets(&roots, changes.iter().map(|change| &change.mutation))
            .map_err(|_| TARGET_CHANGED)?;
    } else if !session.plan.retired_mod_copies.is_empty() {
        return Err(TARGET_CHANGED.into());
    }
    Err("modChanges.inventoryChanged".into())
}

fn release_evidence_unchanged(session: &PlanSession, config: &AppConfig) -> Result<bool, String> {
    let before = &session.trusted.config;
    for installed in session.trusted.installed_mods.iter() {
        let Some(binding) = installed
            .repository_binding
            .as_ref()
            .filter(|binding| binding.is_valid())
        else {
            continue;
        };
        let current = mods::release_prerelease_metadata(config, binding);
        // Learning the same verdict as the installed fallback does not change
        // the plan. A different verdict or withdrawal of proof may change it.
        if current != Some(installed.prerelease)
            && current != mods::release_prerelease_metadata(before, binding)
        {
            return Ok(false);
        }
    }

    let Some(solved) = &session.solved else {
        return Ok(false);
    };
    for candidate in solved.nodes.iter().filter_map(|node| node.current.as_ref()) {
        let map = candidate.id.starts_with("map-release:");
        if !map && !candidate.id.starts_with("release:") {
            continue;
        }
        let Some((source, tag)) = candidate.source_id.as_deref().zip(candidate.tag.as_deref())
        else {
            return Ok(false);
        };
        let (Some(old), Some(new)) = (
            cached_release(before, map, source, tag),
            cached_release(config, map, source, tag),
        ) else {
            return Ok(false);
        };
        if !inventory::same_release_snapshot(old, new)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn cached_release<'a>(
    config: &'a AppConfig,
    map: bool,
    source: &str,
    tag: &str,
) -> Option<&'a ReleaseInfo> {
    let releases = if map {
        &crate::level_sets::map_repository_by_id(&config.map_repositories, source)?.cached_releases
    } else {
        &config
            .repositories
            .iter()
            .find(|repo| repo.id == source)?
            .cached_releases
    };
    releases.iter().find(|release| release.tag_name == tag)
}
