use super::super::inventory::RetiredModCopy;
use super::super::session::PlanSession;
use super::{
    Builder, FileChange, Fingerprint, InstallBlock, ItemKey, Mutation, OwnedMutation, RootKind,
    StagedFile, StagedTree, TransactionPath, TransactionRoots, TreeChange, data, game, generated,
    inventory, path_key, within,
};
use crate::{app_state::AppState, archive::InstallManifest, mods};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

pub(super) fn ordered_writes(
    writes: impl IntoIterator<Item = (String, OwnedMutation)>,
    copies: &BTreeMap<String, Vec<RetiredModCopy>>,
) -> impl Iterator<Item = OwnedMutation> {
    let retired_paths = copies
        .values()
        .flatten()
        .map(|copy| inventory::key(&copy.dll_file))
        .collect::<BTreeSet<_>>();
    let mut removals = Vec::new();
    let mut replacements = Vec::new();
    let mut remaining = Vec::new();
    for (owner, owned) in writes {
        // All obsolete files of the consolidated upgrade leave first,
        // regardless of path order. A still-used destination is a single
        // atomic replacement and goes before unrelated dependent writes.
        let queue = match &owned.mutation {
            Mutation::File(change) if copies.contains_key(&owner) && change.source.is_none() => {
                &mut removals
            }
            Mutation::File(change)
                if change.target.root == RootKind::Game
                    && retired_paths.contains(&inventory::key(&change.target.relative)) =>
            {
                &mut replacements
            }
            _ => &mut remaining,
        };
        queue.push(owned);
    }
    removals.into_iter().chain(replacements).chain(remaining)
}

struct RecycleGroup<'a> {
    label: &'a str,
    files: Vec<StagedFile>,
    items: BTreeSet<ItemKey>,
}

pub(in crate::mod_changes) fn stage_recycle(
    state: &AppState,
    session: &PlanSession,
    roots: &TransactionRoots,
    changes: Vec<OwnedMutation>,
) -> Result<Vec<OwnedMutation>, String> {
    let copies = session
        .plan
        .retired_mod_copies
        .iter()
        .flat_map(|(owner, copies)| copies.iter().map(move |copy| (owner, copy)))
        .filter(|(_, copy)| copy.recycle);
    let mut copies = copies.peekable();
    if copies.peek().is_none() {
        return Ok(changes);
    }
    let recycle = state.config.mod_recycle_bin_dir();
    let recycle_root = inventory::relative(&roots.data_root, &recycle)?;
    let recycle = crate::game::resolve_existing_ancestor(&data(&recycle_root).resolve(roots)?)?;
    let plugins = crate::game::resolve_existing_ancestor(
        &game(mods::file_state::PLUGINS_DIR).resolve(roots)?,
    )?;
    if within(&path_key(&recycle), &path_key(&plugins)) {
        return Err("recycle.insideModsDirectory".into());
    }
    let mut game_changes = BTreeMap::new();
    let mut manifest_changes = BTreeMap::new();
    for owned in &changes {
        if let Mutation::File(change) = &owned.mutation {
            let target = match change.target.root {
                RootKind::Game => &mut game_changes,
                RootKind::Data => &mut manifest_changes,
            };
            target.insert(
                inventory::key(&change.target.relative),
                (change, &owned.items),
            );
        }
    }
    let mut manifests = BTreeMap::new();
    let mut groups = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (owner, copy) in copies {
        let item = ItemKey::new(owner, Some(&copy.member_key));
        let manifest = match (&copy.manifest_id, &copy.manifest_fingerprint) {
            (Some(id), Some(fingerprint)) => {
                let relative = format!("manifests/{id}.toml");
                let (change, items) = manifest_changes
                    .get(&inventory::key(&relative))
                    .ok_or_else(|| InstallBlock::VerificationChanged.report(owner, &relative))?;
                if &change.expected != fingerprint || !items.contains(&item) {
                    return Err(InstallBlock::VerificationChanged.report(owner, &relative));
                }
                if !manifests.contains_key(id) {
                    let path = change.target.resolve(roots)?;
                    let changed = || InstallBlock::VerificationChanged.report(owner, &relative);
                    if Fingerprint::capture(&path)? != *fingerprint {
                        return Err(changed());
                    }
                    let bytes = fs::read_to_string(&path).map_err(|_| changed())?;
                    let manifest: InstallManifest =
                        toml::from_str(&bytes).map_err(|_| changed())?;
                    if &manifest.repository_id != id || Fingerprint::capture(&path)? != *fingerprint
                    {
                        return Err(changed());
                    }
                    let keys = manifest
                        .files
                        .iter()
                        .map(|path| mods::manifest_dll_key(path))
                        .collect::<BTreeSet<_>>();
                    manifests.insert(id.clone(), (manifest, keys));
                }
                Some(id)
            }
            (None, None) => None,
            _ => return Err(InstallBlock::VerificationChanged.report(owner, &copy.dll_file)),
        };
        for (relative, fingerprint) in
            std::iter::once((&copy.dll_file, &copy.fingerprint)).chain(&copy.resources)
        {
            let key = inventory::key(relative);
            let (change, items) = game_changes
                .get(&key)
                .ok_or_else(|| InstallBlock::VerificationChanged.report(owner, relative))?;
            if &change.expected != fingerprint
                || !change.require_single_link
                || !items.contains(&item)
            {
                return Err(InstallBlock::VerificationChanged.report(owner, relative));
            }
            if !seen.insert(key) {
                continue;
            }
            let manifest =
                manifest.filter(|id| manifests[*id].1.contains(&mods::manifest_dll_key(relative)));
            let group = groups
                .entry((owner, manifest))
                .or_insert_with(|| RecycleGroup {
                    label: copy.label.as_str(),
                    files: Vec::new(),
                    items: BTreeSet::new(),
                });
            group.files.push(StagedFile {
                path: game(relative).resolve(roots)?,
                fingerprint: fingerprint.clone(),
            });
            group.items.insert(item.clone());
        }
    }
    let mut snapshots = Vec::new();
    for ((_, manifest), group) in groups {
        let (id, folder) = crate::recycle_bin::stage_file_snapshot(
            &session.staging,
            &roots.game_root,
            group.label.to_owned(),
            &group.files,
            manifest.map(|id| &manifests[id].0),
        )?;
        snapshots.push(OwnedMutation::new(
            Mutation::Tree(TreeChange {
                target: data(&format!("{recycle_root}/{id}")),
                source: Some(StagedTree::capture(folder)?),
                expected: Fingerprint::Missing,
            }),
            group.items,
        ));
    }
    snapshots.extend(changes);
    Ok(snapshots)
}

