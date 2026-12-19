use super::*;
use serde_json::{Value, json};

fn inspect(document: &Value, current: &str) -> Result<Option<AppUpdateInfo>, String> {
    inspect_installer_manifest(
        &direct(Provider::Github),
        document,
        target(),
        &semver::Version::parse(current).unwrap(),
    )
}

fn body(document: &Value, current: &str) -> Option<String> {
    let info = inspect(document, current).unwrap().unwrap();
    assert!(info.changelog.is_none());
    assert!(
        serde_json::to_value(&info)
            .unwrap()
            .get("changelog")
            .is_none()
    );
    info.body
}

#[test]
fn changelog_uses_numeric_order_open_current_closed_target_and_first_duplicate() {
    let mut document = fixture(Provider::Github);
    document["changelog"] = json!([
        {"version":"9.0.0", "notes":"stale target"},
        {"version":"2.10.0", "notes":"Ten"},
        {"version":"2.9.0", "notes":"Nine"},
        {"version":"2.10.0", "notes":"later duplicate"},
        {"version":"2.0.0", "notes":"current is excluded"},
        {"version":"1.9.9", "notes":"older is excluded"},
        {"version":"9.0.1", "notes":"future is excluded"}
    ]);
    let info = inspect(&document, "2.0.0").unwrap().unwrap();
    assert_eq!(info.body.as_deref(), Some("Release notes"));
    assert_eq!(
        serde_json::to_value(&info).unwrap()["changelog"],
        json!([
            {"version":"2.9.0", "notes":"Nine"},
            {"version":"2.10.0", "notes":"Ten"},
            {"version":"9.0.0", "notes":"Release notes"},
        ])
    );
    let original = inspect(&fixture(Provider::Github), "2.0.0")
        .unwrap()
        .unwrap();
    assert_eq!(info.version, original.version);
    assert_eq!(info.installer_url, original.installer_url);
    assert_eq!(info.installer_signature, original.installer_signature);
    assert_eq!(info.installer_name, original.installer_name);
    assert_eq!(info.installer_type, original.installer_type);
    assert_eq!(info.manifest_url, original.manifest_url);
    assert_eq!(info.provider, original.provider);
    assert_eq!(info.source_channel, original.source_channel);
}

#[test]
fn changelog_adds_missing_target_and_preserves_the_authoritative_notes_verbatim() {
    let mut document = fixture(Provider::Github);
    let target = "\r\n# English\r\n\r\nTarget **body**  \r\n\r\n# 简体中文\r\n\r\n- 新版\r\n";
    let earlier = "### v1.2.3\n\nEarlier\n\n```markdown\n# Français";
    document["notes"] = target.into();
    document["changelog"] = json!([{"version":"2.1.0", "notes":earlier}]);
    let info = inspect(&document, "2.0.0").unwrap().unwrap();
    assert_eq!(info.body.as_deref(), Some(target));
    let history = info.changelog.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].version, "2.1.0");
    assert_eq!(history[0].notes, earlier);
    assert_eq!(history[1].version, "9.0.0");
    assert_eq!(history[1].notes, target);
    document.as_object_mut().unwrap().remove("notes");
    let info = inspect(&document, "2.0.0").unwrap().unwrap();
    assert!(info.body.is_none());
    assert_eq!(info.changelog.unwrap()[1].notes, "");
}

#[test]
fn missing_empty_and_non_intermediate_history_keep_original_notes_without_headings() {
    let original = "\nOriginal notes  \n";
    for history in [
        None,
        Some(Value::Null),
        Some(json!({"version":"2.1.0", "notes":"wrong container"})),
        Some(json!([])),
        Some(json!([{"version":"9.0.0", "notes":"not authoritative"}])),
        Some(json!([
            {"version":"1.0.0", "notes":"old"},
            {"version":"2.0.0", "notes":"current"},
            {"version":"9.0.1", "notes":"future"}
        ])),
    ] {
        let mut document = fixture(Provider::Github);
        document["notes"] = original.into();
        if let Some(history) = history {
            document["changelog"] = history;
        }
        assert_eq!(body(&document, "2.0.0").as_deref(), Some(original));
        document.as_object_mut().unwrap().remove("notes");
        assert!(body(&document, "2.0.0").is_none());
        document["notes"] = json!("");
        assert_eq!(body(&document, "2.0.0").as_deref(), Some(""));
    }
}

