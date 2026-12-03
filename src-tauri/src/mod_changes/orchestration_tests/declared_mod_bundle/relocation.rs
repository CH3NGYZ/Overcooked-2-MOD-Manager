use super::super::super::execution;
use super::*;
use std::collections::BTreeSet;

const MOVED_HELPER: &str = "BepInEx/plugins/UserFolder/renamed.dll";
const OTHER_HELPER: &str = "BepInEx/plugins/AnotherFolder/debugCopy.dll";
const UNOWNED_RESOURCE: &str = "BepInEx/plugins/UserFolder/settings.txt";
const OWNED_RESOURCE: &str = "BepInEx/plugins/UserFolder/legacy.dat";
const SHARED_RESOURCE: &str = "BepInEx/plugins/UserFolder/shared.dat";

fn relocated_fixture() -> (Fixture, Vec<u8>) {
    let fixture = setup(true, true, vec![requires(HELPER, "")]);
    let original = mods::plugin_blob(HELPER, "Debug log", "4.1.0");
    fs::remove_file(fixture.game.join(HELPER_DLL)).unwrap();
    write(&fixture.game.join(MOVED_HELPER), &original);
    write(
        &fixture.game.join(CORE_DLL),
        &mods::plugin_blob(CORE, "Loader", "4.1.0"),
    );
    write(&fixture.game.join(UNOWNED_RESOURCE), b"user resource");
    (fixture, original)
}

fn prepare_downgrade(fixture: &Fixture) -> PlanSession {
    let plan = planning::create(&fixture.state, request("Web", Some("v4.0.0"), true)).unwrap();
    assert_atomic_action(&plan, ActionKind::Downgrade);
    let mut session = take(fixture, &plan);
    let verified = payload(fixture, &session, Some(("debugLog.dll", HELPER))).unwrap();
    let web = session
        .trusted
        .inventory
        .nodes
        .iter_mut()
        .find(|node| node.id == NODE)
        .unwrap();
    *web.candidates
        .iter_mut()
        .find(|candidate| candidate.id == verified.candidate.id)
        .unwrap() = verified.candidate.clone();
    session.payloads.insert(NODE.into(), verified);
    planning::resolve(&fixture.state, &mut session).unwrap();
    assert_atomic_action(&session.plan, ActionKind::Downgrade);
    preparation::finish(&fixture.state, &mut session).unwrap();
    session.plan.prepared = true;
    session
}

fn assert_replacement(fixture: &Fixture) {
    assert!(!fixture.game.join(MOVED_HELPER).exists());
    assert_eq!(
        fs::read(fixture.game.join(UNOWNED_RESOURCE)).unwrap(),
        b"user resource"
    );
    let installed = mods::read_dll_details(&fixture.game.join(HELPER_DLL), HELPER_DLL);
    assert_eq!(installed.guid.as_deref(), Some(HELPER));
    assert_eq!(installed.version.as_deref(), Some("4.0.0"));
    let manifest = archive::read_manifest(&fixture.state.config.manifests_dir(), "Web").unwrap();
    assert!(
        manifest
            .files
            .iter()
            .any(|path| inventory::key(path) == inventory::key(HELPER_DLL))
    );
    assert!(
        !manifest
            .files
            .iter()
            .any(|path| inventory::key(path) == inventory::key(MOVED_HELPER))
    );
}

fn recycled_files(fixture: &Fixture) -> BTreeMap<String, Vec<u8>> {
    let records = crate::recycle_bin::verified_payload_records(
        &fixture.state.config.mod_recycle_bin_dir(),
        &fixture.game,
        |_| true,
    )
    .unwrap();
    let mut files = BTreeMap::new();
    for file in records.into_iter().flat_map(|record| record.files) {
        let contents = fs::read(&file.path).unwrap();
        assert!(files.insert(file.relative, contents).is_none());
    }
    files
}

