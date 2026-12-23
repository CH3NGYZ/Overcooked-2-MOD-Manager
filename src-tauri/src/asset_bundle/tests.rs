use super::*;

#[test]
fn bundle_range_limit_is_per_read_and_node_bounds_stay_checked() {
    let node_start = 100;
    let node_size = MAX_BUNDLE_RANGE_BYTES;
    assert_eq!(
        checked_node_range(node_start, node_size, 0, node_size, node_start + node_size).unwrap(),
        (node_start, node_start + node_size)
    );
    assert!(matches!(
        checked_node_range(0, node_size + 1, 0, node_size + 1, node_size + 1),
        Err(ParseError::Corrupt(reason)) if reason == "range too large"
    ));
    assert!(matches!(
        checked_node_range(0, node_size, node_size, 1, node_size),
        Err(ParseError::Corrupt(reason)) if reason == "node range"
    ));
    assert!(matches!(
        checked_node_range(usize::MAX, node_size, 1, 1, usize::MAX),
        Err(ParseError::Corrupt(reason)) if reason == "node range"
    ));
    assert!(matches!(
        checked_node_range(0, node_size, usize::MAX, 1, node_size),
        Err(ParseError::Corrupt(reason)) if reason == "node range"
    ));
}

#[test]
fn serialized_metadata_prefix_accepts_exact_cap_and_rejects_one_byte_more() {
    for offset in [
        MAX_SERIALIZED_METADATA_BYTES,
        MAX_SERIALIZED_METADATA_BYTES + 1,
    ] {
        let mut requests = Vec::new();
        let result = read_serialized_metadata(|start, size| {
            requests.push((start, size));
            if size != 48 {
                return Err(ParseError::MissingLevelSetInfo);
            }
            let mut header = vec![0; size];
            header[8..12].copy_from_slice(&22u32.to_be_bytes());
            header[32..40].copy_from_slice(&(offset as u64).to_be_bytes());
            Ok(header)
        });
        if offset == MAX_SERIALIZED_METADATA_BYTES {
            assert!(matches!(result, Err(ParseError::MissingLevelSetInfo)));
            assert_eq!(requests, [(0, 48), (0, offset)]);
        } else {
            assert!(
                matches!(result, Err(ParseError::Corrupt(reason)) if reason == "SerializedFile metadata range")
            );
            assert_eq!(requests, [(0, 48)]);
        }
    }
}

fn raw_bundle_layout(
    blocks: &[usize],
    nodes: &[(i64, i64, &str)],
    payload_len: usize,
    at_end: bool,
) -> (Vec<u8>, Vec<u8>) {
    let mut table = vec![0; 16];
    table.extend((blocks.len() as u32).to_be_bytes());
    for &size in blocks {
        table.extend((size as u32).to_be_bytes());
        table.extend((size as u32).to_be_bytes());
        table.extend(0u16.to_be_bytes());
    }
    table.extend((nodes.len() as u32).to_be_bytes());
    for &(offset, size, name) in nodes {
        table.extend(offset.to_be_bytes());
        table.extend(size.to_be_bytes());
        table.extend(4u32.to_be_bytes());
        table.extend(name.as_bytes());
        table.push(0);
    }
    let mut header = b"UnityFS\0\0\0\0\x06".to_vec();
    header.extend(b"5.x.x\02018.4.0f1\0");
    let length = header.len() + 20 + table.len() + payload_len;
    header.extend((length as u64).to_be_bytes());
    header.extend((table.len() as u32).to_be_bytes());
    header.extend((table.len() as u32).to_be_bytes());
    header.extend((if at_end { 0xc0u32 } else { 0x40u32 }).to_be_bytes());
    (header, table)
}

#[test]
fn reads_past_256_mib_in_a_logical_cab_without_reading_the_gap() {
    // Only the header and the last six bytes exist in this source; incidental
    // reads of the 256 MiB gap will fail, not allocate hundreds of megabytes.
    struct SparseSource {
        prefix: Vec<u8>,
        tail_start: usize,
        position: usize,
    }
    impl Read for SparseSource {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let mut bytes = if self.position < self.prefix.len() {
                &self.prefix[self.position..]
            } else if self.position >= self.tail_start {
                &b"abcdef"[(self.position - self.tail_start).min(6)..]
            } else {
                panic!("read an unrequested part of the CAB at {}", self.position);
            };
            let count = bytes.read(buffer)?;
            self.position += count;
            Ok(count)
        }
    }
    impl Seek for SparseSource {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            let SeekFrom::Start(pos) = pos else {
                unreachable!()
            };
            self.position = pos as usize;
            Ok(pos)
        }
    }

    let boundary = MAX_BUNDLE_RANGE_BYTES + 8;
    let node_size = boundary + 4;
    let (mut prefix, table) = raw_bundle_layout(
        &[boundary, 4],
        &[(0, node_size as i64, "CAB-large")],
        node_size,
        false,
    );
    prefix.extend(table);
    let length = prefix.len() + node_size;
    let tail_start = length - 6;
    prefix.resize(BUNDLE_PREFIX_SIZE, 0);
    let mut source = SparseSource {
        prefix,
        tail_start,
        position: 0,
    };
    let layout = ranges::read_layout(&mut source, length).unwrap();
    let node = &layout.directory[0];
    let requests = [
        (boundary, Some(4)),
        (boundary - 2, Some(4)),
        (node_size, Some(0)),
    ];
    let bytes = ranges::read_ranges(&mut source, &layout, node, &requests, None).unwrap();
    assert_eq!(bytes, [b"cdef".to_vec(), b"abcd".to_vec(), vec![]]);
    assert!(matches!(
        ranges::read_ranges(
            &mut source, &layout, node,
            &[(0, Some(MAX_BUNDLE_RANGE_BYTES)), (boundary, Some(1))], None,
        ),
        Err(ParseError::Corrupt(reason)) if reason == "range too large"
    ));
    assert!(matches!(
        read_metadata_entries(source, length),
        Err(ParseError::Corrupt(reason)) if reason == "range too large"
    ));
}