#[test]
fn any_malformed_history_entry_falls_back_without_invalidating_the_manifest() {
    let mut malformed = vec![
        Value::Null,
        json!(42),
        json!("not an entry"),
        json!({}),
        json!({"notes":"missing version"}),
        json!({"version":"2.2.0"}),
        json!({"version":2, "notes":"wrong type"}),
        json!({"version":"2.2.0", "notes":null}),
        json!({"version":"2.2.0", "notes":42}),
    ];
    for version in [
        "v2.2.0",
        "2.2",
        "2.02.0",
        "2.2.0-beta",
        "2.2.0+build",
        "2.2.0.1",
        " 2.2.0",
        "2.2.0 ",
        "18446744073709551616.0.0",
        "invalid",
    ] {
        malformed.push(json!({"version":version, "notes":"invalid version"}));
    }
    for entry in malformed {
        let mut document = fixture(Provider::Github);
        document["changelog"] = json!([
            {"version":"2.1.0", "notes":"otherwise valid intermediate"},
            entry
        ]);
        assert_eq!(body(&document, "2.0.0").as_deref(), Some("Release notes"));
    }
}

#[test]
fn changelog_bounds_include_the_target_and_accept_exactly_256_entries() {
    let mut entries = (0..255)
        .map(|patch| json!({"version":format!("2.0.{patch}"), "notes":"History"}))
        .collect::<Vec<_>>();
    entries.push(json!({"version":"9.0.0", "notes":"stale target"}));
    let mut document = fixture(Provider::Github);
    document["changelog"] = entries.clone().into();
    assert_eq!(
        inspect(&document, "1.0.0")
            .unwrap()
            .unwrap()
            .changelog
            .unwrap()
            .len(),
        256
    );
    entries.push(json!({"version":"2.1.0", "notes":"too many input entries"}));
    document["changelog"] = entries.into();
    assert_eq!(body(&document, "1.0.0").as_deref(), Some("Release notes"));
    document["changelog"] = (0..256)
        .map(|patch| json!({"version":format!("2.0.{patch}"), "notes":"History"}))
        .collect::<Vec<_>>()
        .into();
    assert_eq!(body(&document, "1.0.0").as_deref(), Some("Release notes"));
}

#[test]
fn note_limits_count_utf8_bytes_with_inclusive_single_and_total_boundaries() {
    const NOTE_LIMIT: usize = 128 * 1024;
    let notes = format!("{}ab", "界".repeat(NOTE_LIMIT / 3));
    assert_eq!(notes.len(), NOTE_LIMIT);
    let mut document = fixture(Provider::Github);
    document["notes"] = notes.clone().into();
    let mut entries = (0..5)
        .map(|patch| json!({"version":format!("2.0.{patch}"), "notes":notes}))
        .collect::<Vec<_>>();
    // Duplicate notes do not consume a second budget, and target history is
    // replaced by the selected manifest notes before counting the total.
    entries.push(json!({"version":"2.0.0", "notes":notes}));
    entries.push(json!({"version":"9.0.0", "notes":"stale"}));
    document["changelog"] = entries.clone().into();
    let aggregated = inspect(&document, "1.0.0")
        .unwrap()
        .unwrap()
        .changelog
        .unwrap();
    assert_eq!(aggregated.len(), 6);
    assert!(aggregated.iter().all(|entry| entry.notes == notes));
    entries.push(json!({"version":"2.1.0", "notes":"x"}));
    document["changelog"] = entries.into();
    assert_eq!(body(&document, "1.0.0").as_deref(), Some(notes.as_str()));

    document["notes"] = "Release notes".into();
    document["changelog"] = json!([
        {"version":"2.1.0", "notes":"界".repeat(NOTE_LIMIT / 3 + 1)}
    ]);
    assert_eq!(body(&document, "1.0.0").as_deref(), Some("Release notes"));
    document["changelog"] = json!([{"version":"2.1.0", "notes":"valid"}]);
    let oversized_target = "x".repeat(NOTE_LIMIT + 1);
    document["notes"] = oversized_target.clone().into();
    assert_eq!(
        body(&document, "1.0.0").as_deref(),
        Some(oversized_target.as_str())
    );
}

