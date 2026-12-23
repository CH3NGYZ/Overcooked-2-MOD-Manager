//! Exercise the real binary, including precedence, content detection and source preservation.
use std::process::{Command, Output};

fn cli(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_oc2-info"))
        .args(arguments)
        .env(
            "OC2_MAP_REQUIRES",
            "invalid JSON that conversion must ignore",
        )
        .output()
        .unwrap()
}

#[test]
fn conversion_modes_require_one_path_and_reject_old_or_mixed_options() {
    for arguments in [
        vec!["--convert"],
        vec!["--convert2lz4hc3"],
        vec!["--convert2lzma"],
        vec!["--convert2lz4hc3", ""],
        vec!["--help", "--convert2lz4hc3"],
        vec!["--convert2lz4hc3", "--json"],
        vec!["--convert2lz4hc3", "first", "--convert2lz4hc3", "second"],
        vec!["--convert2lz4hc3", "first", "--convert2lzma", "second"],
        vec!["--info", "file", "--convert2lzma"],
    ] {
        let output = cli(&arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(output.stdout.is_empty());
    }
    let legacy = cli(&["--convert", "unused-path"]);
    assert_eq!(legacy.status.code(), Some(2));
    assert!(
        String::from_utf8(legacy.stderr)
            .unwrap()
            .contains("已改名为 --convert2lz4hc3")
    );
    assert!(cli(&["--help"]).status.success());
    assert_eq!(cli(&["--not-an-option"]).status.code(), Some(2));
}

#[cfg(not(feature = "bundle-recompression"))]
#[test]
fn read_only_build_refuses_conversion() {
    for mode in ["--convert2lz4hc3", "--convert2lzma"] {
        let output = cli(&["--help", mode, "unused-path", "--json"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8(output.stderr).unwrap().contains("只读版"));
    }
}

#[cfg(feature = "bundle-recompression")]
mod writable {
    use super::*;
    use std::{fs, io::Write, path::Path, time::SystemTime};

    /// Valid UnityFS container with arbitrary scene bytes, rather than a LevelSetInfo object.
    fn fixture(data: &[u8], compression: u16, at_end: bool) -> Vec<u8> {
        let packed = match compression {
            0 => data.to_vec(),
            1 => {
                let options = native_xz2::stream::LzmaOptions::new_preset(1).unwrap();
                let stream = native_xz2::stream::Stream::new_lzma_encoder(&options).unwrap();
                let mut encoder = native_xz2::write::XzEncoder::new_stream(Vec::new(), stream);
                encoder.write_all(data).unwrap();
                let encoded = encoder.finish().unwrap();
                [&encoded[..5], &encoded[13..]].concat()
            }
            2 => lz4::block::compress(data, None, false).unwrap(),
            3 => lz4::block::compress(
                data,
                Some(lz4::block::CompressionMode::HIGHCOMPRESSION(12)),
                false,
            )
            .unwrap(),
            _ => unreachable!(),
        };
        let mut info = vec![0; 16];
        info.extend_from_slice(&1u32.to_be_bytes());
        info.extend_from_slice(&(data.len() as u32).to_be_bytes());
        info.extend_from_slice(&(packed.len() as u32).to_be_bytes());
        info.extend_from_slice(&(0x40 | compression).to_be_bytes());
        info.extend_from_slice(&1u32.to_be_bytes());
        info.extend_from_slice(&0i64.to_be_bytes());
        info.extend_from_slice(&(data.len() as i64).to_be_bytes());
        info.extend_from_slice(&4u32.to_be_bytes());
        info.extend_from_slice(b"CAB-scene\0");
        let mut bytes = b"UnityFS\0".to_vec();
        bytes.extend_from_slice(&6u32.to_be_bytes());
        bytes.extend_from_slice(b"5.x.x\02018.4.0f1\0");
        let size_offset = bytes.len();
        bytes.extend_from_slice(&0i64.to_be_bytes());
        bytes.extend_from_slice(&(info.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&(info.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&(if at_end { 0xc0u32 } else { 0x40u32 }).to_be_bytes());
        if at_end {
            bytes.extend(packed);
            bytes.extend(info);
        } else {
            bytes.extend(info);
            bytes.extend(packed);
        }
        let length = bytes.len() as i64;
        bytes[size_offset..size_offset + 8].copy_from_slice(&length.to_be_bytes());
        bytes
    }

    fn convert(mode: &str, path: &Path) -> Output {
        cli(&[mode, path.to_str().unwrap()])
    }

    const TO_LZ4HC3: &str = "--convert2lz4hc3";
    const TO_LZMA: &str = "--convert2lzma";

    fn assert_payload(path: &Path, expected: &[u8]) {
        let bytes = fs::read(path).unwrap();
        let mut reader = unityfs::Reader::new(bytes, unityfs::UnityVersion::default());
        let bundle = unityfs::Bundle::read(&mut reader).expect("converted Bundle must decode");
        assert_eq!(bundle.files.len(), 1);
        assert_eq!(bundle.files[0].name, "CAB-scene");
        assert_eq!(bundle.files[0].data, expected);
    }

    fn snapshot(path: &Path) -> (Vec<u8>, SystemTime) {
        (
            fs::read(path).unwrap(),
            fs::metadata(path).unwrap().modified().unwrap(),
        )
    }

    #[test]
    fn generic_scene_conversion_overrides_all_other_operations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("场景 with spaces");
        let payload = vec![37u8; 300_000];
        fs::write(&path, fixture(&payload, 1, true)).unwrap();
        let output = cli(&[
            "--unknown",
            "--help",
            "--info",
            "missing-info",
            "--json",
            "--print",
            "missing-note",
            "--requires",
            "bad",
            TO_LZ4HC3,
            path.to_str().unwrap(),
            "--asset-version",
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty());
        assert_payload(&path, &payload);
        let converted = snapshot(&path);
        assert!(convert(TO_LZ4HC3, &path).status.success());
        assert_eq!(snapshot(&path), converted, "second pass must not write");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn reverse_recurses_converts_lz4_and_hc12_and_preserves_skipped_files() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("子目录");
        fs::create_dir(&nested).unwrap();
        let payload = (0..350_000).map(|i| (i % 239) as u8).collect::<Vec<_>>();
        let lz4 = dir.path().join("lz4");
        let hc12 = nested.join("hc12");
        fs::write(&lz4, fixture(&payload, 2, false)).unwrap();
        fs::write(&hc12, fixture(&payload, 3, true)).unwrap();
        let raw = dir.path().join("raw");
        let lzma = nested.join("already-lzma");
        fs::write(&raw, fixture(&payload, 0, false)).unwrap();
        fs::write(&lzma, fixture(&payload, 1, false)).unwrap();
        let raw_before = snapshot(&raw);
        let lzma_before = snapshot(&lzma);

        let output = cli(&["--help", TO_LZMA, dir.path().to_str().unwrap(), "--json"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("已转换 2")
        );
        assert_eq!(snapshot(&raw), raw_before);
        assert_eq!(snapshot(&lzma), lzma_before);
        let encoded = [snapshot(&lz4), snapshot(&hc12)];
        assert!(convert(TO_LZMA, dir.path()).status.success());
        for (path, before) in [lz4, hc12].into_iter().zip(encoded) {
            assert_eq!(snapshot(&path), before, "second pass must not write");
            let output = convert(TO_LZ4HC3, &path);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8(output.stderr)
                    .unwrap()
                    .contains("已转换 1")
            );
            assert_payload(&path, &payload);
        }
    }

    #[test]
    fn recursive_scan_detects_contents_and_never_writes_skipped_files() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("子目录 with spaces");
        fs::create_dir(&nested).unwrap();
        let payload = vec![19u8; 280_000];
        let first = dir.path().join("looks-like-text.txt");
        let second = nested.join(".hidden_bundle");
        fs::write(&first, fixture(&payload, 1, false)).unwrap();
        fs::write(&second, fixture(&payload, 1, true)).unwrap();
        let mut untouched = Vec::new();
        for kind in [0, 2, 3] {
            let path = nested.join(format!("compression-{kind}"));
            fs::write(&path, fixture(&payload, kind, false)).unwrap();
            untouched.push((path.clone(), snapshot(&path)));
        }
        for (name, data) in [
            ("not-a-bundle.bundle", &b"ordinary file"[..]),
            ("empty", &b""[..]),
        ] {
            let path = dir.path().join(name);
            fs::write(&path, data).unwrap();
            untouched.push((path.clone(), snapshot(&path)));
        }
        let output = convert(TO_LZ4HC3, dir.path());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty());
        let report = String::from_utf8(output.stderr).unwrap();
        assert!(
            report.contains(
                "扫描 7 个文件，已转换 2，跳过非 UnityFS 2，跳过无需转换 3，跳过链接 0，失败 0"
            ),
            "{report}"
        );
        for (path, before) in &untouched {
            assert_eq!(&snapshot(path), before, "{}", path.display());
        }
        assert_payload(&first, &payload);
        assert_payload(&second, &payload);
        let output = convert(TO_LZ4HC3, dir.path());
        assert!(output.status.success());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("已转换 0")
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
        assert_eq!(fs::read_dir(&nested).unwrap().count(), 4);
    }

    #[test]
    fn broken_and_unsupported_bundles_do_not_stop_other_files_or_overwrite_sources() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("scene");
        fs::write(&good, fixture(b"scene data", 1, false)).unwrap();
        let broken = dir.path().join("broken");
        fs::write(&broken, b"UnityFS\0broken header").unwrap();
        let unsupported = dir.path().join("unsupported");
        let mut bytes = fixture(b"unsupported data", 1, false);
        bytes[8..12].copy_from_slice(&5u32.to_be_bytes());
        fs::write(&unsupported, bytes).unwrap();
        let original = [snapshot(&broken), snapshot(&unsupported)];
        let output = convert(TO_LZ4HC3, dir.path());
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let report = String::from_utf8(output.stderr).unwrap();
        assert!(report.contains("已转换 1"), "{report}");
        assert!(report.contains("失败 2"), "{report}");
        assert!(report.contains("broken") && report.contains("unsupported"));
        assert_eq!(snapshot(&broken), original[0]);
        assert_eq!(snapshot(&unsupported), original[1]);
        assert_payload(&good, b"scene data");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn invalid_lz4_payload_does_not_replace_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalid-lz4");
        let payload = b"bad blocks should fail";
        let mut bytes = fixture(payload, 2, false);
        // Keep the UnityFS layout valid while corrupting the LZ4 token stream.
        let data_start = bytes.len() - lz4::block::compress(payload, None, false).unwrap().len();
        bytes[data_start..].fill(0xff);
        fs::write(&path, bytes).unwrap();
        let before = snapshot(&path);
        assert_eq!(convert(TO_LZMA, &path).status.code(), Some(1));
        assert_eq!(snapshot(&path), before);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn missing_target_fails_and_plain_file_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("not-here");
        assert_eq!(convert(TO_LZ4HC3, &missing).status.code(), Some(1));
        let plain = dir.path().join("plain");
        fs::write(&plain, b"plain bytes").unwrap();
        let before = snapshot(&plain);
        assert!(convert(TO_LZMA, &plain).status.success());
        assert_eq!(snapshot(&plain), before);
    }

    #[test]
    fn readonly_lzma_file_is_preserved_without_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("read-only");
        fs::write(&path, fixture(b"read-only scene payload", 1, false)).unwrap();
        let before = snapshot(&path);
        let permissions = fs::metadata(&path).unwrap().permissions();
        let mut readonly = permissions.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();
        let output = convert(TO_LZ4HC3, &path);
        let after = snapshot(&path);
        fs::set_permissions(&path, permissions).unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("源文件为只读")
        );
        assert_eq!(after, before);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn directory_junction_loop_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let junction = dir.path().join("cycle");
        let created = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&junction)
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        let output = convert(TO_LZ4HC3, dir.path());
        fs::remove_dir(&junction).unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("跳过链接 1，失败 0")
        );
    }
}
