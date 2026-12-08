//! Lossless UnityFS compression rewrite; serialized objects and CAB names stay unchanged.
use super::*;
use sha2::{Digest, Sha256};

pub(crate) fn content_digest(bytes: &[u8]) -> Result<[u8; 32], ParseError> {
    let layout =
        bundle_layout_with_limit(bytes.len(), MAX_CONVERSION_UNPACKED_SIZE, |start, size| {
            let end = start
                .checked_add(size)
                .ok_or_else(|| ParseError::Corrupt("range overflow".into()))?;
            bytes
                .get(start..end)
                .map(|part| part.to_vec())
                .ok_or_else(|| ParseError::Corrupt("bundle truncated".into()))
        })?;
    let mut header = BundleReader { bytes, pos: 8 };
    let version = header.u32()?;
    header.cstr()?;
    header.cstr()?;
    let mut digest = Sha256::new();
    digest.update(&bytes[..header.pos]);
    header.i64()?;
    let metadata_size = header.u32()? as usize;
    header.u32()?;
    let flags = header.u32()?;
    if version != 6
        || flags & !0xff != 0
        || flags & 0x40 == 0
        || layout.directory.is_empty()
        || layout.directory.iter().any(|(_, offset, size)| {
            offset
                .checked_add(*size)
                .is_none_or(|end| end > layout.total)
        })
    {
        return Err(ParseError::Corrupt("unsupported duplicate layout".into()));
    }
    let data_end = if flags & 0x80 != 0 {
        bytes.len() - metadata_size
    } else {
        bytes.len()
    };
    digest.update(layout.directory_digest);
    let mut reader = BundleReader {
        bytes,
        pos: layout.data_start,
    };
    for (size, packed, kind) in layout.blocks {
        let block = decompress(
            reader.take(packed)?,
            size,
            Compression::from_flags(kind as u32)?,
        )?;
        if reader.pos > data_end || block.len() != size {
            return Err(ParseError::Corrupt("duplicate block extent".into()));
        }
        digest.update(&block);
    }
    if reader.pos != data_end {
        return Err(ParseError::Corrupt("duplicate data extent".into()));
    }
    Ok(digest.finalize().into())
}

