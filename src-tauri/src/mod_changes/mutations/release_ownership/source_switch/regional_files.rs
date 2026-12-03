use super::super::manifest_replacement::RecordedEndpoint;
use super::*;
use crate::file_metadata::FileIdentity;

pub(super) struct FileTakeover {
    pub(super) replaced: BTreeMap<String, RecordStamp>,
    pub(super) preserved: BTreeMap<String, RecordStamp>,
}

pub(super) fn prove(
    owner: &str,
    payload: &Payload,
    endpoints: &[RecordedEndpoint],
    previous: &BTreeSet<String>,
    incoming: &BTreeMap<String, &str>,
    same_release: bool,
) -> Result<FileTakeover, String> {
    let mut seen = BTreeSet::new();
    let mut live = BTreeMap::new();
    for endpoint in endpoints.iter().filter(|endpoint| !endpoint.missing) {
        let relative = &endpoint.relative;
        let logical = mods::canonical_dll_name(relative);
        if !previous.contains(&logical) {
            return Err(InstallBlock::Unverified.report(owner, relative));
        }
        if !seen.insert(logical.clone()) {
            return Err(InstallBlock::report_both_states(
                owner,
                &logical,
                &mods::disabled_dll_file(&logical),
            ));
        }
        let changed = || InstallBlock::VerificationChanged.report(owner, relative);
        let identity = FileIdentity::capture(&endpoint.path)
            .ok()
            .flatten()
            .ok_or_else(changed)?;
        let fingerprint = Fingerprint::capture(&endpoint.path)?;
        if !matches!(fingerprint, Fingerprint::File { .. })
            || FileIdentity::capture(&endpoint.path)
                .ok()
                .flatten()
                .as_ref()
                != Some(&identity)
        {
            return Err(changed());
        }
        live.insert(
            relative.clone(),
            RecordStamp {
                fingerprint,
                identity,
            },
        );
    }

    let mut identical =
        same_release && live.len() == previous.len() && previous.iter().eq(incoming.keys());
    if identical {
        for (relative, stamp) in &live {
            let source = incoming[&mods::canonical_dll_name(relative)];
            let staged = match payload.release_files.as_ref() {
                Some(files) => files
                    .get(&path_key(Path::new(source)))
                    .ok_or("modChanges.payloadChanged")?
                    .clone(),
                None => Fingerprint::capture(&payload.stage_root.join(source))?,
            };
            if !matches!((&stamp.fingerprint, &staged),
                (Fingerprint::File { size, sha256, .. }, Fingerprint::File { size: expected_size, sha256: expected_hash, .. })
                    if size == expected_size && sha256 == expected_hash)
            {
                identical = false;
                break;
            }
        }
    }
    Ok(if identical {
        FileTakeover {
            replaced: BTreeMap::new(),
            preserved: live,
        }
    } else {
        FileTakeover {
            replaced: live,
            preserved: BTreeMap::new(),
        }
    })
}
