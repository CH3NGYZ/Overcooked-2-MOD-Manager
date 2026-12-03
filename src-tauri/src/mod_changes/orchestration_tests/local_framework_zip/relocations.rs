use super::*;
use std::collections::BTreeSet;

const FIRST: &str = "BepInEx/plugins/CopyA/renamed.dll";
const SECOND: &str = "BepInEx/plugins/CopyB/another.dll.disabled";
const TARGET: &str = "BepInEx/plugins/Package/Selected.dll";

fn zip_bytes(path: &str, guid: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(path, zip::write::SimpleFileOptions::default())
        .unwrap();
    let selected = mods::plugin_blob(guid, "FixtureMod", "1.0.0");
    zip.write_all(&selected).unwrap();
    zip.finish().unwrap().into_inner()
}

#[tokio::test]
async fn local_zip_recycles_relocated_copies_even_when_the_selected_version_is_older() {
    let fixture = fixture(vec![]);
    let old_a = mods::plugin_blob(MANUAL_GUID, "FixtureMod", "2.0.0");
    let old_b = mods::plugin_blob(MANUAL_GUID, "FixtureMod", "3.0.0");
    let unrelated = "BepInEx/plugins/CopyA/user-resource.dat";
    write(&fixture.game.join(FIRST), &old_a);
    write(&fixture.game.join(SECOND), &old_b);
    write(&fixture.game.join(unrelated), b"user data");
    let bytes = zip_bytes(TARGET, MANUAL_GUID);
    let plan = planning::create(
        &fixture.state,
        manual_request(stage_preview(&fixture, "manual.zip", &bytes)),
    )
    .unwrap();
    assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
    let outcome = preparation::prepare(fixture.state.clone(), plan.plan_id, |_| {}).await;
    assert_eq!(outcome.error, None);
    let prepared = outcome.plan.unwrap();
    let paths = prepared
        .retired_mod_copies
        .values()
        .flatten()
        .map(|copy| {
            assert!(copy.recycle);
            assert!(copy.resource_files.is_empty());
            copy.dll_file.as_str()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(paths, BTreeSet::from([FIRST, SECOND]));
    assert_eq!(fs::read(fixture.game.join(FIRST)).unwrap(), old_a);
    assert_eq!(fs::read(fixture.game.join(SECOND)).unwrap(), old_b);
    assert!(!fixture.game.join(TARGET).exists());
    let recycle_dir = fixture.state.config.mod_recycle_bin_dir();
    assert!(crate::recycle_bin::list(&recycle_dir).unwrap().is_empty());

    super::super::super::execution::commit(&fixture.state, &mut take(&fixture, &prepared), |_| {})
        .unwrap();
    let installed = mods::read_dll_details(&fixture.game.join(TARGET), TARGET);
    assert_eq!(installed.guid.as_deref(), Some(MANUAL_GUID));
    assert_eq!(installed.version.as_deref(), Some("1.0.0"));
    assert!(!fixture.game.join(FIRST).exists());
    assert!(!fixture.game.join(SECOND).exists());
    assert_eq!(
        fs::read(fixture.game.join(unrelated)).unwrap(),
        b"user data"
    );
    let recycled =
        crate::recycle_bin::verified_payload_records(&recycle_dir, &fixture.game, |_| true)
            .unwrap()
            .into_iter()
            .flat_map(|record| record.files)
            .map(|file| (file.relative, fs::read(file.path).unwrap()))
            .collect::<BTreeMap<_, _>>();
    assert_eq!(
        recycled,
        BTreeMap::from([(FIRST.into(), old_a), (SECOND.into(), old_b)])
    );
}

#[test]
fn local_zip_does_not_treat_a_destination_with_a_different_guid_as_a_duplicate() {
    let fixture = fixture(vec![]);
    write(
        &fixture.game.join(FIRST),
        &mods::plugin_blob(MANUAL_GUID, "FixtureMod", "2.0.0"),
    );
    write(
        &fixture.game.join(TARGET),
        &mods::plugin_blob("com.example.unrelated", "Unrelated", "2.0.0"),
    );
    let before = Fingerprint::capture(&fixture.game).unwrap();
    let bytes = zip_bytes(TARGET, MANUAL_GUID);
    let error = planning::create(
        &fixture.state,
        manual_request(stage_preview(&fixture, "manual.zip", &bytes)),
    )
    .unwrap_err();
    assert!(
        error.starts_with("modChanges.localModMultipleTargets?"),
        "{error}"
    );
    assert_eq!(Fingerprint::capture(&fixture.game).unwrap(), before);
}