pub(crate) fn to_lz4hc3(
    bytes: &[u8],
    progress: &dyn Fn(usize, usize),
    should_continue: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>, ParseError> {
    if !should_continue() {
        return Ok(None);
    }
    let layout =
        bundle_layout_with_limit(bytes.len(), MAX_CONVERSION_UNPACKED_SIZE, |start, size| {
            let end = start
                .checked_add(size)
                .ok_or_else(|| ParseError::Corrupt("range overflow".into()))?;
            bytes
                .get(start..end)
                .map(|part| part.to_vec())
                .ok_or_else(|| ParseError::Corrupt("bundle truncated".into()))
        })?;
    if !layout.blocks.iter().any(|b| b.2 & 63 == 1) {
        return Ok(None);
    }
    let mut header = BundleReader { bytes, pos: 8 };
    let version = header.u32()?;
    let _ = header.cstr()?;
    let _ = header.cstr()?;
    let size_offset = header.pos;
    let _ = header.i64()?;
    let info_size = header.u32()? as usize;
    let info_raw_size = header.u32()? as usize;
    let flags = header.u32()?;
    // Match FastInit's supported independent UnityFS layout; reject unknown flags.
    if version != 6 || flags & !0xff != 0 || flags & 0x40 == 0 {
        return Err(ParseError::Corrupt("unsupported conversion layout".into()));
    }
    if layout.blocks.len() != 1 || layout.blocks[0].2 & !0x7f != 0 {
        return Err(ParseError::Corrupt("unsupported conversion blocks".into()));
    }
    let info_start = if flags & 0x80 != 0 {
        bytes
            .len()
            .checked_sub(info_size)
            .ok_or_else(|| ParseError::Corrupt("info extent".into()))?
    } else {
        header.pos
    };
    let info = decompress(
        &bytes[info_start..info_start + info_size],
        info_raw_size,
        Compression::from_flags(flags)?,
    )?;
    let mut cursor = BundleReader {
        bytes: &info,
        pos: 16,
    };
    let count = cursor.u32()? as usize;
    cursor.take(
        count
            .checked_mul(10)
            .ok_or_else(|| ParseError::Corrupt("block count".into()))?,
    )?;
    let directory = &info[cursor.pos..];
    if layout.directory.iter().any(|(_, offset, size)| {
        offset
            .checked_add(*size)
            .is_none_or(|end| end > layout.total)
    }) {
        return Err(ParseError::Corrupt("directory extent".into()));
    }
    let data_end = layout
        .data_start
        .checked_add(layout.blocks.iter().map(|b| b.1).sum::<usize>());
    let expected_end = if flags & 0x80 != 0 {
        info_start
    } else {
        bytes.len()
    };
    if data_end != Some(expected_end) {
        return Err(ParseError::Corrupt("data extent".into()));
    }
    let mut encoded = Vec::new();
    let mut records = Vec::new();
    let mut decoded_hash = Sha256::new();
    let mut decoded_total = 0usize;
    let mut encoded_plain_total = 0usize;
    let mut offset = layout.data_start;
    for (size, compressed, kind) in &layout.blocks {
        let end = offset
            .checked_add(*compressed)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| ParseError::Corrupt("block range".into()))?;
        let compression = Compression::from_flags(*kind as u32)?;
        let block = if compression == Compression::Lzma {
            let Some(block) = decode_lzma(&bytes[offset..end], *size, should_continue)? else {
                return Ok(None);
            };
            block
        } else {
            decompress(&bytes[offset..end], *size, compression)?
        };
        if block.len() != *size {
            return Err(ParseError::Corrupt("block size".into()));
        }
        decoded_hash.update(&block);
        decoded_total = decoded_total
            .checked_add(block.len())
            .ok_or_else(|| ParseError::Corrupt("bundle too large".into()))?;
        for chunk in block.chunks(128 * 1024) {
            if !should_continue() {
                return Ok(None);
            }
            // UnityFS stores raw LZ4HC level 3 blocks without a frame header.
            let compressed = lz4::block::compress(
                chunk,
                Some(lz4::block::CompressionMode::HIGHCOMPRESSION(3)),
                false,
            )
            .map_err(|err| ParseError::Corrupt(format!("LZ4HC3 compression: {err}")))?;
            let (payload, kind) = if compressed.len() < chunk.len() {
                (compressed.as_slice(), 3u16)
            } else {
                (chunk, 0u16)
            };
            records.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
            records.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            records.extend_from_slice(&kind.to_be_bytes());
            encoded.extend_from_slice(payload);
            encoded_plain_total = encoded_plain_total
                .checked_add(chunk.len())
                .ok_or_else(|| ParseError::Corrupt("bundle too large".into()))?;
        }
        offset = end;
        progress(
            decoded_total.saturating_add(encoded_plain_total),
            layout.total.saturating_mul(2),
        );
    }
    if decoded_total != layout.total {
        return Err(ParseError::Corrupt("bundle size mismatch".into()));
    }
    let mut output_info = info[..16].to_vec();
    output_info.extend_from_slice(&((records.len() / 10) as u32).to_be_bytes());
    output_info.extend(records);
    output_info.extend_from_slice(directory);
    // FastInit writes uncompressed metadata at the front; retain hash and raw directory records.
    let compressed_info = output_info.clone();
    let mut output = bytes[..size_offset].to_vec();
    output.extend_from_slice(&0i64.to_be_bytes());
    output.extend_from_slice(&(compressed_info.len() as u32).to_be_bytes());
    output.extend_from_slice(&(output_info.len() as u32).to_be_bytes());
    // Front metadata is uncompressed, data blocks are independently decompressible.
    output.extend_from_slice(&(flags & 0x40).to_be_bytes());
    output.extend(compressed_info);
    output.extend(encoded);
    let size = output.len() as i64;
    output[size_offset..size_offset + 8].copy_from_slice(&size.to_be_bytes());
    // Compare every internal file, including streams, before permitting replacement.
    let rewritten =
        bundle_layout_with_limit(output.len(), MAX_CONVERSION_UNPACKED_SIZE, |start, size| {
            let end = start
                .checked_add(size)
                .ok_or_else(|| ParseError::Corrupt("range overflow".into()))?;
            output
                .get(start..end)
                .map(|part| part.to_vec())
                .ok_or_else(|| ParseError::Corrupt("bundle truncated".into()))
        })?;
    let expected_hash = decoded_hash.finalize();
    let mut verified_hash = Sha256::new();
    let mut verified_length = 0usize;
    let mut position = rewritten.data_start;
    for (plain, packed, kind) in &rewritten.blocks {
        if !should_continue() {
            return Ok(None);
        }
        let block = decompress(
            &output[position..position + packed],
            *plain,
            Compression::from_flags(*kind as u32)?,
        )?;
        verified_length += block.len();
        verified_hash.update(&block);
        position += packed;
    }
    if verified_length != decoded_total
        || verified_hash.finalize() != expected_hash
        || rewritten.directory_digest != layout.directory_digest
    {
        return Err(ParseError::Corrupt("recompression content mismatch".into()));
    }
    progress(
        layout.total.saturating_mul(2),
        layout.total.saturating_mul(2),
    );
    Ok(Some(output))
}

