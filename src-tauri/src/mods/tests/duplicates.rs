use super::*;

#[test]
fn both_duplicate_copies_get_the_duplicate_label() {
    // 装了两个同 GUID 的版本（1.8.7 + 1.9.7）：
    // 两条都应显示「多版本」，旧的那条额外显示「低版本」。
    let mut mods = vec![
        duplicate_configuration_manager("1.8.7", "1.9.7"),
        duplicate_configuration_manager("1.9.7", "1.9.7"),
    ];
    let config = crate::mods::test_support::config(Vec::new());
    super::mark_duplicate_guids(&mut mods, &config);
    super::refresh_status_labels(&config, &mut mods);

    use crate::models::InstalledModStatusLabel as Label;
    assert!(mods[0].labels.contains(&Label::Duplicate));
    assert!(mods[0].labels.contains(&Label::DuplicateLowerVersion));
    assert!(mods[1].labels.contains(&Label::Duplicate));
    assert!(!mods[1].labels.contains(&Label::DuplicateLowerVersion));
    // 高版本副本保留它自己的更新状态（这里已是最新）
    assert!(mods[1].labels.contains(&Label::Latest));
}

#[test]
fn shadowed_old_configuration_manager_is_not_an_available_update() {
    let mut installed = vec![
        duplicate_configuration_manager("18.3", "19.0"),
        duplicate_configuration_manager("19.0", "19.0"),
    ];
    assert!(installed[0].update_available);
    super::mark_duplicate_guids(
        &mut installed,
        &crate::mods::test_support::config(Vec::new()),
    );
    assert_eq!(installed[0].status, "duplicate_lower_version");
    assert_eq!(
        installed[0].load_warning.as_deref(),
        Some("mods.higherVersionPresent")
    );
    assert_eq!(
        installed
            .iter()
            .filter(|item| item.update_available)
            .count(),
        0
    );
}

#[test]
fn newer_online_configuration_manager_keeps_the_effective_local_copy_update() {
    let mut installed = vec![
        duplicate_configuration_manager("18.3", "20.0"),
        duplicate_configuration_manager("19.0", "20.0"),
    ];
    super::mark_duplicate_guids(
        &mut installed,
        &crate::mods::test_support::config(Vec::new()),
    );
    assert!(!installed[0].update_available);
    assert!(installed[1].update_available);
    assert_eq!(
        installed
            .iter()
            .filter(|item| item.update_available)
            .count(),
        1
    );
}

#[test]
fn disabled_higher_copy_does_not_hide_the_loaded_mod_update() {
    let mut installed = vec![
        duplicate_configuration_manager("18.3", "19.0"),
        duplicate_configuration_manager("19.0", "19.0"),
    ];
    installed[1].enabled = false;
    super::mark_duplicate_guids(
        &mut installed,
        &crate::mods::test_support::config(Vec::new()),
    );
    assert!(installed[0].update_available);
    assert!(installed[0].load_warning.is_none());
    assert_ne!(installed[0].status, "duplicate_lower_version");
}

#[test]
fn newer_duplicate_cleanup_action_is_only_offered_with_a_trustworthy_survivor() {
    let config = crate::mods::test_support::config(Vec::new());
    for untrustworthy_guid in [false, true] {
        let mut installed = vec![
            duplicate_configuration_manager("1.3", "2.0"),
            duplicate_configuration_manager("1.9.5", "2.0"),
        ];
        if untrustworthy_guid {
            installed[1].guid = None;
        } else {
            installed[1].load_warning = Some("fixture warning".into());
        }
        mark_duplicate_guids(&mut installed, &config);
        assert_eq!(installed[0].duplicate_guid, !untrustworthy_guid);
        assert_ne!(installed[0].status, "duplicate_lower_version");
        assert!(installed[0].update_available);
    }
    // All older copies may be cleaned if the newest copy itself stays enabled.
    let mut installed =
        ["1.4", "1.9.5", "1.3"].map(|version| duplicate_configuration_manager(version, "2.0"));
    mark_duplicate_guids(&mut installed, &config);
    assert_eq!(installed[0].status, "duplicate_lower_version");
    assert_eq!(installed[2].status, "duplicate_lower_version");
    assert!(installed[1].load_warning.is_none());
}