#[test]
fn release_downgrade_recycles_a_relocated_companion_but_preserves_unowned_resources() {
    let (fixture, original) = relocated_fixture();
    let before = Fingerprint::capture(&fixture.game).unwrap();
    let session = prepare_downgrade(&fixture);
    assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before);
    assert!(recycled_files(&fixture).is_empty());
    let id = session.plan.plan_id.clone();
    fixture
        .state
        .mod_changes
        .lock()
        .unwrap()
        .plans
        .insert(id.clone(), session);
    execution::cancel(&fixture.state, &id).unwrap();
    assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before);
    assert!(recycled_files(&fixture).is_empty());
    let mut session = prepare_downgrade(&fixture);
    execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
    assert_replacement(&fixture);
    let files = recycled_files(&fixture);
    assert_eq!(files[MOVED_HELPER], original);
    assert!(!files.contains_key(UNOWNED_RESOURCE));
}

#[test]
fn release_downgrade_recycles_same_guid_copies_across_directories() {
    let (fixture, original) = relocated_fixture();
    let other = mods::plugin_blob(HELPER, "Debug log", "3.8.0");
    write(&fixture.game.join(OTHER_HELPER), &other);
    let unrelated_path = "BepInEx/plugins/Other/debugLog.dll";
    let unrelated = mods::plugin_blob("fixture.not-debug-log", "Unrelated", "4.1.0");
    write(&fixture.game.join(unrelated_path), &unrelated);
    let mut session = prepare_downgrade(&fixture);
    execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
    assert_replacement(&fixture);
    assert!(!fixture.game.join(OTHER_HELPER).exists());
    assert_eq!(
        fs::read(fixture.game.join(unrelated_path)).unwrap(),
        unrelated
    );
    let files = recycled_files(&fixture);
    assert_eq!(files[MOVED_HELPER], original);
    assert_eq!(files[OTHER_HELPER], other);
    assert!(!files.contains_key(unrelated_path));
    assert!(!files.contains_key(UNOWNED_RESOURCE));
}

#[test]
fn release_downgrade_trims_only_the_replaced_dll_from_an_external_manifest() {
    const EXTERNAL: &str = "External";
    const EXTERNAL_GUID: &str = "fixture.external-core";
    const EXTERNAL_DLL: &str = "BepInEx/plugins/UserFolder/External.dll";
    let (fixture, original) = relocated_fixture();
    let unrelated = mods::plugin_blob(EXTERNAL_GUID, "External", "1.0.0");
    write(&fixture.game.join(EXTERNAL_DLL), &unrelated);
    write(&fixture.game.join(OWNED_RESOURCE), b"external resource");
    let repo = repository(EXTERNAL, EXTERNAL_GUID, &[], vec![]);
    let mut previous = archive::new_manifest(
        EXTERNAL,
        "v1.0.0",
        BTreeMap::new(),
        BTreeMap::new(),
        [MOVED_HELPER, EXTERNAL_DLL, OWNED_RESOURCE]
            .map(str::to_owned)
            .into(),
        vec![],
    );
    previous.repository_binding = ModRepositoryBinding::from_release(&repo, "v1.0.0");
    previous.installed_dll_versions = BTreeMap::from([
        (mods::manifest_dll_key(MOVED_HELPER), "4.1.0".into()),
        (mods::manifest_dll_key(EXTERNAL_DLL), "1.0.0".into()),
    ]);
    let mut config = fixture.state.config.load().unwrap();
    config.repositories.push(repo);
    fixture.state.config.save(&config).unwrap();
    let manifests = fixture.state.config.manifests_dir();
    archive::write_manifest(&manifests, &previous).unwrap();
    let mut session = prepare_downgrade(&fixture);
    execution::commit(&fixture.state, &mut session, |_| {}).unwrap();

    assert_replacement(&fixture);
    assert_eq!(
        fs::read(fixture.game.join(EXTERNAL_DLL)).unwrap(),
        unrelated
    );
    assert_eq!(
        fs::read(fixture.game.join(OWNED_RESOURCE)).unwrap(),
        b"external resource"
    );
    let active = archive::read_manifest(&manifests, EXTERNAL).unwrap();
    assert_eq!(active.release_tag, previous.release_tag);
    assert_eq!(active.repository_binding, previous.repository_binding);
    assert_eq!(
        active
            .files
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([EXTERNAL_DLL, OWNED_RESOURCE])
    );
    assert_eq!(
        active.installed_dll_versions,
        BTreeMap::from([(mods::manifest_dll_key(EXTERNAL_DLL), "1.0.0".into())])
    );
    let recycled = recycled_files(&fixture);
    assert_eq!(recycled[MOVED_HELPER], original);
    assert!(!recycled.contains_key(EXTERNAL_DLL));
    assert!(!recycled.contains_key(OWNED_RESOURCE));
}