/// Bound each native decoder call so a newly running game can stop background CPU work.
fn decode_lzma(
    bytes: &[u8],
    size: usize,
    should_continue: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>, ParseError> {
    if bytes.len() < 5 || size > 512 * 1024 * 1024 {
        return Err(ParseError::Corrupt("LZMA extent".into()));
    }
    let mut input = bytes[..5].to_vec();
    input.extend_from_slice(&u64::MAX.to_le_bytes());
    input.extend_from_slice(&bytes[5..]);
    let mut stream = xz2::stream::Stream::new_lzma_decoder(u64::MAX)
        .map_err(|e| ParseError::Corrupt(e.to_string()))?;
    let mut output = Vec::with_capacity(size);
    loop {
        if !should_continue() {
            return Ok(None);
        }
        let before = stream.total_in();
        let mut chunk = Vec::with_capacity((size.saturating_sub(output.len()) + 1).min(128 * 1024));
        let status = stream
            .process_vec(
                &input[before as usize..],
                &mut chunk,
                xz2::stream::Action::Finish,
            )
            .map_err(|e| ParseError::Corrupt(e.to_string()))?;
        let produced = chunk.len();
        output.extend(chunk);
        if output.len() > size {
            return Err(ParseError::Corrupt("LZMA size overflow".into()));
        }
        if status == xz2::stream::Status::StreamEnd {
            if output.len() != size {
                return Err(ParseError::Corrupt("LZMA size mismatch".into()));
            }
            return Ok(Some(output));
        }
        if stream.total_in() == before && produced == 0 {
            return Err(ParseError::Corrupt("LZMA stalled".into()));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn fixture(data: &[u8], at_end: bool) -> Vec<u8> {
        use std::io::Write;
        let options = xz2::stream::LzmaOptions::new_preset(1).unwrap();
        let stream = xz2::stream::Stream::new_lzma_encoder(&options).unwrap();
        let mut encoder = xz2::write::XzEncoder::new_stream(Vec::new(), stream);
        encoder.write_all(data).unwrap();
        let encoded = encoder.finish().unwrap();
        let mut packed = encoded[..5].to_vec();
        packed.extend_from_slice(&encoded[13..]);
        let mut info = vec![0; 16];
        info.extend_from_slice(&1u32.to_be_bytes());
        info.extend_from_slice(&(data.len() as u32).to_be_bytes());
        info.extend_from_slice(&(packed.len() as u32).to_be_bytes());
        info.extend_from_slice(&0x41u16.to_be_bytes());
        info.extend_from_slice(&1u32.to_be_bytes());
        info.extend_from_slice(&0i64.to_be_bytes());
        info.extend_from_slice(&(data.len() as i64).to_be_bytes());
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
        if at_end {
            bundle.extend(packed);
            bundle.extend(info);
        } else {
            bundle.extend(info);
            bundle.extend(packed);
        }
        let size = bundle.len() as i64;
        bundle[size_offset..size_offset + 8].copy_from_slice(&size.to_be_bytes());
        bundle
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
            assert_eq!(bundle_layout(&output).unwrap().blocks.len(), 4);
            assert_eq!(
                content_digest(&source).unwrap(),
                content_digest(&output).unwrap()
            );
            assert!(
                bundle_layout(&output)
                    .unwrap()
                    .blocks
                    .iter()
                    .all(|b| b.2 == 3)
            );
            let layout = bundle_layout(&output).unwrap();
            let mut position = layout.data_start;
            for (block, (_, packed, _)) in data.chunks(128 * 1024).zip(&layout.blocks) {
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
            let mut header = BundleReader {
                bytes: &ordinary,
                pos: 8,
            };
            header.u32().unwrap();
            header.cstr().unwrap();
            header.cstr().unwrap();
            header.i64().unwrap();
            header.u32().unwrap();
            header.u32().unwrap();
            header.u32().unwrap();
            let info_start = header.pos;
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
    fn pause_interrupts_lzma_between_chunks_without_producing_a_replacement() {
        use std::cell::Cell;
        let data = vec![7; 1024 * 1024];
        let source = fixture(&data, false);
        let calls = Cell::new(0);
        let result = to_lz4hc3(&source, &|_, _| {}, &|| {
            calls.set(calls.get() + 1);
            calls.get() <= 3
        })
        .unwrap();
        assert!(result.is_none());
        assert_eq!(calls.get(), 4);
        assert!(to_lz4hc3(&source, &|_, _| {}, &|| true).unwrap().is_some());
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
        let source = std::fs::read(path).expect("read large info fixture");
        let before = parse_level_set(&source).expect("parse original metadata");
        let output = to_lz4hc3(&source, &|_, _| {}, &|| true).expect("process large info");
        if let Some(output) = output {
            assert_eq!(parse_level_set(&output).unwrap(), before);
            assert!(to_lz4hc3(&output, &|_, _| {}, &|| true).unwrap().is_none());
        } else {
            assert!(
                !bundle_needs_conversion(std::path::Path::new(
                    &std::env::var("OC2_LARGE_INFO_FIXTURE").unwrap()
                ))
                .unwrap()
            );
        }
    }

    #[test]
    fn incompressible_block_stays_raw() {
        let mut state = 0x12345678u32;
        let data = (0..128 * 1024)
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
    }
    #[test]
    #[ignore = "requires the installed pear info fixture"]
    fn real_lzma_info_recompresses_without_changing_entries() {
        let path = std::env::var_os("OC2_LZMA_INFO_FIXTURE").map(std::path::PathBuf::from).unwrap_or_else(||
            "E:/SteamLibrary/steamapps/common/Overcooked! 2/BepInEx/plugins/OC2DIYLevel/levels/pear_v11.0(菊花梨）/info_pear".into()
        );
        let bytes = std::fs::read(path).expect("real info fixture");
        let source = bytes.clone();
        let output = to_lz4hc3(&source, &|_, _| {}, &|| true)
            .expect("recompress")
            .expect("LZMA fixture");
        assert_ne!(bytes, output);
        assert_eq!(
            read_bundle_entries(&source).unwrap(),
            read_bundle_entries(&output).unwrap()
        );
        assert_eq!(
            parse_level_set(&source).unwrap(),
            parse_level_set(&output).unwrap()
        );
    }
}
