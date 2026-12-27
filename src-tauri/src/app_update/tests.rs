use super::*;

#[test]
fn updater_diagnostics_exclude_remote_payloads_and_keep_io_evidence() {
    use tauri_plugin_updater::Error;
    let error = Error::SignatureUtf8("raw-signature-fixture".to_owned());
    assert_eq!(updater_error_details(&error), "invalid_signature");
    let error = Error::Serialization(
        serde_json::from_str::<bool>("\"manifest-credential-fixture\"").unwrap_err(),
    );
    let detail = updater_error_details(&error);
    assert!(detail.contains("kind=Data, line=1, column="));
    assert!(!detail.contains("manifest-credential-fixture"));
    let error = Error::Io(std::io::Error::from_raw_os_error(5));
    assert!(updater_error_details(&error).contains("os_code=Some(5)"));
}

fn target(os: &str, arch: &str, kind: &str) -> UpdateTarget {
    UpdateTarget::from_parts(os, arch, Some(kind)).unwrap()
}

#[test]
fn selects_only_windows_x64_nsis_and_arch_specific_macos_app_archives() {
    let version = Version::new(1, 2, 0);
    let windows = target("windows", "x86_64", "exe");
    let mac = target("macos", "aarch64", "app");
    let intel = target("macos", "x86_64", "app");
    assert!(windows.matches_name("OC2ModManager_1.2.0_x64-setup.exe", &version));
    assert!(mac.matches_name("OC2ModManager_1.2.0_aarch64.app.tar.gz", &version));
    for arch in ["x64", "x86_64", "amd64"] {
        assert!(intel.matches_name(&format!("OC2ModManager_{arch}.app.tar.gz"), &version));
        assert!(intel.matches_name(&format!("OC2ModManager_1.2.0_{arch}.app.tar.gz"), &version));
    }
    for (selected, name) in [
        (windows, "OC2ModManager_1.2.0_aarch64.app.tar.gz"),
        (mac, "OC2ModManager_1.2.0_x64-setup.exe"),
        (mac, "OC2ModManager_1.2.0_x86_64.app.tar.gz"),
        (intel, "OC2ModManager_1.2.0_aarch64.app.tar.gz"),
        (intel, "OC2ModManager_1.2.0_x64.dmg"),
        (intel, "OC2ModManager_1.2.1_x64.app.tar.gz"),
        (windows, "OC2ModManager_1.2.0_x64_en-US.msi"),
        (mac, "OC2ModManager_1.2.0_aarch64.dmg"),
        (mac, "OC2ModManager.app.tar.gz"),
    ] {
        assert!(
            !selected.matches_name(name, &version),
            "wrong package: {name}"
        );
    }
    assert!(!windows.matches_name("OC2ModManager_1.2.1_x64-setup.exe", &version));
}

#[test]
fn rejects_unsupported_operating_system_architecture_and_bundle() {
    assert!(UpdateTarget::from_parts("windows", "x86_64", Some("msi")).is_err());
    assert!(UpdateTarget::from_parts("macos", "i686", Some("app")).is_err());
    assert!(UpdateTarget::from_parts("macos", "x86_64", Some("dmg")).is_err());
    assert!(UpdateTarget::from_parts("linux", "x86_64", Some("deb")).is_err());
    assert!(UpdateTarget::from_parts("linux", "x86_64", None).is_err());
    assert!(UpdateTarget::from_parts("windows", "i686", None).is_err());
}

#[test]
fn manifest_keys_never_mix_windows_packages_or_mac_architectures() {
    for (os, arch, kind, key) in [
        ("windows", "x86_64", "exe", "windows-x86_64-nsis"),
        ("macos", "aarch64", "app", "darwin-aarch64-app"),
        ("macos", "x86_64", "app", "darwin-x86_64-app"),
    ] {
        assert_eq!(target(os, arch, kind).manifest_key(), key);
    }
    // Linux 的三个安装格式随发布目标一起移除：构造它们必须失败。
    assert!(UpdateTarget::from_parts("linux", "x86_64", Some("deb")).is_err());
    assert!(UpdateTarget::from_parts("linux", "x86_64", None).is_err());
    assert!(UpdateTarget::from_parts("windows", "i686", None).is_err());
}

#[test]
fn deferred_nsis_passes_the_wait_pid_and_unquoted_target_last_without_relaunch() {
    use std::path::Path;
    let executable = Path::new("C:/Users/Test User/管理器/OC2ModManager.exe");
    let directory = installer_directory(executable).unwrap();
    assert_eq!(
        deferred_nsis_args(directory, 1234),
        "/S /UPDATE /OC2WaitForPid=1234 /D=C:/Users/Test User/管理器"
    );
    for path in [
        "OC2ModManager.exe",
        "C:/bad\"path/OC2ModManager.exe",
        "C:/bad\npath/OC2ModManager.exe",
    ] {
        assert!(installer_directory(Path::new(path)).is_err());
    }
}

