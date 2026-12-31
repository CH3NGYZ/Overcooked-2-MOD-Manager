use super::super::parse_document;
use super::*;
use crate::config::{ConfigService, default_config, same_repository_group};
use crate::models::{AppConfig, Channel, ModRepositoryBundle, Provider};

const COMMON: &str = r#"
[[mods]]
name_i18n.zh-CN = "示例"
group_i18n.zh-CN = "展示分组"
note_i18n.zh-CN = "说明"
plugin_guid = "com.example.fixture.core"
bundled_plugin_guids = ["com.example.fixture.optional"]
install_target = "BepInEx/plugins"
enabled = true
channel = "stable"
version_regex = "^1"
asset_rules = [{ type = "glob", value = "*.zip" }]
max_release = 3
network_plan.mainland.release.race = false
network_plan.mainland.release.max_parallelism = 1
[[mods.relations.default.rules]]
kind = "requires"
guid = "com.example.fixture.dependency"
[[mods.relations.by_version]]
version = ">=2"
[[mods.relations.by_version.rules]]
kind = "requires"
guid = "com.example.fixture.new"
"#;
const FIRST: &str = r#"
[[mods.repositories]]
provider = "github"
username = "fixture"
repository = "one"
region = "global"
"#;
const SECOND: &str = r#"
[[mods.repositories]]
provider = "gitee"
username = "author"
repository = "two"
region = "cn"
platform = "windows"
channel = "beta"
max_release_count = 42
version_regex = "^2"
asset_rules = [{ type = "exact", value = "other.zip" }]
network_plan.mainland.release.download_threads = 4
[mods.repositories.release_asset_digests."2.0"]
"other.zip" = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#;

fn decode_fixture(text: &str) -> Vec<ModRepositoryExport> {
    let location = SourceLocation::parse("mods/fixture.toml").unwrap();
    parse_document(text, &location, &Default::default())
        .unwrap()
        .repositories
}

#[test]
fn explicit_group_inherits_shared_metadata_and_scopes_overrides() {
    let repos = decode_fixture(&format!("{COMMON}{FIRST}{SECOND}"));
    let [one, two] = repos.as_slice() else {
        panic!()
    };
    assert!(one.repository_group.is_some());
    assert_eq!(one.repository_group, two.repository_group);
    assert_eq!(one.provider, Provider::Github);
    assert_eq!(two.provider, Provider::Gitee);
    assert_eq!(one.region.as_deref(), Some("global"));
    assert_eq!(two.region.as_deref(), Some("cn"));
    assert_eq!(one.channel, Channel::Stable);
    assert_eq!(two.channel, Channel::Beta);
    assert_eq!(one.max_release_count, 3);
    assert_eq!(two.max_release_count, 42);
    assert_eq!(two.platform.as_deref(), Some("windows"));
    assert_eq!(one.version_regex, "^1");
    assert_eq!(two.version_regex, "^2");
    assert_eq!(one.asset_rules[0].value, "*.zip");
    assert_eq!(two.asset_rules[0].value, "other.zip");
    assert!(one.release_asset_digests.is_empty());
    assert_eq!(
        two.release_asset_digests["2.0"]["other.zip"],
        "a".repeat(64)
    );
    assert_eq!(one.bundled_plugin_guids, two.bundled_plugin_guids);
    assert_eq!(one.relations, two.relations);
    assert_eq!(two.relations[0].guid, "com.example.fixture.dependency");
    assert_eq!(one.release_relations, two.release_relations);
    assert_eq!(
        two.release_relations[0].relations[0].guid,
        "com.example.fixture.new"
    );
    let plan = two
        .network_plan
        .mainland
        .as_ref()
        .unwrap()
        .override_value()
        .release
        .unwrap();
    assert_eq!(plan.download_threads, Some(4));
    assert_eq!(plan.race, Some(false));
    let reordered = decode_fixture(&format!("{COMMON}{SECOND}{FIRST}").replace("说明", "新版说明"));
    assert_eq!(one.repository_group, reordered[0].repository_group);
    let other = SourceLocation::parse("mods/other.toml").unwrap();
    let other = parse_document(
        &format!("{COMMON}{FIRST}{SECOND}"),
        &other,
        &Default::default(),
    )
    .unwrap();
    assert_ne!(one.repository_group, other.repositories[0].repository_group);
}

#[test]
fn member_relations_replace_only_the_declared_scope() {
    let repos = decode_fixture(&format!(
        r#"{COMMON}{FIRST}
[[mods.repositories.relations.default.rules]]
kind = "requires"
guid = "com.example.fixture.alternate"
{SECOND}
[[mods.repositories.relations.by_version]]
version = ">=3"
[[mods.repositories.relations.by_version.rules]]
kind = "requires"
guid = "com.example.fixture.latest"
"#
    ));
    assert_eq!(repos[0].relations[0].guid, "com.example.fixture.alternate");
    assert_eq!(
        repos[0].release_relations[0].relations[0].guid,
        "com.example.fixture.new"
    );
    assert_eq!(repos[1].relations[0].guid, "com.example.fixture.dependency");
    assert_eq!(repos[1].release_relations.len(), 1);
    assert_eq!(
        repos[1].release_relations[0].relations[0].guid,
        "com.example.fixture.latest"
    );
}

