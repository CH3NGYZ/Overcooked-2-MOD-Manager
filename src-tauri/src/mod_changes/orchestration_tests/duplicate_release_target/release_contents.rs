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
const DOWNGRADE_ASSET: &str = "FastInit.zip";

fn downgrade_fixture(version: &str, with_digest: bool, older_guid: &str) -> (Fixture, Vec<u8>) {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let f = fastinit_release_fixture(DOWNGRADE_ASSET, GUID, older_guid, GUID);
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
    release.tag_name = DOWNGRADE.into();
    release.version = Some(DOWNGRADE.trim_start_matches('v').into());
    release.assets[0].size = bytes.len() as u64;
    release.assets[0].digest = with_digest.then(|| format!("sha256:{:x}", Sha256::digest(&bytes)));
    repo.cached_releases.push(release);
    f.state.config.save(&config).unwrap();
    (f, bytes)
}

fn verify_downgrade(f: &Fixture, session: &mut PlanSession, bytes: &[u8]) -> Result<(), String> {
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
    write(&path.join(DOWNGRADE_ASSET), bytes);
    write(
        &path.join(ORIGIN_FILE),
        &serde_json::to_vec(&PreviewOriginRecord {
            repository_id: FASTINIT.into(),
            release_tag: DOWNGRADE.into(),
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
        Some(DOWNGRADE_ASSET),
        None,
        &session.staging.join("downgrade"),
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
fn exact_downgrade_recycles_proven_same_guid_copies_only_after_confirmation() {
    let (f, bytes) = downgrade_fixture("1.3.5", true, GUID);
    let before = game_and_manifest_bytes(&f);
    let plan = planning::create(&f.state, request(FASTINIT, Some(DOWNGRADE), true)).unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let mut session = take(&f, &plan);
    verify_downgrade(&f, &mut session, &bytes).unwrap();
    planning::resolve(&f.state, &mut session).unwrap();
    preparation::finish(&f.state, &mut session).unwrap();
    assert_eq!(game_and_manifest_bytes(&f), before);
    let retired = &session.plan.retired_mod_copies[NODE];
    let old_paths = [CURRENT, OLDER, DISABLED_OLDER];
    assert_eq!(retired.len(), old_paths.len());
    let expected_recycle = old_paths
        .iter()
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
        mods::plugin_blob(GUID, FASTINIT, "1.3.5")
    );
    let recycled = crate::recycle_bin::verified_payload_records(&recycle_root, &f.game, |_| true)
        .unwrap()
        .into_iter()
        .flat_map(|record| record.files)
        .map(|file| (inventory::key(&file.relative), fs::read(file.path).unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(recycled.len(), old_paths.len());
    assert_eq!(
        recycled.into_iter().collect::<BTreeMap<_, _>>(),
        expected_recycle
    );
    let manifests = f.state.config.manifests_dir();
    let installed = archive::read_manifest(&manifests, FASTINIT).unwrap();
    assert_eq!(installed.release_tag, DOWNGRADE);
    assert_eq!(installed.files, [CURRENT]);
    for manifest in ["FastInit-legacy-enabled", "FastInit-legacy-disabled"] {
        assert!(!manifests.join(format!("{manifest}.toml")).exists());
    }
}

#[test]
fn exact_downgrade_rejects_unverified_zip_and_mismatched_core_version() {
    for (version, with_digest) in [("1.3.5", false), ("1.3.4", true)] {
        let (f, bytes) = downgrade_fixture(version, with_digest, GUID);
        let before = game_and_manifest_bytes(&f);
        let plan = planning::create(&f.state, request(FASTINIT, Some(DOWNGRADE), true)).unwrap();
        let mut session = take(&f, &plan);
        assert_eq!(
            verify_downgrade(&f, &mut session, &bytes).unwrap_err(),
            "modChanges.duplicateReleasePayload"
        );
        assert_eq!(game_and_manifest_bytes(&f), before);
    }
}

#[test]
#[cfg(windows)]
fn exact_downgrade_does_not_authorize_retiring_a_historical_guid() {
    let (f, _) = downgrade_fixture("1.3.5", true, OLD_GUID);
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
