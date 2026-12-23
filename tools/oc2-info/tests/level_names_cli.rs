use serde_json::{Value, json};
use std::ffi::OsStr;
use std::process::Command;

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oc2-info"));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("OC2_MAP_") {
            command.env_remove(key);
        }
    }
    command
}

fn stdout(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn info_output(path: &OsStr, options: &[&str]) -> String {
    stdout(cli().arg("--info").arg(path).args(options))
}

fn declaration_table(declaration: &str) -> toml::Table {
    let declaration = declaration.replace("\r\n", "\n");
    let body = declaration
        .strip_prefix("<!-- oc2-map\n")
        .and_then(|text| text.trim_end().strip_suffix("-->"))
        .unwrap();
    toml::from_str(body).unwrap()
}

#[test]
fn relations_for_rejects_missing_invalid_duplicate_and_empty_groups() {
    for (args, code, message) in [
        (&["--relations-for"][..], 2, "缺少地图版本区间"),
        (&["--relations-for", "*"][..], 1, "不限版本"),
        (&["--relations-for", ""][..], 1, "不限版本"),
        (
            &["--relations-for", ">=1", "--relations-for", ">= 1"][..],
            1,
            "写了两次",
        ),
        (
            &["--info", "not-read", "--relations-for", ">=1"][..],
            2,
            "至少需要一条关系",
        ),
    ] {
        let output = cli().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
}

#[test]
fn invalid_cli_options_fail_before_reading_info() {
    for args in [
        &["--latest"][..],
        &["--latest", "--asset-version", "2", "1"],
        &["--asset-version", "2", "--requires", "--guid", "a.b"],
        &["--asset-version", "2", "1", "--json"],
        &["--mapid", "current", "--mapid", "other"],
        &["--requires", "a.b"],
        &["--requires", "--guid", "a.b", "--mapid", "target"],
        &["--compatible", "--mapid", "a", "--filename", "old.dll"],
        &["--conflicts", "--filename", "old.dll", "--version", "*"],
        &["--requires", "--guid", "a.b", "--hash", "bad"],
    ] {
        let output = cli()
            .args(["--info", "not-read"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn dependency_group_cli_and_ci_validate_complete_default_and_versioned_sets() {
    let env =
        r#"[{"kind":"requires","guid":"solo.manual","group":"solo","install_by_default":true}]"#;
    let default = ["--requires", "--guid", "solo.catalog", "--group", "solo"];
    let version = [
        "--relations-for",
        ">=2",
        "--requires",
        "--guid",
        "solo.manual",
        "--group",
        "solo",
    ];
    let cases = [
        (
            vec![
                "--requires",
                "--guid",
                "solo.catalog",
                "--install-by-default",
            ],
            "[]",
            "必须与 group",
        ),
        (
            vec!["--requires", "--mapid", "other.map", "--group", "solo"],
            "[]",
            "requires + guid",
        ),
        (
            vec!["--conflicts", "--guid", "solo.catalog", "--group", "solo"],
            "[]",
            "requires + guid",
        ),
        (
            [&default[..], &["--install-by-default"]].concat(),
            env,
            "最多只能有一个",
        ),
        (
            [&default[..], &["--optional"]].concat(),
            env,
            "optional 必须一致",
        ),
        (
            [
                &version[..],
                &["--requires", "--guid", "SOLO.MANUAL", "--group", "solo"],
            ]
            .concat(),
            "[]",
            "不能重复声明",
        ),
        (
            vec![],
            r#"[{"kind":"requires","guid":"solo.manual","install_by_default":false}]"#,
            "必须与 group",
        ),
        (
            vec![],
            r#"[{"kind":"requires","guid":"solo.manual","group":" \t"}]"#,
            "group 不能为空",
        ),
    ];
    for (args, env, message) in cases {
        let output = cli()
            .args(["--info", "not-read"])
            .args(&args)
            .env("OC2_MAP_RELATIONS", env)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?} {env}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(message), "{args:?} {env}: {stderr}");
    }
}

#[cfg(feature = "bundle-recompression")]
#[test]
fn print_keeps_valid_dependency_groups_and_rejects_invalid_sets_in_both_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("release.md");
    for (prefix, scope) in [
        ("", "default"),
        ("[[relations.by_version]]\nversion = '>=2'\n", "by_version"),
    ] {
        let valid = format!(
            r#"<!-- oc2-map
level_set_name = "X"
{prefix}[[relations.{scope}.rules]]
kind = "requires"
guid = "solo.manual"
group = "solo"
[[relations.{scope}.rules]]
kind = "requires"
guid = "solo.catalog"
group = "solo"
install_by_default = true
-->
"#
        );
        std::fs::write(&note, &valid).unwrap();
        let printed = stdout(cli().arg("--print").arg(&note));
        assert_eq!(declaration_table(&printed), declaration_table(&valid));

        let invalid = valid.replace("guid = \"solo.manual\"", "guid = \"SOLO.CATALOG\"");
        std::fs::write(&note, invalid).unwrap();
        let output = cli().arg("--print").arg(&note).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(&format!("relations.{scope}")), "{stderr}");
        assert!(stderr.contains("不能重复声明"), "{stderr}");
    }
}

#[cfg(feature = "bundle-recompression")]
#[test]
#[ignore = "requires OC2_INFO_CHANMAO pointing to a real info file"]
fn real_info_dependency_groups_from_ci_and_versioned_cli_round_trip() {
    let path = std::env::var_os("OC2_INFO_CHANMAO").expect("OC2_INFO_CHANMAO must be set");
    let declaration = stdout(cli().arg("--info").arg(&path)
        .env("OC2_MAP_RELATIONS", r#"[
            {"kind":"requires","guid":"solo.manual","group":"solo_chop_speed","install_by_default":false},
            {"kind":"requires","guid":"SOLO.CATALOG","group":"solo_chop_speed","version":"<2"}
        ]"#)
        .args([
            "--requires", "--guid", "solo.catalog", "--group", "solo_chop_speed", "--install-by-default",
            "--relations-for", ">=2", "--requires", "--guid", "solo.manual", "--group", "solo_chop_speed", "--optional",
            "--requires", "--guid", "solo.catalog", "--group", "solo_chop_speed", "--optional", "--install-by-default",
        ]));
    let table = declaration_table(&declaration);
    assert_eq!(
        serde_json::to_value(&table["relations"]).unwrap(),
        json!({
            "default": {"rules": [
                {"kind":"requires","guid":"solo.manual","group":"solo_chop_speed","install_by_default":false},
                {"kind":"requires","guid":"solo.catalog","group":"solo_chop_speed","install_by_default":true}
            ]},
            "by_version": [{"version": ">=2", "rules": [
                {"kind":"requires","guid":"solo.manual","group":"solo_chop_speed","optional":true},
                {"kind":"requires","guid":"solo.catalog","group":"solo_chop_speed","optional":true,"install_by_default":true}
            ]}]
        })
    );
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("release.md");
    std::fs::write(&note, &declaration).unwrap();
    assert_eq!(stdout(cli().arg("--print").arg(&note)), declaration);
}

#[cfg(feature = "bundle-recompression")]
#[test]
#[ignore = "requires OC2_INFO_CHANMAO pointing to the real 3.1.1 info_chanmao"]
fn real_chanmao_scoped_relations_generate_nested_tables_and_round_trip() {
    let path = std::env::var_os("OC2_INFO_CHANMAO").expect("OC2_INFO_CHANMAO must be set");
    let hash = "aB".repeat(32);
    let declaration = info_output(
        &path,
        &[
            "--mapid",
            "community.chanmao",
            "--asset-version",
            "4.0",
            "3.0",
            "--asset-version",
            "3.1.1",
            "3.1.1",
            "--requires",
            "--guid",
            "dev.gua.overcooked.diylevel",
            "--version",
            ">=0.10.0",
            "--relations-for",
            ">=1.0,<=2.0",
            "--requires",
            "--guid",
            "dev.gua.overcooked.diylevel",
            "--version",
            ">=0.11.0,<=0.12.0",
            "--conflicts",
            "--mapid",
            "community.old",
            "--version",
            "<2.0",
            "--conflicts",
            "--filename",
            "old-layout.json",
            "--location",
            "BepInEx/plugins/Legacy",
            "--hash",
            &hash,
            "--relations-for",
            ">2.0",
            "--requires",
            "--guid",
            "dev.gua.overcooked.diylevel",
            "--version",
            ">=0.12.1",
        ],
    );
    assert_eq!(
        declaration
            .matches("\n[[relations.default.rules]]\n")
            .count(),
        1
    );
    assert_eq!(
        declaration.matches("\n[[relations.by_version]]\n").count(),
        2
    );
    assert_eq!(
        declaration
            .matches("\n[[relations.by_version.rules]]\n")
            .count(),
        4
    );
    let table = declaration_table(&declaration);
    assert_eq!(table["mapid"].as_str(), Some("community.chanmao"));
    assert_eq!(
        serde_json::to_value(&table["asset_versions"]).unwrap(),
        json!([
            {"mapset_version":"4.0", "info_version":"3.0"},
            {"mapset_version":"3.1.1", "info_version":"3.1.1"}
        ])
    );
    let relations = &table["relations"];
    assert_eq!(
        relations["default"]["rules"][0]["version"].as_str(),
        Some(">=0.10.0")
    );
    assert_eq!(
        serde_json::to_value(&relations["by_version"]).unwrap(),
        json!([
            {"version":">=1.0,<=2.0", "rules":[
                {"kind":"requires", "guid":"dev.gua.overcooked.diylevel", "version":">=0.11.0,<=0.12.0"},
                {"kind":"conflicts", "mapid":"community.old", "version":"<2.0"},
                {"kind":"conflicts", "filename":"old-layout.json", "location":["BepInEx/plugins/Legacy"], "hash":hash.to_ascii_lowercase()}
            ]},
            {"version":">2.0", "rules":[
                {"kind":"requires", "guid":"dev.gua.overcooked.diylevel", "version":">=0.12.1"}
            ]}
        ])
    );
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("release.md");
    std::fs::write(&note, &declaration).unwrap();
    assert_eq!(stdout(cli().arg("--print").arg(&note)), declaration);
}

#[test]
#[ignore = "requires OC2_INFO_CHANMAO pointing to the real 3.1.1 info_chanmao"]
fn real_chanmao_info_outputs_matching_bilingual_level_names() {
    let path = std::env::var_os("OC2_INFO_CHANMAO").expect("OC2_INFO_CHANMAO must be set");
    let expected_names = json!([
        { "name": "chanmao_1", "name_zh": "包子管饱喝粥养胃" },
        { "name": "s_chanmao_2", "name_zh": "请选择你的主食" },
        { "name": "s_chanmao_3", "name_zh": "咪香晨食坊" },
    ]);

    let json_output = info_output(&path, &["--json"]);
    let facts: Value = serde_json::from_str(&json_output).unwrap();
    assert_eq!(facts["name"], "chanmao");
    assert_eq!(facts["name_zh"], "“馋猫”早餐铺");
    assert_eq!(facts["version"], "3.1.1");
    assert_eq!(facts["latest_info_version"], facts["version"]);
    assert!(facts.get("mapid").is_none());
    let explicit: Value =
        serde_json::from_str(&info_output(&path, &["--mapid", "Community.Cat", "--json"])).unwrap();
    assert_eq!(explicit["mapid"], "Community.Cat");
    assert_eq!(facts["level_names"], expected_names);
    let levels = facts["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[1]["name"], "s_chanmao_2");
    assert_eq!(levels[1]["name_zh"], "请选择你的主食");
    assert_eq!(levels[1]["scene_name"], "s_chanmao_2");
    assert_eq!(levels[1]["min_order_count"], 2);
    assert_eq!(levels[1]["max_order_count"], 7);

    let note = stdout(
        cli()
            .arg("--info")
            .arg(&path)
            .env("OC2_MAP_LATEST_VERSION", "999"),
    );
    let parsed = declaration_table(&note);
    assert_eq!(parsed["latest_mapset_version"].as_str(), Some("999"));
    assert_eq!(parsed["latest_info_version"].as_str(), Some("3.1.1"));
    let explicit = stdout(
        cli()
            .arg("--info")
            .arg(&path)
            .env("OC2_MAP_LATEST_VERSION", "999")
            .args(["--latest", "3.1.2"]),
    );
    let explicit = declaration_table(&explicit);
    assert_eq!(explicit["latest_mapset_version"].as_str(), Some("3.1.2"));
    assert_eq!(explicit["latest_info_version"].as_str(), Some("3.1.1"));
    assert!(!parsed.contains_key("mapid"));
    assert!(!parsed.contains_key("asset_versions"));
    assert_eq!(parsed["level_set_name"].as_str(), Some("chanmao"));
    assert_eq!(parsed["level_set_name_zh"].as_str(), Some("“馋猫”早餐铺"));
    assert_eq!(
        serde_json::to_value(&parsed["level_names"]).unwrap(),
        expected_names
    );
}

#[cfg(feature = "bundle-recompression")]
#[test]
#[ignore = "requires OC2_INFO_CHANMAO pointing to the real 3.1.1 info_chanmao"]
fn real_chanmao_relations_from_cli_and_ci_round_trip() {
    let path = std::env::var_os("OC2_INFO_CHANMAO").expect("OC2_INFO_CHANMAO must be set");
    let hash = "aB".repeat(32);
    let strict_hash = "cD".repeat(32);
    let declaration = stdout(
        cli()
            .arg("--info")
            .arg(&path)
            .args([
                "--asset", "chan_v${version}.zip",
                "--requires", "--guid", "example.base", "--version", ">=2.0",
                "--requires", "--mapid", "Community.Music", "--version", ">=0.69",
                "--requires", "--filename", "music.bundle", "--hash", &strict_hash,
                "--compatible", "--guid", "cli.extra", "--version", ">=1",
                "--compatible", "--mapid", "community.future", "--version", ">=1.0",
                "--conflicts", "--guid", "legacy.loader", "--version", "*", "--location", r"BepInEx\plugins\Legacy",
                "--conflicts", "--filename", "common-old", "--location", r"BepInEx\plugins\Legacy",
                "--conflicts", "--mapid", "community.legacy", "--version", ">=1.0,<2.0",
                "--location", "BepInEx/plugins/DIYLevel/levels", "--location", "BepInEx/plugins/Legacy/levels",
                "--conflicts", "--filename", "obsolete.json", "--location", "BepInEx/plugins/Legacy", "--location", "BepInEx/plugins/Other", "--hash", &strict_hash,
                "--conflicts", "--filename", "release-old",
                "--conflicts", "--mapid", "community.another",
                "--conflicts", "--filename", "obsolete.json", "--location", "BepInEx/plugins/Legacy", "--location", "BepInEx/plugins/Other", "--hash", &hash,
            ])
            .env("OC2_MAP_REQUIRES", r#"{"example.base":">=1.0","legacy.bounds":{"min_version":"1.0","max_version":"1.9"}}"#)
            .env("OC2_MAP_COMPATIBLE", r#"{"legacy.suggested":{"version":"<5","prerelease":false}}"#)
            .env("OC2_MAP_RELATIONS", r#"[
                {"kind":"requires","guid":"Example.BASE","version":"<2.0"},
                 {"kind":"requires","mapid":" community.dest ","version":">=1.0"},
                 {"kind":"requires","mapid":"community.music","version":"<0.69"},
                 {"kind":"conflicts","filename":"common-old","location":["BepInEx/plugins/Legacy","BepInEx/plugins/Archive"]},
                 {"kind":"conflicts","filename":"obsolete.json","location":"BepInEx/plugins/Legacy"},
                {"kind":"conflicts","filename":"BundledDependency.dll"},
                {"kind":"requires","filename":"extra.bundle","location":["BepInEx/plugins/Cache","BepInEx/plugins/Other"]}
            ]"#)
            .env("OC2_MAP_CONFLICTS", json!({"previous.json": {
                "filepath": "BepInEx/plugins/Legacy/renamed.json", "hash": hash
            }}).to_string()),
    );
    let table = declaration_table(&declaration);
    assert!(!table.contains_key("requires"));
    assert!(!table.contains_key("compatible"));
    assert!(!table.contains_key("release_relations"));
    let default = &table["relations"]["default"];
    assert_eq!(
        declaration
            .matches("\n[[relations.default.rules]]\n")
            .count(),
        default["rules"].as_array().unwrap().len()
    );
    assert_eq!(
        serde_json::to_value(&default["rules"]).unwrap(),
        json!([
            {"kind":"requires","guid":"example.base","version":">=2.0"},
            {"kind":"requires","guid":"legacy.bounds","version":">=1.0,<=1.9"},
            {"kind":"compatible","guid":"cli.extra","version":">=1"},
            {"kind":"compatible","guid":"legacy.suggested","version":"<5","prerelease":false},
             {"kind":"conflicts","guid":"legacy.loader","version":"*","location":["BepInEx/plugins/Legacy"]},
             {"kind":"requires","mapid":"community.dest","version":">=1.0"},
             {"kind":"conflicts","filename":"common-old","location":["BepInEx/plugins/Archive"]},
             {"kind":"conflicts","filename":"BundledDependency.dll","location":["BepInEx/plugins"]},
             {"kind":"requires","filename":"extra.bundle","location":["BepInEx/plugins/Cache","BepInEx/plugins/Other"]},
             {"kind":"requires","mapid":"Community.Music","version":">=0.69"},
             {"kind":"requires","filename":"music.bundle","location":["BepInEx/plugins"],"hash":strict_hash.to_ascii_lowercase()},
             {"kind":"compatible","mapid":"community.future","version":">=1.0"},
             {"kind":"conflicts","filename":"common-old","location":["BepInEx/plugins/Legacy"]},
             {"kind":"conflicts","mapid":"community.legacy","version":">=1.0,<2.0",
              "location":["BepInEx/plugins/DIYLevel/levels", "BepInEx/plugins/Legacy/levels"]},
             {"kind":"conflicts","filename":"obsolete.json","location":["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"],"hash":strict_hash.to_ascii_lowercase()},
             {"kind":"conflicts","filename":"release-old","location":["BepInEx/plugins"]},
             {"kind":"conflicts","mapid":"community.another"},
             {"kind":"conflicts","filename":"obsolete.json","location":["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"],"hash":hash.to_ascii_lowercase()}
        ])
    );
    assert_eq!(
        serde_json::to_value(&default["file_conflicts"]).unwrap(),
        json!([{"filename":"previous.json", "filepath":"BepInEx/plugins/Legacy/renamed.json","hash":hash}])
    );
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("release.md");
    std::fs::write(&note, &declaration).unwrap();
    let printed = stdout(
        cli()
            .arg("--print")
            .arg(&note)
            .env("OC2_MAP_RELATIONS", "invalid JSON"),
    );
    assert_eq!(printed, declaration);
    assert_eq!(std::fs::read_to_string(&note).unwrap(), declaration);
}
