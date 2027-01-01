//! Verify ownership and scope before a Release can claim loose files.
use super::*;

mod historical_manifests;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::mod_changes) struct LooseDllClaim {
    pub path: String,
    pub fingerprint: Fingerprint,
    pub library: Option<LooseLibraryClaim>,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::mod_changes) struct LooseLibraryClaim {
    original_identity: FileIdentity,
    needs_backup: bool,
}

impl LooseDllClaim {
    pub(in crate::mod_changes) fn is_registration_only(&self) -> bool {
        self.library
            .as_ref()
            .is_some_and(|library| !library.needs_backup)
    }

    pub(in crate::mod_changes) fn backup_original_identity(&self) -> Option<&FileIdentity> {
        self.library
            .as_ref()
            .filter(|library| library.needs_backup)
            .map(|library| &library.original_identity)
    }

    pub(in crate::mod_changes) fn verify_registration(
        &self,
        roots: &TransactionRoots,
        owner: &str,
    ) -> Result<(), String> {
        let Some(library) = self
            .library
            .as_ref()
            .filter(|library| !library.needs_backup)
        else {
            return Ok(());
        };
        let changed = || InstallBlock::VerificationChanged.report(owner, &self.path);
        let path = game(&self.path).resolve(roots).map_err(|_| changed())?;
        let file = FileIdentity::open_entry(&path).map_err(|_| changed())?;
        let spelled = fs::canonicalize(&path)
            .ok()
            .and_then(|path| inventory::relative(&roots.game_root, &path).ok());
        if spelled.as_deref() != Some(&self.path)
            || !has_single_link(&file)
            || FileIdentity::from_file(&file).ok().as_ref() != Some(&library.original_identity)
            || Fingerprint::capture(&path).ok().as_ref() != Some(&self.fingerprint)
            || FileIdentity::capture(&path).ok().flatten().as_ref()
                != Some(&library.original_identity)
        {
            return Err(changed());
        }
        Ok(())
    }
}

pub(in crate::mod_changes) fn prove_loose_dll(
    session: &PlanSession,
    roots: TransactionRoots,
    owner: &str,
    path: &str,
    incoming: &ProvidedPlugin,
    verified_library: Option<&Path>,
) -> Result<LooseDllClaim, String> {
    let builder = Builder::indexed(session, roots, installed_map_roots(session)?)?;
    builder.loose_dll_claim(owner, path, incoming, verified_library)
}

