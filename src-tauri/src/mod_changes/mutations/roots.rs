//! Whole map-tree movement when the selected DIYLevel package changes directory.
use super::*;

pub(super) struct RootMigration {
    pub from: String,
    pub to: String,
    pub handled_maps: BTreeSet<String>,
    pub map_paths: Vec<(String, String)>,
}

pub(in crate::mod_changes) fn final_framework_package(
    inventory: &Inventory,
) -> Result<Option<(&str, String)>, String> {
    let members = inventory
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Mod && !node.is_registered_map_plugin())
        .filter_map(|node| node.current.as_ref().map(|candidate| (node, candidate)))
        .flat_map(|(node, candidate)| candidate.provides.iter().map(move |member| (node, member)))
        .filter(|(_, member)| {
            member
                .guid
                .eq_ignore_ascii_case(mods::plugin_target::DIYLEVEL_GUID)
        })
        .collect::<Vec<_>>();
    let indices = mods::plugin_target::highest_indices(
        &members
            .iter()
            .map(|(_, member)| member.version.as_deref())
            .collect::<Vec<_>>(),
    );
    if indices.len() > 1 {
        return Err(crate::mod_changes::evidence::planned_framework_ambiguity(
            indices.iter().map(|&index| members[index]),
        ));
    }
    indices
        .first()
        .map(|&index| {
            let (node, member) = members[index];
            let path = member.member_key.as_deref().ok_or_else(|| {
                report_install_block(
                    "modChanges.installTargetOwnershipUnverified",
                    &node.id,
                    &[("name", "DIYLevel")],
                )
            })?;
            let canonical = mods::canonical_dll_name(path);
            Path::new(&canonical)
                .parent()
                .map(|path| (node.id.as_str(), path.to_string_lossy().replace('\\', "/")))
                .ok_or_else(|| "archive.pathEscape".into())
        })
        .transpose()
}

pub(in crate::mod_changes) fn final_package(
    inventory: &Inventory,
) -> Result<Option<String>, String> {
    Ok(final_framework_package(inventory)?.map(|(_, package)| package))
}

/// Comparison keys never determine the spelling of a directory created on disk.
pub(in crate::mod_changes) fn physical_package(
    session: &PlanSession,
    inventory: &Inventory,
) -> Result<Option<String>, String> {
    let Some((owner, package)) = final_framework_package(inventory)? else {
        return Ok(None);
    };
    let source = session.payloads.get(owner);
    let paths = source
        .into_iter()
        .flat_map(|payload| payload.files.iter().map(String::as_str))
        .chain(
            session
                .trusted
                .files
                .get(owner)
                .into_iter()
                .filter(|_| source.is_none())
                .flat_map(|files| files.summary.dll_files.iter().map(String::as_str)),
        );
    for path in paths {
        let path = Path::new(path);
        for parent in path.ancestors().skip(1) {
            let spelling = parent.to_string_lossy().replace('\\', "/");
            if inventory::key(&spelling) == inventory::key(&package) {
                return Ok(Some(spelling));
            }
        }
    }
    // Remote candidates can still be metadata-only during dependency planning.
    // Their verified payload supplies the physical spelling before mutation assembly.
    Ok(Some(package))
}

pub(super) fn prepare(
    builder: &mut Builder<'_>,
    solved: &Inventory,
) -> Result<Option<RootMigration>, String> {
    let Some(new) = physical_package(builder.session, solved)? else {
        return Ok(None);
    };
    let to = format!("{new}/levels");
    let from = builder
        .session
        .trusted
        .level_roots
        .package_root()
        .map(|old| {
            inventory::relative(&builder.roots.game_root, old).map(|old| format!("{old}/levels"))
        })
        .transpose()?
        .unwrap_or_else(|| to.clone());
    let bundled = builder
        .session
        .payloads
        .keys()
        .try_fold(false, |found, node| {
            super::super::level_trees::bundled_level_root(builder.session, node)
                .map(|root| found || root.is_some())
        })?;
    if inventory::key(&from) == inventory::key(&to) && !bundled {
        return Ok(None);
    }
    if builder
        .session
        .selected_map_batches(solved)
        .next()
        .is_some()
    {
        if inventory::key(&from) == inventory::key(&to) {
            // Same-root map imports keep their independent tree edits; their
            // composer adds only absent bundled directories without overlaps.
            return Ok(None);
        }
        // The import composer also applies every installed map's final switches.
        return Ok(Some(RootMigration {
            from,
            to,
            handled_maps: solved
                .nodes
                .iter()
                .filter(|node| node.kind == NodeKind::Map)
                .map(|node| node.id.clone())
                .collect(),
            map_paths: vec![],
        }));
    }
    let Some(composed) = super::super::level_trees::compose(builder.session, &builder.roots, &[])?
    else {
        return Ok(None);
    };
    builder.moves.extend(composed.mutations);
    Ok(Some(RootMigration {
        from: composed.from,
        to: composed.to,
        handled_maps: composed.handled_maps,
        map_paths: composed.map_paths,
    }))
}