#[test]
fn same_version_duplicates_keep_updates_and_raw_keeps_its_source_status() {
    let mut same_version = vec![
        duplicate_configuration_manager("19.0", "20.0"),
        duplicate_configuration_manager("19.0", "20.0"),
    ];
    same_version[1].dll_file = "BepInEx/plugins/second/ConfigurationManager.dll".into();
    super::mark_duplicate_guids(
        &mut same_version,
        &crate::mods::test_support::config(Vec::new()),
    );
    assert!(
        same_version
            .iter()
            .all(|item| item.duplicate_version && item.update_available)
    );
    let mut raw = duplicate_configuration_manager("18.3", "19.0");
    raw.status = "not_release_asset".into();
    raw.update_available = false;
    let mut raw_and_release = vec![raw, duplicate_configuration_manager("19.0", "19.0")];
    let config = crate::mods::test_support::config(Vec::new());
    super::mark_duplicate_guids(&mut raw_and_release, &config);
    refresh_status_labels(&config, &mut raw_and_release);
    assert_eq!(raw_and_release[0].status, "not_release_asset");
    assert!(!raw_and_release[0].update_available);
    assert!(raw_and_release[0].duplicate_cleanup_available);
    assert!(!raw_and_release[1].duplicate_cleanup_available);
    assert!(
        raw_and_release[0]
            .labels
            .contains(&crate::models::InstalledModStatusLabel::NotReleaseAsset)
    );
    assert!(
        raw_and_release[0]
            .labels
            .contains(&crate::models::InstalledModStatusLabel::DuplicateLowerVersion)
    );
}

#[test]
fn mod_version_comparison_fills_missing_components_with_zero() {
    for (left, right) in [("1", "1.0"), ("1.0", "1.0.0"), ("1.92", "1.92.0")] {
        assert_eq!(
            super::compare_mod_versions(left, right),
            Some(std::cmp::Ordering::Equal)
        );
    }
    assert_eq!(
        super::compare_mod_versions("1.8.5.03", "1.8.5"),
        Some(std::cmp::Ordering::Greater)
    );
    assert_eq!(
        super::compare_mod_versions("1.8.5", "1.8.5.0"),
        Some(std::cmp::Ordering::Equal)
    );
    assert_eq!(
        super::compare_mod_versions("1.10.0", "1.9.99.99"),
        Some(std::cmp::Ordering::Greater)
    );
    /*
     * 本地副本去重用的是**纯数字段**比较，不是 semver。
     *
     * BepInEx 加载同 GUID 多份 DLL 时比程序集版本号的数字大小，
     * `1.9.8.1` 严格大于 `1.9.8`。若这里改成 semver（beta 低于
     * 同号正式版），管理器会建议卸载实际被加载的那个文件。
     *
     * 线上更新判定走另一套（releases::compare_release_versions），
     * 那里 `1.9.8 > 1.9.8-beta.1` 是对的 —— 两套规则服务两个目的。
     */
    assert_eq!(
        super::compare_mod_versions("1.9.8.1", "1.9.8"),
        Some(std::cmp::Ordering::Greater),
        "本地副本：四段 beta 的数字更大，与实际加载一致"
    );
    assert_eq!(
        super::compare_mod_versions("1.9.8.21", "1.9.8.1"),
        Some(std::cmp::Ordering::Greater)
    );
}

#[test]
fn lower_duplicate_guid_is_marked_as_not_loaded() {
    let mut mods = vec![
        crate::models::InstalledMod {
            repository_id: None,
            repository_ids: Vec::new(),
            repository_identity_match: None,
            manual_install: false,
            is_dependency: false,
            repository_binding: None,
            replacement_repository_id: None,
            repository_replacement_eligible: false,
            package_id: None,
            bundled_with_dll: None,
            package_name: None,
            package_name_i18n: Default::default(),
            package_mod_count: 0,
            group_i18n: Default::default(),
            group: String::new(),
            prerelease: false,
            relations: Vec::new(),
            name: "Old".into(),
            has_config: false,
            has_logs: false,
            title: None,
            description: None,
            product_name: Some("Old".into()),
            original_filename: Some("old.dll".into()),
            guid: Some("com.example.mod".into()),
            plugin_name: None,
            company: None,
            copyright: None,
            dll_file: "BepInEx/plugins/old.dll".into(),
            enabled: true,
            version: Some("1.0.0".into()),
            update_version: None,
            release_companion: false,
            version_source: "BepInPlugin".into(),
            update_available: false,
            labels: Vec::new(),
            duplicate_guid: false,
            duplicate_version: false,
            other_version_paths: Vec::new(),
            same_version_paths: Vec::new(),
            duplicate_cleanup_available: false,
            load_warning: None,
            note: None,
            status: "installed".into(),
        },
        crate::models::InstalledMod {
            repository_id: None,
            repository_ids: Vec::new(),
            repository_identity_match: None,
            manual_install: false,
            is_dependency: false,
            repository_binding: None,
            replacement_repository_id: None,
            repository_replacement_eligible: false,
            package_id: None,
            bundled_with_dll: None,
            package_name: None,
            package_name_i18n: Default::default(),
            package_mod_count: 0,
            group_i18n: Default::default(),
            group: String::new(),
            prerelease: false,
            relations: Vec::new(),
            name: "New".into(),
            has_config: false,
            has_logs: false,
            title: None,
            description: None,
            product_name: Some("New".into()),
            original_filename: Some("new.dll".into()),
            guid: Some("com.example.mod".into()),
            plugin_name: None,
            company: None,
            copyright: None,
            dll_file: "BepInEx/plugins/new.dll".into(),
            enabled: true,
            version: Some("2.0.0".into()),
            update_version: None,
            release_companion: false,
            version_source: "BepInPlugin".into(),
            update_available: false,
            labels: Vec::new(),
            duplicate_guid: false,
            duplicate_version: false,
            other_version_paths: Vec::new(),
            same_version_paths: Vec::new(),
            duplicate_cleanup_available: false,
            load_warning: None,
            note: None,
            status: "installed".into(),
        },
    ];
    super::mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert_eq!(
        mods[0].load_warning.as_deref(),
        Some("mods.higherVersionPresent")
    );
    assert!(mods[1].load_warning.is_none());
    assert!(mods[0].duplicate_guid && mods[1].duplicate_guid);
    assert!(!mods[0].duplicate_version && !mods[1].duplicate_version);

    mods[1].version = Some("1.0.0".into());
    mods[0].load_warning = None;
    mods[0].status = "installed".into();
    mods[0].duplicate_guid = false;
    mods[1].duplicate_guid = false;
    super::mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(mods[0].duplicate_version && mods[1].duplicate_version);
}