impl Builder<'_> {
    fn prove_loose_dll(
        &self,
        owner: &str,
        path: &str,
        incoming: &ProvidedPlugin,
    ) -> Result<(String, Fingerprint), String> {
        let claim = self.loose_dll_claim(owner, path, incoming, None)?;
        Ok((claim.path, claim.fingerprint))
    }

    fn loose_dll_claim(
        &self,
        owner: &str,
        path: &str,
        incoming: &ProvidedPlugin,
        verified_library: Option<&Path>,
    ) -> Result<LooseDllClaim, String> {
        let session = self.session;
        let block = |reason: InstallBlock| reason.report(owner, path);
        let registry = self
            .registered_map_plugins()
            .map_err(|_| block(InstallBlock::MapRecordsUnreadable))?;
        let (physical, fingerprint) = self
            .live_endpoint(path, true)
            .map_err(|error| error.report(owner))?
            .ok_or_else(|| block(InstallBlock::VerificationChanged))?;
        let key = inventory::key(&mods::canonical_dll_name(path));
        let files = session
            .trusted
            .files
            .get(owner)
            .ok_or_else(|| block(InstallBlock::Unverified))?;
        let [member] = files.summary.members.as_slice() else {
            return Err(block(InstallBlock::PathOwned));
        };
        if member.key != key
            || !files.manifests.is_empty()
            || files.map_path.is_some()
            || session
                .trusted
                .declared_bundle_switch_members
                .contains_key(owner)
        {
            return Err(block(InstallBlock::PathOwned));
        }
        let unknown = || block(InstallBlock::PluginIdentityUnknown);
        let library = if incoming.guid.trim().is_empty()
            || member
                .guid
                .as_deref()
                .is_none_or(|guid| guid.trim().is_empty())
        {
            let source = verified_library
                .filter(|_| {
                    incoming.guid.is_empty()
                        && incoming.version.is_none()
                        && member.guid.is_none()
                        && member.role == Some(DllRole::Dependency)
                        && files.summary.repository_id.is_none()
                        && files.summary.package_id.is_none()
                })
                .ok_or_else(unknown)?;
            if mods::canonical_dll_name(&physical) != path {
                return Err(block(InstallBlock::AliasesOrLink));
            }
            if member.enabled != (physical == path) {
                return Err(block(InstallBlock::VerificationChanged));
            }
            let live = game(&physical).resolve(&self.roots)?;
            let identity = FileIdentity::capture(&live)
                .map_err(|_| block(InstallBlock::Unreadable))?
                .ok_or_else(|| block(InstallBlock::VerificationChanged))?;
            for input in [live.as_path(), source] {
                if !is_readable_library(input).map_err(|_| block(InstallBlock::Unreadable))? {
                    return Err(unknown());
                }
            }
            let incoming = StagedFile::capture(source.to_path_buf())?;
            if Fingerprint::capture(&live)? != fingerprint
                || FileIdentity::capture(&live).ok().flatten().as_ref() != Some(&identity)
            {
                return Err(block(InstallBlock::VerificationChanged));
            }
            Some(LooseLibraryClaim {
                original_identity: identity,
                needs_backup: !fingerprint.same_content(&incoming.fingerprint),
            })
        } else {
            let mut providers = session
                .trusted
                .inventory
                .nodes
                .iter()
                .filter(|node| node.kind == NodeKind::Mod)
                .filter_map(|node| node.current.as_ref().map(|current| (node, current)))
                .flat_map(|(node, current)| {
                    current.provides.iter().map(move |member| (node, member))
                })
                .filter(|(_, member)| same_guid(&member.guid, &incoming.guid));
            if !providers.next().is_some_and(|(node, member)| {
                node.id == owner && member.member_key.as_deref() == Some(&key)
            }) || providers.next().is_some()
            {
                return Err(block(InstallBlock::PluginMismatch));
            }
            self.verify_member(incoming, &physical).map_err(block)?;
            None
        };
        let parent = Path::new(path)
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(|| block(InstallBlock::Unverified))?;
        self.ensure_loose_path_unclaimed(
            &physical,
            Some(parent),
            &registry,
            Some(AllowedClaim::Scanned(owner)),
            true,
            Some(owner),
        )
        .map_err(block)?;
        Ok(LooseDllClaim {
            path: physical,
            fingerprint,
            library,
        })
    }
}

pub(super) fn is_readable_library(path: &Path) -> std::io::Result<bool> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(mods::MAX_DLL_BYTES + 1)
        .read_to_end(&mut bytes)?;
    // A read or parse failure must never be interpreted as a dependency.
    if bytes.len() as u64 > mods::MAX_DLL_BYTES
        || !crate::file_metadata::has_complete_pe_dll(&bytes)
    {
        return Ok(false);
    }
    let content = String::from_utf8_lossy(&bytes);
    Ok(!content.contains("BepInPlugin") && !content.contains("BaseUnityPlugin"))
}

use crate::file_metadata::FileIdentity;
use crate::mod_changes::evaluate::same_guid;
use crate::mod_changes::session::Payload;
use crate::models::{DllRole, ModRepositoryBinding, ModRepositoryConfig};
use std::io::{ErrorKind, Read};

mod claims;
mod endpoints;
mod installed_successor;
mod loose_files;
mod manifest_replacement;
mod missing_install;
mod retirements;
mod search;
mod source_switch;
pub(in crate::mod_changes) use claims::ReleaseTargetClaims;
pub(in crate::mod_changes) use endpoints::verify_missing_dll_variant;
use loose_files::{AllowedClaim, FileReplacement};
pub(in crate::mod_changes) use search::LooseReleaseSearch;
pub(in crate::mod_changes) use source_switch::{regional_release_source, related_release_source};

struct ReleaseCore<'repo, 'payload> {
    repo: &'repo ModRepositoryConfig,
    binding: &'payload ModRepositoryBinding,
    key: &'payload str,
    path: &'payload str,
}

impl ReleaseCore<'_, '_> {
    fn matches_prior_binding(&self, previous: &ModRepositoryBinding) -> bool {
        previous.is_valid()
            && previous.matches_repository(self.repo)
            && previous.channel == self.binding.channel
    }
}

enum PackageProof<'a> {
    Residue {
        legacy_diylevel_core: Option<&'a str>,
    },
    /// Same installed and verified incoming core, at the exact same path.
    Replacement { identical_only: bool },
}

struct PackageScope<'a> {
    directory: &'a str,
    primary_key: &'a str,
    proof: PackageProof<'a>,
}

struct ScopeFailure {
    block: InstallBlock,
    primary: Option<String>,
}

