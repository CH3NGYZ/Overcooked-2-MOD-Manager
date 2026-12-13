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
    let author = facts["author"].as_str().unwrap().trim();
    assert_eq!(facts["mapid"], format!("{author}|chanmao|“馋猫”早餐铺"));
    assert_eq!(facts["level_names"], expected_names);
    let levels = facts["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[1]["name"], "s_chanmao_2");
    assert_eq!(levels[1]["name_zh"], "请选择你的主食");
    assert_eq!(levels[1]["scene_name"], "s_chanmao_2");
    assert_eq!(levels[1]["min_order_count"], 2);
    assert_eq!(levels[1]["max_order_count"], 7);

    let parsed = declaration_table(&info_output(&path, &[]));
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
                 "--requires", "example.base", ">=2.0",
                 "--requires", "Author | Music Collection | 音乐集", ">=0.69",
                 "--requires", "filename:music.bundle", "--hash", &strict_hash,
                 "--compatible", "cli.extra", ">=1",
                 "--compatible", "Author | Future Map | 新地图", ">=1.0",
                 "--conflicts", "legacy.loader", "*", r"BepInEx\plugins\Legacy",
                 "--conflicts", "common-old", r"BepInEx\plugins\Legacy\common-old",
                 "--conflicts", "Author | Legacy Map | 旧地图", ">=1.0,<2.0",
                 "BepInEx/plugins/DIYLevel/levels", "BepInEx/plugins/Legacy/levels",
                 "--conflicts", "filename:obsolete.json", "BepInEx/plugins/Legacy", "BepInEx/plugins/Other", "--hash", &strict_hash,
                 "--conflicts", "release-old", "BepInEx/plugins/release-old",
                 "--conflicts", "bundle-alias", "BepInEx/plugins/Legacy/bundle", &hash,
                 "--conflicts", "|Another Map|另一张地图",
                 "--conflicts", "filename:obsolete.json", "BepInEx/plugins/Legacy", "BepInEx/plugins/Other", "--hash", &hash,
            ])
            .env("OC2_MAP_REQUIRES", r#"{"example.base":">=1.0","legacy.bounds":{"min_version":"1.0","max_version":"1.9"}}"#)
            .env("OC2_MAP_COMPATIBLE", r#"{"legacy.suggested":{"version":"<5","prerelease":false}}"#)
            .env("OC2_MAP_RELATIONS", r#"[
                {"kind":"requires","guid":"Example.BASE","version":"<2.0"},
                 {"kind":"requires","mapid":" NEW | DEST | 中文 ","version":">=1.0"},
                 {"kind":"requires","mapid":"author|music collection|音乐集","version":"<0.69"},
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
    assert_eq!(
        declaration.matches("\n[[relations]]\n").count(),
        table["relations"].as_array().unwrap().len()
    );
    assert_eq!(
        serde_json::to_value(&table["relations"]).unwrap(),
        json!([
            {"kind":"requires","guid":"example.base","version":">=2.0"},
            {"kind":"requires","guid":"legacy.bounds","version":">=1.0,<=1.9"},
            {"kind":"compatible","guid":"cli.extra","version":">=1"},
            {"kind":"compatible","guid":"legacy.suggested","version":"<5","prerelease":false},
             {"kind":"conflicts","filename":"common-old","location":["BepInEx/plugins/Legacy"]},
             {"kind":"conflicts","guid":"legacy.loader","version":"*","location":["BepInEx/plugins/Legacy"]},
             {"kind":"conflicts","filename":"release-old","location":["BepInEx/plugins"]},
             {"kind":"requires","mapid":"NEW|DEST|中文","version":">=1.0"},
             {"kind":"conflicts","filename":"common-old","location":["BepInEx/plugins/Archive"]},
             {"kind":"conflicts","filename":"BundledDependency.dll","location":["BepInEx/plugins"]},
             {"kind":"requires","filename":"extra.bundle","location":["BepInEx/plugins/Cache","BepInEx/plugins/Other"]},
             {"kind":"requires","mapid":"Author|Music Collection|音乐集","version":">=0.69"},
             {"kind":"requires","filename":"music.bundle","location":["BepInEx/plugins"],"hash":strict_hash.to_ascii_lowercase()},
             {"kind":"compatible","mapid":"Author|Future Map|新地图","version":">=1.0"},
             {"kind":"conflicts","mapid":"Author|Legacy Map|旧地图","version":">=1.0,<2.0",
              "location":["BepInEx/plugins/DIYLevel/levels", "BepInEx/plugins/Legacy/levels"]},
             {"kind":"conflicts","filename":"obsolete.json","location":["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"],"hash":strict_hash.to_ascii_lowercase()},
             {"kind":"conflicts","mapid":"|Another Map|另一张地图"},
             {"kind":"conflicts","filename":"obsolete.json","location":["BepInEx/plugins/Legacy", "BepInEx/plugins/Other"],"hash":hash.to_ascii_lowercase()}
        ])
    );
    assert_eq!(
        serde_json::to_value(&table["conflicts"]).unwrap(),
        json!({
            "bundle-alias": {"filepath":"BepInEx/plugins/Legacy/bundle","hash":hash},
            "previous.json": {"filepath":"BepInEx/plugins/Legacy/renamed.json","hash":hash}
        })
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