fn repository_bound_copy(index: usize, version: &str) -> crate::models::InstalledMod {
    plain_mod(
        &format!("BepInEx/plugins/copy-{index}/Shared.dll"),
        serde_json::json!({
            "name": "Shared Plugin", "product_name": "Shared Product", "original_filename": "Shared.dll",
            "guid": format!("com.example.distinct.{index}"),
            "version": version, "package_id": format!("package-{index}"),
            "repository_id": format!("source-entry-{index}"), "repository_ids": ["shared-candidate"],
            "repository_binding": {"provider": "github", "owner": "Example", "repository": "Mod", "tag": format!("v{version}")},
            "update_available": true,
        }),
    )
}

#[test]
fn exact_repository_binding_marks_changed_guids_and_the_lower_local_version() {
    let mut mods = vec![
        repository_bound_copy(1, "1.0"),
        repository_bound_copy(2, "2.0"),
    ];
    let binding = mods[1].repository_binding.as_mut().unwrap();
    binding.owner = " example ".into();
    binding.repository = " MOD ".into();
    let config = crate::mods::test_support::config(Vec::new());
    mark_duplicate_guids(&mut mods, &config);
    refresh_status_labels(&config, &mut mods);
    assert!(mods.iter().all(|item| item.duplicate_guid));
    assert!(mods.iter().all(|item| {
        item.labels
            .contains(&crate::models::InstalledModStatusLabel::Duplicate)
    }));
    assert!(mods.iter().all(|item| !item.duplicate_version));
    assert!(!mods[0].update_available && mods[1].update_available);
    assert_eq!(
        mods[0].load_warning.as_deref(),
        Some("mods.higherVersionPresent")
    );
    assert_eq!(mods[0].status, "duplicate_lower_version");
    assert!(mods[1].load_warning.is_none());
}

#[test]
fn candidate_ids_and_different_repository_coordinates_are_never_duplicate_identity() {
    for mismatch in [
        "github-vs-gitee",
        "github-vs-gitcode",
        "owner",
        "repository",
        "channel",
        "missing",
        "invalid",
    ] {
        let mut mods = vec![
            repository_bound_copy(1, "1.0"),
            repository_bound_copy(2, "2.0"),
        ];
        let binding = mods[1].repository_binding.as_mut().unwrap();
        match mismatch {
            "github-vs-gitee" => binding.provider = crate::models::Provider::Gitee,
            "github-vs-gitcode" => binding.provider = crate::models::Provider::Gitcode,
            "owner" => binding.owner = "another-owner".into(),
            "repository" => binding.repository = "another-repository".into(),
            "channel" => binding.channel = crate::models::Channel::Beta,
            "invalid" => {
                binding.owner = "../invalid".into();
                mods[0].repository_binding.as_mut().unwrap().owner = "../invalid".into();
            }
            "missing" => mods[1].repository_binding = None,
            _ => unreachable!(),
        }
        assert_eq!(mods[0].repository_ids, mods[1].repository_ids);
        mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
        assert!(
            mods.iter()
                .all(|item| !item.duplicate_guid && !item.duplicate_version),
            "{mismatch}"
        );
    }
}