impl ScopeFailure {
    fn at_primary(block: InstallBlock, primary: String) -> Self {
        Self {
            block,
            primary: Some(primary),
        }
    }

    fn report(&self, owner: &str, overlap: &str) -> String {
        self.block
            .report(owner, self.primary.as_deref().unwrap_or(overlap))
    }
}

impl From<InstallBlock> for ScopeFailure {
    fn from(block: InstallBlock) -> Self {
        Self {
            block,
            primary: None,
        }
    }
}

impl PackageScope<'_> {
    fn is_private(&self) -> bool {
        inventory::key(self.directory) != inventory::key(mods::file_state::PLUGINS_DIR)
    }

    fn file_replacement(
        &self,
        payload: &Payload,
        source: &str,
        key: &str,
        physical: &str,
        before: &Fingerprint,
        own: bool,
    ) -> Result<FileReplacement, InstallBlock> {
        let digest = payload
            .release_files
            .as_ref()
            .and_then(|files| files.get(&path_key(Path::new(source))))
            .ok_or(InstallBlock::NeedsVerifiedRelease)?;
        let changed = !before.same_content(digest);
        if !own
            && matches!(
                self.proof,
                PackageProof::Replacement {
                    identical_only: false
                }
            )
            && payload.downloaded
            && key != self.primary_key
            && payload.member_roles.get(key) == Some(&DllRole::Dependency)
            && matches!(before, Fingerprint::File { .. })
            && mods::canonical_dll_name(source) == mods::canonical_dll_name(physical)
            && (self.is_private() && within(physical, self.directory)
                || Path::new(physical)
                    .parent()
                    .and_then(Path::to_str)
                    .is_some_and(|dir| {
                        [mods::file_state::PLUGINS_DIR, "BepInEx/patchers"]
                            .iter()
                            .any(|root| inventory::key(dir) == inventory::key(root))
                    }))
        {
            return Ok(if changed {
                FileReplacement::BackupCompanion
            } else {
                FileReplacement::IdenticalCompanion
            });
        }
        if !self.is_private() {
            return Err(InstallBlock::Unverified);
        }
        if !within(physical, self.directory) {
            return Err(InstallBlock::OutsidePackage);
        }
        match self.proof {
            PackageProof::Replacement {
                identical_only: true,
            } if changed => Err(InstallBlock::ResidueDiffers),
            PackageProof::Replacement { .. } => Ok(if changed {
                FileReplacement::VerifiedSource
            } else {
                FileReplacement::Identical
            }),
            PackageProof::Residue { .. } if key != self.primary_key && !changed && !own => {
                Ok(FileReplacement::Identical)
            }
            PackageProof::Residue {
                legacy_diylevel_core,
            } if changed
                && matches!(before, Fingerprint::File { .. })
                && matches!(digest, Fingerprint::File { .. }) =>
            {
                if own || !payload.downloaded {
                    return Err(InstallBlock::ResidueDiffers);
                }
                if !mods::file_state::is_mod_file(Path::new(source)) {
                    Ok(FileReplacement::UnverifiedSource)
                } else if payload.member_roles.get(key) == Some(&DllRole::Dependency)
                    && legacy_diylevel_core.is_some_and(|core| {
                        mods::legacy_diylevel_stub(core, &mods::canonical_dll_name(physical))
                    })
                {
                    Ok(FileReplacement::BackupConflict)
                } else {
                    Err(InstallBlock::ResidueDiffers)
                }
            }
            PackageProof::Residue { .. } => Err(InstallBlock::Unverified),
        }
    }
}