#[test]
fn rejects_invalid_extents_even_for_unused_nodes_and_blocks() {
    let (mut header, table) = raw_bundle_layout(
        &[4, 8],
        &[(0, 4, "CAB-valid"), (5, 8, "CAB-unused.resS")],
        12,
        false,
    );
    header.extend(table);
    header.extend([0; 12]);
    assert!(
        matches!(bundle_layout(&header), Err(ParseError::Corrupt(reason)) if reason == "node range")
    );

    // The last packed block would extend into the table at the end.
    let (mut header, table) = raw_bundle_layout(&[4, 8], &[(0, 4, "CAB-valid")], 8, true);
    header.extend([0; 8]);
    header.extend(table);
    assert!(
        matches!(bundle_layout(&header), Err(ParseError::Corrupt(reason)) if reason == "block range")
    );
}

#[cfg(feature = "bundle-recompression")]
#[test]
fn batches_overlapping_lzma_ranges_in_request_order() {
    let data: Vec<_> = (0..(300 * 1024)).map(|i| (i % 251) as u8).collect();
    let bundle = recompress::tests::fixture(&data, false);
    let mut source = std::io::Cursor::new(&bundle);
    let layout = ranges::read_layout(&mut source, bundle.len()).unwrap();
    let boundary = 128 * 1024;
    let requests = [(data.len() - 9, 9), (boundary - 4, 10), (boundary - 2, 5)];
    let actual = ranges::read_ranges(
        &mut source,
        &layout,
        &layout.directory[0],
        &requests.map(|(start, size)| (start, Some(size))),
        None,
    )
    .unwrap();
    assert_eq!(
        actual,
        requests.map(|(start, size)| data[start..start + size].to_vec())
    );
}

/// 用真实 info 文件验证解析结果。
///
/// 期望值来自 UnityPy（社区标准的 Unity 资源解析库）独立解析的结果，
/// 写死在测试里，运行时不依赖 Python。
///
/// 路径来自开发者本机的游戏安装；找不到文件时跳过（CI 上没有游戏），
/// 本地跑就能立刻发现解析回归。
fn game_info(name: &str) -> Option<Vec<u8>> {
    let path = format!(
        "E:/SteamLibrary/steamapps/common/Overcooked! 2/BepInEx/plugins/OC2DIYLevel/levels/{name}/info_{name}"
    );
    std::fs::read(&path).ok()
}

#[test]
fn parses_test_level_metadata() {
    let Some(bytes) = game_info("test_level") else {
        eprintln!("跳过：本机没有 test_level（CI 环境）");
        return;
    };
    let parsed = parse_level_set(&bytes).expect("应能解析 test_level");
    assert_eq!(parsed.name, "Test");
    assert_eq!(parsed.name_zh.as_deref(), Some("测试"));
    assert_eq!(parsed.author, "GUA");
    assert_eq!(parsed.version, "0.5.1");
    assert_eq!(parsed.uid, "24f57368-9ec4-a216-ec44-824ffdc33d66");
    assert_eq!(parsed.levels.len(), 5);
    assert_eq!(parsed.levels[0].name, "Test 1");
    assert_eq!(parsed.levels[0].name_zh.as_deref(), Some("测试 1"));
    assert_eq!(parsed.levels[0].scene_name, "s_test_level");
    assert_eq!(parsed.levels[0].min_order_count, 2);
    assert_eq!(parsed.levels[0].max_order_count, 5);
}

#[test]
fn parses_oc1_story_metadata() {
    let Some(bytes) = game_info("oc1_story") else {
        eprintln!("跳过：本机没有 oc1_story（CI 环境）");
        return;
    };
    let parsed = parse_level_set(&bytes).expect("应能解析 oc1_story");
    assert_eq!(parsed.name, "Overcooked 1 - Story");
    assert_eq!(parsed.name_zh.as_deref(), Some("胡闹厨房 1 - 主线"));
    // 作者留空：官方导出的关卡集没有填 author
    assert_eq!(parsed.author, "");
    assert_eq!(parsed.version, "1.0.1");
    assert_eq!(parsed.levels.len(), 28);
    assert_eq!(parsed.levels[0].scene_name, "s_oc1_story_1_1");
}

