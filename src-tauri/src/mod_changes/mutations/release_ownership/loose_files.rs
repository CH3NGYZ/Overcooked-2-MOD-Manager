//! Freeze existing loose endpoints for the selected Release and its final solve.
use super::claims::ReleaseTargetError;
use super::*;
use crate::file_metadata::{FileIdentity, NativeStamp, Stamp};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::mod_changes::mutations) struct LooseFile {
    pub relative: String,
    pub expected: Fingerprint,
    pub(super) loose_node: Option<String>,
    pub(super) replacement: FileReplacement,
    pub(super) conflict: Option<ConflictBackup>,
    pub(super) registration: Option<(FileIdentity, NativeStamp)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ConflictBackup {
    pub(super) missing_core: Option<String>,
    pub(super) original_identity: FileIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileReplacement {
    Identical,
    VerifiedSource,
    UnverifiedSource,
    BackupConflict,
    BackupCompanion,
    IdenticalCompanion,
}

impl FileReplacement {
    pub(super) fn is_identical(self) -> bool {
        matches!(self, Self::Identical | Self::IdenticalCompanion)
    }

    pub(super) fn is_companion(self) -> bool {
        matches!(self, Self::BackupCompanion | Self::IdenticalCompanion)
    }
}

impl LooseFile {
    pub(in crate::mod_changes::mutations) fn registered_path(&self) -> Option<&str> {
        self.registration.as_ref().map(|_| self.relative.as_str())
    }

    pub(super) fn verify_registration(
        &self,
        roots: &TransactionRoots,
        owner: &str,
    ) -> Result<(), String> {
        let Some(stamp) = &self.registration else {
            return Ok(());
        };
        let canonical = mods::canonical_dll_name(&self.relative);
        if canonical.to_ascii_lowercase().ends_with(".dll") {
            let counterpart = if canonical == self.relative {
                mods::disabled_dll_file(&canonical)
            } else {
                canonical.clone()
            };
            verify_missing_dll_variant(roots, owner, &canonical, &counterpart)?;
        }
        let changed = || InstallBlock::VerificationChanged.report(owner, &self.relative);
        let path = game(&self.relative).resolve(roots)?;
        let spelled = fs::canonicalize(&path)
            .ok()
            .and_then(|path| inventory::relative(&roots.game_root, &path).ok());
        if spelled.as_deref() != Some(&self.relative)
            || registration_stamp(&path).as_ref() != Some(stamp)
        {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn backup_target(&self, operation: &str) -> Option<TransactionPath> {
        self.conflict.as_ref().map(|_| {
            data(&format!(
                "backups/mod-reinstall/{operation}/{}",
                self.relative
            ))
        })
    }
}

pub(super) fn companion_enabled(path: &str) -> bool {
    mods::canonical_dll_name(path) == path
}

fn registration_stamp(path: &Path) -> Option<(FileIdentity, NativeStamp)> {
    let stamp = Stamp::for_file(path)?;
    let file = FileIdentity::open_entry(path).ok()?;
    let identity = FileIdentity::from_file(&file).ok()?;
    (has_single_link(&file)
        && FileIdentity::capture(path).ok().flatten().as_ref() == Some(&identity)
        && Stamp::for_file(path).as_ref() == Some(&stamp))
    .then_some((identity, stamp))
}

#[derive(Clone, Copy)]
pub(super) enum AllowedClaim<'a> {
    Scanned(&'a str),
    Recorded { manifest: &'a str, file: &'a str },
}

pub(super) fn exact_replacement(
    node: &ChangeNode,
    chosen: &Candidate,
    payload: &Payload,
    old: &ChangeNode,
) -> bool {
    node.kind == NodeKind::Mod
        && !chosen.raw
        && chosen.tag.is_some()
        && old
            .current
            .as_ref()
            .is_none_or(|prior| prior.id != chosen.id)
        && payload.candidate.source_id.is_some()
        && !payload.candidate.verification_pending
}

impl Builder<'_> {
    pub(super) fn collect_loose_files(
        &self,
        solved: &Inventory,
        node: &ChangeNode,
        payload: &Payload,
        bundled_levels: Option<&str>,
        result: &mut ReleaseTargetClaims,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), ReleaseTargetError> {
        let old = self
            .session
            .trusted
            .files
            .get(&node.id)
            .ok_or_else(|| "modChanges.targetChanged".to_string())?;
        let current = node
            .current
            .as_ref()
            .ok_or_else(|| "modChanges.targetChanged".to_string())?;
        let manifest_keys = old
            .manifests
            .iter()
            .flat_map(|manifest| &manifest.files)
            .map(|file| inventory::key(&mods::canonical_dll_name(file)))
            .collect::<BTreeSet<_>>();
        let retirement = self
            .session
            .trusted
            .duplicate_releases
            .copies_for(&node.id, &current.id);
        let loose_switch = self
            .session
            .trusted
            .duplicate_releases
            .unrecorded_source_switch(&node.id, &current.id)
            .is_some();
        let scoped_release =
            current.tag.is_some() && !current.raw && payload.candidate.source_id.is_some();
        if scoped_release
            && let Some(prior) = old.manifests.iter().find(|prior| {
                let explicitly_retired = result
                    .missing_record(&node.id)
                    .is_some_and(|record| record.retired_id.as_ref() == Some(&prior.repository_id))
                    || retirement.is_some_and(|copies| {
                        copies
                            .iter()
                            .any(|copy| copy.manifest_id.as_ref() == Some(&prior.repository_id))
                    });
                let rewritten = payload
                    .manifest
                    .as_ref()
                    .is_some_and(|manifest| manifest.repository_id == prior.repository_id);
                Some(&prior.repository_id) != payload.candidate.source_id.as_ref()
                    && !(prior.is_manual() && prior.repository_binding.is_none())
                    && (!explicitly_retired || rewritten)
            })
        {
            let target = prior
                .files
                .iter()
                .find(|file| mods::file_state::is_mod_file(Path::new(file)))
                .map(|file| mods::canonical_dll_name(file))
                .unwrap_or_else(|| records::install_record_path(&prior.repository_id).relative);
            self.diagnose_record_claim(
                &node.id,
                &target,
                None,
                "cross_id_reinstall_scanned_owner",
                self.records.records_for_id(&prior.repository_id),
            );
            return Err(ReleaseTargetError::ForeignManifest {
                owner: node.id.clone(),
                message: super::super::install_block::report_record_claim(
                    &node.id,
                    &target,
                    self.records.records_for_id(&prior.repository_id),
                ),
            });
        }
        let package = std::cell::OnceCell::new();
        let registry = std::cell::OnceCell::new();
        for source in &payload.files {
            // Existing user maps are preserved by the shared tree composer.
            if bundled_levels.is_some_and(|levels| within(source, levels)) {
                continue;
            }
            let canonical = mods::canonical_dll_name(source);
            let key = inventory::key(&canonical);
            if result.retirements.get(&node.id).is_some_and(|copies| {
                copies.iter().any(|copy| {
                    copy.member_key == key
                        || copy
                            .resources
                            .keys()
                            .any(|path| inventory::key(path) == key)
                })
            }) {
                continue;
            }
            let is_dll = canonical.to_ascii_lowercase().ends_with(".dll");
            if !is_dll && !scoped_release {
                continue;
            }
            if result.restores_path(&node.id, &key)
                || (result.missing_record(&node.id).is_some()
                    && result.get(&node.id, &key).is_some())
            {
                continue;
            }
            // Existing manifest writes and explicitly retired copies already
            // have their own transaction authority and are not loose claims.
            let own = self
                .ownership
                .get(&key)
                .is_some_and(|owners| owners.len() == 1 && owners.contains(&node.id));
            if (own && manifest_keys.contains(&key))
                || retirement.is_some_and(|copies| copies.iter().any(|copy| copy.member_key == key))
            {
                continue;
            }
            if is_dll
                && payload.downloaded
                && own
                && old.manifests.is_empty()
                && old.summary.members.len() == 1
                && !loose_switch
                && !self
                    .session
                    .trusted
                    .declared_bundle_switch_members
                    .contains_key(&node.id)
            {
                let incoming = current
                    .provides
                    .iter()
                    .find(|member| member.member_key.as_deref() == Some(&key))
                    .ok_or_else(|| {
                        InstallBlock::PluginIdentityUnknown.report(&node.id, &canonical)
                    })?;
                let (relative, expected) = self.prove_loose_dll(&node.id, &canonical, incoming)?;
                if !seen.insert(path_key(Path::new(&canonical))) {
                    return Err(InstallBlock::PathCollision
                        .report(&node.id, &relative)
                        .into());
                }
                result.loose.insert(
                    (node.id.clone(), key),
                    LooseFile {
                        relative,
                        expected,
                        loose_node: None,
                        replacement: FileReplacement::VerifiedSource,
                        conflict: None,
                        registration: None,
                    },
                );
                continue;
            }
            if !scoped_release {
                continue;
            }
            let target = if is_dll { &canonical } else { source };
            let proof = package.get_or_init(|| self.package_scope(&node.id, payload));
            if own && !proof.as_ref().is_ok_and(|scope| scope.is_private()) && !loose_switch {
                // Existing scanned owners still use the ordinary replacement
                // checks when a scoped claim is unavailable (e.g. no digest).
                continue;
            }
            let frozen = self
                .frozen_release_claims
                .and_then(|claims| claims.get(&node.id, &key))
                .filter(|file| file.registration.is_some());
            let live = if let Some(file) = frozen {
                file.verify_registration(&self.roots, &node.id)?;
                Some((file.relative.clone(), file.expected.clone()))
            } else {
                self.live_endpoint(target, is_dll)
                    .map_err(|error| error.report(&node.id))?
            };
            // A manifest still owns a missing file. Keep that path in the
            // conflict check once the endpoint lookup has succeeded.
            let foreign_manifest = !own
                && self.ownership.contains_key(&key)
                && self.records.claims(&key).next().is_some();
            let Some((physical, before)) =
                live.or_else(|| foreign_manifest.then(|| (target.clone(), Fingerprint::Missing)))
            else {
                continue;
            };
            let report = |block: InstallBlock| block.report(&node.id, &physical);
            let unknown = || report(InstallBlock::Unverified);
            let claimed = || self.report_ownership_conflict(&key, &node.id, &physical);
            let scope = proof.as_ref().map_err(|failure| {
                if foreign_manifest {
                    claimed()
                } else {
                    failure.report(&node.id, &physical)
                }
            })?;
            let replacement = scope
                .file_replacement(payload, source, &key, &physical, &before, own)
                .map_err(|reason| {
                    if foreign_manifest {
                        claimed()
                    } else {
                        report(reason)
                    }
                })?;
            if !seen.insert(path_key(Path::new(&canonical))) {
                return Err(report(InstallBlock::PathCollision).into());
            }
            let registered = registry
                .get_or_init(|| self.registered_map_plugins())
                .as_ref()
                .map_err(|_| report(InstallBlock::MapRecordsUnreadable))?;
            // Only a positive on-disk manifest claim makes this branch eligible
            // for another version. Unclear scope, aliases and read failures do not.
            if foreign_manifest {
                return Err(ReleaseTargetError::ForeignManifest {
                    owner: node.id.clone(),
                    message: claimed(),
                });
            }
            let backup_companion = replacement == FileReplacement::BackupCompanion;
            let companion = replacement.is_companion();
            if companion {
                self.verify_companion(
                    &node.id,
                    scope,
                    payload,
                    source,
                    &physical,
                    frozen.is_none(),
                )?;
            }
            let loose_node = if companion && !self.ownership.contains_key(&key) {
                None
            } else if is_dll {
                let incoming = payload
                    .candidate
                    .provides
                    .iter()
                    .find(|member| member.member_key.as_deref() == Some(key.as_str()))
                    .ok_or_else(unknown)?;
                if own {
                    let original = self.physical(&node.id, &key).map_err(|_| unknown())?;
                    if original != physical {
                        return Err(report(InstallBlock::AliasesOrLink).into());
                    }
                    if frozen.is_none() {
                        self.verify_member(incoming, &physical).map_err(report)?;
                    }
                    None
                } else {
                    let loose = self
                        .loose_owner(
                            &node.id,
                            payload,
                            frozen.is_none().then_some(incoming),
                            &key,
                            &physical,
                            replacement,
                        )
                        .map_err(report)?;
                    let after = solved
                        .nodes
                        .iter()
                        .find(|entry| entry.id == loose.id)
                        .ok_or_else(unknown)?;
                    if (after != loose && (after.current.is_some() || after.enabled))
                        || !keeps_provider(node, &key, loose)
                    {
                        return Err(report(InstallBlock::PathOwned).into());
                    }
                    Some(loose.id.clone())
                }
            } else {
                if self.ownership.contains_key(&key) {
                    return Err(report(InstallBlock::PathOwned).into());
                }
                None
            };
            let scan_owner = loose_node
                .as_deref()
                .or(own.then_some(node.id.as_str()))
                .map(AllowedClaim::Scanned);
            self.ensure_loose_path_unclaimed(
                &physical,
                (!companion).then_some(scope.directory),
                registered,
                scan_owner,
                false,
                Some(&node.id),
            )
            .map_err(report)?;
            let registration = if replacement.is_identical() && (companion || loose_switch) {
                let same_state = !is_dll
                    || current.provides.iter().any(|member| {
                        member.member_key.as_deref() == Some(key.as_str())
                            && (node.enabled && member.enabled) == companion_enabled(&physical)
                    });
                if !same_state && companion {
                    // An unchanged claim cannot authorize an explicit or solver-driven switch.
                    return Err(report(InstallBlock::Unverified).into());
                }
                if let Some(frozen) = frozen {
                    frozen.registration.clone()
                } else if same_state {
                    let path = game(&physical).resolve(&self.roots)?;
                    let changed = || report(InstallBlock::VerificationChanged);
                    let stamp = registration_stamp(&path).ok_or_else(changed)?;
                    // Bind the approved bytes to the same original we will recheck by metadata.
                    if Fingerprint::capture(&path)? != before
                        || registration_stamp(&path).as_ref() != Some(&stamp)
                    {
                        return Err(changed().into());
                    }
                    Some(stamp)
                } else {
                    None
                }
            } else {
                None
            };
            let conflict = if backup_companion || replacement == FileReplacement::BackupConflict {
                let missing_core = match scope.proof {
                    PackageProof::Residue {
                        legacy_diylevel_core: Some(core),
                    } => Some(core.into()),
                    PackageProof::Replacement { .. } if backup_companion => None,
                    _ => return Err(unknown().into()),
                };
                let path = game(&physical).resolve(&self.roots)?;
                Some(ConflictBackup {
                    missing_core,
                    original_identity: FileIdentity::capture(&path)
                        .map_err(|_| report(InstallBlock::Unreadable))?
                        .ok_or_else(|| report(InstallBlock::VerificationChanged))?,
                })
            } else {
                None
            };
            result.loose.insert(
                (node.id.clone(), key),
                LooseFile {
                    relative: physical,
                    expected: before,
                    loose_node,
                    replacement,
                    conflict,
                    registration,
                },
            );
        }
        Ok(())
    }

    pub(super) fn ensure_loose_path_unclaimed(
        &self,
        relative: &str,
        directory: Option<&str>,
        registered: &[crate::level_sets::RegisteredLevelSetPlugin],
        allowed: Option<AllowedClaim<'_>>,
        standalone: bool,
        requester: Option<&str>,
    ) -> Result<(), InstallBlock> {
        let resolve = |name: &str| -> Option<PathBuf> {
            fs::canonicalize(game(name).resolve(&self.roots).ok()?).ok()
        };
        let real_path = resolve(relative).ok_or(InstallBlock::Unverified)?;
        // An exact companion path has already been scoped against the verified ZIP.
        if let Some(directory) = directory {
            let directory = resolve(directory).ok_or(InstallBlock::Unverified)?;
            let plugins = resolve(mods::file_state::PLUGINS_DIR).ok_or(InstallBlock::Unverified)?;
            if (!standalone && directory == plugins)
                || !directory.starts_with(&plugins)
                || !real_path.starts_with(&directory)
            {
                return Err(InstallBlock::OutsidePackage);
            }
        }
        let key = inventory::key(&mods::canonical_dll_name(relative));
        let claims = self
            .records
            .claimed_files()
            .filter(|(file, record)| {
                !matches!(allowed, Some(AllowedClaim::Recorded { manifest, file: previous })
                    if manifest == record.relative && previous == *file)
            })
            .map(|(file, record)| (file, InstallBlock::InstallRecord, Some(record)))
            .chain(
                registered
                    .iter()
                    .map(|entry| (entry.dll.as_str(), InstallBlock::MapProtected, None)),
            )
            .chain(self.session.trusted.files.iter().flat_map(|(id, node)| {
                let key = &key;
                node.summary
                    .members
                    .iter()
                    .filter(move |member| {
                        !matches!(allowed, Some(AllowedClaim::Scanned(owner))
                            if owner == id && member.key == *key)
                    })
                    .map(|m| (m.dll_file.as_str(), InstallBlock::PathOwned, None))
            }));
        self.ensure_physically_unclaimed(relative, &real_path, claims, requester)
    }

    pub(super) fn verify_companion(
        &self,
        owner: &str,
        scope: &PackageScope<'_>,
        payload: &Payload,
        source: &str,
        physical: &str,
        verify_bytes: bool,
    ) -> Result<(), String> {
        let report = |block: InstallBlock| block.report(owner, physical);
        let primary = payload
            .member_file(scope.primary_key)
            .ok_or_else(|| report(InstallBlock::Unverified))?;
        self.live_endpoint(&mods::canonical_dll_name(primary), true)
            .map_err(|error| error.report(owner))?
            .ok_or_else(|| report(InstallBlock::VerificationChanged))?;
        if !verify_bytes {
            return Ok(());
        }
        let live = game(physical).resolve(&self.roots)?;
        for path in [live, payload.stage_root.join(source)] {
            if !is_readable_library(&path).map_err(|_| report(InstallBlock::Unreadable))? {
                return Err(report(InstallBlock::PluginIdentityUnknown));
            }
        }
        Ok(())
    }

    pub(super) fn verify_member(
        &self,
        incoming: &ProvidedPlugin,
        physical: &str,
    ) -> Result<DllRole, InstallBlock> {
        let path = game(physical)
            .resolve(&self.roots)
            .map_err(|_| InstallBlock::Unverified)?;
        let old = mods::read_dll_details(&path, physical);
        let old_guid = old.guid.as_deref().unwrap_or_default();
        if same_guid(old_guid, &incoming.guid) {
            Ok(old.role)
        } else if old_guid.trim().is_empty() || incoming.guid.trim().is_empty() {
            Err(InstallBlock::PluginIdentityUnknown)
        } else {
            Err(InstallBlock::PluginMismatch)
        }
    }

    pub(super) fn loose_owner(
        &self,
        owner: &str,
        payload: &Payload,
        verified: Option<&ProvidedPlugin>,
        key: &str,
        physical: &str,
        replacement: FileReplacement,
    ) -> Result<&ChangeNode, InstallBlock> {
        let unknown = InstallBlock::Unverified;
        let owners = self.ownership.get(key).ok_or(InstallBlock::Unrecognized)?;
        let id = owners.first().ok_or(unknown)?;
        if owners.len() != 1
            || id == owner
            || !id.starts_with("dll:")
            || !self.session.trusted.toggle_unbound_nodes.contains(id)
            || self.session.request.repair_dependencies_of.as_ref() == Some(id)
            || self
                .session
                .request
                .roots
                .iter()
                .any(|root| &root.node_id == id)
        {
            if owners.iter().any(|id| {
                id.starts_with("map-dll:")
                    || self
                        .session
                        .trusted
                        .files
                        .get(id)
                        .is_some_and(|node| node.map_path.is_some())
            }) {
                return Err(InstallBlock::MapProtected);
            }
            return Err(InstallBlock::PathOwned);
        }
        let files = self.session.trusted.files.get(id).ok_or(unknown)?;
        let [member] = files.summary.members.as_slice() else {
            return Err(unknown);
        };
        let original = self
            .session
            .trusted
            .inventory
            .nodes
            .iter()
            .find(|old| &old.id == id)
            .ok_or(unknown)?;
        let other_bundle_claim = member.guid.as_deref().is_some_and(|guid| {
            self.session.trusted.config.repositories.iter().any(|repo| {
                Some(&repo.id) != payload.candidate.source_id.as_ref()
                    && repo
                        .bundled_plugin_guids
                        .iter()
                        .any(|candidate| crate::mod_changes::evaluate::same_guid(candidate, guid))
            })
        });
        if !original.mutable || !original.candidates.is_empty() || !files.manifests.is_empty() {
            return Err(InstallBlock::PathOwned);
        }
        if files.map_path.is_some() {
            return Err(InstallBlock::MapProtected);
        }
        if member.key != key || other_bundle_claim {
            return Err(unknown);
        }
        let role = verified
            .map(|incoming| self.verify_member(incoming, physical))
            .transpose()?;
        if (replacement == FileReplacement::BackupConflict || replacement.is_companion())
            && (role.is_some_and(|role| role != DllRole::Dependency)
                || member.role != Some(DllRole::Dependency))
        {
            return Err(InstallBlock::PluginIdentityUnknown);
        }
        if member.enabled == physical.to_ascii_lowercase().ends_with(".disabled") {
            return Err(InstallBlock::VerificationChanged);
        }
        Ok(original)
    }
}

/// A package replacement cannot silently switch an active standalone provider off.
pub(super) fn keeps_provider(owner: &ChangeNode, key: &str, loose: &ChangeNode) -> bool {
    owner
        .current
        .iter()
        .flat_map(|candidate| &candidate.provides)
        .any(|member| {
            member.member_key.as_deref() == Some(key)
                && (!loose.enabled || (owner.enabled && member.enabled))
        })
}
