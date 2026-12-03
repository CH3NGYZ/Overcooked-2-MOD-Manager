//! Reject Release contents that cannot justify retiring proven duplicates.
use super::*;

fn assert_replacement_payload_rejected(version: &str, extra_guid: Option<&str>) {
    use crate::mod_preview::staging::{ORIGIN_FILE, PreviewOriginRecord, preview_root};
    use std::io::Write;

    const ASSET: &str = "FastInit.zip";
    let retired_guid = extra_guid.unwrap_or(GUID);
    let f = fastinit_release_fixture(ASSET, retired_guid, retired_guid, retired_guid);
    let before = game_and_manifest_bytes(&f);
    let plan = planning::create(&f.state, request(FASTINIT, Some(TARGET), true)).unwrap();
    let session = take(&f, &plan);
    let candidate = session
        .solved
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.id == NODE)
        .and_then(|node| node.current.as_ref())
        .unwrap();
    let preview_id = uuid::Uuid::new_v4().to_string();
    let path = preview_root(&f.state).join(&preview_id);
    fs::create_dir_all(&path).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(path.join(ASSET)).unwrap());
    let members = std::iter::once(("FastInit.dll", GUID, version))
        .chain(extra_guid.map(|guid| ("LegacyFastInit.dll", guid, "1.3")));
    for (file, guid, installed_version) in members {
        zip.start_file(file, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&mods::plugin_blob(guid, FASTINIT, installed_version))
            .unwrap();
    }
    zip.finish().unwrap();
    write(
        &path.join(ORIGIN_FILE),
        &serde_json::to_vec(&PreviewOriginRecord {
            repository_id: FASTINIT.into(),
            release_tag: TARGET.into(),
            prerelease: false,
        })
        .unwrap(),
    );
    let result = crate::mod_changes::payload::from_preview(
        &f.state,
        &session.trusted,
        &preview_id,
        NODE,
        candidate,
        None,
        None,
        &session.staging.join("bad-payload"),
    );
    assert_eq!(
        result.err().as_deref(),
        Some("modChanges.duplicateReleasePayload"),
        "asset must not authorize retirement: version={version}, extra_guid={extra_guid:?}"
    );
    assert_eq!(game_and_manifest_bytes(&f), before);
}

#[test]
fn newer_release_tag_does_not_authorize_retirement_when_actual_dll_is_older() {
    assert_replacement_payload_rejected("1.9.4", None);
}

#[test]
fn release_payload_requires_a_unique_core_dll() {
    assert_replacement_payload_rejected("1.9.6", Some(GUID));
}

#[test]
#[cfg(windows)]
fn release_payload_cannot_reintroduce_a_retired_guid_as_a_second_dll() {
    assert_replacement_payload_rejected("1.9.6", Some(OLD_GUID));
}

const DOWNGRADE: &str = "v1.3.5";
const SAME_VERSION: &str = "v1.9.5";
const RELEASE_ASSET: &str = "FastInit.zip";

fn exact_release_fixture(
    tag: &str,
    version: &str,
    with_digest: bool,
    older_guid: &str,
) -> (Fixture, Vec<u8>) {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let f = fastinit_release_fixture(RELEASE_ASSET, GUID, older_guid, GUID);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("FastInit.dll", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&mods::plugin_blob(GUID, FASTINIT, version))
        .unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let mut config = f.state.config.load_or_default();
    let repo = config
        .repositories
        .iter_mut()
        .find(|repo| repo.id == FASTINIT)
        .unwrap();
    let mut release = repo.cached_releases[0].clone();
    release.tag_name = tag.into();
    release.version = Some(tag.trim_start_matches('v').into());
    release.assets[0].size = bytes.len() as u64;
    release.assets[0].digest = with_digest.then(|| format!("sha256:{:x}", Sha256::digest(&bytes)));
    repo.cached_releases
        .retain(|candidate| candidate.tag_name != tag);
    repo.cached_releases.push(release);
    f.state.config.save(&config).unwrap();
    (f, bytes)
}

