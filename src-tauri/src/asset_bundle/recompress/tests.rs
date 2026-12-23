use super::*;
use std::cell::Cell;

pub(crate) fn fixture(data: &[u8], at_end: bool) -> Vec<u8> {
    let options = xz2::stream::LzmaOptions::new_preset(1).unwrap();
    let stream = xz2::stream::Stream::new_lzma_encoder(&options).unwrap();
    let mut encoder = xz2::write::XzEncoder::new_stream(Vec::new(), stream);
    encoder.write_all(data).unwrap();
    let encoded = encoder.finish().unwrap();
    let packed = [&encoded[..5], &encoded[13..]].concat();
    bundle_fixture(&[(data.len(), 0x41, packed)], at_end)
}

fn bundle_fixture(blocks: &[(usize, u16, Vec<u8>)], at_end: bool) -> Vec<u8> {
    let mut info = vec![0; 16];
    info.extend_from_slice(&(blocks.len() as u32).to_be_bytes());
    for (plain, flags, packed) in blocks {
        info.extend_from_slice(&(*plain as u32).to_be_bytes());
        info.extend_from_slice(&(packed.len() as u32).to_be_bytes());
        info.extend_from_slice(&flags.to_be_bytes());
    }
    let total = blocks.iter().map(|block| block.0).sum::<usize>();
    info.extend_from_slice(&1u32.to_be_bytes());
    info.extend_from_slice(&0i64.to_be_bytes());
    info.extend_from_slice(&(total as i64).to_be_bytes());
    info.extend_from_slice(&4u32.to_be_bytes());
    info.extend_from_slice(b"CAB-test\0");
    let mut bundle = b"UnityFS\0".to_vec();
    bundle.extend_from_slice(&6u32.to_be_bytes());
    bundle.extend_from_slice(b"5.x.x\02018.4.0f1\0");
    let size_offset = bundle.len();
    bundle.extend_from_slice(&0i64.to_be_bytes());
    bundle.extend_from_slice(&(info.len() as u32).to_be_bytes());
    bundle.extend_from_slice(&(info.len() as u32).to_be_bytes());
    bundle.extend_from_slice(&(if at_end { 0xc0u32 } else { 0x40u32 }).to_be_bytes());
    if !at_end {
        bundle.extend_from_slice(&info);
    }
    for (_, _, packed) in blocks {
        bundle.extend_from_slice(packed);
    }
    if at_end {
        bundle.extend(info);
    }
    let size = bundle.len() as i64;
    bundle[size_offset..size_offset + 8].copy_from_slice(&size.to_be_bytes());
    bundle
}

fn mixed_lz4_fixture(at_end: bool) -> Vec<u8> {
    let data = (0..CHUNK_SIZE + 4_321)
        .map(|i| (i % 251) as u8)
        .collect::<Vec<_>>();
    let hc = |level| Some(lz4::block::CompressionMode::HIGHCOMPRESSION(level));
    bundle_fixture(
        &[
            (13, 0x40, b"raw block\0abc".to_vec()),
            (
                data.len(),
                2,
                lz4::block::compress(&data, None, false).unwrap(),
            ),
            (
                data.len(),
                3,
                lz4::block::compress(&data, hc(3), false).unwrap(),
            ),
            (
                data.len(),
                0x43,
                lz4::block::compress(&data, hc(12), false).unwrap(),
            ),
        ],
        at_end,
    )
}

