use super::*;

#[test]
fn official_channels_resolve_children_in_the_selected_remote_repository() {
    let text =
        "[[mod_sources]]\nid = \"mods\"\nnickname = \"MODs\"\nurl = \"mods/mods-gua.toml\"\n";
    for (region, expected) in [
        (
            crate::config::REGION_CHINESE_MAINLAND,
            crate::models::DataProvider::Gitcode.document("mods/mods-gua.toml"),
        ),
        (
            crate::config::REGION_INTERNATIONAL,
            crate::models::DataProvider::Github.document("mods/mods-gua.toml"),
        ),
    ] {
        let location = SourceLocation::parse(
            &crate::models::DataProvider::for_region(region).document("mods.toml"),
        )
        .unwrap();
        let document = parse_document(text, &location, &Default::default()).unwrap();
        assert_eq!(document.repository_sources[0].url, expected);
    }
}

#[test]
fn source_declarations_keep_order_and_resolve_relative_urls() {
    let text = r#"
[[mod_sources]]
id = "second"
nickname = "Second"
url = "second.toml"
builtin = "false"
[[mod_sources]]
id = "first"
nickname = "First"
url = "first.toml"
builtin = true
"#;
    let location = SourceLocation::parse("https://example.com/sources/index.toml").unwrap();
    let document = parse_document(text, &location, &Default::default()).unwrap();
    assert_eq!(document.repository_sources[0].id, "second");
    assert_eq!(
        document.repository_sources[0].url,
        "https://example.com/sources/second.toml"
    );
    assert_eq!(document.repository_sources[0].builtin, Some(false));
    assert_eq!(document.repository_sources[1].id, "first");
    assert_eq!(document.repository_sources[1].builtin, Some(true));
    assert!(
        parse_document(
            &text.replace("\"false\"", "\"invalid\""),
            &location,
            &Default::default()
        )
        .is_err()
    );
    assert!(
        parse_document(
            "[session-id] Repository or file not found",
            &location,
            &Default::default()
        )
        .is_err()
    );
}

#[test]
fn repositories_require_chinese_translations_and_ignore_raw_metadata() {
    let location = SourceLocation::parse("index.toml").unwrap();
    let document_for = |metadata: &str| {
        format!(
            "[[mods]]\n{metadata}\nprovider = \"github\"\nusername = \"example\"\nrepository = \"mod\"\ninstall_target = \"BepInEx/plugins\"\nenabled = true\nasset_rules = [{{ type = \"exact\", value = \"mod.dll\" }}]\n"
        )
    };
    let valid = document_for(
        "name = \"Raw name\"\nname_i18n.zh-CN = \"中文名称\"\ngroup = \"Raw group\"\ngroup_i18n.zh-CN = \"中文分组\"\nnote = \"Raw note\"\nnote_i18n.zh-CN = \"中文备注\"",
    );
    let parsed = parse_document(&valid, &location, &Default::default()).unwrap();
    let repo = &parsed.repositories[0];
    assert_eq!(repo.name, "中文名称");
    assert_eq!(repo.group, "中文分组");
    assert_eq!(repo.note, "中文备注");

    for (metadata, expected_error) in [
        (
            "name_i18n.zh-CN = \"名称\"\nnote_i18n.zh-CN = \"\"",
            "config.missingGroupI18n",
        ),
        (
            "name_i18n.zh-CN = \"名称\"\ngroup_i18n.zh-CN = \"\"",
            "config.missingNoteI18n",
        ),
        (
            "name_i18n.zh-CN = \"\"\ngroup_i18n.zh-CN = \"\"\nnote_i18n.zh-CN = \"\"",
            "config.emptyNameI18n",
        ),
        (
            "name = \"Raw only\"\ngroup_i18n.zh-CN = \"\"\nnote_i18n.zh-CN = \"\"",
            "config.missingNameI18n",
        ),
    ] {
        let error =
            parse_document(&document_for(metadata), &location, &Default::default()).unwrap_err();
        assert!(error.to_string().contains(expected_error), "{error}");
    }
}

