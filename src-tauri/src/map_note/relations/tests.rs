use super::super::block::parse_release_note;
use super::super::test_support::body;
use super::*;

#[test]
fn the_three_relation_tables_become_relations() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
requires = { "dev.gua.overcooked.diylevel" = ">=0.10.0" }
compatible = { "dev.gua.overcooked.diylevel" = ">=0.10.0,<=0.11.9" }
conflicts = { "oc2.oc2diylevelruntimewloader" = { version = ">=4.0.0", prerelease = true } }
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 3);
    let requires = relations
        .iter()
        .find(|relation| relation.kind == RelationKind::Requires)
        .unwrap();
    assert_eq!(requires.version, ">=0.10.0");
    let compatible = relations
        .iter()
        .find(|relation| relation.kind == RelationKind::Compatible)
        .unwrap();
    assert_eq!(compatible.version, ">=0.10.0,<=0.11.9");
    let conflicts = relations
        .iter()
        .find(|relation| relation.kind == RelationKind::Conflicts)
        .unwrap();
    assert_eq!(conflicts.version, ">=4.0.0");
    assert_eq!(conflicts.prerelease, Some(true));
}

#[derive(serde::Deserialize)]
struct Holder {
    value: RelationSpec,
}

/// 关系值规范化到 `version` 文本：两种写法落到同一段话上。
fn normalized(toml_value: &str) -> Option<String> {
    let holder: Holder = toml::from_str(&format!("value = {toml_value}")).ok()?;
    holder.value.spec().map(|(version, _, _, _)| version)
}

#[test]
fn conflict_location_is_normalized_and_invalid_scopes_are_skipped() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
requires = { loader = { location = "BepInEx/plugins" } }
conflicts = { legacy = { location = 'BepInEx\plugins\Legacy' }, bad = { location = "../other" } }

[[release_relations]]
version = ">=2.0"
conflicts = { legacy = { location = "BepInEx/plugins/V2" } }
relations = [
  { kind = "conflicts", guid = "custom", location = ['BepInEx\plugins\Custom'] },
  { kind = "conflicts", guid = "absolute", location = "C:/other" },
  { kind = "compatible", guid = "loader", location = "BepInEx/plugins" },
]
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].guid, "legacy");
    assert_eq!(
        relations[0].location.as_deref(),
        Some(["BepInEx/plugins/Legacy".to_owned()].as_slice())
    );

    let overrides = block.metadata.release_relation_overrides();
    assert_eq!(overrides.len(), 1);
    let relations = &overrides[0].relations;
    assert_eq!(relations.len(), 2);
    assert_eq!(
        relations[0].location.as_deref(),
        Some(["BepInEx/plugins/V2".to_owned()].as_slice())
    );
    assert_eq!(
        relations
            .iter()
            .find(|relation| relation.guid == "custom")
            .unwrap()
            .location
            .as_deref(),
        Some(["BepInEx/plugins/Custom".to_owned()].as_slice())
    );
}

#[test]
fn conflict_location_accepts_multiple_directories_and_legacy_single_string() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
conflicts = { legacy = { location = ["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"] }, old = { location = "BepInEx/plugins/Old" } }
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(
        relations
            .iter()
            .find(|relation| relation.guid == "legacy")
            .unwrap()
            .location
            .as_deref(),
        Some(
            [
                "BepInEx/plugins/Legacy".to_owned(),
                "BepInEx/plugins/Other".to_owned()
            ]
            .as_slice()
        )
    );
    assert_eq!(
        relations
            .iter()
            .find(|relation| relation.guid == "old")
            .unwrap()
            .location
            .as_deref(),
        Some(["BepInEx/plugins/Old".to_owned()].as_slice())
    );
}

#[test]
fn relation_specs_are_normalized_to_one_version_string() {
    assert_eq!(normalized("\"*\""), Some(String::new()));
    assert_eq!(normalized("\"\""), Some(String::new()));
    assert_eq!(normalized("\">=1.0\""), Some(">=1.0".into()));
    assert_eq!(normalized("\">=1.0,<2.0\""), Some(">=1.0,<2.0".into()));
    // 单个 `=` 统一成 `==`，开区间保留（版本比较是离散的，边界明确）
    assert_eq!(normalized("\"=1.2\""), Some("==1.2".into()));
    assert_eq!(normalized("\">1.0\""), Some(">1.0".into()));
    // 显式表同样接受，旧 min/max 折成区间
    assert_eq!(
        normalized("{ min_version = \"1.0\", max_version = \"2.0\" }"),
        Some(">=1.0,<=2.0".into())
    );
}

#[test]
fn malformed_relation_specs_are_rejected() {
    // 缺比较符、`~=`、空条件都不是合法区间，绝不能静默当成「不限」
    assert_eq!(normalized("\"1.0\""), None);
    assert_eq!(normalized("\"~=1.0\""), None);
    assert_eq!(normalized("\">=1.0,\""), None);
}

