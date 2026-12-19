use super::*;
use crate::models::InstalledModStatusLabel as Label;

#[test]
fn mixed_versions_include_disabled_paths_without_authorizing_cleanup() {
    let config = crate::mods::test_support::config(Vec::new());
    let mut mods = ["1.0", "v1.0.0", "2.0"].map(|v| duplicate_configuration_manager(v, "3.0"));
    for item in &mut mods[1..] {
        item.enabled = false;
        item.dll_file.push_str(".disabled");
    }
    mark_duplicate_guids(&mut mods, &config);
    refresh_status_labels(&config, &mut mods);
    assert!(mods.iter().all(|m| m.labels.contains(&Label::Duplicate)));
    assert!(mods.iter().all(|m| !m.duplicate_cleanup_available));
    assert!(mods[0].update_available);
    assert_eq!(mods[0].other_version_paths, [mods[2].dll_file.clone()]);
    assert_eq!(mods[0].same_version_paths, [mods[1].dll_file.clone()]);
    assert!(mods[1].labels.contains(&Label::MultipleCopies));
    assert!(mods[1].labels.contains(&Label::Disabled));
    assert!(!mods[2].labels.contains(&Label::MultipleCopies));
    assert_eq!(mods[2].other_version_paths.len(), 2);
    mark_duplicate_guids(&mut mods[..1], &config);
    assert!(mods[0].other_version_paths.is_empty() && mods[0].same_version_paths.is_empty());
}

#[test]
fn aliases_unknown_evidence_and_pure_dependencies_do_not_create_local_status() {
    let config = crate::mods::test_support::config(Vec::new());
    let first = duplicate_configuration_manager("1.0", "3.0");
    for case in [
        "alias",
        "same",
        "guid",
        "empty",
        "source",
        "bad",
        "dependency",
    ] {
        let mut peer = duplicate_configuration_manager("2.0", "3.0");
        match case {
            "alias" => {
                peer.dll_file = first.dll_file.to_uppercase().replace('/', "\\") + ".disabled"
            }
            "same" => peer = first.clone(),
            "guid" => peer.guid = Some(" ".into()),
            "empty" => peer.version = None,
            "source" => peer.version_source = "unknown".into(),
            "bad" => peer.version = Some("not-a-version".into()),
            "dependency" => peer.is_dependency = true,
            _ => unreachable!(),
        }
        let mut mods = [first.clone(), peer];
        mark_duplicate_guids(&mut mods, &config);
        assert!(
            mods.iter().all(|m| !m.duplicate_guid
                && !m.duplicate_version
                && !m.duplicate_cleanup_available),
            "{case}"
        );
    }
}

#[test]
fn changed_guid_same_release_identity_does_not_prove_equal_copies() {
    let mut mods = [
        repository_bound_copy(1, "1.0"),
        repository_bound_copy(2, "1.0"),
    ];
    mark_duplicate_guids(&mut mods, &crate::mods::test_support::config(Vec::new()));
    assert!(
        mods.iter()
            .all(|m| !m.duplicate_guid && !m.duplicate_version)
    );
}