fn verify_exact_release(
    f: &Fixture,
    session: &mut PlanSession,
    tag: &str,
    bytes: &[u8],
) -> Result<(), String> {
    use crate::mod_preview::staging::{ORIGIN_FILE, PreviewOriginRecord, preview_root};

    let candidate = session
        .solved
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.id == NODE)
        .and_then(|node| node.current.as_ref())
        .unwrap();
    let preview_id = uuid::Uuid::new_v4().to_string();
    let path = preview_root(&f.state).join(&preview_id);
    write(&path.join(RELEASE_ASSET), bytes);
    write(
        &path.join(ORIGIN_FILE),
        &serde_json::to_vec(&PreviewOriginRecord {
            repository_id: FASTINIT.into(),
            release_tag: tag.into(),
            prerelease: false,
        })
        .unwrap(),
    );
    let payload = crate::mod_changes::payload::from_preview(
        &f.state,
        &session.trusted,
        &preview_id,
        NODE,
        candidate,
        Some(RELEASE_ASSET),
        None,
        &session.staging.join("exact-release"),
    )?;
    let node = session
        .trusted
        .inventory
        .nodes
        .iter_mut()
        .find(|node| node.id == NODE)
        .unwrap();
    *node
        .candidates
        .iter_mut()
        .find(|entry| entry.id == candidate.id)
        .unwrap() = payload.candidate.clone();
    session.payloads.insert(NODE.into(), payload);
    Ok(())
}

#[test]
fn exact_zip_recycles_proven_same_guid_copies_only_after_confirmation() {
    for tag in [TARGET, SAME_VERSION, DOWNGRADE] {
        let (f, bytes) = exact_release_fixture(tag, tag.trim_start_matches('v'), true, GUID);
        assert_exact_release_retirement(&f, tag, &bytes, &[]);
    }
    let (f, bytes) = exact_release_fixture(TARGET, "1.9.6", false, GUID);
    assert_exact_release_retirement(&f, TARGET, &bytes, &[]);
}

#[test]
fn exact_zip_only_recycles_legacy_resources_when_the_whole_claim_is_proven() {
    const LEGACY: &str = "FastInit-legacy-enabled";
    const RESOURCE: &str = "BepInEx/plugins/FastInit-1.3/cache.dat";
    const MISSING: &str = "BepInEx/plugins/FastInit-1.3/missing.dat";
    const UNRELATED: &str = "BepInEx/plugins/FastInit-1.3/user.dat";
    for (missing_claim, shared_claim) in [(false, false), (true, false), (false, true)] {
        let (f, bytes) = exact_release_fixture(TARGET, "1.9.6", true, GUID);
        write(&f.game.join(RESOURCE), b"exclusive legacy resource");
        write(&f.game.join(UNRELATED), b"user's independent file");
        let manifests = f.state.config.manifests_dir();
        let mut legacy = archive::read_manifest(&manifests, LEGACY).unwrap();
        legacy.files.push(RESOURCE.into());
        if missing_claim {
            legacy.files.push(MISSING.into());
        }
        archive::write_manifest(&manifests, &legacy).unwrap();
        if shared_claim {
            let mut other = archive::read_manifest(&manifests, DEPENDENT).unwrap();
            other.files.push(RESOURCE.into());
            archive::write_manifest(&manifests, &other).unwrap();
        }

        let expected_resources: &[&str] = if missing_claim || shared_claim {
            &[]
        } else {
            &[RESOURCE]
        };
        assert_exact_release_retirement(&f, TARGET, &bytes, expected_resources);
        if missing_claim || shared_claim {
            assert_eq!(
                fs::read(f.game.join(RESOURCE)).unwrap(),
                b"exclusive legacy resource"
            );
        } else {
            assert!(!f.game.join(RESOURCE).exists());
        }
        assert!(!f.game.join(MISSING).exists());
        assert_eq!(
            fs::read(f.game.join(UNRELATED)).unwrap(),
            b"user's independent file"
        );
    }
}