#[test]
fn rejects_non_bundle_data() {
    assert!(matches!(
        parse_level_set(b"not an asset bundle at all"),
        Err(ParseError::NotABundle)
    ));
}

#[test]
fn parses_large_info_without_expanding_external_resource_streams() {
    let Some(path) = std::env::var_os("OC2_LARGE_INFO_FIXTURE") else {
        return;
    };
    let input = read_level_set_metadata_input(std::path::Path::new(&path))
        .expect("read large info through bounded ranges");
    assert!(!input.digest().is_empty());
    let parsed = input
        .parse()
        .expect("parse metadata without external streams");
    assert!(!parsed.name.is_empty());
    assert!(!parsed.levels.is_empty());
}

/// 真实目录的端到端耗时基准（`#[ignore]`，只在本地手动跑）。
///
/// ```text
/// cargo test --manifest-path src-tauri/Cargo.toml --lib -- --ignored --nocapture bench_real_level_sets
/// ```
///
/// 存在的意义是把「首次解析慢」拆成三段可比的数字：读盘、SHA-256、解压+解对象表。
/// 换哈希算法、换 LZMA 实现（纯 Rust `lzma-rs` ↔ liblzma 绑定）、改并行度时
/// 前后各跑一次，才谈得上「快了多少」。目录用 `OC2_BENCH_LEVELS` 覆盖，
/// 默认取开发者本机的游戏安装；没有目录就跳过（CI 上没有游戏）。
#[test]
#[ignore]
fn bench_real_level_sets() {
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};

    let root = std::path::PathBuf::from(std::env::var("OC2_BENCH_LEVELS").unwrap_or_else(|_| {
        "E:/SteamLibrary/steamapps/common/Overcooked! 2/BepInEx/plugins/OC2DIYLevel".into()
    }));
    if !root.is_dir() {
        eprintln!("跳过：没有关卡集目录（设置 OC2_BENCH_LEVELS 指向 OC2DIYLevel）");
        return;
    }

    let mut targets: Vec<std::path::PathBuf> = Vec::new();
    for side in ["levels", "disabled"] {
        let Ok(entries) = std::fs::read_dir(root.join(side)) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(&dir) else {
                continue;
            };
            for file in files.flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                if name.starts_with("info") {
                    targets.push(file.path());
                    break;
                }
            }
        }
    }
    targets.sort();
    if targets.is_empty() {
        eprintln!("跳过：{} 下一个关卡集都没找到", root.display());
        return;
    }

    let (mut read_all, mut hash_all, mut parse_all) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    for path in &targets {
        let start = Instant::now();
        let bytes = std::fs::read(path).expect("读取 info 失败");
        let read = start.elapsed();

        let start = Instant::now();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let _ = hasher.finalize();
        let hash = start.elapsed();

        let start = Instant::now();
        let parsed = parse_level_set(&bytes);
        let parse = start.elapsed();

        read_all += read;
        hash_all += hash;
        parse_all += parse;
        let label = path
            .parent()
            .and_then(|parent| parent.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        eprintln!(
            "{label:>16} {:>7.1} MiB  读 {:>7.1} ms  哈希 {:>7.1} ms  解析 {:>8.1} ms  {}",
            bytes.len() as f64 / (1024.0 * 1024.0),
            read.as_secs_f64() * 1000.0,
            hash.as_secs_f64() * 1000.0,
            parse.as_secs_f64() * 1000.0,
            if parsed.is_ok() { "ok" } else { "err" },
        );
    }
    eprintln!(
        "合计 {} 份：读 {:.0} ms  哈希 {:.0} ms  解析 {:.0} ms  → 串行总计 {:.0} ms",
        targets.len(),
        read_all.as_secs_f64() * 1000.0,
        hash_all.as_secs_f64() * 1000.0,
        parse_all.as_secs_f64() * 1000.0,
        (read_all + hash_all + parse_all).as_secs_f64() * 1000.0,
    );
}

/// 用真实发布的地图 ZIP 里的 info 验证解析（RW 地图 v0.73）。
///
/// 这条比内置的两份更适合当回归基线：它是**线上真实分发**的资源，
/// 作者用的是另一套导出环境。文件放在 `.tmp/info_rw`（下载后提取），
/// 不存在时跳过。
#[test]
fn parses_published_rw_level_set() {
    let Ok(bytes) = std::fs::read(".tmp/info_rw") else {
        eprintln!("跳过：没有 .tmp/info_rw");
        return;
    };
    let parsed = parse_level_set(&bytes).expect("应能解析 RW 地图");
    assert_eq!(parsed.name, "RW_LevelSet");
    assert_eq!(parsed.name_zh.as_deref(), Some("RW_关卡合集"));
    assert_eq!(parsed.author, "RW");
    assert_eq!(parsed.version, "0.73");
    assert_eq!(
        parsed.base_uid.as_deref(),
        Some("2f39ebdb-529c-4894-b732-dc76f953ce13")
    );
    assert_eq!(parsed.levels.len(), 10);
}
