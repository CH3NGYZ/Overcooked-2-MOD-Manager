use crate::config::validation::validate_mod_repository;
use crate::models::*;

#[test]
fn grouped_requirement_errors_are_rejected_in_each_source_scope() {
    use crate::repository_sources::{SourceLocation, parse_document};

    let location = SourceLocation::parse("index.toml").unwrap();
    let parse = |text: &str| parse_document(text, &location, &Default::default());
    for (scope, prefix) in [
        ("default", ""),
        (
            "by_version",
            "[[mods.relations.by_version]]\nversion = '>=2'\n",
        ),
    ] {
        let header = format!("[[mods.relations.{scope}.rules]]");
        let first = format!(
            "{}\n{prefix}{header}\nkind='requires'\nguid='fixture_loader_a'\ngroup='loader'\ninstall_by_default=true\n",
            super::REGION_REPOSITORY
        );
        let second = format!("{first}{header}\nkind='requires'\nguid='fixture_loader_b'\n");
        parse(&format!("{second}group='loader'\n")).unwrap();
        for fields in [
            "group=''",
            "group='   '",
            "group=1",
            "install_by_default=true",
            "install_by_default=false",
            "group='loader'\ninstall_by_default='true'",
            "group='loader'\ninstall_by_default=true",
            "group='loader'\noptional=true",
        ] {
            assert!(
                parse(&format!("{second}{fields}\n")).is_err(),
                "{scope}: {fields}"
            );
        }
        for rule in [
            "kind='requires'\nguid=' FIXTURE_LOADER_A '",
            "kind='requires'\nmapid='example.map'",
            "kind='requires'\nfilename='loader.dll'",
            "kind='conflicts'\nguid='fixture_loader_b'",
            "kind='compatible'\nguid='fixture_loader_b'",
        ] {
            let text = format!("{first}{header}\n{rule}\ngroup='loader'\n");
            assert!(parse(&text).is_err(), "{scope}: {rule}");
        }
    }
}

#[test]
fn map_sources_validate_dependency_groups_in_each_rule_scope() {
    let location = crate::repository_sources::SourceLocation::parse("index.toml").unwrap();
    let parse =
        |text: &str| crate::map_sources::parse_document(text, &location, &Default::default());
    let source = r#"[[maps]]
name_i18n.zh-CN = "地图"
provider = "github"
username = "example"
repository = "map"
author = "example"
level_set_name = "map"
[[maps.asset_rules]]
type = "exact"
value = "map.zip"
"#;
    let primary =
        "kind='requires'\nguid='fixture.loader.a'\ngroup='loader'\ninstall_by_default=true\n";
    let default = format!("[[maps.relations.default.rules]]\n{primary}");
    let versioned = format!(
        "[[maps.relations.by_version]]\nversion = '>=2'\n[[maps.relations.by_version.rules]]\n{primary}"
    );
    // Reusing the same group and GUID is legal in another rule scope.
    let document = parse(&format!("{source}{default}{versioned}")).unwrap();
    assert!(document.maps[0].relations[0].install_by_default);
    assert_eq!(
        document.maps[0].release_relations[0].relations[0].group,
        "loader"
    );

    for (scope, rules) in [("default", default), ("by_version", versioned)] {
        for invalid in [
            "kind='requires'\nguid=' FIXTURE.LOADER.A '\ngroup='loader'",
            "kind='requires'\nguid='fixture.loader.b'\ngroup='loader'\ninstall_by_default=true",
            "kind='requires'\nguid='fixture.loader.b'\ngroup='loader'\noptional=true",
            "kind='requires'\nguid='fixture.loader.b'\ninstall_by_default=false",
            "kind='conflicts'\nguid='fixture.loader.b'\ngroup='loader'",
            "kind='compatible'\nguid='fixture.loader.b'\ngroup='loader'",
            "kind='requires'\nfilename='loader.dll'\ngroup='loader'",
            "kind='requires'\nmapid='example.map'\ngroup='loader'",
        ] {
            let text = format!("{source}{rules}[[maps.relations.{scope}.rules]]\n{invalid}\n");
            assert!(parse(&text).is_err(), "{scope}: {invalid}");
        }
    }
}

#[test]
fn repository_source_does_not_require_bundle_metadata() {
    let text = r#"
[[mods]]
name = "Example"
name_i18n.zh-CN = "Example"
group_i18n.zh-CN = ""
note_i18n.zh-CN = "**Example** repository"
provider = "gitee"
username = "example"
repository = "release"
channel = "all"
install_target = "BepInEx/plugins"
note = """
**Example** repository
"""
plugin_guid = "com.example.plugin"
download_threads = 1
enabled = true

[[mods.asset_rules]]
type = "exact"
value = "Example.dll"
"#;
    let location = crate::repository_sources::SourceLocation::parse("source.toml").unwrap();
    let document =
        crate::repository_sources::parse_document(text, &location, &Default::default()).unwrap();
    assert_eq!(document.repositories.len(), 1);
    assert_eq!(document.repositories[0].name, "Example");
}

