use super::*;
use crate::mod_changes::{
    model::ChangeRequest,
    mutations::{regional_release_source, related_release_source},
};

pub(super) fn attach_root(
    trusted: &mut TrustedInventory,
    root: &RootRequest,
    repository_id: &str,
    data_root: &Path,
) -> Result<bool, String> {
    let Some(repo) = repository(trusted, repository_id) else {
        return Ok(false);
    };
    let asset_name = root.asset_name.as_deref();
    let Some(candidate) = candidates::for_root_asset(repo, None, &trusted.config, asset_name)
        .into_iter()
        .find(|candidate| {
            root.intent.candidate_id.as_ref() == Some(&candidate.id) && candidate.installable
        })
    else {
        return Ok(false);
    };
    project(
        trusted,
        repository_id,
        vec![candidate],
        asset_name,
        None,
        data_root,
    )
}

pub(in crate::mod_changes::planning) fn attach_dependencies(
    trusted: &mut TrustedInventory,
    request: &ChangeRequest,
    data_root: &Path,
) {
    let replacements = trusted
        .config
        .repositories
        .iter()
        .filter(|repo| {
            crate::config::official_regional_mirror_target(&trusted.config, repo)
                || trusted
                    .installed_mods
                    .iter()
                    .any(|item| item.replacement_repository_id.as_deref() == Some(repo.id.as_str()))
                || request.roots.iter().any(|root| {
                    root.enabled
                        && root.member_key.is_none()
                        && root.candidate_id.is_some()
                        && root.node_id.strip_prefix("mod:") == Some(repo.id.as_str())
                })
        })
        .map(|repo| repo.id.clone())
        .collect::<Vec<_>>();
    for id in replacements {
        let Some(repo) = repository(trusted, &id) else {
            continue;
        };
        let candidates = candidates::for_repository(repo, None, false, &trusted.config);
        if let Err(error) = project(trusted, &id, candidates, None, Some(request), data_root) {
            log::debug!("整链无法确认换源候选：仓库={id}，原因={error}");
        }
    }
}

fn repository<'a>(
    trusted: &'a TrustedInventory,
    repository_id: &str,
) -> Option<&'a ModRepositoryConfig> {
    trusted
        .config
        .repositories
        .iter()
        .find(|repo| repo.id == repository_id && !repo.plugin_guid.trim().is_empty())
}

