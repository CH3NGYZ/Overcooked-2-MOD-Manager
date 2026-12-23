use super::super::block::{parse_release_note, strip_note_block};
use super::super::test_support::body;
use super::*;
use crate::models::{AssetVersionEntry, RepositoryRelation};

#[test]
fn published_version_relations_round_trip_without_changing_asset_order() {
    let text = body(
        r#"level_set_name = "Map"
author = "Author"
asset_versions = [{ mapset_version = "0.9", info_version = "0.0.9" }, { mapset_version = "0.1", info_version = "0.0.10" }]
[[relations.default.rules]]
kind = "requires"
guid = "global"
version = ">=1"
[[relations.by_version]]
version = ">=0.9"
[[relations.by_version.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"
[[relations.by_version.rules]]
kind = "requires"
guid = "oc2.diylevel.fastinit"
version = ">=1.7.0"
[[relations.by_version.rules]]
kind = "requires"
guid = "oc2.oc2diylevelruntimewloader"
version = ">=3.10.2"
[[relations.by_version.rules]]
kind = "compatible"
guid = "compat"
version = "*"
prerelease = false
[[relations.by_version]]
version = "==0.1"
[[relations.by_version.rules]]
kind = "requires"
guid = "only-this-version"
version = "*"
optional = true
"#,
        "release note",
    );
    let parsed = parse_release_note(&text).unwrap().unwrap();
    let metadata = publish_metadata_from_note(&parsed.metadata);
    let rendered = render_release_body(&metadata, &parsed.body);
    assert!(
        rendered.find("asset_versions").unwrap()
            < rendered.find("[[relations.by_version]]").unwrap()
    );
    assert!(rendered.contains("[[relations.default.rules]]"));
    assert!(rendered.contains("[[relations.by_version.rules]]"));
    assert!(!rendered.contains("release_relations"));
    let back = parse_release_note(&rendered).unwrap().unwrap();
    let overrides = back.metadata.release_relation_overrides();
    assert_eq!(overrides, metadata.release_relations);
    let latest = back.metadata.asset_versions.last().unwrap();
    assert_eq!(latest.mapset_version, "0.1");
    assert_eq!(latest.info_version, "0.0.10");
    assert_eq!(back.metadata.relations()[0].guid, "global");
    assert_eq!(back.body, "release note");
    assert_eq!(
        crate::mods::select_release_relations(&overrides, Some("0.9"))
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        crate::mods::select_release_relations(&overrides, Some("0.1")).unwrap()[0].guid,
        "only-this-version"
    );
    assert!(crate::mods::select_release_relations(&overrides, Some("0.0.9")).is_none());
    let mut duplicate = metadata;
    let relation = duplicate.release_relations[0]
        .relations
        .last()
        .unwrap()
        .clone();
    duplicate.release_relations[0]
        .relations
        .push(RepositoryRelation {
            prerelease: Some(true),
            ..relation
        });
    let rendered = render_metadata_block(&duplicate);
    assert!(rendered.contains("[[relations.default.rules]]"));
    assert!(rendered.contains("[[relations.by_version.rules]]"));
    assert!(!rendered.contains("release_relations"));
    let back = parse_release_note(&rendered).unwrap().unwrap();
    assert_eq!(
        back.metadata.release_relation_overrides(),
        duplicate.release_relations
    );
}

#[test]
fn rules_and_path_conflicts_survive_publish_round_trip() {
    let text = body(
        r#"level_set_name = "Primary"
mapid = "community-maps-Primary"
[[relations.default.rules]]
kind = "requires"
guid = "preview"
version = ">=2"
prerelease = true
optional = true
[[relations.default.rules]]
kind = "requires"
mapid = " community-maps-Music "
version = ">=0.69"
[[relations.default.rules]]
kind = "requires"
filename = "theme"
location = "BepInEx/plugins/Media"
[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = ["BepInEx/plugins", "BepInEx/plugins/Legacy"]
[[relations.default.file_conflicts]]
filename = "legacy"
filepath = "BepInEx/plugins/legacy"
hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

[[relations.by_version]]
version = ">=3,<4"
[[relations.by_version.rules]]
kind = "conflicts"
mapid = "author|other|"
[[relations.by_version.file_conflicts]]
filename = "other"
filepath = "BepInEx/plugins/other"
hash = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"
"#,
        "News",
    );
    let note = parse_release_note(&text).unwrap().unwrap();
    let draft = publish_metadata_from_note(&note.metadata);
    assert_eq!(draft.relations.len(), 4);
    assert_eq!(draft.relations[0].prerelease, Some(true));
    assert!(draft.relations[0].optional);
    let rendered = render_release_body(&draft, &note.body);
    assert!(!rendered.contains("\nrequires ="));
    assert_eq!(draft.mapid.as_deref(), Some("community-maps-Primary"));
    assert!(rendered.contains(r#"mapid = "community-maps-Music""#));
    assert!(rendered.contains("[[relations.default.file_conflicts]]"));
    assert!(rendered.contains("[[relations.by_version.file_conflicts]]"));
    assert_eq!(rendered.matches("kind = ").count(), 5);
    assert!(rendered.contains(r#"mapid = "author|other|""#));
    assert!(!rendered.contains("map_id ="));
    let next = parse_release_note(&rendered).unwrap().unwrap();
    assert_eq!(next.metadata.mapid, draft.mapid);
    assert_eq!(next.metadata.relations(), note.metadata.relations());
    assert_eq!(
        next.metadata.file_conflicts(),
        note.metadata.file_conflicts()
    );
    assert_eq!(
        next.metadata.release_relation_overrides(),
        note.metadata.release_relation_overrides()
    );
    assert_eq!(next.body, note.body);
}

#[test]
#[ignore = "requires an oc2-info generated declaration at OC2_INFO_NOTE"]
fn cli_declaration_survives_the_upload_editor() {
    let text = std::fs::read_to_string(std::env::var("OC2_INFO_NOTE").unwrap()).unwrap();
    let note = parse_release_note(&text).unwrap().unwrap();
    let draft = publish_metadata_from_note(&note.metadata);
    assert!(draft.mapid.is_some());
    assert!(!draft.asset_versions.is_empty());
    assert!(!draft.relations.is_empty());
    assert!(!draft.release_relations.is_empty());
    let rendered = render_release_body(&draft, "Release notes");
    let next = parse_release_note(&rendered).unwrap().unwrap();
    assert_eq!(next.metadata.mapid, draft.mapid);
    assert_eq!(next.metadata.asset_versions, draft.asset_versions);
    assert_eq!(next.metadata.relations(), draft.relations);
    assert_eq!(
        next.metadata.release_relation_overrides(),
        draft.release_relations
    );
    assert_eq!(next.body, "Release notes");
}

#[test]
fn replacing_the_body_keeps_the_existing_block() {
    let metadata = MapPublishMetadata {
        level_set_name: "Gaoda".to_string(),
        level_names: vec![crate::map_level_names::LevelName {
            name: "quoted \"title\"\nwith --> and \u{007f}".into(),
            name_zh: Some("请选择你的主食".into()),
        }],
        ..MapPublishMetadata::default()
    };
    let remote = render_release_body(&metadata, "旧说明");
    let updated = replace_body_keeping_block(&remote, "新说明").unwrap();
    let parsed = parse_release_note(&updated).unwrap().expect("block kept");
    assert_eq!(parsed.metadata.level_set_name, "Gaoda");
    assert_eq!(parsed.metadata.level_names, metadata.level_names);
    assert_eq!(
        publish_metadata_from_note(&parsed.metadata).level_names,
        metadata.level_names
    );
    assert_eq!(parsed.body, "新说明");
    assert!(!updated.contains("旧说明"));
    // 清空说明也不能把块带走
    let emptied = replace_body_keeping_block(&remote, "  ").unwrap();
    assert!(parse_release_note(&emptied).unwrap().is_some());
    assert_eq!(strip_note_block(&emptied), "");
}

#[test]
fn replacing_the_body_preserves_valid_tables_verbatim() {
    let text = r#"level_set_name = "Map"
asset_versions = [{ mapset_version = "0.7", info_version = "0.69" }]
[[relations.default.rules]]
kind = 'requires' # untouched
guid = 'core'"#;
    let updated = replace_body_keeping_block(&body(text, "old"), "new").unwrap();
    assert_eq!(updated, format!("<!-- oc2-map\n{text}\n-->\n\nnew\n"));
}

#[test]
fn editing_legacy_metadata_writes_current_format_but_a_body_only_edit_preserves_it() {
    let old = r#"level_set_name = 'A'
latest_version = '2'
asset_versions = [{ mapset_version = '1', info_version = '1' }, { mapset_version = '2', info_version = '1.9' }]
[requires]
loader = '>=1'
[conflicts]
'old.dll' = { filepath = 'plugins/old.dll' }
[[release_relations]]
version = '>=2'
requires = { loader = '>=2' }"#;
    let old_body = body(old, "old");
    assert_eq!(
        replace_body_keeping_block(&old_body, "new").unwrap(),
        format!("<!-- oc2-map\n{old}\n-->\n\nnew\n")
    );
    let legacy = parse_release_note(&old_body).unwrap().unwrap();
    let updated = render_release_body(&publish_metadata_from_note(&legacy.metadata), "new");
    assert!(updated.contains("[[relations.default.rules]]"));
    assert!(updated.contains("[[relations.default.file_conflicts]]"));
    assert!(updated.contains("[[relations.by_version.rules]]"));
    for old_field in [
        "latest_version",
        "[requires]",
        "[conflicts]",
        "[[release_relations]]",
    ] {
        assert!(!updated.contains(old_field), "{updated}");
    }
    let note = parse_release_note(&updated).unwrap().unwrap();
    assert_eq!(note.body, "new");
    assert_eq!(note.metadata.asset_versions, legacy.metadata.asset_versions);
    assert_eq!(note.metadata.relations(), legacy.metadata.relations());
    assert_eq!(
        note.metadata.file_conflicts(),
        legacy.metadata.file_conflicts()
    );
    assert_eq!(
        note.metadata.release_relation_overrides(),
        legacy.metadata.release_relation_overrides()
    );
}

#[test]
fn replacing_the_body_rejects_invalid_blocks_without_rewriting_them() {
    for invalid in ["latest_version = 1", "requires = false", "bad = ["] {
        let remote = body(&format!("level_set_name = 'A'\n{invalid}"), "old");
        assert!(replace_body_keeping_block(&remote, "new").is_err());
    }
}

#[test]
fn replacing_the_body_without_a_block_is_just_the_new_text() {
    assert_eq!(replace_body_keeping_block("old", " new ").unwrap(), "new");
}

#[test]
fn rendered_metadata_round_trips_through_the_parser() {
    let metadata = MapPublishMetadata {
        level_set_name: "GAODA".into(),
        level_set_name_zh: "胡闹达学".into(),
        level_names: vec![],
        author: "GAODA".into(),
        mapid: Some("example-maps-University".into()),
        name_i18n: [("zh-CN".to_string(), "胡闹达学".to_string())]
            .into_iter()
            .collect(),
        group_i18n: [("zh-CN".to_string(), "GAODA".to_string())]
            .into_iter()
            .collect(),
        note_i18n: [("en".to_string(), "Two levels.".to_string())]
            .into_iter()
            .collect(),
        asset: "daxue_v${version}.zip".into(),
        asset_versions: vec![
            AssetVersionEntry {
                mapset_version: "3.4.1".to_string(),
                info_version: "3.4.1".to_string(),
            },
            AssetVersionEntry {
                mapset_version: "3.4.1-fix".to_string(),
                info_version: "3.4.1".to_string(),
            },
        ],
        requires: [(
            "dev.gua.overcooked.diylevel".to_string(),
            ">=0.10.0".to_string(),
        )]
        .into_iter()
        .collect(),
        compatible: Default::default(),
        relations: Vec::new(),
        release_relations: Vec::new(),
        conflicts: [(
            "oc2.oc2diylevelruntimewloader".to_string(),
            crate::map_note::RelationSpec::Detailed {
                version: ">=4.0.0".to_string(),
                min_version: String::new(),
                max_version: String::new(),
                prerelease: None,
                location: Some(vec!["BepInEx/plugins/Legacy".into()]),
                optional: false,
            },
        )]
        .into_iter()
        .collect(),
    };
    let body = render_release_body(&metadata, "## 更新\n\n修了贴图。");
    let parsed = parse_release_note(&body).unwrap().unwrap();
    assert_eq!(parsed.metadata.level_set_name, "GAODA");
    assert_eq!(parsed.metadata.level_set_name_zh, "胡闹达学");
    assert_eq!(
        parsed.metadata.asset.as_deref(),
        Some("daxue_v${version}.zip")
    );
    // 版本表顺序即语义：渲染一次再读回来必须原样，末项才是最新
    assert_eq!(parsed.metadata.asset_versions.len(), 2);
    assert_eq!(parsed.metadata.asset_versions[0].mapset_version, "3.4.1");
    assert_eq!(
        parsed.metadata.asset_versions[1].mapset_version,
        "3.4.1-fix"
    );
    assert_eq!(parsed.metadata.asset_versions[1].info_version, "3.4.1");
    // 新块不再写 latest_* 标量：最新版只来自表尾，写了反而会与表打架
    assert!(!body.contains("latest_mapset_version"), "{body}");
    assert!(!body.contains("latest_info_version"), "{body}");
    assert!(!body.contains("latest_version"), "{body}");
    assert_eq!(
        parsed.metadata.name_i18n.get("zh-CN").map(String::as_str),
        Some("胡闹达学")
    );
    assert_eq!(
        parsed.metadata.note_i18n.get("en").map(String::as_str),
        Some("Two levels.")
    );
    // 关系表回读成同一份 GUID → 规范化区间
    let relations = parsed.metadata.relations();
    assert_eq!(relations.len(), 2);
    // 顺序固定为 requires → compatible → conflicts
    assert_eq!(relations[0].guid, "dev.gua.overcooked.diylevel");
    assert_eq!(relations[0].version, ">=0.10.0");
    assert_eq!(relations[1].guid, "oc2.oc2diylevelruntimewloader");
    assert_eq!(relations[1].version, ">=4.0.0");
    assert_eq!(
        relations[1].location.as_deref(),
        Some(["BepInEx/plugins/Legacy".to_owned()].as_slice())
    );
    // 块外正文原样保留
    assert_eq!(parsed.body, "## 更新\n\n修了贴图。");
    // 再折回上传页形态，字段不丢
    let back = publish_metadata_from_note(&parsed.metadata);
    assert_eq!(back.mapid, metadata.mapid);
    assert_eq!(back.asset, "daxue_v${version}.zip");
    assert_eq!(back.asset_versions.len(), 2);
    assert_eq!(back.asset_versions[1].mapset_version, "3.4.1-fix");
    assert_eq!(back.relations, relations);
}

#[test]
fn a_rendered_block_without_optional_fields_stays_parseable() {
    let metadata = MapPublishMetadata {
        level_set_name: "GAODA".into(),
        author: "GAODA".into(),
        ..Default::default()
    };
    let body = render_release_body(&metadata, "");
    let parsed = parse_release_note(&body).unwrap().unwrap();
    assert_eq!(parsed.metadata.level_set_name, "GAODA");
    assert!(parsed.metadata.name_i18n.is_empty());
    assert!(parsed.metadata.relations.is_empty());
    assert_eq!(parsed.body, "");
}

#[test]
fn a_rendered_table_comes_after_every_scalar_key() {
    let metadata = MapPublishMetadata {
        level_set_name: "GAODA".into(),
        author: "GAODA".into(),
        asset: "gaoda_v${version}.zip".into(),
        requires: [(
            "dev.gua.overcooked.diylevel".to_string(),
            ">=0.10.0".to_string(),
        )]
        .into_iter()
        .collect(),
        asset_versions: vec![
            AssetVersionEntry {
                mapset_version: "0.7".to_string(),
                info_version: "0.7".to_string(),
            },
            AssetVersionEntry {
                mapset_version: "3.4.1-fix".to_string(),
                info_version: "3.4.1".to_string(),
            },
        ],
        ..MapPublishMetadata::default()
    };
    let block = render_metadata_block(&metadata);
    // 键会按最长键对齐补空格，按行取键名定位，不匹配字面的 `asset = `。
    let line_of = |wanted: &str| {
        block
            .lines()
            .position(|line| line.split_once('=').map(|(key, _)| key.trim()) == Some(wanted))
    };
    let table_at = line_of("asset_versions").expect("版本表必须被渲染出来");
    let scalar_at = line_of("asset").expect("标量键照旧");
    assert!(scalar_at < table_at, "{block}");
    // latest_* 由表尾派生，不再落盘
    assert!(!block.contains("latest_mapset_version"), "{block}");
    // 表里的非数字版本号原样落盘：`3.4.1-fix` 不能被当成非法版本丢掉
    assert!(block.contains(r#""3.4.1-fix""#), "{block}");
    let parsed = parse_release_note(&body(&block_body(&block), "")).unwrap();
    let parsed = parsed.unwrap();
    assert_eq!(parsed.metadata.asset_versions.len(), 2);
    assert_eq!(
        parsed.metadata.asset_versions[0].mapset_version,
        "0.7".to_string()
    );
    let latest = parsed.metadata.asset_versions.last().unwrap();
    assert_eq!(latest.mapset_version, "3.4.1-fix");
}

/// 去掉块的起止标记，只留 TOML 正文（`body()` 会自己再套一层）。
fn block_body(block: &str) -> String {
    block
        .trim()
        .trim_start_matches(NOTE_BLOCK_OPEN)
        .trim()
        .trim_end_matches(NOTE_BLOCK_CLOSE)
        .trim()
        .to_string()
}