fn assert_exact_release_retirement(f: &Fixture, tag: &str, bytes: &[u8], resources: &[&str]) {
    let before = game_and_manifest_bytes(f);
    let plan = planning::create(&f.state, request(FASTINIT, Some(tag), true)).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let mut session = take(f, &plan);
    verify_exact_release(f, &mut session, tag, bytes).unwrap();
    planning::resolve(&f.state, &mut session).unwrap();
    preparation::finish(&f.state, &mut session).unwrap();
    assert_eq!(game_and_manifest_bytes(f), before);
    let retired = &session.plan.retired_mod_copies[NODE];
    let old_paths = [CURRENT, OLDER, DISABLED_OLDER];
    assert_eq!(retired.len(), old_paths.len());
    let expected_recycle = old_paths
        .iter()
        .chain(resources)
        .map(|path| (inventory::key(path), fs::read(f.game.join(path)).unwrap()))
        .collect::<BTreeMap<_, _>>();
    assert!(retired.iter().all(|copy| copy.recycle
        && !copy.identities.is_empty()
        && expected_recycle.contains_key(&inventory::key(&copy.dll_file))));
    let recycle_root = f.state.config.mod_recycle_bin_dir();
    assert!(
        crate::recycle_bin::verified_payload_records(&recycle_root, &f.game, |_| true)
            .unwrap()
            .is_empty()
    );
    session.plan.prepared = true;
    super::super::super::execution::commit(&f.state, &mut session, |_| {}).unwrap();
    for path in [OLDER, DISABLED_OLDER] {
        assert!(!f.game.join(path).exists());
    }
    assert_eq!(
        fs::read(f.game.join(CURRENT)).unwrap(),
        mods::plugin_blob(GUID, FASTINIT, tag.trim_start_matches('v'))
    );
    let recycled = crate::recycle_bin::verified_payload_records(&recycle_root, &f.game, |_| true)
        .unwrap()
        .into_iter()
        .flat_map(|record| record.files)
        .map(|file| (inventory::key(&file.relative), fs::read(file.path).unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(recycled.len(), old_paths.len() + resources.len());
    assert_eq!(
        recycled.into_iter().collect::<BTreeMap<_, _>>(),
        expected_recycle
    );
    let manifests = f.state.config.manifests_dir();
    let installed = archive::read_manifest(&manifests, FASTINIT).unwrap();
    assert_eq!(installed.release_tag, tag);
    assert_eq!(installed.files, [CURRENT]);
    let config = f.state.config.load().unwrap();
    let repo = config
        .repositories
        .iter()
        .find(|repo| repo.id == FASTINIT)
        .unwrap();
    assert_eq!(
        installed.repository_binding,
        ModRepositoryBinding::from_release(repo, tag)
    );
    assert_eq!(
        installed.installed_dll_versions,
        BTreeMap::from([(
            mods::manifest_dll_key(CURRENT),
            tag.trim_start_matches('v').into(),
        )])
    );
    for manifest in ["FastInit-legacy-enabled", "FastInit-legacy-disabled"] {
        assert!(!manifests.join(format!("{manifest}.toml")).exists());
    }
}

#[test]
fn exact_downgrade_rejects_unverified_zip_and_mismatched_core_version() {
    for (version, with_digest) in [("1.3.5", false), ("1.3.4", true), ("2.0.0", false)] {
        let (f, bytes) = exact_release_fixture(DOWNGRADE, version, with_digest, GUID);
        let before = game_and_manifest_bytes(&f);
        let plan = planning::create(&f.state, request(FASTINIT, Some(DOWNGRADE), true)).unwrap();
        let mut session = take(&f, &plan);
        assert_eq!(
            verify_exact_release(&f, &mut session, DOWNGRADE, &bytes).unwrap_err(),
            "modChanges.duplicateReleasePayload"
        );
        assert_eq!(game_and_manifest_bytes(&f), before);
    }
}

#[test]
#[cfg(windows)]
fn exact_downgrade_does_not_authorize_retiring_a_historical_guid() {
    let (f, _) = exact_release_fixture(DOWNGRADE, "1.3.5", true, OLD_GUID);
    let before = game_and_manifest_bytes(&f);
    let error = planning::create(&f.state, request(FASTINIT, Some(DOWNGRADE), true))
        .err()
        .unwrap();
    assert!(
        error.starts_with(crate::mod_changes::model::MULTIPLE_INSTALLED_COPIES),
        "{error}"
    );
    assert_eq!(game_and_manifest_bytes(&f), before);
}
