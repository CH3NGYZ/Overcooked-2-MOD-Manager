//! Resolve map endpoints only after every dependency asset has actual member paths.
//! Preparation verifies the source ZIP fingerprint around assembly. Assembly uses
//! the staged files and live targets to build the endpoints.
use super::*;
use crate::mod_changes::application_progress::{ItemKey, OwnedMutation};
use crate::mod_changes::mutations::InstallRecords;

pub(in crate::mod_changes) fn mutations(
    roots: &TransactionRoots,
    session: &PlanSession,
    records: &InstallRecords,
    mod_writes: &mut [OwnedMutation],
) -> Result<Vec<OwnedMutation>, String> {
    let solved = session.solved.as_ref().ok_or("modChanges.notPrepared")?;
    let batches = session.selected_map_batches(solved).collect::<Vec<_>>();
    let Some(first) = batches.first() else {
        return Ok(Vec::new());
    };
    let package = super::super::mutations::physical_package(session, solved)?;
    if let Some(expected) = session.wire_request.map_replacement_path.as_deref() {
        let expected = key(expected);
        let (map, old) = session
            .map_payload
            .as_ref()
            .and_then(|payload| payload.explicit.as_ref())
            .and_then(|batch| {
                batch.maps.iter().find_map(|map| {
                    let old = map.old_path.as_deref()?;
                    let directory = crate::display_path::display_path(roots.game_root.join(old));
                    (key(&directory) == expected).then_some((map, old))
                })
            })
            .ok_or("modChanges.targetChanged")?;
        let node = selected(solved, &map.node_id, &map.candidate_id)?;
        let target = super::super::level_trees::map_destination(
            &roots.game_root,
            &map.target_dir,
            node.enabled,
            package.as_deref(),
        )?;
        if node.enabled != map.enabled || key(old) != key(&target) {
            return Err("modChanges.targetChanged".into());
        }
    }
    let mut result = Vec::new();
    let mut targets = BTreeSet::new();
    let maps = batches
        .iter()
        .flat_map(|&batch| batch.maps.iter().map(move |map| (batch, map)))
        .collect::<Vec<_>>();
    let replacements = maps
        .iter()
        .map(|(batch, map)| {
            let stage_roots = TransactionRoots {
                game_root: batch.stage_root.clone(),
                data_root: roots.data_root.clone(),
            };
            Ok(crate::mod_changes::level_trees::Replacement {
                node_id: map.node_id.clone(),
                source: StagedTree {
                    path: game(&map.stage_path).resolve(&stage_roots)?,
                    fingerprint: map.stage_fingerprint.clone(),
                },
                target_dir: map.target_dir.clone(),
                previous: map
                    .old_path
                    .as_ref()
                    .map(|old| {
                        let expected = super::super::level_trees::map_tree_fingerprint(
                            roots,
                            old,
                            &map.node_id,
                        )?;
                        if expected == Fingerprint::Missing {
                            return Err(InstallBlock::Missing.report(&map.node_id, old));
                        }
                        Ok((old.clone(), expected))
                    })
                    .transpose()?,
                member_prefix: map.member_prefix.clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let migration = crate::mod_changes::level_trees::compose(session, roots, &replacements)?;
    if let Some(migration) = &migration {
        for owned in &migration.mutations {
            if let Mutation::Tree(change) = &owned.mutation {
                reserve(&mut targets, &change.target, "map-migration")?;
            }
        }
    }
    let resources =
        resources::prepare(&batches, roots, session, records, mod_writes, &mut targets)?;
    for replacement in &replacements {
        let Some((old, expected)) = &replacement.previous else {
            continue;
        };
        let label = super::super::mutations::node_label(&session.trusted, &replacement.node_id);
        let previous = resources.previous.get(&replacement.node_id);
        let (id, snapshot) = crate::recycle_bin::stage_directory_snapshot(
            &session.staging,
            &roots.game_root,
            old,
            label.to_owned(),
            expected,
            previous.map_or(&[], |snapshot| snapshot.files.as_slice()),
            previous.map_or(&[], |snapshot| snapshot.entries.as_slice()),
            previous.map_or(&[], |snapshot| snapshot.plugins.as_slice()),
        )?;
        let target = TransactionPath {
            root: RootKind::Data,
            relative: format!("{}/{id}", first.recycle_relative),
        };
        reserve(&mut targets, &target, &replacement.node_id)?;
        result.push(OwnedMutation::new(
            Mutation::Tree(TreeChange {
                target,
                source: Some(StagedTree::capture(snapshot)?),
                expected: Fingerprint::Missing,
            }),
            None,
        ));
    }
    result.extend(resources.writes);
    let map_paths = crate::mod_changes::level_trees::final_map_paths(session, roots)?;
    let manifests = if batches.len() == 1 {
        first.manifests_root.clone()
    } else {
        combine_metadata(roots, session, &batches)?
    };
    let registry = manifests.join(level_sets::LEVEL_SET_PLUGIN_REGISTRY);
    let registry_update = crate::mod_changes::level_trees::remapped_registry(
        &registry,
        migration.as_ref().map(|m| m.from.as_str()).unwrap_or(""),
        migration.as_ref().map(|m| m.to.as_str()).unwrap_or(""),
        &map_paths,
        &resources.retired_plugins,
    )?;
    for ((_, map), replacement) in maps.into_iter().zip(replacements) {
        let node = selected(solved, &map.node_id, &map.candidate_id)?;
        if migration
            .as_ref()
            .is_some_and(|composition| composition.handled_maps.contains(&map.node_id))
        {
            continue;
        }
        let target = crate::mod_changes::level_trees::map_destination(
            &roots.game_root,
            &map.target_dir,
            node.enabled,
            package.as_deref(),
        )?;
        let mut expected = Fingerprint::Missing;
        if let Some((old, before)) = replacement.previous {
            if key(&old) != key(&target) {
                push_tree(&mut result, &mut targets, &old, None, before, &map.node_id)?;
            } else {
                expected = before;
            }
        }
        if expected == Fingerprint::Missing
            && super::super::level_trees::map_tree_fingerprint(roots, &target, &map.node_id)?
                != Fingerprint::Missing
        {
            return Err(crate::mod_changes::mutations::report_install_block(
                "archive.targetExists",
                &map.node_id,
                &[("path", &target)],
            ));
        }
        let source = crate::mod_changes::level_trees::stage_with_member_states(
            replacement.source,
            session
                .staging
                .join(format!("map-{}", uuid::Uuid::new_v4())),
            &map.member_prefix,
            node.current.as_ref().ok_or("modChanges.targetChanged")?,
        )?;
        push_tree(
            &mut result,
            &mut targets,
            &target,
            Some(source),
            expected,
            &map.node_id,
        )?;
    }
    if let Some(migration) = migration {
        result.extend(migration.mutations);
    }
    for (batch, external) in batches
        .iter()
        .flat_map(|&batch| batch.external.iter().map(move |external| (batch, external)))
    {
        let enabled = external_enabled(solved, external)?;
        let canonical = crate::mods::canonical_dll_name(&external.target);
        let disabled = crate::mods::disabled_dll_file(&canonical);
        let active = game(&canonical).resolve(roots)?;
        let inactive = game(&disabled).resolve(roots)?;
        let active_before = Fingerprint::capture(&active)?;
        let inactive_before = Fingerprint::capture(&inactive)?;
        let has_active = active_before != Fingerprint::Missing;
        let has_inactive = inactive_before != Fingerprint::Missing;
        if has_active && has_inactive {
            for (path, before) in [(&canonical, &active_before), (&disabled, &inactive_before)] {
                if matches!(before, Fingerprint::Directory { .. }) {
                    return Err(InstallBlock::Directory.report(&external.node_id, path));
                }
            }
            return Err(InstallBlock::report_both_states(
                &external.node_id,
                &canonical,
                &disabled,
            ));
        }
        let owns_existing = session
            .trusted
            .files
            .get(&external.node_id)
            .is_some_and(|files| {
                files.summary.members.iter().any(|member| {
                    key(&crate::mods::canonical_dll_name(&member.dll_file)) == key(&canonical)
                })
            });
        if (has_active || has_inactive) && !owns_existing {
            let (path, before) = if has_active {
                (&canonical, &active_before)
            } else {
                (&disabled, &inactive_before)
            };
            return Err(occupied_target(before).report(&external.node_id, path));
        }
        let target = if enabled {
            canonical.clone()
        } else {
            disabled.clone()
        };
        let scanned_old = if has_active {
            Some(&canonical)
        } else if has_inactive {
            Some(&disabled)
        } else {
            None
        };
        let old = external
            .claimed
            .as_ref()
            .map(|claim| &claim.path)
            .or(scanned_old);
        let target = old
            .filter(|old| key(old) == key(&target))
            .cloned()
            .unwrap_or(target);
        let source = batch.stage_root.join(&external.stage_path);
        if let Some(claim) = &external.claimed {
            if claim.path != target {
                return Err(
                    InstallBlock::VerificationChanged.report(&external.node_id, &claim.path)
                );
            }
            let target = game(&claim.path);
            reserve(&mut targets, &target, &external.node_id)?;
            if claim.is_registration_only() {
                let counterpart = if enabled { &disabled } else { &canonical };
                reserve(&mut targets, &game(counterpart), &external.node_id)?;
                continue;
            }
            if let Some(backup) = external.backup_target(session.operation_id()) {
                reserve(&mut targets, &backup, &external.node_id)?;
                result.push(OwnedMutation::for_node(
                    Mutation::File(FileChange {
                        target: backup,
                        source: Some(StagedFile {
                            path: target.resolve(roots)?,
                            fingerprint: claim.fingerprint.clone(),
                        }),
                        expected: Fingerprint::Missing,
                        require_single_link: false,
                    }),
                    &external.node_id,
                ));
            }
            result.push(OwnedMutation::for_node(
                Mutation::File(FileChange {
                    target,
                    source: Some(StagedFile::capture(source)?),
                    expected: claim.fingerprint.clone(),
                    require_single_link: true,
                }),
                &external.node_id,
            ));
            continue;
        }
        if let Some(old) = old {
            if key(old) != key(&target) {
                push_file(
                    &mut result,
                    &mut targets,
                    roots,
                    game(old),
                    None,
                    Some(&external.node_id),
                    true,
                )?;
            }
        }
        push_file(
            &mut result,
            &mut targets,
            roots,
            game(&target),
            Some(source),
            Some(&external.node_id),
            true,
        )?;
    }
    for name in [level_sets::LEVEL_SET_PLUGIN_REGISTRY, "map-relations.json"] {
        let source = match (name, &registry_update) {
            (level_sets::LEVEL_SET_PLUGIN_REGISTRY, Some(bytes)) => Some(
                crate::mod_changes::mutations::generated(session, "map-plugin-registry", bytes)?,
            ),
            _ => {
                let path = manifests.join(name);
                path.is_file().then_some(path)
            }
        };
        if let Some(source) = source {
            push_file(
                &mut result,
                &mut targets,
                roots,
                TransactionPath {
                    root: RootKind::Data,
                    relative: format!("manifests/{name}"),
                },
                Some(source),
                None,
                false,
            )?;
        }
    }
    Ok(result)
}

fn combine_metadata(
    roots: &TransactionRoots,
    session: &PlanSession,
    batches: &[&MapBatch],
) -> Result<PathBuf, String> {
    let target = session
        .staging
        .join(format!("map-metadata-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&target).map_err(|error| error.to_string())?;
    // Each sandbox starts from the same live manifest revision. Apply its delta,
    // otherwise a later dependency's copy would restore the previous source binding.
    let manifests = crate::mod_changes::mutations::data("manifests").resolve(roots)?;
    copy_metadata(&manifests, &target)?;
    let original = archive::read_map_relation_snapshots(&target);
    let mut snapshots = original.clone();
    let by_path = |plugins: Vec<level_sets::RegisteredLevelSetPlugin>| {
        plugins
            .into_iter()
            .map(|plugin| (key(&plugin.dll), plugin))
            .collect::<BTreeMap<_, _>>()
    };
    let original_plugins = by_path(level_sets::checked_registered_plugins(&target, true)?);
    let mut plugins = original_plugins.clone();
    for batch in batches {
        let stage = &batch.manifests_root;
        overlay(
            &mut snapshots.entries,
            &original.entries,
            &archive::read_map_relation_snapshots(stage).entries,
        )?;
        overlay(
            &mut plugins,
            &original_plugins,
            &by_path(level_sets::checked_registered_plugins(stage, true)?),
        )?;
    }
    archive::write_map_relation_snapshots(&target, &snapshots)?;
    if plugins != original_plugins {
        level_sets::write_registered_plugins(&target, &plugins.into_values().collect::<Vec<_>>())?;
    }
    Ok(target)
}

fn overlay<T: Clone + PartialEq>(
    combined: &mut BTreeMap<String, T>,
    before: &BTreeMap<String, T>,
    after: &BTreeMap<String, T>,
) -> Result<(), String> {
    for name in before
        .keys()
        .chain(after.keys().filter(|key| !before.contains_key(*key)))
    {
        let (old, new) = (before.get(name), after.get(name));
        if old == new || combined.get(name) == new {
            continue;
        }
        if combined.get(name) != old {
            return Err("modChanges.targetChanged".into());
        }
        if let Some(new) = new {
            combined.insert(name.clone(), new.clone());
        } else {
            combined.remove(name);
        }
    }
    Ok(())
}

pub(in crate::mod_changes) fn verify_external_commit(
    batch: &MapBatch,
    roots: &TransactionRoots,
    solved: &Inventory,
) -> Result<(), String> {
    for external in &batch.external {
        // Registration-only paths are absent from the file mutation journal.
        if let Some(claim) = &external.claimed {
            claim.verify_registration(roots, &external.node_id)?;
        }
        let canonical = crate::mods::canonical_dll_name(&external.target);
        let counterpart = if external_enabled(solved, external)? {
            crate::mods::disabled_dll_file(&canonical)
        } else {
            canonical.clone()
        };
        crate::mod_changes::mutations::verify_missing_dll_variant(
            roots,
            &external.node_id,
            &canonical,
            &counterpart,
        )?;
    }
    Ok(())
}

pub(super) fn external_enabled(
    solved: &Inventory,
    external: &StagedExternal,
) -> Result<bool, String> {
    let node = selected(solved, &external.node_id, &external.candidate_id)?;
    let current = node.current.as_ref().ok_or("modChanges.targetChanged")?;
    let [member] = current.provides.as_slice() else {
        return Err(InstallBlock::Unrecognized.report(&external.node_id, &external.target));
    };
    Ok(node.enabled && member.enabled)
}

fn selected<'a>(
    inventory: &'a Inventory,
    id: &str,
    candidate: &str,
) -> Result<&'a ChangeNode, String> {
    let node = inventory
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or("modChanges.targetChanged")?;
    if node
        .current
        .as_ref()
        .is_none_or(|current| current.id != candidate || current.verification_pending)
    {
        return Err("modChanges.targetChanged".into());
    }
    Ok(node)
}

pub(super) fn reserve(
    targets: &mut BTreeSet<String>,
    path: &TransactionPath,
    owner: &str,
) -> Result<(), String> {
    let prefix = format!("{:?}:", path.root);
    let target = format!("{prefix}{}", key(&path.relative));
    if targets
        .iter()
        .any(|old| within(&target, old) || within(old, &target))
    {
        return Err(InstallBlock::PathCollision.report(owner, &path.relative));
    }
    targets.insert(target);
    Ok(())
}

pub(super) fn push_tree(
    result: &mut Vec<OwnedMutation>,
    targets: &mut BTreeSet<String>,
    path: &str,
    source: Option<StagedTree>,
    expected: Fingerprint,
    owner: &str,
) -> Result<(), String> {
    let target = game(path);
    reserve(targets, &target, owner)?;
    if matches!(expected, Fingerprint::File { .. }) {
        return Err(super::super::mutations::report_install_block(
            "levelSet.mapDirectoryRequired",
            owner,
            &[("path", path)],
        ));
    }
    if expected == Fingerprint::Missing && source.is_none() {
        return Err(InstallBlock::Missing.report(owner, path));
    }
    result.push(OwnedMutation::for_node(
        Mutation::Tree(TreeChange {
            target,
            source,
            expected,
        }),
        owner,
    ));
    Ok(())
}

fn push_file(
    result: &mut Vec<OwnedMutation>,
    targets: &mut BTreeSet<String>,
    roots: &TransactionRoots,
    target: TransactionPath,
    source: Option<PathBuf>,
    owner: Option<&str>,
    require_single_link: bool,
) -> Result<(), String> {
    reserve(targets, &target, owner.unwrap_or("map-import"))?;
    let expected = Fingerprint::capture(&target.resolve(roots)?)?;
    if matches!(expected, Fingerprint::Directory { .. }) {
        return Err(InstallBlock::Directory.report(owner.unwrap_or("map-import"), &target.relative));
    }
    result.push(OwnedMutation::new(
        Mutation::File(FileChange {
            target,
            source: source.map(StagedFile::capture).transpose()?,
            expected,
            require_single_link,
        }),
        owner.map(|node| ItemKey::new(node, None)),
    ));
    Ok(())
}

pub(super) fn game(path: &str) -> TransactionPath {
    TransactionPath {
        root: RootKind::Game,
        relative: path.into(),
    }
}