#[test]
fn a_bad_relation_is_skipped_instead_of_dropping_the_map() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
requires = { "com.example.badloader" = "1.0", "com.example.loader" = ">=2.0" }
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].guid, "com.example.loader");
}

/// 块里的 `[[release_relations]]` 按版本覆盖依赖，内层是块自己的三张表写法。
#[test]
fn release_relations_override_the_relations_for_that_version() {
    let block = parse_release_note(&body(
            r#"level_set_name = "A"
requires = { "dev.gua.overcooked.diylevel" = ">=0.10.0" }

[[release_relations]]
version = ">=2.0.0"
requires = { "dev.gua.overcooked.diylevel" = ">=0.12.0" }
compatible = { "com.example.sorting" = "*" }

[[release_relations]]
version = ">=2.1.0,<3.0.0"
relations = [
  { kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.13.0", optional = true },
]

[[release_relations]]
version = "*"
requires = { "dev.gua.overcooked.diylevel" = ">=9.9.9" }

[[release_relations]]
requires = { "dev.gua.overcooked.diylevel" = ">=9.9.9" }
"#,
            "",
        ))
        .unwrap()
        .unwrap();
    let overrides = block.metadata.release_relation_overrides();
    // 不限版本与没写区间的那两张被丢掉，只留真正限定了版本的两张
    assert_eq!(overrides.len(), 2, "{overrides:?}");
    assert_eq!(overrides[0].version, ">=2.0.0");
    assert_eq!(overrides[0].relations.len(), 2);
    assert!(
        overrides[0]
            .relations
            .iter()
            .any(|relation| relation.kind == RelationKind::Compatible)
    );
    assert_eq!(overrides[1].version, ">=2.1.0,<3.0.0");
    assert_eq!(overrides[1].relations.len(), 1);
    assert_eq!(overrides[1].relations[0].version, ">=0.13.0");
    // 覆盖表里的 optional 只对依赖有意义
    assert!(overrides[1].relations[0].optional);
}

#[test]
fn invalid_conflict_specs_do_not_become_unrestricted_guid_conflicts() {
    let block = parse_release_note(&body(
        r#"level_set_name = "A"
conflicts = { "invalid-path" = { filepath = 123 }, "missing-path" = { hash = "abc" }, "mixed.dll" = { filepath = "BepInEx/plugins/mixed.dll", location = "BepInEx/plugins" }, "valid-guid" = { location = "BepInEx/plugins/Legacy" }, "valid-bundle" = { filepath = "BepInEx/plugins/valid-bundle" } }

[[release_relations]]
version = ">=2.0"
conflicts = { "invalid-location" = { location = 123 }, "invalid-hash.dll" = { filepath = "BepInEx/plugins/invalid-hash.dll", hash = 123 }, "version-guid" = ">=1.0", "version-bundle" = { filepath = "BepInEx/plugins/version-bundle" } }
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 1, "{relations:?}");
    assert_eq!(relations[0].guid, "valid-guid");
    let files = block.metadata.file_conflicts();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].filename, "valid-bundle");

    let overrides = block.metadata.release_relation_overrides();
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].relations.len(), 1);
    assert_eq!(overrides[0].relations[0].guid, "version-guid");
    assert_eq!(overrides[0].file_conflicts.len(), 1);
    assert_eq!(overrides[0].file_conflicts[0].filename, "version-bundle");
}

#[test]
fn release_note_relation_tables_keep_target_versions_and_distinct_file_hashes() {
    let first = "ab".repeat(32);
    let second = "cd".repeat(32);
    let note = format!(
        r#"level_set_name = "A"

[[relations]]
kind = "requires"
mapid = "Author|Second Map|第二张图"
version = ">=1.0"

[[relations]]
kind = "conflicts"
filename = "old.dll"
location = ["BepInEx/plugins/Legacy"]
hash = "{first}"

[[relations]]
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
relations = [
  { kind = "requires", mapid = "Author %7c Team | Second Map | 第二张图", version = ">=1.0" },
  { kind = "conflicts", filename = "old.dll", location = ["BepInEx/plugins/Legacy"] },
  { kind = "requires", guid = "fixture.preview", version = ">=2", prerelease = true, optional = true },
  { kind = "requires", filename = "music", guid = "irrelevant" },
  { kind = "conflicts", filename = "music", hash = "invalid" },
]
"#,
        "",
    ))
    .unwrap()
    .unwrap();
    let relations = block.metadata.relations();
    assert_eq!(relations.len(), 3);
    assert_eq!(
        relations[0].map_id.as_deref(),
        Some("Author %7C Team|Second Map|第二张图")
    );
    assert_eq!(relations[1].filename.as_deref(), Some("old.dll"));
    assert_eq!(relations[2].prerelease, Some(true));
    assert!(relations[2].optional);
    assert_eq!(
        relations[1].location.as_deref(),
        Some(&["BepInEx/plugins/Legacy".to_owned()][..])
    );
}