pub(super) fn toggle_map(
    builder: &mut Builder<'_>,
    node: &ChangeNode,
    migration: Option<&RootMigration>,
) -> Result<(), String> {
    if migration.is_some_and(|migration| migration.handled_maps.contains(&node.id)) {
        return Ok(());
    }
    let Some(old) = builder
        .session
        .trusted
        .inventory
        .nodes
        .iter()
        .find(|old| old.id == node.id)
    else {
        return Ok(());
    };
    let files = builder
        .session
        .trusted
        .files
        .get(&node.id)
        .ok_or("modChanges.targetChanged")?;
    let missing_owner = || {
        report_install_block(
            "modChanges.installTargetOwnershipUnverified",
            &node.id,
            &[("name", &files.summary.label)],
        )
    };
    let directory = files.map_path.as_deref().ok_or_else(missing_owner)?;
    let mut internal = Vec::new();
    if let (Some(before), Some(after)) = (&old.current, &node.current) {
        for member in &after.provides {
            let key = member.member_key.as_deref().ok_or_else(missing_owner)?;
            let previous = before
                .provides
                .iter()
                .find(|member| member.member_key.as_deref() == Some(key))
                .ok_or("modChanges.targetChanged")?;
            if previous.enabled != member.enabled {
                internal.push((key.to_string(), member.enabled));
            }
        }
    }
    if old.enabled != node.enabled {
        let name = files
            .summary
            .map_dir_name
            .as_deref()
            .ok_or_else(missing_owner)?;
        let package = if node.enabled {
            physical_package(
                builder.session,
                builder
                    .session
                    .solved
                    .as_ref()
                    .ok_or("modChanges.notPrepared")?,
            )?
        } else {
            None
        };
        let target = super::super::level_trees::map_destination(
            &builder.roots.game_root,
            name,
            node.enabled,
            package.as_deref(),
        )?;
        if !internal.is_empty() {
            let source = game(directory).resolve(&builder.roots)?;
            let staged = builder
                .session
                .staging
                .join(format!("map-switch-{}", uuid::Uuid::new_v4()));
            stage_tree(&source, &staged, &Fingerprint::capture(&source)?)?;
            super::super::level_trees::set_members(
                &staged,
                directory,
                node.current.as_ref().ok_or("modChanges.targetChanged")?,
            )?;
            let mut targets = BTreeSet::new();
            if super::super::level_trees::map_tree_fingerprint(&builder.roots, &target, &node.id)?
                != Fingerprint::Missing
            {
                return Err(report_install_block(
                    "archive.targetExists",
                    &node.id,
                    &[("path", &target)],
                ));
            }
            super::super::level_trees::push_tree(
                &mut builder.moves,
                &mut targets,
                &builder.roots,
                directory,
                None,
                [ItemKey::new(&node.id, None)],
            )?;
            super::super::level_trees::push_tree(
                &mut builder.moves,
                &mut targets,
                &builder.roots,
                &target,
                Some(StagedTree::capture(staged)?),
                std::iter::once(ItemKey::new(&node.id, None)).chain(
                    internal
                        .iter()
                        .map(|(key, _)| ItemKey::new(&node.id, Some(key))),
                ),
            )?;
        } else {
            builder.add_move(&node.id, None, directory, &target)?;
        }
        builder.map_paths.push((directory.into(), target));
    } else {
        for (key, enabled) in internal {
            let from = builder.physical(&node.id, &key)?;
            builder.ensure_owner(&from, &node.id)?;
            let canonical = mods::canonical_dll_name(&from);
            let to = if enabled {
                canonical
            } else {
                mods::disabled_dll_file(&canonical)
            };
            builder.add_move(&node.id, Some(&key), &from, &to)?;
        }
    }
    Ok(())
}

pub(super) fn update_registry(
    builder: &mut Builder<'_>,
    migration: Option<&RootMigration>,
) -> Result<(), String> {
    let solved = builder
        .session
        .solved
        .as_ref()
        .ok_or("modChanges.notPrepared")?;
    if builder
        .session
        .selected_map_batches(solved)
        .next()
        .is_some()
    {
        return Ok(());
    }
    if migration.is_none() && builder.map_paths.is_empty() {
        return Ok(());
    }
    let relative = format!("manifests/{}", crate::level_sets::LEVEL_SET_PLUGIN_REGISTRY);
    let target = data(&relative);
    let path = target.resolve(&builder.roots)?;
    let expected = Fingerprint::capture(&path)?;
    if expected == Fingerprint::Missing {
        return Ok(());
    }
    let mut map_paths = builder.map_paths.clone();
    if let Some(migration) = migration {
        map_paths.extend(migration.map_paths.iter().cloned());
    }
    if let Some(bytes) = super::super::level_trees::remapped_registry(
        &path,
        migration
            .map(|migration| migration.from.as_str())
            .unwrap_or(""),
        migration
            .map(|migration| migration.to.as_str())
            .unwrap_or(""),
        &map_paths,
        &BTreeSet::new(),
    )? {
        let staged = generated(builder.session, "map-plugin-registry", &bytes)?;
        builder.write(
            "map-plugin-registry",
            None,
            FileChange {
                target,
                source: Some(StagedFile::capture(staged)?),
                expected,
                require_single_link: false,
            },
        )?;
    }
    Ok(())
}