/*
 * 昵称与 name / group / note 采用同一套多语言规则：
 *   · 只写多语言表（含 zh-CN）→ 直接用
 *   · 只写旧的单语 nickname → 折叠进 zh-CN（迁移兼容）
 *   · 两者都没有 → 报错，不产生空白昵称
 *
 * 旧实现允许「单语 + 空翻译表」，那是 `nickname_i18n.is_empty()`
 * 那条断言留下的行为；现在表里必须始终有 zh-CN。
 */
#[test]
fn source_nickname_uses_i18n_table_with_zh_cn_fallback() {
    let location = SourceLocation::parse("index.toml").unwrap();

    // 只有旧的单语字段：折叠进 zh-CN，镜像值同步
    let legacy = r#"
[[mod_sources]]
id = "mods"
nickname = "Fallback name"
url = "mods.toml"
"#;
    let document = parse_document(legacy, &location, &Default::default()).unwrap();
    let source = &document.repository_sources[0];
    assert_eq!(source.nickname, "Fallback name");
    assert_eq!(source.nickname_i18n["zh-CN"], "Fallback name");

    // 多语言表齐全：镜像值取 zh-CN，不取单语字段
    let translated = r#"
[[mod_sources]]
id = "mods"
nickname = "Ignored fallback"
url = "mods.toml"
[mod_sources.nickname_i18n]
zh-CN = "中文昵称"
zh-TW = "繁體暱稱"
en = "Translated name"
ko = "번역 이름"
"#;
    let document = parse_document(translated, &location, &Default::default()).unwrap();
    let source = &document.repository_sources[0];
    assert_eq!(source.nickname, "中文昵称", "镜像值应取 zh-CN");
    assert_eq!(source.nickname_i18n["en"], "Translated name");
    assert_eq!(source.nickname_i18n["ko"], "번역 이름");

    // 完全没有昵称 → 拒绝
    let missing = r#"
[[mod_sources]]
id = "mods"
url = "mods.toml"
"#;
    let error = parse_document(missing, &location, &Default::default()).unwrap_err();
    assert!(
        error.to_string().contains("source.idOrNicknameEmpty"),
        "{error}"
    );

    // 翻译表语言值类型错误仍然报错
    assert!(
        parse_document(
            &translated.replace("en = \"Translated name\"", "en = 1"),
            &location,
            &Default::default()
        )
        .is_err()
    );
}

/// 空白翻译项被丢弃，不会留下一个「看起来有、其实空」的语言键。
#[test]
fn blank_nickname_translations_are_dropped() {
    let location = SourceLocation::parse("index.toml").unwrap();
    let text = r#"
[[mod_sources]]
id = "mods"
url = "mods.toml"
[mod_sources.nickname_i18n]
zh-CN = "中文昵称"
en = "   "
"#;
    let document = parse_document(text, &location, &Default::default()).unwrap();
    assert_eq!(document.repository_sources[0].nickname_i18n.len(), 1);
    assert_eq!(document.repository_sources[0].nickname, "中文昵称");
}

#[test]
fn same_source_url_can_have_distinct_regional_names() {
    let text = r#"
[[mod_sources]]
id = "china"
nickname = "China"
url = "mods.toml"
region = "cn"
[mod_sources.nickname_i18n]
en = "China Mods"
[[mod_sources]]
id = "global"
nickname = "International"
url = "mods.toml"
region = "global"
[mod_sources.nickname_i18n]
en = "International Mods"
[[mod_sources]]
id = "china-duplicate"
nickname = "Duplicate"
url = "mods.toml"
region = "mainland-china"
"#;
    let location = SourceLocation::parse("https://example.com/index.toml").unwrap();
    let document = parse_document(text, &location, &Default::default()).unwrap();
    assert_eq!(document.repository_sources.len(), 2);
    assert_eq!(document.repository_sources[0].id, "china");
    assert_eq!(document.repository_sources[1].id, "global");
    assert_eq!(
        document.repository_sources[1].nickname_i18n["en"],
        "International Mods"
    );
}