pub(super) fn zip_candidate(
    repo: &ModRepositoryConfig,
    candidate: &Candidate,
    asset_name: Option<&str>,
) -> bool {
    candidate.installable
        && !candidate.raw
        && repo
            .cached_releases
            .iter()
            .find(|release| candidate.tag.as_ref() == Some(&release.tag_name))
            .and_then(|release| {
                releases::select_install_asset(
                    &releases::RepositoryRequest::from(repo),
                    &repo.asset_rules,
                    release,
                    asset_name,
                )
            })
            .is_some_and(|asset| {
                Path::new(&asset.name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
            })
}

fn project(
    trusted: &mut TrustedInventory,
    repository_id: &str,
    mut candidates: Vec<Candidate>,
    asset_name: Option<&str>,
    dependency_request: Option<&ChangeRequest>,
    data_root: &Path,
) -> Result<bool, String> {
    if candidates.is_empty() {
        return Ok(false);
    }
    let Some(repo) = repository(trusted, repository_id) else {
        return Ok(false);
    };
    let target_id = format!("mod:{repository_id}");
    let Some(target_node) = trusted
        .inventory
        .nodes
        .iter()
        .find(|node| node.id == target_id && node.current.is_none())
    else {
        return Ok(false);
    };
    let mut providers = trusted
        .inventory
        .nodes
        .iter()
        .flat_map(|node| {
            node.current
                .iter()
                .flat_map(move |current| current.provides.iter().map(move |plugin| (node, plugin)))
        })
        .filter(|(_, plugin)| same_guid(&repo.plugin_guid, &plugin.guid));
    let Some((node, plugin)) = providers.next() else {
        return Ok(false);
    };
    if providers.next().is_some()
        || node.kind != NodeKind::Mod
        || !node.mutable
        || node.id.starts_with("map-dll:")
        || dependency_request.is_some_and(|request| {
            request
                .roots
                .iter()
                .any(|root| root.node_id == node.id || root.node_id == target_id)
                || request
                    .repair_dependencies_of
                    .as_deref()
                    .is_some_and(|owner| owner == node.id || owner == target_id)
        })
    {
        return Ok(false);
    }
    let Some(files) = trusted.files.get(&node.id) else {
        return Ok(false);
    };
    let declared = trusted.declared_bundle_switch_members.get(&node.id);
    let manifest = match files.manifests.as_slice() {
        [manifest] if declared.is_none() => Some(manifest),
        [] if dependency_request.is_none()
            && node.enabled
            && plugin.enabled
            && files.summary.repository_id.as_deref().is_some_and(|id| {
                crate::config::unique_mod_repository_by_id(&trusted.config, id).is_some_and(
                    |previous| {
                        crate::config::official_regional_mirror_pair(
                            &trusted.config,
                            previous,
                            repo,
                        )
                    },
                )
            }) =>
        {
            None
        }
        _ => return Ok(false),
    };
    let Some(key) = plugin.member_key.as_deref() else {
        return Ok(false);
    };
    let Some(item) = representative(trusted, repo, files).filter(|item| {
        !item.is_dependency
            && item.bundled_with_dll.is_none()
            && item.package_id.as_deref() == manifest.map(|record| record.repository_id.as_str())
            && item
                .guid
                .as_deref()
                .is_some_and(|guid| same_guid(guid, &repo.plugin_guid))
    }) else {
        return Ok(false);
    };
    let regional = manifest.is_none_or(|record| {
        regional_release_source(&trusted.config, repo, record, dependency_request.is_none())
            .is_some()
    }) && mods::repository_matches_mod(
        repo,
        item.guid.as_deref(),
        item.product_name.as_deref(),
        item.original_filename.as_deref(),
        item.version.as_deref(),
    );
    let automatic = regional
        || (manifest.is_some() && item.replacement_repository_id.as_deref() == Some(repository_id));
    candidates.retain(|candidate| {
        let (Some(tag), Some(prerelease)) = (
            candidate.tag.as_deref(),
            candidate
                .provides
                .first()
                .and_then(|plugin| plugin.prerelease),
        ) else {
            return false;
        };
        (automatic
            && repo.channel.allows_prerelease(prerelease)
            && zip_candidate(repo, candidate, asset_name))
            || (dependency_request.is_none()
                && manifest.is_some_and(|record| {
                    related_release_source(&trusted.config, repo, record, tag, prerelease)
                }))
    });
    if candidates.is_empty() {
        return Ok(false);
    }
    let roots = TransactionRoots {
        game_root: trusted.game_root.clone(),
        data_root: data_root.into(),
    };
    let copy = Copy {
        node,
        files,
        item,
        identity: mods::PluginIdentity::from_installed(item, &trusted.config),
    };
    let retired = retirement_proof(&roots, &copy, key.into(), regional)?;
    let mut summary = files.clone();
    let target = trusted.files.get(&target_id).ok_or(AMBIGUOUS)?;
    summary.summary.label.clone_from(&target.summary.label);
    summary
        .summary
        .name_i18n
        .clone_from(&target.summary.name_i18n);
    let mut projected = node.clone();
    projected.candidates_complete = target_node.candidates_complete;
    let previous_id = node.id.clone();
    let declared = declared.cloned();
    let proof = Consolidation {
        node: projected,
        files: summary,
        retired: vec![],
        replaced_ids: BTreeSet::from([previous_id.clone(), target_id.clone()]),
        guid_zip: false,
    };
    attach(trusted, repository_id, candidates, proof, Some(retired));
    if let Some(keys) = declared {
        trusted.declared_bundle_switch_members.remove(&previous_id);
        trusted
            .declared_bundle_switch_members
            .insert(target_id, keys);
    }
    Ok(true)
}
