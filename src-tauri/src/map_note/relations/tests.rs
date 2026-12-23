use super::super::block::parse_release_note;
use super::super::test_support::body;
use crate::models::RelationKind;

#[test]
fn default_rules_preserve_all_three_kinds() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
[[relations.default.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"
[[relations.default.rules]]
kind = "compatible"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0,<=0.11.9"
[[relations.default.rules]]
kind = "conflicts"
guid = "oc2.oc2diylevelruntimewloader"
version = ">=4.0.0"
prerelease = true
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 3);
    assert_eq!(relations[0].kind, RelationKind::Requires);
    assert_eq!(relations[0].version, ">=0.10.0");
    assert_eq!(relations[1].kind, RelationKind::Compatible);
    assert_eq!(relations[1].version, ">=0.10.0,<=0.11.9");
    assert_eq!(relations[2].kind, RelationKind::Conflicts);
    assert_eq!(relations[2].version, ">=4.0.0");
    assert_eq!(relations[2].prerelease, Some(true));
}

#[test]
fn legacy_keyed_and_flat_rules_project_into_the_same_models() {
    let text = r#"level_set_name = 'A'
requires = { loader = { min_version = '1', max_version = '2', prerelease = false, optional = true }, broken = 2 }
compatible = { toolbox = '>=1' }
conflicts = { old = { location = 'BepInEx\plugins\Legacy' }, 'old.dll' = { filepath = 'BepInEx/plugins/old.dll', hash = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' } }
relations = [{ kind = 'requires', guid = 'flat' }]
file_conflicts = [{ filename = 'flat.dll', filepath = 'flat.dll' }]

[[release_relations]]
min_version = '2'
requires = { loader = '>=3' }
relations = [{ kind = 'conflicts', guid = 'toolbox' }]
conflicts = { 'v2.dll' = { filepath = 'v2.dll' } }
"#;
    let metadata = parse_release_note(&body(text, ""))
        .unwrap()
        .unwrap()
        .metadata;
    let relations = metadata.relations();
    assert_eq!(relations.len(), 4);
    let find = |guid| relations.iter().find(|rule| rule.guid == guid).unwrap();
    let loader = find("loader");
    assert_eq!(loader.version, ">=1,<=2");
    assert!(loader.optional);
    assert_eq!(loader.prerelease, Some(false));
    assert_eq!(find("toolbox").kind, RelationKind::Compatible);
    assert_eq!(
        find("old").location.as_deref().unwrap(),
        ["BepInEx/plugins/Legacy"]
    );
    assert_eq!(find("flat").kind, RelationKind::Requires);
    let files = metadata.file_conflicts();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].filepath, "BepInEx/plugins/old.dll");
    assert_eq!(
        files[0].hash.as_deref(),
        Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
    );
    let overrides = metadata.release_relation_overrides();
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].version, ">=2");
    assert_eq!(overrides[0].relations[0].version, ">=3");
    assert_eq!(overrides[0].relations[1].guid, "toolbox");
    assert_eq!(overrides[0].file_conflicts[0].filepath, "v2.dll");
}

#[test]
fn mixed_and_unknown_relation_tables_are_still_rejected() {
    for invalid in [
        "requires = { dep = '*' }\n[[relations.default.rules]]\nkind = 'requires'\nguid = 'new'",
        "[[relations.default.rules]]\nkind = 'requires'\nguid = 'new'\n[[release_relations]]\nversion = '>=1'",
        "requires = false",
        "[[map_relations.default.rules]]\nkind = 'requires'\nguid = 'dep'",
        "[relations.default]\nrules = [{ kind = 'requires', guid = 'dep' }]",
    ] {
        let text = format!("level_set_name = 'A'\n{invalid}");
        assert!(parse_release_note(&body(&text, "")).is_err(), "{text}");
    }
}

#[test]
fn rules_require_kind_and_reject_legacy_bounds_in_both_scopes() {
    for scope in [
        "[[relations.default.rules]]",
        "[[relations.by_version]]\nversion = '>=1'\n[[relations.by_version.rules]]",
    ] {
        for fields in [
            "guid = 'dep'",
            "kind = 'requires'\nguid = 'dep'\nmin_version = '1'",
            "kind = 'requires'\nguid = 'dep'\nmax_version = '2'",
        ] {
            let text = format!("level_set_name = 'A'\n{scope}\n{fields}");
            assert!(parse_release_note(&body(&text, "")).is_err(), "{text}");
        }
    }
}

