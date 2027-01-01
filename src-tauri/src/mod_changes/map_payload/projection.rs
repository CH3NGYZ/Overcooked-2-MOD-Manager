//! Merge actual sandbox maps into the trusted baseline without uninstalling it.
use super::*;
use crate::mod_changes::session::log_detail;
use std::collections::HashSet;

pub(super) fn seed_snapshots(
    config: &crate::models::AppConfig,
    metadata: &[&crate::asset_bundle::LevelSetMetadata],
    primary: Option<MapSource<'_, '_>>,
    manifests: &Path,
    operation: &str,
) -> Result<Vec<String>, String> {
    let mut snapshots = archive::read_map_relation_snapshots(manifests);
    let mut notices = Vec::new();
    for metadata in metadata {
        let explicit = primary.filter(|(main, _)| std::ptr::eq(*main, *metadata));
        if let Some((_, map)) = explicit {
            log::info!(
                "规划地图来源：操作={operation}，地图身份={}，选中来源={}",
                diagnostic(&(
                    metadata.name.as_str(),
                    metadata.name_zh.as_deref(),
                    metadata.author.as_str(),
                    metadata.version.as_str()
                )),
                log_detail(format_args!(
                    "map_id={:?} source_id={:?} provider={:?} repo={:?}/{:?} channel={:?} tag={:?} release_derived={} release_cache_unix_ms={:?} cached_releases={} base_relations={} relation_overrides={} last_error={:?}",
                    map.id,
                    map.source_id,
                    map.provider,
                    map.username,
                    map.repository,
                    map.channel,
                    map.tag,
                    map.release_derived,
                    map.releases_cached_at,
                    map.cached_releases.len(),
                    map.relations.len(),
                    map.release_relations.len(),
                    map.last_error
                        .as_deref()
                        .map(crate::locale_tag::diagnostic_tag),
                ))
            );
        }
        let matched = || {
            level_sets::source_relations::matching_maps(
                config,
                &metadata.name,
                metadata.name_zh.as_deref(),
                &metadata.author,
            )
        };
        if explicit.is_none() {
            let resolution =
                level_sets::source_relations::resolve(matched(), &metadata.version, &[]);
            log::info!(
                "规划地图来源：操作={operation}，地图身份={}，未指定来源，候选来源={}，适用声明={}，未覆盖此版本的来源={}，声明冲突={}，共同依赖={}",
                diagnostic(&(
                    metadata.name.as_str(),
                    metadata.name_zh.as_deref(),
                    metadata.author.as_str(),
                    metadata.version.as_str()
                )),
                diagnostic(&resolution.source_labels),
                resolution.applicable_sources,
                diagnostic(&resolution.uncovered_sources),
                resolution.conflict,
                diagnostic(&resolution.relations)
            );
            let display = metadata
                .name_zh
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&metadata.name);
            if resolution.conflict {
                notices.push(crate::locale_tag::with_params(
                    "levelSet.localMapSourceConflict",
                    &[
                        ("map", display),
                        ("sources", &resolution.source_labels.join(", ")),
                    ],
                ));
            }
            if resolution.applicable_sources == 0 && !resolution.uncovered_sources.is_empty() {
                notices.push(crate::locale_tag::with_params(
                    "levelSet.localMapSourceVersionUnconfirmed",
                    &[
                        ("map", display),
                        ("version", &metadata.version),
                        ("sources", &resolution.uncovered_sources.join("\n")),
                    ],
                ));
            }
        }
        let sources = explicit
            .map(|(_, map)| vec![map])
            .unwrap_or_else(|| matched().collect());
        for map in sources {
            let installed_mapset_version = snapshots
                .entries
                .get(&map.id)
                .filter(|entry| {
                    level_sets::installed_map_identity_matches(
                        &entry.level_set_name,
                        Some(&entry.level_set_name_zh),
                        &entry.author,
                        &map.level_set_name,
                        Some(&map.level_set_name_zh),
                        &map.author,
                    )
                })
                .map(|entry| entry.installed_mapset_version.clone())
                .unwrap_or_default();
            snapshots.entries.insert(
                map.id.clone(),
                crate::models::MapRelationSnapshot {
                    repository_id: map.id.clone(),
                    mapid: map.mapid.clone(),
                    level_set_name: map.level_set_name.clone(),
                    level_set_name_zh: map.level_set_name_zh.clone(),
                    author: map.author.clone(),
                    group_i18n: map.group_i18n.clone(),
                    group: map.group.clone(),
                    relations: map.relations.clone(),
                    file_conflicts: map.file_conflicts.clone(),
                    release_relations: map.release_relations.clone(),
                    installed_mapset_version,
                    installed_release_published_at: None,
                },
            );
        }
    }
    archive::write_map_relation_snapshots(manifests, &snapshots)?;
    Ok(notices)
}

