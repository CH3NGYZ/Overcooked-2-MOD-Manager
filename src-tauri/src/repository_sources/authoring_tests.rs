use super::{SourceLocation, parse_document};
use crate::map_sources;

#[test]
fn sources_and_versioned_rules_stay_with_their_owners() {
    let location = SourceLocation::parse("index.toml").unwrap();
    for kind in ["mod", "map"] {
        let mut text = format!(
            r#"type = "{kind}"
[[{kind}_sources]]
id = "child"
url = "child.toml"
[{kind}_sources.nickname_i18n]
zh-CN = "子源"
"#
        );
        for name in ["a", "b"] {
            let fields = if kind == "mod" {
                r#"group_i18n.zh-CN = ""
note_i18n.zh-CN = ""
install_target = "BepInEx/plugins"
enabled = true"#
                    .to_string()
            } else {
                format!("author = 'example'\nlevel_set_name = '{name}'")
            };
            text.push_str(&format!(
                r#"[[{kind}s]]
name_i18n.zh-CN = "{name}"
provider = "github"
username = "example"
repository = "{name}"
{fields}
[[{kind}s.asset_rules]]
type = "exact"
value = "{name}.zip"
[[{kind}s.relations.default.rules]]
kind = "requires"
guid = "default.{name}"
[[{kind}s.relations.by_version]]
version = ">=2"
[[{kind}s.relations.by_version.rules]]
kind = "requires"
guid = "override.{name}"
"#
            ));
        }
        let rows: Vec<_> = if kind == "mod" {
            let doc = parse_document(&text, &location, &Default::default()).unwrap();
            assert_eq!(doc.repository_sources[0].nickname, "子源");
            doc.repositories
                .into_iter()
                .map(|r| (r.repository, r.relations, r.release_relations))
                .collect()
        } else {
            let doc = map_sources::parse_document(&text, &location, &Default::default()).unwrap();
            assert_eq!(doc.map_sources[0].nickname, "子源");
            doc.maps
                .into_iter()
                .map(|r| (r.repository, r.relations, r.release_relations))
                .collect()
        };
        assert_eq!(rows.len(), 2);
        for (name, defaults, groups) in rows {
            assert_eq!(defaults.len(), 1);
            assert_eq!(defaults[0].guid, format!("default.{name}"));
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].relations[0].guid, format!("override.{name}"));
        }
    }
}

#[test]
fn documents_reject_old_or_misplaced_tables_even_alongside_a_valid_source() {
    let location = SourceLocation::parse("index.toml").unwrap();
    for (kind, other) in [("mod", "map"), ("map", "mod")] {
        let prefix = format!(
            "[[{kind}_sources]]\nid='child'\nurl='child.toml'\nnickname_i18n.zh-CN='子源'\n"
        );
        for header in [
            "repository_sources",
            "repositories",
            "relations.default.rules",
            "release_relations",
            &format!("{other}_sources"),
            &format!("{other}s"),
            &format!("{kind}_sources.relations.default.rules"),
        ] {
            let text = format!("{prefix}[[{header}]]\n");
            let error = if kind == "mod" {
                parse_document(&text, &location, &Default::default()).unwrap_err()
            } else {
                map_sources::parse_document(&text, &location, &Default::default()).unwrap_err()
            };
            assert!(
                error.to_string().contains("source.tomlInvalid"),
                "{header}: {error}"
            );
        }
    }
}