#[test]
fn file_mode_override_does_not_inherit_release_pattern_or_digest() {
    let repos = decode_fixture(&format!(
        "{COMMON}{SECOND}{FIRST}download_mode = 'repository_file'\nbranch = 'main'\nfile_path = 'bin/example.dll'\n"
    ));
    let file = &repos[1];
    assert_eq!(file.download_mode, ModDownloadMode::RepositoryFile);
    assert!(file.asset_rules.is_empty());
    assert!(file.release_asset_digests.is_empty());
    assert_eq!(file.branch, "main");
    assert_eq!(file.file_path, "bin/example.dll");
}

#[test]
fn ambiguous_coordinates_invalid_rows_and_shared_pins_fail_closed() {
    let location = SourceLocation::parse("index.toml").unwrap();
    for text in [
        format!("{COMMON}{FIRST}{FIRST}"),
        format!("{COMMON}{FIRST}{COMMON}{FIRST}"),
        format!("{COMMON}{FIRST}plugin_guid = 'different'"),
        format!("{COMMON}{FIRST}platform = 'linux'"),
        format!("{COMMON}{FIRST}version_regex = '['"),
        format!("{COMMON}{FIRST}asset_rules = []"),
        format!("{COMMON}{FIRST}").replace("[[mods]]", "[[mods]]\ncross_region_for = 'anywhere'"),
        format!("{COMMON}{FIRST}release_asset_digests.bad.zip = 'invalid'"),
        format!(
            "{COMMON}{FIRST}[mods.repositories.release_asset_digests.v1]\n'../file.zip' = '{}'",
            "a".repeat(64)
        ),
        format!(
            "{COMMON}[mods.release_asset_digests.v1]\n'file.zip' = '{}'\n{FIRST}",
            "a".repeat(64)
        ),
        format!("{COMMON}{FIRST}").replace("[[mods]]", "[[mods]]\nprovider = 'github'"),
        format!("{COMMON}{FIRST}").replace("username = \"fixture\"", ""),
        format!("{COMMON}{FIRST}").replace("[[mods.repositories]]", "[mods.repositories]"),
        COMMON.replace("[[mods]]", "[[mods]]\nrepositories = []"),
    ] {
        assert!(
            parse_document(&text, &location, &Default::default()).is_err(),
            "{text}"
        );
    }
}

#[test]
fn same_region_members_survive_config_ipc_and_flat_backup_without_rekeying() {
    let first = FIRST.replace("global", "cn");
    let second = SECOND.replace("beta", "stable");
    let source =
        format!("{COMMON}{first}{second}").replace("[[mods]]", "[[mods]]\ncross_region_for = 'cn'");
    let repositories = decode_fixture(&source);
    let single = COMMON.replace(
        "[[mods]]",
        &first.replace(
            "[[mods.repositories]]",
            "[[mods]]\nrepository_group = 'forged'",
        ),
    );
    let legacy = decode_fixture(&single);
    assert_eq!(export_key(&legacy[0]), export_key(&repositories[0]));
    assert!(legacy[0].repository_group.is_none());
    let old = serde_json::to_value(&legacy[0]).unwrap();
    assert!(old.get("repository_group").is_none());
    assert!(old.get("cross_region_for").is_none());
    assert!(old.get("release_asset_digests").is_none());
    let temp = tempfile::tempdir().unwrap();
    let service = ConfigService::for_test(temp.path().to_owned());
    let mut config = default_config();
    let mut bundle = ModRepositoryBundle {
        format: "oc2-mod-repository-bundle".into(),
        schema_version: 1,
        exported_at: String::new(),
        repositories: legacy,
        repository_sources: vec![],
    };
    service.import_bundle(&mut config, &bundle, "overwrite");
    let id = config.repositories[0].id.clone();
    config.repositories[0].releases_cached_at = Some(111);
    bundle.repositories = repositories;
    service.import_bundle(&mut config, &bundle, "overwrite");
    let saved: AppConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
    let [left, right] = saved.repositories.as_slice() else {
        panic!()
    };
    assert_eq!(left.id, id);
    assert_eq!(left.releases_cached_at, Some(111));
    assert_eq!(right.releases_cached_at, None);
    assert_eq!(left.cross_region_for.as_deref(), Some("cn"));
    assert_eq!(right.cross_region_for.as_deref(), Some("cn"));
    assert!(same_repository_group(left, right));
    let mut cloned = right.clone();
    cloned.source_id = Some("unrelated".into());
    assert!(!same_repository_group(left, &cloned));
    let public = serde_json::to_value(service.public_config(&saved)).unwrap();
    assert_eq!(
        public["repositories"][1]["repository_group"],
        left.repository_group.as_deref().unwrap()
    );
    assert!(
        public["repositories"][1]
            .get("release_asset_digests")
            .is_none()
    );
    let backup = service.export_bundle(&saved, None).unwrap();
    let restored = service.validate_bundle(&backup).unwrap();
    assert_eq!(
        serde_json::to_value(&restored.repositories).unwrap(),
        serde_json::to_value(&bundle.repositories).unwrap()
    );
    let mut fresh = default_config();
    service.import_bundle(&mut fresh, &restored, "overwrite");
    assert_eq!(fresh.repositories.len(), 2);
    assert!(
        crate::config::regional_mirror_digests(&fresh.repositories[0], "2.0")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        crate::config::regional_mirror_digests(&fresh.repositories[1], "2.0")
            .unwrap()
            .unwrap()["other.zip"],
        "a".repeat(64)
    );
}
