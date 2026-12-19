use super::missing_install::MissingInstallRecord;
use super::*;
use crate::file_metadata::FileIdentity;
use crate::mod_changes::inventory::RetiredModCopy;

impl Builder<'_> {
    pub(super) fn guid_retirements(
        &self,
        selected: &ChangeNode,
        payload: &Payload,
        levels: Option<&str>,
        recovery: Option<&MissingInstallRecord>,
        external_only: bool,
        select_old: impl Fn(usize, &str) -> bool,
    ) -> Result<Vec<(usize, RetiredModCopy)>, String> {
        if selected.kind != NodeKind::Mod
            || !payload.is_zip
            || payload.candidate.verification_pending
        {
            return Ok(Vec::new());
        }
        let owner = &selected.id;
        let session = self.session;
        let known = session
            .trusted
            .duplicate_releases
            .copies_for(owner, &payload.candidate.id);
        let guid_zip = session
            .trusted
            .duplicate_releases
            .guid_zip(owner, &payload.candidate.id);
        let loose_switch = session
            .trusted
            .duplicate_releases
            .unrecorded_source_switch(owner, &payload.candidate.id);
        let mut copies = Vec::new();
        let registered = std::cell::OnceCell::new();
        let resources = std::cell::OnceCell::new();
        for (index, old) in session.trusted.inventory.nodes.iter().enumerate() {
            if old.kind != NodeKind::Mod || old.is_registered_map_plugin() || !old.mutable {
                continue;
            }
            let local = old.id == *owner;
            if local && external_only {
                continue;
            }
            if !local
                && (session.request.repair_dependencies_of.as_ref() == Some(&old.id)
                    || session
                        .request
                        .roots
                        .iter()
                        .any(|root| root.node_id == old.id))
            {
                continue;
            }
            let Some(before) = &old.current else { continue };
            let files = &session.trusted.files[&old.id];
            let incoming_member = |previous: &ProvidedPlugin| {
                let mut incoming = payload.candidate.provides.iter().filter(|plugin| {
                    !previous.guid.trim().is_empty() && same_guid(&plugin.guid, &previous.guid)
                });
                incoming.next().filter(|_| incoming.next().is_none())
            };
            let relocated_local = local
                && before.provides.iter().any(|old| {
                    !old.guid.trim().is_empty()
                        && old.member_key.is_some()
                        && payload.candidate.provides.iter().any(|new| {
                            same_guid(&old.guid, &new.guid) && new.member_key != old.member_key
                        })
                });
            let start = copies.len();
            let may_recycle_record = !local || recovery.is_none();
            let mut manifest_files = BTreeSet::new();
            for previous in &before.provides {
                let Some(key) = &previous.member_key else {
                    continue;
                };
                if loose_switch.is_some_and(|copy| !local || copy.member_key != *key)
                    || !select_old(index, key)
                    || previous.guid.trim().is_empty()
                    || (!guid_zip
                        && known.is_some_and(|copies| {
                            copies.iter().any(|copy| copy.member_key == *key)
                        }))
                {
                    continue;
                }
                let Some(new) = incoming_member(previous) else {
                    continue;
                };
                if new.member_key.as_ref() == Some(key)
                    && !guid_zip
                    && (!relocated_local || recovery.is_some() || files.manifests.is_empty())
                {
                    let Some(copy) = loose_switch.filter(|copy| local && copy.member_key == *key)
                    else {
                        continue;
                    };
                    let staged = payload
                        .release_files
                        .as_ref()
                        .and_then(|files| files.get(&path_key(Path::new(key))))
                        .ok_or_else(|| {
                            InstallBlock::NeedsVerifiedRelease.report(owner, &copy.dll_file)
                        })?;
                    if copy.fingerprint.same_content(staged) {
                        continue;
                    }
                }
                let Some(member) = files
                    .summary
                    .members
                    .iter()
                    .find(|member| member.key == *key)
                else {
                    continue;
                };
                if !within(&member.dll_file, mods::file_state::PLUGINS_DIR)
                    || levels.is_some_and(|levels| within(&member.dll_file, levels))
                {
                    continue;
                }
                if local
                    && recovery.is_some_and(|record| {
                        record.owns_previous_path(key)
                            || record.installed_successor_file().is_some_and(|(path, _)| {
                                inventory::key(&mods::canonical_dll_name(path)) == *key
                            })
                    })
                {
                    continue;
                }
                if loose_switch.is_some()
                    && self
                        .records
                        .portable_claims(&member.dll_file)
                        .next()
                        .is_some()
                {
                    return Err(InstallBlock::InstallRecord.report(owner, &member.dll_file));
                }
                let registry = registered.get_or_init(|| self.registered_map_plugins());
                let registry = registry.as_ref().map_err(|_| {
                    InstallBlock::MapRecordsUnreadable.report(owner, &member.dll_file)
                })?;
                let map_resources = resources.get_or_init(|| {
                    crate::level_sets::map_resources::MapResources::read(&self.roots)
                });
                let map_resources = map_resources.as_ref().map_err(|_| {
                    InstallBlock::MapRecordsUnreadable.report(owner, &member.dll_file)
                })?;
                let (relative, fingerprint, identity) = self.prove_guid_retirement(
                    owner,
                    &old.id,
                    &member.dll_file,
                    Some(new),
                    registry,
                    map_resources,
                )?;
                manifest_files.insert(key.clone());
                copies.push((
                    index,
                    RetiredModCopy {
                        member_key: key.clone(),
                        label: files.summary.label.clone(),
                        version: previous.version.clone().unwrap_or_default(),
                        dll_file: relative.clone(),
                        recycle: true,
                        resource_files: Vec::new(),
                        previous_owner: Some(old.id.clone()),
                        resources: BTreeMap::new(),
                        identities: vec![(game(&relative), identity)],
                        manifest_id: None,
                        trim_manifest: false,
                        fingerprint,
                        manifest_fingerprint: None,
                    },
                ));
            }
            if !may_recycle_record || copies.len() == start {
                if local && guid_zip {
                    return Err("modChanges.targetChanged".into());
                }
                continue;
            }
            for manifest in &files.manifests {
                let Some(record) = self.records.unique_record(&manifest.repository_id) else {
                    continue;
                };
                let recorded_dlls = record
                    .manifest
                    .files
                    .iter()
                    .filter(|path| mods::file_state::is_mod_file(Path::new(path)));
                let trim = (!local
                    || (guid_zip
                        && files.summary.package_id.as_deref()
                            != Some(manifest.repository_id.as_str())))
                    && recorded_dlls.clone().any(|path| {
                        !manifest_files.contains(&inventory::key(&mods::canonical_dll_name(path)))
                    });
                let members = copies[start..]
                    .iter()
                    .enumerate()
                    .filter_map(|(index, (_, copy))| {
                        record
                            .manifest
                            .files
                            .iter()
                            .any(|path| {
                                mods::manifest_dll_key(path)
                                    == mods::manifest_dll_key(&copy.dll_file)
                            })
                            .then_some(start + index)
                    })
                    .collect::<Vec<_>>();
                let Some(&first) = members.first() else {
                    continue;
                };
                let stamp = record.exact_stamp(&self.roots, owner)?;
                for member in members {
                    let (_, copy) = &mut copies[member];
                    copy.manifest_id = Some(record.manifest.repository_id.clone());
                    copy.manifest_fingerprint = Some(stamp.fingerprint.clone());
                    copy.trim_manifest = trim;
                }
                let (_, copy) = &mut copies[first];
                copy.identities
                    .push((data(&record.relative), stamp.identity));
                if trim {
                    continue;
                }
                let registry = registered
                    .get()
                    .and_then(|result| result.as_ref().ok())
                    .ok_or("modChanges.targetChanged")?;
                let map_resources = resources
                    .get()
                    .and_then(|result| result.as_ref().ok())
                    .ok_or("modChanges.targetChanged")?;
                self.add_proven_retirement_resources(
                    owner,
                    record,
                    levels,
                    (registry, map_resources),
                    copy,
                );
            }
            if local
                && guid_zip
                && known.into_iter().flatten().any(|proof| {
                    !copies[start..].iter().any(|(_, copy)| {
                        copy.member_key == proof.member_key
                            && copy.dll_file == proof.dll_file
                            && copy.fingerprint == proof.fingerprint
                            && copy.manifest_id == proof.manifest_id
                            && copy.manifest_fingerprint == proof.manifest_fingerprint
                    })
                })
            {
                return Err("modChanges.targetChanged".into());
            }
        }
        Ok(copies)
    }

    pub(super) fn add_proven_retirement_resources(
        &self,
        requester: &str,
        record: &InstallRecord,
        levels: Option<&str>,
        map_claims: (
            &[crate::level_sets::RegisteredLevelSetPlugin],
            &crate::level_sets::map_resources::MapResources,
        ),
        copy: &mut RetiredModCopy,
    ) -> bool {
        let mut handled = BTreeSet::new();
        let mut proven = Vec::new();
        for path in record
            .manifest
            .files
            .iter()
            .filter(|path| !mods::file_state::is_mod_file(Path::new(path)))
        {
            if !within(path, mods::file_state::PLUGINS_DIR)
                || levels.is_some_and(|levels| within(path, levels))
                || self.protected_maps.iter().any(|root| within(path, root))
                || !handled.insert(path_key(Path::new(path)))
            {
                return false;
            }
            let Ok(proof) = self.prove_guid_retirement(
                requester,
                &record.owner,
                path,
                None,
                map_claims.0,
                map_claims.1,
            ) else {
                return false;
            };
            proven.push(proof);
        }
        for (relative, fingerprint, identity) in proven {
            copy.resource_files.push(relative.clone());
            copy.identities.push((game(&relative), identity));
            copy.resources.insert(relative, fingerprint);
        }
        true
    }

    pub(super) fn prove_guid_retirement(
        &self,
        requester: &str,
        owner: &str,
        relative: &str,
        incoming: Option<&ProvidedPlugin>,
        registry: &[crate::level_sets::RegisteredLevelSetPlugin],
        map_resources: &crate::level_sets::map_resources::MapResources,
    ) -> Result<(String, Fingerprint, FileIdentity), String> {
        let canonical = mods::canonical_dll_name(relative);
        let key = inventory::key(&canonical);
        self.ensure_owner(relative, owner)?;
        if self.records.portable_claims(relative).count() > 1 {
            return Err(InstallBlock::PathOwned.report(requester, relative));
        }
        let (actual, before) = self
            .live_endpoint(&canonical, incoming.is_some())
            .map_err(|error| error.report(requester))?
            .ok_or_else(|| InstallBlock::VerificationChanged.report(requester, relative))?;
        let absolute = game(&actual).resolve(&self.roots)?;
        let changed = || InstallBlock::VerificationChanged.report(requester, &actual);
        let identity = FileIdentity::capture(&absolute)
            .ok()
            .flatten()
            .ok_or_else(changed)?;
        let claims = self
            .records
            .claimed_files()
            .filter(|(path, record)| {
                record.owner != owner
                    || (inventory::key(&mods::canonical_dll_name(path)) != key
                        && crate::mod_changes::transaction::validate_relative(
                            &path.replace('\\', "/"),
                        )
                        .is_ok())
            })
            .map(|(path, record)| (path, InstallBlock::InstallRecord, Some(record)))
            .chain(
                registry
                    .iter()
                    .map(|entry| (entry.dll.as_str(), InstallBlock::MapProtected, None)),
            )
            .chain(
                map_resources
                    .entries
                    .iter()
                    .map(|entry| (entry.path.as_str(), InstallBlock::MapProtected, None)),
            )
            .chain(self.session.trusted.files.iter().flat_map(|(id, files)| {
                let key = &key;
                files
                    .summary
                    .members
                    .iter()
                    .filter(move |member| id != owner || member.key != *key)
                    .map(|member| (member.dll_file.as_str(), InstallBlock::PathOwned, None))
            }));
        self.ensure_physically_unclaimed(&actual, &absolute, claims, Some(requester))
            .map_err(|reason| reason.report(requester, &actual))?;
        if let Some(incoming) = incoming {
            self.verify_member(incoming, &actual)
                .map_err(|reason| reason.report(requester, &actual))?;
        }
        if Fingerprint::capture(&absolute)? != before
            || FileIdentity::capture(&absolute).ok().flatten().as_ref() != Some(&identity)
        {
            return Err(changed());
        }
        Ok((actual, before, identity))
    }
}