#[test]
fn source_rejects_invalid_bundled_plugin_guids() {
    let location = crate::repository_sources::SourceLocation::parse("source.toml").unwrap();
    for (primary, bundled, error) in [
        (
            "",
            r#"["com.example.helper"]"#,
            "config.bundledPluginPrimaryRequired",
        ),
        (
            "com.example.mod",
            r#"[" "]"#,
            "config.bundledPluginGuidInvalid",
        ),
        (
            "com.example.mod",
            r#"["control\tcharacter"]"#,
            "config.bundledPluginGuidInvalid",
        ),
        (
            "com.example.mod",
            r#"[" COM.EXAMPLE.MOD "]"#,
            "config.bundledPluginGuidInvalid",
        ),
        (
            "com.example.mod",
            r#"[" COM.EXAMPLE.HELPER ", "com.example.helper"]"#,
            "config.bundledPluginGuidInvalid",
        ),
    ] {
        let text = super::REGION_REPOSITORY.replace(
            "plugin_guid = \"com.example.regional-mod\"",
            &format!("plugin_guid = \"{primary}\"\nbundled_plugin_guids = {bundled}"),
        );
        let result =
            crate::repository_sources::parse_document(&text, &location, &Default::default());
        assert!(result.unwrap_err().to_string().contains(error), "{text}");
    }
}

#[test]
fn repository_source_can_declare_child_sources() {
    let text = r#"
[[mod_sources]]
id = "azhe-Others"
nickname = "Azhe的其他MOD仓库源"
url = "https://example.com/others.oc2repo.toml"
builtin = true
"#;
    let location = crate::repository_sources::SourceLocation::parse("source.toml").unwrap();
    let document =
        crate::repository_sources::parse_document(text, &location, &Default::default()).unwrap();
    assert!(document.repositories.is_empty());
    assert_eq!(document.repository_sources.len(), 1);
    assert_eq!(document.repository_sources[0].id, "azhe-Others");
    assert_eq!(document.repository_sources[0].builtin, Some(true));
}

#[test]
fn unsafe_install_target_is_rejected() {
    let result = validate_mod_repository(&ModRepositoryExport {
        replaces: Vec::new(),
        repository_group: None,
        cross_region_for: None,
        release_asset_digests: Default::default(),
        release_prerelease_metadata: Default::default(),
        network_plan: Default::default(),
        kind: Default::default(),
        name: "bad".into(),
        name_i18n: std::collections::BTreeMap::new(),
        group: String::new(),
        group_i18n: std::collections::BTreeMap::new(),
        provider: Provider::Github,
        username: "a".into(),
        repository: "b".into(),
        download_mode: ModDownloadMode::Release,
        branch: String::new(),
        file_path: String::new(),
        region: None,
        platform: None,
        channel: Channel::Stable,
        asset_rules: vec![AssetRule {
            rule_type: AssetRuleType::Exact,
            value: "a.zip".into(),
        }],
        install_target: "../plugins".into(),
        note: String::new(),
        note_i18n: std::collections::BTreeMap::new(),
        plugin_guid: String::new(),
        local_product_name: String::new(),
        local_original_filename: String::new(),
        bundled_plugin_guids: Vec::new(),
        relations: Vec::new(),
        release_relations: Vec::new(),
        version_regex: String::new(),
        max_release_count: 10,
        download_threads: 1,
        enabled: true,
        source_id: None,
    });
    assert!(result.is_err());
}

#[test]
fn repository_file_mode_does_not_require_release_asset_rules() {
    let valid = r#"
name = "Many Recipes"
provider = "github"
username = "gua248"
repository = "Overcooked2-ManyRecipes"
download_mode = "repository_file"
branch = "master"
file_path = "bin/Release/OC2ManyRecipes.dll"
install_target = "BepInEx/plugins"
enabled = true
"#;
    let repository: ModRepositoryExport = toml::from_str(valid).unwrap();
    assert!(validate_mod_repository(&repository).is_ok());
    assert_eq!(repository.channel, Channel::All);

    let missing_branch = valid.replace("branch = \"master\"\n", "");
    let repository: ModRepositoryExport = toml::from_str(&missing_branch).unwrap();
    assert!(validate_mod_repository(&repository).is_err());

    let repository: ModRepositoryExport = toml::from_str(valid).unwrap();
    for path in ["bin/*.dll", "bin/MOD?.dll", "../MOD.dll", "bin/./MOD.dll"] {
        let mut invalid = repository.clone();
        invalid.file_path = path.into();
        assert!(
            validate_mod_repository(&invalid).is_err(),
            "accepted {path}"
        );
    }
    let mut invalid = repository;
    invalid.asset_rules.push(AssetRule {
        rule_type: AssetRuleType::Regex,
        value: ".*\\.dll".into(),
    });
    assert!(validate_mod_repository(&invalid).is_err());
}