#[test]
fn release_downgrade_recycles_resources_proven_by_the_old_manifest() {
    assert_managed_relocation(false);
}

#[test]
fn release_downgrade_preserves_resources_claimed_by_another_package() {
    assert_managed_relocation(true);
}

#[test]
fn unsafe_old_resource_entry_does_not_block_dll_recycling() {
    let (fixture, original) = relocated_fixture();
    write(&fixture.game.join(OWNED_RESOURCE), b"old managed resource");
    let config = fixture.state.config.load_or_default();
    let repo = config
        .repositories
        .iter()
        .find(|repo| repo.id == "Web")
        .unwrap();
    let mut previous = archive::new_manifest(
        "Web",
        "v4.1.0",
        BTreeMap::new(),
        BTreeMap::new(),
        [
            CORE_DLL,
            MOVED_HELPER,
            OWNED_RESOURCE,
            "BepInEx/plugins/../outside.asset",
        ]
        .map(str::to_owned)
        .into(),
        vec![],
    );
    previous.repository_binding = ModRepositoryBinding::from_release(repo, "v4.1.0");
    archive::write_manifest(&fixture.state.config.manifests_dir(), &previous).unwrap();
    let mut session = prepare_downgrade(&fixture);
    execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
    assert_replacement(&fixture);
    assert_eq!(
        fs::read(fixture.game.join(OWNED_RESOURCE)).unwrap(),
        b"old managed resource"
    );
    let files = recycled_files(&fixture);
    assert_eq!(files[MOVED_HELPER], original);
    assert!(!files.contains_key(OWNED_RESOURCE));
}

fn assert_managed_relocation(shared_claim: bool) {
    let (fixture, original) = relocated_fixture();
    write(&fixture.game.join(OWNED_RESOURCE), b"old managed resource");
    write(
        &fixture.game.join(SHARED_RESOURCE),
        b"another package's resource",
    );
    let config = fixture.state.config.load_or_default();
    let repo = config
        .repositories
        .iter()
        .find(|repo| repo.id == "Web")
        .unwrap();
    let mut previous = archive::new_manifest(
        "Web",
        "v4.1.0",
        BTreeMap::new(),
        BTreeMap::new(),
        [CORE_DLL, MOVED_HELPER, OWNED_RESOURCE]
            .map(str::to_owned)
            .into(),
        vec![],
    );
    previous.repository_binding = ModRepositoryBinding::from_release(repo, "v4.1.0");
    if shared_claim {
        previous.files.push(SHARED_RESOURCE.into());
    }
    let manifests = fixture.state.config.manifests_dir();
    archive::write_manifest(&manifests, &previous).unwrap();
    let mut peer = archive::read_manifest(&manifests, "Peer").unwrap();
    peer.files.push(SHARED_RESOURCE.into());
    archive::write_manifest(&manifests, &peer).unwrap();
    let mut session = prepare_downgrade(&fixture);
    execution::commit(&fixture.state, &mut session, |_| {}).unwrap();
    assert_replacement(&fixture);
    assert_eq!(
        fs::read(fixture.game.join(SHARED_RESOURCE)).unwrap(),
        b"another package's resource"
    );
    let active_peer = archive::read_manifest(&manifests, "Peer").unwrap();
    assert!(active_peer.files.contains(&SHARED_RESOURCE.into()));
    let files = recycled_files(&fixture);
    assert_eq!(files[MOVED_HELPER], original);
    if shared_claim {
        assert_eq!(
            fs::read(fixture.game.join(OWNED_RESOURCE)).unwrap(),
            b"old managed resource"
        );
        assert!(!files.contains_key(OWNED_RESOURCE));
    } else {
        assert!(!fixture.game.join(OWNED_RESOURCE).exists());
        assert_eq!(files[OWNED_RESOURCE], b"old managed resource");
    }
    assert!(!files.contains_key(SHARED_RESOURCE));
    assert!(!files.contains_key(UNOWNED_RESOURCE));
}