#[test]
fn history_cannot_bypass_platform_url_signature_or_newer_version_checks() {
    for history in [
        json!([{"version":"2.1.0", "notes":"valid history"}]),
        json!([{"version":"v2.1.0", "notes":"invalid history"}]),
    ] {
        let mut valid = fixture(Provider::Github);
        valid["changelog"] = history;
        assert!(inspect(&valid, "9.0.0").unwrap().is_none());
        // Neither the older release nor its history is an install candidate.
        assert!(inspect(&valid, "10.0.0").unwrap().is_none());
        let key = target().manifest_key();
        let mut invalid_url = valid.clone();
        invalid_url["platforms"][&key]["url"] = json!(
            "https://github.com/untrusted/repo/releases/download/v9.0.0/OC2ModManager_9.0.0_x64-setup.exe"
        );
        for installed in ["1.0.0", "10.0.0"] {
            assert_eq!(
                inspect(&invalid_url, installed).unwrap_err(),
                "update.manifestPlatformMismatch"
            );
        }
        let mut whitespace_signature = valid.clone();
        whitespace_signature["platforms"][&key]["signature"] = " ".into();
        let whitespace_info = inspect(&whitespace_signature, "1.0.0").unwrap().unwrap();
        assert_eq!(whitespace_info.installer_signature, "");
        assert_eq!(whitespace_info.installer_url, None);
        assert_eq!(
            whitespace_info.install_mode,
            AppUpdateInstallMode::Unavailable
        );
        let mut missing_signature = valid.clone();
        missing_signature["platforms"][&key]
            .as_object_mut()
            .unwrap()
            .remove("signature");
        let unsigned = inspect(&missing_signature, "1.0.0").unwrap().unwrap();
        assert_eq!(unsigned.version, "9.0.0");
        assert!(!unsigned.has_signed_package());
        assert_eq!(unsigned.install_mode, AppUpdateInstallMode::Unavailable);
        let mut missing_platform = valid.clone();
        missing_platform["platforms"]
            .as_object_mut()
            .unwrap()
            .remove(&key);
        let without_package = inspect(&missing_platform, "1.0.0").unwrap().unwrap();
        assert_eq!(without_package.version, "9.0.0");
        assert!(!without_package.has_signed_package());
        assert_eq!(
            without_package.install_mode,
            AppUpdateInstallMode::Unavailable
        );
        valid["version"] = "9.0.0-beta".into();
        assert_eq!(
            inspect(&valid, "1.0.0").unwrap_err(),
            "update.manifestNotStable"
        );
    }
}

#[test]
fn selected_package_normalizes_signature_and_requires_matching_release_tag() {
    let mut document = fixture(Provider::Github);
    let channel = direct(Provider::Github);
    let target = target();
    let key = target.manifest_key();
    let package = &mut document["platforms"][&key];
    let url = package["url"].as_str().unwrap().to_owned();
    let signature = package["signature"].as_str().unwrap().to_owned();
    package["signature"] = format!(" {signature}\n").into();
    let info = inspect(&document, "1.0.0").unwrap().unwrap();
    assert_eq!(info.installer_signature, signature);
    crate::app_update::validate_update_metadata(
        "9.0.0",
        &url::Url::parse(&url).unwrap(),
        &format!(" {signature}\n"),
        &info,
    )
    .unwrap();

    document["platforms"][&key]["url"] = url.replace("/v9.0.0/", "/v8.0.0/").into();
    assert_eq!(
        inspect_installer_manifest(&channel, &document, target, &semver::Version::new(1, 0, 0))
            .unwrap_err(),
        "update.manifestPlatformMismatch"
    );
}

#[test]
fn manifest_discovery_only_validates_the_selected_package() {
    let channel = direct(Provider::Github);
    let target = target();
    let current = semver::Version::new(1, 0, 0);
    let mut document = fixture(Provider::Github);
    let platforms = document["platforms"].as_object_mut().unwrap();
    let selected = platforms.remove(&target.manifest_key()).unwrap();
    platforms.clear();
    platforms.insert("other-platform".into(), json!({ "url": false }));
    platforms.insert(target.manifest_key(), selected);
    let inspect =
        |document: &Value| inspect_installer_manifest(&channel, document, target, &current);
    assert!(inspect(&document).unwrap().unwrap().has_signed_package());

    document.as_object_mut().unwrap().remove("platforms");
    let unavailable = inspect(&document).unwrap().unwrap();
    assert_eq!(unavailable.version, "9.0.0");
    assert!(!unavailable.has_signed_package());
}