#[test]
fn front_and_end_metadata_preserve_payload_and_skip_second_conversion() {
    let data = (0..400_000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    for at_end in [false, true] {
        let source = fixture(&data, at_end);
        let output = to_lz4hc3(&source, &|_, _| {}, &|| true).unwrap().unwrap();
        assert_eq!(
            read_bundle_entries(&source).unwrap(),
            read_bundle_entries(&output).unwrap()
        );
        assert_eq!(
            content_digest(&source).unwrap(),
            content_digest(&output).unwrap()
        );
        let layout = bundle_layout(&output).unwrap();
        assert_eq!(layout.blocks.len(), 4);
        assert!(layout.blocks.iter().all(|b| b.2 == 3));
        let mut position = layout.data_start;
        for (block, (_, packed, _)) in data.chunks(CHUNK_SIZE).zip(&layout.blocks) {
            let expected = lz4::block::compress(
                block,
                Some(lz4::block::CompressionMode::HIGHCOMPRESSION(3)),
                false,
            )
            .unwrap();
            assert_eq!(&output[position..position + packed], expected);
            position += packed;
        }
        assert!(to_lz4hc3(&output, &|_, _| {}, &|| true).unwrap().is_none());
        // Existing ordinary LZ4 blocks use the same decoder and remain untouched.
        let mut ordinary = output.clone();
        let info_start = read_bundle_header(&output, output.len())
            .unwrap()
            .info_start;
        for i in 0..layout.blocks.len() {
            let flag = info_start + 20 + i * 10 + 8;
            ordinary[flag..flag + 2].copy_from_slice(&2u16.to_be_bytes());
        }
        assert!(
            to_lz4hc3(&ordinary, &|_, _| {}, &|| true)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn mixed_lz4_hc3_hc12_and_raw_blocks_roundtrip_through_one_lzma_stream() {
    for at_end in [false, true] {
        let source = mixed_lz4_fixture(at_end);
        let entries = read_bundle_entries(&source).unwrap();
        let digest = content_digest(&source).unwrap();
        let lzma = convert_bytes(&source, Recompression::Lzma, &|_, _| {}, &|| true)
            .unwrap()
            .unwrap();
        let layout = bundle_layout(&lzma).unwrap();
        assert!(matches!(layout.blocks.as_slice(), [(_, _, 0x41)]));
        assert!(lzma.len() < source.len());
        assert_eq!(read_bundle_entries(&lzma).unwrap(), entries);
        assert_eq!(content_digest(&lzma).unwrap(), digest);
        assert!(
            convert_bytes(&lzma, Recompression::Lzma, &|_, _| {}, &|| true)
                .unwrap()
                .is_none()
        );
        let hc3 = to_lz4hc3(&lzma, &|_, _| {}, &|| true).unwrap().unwrap();
        assert_eq!(read_bundle_entries(&hc3).unwrap(), entries);
        assert_eq!(content_digest(&hc3).unwrap(), digest);
    }
}

#[test]
fn pause_during_encoding_or_readback_does_not_produce_a_replacement() {
    let data = vec![7; 1024 * 1024];
    for (source, target) in [
        (fixture(&data, false), Recompression::Lz4Hc3),
        (mixed_lz4_fixture(false), Recompression::Lzma),
    ] {
        let plain = bundle_layout(&source).unwrap().total;
        for stop_at in [CHUNK_SIZE, plain + 1] {
            let stopped = Cell::new(false);
            let last = Cell::new(0);
            let result = convert_bytes(
                &source,
                target,
                &|done, total| {
                    assert_eq!(total, 2 * plain);
                    assert!(done > last.replace(done));
                    stopped.set(done >= stop_at);
                },
                &|| !stopped.get(),
            )
            .unwrap();
            assert!(result.is_none());
            assert!(stopped.get() && last.get() < 2 * plain);
        }
    }
}

#[test]
fn truncated_bundle_cannot_convert() {
    let mut source = fixture(&vec![7; 1024], false);
    source.pop();
    assert!(to_lz4hc3(&source, &|_, _| {}, &|| true).is_err());
}

#[test]
fn recompresses_large_info_without_changing_level_metadata() {
    let Some(path) = std::env::var_os("OC2_LARGE_INFO_FIXTURE") else {
        return;
    };
    let path = Path::new(&path);
    let parse = |path| {
        let entries = read_bundle_metadata_file(path).expect("read large info metadata nodes");
        metadata_documents(entries)
            .find_map(|(_, file)| collect_level_set(&file))
            .expect("parse level set metadata")
    };
    let before = parse(path);
    let mut output = tempfile::NamedTempFile::new().unwrap();
    let target = Recompression::Lz4Hc3;
    if convert_file(path, output.as_file_mut(), target, &|_, _| {}, &|| true)
        .expect("process large info")
    {
        assert_eq!(parse(output.path()), before);
        let mut skipped = tempfile::tempfile().unwrap();
        assert!(!convert_file(output.path(), &mut skipped, target, &|_, _| {}, &|| true).unwrap());
    } else {
        assert!(!needs_conversion(path, target).unwrap());
    }
}

#[test]
fn incompressible_block_stays_raw() {
    let mut state = 0x12345678u32;
    let data = (0..CHUNK_SIZE)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect::<Vec<_>>();
    let source = fixture(&data, false);
    let output = to_lz4hc3(&source, &|_, _| {}, &|| true).unwrap().unwrap();
    assert_eq!(bundle_layout(&output).unwrap().blocks[0].2, 0);
    assert_eq!(
        read_bundle_entries(&source).unwrap(),
        read_bundle_entries(&output).unwrap()
    );
    assert!(to_lz4hc3(&output, &|_, _| {}, &|| true).unwrap().is_none());
    assert!(
        convert_bytes(&output, Recompression::Lzma, &|_, _| {}, &|| true)
            .unwrap()
            .is_none()
    );
}

#[test]
#[ignore = "requires the installed pear info fixture"]
fn real_lzma_info_recompresses_without_changing_entries() {
    let path = std::env::var_os("OC2_LZMA_INFO_FIXTURE").map(std::path::PathBuf::from).unwrap_or_else(||
        "E:/SteamLibrary/steamapps/common/Overcooked! 2/BepInEx/plugins/OC2DIYLevel/levels/pear_v11.0(菊花梨）/info_pear".into()
    );
    let source = std::fs::read(path).expect("real info fixture");
    let output = to_lz4hc3(&source, &|_, _| {}, &|| true)
        .expect("recompress")
        .expect("LZMA fixture");
    assert_ne!(source, output);
    assert_eq!(
        read_bundle_entries(&source).unwrap(),
        read_bundle_entries(&output).unwrap()
    );
    assert_eq!(
        parse_level_set(&source).unwrap(),
        parse_level_set(&output).unwrap()
    );
}
