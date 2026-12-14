use super::super::{inventory::*, model::*};
use crate::{map_sources, models::*, releases};
use std::collections::{BTreeMap, BTreeSet};

/// Follow required identities through the cached catalog, including transitive map dependencies.
pub(crate) fn append(trusted: &mut TrustedInventory) {
    let mut pending = trusted
        .inventory
        .nodes
        .iter()
        .flat_map(|node| node.current.iter().chain(&node.candidates))
        .flat_map(required_maps)
        .collect::<BTreeSet<_>>();
    if pending.is_empty() {
        return;
    }
    let mut by_identity = BTreeMap::<String, Vec<_>>::new();
    let mut source_counts = BTreeMap::<&str, usize>::new();
    for map in &trusted.config.map_repositories {
        *source_counts.entry(&map.id).or_default() += 1;
    }
    for map in &trusted.config.map_repositories {
        let source_id = map.source_id.as_deref();
        let source_enabled = !is_developer_source(source_id)
            || source_id.is_some_and(|id| trusted.config.developer.active(id).is_some());
        if source_enabled
            && map_sources::map_is_available(map, &trusted.config.region)
            && source_counts.get(map.id.as_str()) == Some(&1)
            && let Some(id) = relation_id(map)
        {
            by_identity
                .entry(id.to_ascii_lowercase())
                .or_default()
                .push((id, map));
        }
    }
    let mut visited = BTreeSet::new();
    while let Some(map_id) = pending.pop_first() {
        if !visited.insert(map_id.clone()) {
            continue;
        }
        let Some(sources) = by_identity.get(&map_id) else {
            continue;
        };
        let id = format!("map-dependency:{map_id}");
        let mut installed = trusted
            .inventory
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                node.id == id
                    || node
                        .current
                        .iter()
                        .chain(&node.candidates)
                        .any(|candidate| {
                            candidate
                                .mapid
                                .as_deref()
                                .is_some_and(|id| id.eq_ignore_ascii_case(&map_id))
                        })
            });
        let existing = installed.next().map(|(index, _)| index);
        if installed.next().is_some() {
            continue;
        }
        let candidates = sources
            .iter()
            .flat_map(|(mapid, map)| {
                map.cached_releases
                    .iter()
                    .filter_map(|release| candidate(mapid, map, release))
            })
            .collect::<Vec<_>>();
        pending.extend(candidates.iter().flat_map(required_maps));
        let complete = sources
            .iter()
            .all(|(_, map)| map.last_error.is_none() && map.releases_cached_at.is_some());
        if let Some(index) = existing {
            let node = &mut trusted.inventory.nodes[index];
            let existing = node
                .candidates
                .iter()
                .map(|candidate| &candidate.id)
                .collect::<BTreeSet<_>>();
            let added = candidates
                .into_iter()
                .filter(|candidate| !existing.contains(&candidate.id))
                .collect::<Vec<_>>();
            node.candidates_complete = complete;
            if let Some(files) = trusted.files.get_mut(&node.id) {
                files.summary.candidates.extend(added.iter().map(summary));
            }
            node.candidates.extend(added);
            continue;
        }
        let first = sources[0].1;
        let summaries = candidates.iter().map(summary).collect();
        trusted.inventory.nodes.push(ChangeNode {
            id: id.clone(),
            kind: NodeKind::Map,
            current: None,
            enabled: false,
            mutable: true,
            candidates,
            candidates_complete: complete,
        });
        trusted.files.insert(
            id.clone(),
            NodeFiles {
                summary: NodeSummary {
                    node_id: id,
                    label: if first.name.trim().is_empty() {
                        first.level_set_name.clone()
                    } else {
                        first.name.clone()
                    },
                    name_i18n: first.name_i18n.clone(),
                    map_name_zh: Some(first.level_set_name_zh.clone()),
                    kind: NodeKind::Map,
                    presentation_kind: None,
                    enabled: false,
                    repository_id: None,
                    package_id: None,
                    dll_files: Vec::new(),
                    members: Vec::new(),
                    bundle_parent_node_id: None,
                    map_dir_name: None,
                    map_id: None,
                    subject_tag: None,
                    candidates: summaries,
                },
                manifests: Vec::new(),
                map_path: None,
                map_metadata: None,
                file_conflicts: Vec::new(),
            },
        );
    }
}

fn required_maps(candidate: &Candidate) -> impl Iterator<Item = String> + '_ {
    candidate.relations.iter().filter_map(|owned| {
        let relation = &owned.relation;
        let id = relation.map_id.as_deref()?.trim();
        (relation.kind == RelationKind::Requires && !relation.optional && !id.is_empty())
            .then(|| id.to_ascii_lowercase())
    })
}

fn summary(candidate: &Candidate) -> CandidateSummary {
    CandidateSummary {
        id: candidate.id.clone(),
        tag: candidate.tag.clone(),
    }
}

fn prerelease(release: &ReleaseInfo) -> bool {
    releases::resolve_prerelease(
        release.api_prerelease,
        release.prerelease,
        Some(&release.tag_name),
    )
}

pub(in crate::mod_changes) fn eligible(map: &MapRepositoryConfig, release: &ReleaseInfo) -> bool {
    !release.draft
        && (map_sources::map_tag(map).is_some()
            || !matches!(
                (map.channel, prerelease(release)),
                (Channel::Stable, true) | (Channel::Beta, false)
            ))
}

fn candidate(mapid: &str, map: &MapRepositoryConfig, release: &ReleaseInfo) -> Option<Candidate> {
    if !eligible(map, release) {
        return None;
    }
    let asset = map_sources::select_map_stage_asset(map, release, None)?;
    if asset.download_url.trim().is_empty() {
        return None;
    }
    let version = info_version(map, release);
    let mut relations = crate::mods::effective_map_relations(map, Some(&release.tag_name));
    super::require_framework(&mut relations);
    Some(Candidate {
        id: format!("map-release:{}:{}", map.id, release.tag_name),
        source_id: Some(map.id.clone()),
        tag: Some(release.tag_name.clone()),
        version: Some(version.clone()),
        map_identity: Some(ProvidedPlugin {
            member_key: None,
            guid: crate::level_sets::map_identity(
                &map.level_set_name,
                Some(&map.level_set_name_zh),
                &map.author,
            )?,
            version: Some(version),
            prerelease: Some(prerelease(release)),
            enabled: true,
        }),
        mapid: Some(mapid.to_owned()),
        provides: Vec::new(),
        relations: owned(relations, None),
        relations_known: true,
        installable: true,
        raw: false,
        verification_pending: true,
    })
}

fn relation_id(map: &MapRepositoryConfig) -> Option<String> {
    crate::map_identity::normalize(map.mapid.as_deref()?)
}

fn info_version(map: &MapRepositoryConfig, release: &ReleaseInfo) -> String {
    let same_tag = |version: &str| {
        version.trim().eq_ignore_ascii_case(release.tag_name.trim())
            || releases::compare_release_versions(version, &release.tag_name)
                == Some(std::cmp::Ordering::Equal)
    };
    map.asset_versions
        .iter()
        .find(|entry| same_tag(&entry.mapset_version))
        .map(|entry| entry.info_version.as_str())
        .filter(|version| !version.trim().is_empty())
        .or_else(|| {
            release
                .version
                .as_deref()
                .filter(|version| !version.trim().is_empty())
        })
        .unwrap_or(&release.tag_name)
        .trim()
        .to_owned()
}