#[test]
fn conflict_location_is_normalized_and_invalid_scopes_are_skipped() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
[[relations.default.rules]]
kind = "requires"
guid = "loader"
location = "BepInEx/plugins"
[[relations.default.rules]]
kind = "conflicts"
guid = "legacy"
location = 'BepInEx\plugins\Legacy'
[[relations.default.rules]]
kind = "conflicts"
guid = "bad"
location = "../other"

[[relations.by_version]]
version = ">=2.0"
[[relations.by_version.rules]]
kind = "conflicts"
guid = "legacy"
location = "BepInEx/plugins/V2"
[[relations.by_version.rules]]
kind = "conflicts"
guid = "custom"
location = ['BepInEx\plugins\Custom']
[[relations.by_version.rules]]
kind = "conflicts"
guid = "absolute"
location = "C:/other"
[[relations.by_version.rules]]
kind = "compatible"
guid = "loader"
location = "BepInEx/plugins"
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].guid, "legacy");
    assert_eq!(
        relations[0].location.as_ref().unwrap(),
        &["BepInEx/plugins/Legacy"]
    );
    let overrides = block.metadata.release_relation_overrides();
    assert_eq!(overrides.len(), 1);
    let relations = &overrides[0].relations;
    assert_eq!(relations.len(), 2);
    assert_eq!(
        relations[0].location.as_ref().unwrap(),
        &["BepInEx/plugins/V2"]
    );
    assert_eq!(
        relations[1].location.as_ref().unwrap(),
        &["BepInEx/plugins/Custom"]
    );
}

#[test]
fn conflict_location_accepts_multiple_directories_and_single_string() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
[[relations.default.rules]]
kind = "conflicts"
guid = "legacy"
location = ["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"]
[[relations.default.rules]]
kind = "conflicts"
guid = "old"
location = "BepInEx/plugins/Old"
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(
        relations[0].location.as_ref().unwrap(),
        &["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"]
    );
    assert_eq!(
        relations[1].location.as_ref().unwrap(),
        &["BepInEx/plugins/Old"]
    );
}

#[test]
fn rule_versions_are_normalized() {
    for (version, expected) in [
        ("*", ""),
        ("", ""),
        (">=1.0", ">=1.0"),
        (">=1.0,<2.0", ">=1.0,<2.0"),
        ("=1.2", "==1.2"),
        (">1.0", ">1.0"),
    ] {
        let text = format!(
            "level_set_name = 'A'\n[[relations.default.rules]]\nkind = 'requires'\nguid = 'dep'\nversion = '{version}'"
        );
        let block = parse_release_note(&body(&text, "")).unwrap().unwrap();
        assert_eq!(block.metadata.relations[0].version, expected);
    }
}

#[test]
fn a_bad_relation_is_skipped_instead_of_dropping_the_map() {
    for invalid in ["1.0", "~=1.0", ">=1.0,"] {
        let text = format!(
            r#"level_set_name = "A"
[[relations.default.rules]]
kind = "requires"
guid = "com.example.badloader"
version = "{invalid}"
[[relations.default.rules]]
kind = "requires"
guid = "com.example.loader"
version = ">=2.0"
"#
        );
        let block = parse_release_note(&body(&text, "")).unwrap().unwrap();
        let relations = block.metadata.relations();
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].guid, "com.example.loader");
    }
}

#[test]
fn malformed_dependency_groups_cannot_silently_lose_alternatives() {
    for (prefix, scope) in [
        ("", "default"),
        ("[[relations.by_version]]\nversion = '>=2'", "by_version"),
    ] {
        let first = format!(
            "level_set_name = 'A'\n{prefix}\n[[relations.{scope}.rules]]\nkind='requires'\nguid='fixture.loader.a'\ngroup='loader'\ninstall_by_default=true\n"
        );
        let good_second = "guid='fixture.loader.b'\ngroup='loader'";
        let note = |row| {
            let source = format!("{first}[[relations.{scope}.rules]]\nkind='requires'\n{row}");
            parse_release_note(&body(&source, ""))
        };
        assert!(note(good_second).unwrap().is_some());
        for row in [
            "guid='fixture.loader.b'\ngroup='loader'\nversion='bad'",
            "guid='fixture.loader.b'\ngroup=1",
            "guid='fixture.loader.b'\ngroup=''",
            "guid='fixture.loader.b'\ninstall_by_default=false",
            "mapid='fixture.map'\ngroup='loader'",
            "guid=' FIXTURE.LOADER.A '\ngroup='loader'",
            "guid='fixture.loader.b'\ngroup='loader'\ninstall_by_default=true",
            "guid='fixture.loader.b'\ngroup='loader'\noptional=true",
        ] {
            assert!(note(row).is_err(), "{scope}: {row}");
        }
    }
}

