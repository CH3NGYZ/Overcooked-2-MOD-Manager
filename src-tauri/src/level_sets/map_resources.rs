use super::LevelSetPluginOwner;
use crate::mod_changes::{
    mutations::{InstallBlock, InstallRecords},
    transaction::{
        self, FileChange, Fingerprint, Mutation, RootKind, StagedFile, TransactionPath,
        TransactionRoots,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::Path,
};

const REGISTRY: &str = "manifests/level-set-resources.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MapResource {
    pub path: String,
    pub owner: LevelSetPluginOwner,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unityfs_sha256: Option<String>,
}

impl MapResource {
    pub(crate) fn capture(
        path: String,
        owner: LevelSetPluginOwner,
        source: &StagedFile,
    ) -> Result<Self, String> {
        let Fingerprint::File { sha256, .. } = &source.fingerprint else {
            return Err(InstallBlock::Unrecognized.report("map-resource", &path));
        };
        let resource = Self {
            path,
            owner,
            sha256: sha256.clone(),
            unityfs_sha256: bundle_digest(source)?,
        };
        resource.validate()?;
        Ok(resource)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        transaction::validate_relative(&self.path)?;
        let path = Path::new(&self.path);
        let valid_digest = |digest: &str| {
            digest.len() == 64 && digest.bytes().all(|digit| digit.is_ascii_hexdigit())
        };
        if self.owner.name.trim().is_empty()
            || crate::mods::file_state::is_mod_file(path)
            || path.ancestors().skip(1).any(transaction::is_map_tree_path)
            || !valid_digest(&self.sha256)
            || self
                .unityfs_sha256
                .as_deref()
                .is_some_and(|digest| !valid_digest(digest))
        {
            return Err(InstallBlock::Unrecognized.report("map-resource", &self.path));
        }
        Ok(())
    }

    pub(crate) fn check_available(&self, records: &InstallRecords) -> Result<(), String> {
        let path = crate::mods::manifest_dll_key(&self.path);
        if records.claimed_files().any(|(other, _)| {
            let other = crate::mods::manifest_dll_key(other);
            path == other
                || path
                    .strip_prefix(&other)
                    .is_some_and(|rest| rest.starts_with('/'))
                || other
                    .strip_prefix(&path)
                    .is_some_and(|rest| rest.starts_with('/'))
        }) {
            return Err(InstallBlock::PathCollision.report("map-resource", &self.path));
        }
        Ok(())
    }

    pub(crate) fn matches(&self, source: &StagedFile) -> Result<bool, String> {
        let Fingerprint::File { sha256, .. } = &source.fingerprint else {
            return Ok(false);
        };
        Ok(self.sha256 == *sha256
            || (self.unityfs_sha256.is_some() && self.unityfs_sha256 == bundle_digest(source)?))
    }

    pub(crate) fn current(&self, roots: &TransactionRoots) -> Result<Option<StagedFile>, String> {
        let path = self.target().resolve(roots)?;
        let fingerprint = Fingerprint::capture(&path)?;
        if !matches!(fingerprint, Fingerprint::File { .. }) {
            return Ok(None);
        }
        let file = File::open(&path).map_err(|error| error.to_string())?;
        if !transaction::has_single_link(&file) {
            return Ok(None);
        }
        drop(file);
        let source = StagedFile { path, fingerprint };
        Ok(self.matches(&source)?.then_some(source))
    }

    pub(crate) fn target(&self) -> TransactionPath {
        TransactionPath {
            root: RootKind::Game,
            relative: self.path.clone(),
        }
    }
}

fn bundle_digest(source: &StagedFile) -> Result<Option<String>, String> {
    let Fingerprint::File { size, sha256, .. } = &source.fingerprint else {
        return Ok(None);
    };
    let maximum = super::recompress::MAX_BUNDLE_BYTES;
    if *size < 8 || *size > maximum {
        return Ok(None);
    }
    let mut file = File::open(&source.path).map_err(|error| error.to_string())?;
    let mut header = [0; 8];
    file.read_exact(&mut header)
        .map_err(|error| error.to_string())?;
    if &header != b"UnityFS\0" {
        return Ok(None);
    }
    let mut bytes = header.to_vec();
    file.take(maximum - 7)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 != *size || format!("{:x}", Sha256::digest(&bytes)) != *sha256 {
        return Err(InstallBlock::VerificationChanged
            .report("map-resource", &source.path.to_string_lossy()));
    }
    Ok(crate::asset_bundle::recompress::content_digest(&bytes)
        .ok()
        .map(|digest| format!("{:x}", sha2::digest::Output::<Sha256>::from(digest))))
}

pub(crate) struct MapResources {
    pub entries: Vec<MapResource>,
    game: String,
    other_games: BTreeMap<String, Vec<MapResource>>,
    expected: Fingerprint,
}

impl MapResources {
    pub(crate) fn read(roots: &TransactionRoots) -> Result<Self, String> {
        let game = fs::canonicalize(&roots.game_root).map_err(|error| error.to_string())?;
        let game = game.to_str().ok_or("archive.pathEscape")?.to_owned();
        let target = registry_target().resolve(roots)?;
        let expected = Fingerprint::capture(&target)?;
        let unreadable = || InstallBlock::MapRecordsUnreadable.report("map-resource", REGISTRY);
        let mut registry: BTreeMap<String, Vec<MapResource>> = match &expected {
            Fingerprint::Missing => BTreeMap::new(),
            Fingerprint::File { size, sha256, .. } => {
                let bytes = fs::read(&target).map_err(|_| unreadable())?;
                if bytes.len() as u64 != *size || format!("{:x}", Sha256::digest(&bytes)) != *sha256
                {
                    return Err(unreadable());
                }
                serde_json::from_slice(&bytes).map_err(|_| unreadable())?
            }
            _ => return Err(unreadable()),
        };
        let entries = registry.remove(&game).unwrap_or_default();
        validate_entries(&entries)?;
        Ok(Self {
            entries,
            game,
            other_games: registry,
            expected,
        })
    }

    pub(crate) fn mutation(mut self, staging: &Path) -> Result<Mutation, String> {
        validate_entries(&self.entries)?;
        if !self.entries.is_empty() {
            self.entries
                .sort_by(|left, right| left.path.cmp(&right.path));
            self.other_games.insert(self.game, self.entries);
        }
        let staged = staging.join(format!("map-resources-{}.json", uuid::Uuid::new_v4()));
        let bytes =
            serde_json::to_vec_pretty(&self.other_games).map_err(|error| error.to_string())?;
        fs::write(&staged, bytes).map_err(|error| error.to_string())?;
        Ok(Mutation::File(FileChange {
            target: registry_target(),
            source: Some(StagedFile::capture(staged)?),
            expected: self.expected,
            require_single_link: true,
        }))
    }
}

fn validate_entries(entries: &[MapResource]) -> Result<(), String> {
    let mut keys = BTreeSet::new();
    for entry in entries {
        entry.validate()?;
        if !keys.insert(transaction::path_key(Path::new(&entry.path))) {
            return Err(InstallBlock::PathCollision.report("map-resource", &entry.path));
        }
    }
    Ok(())
}

fn registry_target() -> TransactionPath {
    TransactionPath {
        root: RootKind::Data,
        relative: REGISTRY.into(),
    }
}