#[test]
fn tauri_manifest_metadata_covers_all_desktop_formats_and_rejects_mismatches() {
    let cases = [
        (
            "windows",
            "x86_64",
            "exe",
            "OC2ModManager_1.2.0_x64-setup.exe",
        ),
        (
            "macos",
            "aarch64",
            "app",
            "OC2ModManager_aarch64.app.tar.gz",
        ),
        ("macos", "x86_64", "app", "OC2ModManager_x64.app.tar.gz"),
    ];
    let platforms = cases
        .iter()
        .map(|(os, arch, kind, name)| {
            (
                target(os, arch, kind).manifest_key(),
                serde_json::json!({
                    "url": format!("https://example.com/releases/download/v1.2.0/{name}"),
                    "signature": TEST_SIGNATURE,
                }),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let release: tauri_plugin_updater::RemoteRelease = serde_json::from_value(serde_json::json!({
        "version": "1.2.0", "platforms": platforms,
    }))
    .unwrap();
    for (os, arch, kind, name) in cases {
        let key = target(os, arch, kind).manifest_key();
        let url = release.download_url(&key).unwrap();
        let signature = release.signature(&key).unwrap();
        let info: AppUpdateInfo = serde_json::from_value(serde_json::json!({
            "version": "1.2.0", "current_version": "1.1.0",
            "installer_name": name, "installer_type": kind,
            "installer_url": url, "installer_signature": signature,
            "install_mode": "unavailable",
        }))
        .unwrap();
        assert!(validate_update_metadata("1.2.0", url, signature, &info).is_ok());
        assert!(validate_update_metadata("1.2.1", url, signature, &info).is_err());
        assert!(validate_update_metadata("1.2.0", url, " ", &info).is_err());
        assert!(validate_update_metadata("1.2.0", url, "changed signature", &info).is_err());
        let changed_host = url::Url::parse(&format!("https://other.example/{name}")).unwrap();
        assert!(validate_update_metadata("1.2.0", &changed_host, signature, &info).is_err());
        let other = url::Url::parse("https://example.com/wrong-platform.exe").unwrap();
        assert!(validate_update_metadata("1.2.0", &other, signature, &info).is_err());
    }
    assert!(release.download_url("android-aarch64").is_err());
    assert!(release.download_url("ios-aarch64").is_err());
}

/// Point OC2_UPDATE_FIXTURES at an unpacked release (latest.json + the three updater assets).
/// This only reads the files. It must not run an installer or an extraction command.
#[test]
#[ignore = "requires a locally downloaded official release"]
fn real_release_matches_the_bundled_key_and_all_three_platforms() {
    use super::channels::{InstallerRegion, installer_manifest_sources};
    use std::{fs, path::PathBuf};
    let root = PathBuf::from(std::env::var_os("OC2_UPDATE_FIXTURES").expect("OC2_UPDATE_FIXTURES"));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("latest.json")).unwrap()).unwrap();
    let channel = installer_manifest_sources(InstallerRegion::International)
        .into_iter()
        .next()
        .expect("official direct channel");
    for target in [
        target("windows", "x86_64", "exe"),
        target("macos", "aarch64", "app"),
        target("macos", "x86_64", "app"),
    ] {
        let info = manifest::inspect_installer_manifest(
            &channel,
            &manifest,
            target,
            &Version::new(0, 0, 0),
        )
        .unwrap()
        .expect("released target");
        assert!(info.has_signed_package());
        let path = root.join(&info.installer_name);
        let bytes = fs::read(&path).unwrap();
        verify_download(&bytes, &info.installer_signature, &info.version).unwrap();
        #[cfg(windows)]
        if target.os == "windows" {
            staged::windows::verify_installer_format(&path, target.kind, &info.version).unwrap();
        }
        println!(
            "{} {} verified: {} bytes",
            info.version,
            target.manifest_key(),
            bytes.len()
        );
    }
}

// Public fixtures generated solely for this test; no production private key.

#[test]
fn verifies_real_signatures_payloads_and_authenticated_versions() {
    let bytes = b"OC2 signed update fixture";
    assert!(verify_with_key(bytes, TEST_SIGNATURE, TEST_KEY, "1.2.0").is_ok());
    assert!(verify_with_key(bytes, TEST_SIGNATURE, TEST_KEY, "v1.2.0").is_ok());
    assert!(verify_with_key(b"tampered", TEST_SIGNATURE, TEST_KEY, "1.2.0").is_err());
    assert!(verify_with_key(bytes, TEST_SIGNATURE, TEST_KEY, "9.0.0").is_err());
    let comment = String::from_utf8(B64.decode(TEST_SIGNATURE).unwrap()).unwrap();
    for changed in [
        comment.replace("version:1.2.0", "version:9.0.0"),
        comment.replace("\tversion:1.2.0", ""),
    ] {
        assert!(verify_with_key(bytes, &B64.encode(changed), TEST_KEY, "9.0.0").is_err());
    }
    assert!(verify_with_key(bytes, "not a signature", TEST_KEY, "1.2.0").is_err());
}