#[test]
fn document_kind_and_network_plan_defaults_survive_entry_and_child_projection() {
    let location = SourceLocation::parse("mods.toml").unwrap();
    let text = r#"
type = "mod"
network_plan.mainland = { id = "github-public", release = { download_threads = 6 } }
network_plan.international = { id = "github-public", release = { download_threads = 2 } }
[[mods]]
name_i18n.zh-CN = "plan test"
group_i18n.zh-CN = ""
note_i18n.zh-CN = ""
provider = "github"
username = "u"
repository = "r"
install_target = "BepInEx/plugins"
enabled = true
asset_rules = [{type = "exact", value = "mod.dll"}]
network_plan.mainland.release.download_threads = 4
network_plan.mainland.release.race = false
network_plan.mainland.release.max_parallelism = 1
[[mod_sources]]
id = "child"
nickname = "child"
url = "mods/child.toml"
"#;
    let doc = parse_document(text, &location, &Default::default()).unwrap();
    let policy = crate::network_policy::NetworkPolicy::shared().unwrap();
    let entry = &doc.repositories[0];
    let child = &doc.repository_sources[0];
    assert_eq!(doc.kind, Some(crate::models::RepositoryKind::Mod));
    assert_eq!(entry.kind, crate::models::RepositoryKind::Mod);
    for (region, entry_threads, child_threads) in [("cn", 4, 6), ("global", 2, 2)] {
        for (selection, expected_threads) in [
            (&entry.network_plan, entry_threads),
            (&child.network_plan, child_threads),
        ] {
            let plan = policy
                .resolve(&entry.provider, entry.kind, region, selection)
                .unwrap();
            assert_eq!(
                plan.id,
                policy.plan("github-global", &entry.provider).unwrap().id
            );
            assert_eq!(plan.release.download_threads(), expected_threads);
        }
    }
    assert!(
        parse_document(
            &text.replace("type = \"mod\"", "type = \"map\""),
            &location,
            &Default::default()
        )
        .is_err()
    );
}

#[test]
fn sparse_child_override_is_validated_after_inheriting_the_parent_plan() {
    let parent = toml::from_str(
        "mainland = { id = 'github-public', release = { race = false, max_parallelism = 1 } }",
    )
    .unwrap();
    let text = r#"type = "mod"
network_plan.mainland.release.download_threads = 4
[[mods]]
name_i18n.zh-CN = "child"
group_i18n.zh-CN = ""
note_i18n.zh-CN = ""
provider = "github"
username = "u"
repository = "r"
enabled = true
install_target = "BepInEx/plugins"
asset_rules = [{ type = "exact", value = "mod.dll" }]
"#;
    let location = SourceLocation::parse("mods.toml").unwrap();
    let doc = parse_document(text, &location, &parent).unwrap();
    let entry = &doc.repositories[0];
    let policy = crate::network_policy::NetworkPolicy::shared().unwrap();
    let plan = policy
        .resolve(&entry.provider, entry.kind, "cn", &entry.network_plan)
        .unwrap();
    assert_eq!(
        plan.id,
        policy.plan("github-global", &entry.provider).unwrap().id
    );
    assert_eq!(plan.release.download_threads(), 4);
}

#[test]
fn bundled_diylevel_and_web_loader_keep_their_three_regional_repositories() {
    use crate::models::Provider;

    for (source, guid, github_region) in [
        ("mods/mods-gua.toml", "dev.gua.overcooked.diylevel", None),
        (
            "mods/mods-guojia99.toml",
            crate::mods::plugin_target::RUNTIME_WLOADER_GUID,
            Some("global"),
        ),
    ] {
        let location = SourceLocation::parse(source).unwrap();
        let document = location.bundled_document().unwrap();
        let members = document
            .repositories
            .iter()
            .filter(|repo| repo.plugin_guid == guid)
            .collect::<Vec<_>>();
        let [gitcode, gitee, github] = members.as_slice() else {
            panic!("expected exactly three repositories for {guid} in {source}");
        };
        assert_eq!(
            [gitcode, gitee, github].map(|repo| (repo.provider.clone(), repo.region.as_deref())),
            [
                (Provider::Gitcode, Some("cn")),
                (Provider::Gitee, Some("cn")),
                (Provider::Github, github_region),
            ],
            "{source}"
        );
        let group = gitcode.repository_group.as_deref().unwrap();
        assert!(members.iter().all(|repo| {
            repo.enabled
                && repo.repository_group.as_deref() == Some(group)
                && repo.cross_region_for.as_deref() == Some("cn")
        }));
    }
}