#[test]
fn repository_identity_excludes_package_siblings_and_pure_dependencies() {
    for exclusion in [
        "dll",
        "name",
        "product_name",
        "original_filename",
        "dependency",
    ] {
        let mut mods = vec![
            repository_bound_copy(1, "1.0"),
            repository_bound_copy(2, "2.0"),
        ];
        mods[1].package_id = mods[0].package_id.clone();
        match exclusion {
            "dll" => mods[1].dll_file = "BepInEx/plugins/Pack/Other.dll".into(),
            "name" => mods[1].name = "Other Plugin".into(),
            "product_name" => mods[1].product_name = Some("Other Product".into()),
            "original_filename" => mods[1].original_filename = Some("Other.dll".into()),
            "dependency" => mods[1].is_dependency = true,
            _ => unreachable!(),
        }
        mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
        assert!(mods.iter().all(|item| !item.duplicate_guid), "{exclusion}");
        // An actual GUID copy remains a duplicate even inside the same package.
        mods[1].guid = mods[0].guid.clone();
        mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
        if exclusion == "dependency" {
            assert!(mods.iter().all(|item| !item.duplicate_guid));
            continue;
        }
        assert!(mods.iter().all(|item| item.duplicate_guid), "{exclusion}");
        assert_eq!(
            mods[0].load_warning.as_deref(),
            Some("mods.higherVersionPresent")
        );
    }
}

#[test]
fn shared_package_id_does_not_hide_changed_guid_copies_in_separate_directories() {
    let mut mods = vec![
        repository_bound_copy(1, "1.3"),
        repository_bound_copy(2, "1.9.2"),
    ];
    mods[1].package_id = mods[0].package_id.clone();
    mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(mods.iter().all(|item| item.duplicate_guid));
    assert_eq!(mods[0].status, "duplicate_lower_version");
    assert_eq!(
        mods[0].load_warning.as_deref(),
        Some("mods.higherVersionPresent")
    );
}

#[test]
fn repository_multi_version_survives_disable_but_clears_after_removal() {
    let config = crate::mods::test_support::config(Vec::new());
    let mut mods = vec![
        repository_bound_copy(1, "1.0"),
        repository_bound_copy(2, "2.0"),
    ];
    mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(mods.iter().all(|item| item.duplicate_guid));
    mods[1].enabled = false;
    crate::mods::rebind_installed_mods(&config, &mut mods);
    assert!(mods.iter().all(|item| {
        item.duplicate_guid
            && !item.duplicate_cleanup_available
            && item
                .labels
                .contains(&crate::models::InstalledModStatusLabel::Duplicate)
    }));
    mods[1].enabled = true;
    mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(mods.iter().all(|item| item.duplicate_guid));
    mods.remove(1);
    crate::mods::rebind_installed_mods(&config, &mut mods);
    assert!(!mods[0].duplicate_guid);
    assert!(
        !mods[0]
            .labels
            .contains(&crate::models::InstalledModStatusLabel::Duplicate)
    );
}

#[test]
fn old_guid_shadow_warning_is_revoked_when_the_higher_copy_is_disabled() {
    let mut mods = vec![
        duplicate_configuration_manager("1.0", "3.0"),
        duplicate_configuration_manager("2.0", "3.0"),
    ];
    let config = crate::mods::test_support::config(Vec::new());
    mark_duplicate_guids(&mut mods, &config);
    assert_eq!(mods[0].status, "duplicate_lower_version");
    mods[1].enabled = false;
    mark_duplicate_guids(&mut mods, &config);
    refresh_status_labels(&config, &mut mods);
    assert!(
        mods.iter()
            .all(|item| item.duplicate_guid && !item.duplicate_version)
    );
    assert!(mods[0].load_warning.is_none());
    assert!(
        !mods[0]
            .labels
            .contains(&crate::models::InstalledModStatusLabel::DuplicateLowerVersion)
    );
}

#[test]
fn same_name_without_repository_cannot_merge_differing_guids() {
    let mut mods = vec![
        repository_bound_copy(1, "1.0"),
        repository_bound_copy(2, "2.0"),
    ];
    mods[1].name = mods[0].name.clone();
    mods[1].repository_binding = None;
    mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(mods.iter().all(|item| !item.duplicate_guid));
    assert!(mods[0].load_warning.is_none());
    // Name-only matches do not prove duplicate installation.
    mods[1].guid = None;
    mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(mods.iter().all(|item| !item.duplicate_guid));
}

mod cleanup;
mod local_paths;