#[test]
fn release_relations_override_the_relations_for_that_version() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
[[relations.default.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"

[[relations.by_version]]
version = ">=2.0.0"
[[relations.by_version.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.12.0"
[[relations.by_version.rules]]
kind = "compatible"
guid = "com.example.sorting"

[[relations.by_version]]
version = ">=2.1.0,<3.0.0"
[[relations.by_version.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.13.0"
optional = true
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let overrides = block.metadata.release_relation_overrides();
    assert_eq!(overrides.len(), 2, "{overrides:?}");
    assert_eq!(overrides[0].version, ">=2.0.0");
    assert_eq!(overrides[0].relations.len(), 2);
    assert_eq!(overrides[0].relations[1].kind, RelationKind::Compatible);
    assert!(overrides[0].relations[1].version.is_empty());
    assert_eq!(overrides[1].version, ">=2.1.0,<3.0.0");
    assert_eq!(overrides[1].relations.len(), 1);
    assert_eq!(overrides[1].relations[0].version, ">=0.13.0");
    assert!(overrides[1].relations[0].optional);
}

#[test]
fn version_groups_require_an_explicit_range() {
    for version in [
        "",
        "version = '*'",
        "min_version = '1'",
        "max_version = '2'",
    ] {
        let text = format!(
            "level_set_name = 'A'\n[[relations.by_version]]\n{version}\n[[relations.by_version.rules]]\nkind = 'requires'\nguid = 'dep'"
        );
        assert!(parse_release_note(&body(&text, "")).is_err(), "{text}");
    }
}

#[test]
fn invalid_file_conflicts_do_not_become_unrestricted_guid_conflicts() {
    for fields in [
        "filepath = 123",
        "hash = 'abc'",
        "filepath = 'BepInEx/plugins/a'\nhash = 123",
    ] {
        let text = format!(
            "level_set_name = 'A'\n[[relations.default.file_conflicts]]\nfilename = 'a'\n{fields}"
        );
        assert!(parse_release_note(&body(&text, "")).is_err(), "{text}");
    }
}

#[test]
fn release_note_relation_tables_keep_target_versions_and_distinct_file_hashes() {
    let first = "ab".repeat(32);
    let second = "cd".repeat(32);
    let note = format!(
        r#"level_set_name = "A"

[[relations.default.rules]]
kind = "requires"
mapid = "Author|Second Map|第二张图"
version = ">=1.0"

[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = ["BepInEx/plugins/Legacy"]
hash = "{first}"

[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = ["BepInEx/plugins/Legacy"]
hash = "{second}"
"#
    );
    let block = parse_release_note(&body(&note, "")).unwrap().unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 3);
    assert_eq!(
        relations[0].map_id.as_deref(),
        Some("Author|Second Map|第二张图")
    );
    assert_eq!(relations[0].version, ">=1.0");
    for (row, hash) in relations[1..].iter().zip([first, second]) {
        assert_eq!(row.filename.as_deref(), Some("old.dll"));
        assert_eq!(row.location.as_ref().unwrap(), &["BepInEx/plugins/Legacy"]);
        assert_eq!(row.hash.as_deref(), Some(hash.as_str()));
    }
}

#[test]
fn unified_relation_rows_accept_map_ids_and_filename_conflicts() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
[[relations.default.rules]]
kind = "requires"
mapid = "Author %7c Team | Second Map | 第二张图"
version = ">=1.0"
[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = ["BepInEx/plugins/Legacy"]
[[relations.default.rules]]
kind = "requires"
guid = "fixture.preview"
version = ">=2"
prerelease = true
optional = true
[[relations.default.rules]]
kind = "requires"
filename = "music"
guid = "irrelevant"
[[relations.default.rules]]
kind = "conflicts"
filename = "music"
hash = "invalid"
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 3);
    assert_eq!(
        relations[0].map_id.as_deref(),
        Some("Author %7c Team | Second Map | 第二张图")
    );
    assert_eq!(relations[1].filename.as_deref(), Some("old.dll"));
    assert_eq!(relations[2].prerelease, Some(true));
    assert!(relations[2].optional);
    assert_eq!(
        relations[1].location.as_deref(),
        Some(&["BepInEx/plugins/Legacy".to_owned()][..])
    );
}
