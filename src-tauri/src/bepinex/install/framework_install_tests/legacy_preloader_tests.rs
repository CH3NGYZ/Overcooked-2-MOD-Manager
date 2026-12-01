use super::*;

const PRELOADER: &str = "BepInEx/core/BepInEx.Preloader.dll";

#[test]
fn installs_the_selected_preloader_before_committing_the_framework_manifest() {
    for reinstall in [false, true] {
        for legacy in [false, true] {
            let workspace = Workspace::new();
            if reinstall {
                workspace.write("BepInEx/core/BepInEx.dll", b"original core");
                workspace.write(PRELOADER, b"original preloader");
                workspace.write("BepInEx/plugins/keep.dll", b"user plugin");
            }
            let archive = workspace.archive(Package::MacOS, Some(SCRIPT));
            let replacement = workspace.0.join("BepInEx.Preloader.dll");
            fs::write(&replacement, b"legacy macOS preloader").unwrap();
            install_framework_archive(
                &archive,
                &workspace.game(),
                &workspace.backups(),
                &workspace.manifests(),
                Package::MacOS,
                reinstall,
                "5.4.23.5",
                legacy.then_some(replacement.as_path()),
            )
            .unwrap();
            let expected = if legacy {
                b"legacy macOS preloader".as_slice()
            } else {
                b"archive preloader".as_slice()
            };
            assert_eq!(
                fs::read(workspace.game().join(PRELOADER)).unwrap(),
                expected
            );
            let manifest =
                archive::read_manifest(&workspace.manifests(), BEPINEX_MANIFEST_ID).unwrap();
            assert_eq!(
                manifest
                    .files
                    .iter()
                    .filter(|file| *file == PRELOADER)
                    .count(),
                1
            );
            if reinstall {
                assert_eq!(
                    fs::read(workspace.game().join("BepInEx/plugins/keep.dll")).unwrap(),
                    b"user plugin"
                );
            }
        }
    }
}

#[test]
fn legacy_preloader_copy_or_manifest_failure_rolls_back_fresh_install_and_reinstall() {
    for reinstall in [false, true] {
        for missing_preloader in [false, true] {
            let workspace = Workspace::new();
            workspace.write("run_bepinex.sh", b"original script");
            workspace.write("libdoorstop.dylib", b"original loader");
            if reinstall {
                workspace.write("BepInEx/core/BepInEx.dll", b"original core");
                workspace.write(PRELOADER, b"original preloader");
                workspace.write("BepInEx/plugins/keep.dll", b"user plugin");
            }
            let archive = workspace.archive(Package::MacOS, Some(SCRIPT));
            let replacement = workspace.0.join("BepInEx.Preloader.dll");
            if !missing_preloader {
                fs::write(&replacement, b"legacy macOS preloader").unwrap();
                fs::write(workspace.manifests(), b"blocked manifest directory").unwrap();
            }
            assert!(
                install_framework_archive(
                    &archive,
                    &workspace.game(),
                    &workspace.backups(),
                    &workspace.manifests(),
                    Package::MacOS,
                    reinstall,
                    "5.4.23.5",
                    Some(&replacement),
                )
                .is_err()
            );
            assert_eq!(
                fs::read(workspace.game().join("run_bepinex.sh")).unwrap(),
                b"original script"
            );
            assert_eq!(
                fs::read(workspace.game().join("libdoorstop.dylib")).unwrap(),
                b"original loader"
            );
            if reinstall {
                for (relative, expected) in [
                    ("BepInEx/core/BepInEx.dll", b"original core".as_slice()),
                    (PRELOADER, b"original preloader".as_slice()),
                    ("BepInEx/plugins/keep.dll", b"user plugin".as_slice()),
                ] {
                    assert_eq!(fs::read(workspace.game().join(relative)).unwrap(), expected);
                }
            } else {
                assert!(!workspace.game().join("BepInEx").exists());
            }
            assert!(archive::read_manifest(&workspace.manifests(), BEPINEX_MANIFEST_ID).is_none());
        }
    }
}

#[test]
#[ignore = "Requires OC2_BEPINEX_LEGACY_MACOS_DIR with the original ZIP and legacy DLL"]
fn installs_the_actual_macos_archive_and_legacy_preloader() {
    let assets = PathBuf::from(
        std::env::var_os("OC2_BEPINEX_LEGACY_MACOS_DIR")
            .expect("Set OC2_BEPINEX_LEGACY_MACOS_DIR to the original ZIP and legacy DLL"),
    );
    assert!(assets.is_absolute());
    let archive = assets.join("BepInEx_macos_universal_5.4.23.5.zip");
    let replacement = assets.join("BepInEx.Preloader.dll");
    archive::validate_download_file(&archive, None, Some(Package::MacOS.digest())).unwrap();
    archive::validate_download_file(
        &replacement,
        Some(crate::bepinex::LEGACY_MACOS_PRELOADER_SIZE),
        Some(crate::bepinex::LEGACY_MACOS_PRELOADER_DIGEST),
    )
    .unwrap();
    let workspace = Workspace::new();
    for reinstall in [false, true] {
        install_framework_archive(
            &archive,
            &workspace.game(),
            &workspace.backups(),
            &workspace.manifests(),
            Package::MacOS,
            reinstall,
            crate::bepinex::PACKAGE_VERSION,
            Some(&replacement),
        )
        .unwrap();
        assert_eq!(
            fs::read(workspace.game().join(PRELOADER)).unwrap(),
            fs::read(&replacement).unwrap()
        );
        assert!(workspace.game().join("BepInEx/core/BepInEx.dll").is_file());
        assert!(
            fs::read_to_string(workspace.game().join("run_bepinex.sh"))
                .unwrap()
                .contains("executable_name=\"Overcooked2.app\"")
        );
    }
}
