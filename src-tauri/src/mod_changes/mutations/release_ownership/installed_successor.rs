use super::manifest_replacement::recorded_endpoints;
use super::*;
use crate::mod_changes::mutations::records::RecordStamp;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InstalledSuccessor {
    pub(super) manifest_stamp: Option<RecordStamp>,
    pub(super) dll: String,
    pub(super) dll_stamp: RecordStamp,
    pub(super) vacant_variant: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FrameworkClaim {
    pub(super) relative: String,
    pub(super) stamp: RecordStamp,
}

impl Builder<'_> {
    pub(super) fn installed_successor(
        &self,
        owner: &str,
        core: &ReleaseCore<'_, '_>,
        target: &str,
    ) -> Result<Option<InstalledSuccessor>, String> {
        let trusted = &self.session.trusted;
        let mut providers = trusted
            .inventory
            .nodes
            .iter()
            .filter_map(|node| node.current.as_ref().map(|current| (node, current)))
            .flat_map(|(node, current)| {
                current
                    .provides
                    .iter()
                    .map(move |member| (node, current, member))
            })
            .filter(|(_, _, member)| same_guid(&member.guid, &core.repo.plugin_guid));
        let Some((node, current, member)) = providers.next() else {
            return Ok(None);
        };
        if providers.next().is_some()
            || node.id != owner
            || node.kind != NodeKind::Mod
            || current.source_id.as_ref() != Some(&core.repo.id)
            || current.raw
        {
            return Ok(None);
        }
        let Some(files) = trusted.files.get(owner) else {
            return Ok(None);
        };
        let Some(primary) = files
            .summary
            .members
            .iter()
            .find(|file| Some(file.key.as_str()) == member.member_key.as_deref())
        else {
            return Ok(None);
        };
        let canonical = mods::canonical_dll_name(&primary.dll_file);
        if primary.key == core.key
            || canonical == target
            || canonical.contains('\\')
            || !within(&canonical, mods::file_state::PLUGINS_DIR)
        {
            return Ok(None);
        }
        let record = match files.manifests.as_slice() {
            [scanned] => {
                let Some(record) = self.records.unique_record(&core.repo.id) else {
                    return Ok(None);
                };
                let manifest = &record.manifest;
                if scanned.repository_id != manifest.repository_id
                    || scanned.repository_binding != manifest.repository_binding
                    || manifest.is_manual()
                    || !manifest.repository_binding.as_ref().is_some_and(|binding| {
                        core.matches_prior_binding(binding) && binding.tag == manifest.release_tag
                    })
                    || !manifest
                        .files
                        .iter()
                        .any(|file| mods::canonical_dll_name(file) == canonical)
                {
                    return Ok(None);
                }
                Some(record)
            }
            // Repository matching can identify a manually replaced DLL without
            // a package record. Only the single verified DLL can be retired.
            [] if files.summary.members.len() == 1
                && self.records.records_for_id(&core.repo.id).next().is_none() =>
            {
                None
            }
            _ => return Ok(None),
        };
        let live = recorded_endpoints(&self.roots, owner, &[canonical])?;
        let (present, vacant): (Vec<_>, Vec<_>) =
            live.into_iter().partition(|endpoint| !endpoint.missing);
        let ([endpoint], [vacant]) = (present.as_slice(), vacant.as_slice()) else {
            return Ok(None);
        };
        let scanned_path = if primary.enabled {
            primary.dll_file.clone()
        } else {
            mods::disabled_dll_file(&primary.dll_file)
        };
        if endpoint.relative != scanned_path {
            return Ok(None);
        }
        self.ensure_owner(&endpoint.relative, owner)?;
        self.ensure_physically_unclaimed(
            &endpoint.relative,
            &endpoint.path,
            self.records
                .claimed_files()
                .filter(|(_, other)| record.is_none_or(|record| other.relative != record.relative))
                .map(|(file, other)| (file, InstallBlock::InstallRecord, Some(other))),
            Some(owner),
        )
        .map_err(|error| error.report(owner, &endpoint.relative))?;
        let changed = || InstallBlock::VerificationChanged.report(owner, &endpoint.relative);
        let path = &endpoint.path;
        let identity = crate::file_metadata::FileIdentity::capture(path)
            .ok()
            .flatten()
            .ok_or_else(changed)?;
        let fingerprint = Fingerprint::capture(path)?;
        let details = mods::read_dll_details(path, &endpoint.relative);
        if !details
            .guid
            .as_deref()
            .is_some_and(|guid| same_guid(guid, &core.repo.plugin_guid))
            || !mods::repository_matches_mod(
                core.repo,
                details.guid.as_deref(),
                details.product_name.as_deref(),
                details.original_filename.as_deref(),
                details.version.as_deref(),
            )
            || details.version != member.version
        {
            return Ok(None);
        }
        if !matches!(fingerprint, Fingerprint::File { .. })
            || Fingerprint::capture(path)? != fingerprint
            || crate::file_metadata::FileIdentity::capture(path)
                .ok()
                .flatten()
                .as_ref()
                != Some(&identity)
        {
            return Err(changed());
        }
        Ok(Some(InstalledSuccessor {
            manifest_stamp: record
                .map(|record| record.exact_stamp(&self.roots, owner))
                .transpose()?,
            dll: endpoint.relative.clone(),
            dll_stamp: RecordStamp {
                fingerprint,
                identity,
            },
            vacant_variant: vacant.relative.clone(),
        }))
    }

    pub(in crate::mod_changes::mutations) fn trim_framework_claims(
        &mut self,
    ) -> Result<(), String> {
        let mut claims = self
            .session
            .release_target_claims
            .framework_claims()
            .peekable();
        let Some((owner, _, framework)) = claims.peek().copied() else {
            return Ok(());
        };
        let target = data(&framework.relative);
        let record = self
            .records
            .unique_record(crate::bepinex::install::BEPINEX_MANIFEST_ID)
            .filter(|record| record.is_bepinex_framework())
            .ok_or_else(|| InstallBlock::VerificationChanged.report(owner, &target.relative))?;
        if record.exact_stamp(&self.roots, owner)? != framework.stamp {
            return Err(InstallBlock::VerificationChanged.report(owner, &target.relative));
        }
        let mut paths = BTreeSet::new();
        let mut items = Vec::new();
        for (claim_owner, path, claim) in claims {
            if claim != framework || !paths.insert(path) {
                return Err(InstallBlock::VerificationChanged.report(claim_owner, &target.relative));
            }
            items.push(ItemKey::new(claim_owner, None));
        }
        let mut manifest = record.manifest.clone();
        manifest.files.retain(|path| !paths.contains(path.as_str()));
        for path in paths {
            manifest
                .installed_dll_versions
                .remove(&mods::manifest_dll_key(path));
        }
        let staged = generated(
            self.session,
            "manifest",
            toml::to_string_pretty(&manifest)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )?;
        self.write(
            owner,
            items,
            FileChange {
                target,
                source: Some(StagedFile::capture(staged)?),
                expected: framework.stamp.fingerprint.clone(),
                require_single_link: true,
            },
        )
    }
}