fn diagnostic(value: &impl std::fmt::Debug) -> String {
    log_detail(format_args!("{value:?}"))
}

pub(super) fn merge(
    session: &mut PlanSession,
    roots: &TransactionRoots,
    batch: &mut MapBatch,
    projected: Inventory,
    projected_files: BTreeMap<String, NodeFiles>,
    previous_registry: &[level_sets::RegisteredLevelSetPlugin],
    chosen: &[&level_sets::ImportedLevelSet],
    primary: Option<MapSource<'_, '_>>,
    dependency: Option<(&str, &Candidate)>,
) -> Result<(), String> {
    let mut replacement_path = if dependency.is_none() {
        session.wire_request.map_replacement_path.clone()
    } else {
        None
    };
    let installed_sources = if primary.is_some() {
        let manifests = super::super::mutations::data("manifests").resolve(roots)?;
        Some(archive::read_map_relation_snapshots(&manifests))
    } else {
        None
    };
    let exact_source = primary.is_some_and(|(metadata, source)| {
        level_sets::installed_map_identity_matches(
            &metadata.name,
            metadata.name_zh.as_deref(),
            &metadata.author,
            &source.level_set_name,
            Some(&source.level_set_name_zh),
            &source.author,
        )
    });
    // A dependency's authority is the verified solver candidate, not the UI directory.
    if let Some((_, advertised)) = dependency {
        let (_, source) = primary.ok_or("modChanges.targetChanged")?;
        if !batch.downloaded
            || !exact_source
            || advertised.source_id.as_deref() != Some(source.id.as_str())
        {
            return Err("modChanges.targetChanged".into());
        }
    }
    let mut taken = session
        .trusted
        .files
        .values()
        .filter_map(|files| files.summary.map_dir_name.as_ref())
        .map(|name| name.to_lowercase())
        .collect::<HashSet<_>>();
    let mut imported: Vec<crate::asset_bundle::LevelSetMetadata> = Vec::new();
    let mut previous_matches = BTreeSet::new();
    for mut node in projected
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Map)
        .cloned()
    {
        let mut files = projected_files
            .get(&node.id)
            .cloned()
            .ok_or("modChanges.targetChanged")?;
        let metadata = files
            .map_metadata
            .clone()
            .ok_or("metadataRead.taskFailed")?;
        let stage_path = files.map_path.clone().ok_or("modChanges.targetChanged")?;
        if !node.mutable {
            return Err(InstallBlock::Unrecognized.report(&node.id, &stage_path));
        }
        if imported
            .iter()
            .any(|existing| level_sets::same_level_set(existing, &metadata))
        {
            return Err(InstallBlock::PathCollision.report(&node.id, &stage_path));
        }
        let matches = session
            .trusted
            .files
            .iter()
            .filter(|(_, files)| {
                files
                    .map_metadata
                    .as_ref()
                    .is_some_and(|old| level_sets::same_level_set(old, &metadata))
            })
            .map(|(id, files)| (id.clone(), files.clone()))
            .collect::<Vec<_>>();
        if matches.len() > 1 {
            let paths = matches
                .iter()
                .filter_map(|(_, old)| old.map_path.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            let display = metadata
                .name_zh
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&metadata.name);
            return Err(super::super::mutations::report_install_block(
                "levelSet.mapDuplicateInstallTargets",
                &node.id,
                &[("map", display), ("paths", &paths)],
            ));
        }
        let original_name = files
            .summary
            .map_dir_name
            .as_deref()
            .ok_or("modChanges.targetChanged")?;
        let authored = chosen.iter().any(|set| {
            set.dir_name == original_name && set.layout == crate::models::LevelSetLayout::Bepinex
        });
        let previous = matches.first().map(|(_, old)| old);
        let old_name = previous.and_then(|old| old.summary.map_dir_name.as_deref());
        let source = primary
            .filter(|(main, _)| level_sets::same_level_set(main, &metadata))
            .map(|(_, source)| source);
        let keep_directory = if let Some(source) = source {
            // The persisted binding still identifies a source after it leaves the catalog.
            let installed_source = installed_sources.as_ref().and_then(|snapshots| {
                level_sets::installed_repository_id(
                    snapshots,
                    &metadata.name,
                    metadata.name_zh.as_deref(),
                    &metadata.author,
                )
            });
            let same_source = installed_source == Some(source.id.as_str());
            let switching = previous.is_some() && installed_source.is_some() && !same_source;
            if switching || replacement_path.is_some() {
                let recorded = installed_sources
                    .iter()
                    .flat_map(|snapshots| &snapshots.entries)
                    .filter(|(key, entry)| {
                        key.starts_with(level_sets::INSTALLED_PREFIX)
                            && !entry.repository_id.is_empty()
                            && level_sets::installed_map_identity_matches(
                                &metadata.name,
                                metadata.name_zh.as_deref(),
                                &metadata.author,
                                &entry.level_set_name,
                                Some(&entry.level_set_name_zh),
                                &entry.author,
                            )
                    });
                let current_id = matches.first().and_then(|(id, _)| {
                    session
                        .trusted
                        .inventory
                        .nodes
                        .iter()
                        .find(|node| &node.id == id)
                        .and_then(|node| node.current.as_ref()?.mapid.as_deref())
                });
                let mut ids = recorded
                    .map(|(_, entry)| entry.mapid.as_deref().or(current_id))
                    .peekable();
                if ids.peek().is_none() {
                    if !crate::map_sources::alternatives::installed_id_matches(
                        &session.trusted.config,
                        source,
                        current_id,
                    ) {
                        return Err("modChanges.targetChanged".into());
                    }
                } else if installed_source.is_none()
                    || !ids.all(|id| {
                        crate::map_sources::alternatives::installed_id_matches(
                            &session.trusted.config,
                            source,
                            id,
                        )
                    })
                {
                    return Err("modChanges.targetChanged".into());
                }
            }
            if dependency.is_some() {
                switching
            } else if let Some(expected) = replacement_path.take() {
                let old_path = previous
                    .and_then(|old| old.map_path.as_deref())
                    .ok_or("modChanges.targetChanged")?;
                let directory = crate::display_path::display_path(roots.game_root.join(old_path));
                if same_source
                    || !batch.downloaded
                    || !exact_source
                    || key(&directory) != key(&expected)
                {
                    return Err("modChanges.targetChanged".into());
                }
                let repository = format!("{}/{}", source.username, source.repository);
                let label = if source.source_name.trim().is_empty() {
                    repository
                } else {
                    format!("{} · {repository}", source.source_name)
                };
                batch.notices.push(crate::locale_tag::with_params(
                    "mapVersion.sourceSwitchPlan",
                    &[("source", &label), ("directory", &directory)],
                ));
                true
            } else if switching {
                return Err("modChanges.targetChanged".into());
            } else {
                false
            }
        } else {
            false
        };
        let name = if let Some(old_name) =
            old_name.filter(|old| keep_directory || key(old) == key(original_name))
        {
            old_name.to_owned()
        } else if taken.insert(original_name.to_lowercase()) {
            original_name.to_owned()
        } else if authored {
            return Err(super::super::mutations::report_install_block(
                "archive.targetExists",
                &node.id,
                &[("path", original_name)],
            ));
        } else {
            level_sets::allocate_dir_name(original_name, &metadata, &mut taken, false)
        };
        let (id, old_path, enabled) = if let Some((id, old)) = matches.first() {
            if !previous_matches.insert(id.clone()) {
                return Err(InstallBlock::PathCollision
                    .report(id, old.map_path.as_deref().unwrap_or(&stage_path)));
            }
            (id.clone(), old.map_path.clone(), old.summary.enabled)
        } else {
            let mut id = dependency.map_or_else(|| format!("map:{name}"), |(id, _)| id.to_owned());
            if dependency.is_none() && session.trusted.files.contains_key(&id) {
                id = format!("map-import:{}:{name}", session.plan.plan_id);
            }
            (id, None, true)
        };
        if dependency.is_some_and(|(expected, _)| id != expected) {
            return Err("modChanges.targetChanged".into());
        }
        let package = session
            .trusted
            .level_roots
            .package_root()
            .map(|root| relative(&session.trusted.game_root, root))
            .transpose()?
            .unwrap_or_else(|| crate::framework::DIYLEVEL_DIR.to_string());
        let target_prefix = super::super::level_trees::map_destination(
            &session.trusted.game_root,
            &name,
            enabled,
            Some(&package),
        )?;
        let mut candidate = node.current.take().ok_or("modChanges.targetChanged")?;
        candidate.id = dependency.map_or_else(
            || format!("map-import:{}:{id}", session.plan.plan_id),
            |(_, advertised)| advertised.id.clone(),
        );
        // Explicit imports compare info versions. The Release tag is recorded in the snapshot.
        if let Some((_, advertised)) = dependency {
            candidate.source_id.clone_from(&advertised.source_id);
            candidate.tag.clone_from(&advertised.tag);
        }
        candidate.version = Some(metadata.version.clone());
        candidate.map_identity = level_sets::map_identity(
            &metadata.name,
            metadata.name_zh.as_deref(),
            &metadata.author,
        )
        .map(|guid| ProvidedPlugin {
            member_key: Some(target_prefix.clone()),
            guid,
            version: Some(metadata.version.clone()),
            prerelease: None,
            enabled: true,
        });
        let mut roles = BTreeMap::new();
        let mut member_files = BTreeMap::new();
        for member in &files.summary.members {
            let mut target_key = Some(member.key.clone());
            remap_key(&mut target_key, &stage_path, &target_prefix)?;
            if let Some(target_key) = target_key {
                member_files.insert(
                    target_key.clone(),
                    remap_display_path(&member.dll_file, &stage_path, &target_prefix)?,
                );
                roles.extend(member.role.map(|role| (target_key, role)));
            }
        }
        for plugin in &mut candidate.provides {
            remap_key(&mut plugin.member_key, &stage_path, &target_prefix)?;
        }
        for owned in &mut candidate.relations {
            remap_key(&mut owned.owner_member_key, &stage_path, &target_prefix)?;
        }
        log::info!(
            "规划地图安装：操作={}，地图={}，版本={}，节点={}，启用={enabled}，旧位置={}，目标位置={}，依赖={}",
            session.operation_id(),
            diagnostic(&metadata.name),
            diagnostic(&metadata.version),
            diagnostic(&id),
            diagnostic(&old_path),
            diagnostic(&target_prefix),
            diagnostic(&candidate.relations)
        );
        if let Some(old) = session
            .trusted
            .inventory
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.current.as_ref())
        {
            inherit_switches(
                old,
                &mut candidate,
                old_path.as_deref().map(|old| (old, target_prefix.as_str())),
            )?;
        }
        files.summary.node_id = id.clone();
        files.summary.map_dir_name = Some(name.clone());
        if let Some(map) = source {
            // Only the ZIP's verified main map may use the online card title.
            files.summary.label = if map.name.trim().is_empty() {
                format!("{}/{}", map.username, map.repository)
            } else {
                map.name.clone()
            };
            files.summary.name_i18n.clone_from(&map.name_i18n);
            files.summary.map_name_zh = None;
            files.summary.map_id = Some(map.id.clone());
        }
        let mut projected_members = Vec::new();
        for plugin in &candidate.provides {
            let Some(member_key) = plugin.member_key.as_ref() else {
                continue;
            };
            let dll_file = member_files
                .get(member_key)
                .ok_or_else(|| InstallBlock::Unrecognized.report(&id, member_key))?;
            projected_members.push(MemberSummary {
                key: member_key.clone(),
                dll_file: dll_file.clone(),
                enabled: plugin.enabled,
                guid: (!plugin.guid.is_empty()).then(|| plugin.guid.clone()),
                role: roles.get(member_key).copied(),
            });
        }
        files.summary.members = projected_members;
        batch.member_roles.insert(candidate.id.clone(), roles);
        batch
            .member_files
            .insert(candidate.id.clone(), member_files);
        files.summary.dll_files = files
            .summary
            .members
            .iter()
            .map(|member| member.dll_file.clone())
            .collect();
        let physical = super::super::mutations::game(&stage_path).resolve(&TransactionRoots {
            game_root: batch.stage_root.clone(),
            data_root: batch.manifests_root.clone(),
        })?;
        let staged = StagedMap {
            node_id: id.clone(),
            candidate_id: candidate.id.clone(),
            enabled,
            stage_path,
            stage_fingerprint: StagedTree::capture(physical)?.fingerprint,
            member_prefix: target_prefix,
            target_dir: name,
            old_path,
        };
        batch.file_conflicts.insert(
            candidate.id.clone(),
            std::mem::take(&mut files.file_conflicts),
        );
        insert_candidate(
            session,
            &id,
            candidate,
            files,
            NodeKind::Map,
            enabled,
            dependency.is_none(),
        )?;
        batch.node_ids.insert(id);
        batch.maps.push(staged);
        imported.push(metadata);
    }
    if imported.len() != chosen.len() || replacement_path.is_some() {
        return Err("modChanges.targetChanged".into());
    }
    let registry = level_sets::read_registered_plugins(&batch.manifests_root);
    for mut node in projected
        .nodes
        .into_iter()
        .filter(|node| node.kind != NodeKind::Map)
    {
        let mut files = projected_files
            .get(&node.id)
            .cloned()
            .ok_or("modChanges.targetChanged")?;
        let source = files
            .summary
            .members
            .first()
            .ok_or_else(|| {
                InstallBlock::MapRecordsUnreadable.report(
                    &node.id,
                    &format!("manifests/{}", level_sets::LEVEL_SET_PLUGIN_REGISTRY),
                )
            })?
            .dll_file
            .clone();
        let canonical = crate::mods::canonical_dll_name(&source);
        if !node.mutable {
            return Err(InstallBlock::Unrecognized.report(&node.id, &canonical));
        }
        let entry = registry
            .iter()
            .find(|entry| key(&entry.dll) == key(&canonical))
            .ok_or_else(|| {
                InstallBlock::MapRecordsUnreadable.report(
                    &node.id,
                    &format!("manifests/{}", level_sets::LEVEL_SET_PLUGIN_REGISTRY),
                )
            })?;
        let mut matching_maps = batch
            .maps
            .iter()
            .zip(&imported)
            .filter(|(_, metadata)| entry.owner.matches_install(metadata));
        let Some((map, metadata)) = matching_maps.next() else {
            return Err(InstallBlock::Unrecognized.report(&node.id, &canonical));
        };
        if matching_maps.next().is_some() {
            return Err(InstallBlock::Unrecognized.report(&node.id, &canonical));
        }
        // Only the owning primary map's unique installed match can authorize a
        // claim without a publisher digest, not another map in the same ZIP.
        let same_map_replacement = map.old_path.is_some()
            && primary.is_some_and(|(main, _)| level_sets::same_level_set(main, metadata));
        let map_enabled = map.enabled;
        files.summary.bundle_parent_node_id = Some(map.node_id.clone());
        if previous_registry.iter().any(|old| {
            key(&old.dll) == key(&canonical)
                && !imported.iter().any(|metadata| {
                    old.owner.matches_install(metadata) && entry.owner.matches_install(metadata)
                })
        }) {
            return Err(InstallBlock::MapProtected.report(&node.id, &canonical));
        }
        let owners = session
            .trusted
            .files
            .iter()
            .filter(|(_, files)| {
                files.summary.members.iter().any(|member| {
                    key(&crate::mods::canonical_dll_name(&member.dll_file)) == key(&canonical)
                })
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        if owners.len() > 1 {
            return Err(InstallBlock::PathOwned.report(&node.id, &canonical));
        }
        let mut candidate = node.current.take().ok_or("modChanges.targetChanged")?;
        let member_files = files
            .summary
            .members
            .iter()
            .map(|member| (member.key.clone(), member.dll_file.clone()))
            .collect();
        let physical = if batch.stage_root.join(&canonical).is_file() {
            canonical.clone()
        } else {
            crate::mods::disabled_dll_file(&canonical)
        };
        let mut claimed = None;
        let id = node.id.clone();
        if session.trusted.files.get(&id).is_some_and(|old| {
            old.summary.bundle_parent_node_id.as_deref() != Some(map.node_id.as_str())
        }) {
            return Err(InstallBlock::MapProtected.report(&id, &canonical));
        }
        if let Some(owner) = owners
            .first()
            .filter(|owner| !owner.starts_with("map-dll:"))
        {
            if dependency.is_some()
                || !batch.downloaded
                || session
                    .request
                    .roots
                    .iter()
                    .any(|root| &root.node_id == owner)
                || session.request.repair_dependencies_of.as_ref() == Some(owner)
            {
                return Err(InstallBlock::PathOwned.report(&id, &canonical));
            }
            let [plugin] = candidate.provides.as_slice() else {
                return Err(InstallBlock::Unrecognized.report(&id, &canonical));
            };
            let library = batch
                .library_source(&physical, same_map_replacement)
                .filter(|_| {
                    session.trusted.toggle_unbound_nodes.contains(owner)
                        && files.summary.members.first().and_then(|member| member.role)
                            == Some(DllRole::Dependency)
                });
            claimed = Some(crate::mod_changes::mutations::prove_loose_dll(
                session,
                roots.clone(),
                owner,
                &canonical,
                plugin,
                library.as_deref(),
            )?);
            let old = session
                .trusted
                .inventory
                .nodes
                .iter_mut()
                .find(|old| &old.id == owner)
                .filter(|old| old.mutable)
                .ok_or_else(|| InstallBlock::PathOwned.report(&id, &canonical))?;
            old.id.clone_from(&id);
            old.candidates.clear();
            old.candidates_complete = true;
            let mut prior = session
                .trusted
                .files
                .remove(owner)
                .ok_or("modChanges.targetChanged")?;
            prior.summary.node_id.clone_from(&id);
            prior.summary.map_id.clone_from(&files.summary.map_id);
            prior
                .summary
                .bundle_parent_node_id
                .clone_from(&files.summary.bundle_parent_node_id);
            prior.summary.repository_id = None;
            prior.summary.candidates.clear();
            session.trusted.files.insert(id.clone(), prior);
            session.trusted.toggle_unbound_nodes.remove(owner);
        }
        candidate.id = dependency.map_or_else(
            || format!("map-import:{}:{id}", session.plan.plan_id),
            |(_, advertised)| format!("{}:{id}", advertised.id),
        );
        batch.member_roles.insert(
            candidate.id.clone(),
            files
                .summary
                .members
                .iter()
                .filter_map(|member| Some((member.key.clone(), member.role?)))
                .collect(),
        );
        batch
            .member_files
            .insert(candidate.id.clone(), member_files);
        // A claimed loose DLL inherits its installed switch, not the ZIP's switch.
        let mut enabled = map_enabled;
        if let Some(old) = session
            .trusted
            .inventory
            .nodes
            .iter()
            .find(|node| node.id == id)
        {
            if let Some(current) = old.current.as_ref() {
                enabled = old.enabled;
                inherit_switches(current, &mut candidate, None)?;
            }
        } else {
            for member in &mut candidate.provides {
                member.enabled = enabled;
            }
        }
        files.summary.node_id = id.clone();
        let external = StagedExternal {
            node_id: id.clone(),
            candidate_id: candidate.id.clone(),
            stage_path: physical,
            target: canonical,
            claimed,
            same_map_replacement,
            detached_active: !map_enabled
                && enabled
                && candidate.provides.iter().any(|member| member.enabled),
        };
        insert_candidate(
            session,
            &id,
            candidate,
            files,
            NodeKind::Mod,
            enabled,
            dependency.is_none(),
        )?;
        batch.node_ids.insert(id);
        batch.external.push(external);
    }
    Ok(())
}

fn insert_candidate(
    session: &mut PlanSession,
    id: &str,
    candidate: Candidate,
    mut files: NodeFiles,
    kind: NodeKind,
    enabled: bool,
    pinned: bool,
) -> Result<(), String> {
    if session.request.roots.iter().any(|root| root.node_id == id) {
        return Err("modChanges.targetChanged".into());
    }
    let candidate_id = candidate.id.clone();
    if let Some(existing) = session
        .trusted
        .inventory
        .nodes
        .iter_mut()
        .find(|node| node.id == id)
    {
        if !existing.mutable {
            let path = session
                .trusted
                .files
                .get(id)
                .and_then(|old| old.map_path.as_deref())
                .or_else(|| files.summary.dll_files.first().map(String::as_str))
                .or(files.map_path.as_deref())
                .unwrap_or(id);
            return Err(InstallBlock::Unrecognized.report(id, path));
        }
        if pinned && kind == NodeKind::Map {
            let summary = &mut session
                .trusted
                .files
                .get_mut(id)
                .ok_or("modChanges.targetChanged")?
                .summary;
            summary.label = files.summary.label;
            summary.name_i18n = files.summary.name_i18n;
            summary.map_name_zh = files.summary.map_name_zh;
        }
        existing.candidates.retain(|old| old.id != candidate_id);
        existing.candidates.push(candidate);
    } else {
        files.map_path = None;
        files.summary.enabled = false;
        files.summary.members.clear();
        files.summary.dll_files.clear();
        session.trusted.files.insert(id.into(), files);
        session.trusted.inventory.nodes.push(ChangeNode {
            id: id.into(),
            kind,
            current: None,
            enabled: false,
            mutable: true,
            candidates: vec![candidate],
            candidates_complete: true,
        });
    }
    if pinned {
        session.request.roots.push(RootIntent {
            node_id: id.into(),
            candidate_id: Some(candidate_id),
            enabled,
            member_key: None,
        });
    }
    Ok(())
}

fn remap_key(member: &mut Option<String>, from: &str, to: &str) -> Result<(), String> {
    if let Some(path) = member {
        *path = key(&remap_display_path(path, from, to)?);
    }
    Ok(())
}

fn remap_display_path(path: &str, from: &str, to: &str) -> Result<String, String> {
    if !within(path, from) {
        return Err(InstallBlock::OutsidePackage.report("map-import", path));
    }
    let tail = path
        .split('/')
        .skip(from.split('/').count())
        .collect::<Vec<_>>()
        .join("/");
    Ok(format!("{to}/{tail}"))
}

fn inherit_switches(
    previous: &Candidate,
    current: &mut Candidate,
    roots: Option<(&str, &str)>,
) -> Result<(), String> {
    for member in &mut current.provides {
        let exact = previous.provides.iter().find(|old| {
            if old.member_key == member.member_key {
                return true;
            }
            let (Some((from, to)), Some(old_path), Some(new_path)) = (
                roots,
                old.member_key.as_deref(),
                member.member_key.as_deref(),
            ) else {
                return false;
            };
            let same_guid = old.guid.eq_ignore_ascii_case(&member.guid);
            same_guid
                && remap_display_path(old_path, from, to).is_ok_and(|mapped| {
                    key(&crate::mods::canonical_dll_name(&mapped))
                        == key(&crate::mods::canonical_dll_name(new_path))
                })
        });
        let by_guid = previous
            .provides
            .iter()
            .filter(|old| !member.guid.is_empty() && old.guid.eq_ignore_ascii_case(&member.guid))
            .collect::<Vec<_>>();
        if exact.is_none() && by_guid.len() > 1 {
            return Err(super::super::mutations::package_identity_conflict(
                "map-import",
                &member.guid,
                by_guid,
            ));
        }
        if let Some(old) = exact.or_else(|| by_guid.first().copied()) {
            member.enabled = old.enabled;
        }
    }
    Ok(())
}