impl Builder<'_> {
    fn registered_map_plugins(
        &self,
    ) -> Result<Vec<crate::level_sets::RegisteredLevelSetPlugin>, String> {
        crate::level_sets::checked_registered_plugins(&self.roots.data_root.join("manifests"), true)
    }

    pub(super) fn ensure_physically_unclaimed<'a>(
        &self,
        relative: &str,
        real_path: &Path,
        claims: impl Iterator<Item = (&'a str, InstallBlock, Option<&'a records::InstallRecord>)>,
        requester: Option<&str>,
    ) -> Result<(), InstallBlock> {
        for map in &self.protected_maps {
            let map_root = game(map)
                .resolve(&self.roots)
                .and_then(|path| crate::game::resolve_existing_ancestor(&path))
                .map_err(|_| InstallBlock::Unverified)?;
            if real_path.starts_with(map_root) {
                return Err(InstallBlock::MapProtected);
            }
        }
        let target = FileIdentity::capture(real_path)
            .map_err(|_| InstallBlock::Unreadable)?
            .ok_or(InstallBlock::Unreadable)?;
        let target_file = fs::File::open(real_path).map_err(|_| InstallBlock::Unreadable)?;
        if !has_single_link(&target_file) {
            return Err(InstallBlock::AliasesOrLink);
        }
        // Short names and Unicode aliases resolve to the same full native file identity.
        let ensure_other_file = |claim: &str, reason: InstallBlock| {
            let path = game(claim)
                .resolve(&self.roots)
                .map_err(|_| InstallBlock::Unverified)?;
            match FileIdentity::capture(&path) {
                Ok(Some(identity)) if target == identity => Err(reason),
                Ok(Some(_)) | Ok(None) => Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(_) => Err(InstallBlock::Unverified),
            }
        };
        let relative = mods::canonical_dll_name(relative);
        let key = path_key(Path::new(&relative));
        for (claim, reason, record) in claims {
            let diagnose = |reason| {
                if let (Some(requester), Some(record)) = (requester, record) {
                    self.diagnose_record_claim(
                        requester,
                        &relative,
                        Some(claim),
                        reason,
                        std::iter::once(record),
                    );
                }
            };
            let canonical = mods::canonical_dll_name(claim);
            if path_key(Path::new(&canonical)) == key {
                // A case-folded collision can also protect a distinct file on
                // a case-sensitive volume. Don't name an unconfirmed owner.
                return Err(if inventory::key(&canonical) == inventory::key(&relative) {
                    diagnose("record_claim_matches_requested_path");
                    reason
                } else {
                    diagnose("portable_path_collision_with_record");
                    InstallBlock::AliasesOrLink
                });
            }
            let ensure = |path: &str| {
                ensure_other_file(path, reason).inspect_err(|error| {
                    if let (Some(requester), Some(record)) = (requester, record) {
                        log::warn!(
                            "安装清单物理归属核对失败 op={}：申请者={:?}，清单={:?}，目标={:?}，检查的清单文件状态路径={:?}，结果={error:?}",
                            self.session.operation_id(), crate::file_check::log_field(requester),
                            crate::file_check::log_field(&record.relative), crate::file_check::log_field(&relative),
                            crate::file_check::log_field(path),
                        );
                    }
                    diagnose(if matches!(error, InstallBlock::InstallRecord) {
                        "record_claim_resolves_to_same_file"
                    } else {
                        "record_claim_could_not_be_verified"
                    });
                })
            };
            ensure(claim)?;
            if canonical.to_ascii_lowercase().ends_with(".dll") {
                let other = if canonical == claim {
                    mods::disabled_dll_file(&canonical)
                } else {
                    canonical
                };
                ensure(&other)?;
            }
        }
        Ok(())
    }

    fn release_repository<'a>(
        &self,
        payload: &'a Payload,
    ) -> Result<(&ModRepositoryConfig, &'a ModRepositoryBinding), InstallBlock> {
        let unknown = InstallBlock::Unverified;
        let manifest = payload.manifest.as_ref().ok_or(unknown)?;
        let binding = manifest.repository_binding.as_ref().ok_or(unknown)?;
        let repo = self
            .session
            .trusted
            .config
            .repositories
            .iter()
            .find(|repo| Some(&repo.id) == payload.candidate.source_id.as_ref())
            .ok_or(unknown)?;
        if manifest.repository_id != repo.id
            || !binding.is_valid()
            || !binding.matches_repository(repo)
            || Some(&binding.tag) != payload.candidate.tag.as_ref()
        {
            return Err(unknown);
        }
        Ok((repo, binding))
    }

    fn release_core<'a>(&self, payload: &'a Payload) -> Result<ReleaseCore<'_, 'a>, InstallBlock> {
        let unknown = InstallBlock::Unverified;
        let (repo, binding) = self.release_repository(payload)?;
        let (key, path) = Self::primary_dll(payload, &repo.plugin_guid).ok_or(unknown)?;
        Ok(ReleaseCore {
            repo,
            binding,
            key,
            path,
        })
    }

    fn primary_dll<'a>(payload: &'a Payload, guid: &str) -> Option<(&'a str, &'a str)> {
        if guid.trim().is_empty() {
            return None;
        }
        let mut incoming = payload
            .candidate
            .provides
            .iter()
            .filter(|member| same_guid(&member.guid, guid));
        let key = incoming.next()?.member_key.as_deref()?;
        if incoming.next().is_some() {
            return None;
        }
        let path = payload
            .files
            .iter()
            .find(|path| inventory::key(&mods::canonical_dll_name(path)) == key)?;
        Some((key, path))
    }

    fn package_scope<'a>(
        &self,
        owner: &str,
        payload: &'a Payload,
    ) -> Result<PackageScope<'a>, ScopeFailure> {
        let unknown = InstallBlock::Unverified;
        // A tag or preview origin alone doesn't prove ZIP contents.
        payload
            .release_files
            .as_ref()
            .ok_or(InstallBlock::NeedsVerifiedRelease)?;
        let manifest = payload.manifest.as_ref().ok_or(unknown)?;
        let core = self.release_core(payload)?;
        let primary_key = core.key;
        let guid = core.repo.plugin_guid.trim();
        let directory = Path::new(core.path)
            .parent()
            .and_then(Path::to_str)
            .ok_or(unknown)?;
        let plugins = mods::file_state::PLUGINS_DIR;
        if !within(directory, plugins) {
            return Err(unknown.into());
        }

        let old = self.session.trusted.files.get(owner).ok_or(unknown)?;
        let mut installed = self
            .session
            .trusted
            .inventory
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Mod)
            .flat_map(|node| {
                node.current
                    .iter()
                    .flat_map(move |c| c.provides.iter().map(move |m| (node, c, m)))
            })
            .filter(|(_, _, member)| same_guid(&member.guid, guid));
        let Some((installed_node, candidate, installed_core)) = installed.next() else {
            if inventory::key(directory) == inventory::key(plugins) {
                return Err(unknown.into());
            }
            let legacy_diylevel_core = (payload.downloaded
                && same_guid(guid, mods::plugin_target::DIYLEVEL_GUID)
                && path_key(Path::new(directory))
                    == path_key(Path::new(crate::framework::DIYLEVEL_DIR))
                && self
                    .live_endpoint(&mods::canonical_dll_name(core.path), true)
                    .is_ok_and(|live| live.is_none()))
            .then_some(core.path);
            return old
                .manifests
                .is_empty()
                .then_some(PackageScope {
                    directory,
                    primary_key,
                    proof: PackageProof::Residue {
                        legacy_diylevel_core,
                    },
                })
                .ok_or_else(|| unknown.into());
        };
        let proven_mirror = self
            .session
            .trusted
            .duplicate_releases
            .unrecorded_source_switch(owner, &payload.candidate.id)
            .is_some_and(|previous| previous.member_key == primary_key && old.manifests.is_empty());
        if installed.next().is_some()
            || installed_node.id != owner
            || !installed_node.mutable
            || (candidate.source_id.as_ref() != Some(&core.repo.id) && !proven_mirror)
            || installed_core.member_key.as_deref() != Some(primary_key)
            || old.manifests.len() > 1
            || old.manifests.iter().any(|previous| {
                previous.repository_id != manifest.repository_id
                    || previous
                        .repository_binding
                        .as_ref()
                        .is_some_and(|previous_binding| {
                            !core.matches_prior_binding(previous_binding)
                        })
            })
        {
            return Err(unknown.into());
        }
        let physical = self.physical(owner, primary_key).map_err(|_| unknown)?;
        self.ensure_owner(&physical, owner).map_err(|_| unknown)?;
        let live = game(&physical).resolve(&self.roots).map_err(|_| unknown)?;
        // The original on-disk path must be the same physical file that the
        // selected Release would replace; normalized keys alone are not proof.
        let canonical = mods::canonical_dll_name(core.path);
        let requested = if physical.to_ascii_lowercase().ends_with(".dll.disabled") {
            mods::disabled_dll_file(&canonical)
        } else {
            canonical
        };
        let resolve = |name: &str| {
            let path = game(name).resolve(&self.roots).map_err(|_| unknown)?;
            fs::canonicalize(path).map_err(|_| unknown)
        };
        let handle = fs::File::open(&live).map_err(|_| unknown)?;
        if !has_single_link(&handle) {
            return Err(ScopeFailure::at_primary(
                InstallBlock::AliasesOrLink,
                physical,
            ));
        }
        if resolve(&requested)? != fs::canonicalize(&live).map_err(|_| unknown)? {
            return Err(unknown.into());
        }
        let found = mods::read_dll_details(&live, &physical)
            .guid
            .ok_or(unknown)?;
        if !found.eq_ignore_ascii_case(guid) {
            let block = if found.trim().is_empty() || same_guid(&found, guid) {
                unknown
            } else {
                InstallBlock::PluginMismatch
            };
            return Err(ScopeFailure::at_primary(block, physical));
        }
        Ok(PackageScope {
            directory,
            primary_key,
            proof: PackageProof::Replacement {
                identical_only: proven_mirror,
            },
        })
    }
}