impl Builder<'_> {
    pub(super) fn trim_retired_manifests(
        &mut self,
        owner: &str,
        copies: &[RetiredModCopy],
    ) -> Result<(), String> {
        let mut manifests = BTreeMap::new();
        for copy in copies.iter().filter(|copy| copy.trim_manifest) {
            let id = copy
                .manifest_id
                .as_deref()
                .ok_or("modChanges.targetChanged")?;
            manifests.entry(id).or_insert_with(Vec::new).push(copy);
        }
        for (id, copies) in manifests {
            let target = data(&format!("manifests/{id}.toml"));
            let changed = || InstallBlock::VerificationChanged.report(owner, &target.relative);
            let record = self.records.unique_record(id).ok_or_else(changed)?;
            let stamp = record.exact_stamp(&self.roots, owner)?;
            let mut removed = BTreeSet::new();
            for copy in &copies {
                if copy.manifest_fingerprint.as_ref() != Some(&stamp.fingerprint)
                    || copy.previous_owner.as_deref() != Some(record.owner.as_str())
                {
                    return Err(changed());
                }
                removed.insert(mods::manifest_dll_key(&copy.dll_file));
            }
            let mut manifest = record.manifest.clone();
            manifest
                .files
                .retain(|path| !removed.contains(&mods::manifest_dll_key(path)));
            manifest
                .installed_dll_versions
                .retain(|path, _| !removed.contains(&mods::manifest_dll_key(path)));
            let text = toml::to_string_pretty(&manifest).map_err(|error| error.to_string())?;
            let staged = generated(self.session, "manifest", text.as_bytes())?;
            self.write(
                owner,
                copies
                    .iter()
                    .map(|copy| ItemKey::new(owner, Some(&copy.member_key))),
                FileChange {
                    target,
                    source: Some(StagedFile::capture(staged)?),
                    expected: stamp.fingerprint,
                    require_single_link: true,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn retire_copy(
        &mut self,
        node_id: &str,
        previous_owner: &str,
        copy: &RetiredModCopy,
        migration: Option<&super::roots::RootMigration>,
    ) -> Result<(), String> {
        let relative = &copy.dll_file;
        for path in std::iter::once(relative).chain(copy.resources.keys()) {
            if migration.is_some_and(|migration| within(path, &migration.from))
                || self.protected_maps.iter().any(|map| within(path, map))
            {
                return Err(InstallBlock::MapProtected.report(node_id, path));
            }
            self.ensure_owner(path, previous_owner)?;
        }
        let canonical = mods::canonical_dll_name(relative);
        let opposite = if *relative == canonical {
            mods::disabled_dll_file(&canonical)
        } else {
            canonical
        };
        if Fingerprint::capture(&game(&opposite).resolve(&self.roots)?)? != Fingerprint::Missing {
            return Err("modChanges.targetChanged".into());
        }
        self.remove_retired_file(
            node_id,
            Some(&copy.member_key),
            game(relative),
            &copy.fingerprint,
        )?;
        for (path, fingerprint) in &copy.resources {
            self.remove_retired_file(node_id, Some(&copy.member_key), game(path), fingerprint)?;
        }
        if copy.trim_manifest {
            return Ok(());
        }
        match (&copy.manifest_id, &copy.manifest_fingerprint) {
            (Some(id), Some(fingerprint)) => self.remove_retired_file(
                node_id,
                Some(&copy.member_key),
                data(&format!("manifests/{id}.toml")),
                fingerprint,
            ),
            (None, None) => Ok(()),
            _ => Err(InstallBlock::VerificationChanged.report(node_id, relative)),
        }
    }

    pub(super) fn remove_retired_file(
        &mut self,
        node_id: &str,
        member_key: Option<&str>,
        target: TransactionPath,
        fingerprint: &Fingerprint,
    ) -> Result<(), String> {
        let path = target.resolve(&self.roots)?;
        if Fingerprint::capture(&path)? != *fingerprint
            || !matches!(fingerprint, Fingerprint::File { .. })
            || !fs::File::open(&path).is_ok_and(|file| super::has_single_link(&file))
        {
            return Err("modChanges.targetChanged".into());
        }
        self.write(
            node_id,
            Some(ItemKey::new(node_id, member_key)),
            FileChange {
                target,
                source: None,
                expected: fingerprint.clone(),
                require_single_link: true,
            },
        )
    }
}
