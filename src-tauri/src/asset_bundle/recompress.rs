//! Lossless UnityFS compression rewrite; serialized objects and CAB names stay unchanged.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write},
    path::Path,
};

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

const CHUNK_SIZE: usize = 128 * 1024;
const LZMA_MEMORY_LIMIT: u64 = 128 * 1024 * 1024;

/// `output` must be a separate, readable and writable staging file. Publish it
/// only on `Ok(true)` and after checking that the source still matches the snapshot.
pub(crate) fn to_lz4hc3_file(
    source: &Path,
    output: &mut File,
    progress: &dyn Fn(usize, usize),
    should_continue: &dyn Fn() -> bool,
) -> Result<bool, ParseError> {
    if !should_continue() {
        return Ok(false);
    }
    let mut source = File::open(source)?;
    let length = usize::try_from(source.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    let Some(length) = convert(&mut source, length, output, progress, should_continue)? else {
        return Ok(false);
    };
    output.set_len(length as u64)?;
    Ok(true)
}

fn read_range(
    input: &mut (impl Read + Seek),
    start: usize,
    size: usize,
) -> Result<Vec<u8>, ParseError> {
    input.seek(SeekFrom::Start(start as u64))?;
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn convert(
    source: &mut (impl Read + Seek),
    length: usize,
    output: &mut (impl Read + Write + Seek),
    progress: &dyn Fn(usize, usize),
    should_continue: &dyn Fn() -> bool,
) -> Result<Option<usize>, ParseError> {
    let (layout, header, info, directory_start) =
        bundle_conversion_layout(length, |start, size| read_range(source, start, size))?;
    if !layout.blocks.iter().any(|block| block.2 & 63 == 1) {
        return Ok(None);
    }
    if header.version != 6 || header.flags & !0xff != 0 || header.flags & 0x40 == 0 {
        return Err(ParseError::Corrupt("unsupported conversion layout".into()));
    }
    let [(plain, packed, kind)] = *layout.blocks.as_slice() else {
        return Err(ParseError::Corrupt("unsupported conversion blocks".into()));
    };
    if kind & !0x7f != 0 {
        return Err(ParseError::Corrupt("unsupported conversion blocks".into()));
    }
    if layout
        .directory
        .iter()
        .any(|(_, offset, size)| offset.checked_add(*size).is_none_or(|end| end > plain))
    {
        return Err(ParseError::Corrupt("directory extent".into()));
    }
    let data_end = if header.flags & 0x80 != 0 {
        header.info_start
    } else {
        length
    };
    if layout.data_start.checked_add(packed) != Some(data_end) {
        return Err(ParseError::Corrupt("data extent".into()));
    }

    let prefix = read_range(source, 0, header.size_offset)?;
    source.seek(SeekFrom::Start(layout.data_start as u64))?;
    let mut decoder = lzma_reader(source, packed)?;
    let directory = &info[directory_start..];
    let count = plain.div_ceil(CHUNK_SIZE);
    let table_size = count * 10;
    let info_size = u32::try_from(20 + table_size + directory.len())
        .map_err(|_| ParseError::Corrupt("info too large".into()))?;
    output.rewind()?;
    output.write_all(&prefix)?;
    output.write_all(&0i64.to_be_bytes())?;
    output.write_all(&info_size.to_be_bytes())?;
    output.write_all(&info_size.to_be_bytes())?;
    // Front metadata is uncompressed and data blocks are independently decompressible.
    output.write_all(&0x40u32.to_be_bytes())?;
    output.write_all(&info[..16])?;
    output.write_all(&(count as u32).to_be_bytes())?;
    let table_start = output.stream_position()?;
    output.seek(SeekFrom::Current(table_size as i64))?;
    output.write_all(directory)?;
    drop(info);

    let mut records = Vec::with_capacity(table_size);
    let mut decoded_hash = Sha256::new();
    let mut chunk = vec![0; CHUNK_SIZE];
    let progress_total = plain.saturating_mul(2);
    for start in (0..plain).step_by(CHUNK_SIZE) {
        if !should_continue() {
            return Ok(None);
        }
        let chunk = &mut chunk[..(plain - start).min(CHUNK_SIZE)];
        decoder.read_exact(chunk).map_err(lzma_error)?;
        decoded_hash.update(&*chunk);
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
            (&*chunk, 0u16)
        };
        output.write_all(payload)?;
        records.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
        records.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        records.extend_from_slice(&kind.to_be_bytes());
        progress(start + chunk.len(), progress_total);
    }
    if !should_continue() {
        return Ok(None);
    }
    if decoder.read(&mut [0]).map_err(lzma_error)? != 0 {
        return Err(ParseError::Corrupt("LZMA size overflow".into()));
    }
    drop(decoder);
    let output_len = usize::try_from(output.stream_position()?)
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    let bundle_size =
        i64::try_from(output_len).map_err(|_| ParseError::Corrupt("file too large".into()))?;
    output.seek(SeekFrom::Start(header.size_offset as u64))?;
    output.write_all(&bundle_size.to_be_bytes())?;
    output.seek(SeekFrom::Start(table_start))?;
    output.write_all(&records)?;
    output.flush()?;

    let rewritten = bundle_layout_with_limit(output_len, usize::MAX, |start, size| {
        read_range(output, start, size)
    })?;
    if rewritten.total != plain || rewritten.directory_digest != layout.directory_digest {
        return Err(ParseError::Corrupt(
            "recompression directory mismatch".into(),
        ));
    }
    output.seek(SeekFrom::Start(rewritten.data_start as u64))?;
    let mut verified_hash = Sha256::new();
    let mut verified_length = 0usize;
    let mut verified_packed = rewritten.data_start;
    for (plain_block, packed_block, kind) in rewritten.blocks {
        if !should_continue() {
            return Ok(None);
        }
        if !matches!(kind, 0 | 3) || plain_block > CHUNK_SIZE || packed_block > plain_block {
            return Err(ParseError::Corrupt("recompression block extent".into()));
        }
        verified_packed = verified_packed
            .checked_add(packed_block)
            .filter(|&end| end <= output_len)
            .ok_or_else(|| ParseError::Corrupt("recompression block extent".into()))?;
        let mut payload = vec![0; packed_block];
        output.read_exact(&mut payload)?;
        let block = decompress(&payload, plain_block, Compression::from_flags(kind as u32)?)?;
        verified_hash.update(&block);
        verified_length += block.len();
        if verified_length < plain {
            progress(plain.saturating_add(verified_length), progress_total);
        }
    }
    if verified_length != plain
        || verified_packed != output_len
        || verified_hash.finalize() != decoded_hash.finalize()
    {
        return Err(ParseError::Corrupt("recompression content mismatch".into()));
    }
    if !should_continue() {
        return Ok(None);
    }
    progress(progress_total, progress_total);
    Ok(Some(output_len))
}

pub(super) fn lzma_error(error: io::Error) -> ParseError {
    match error.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData => {
            ParseError::Corrupt(format!("lzma: {error}"))
        }
        _ => ParseError::Io(error),
    }
}

/// UnityFS stores five LZMA properties bytes and omits the stream length field.
/// The synthetic LZMA-alone header directs liblzma to decode through the EOS marker.
pub(super) fn lzma_reader(
    mut input: impl Read,
    packed_len: usize,
) -> Result<impl Read, ParseError> {
    let payload_len = packed_len
        .checked_sub(5)
        .ok_or_else(|| ParseError::Corrupt("LZMA properties truncated".into()))?;
    let mut header = [0xff; 13];
    input.read_exact(&mut header[..5])?;
    let input = Cursor::new(header).chain(input.take(payload_len as u64));
    let decoder = xz2::stream::Stream::new_lzma_decoder(LZMA_MEMORY_LIMIT)
        .map_err(|error| ParseError::Corrupt(format!("lzma: {error}")))?;
    Ok(LzmaReader {
        input: BufReader::with_capacity(CHUNK_SIZE, input),
        decoder,
        ended: false,
    })
}

struct LzmaReader<R> {
    input: R,
    decoder: xz2::stream::Stream,
    ended: bool,
}

impl<R: BufRead> Read for LzmaReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        use xz2::stream::{Action, Status};
        if self.ended || output.is_empty() {
            return Ok(0);
        }
        loop {
            let input = self.input.fill_buf()?;
            let action = if input.is_empty() {
                Action::Finish
            } else {
                Action::Run
            };
            let before_in = self.decoder.total_in();
            let before_out = self.decoder.total_out();
            let status = self
                .decoder
                .process(input, output, action)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let consumed = (self.decoder.total_in() - before_in) as usize;
            let produced = (self.decoder.total_out() - before_out) as usize;
            self.input.consume(consumed);
            self.ended = status == Status::StreamEnd;
            if self.ended || produced > 0 {
                return Ok(produced);
            }
            if consumed == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete LZMA stream",
                ));
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn to_lz4hc3(
    bytes: &[u8],
    progress: &dyn Fn(usize, usize),
    should_continue: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>, ParseError> {
    if !should_continue() {
        return Ok(None);
    }
    let mut output = Cursor::new(Vec::new());
    Ok(convert(
        &mut Cursor::new(bytes),
        bytes.len(),
        &mut output,
        progress,
        should_continue,
    )?
    .map(|_| output.into_inner()))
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
        let path = Path::new(&path);
        let parse = |path| {
            let entries = read_bundle_metadata_file(path).expect("read large info metadata nodes");
            metadata_documents(entries)
                .find_map(|(_, file)| collect_level_set(&file))
                .expect("parse level set metadata")
        };
        let before = parse(path);
        let mut output = tempfile::NamedTempFile::new().unwrap();
        if to_lz4hc3_file(path, output.as_file_mut(), &|_, _| {}, &|| true)
            .expect("process large info")
        {
            assert_eq!(parse(output.path()), before);
            let mut skipped = tempfile::tempfile().unwrap();
            assert!(!to_lz4hc3_file(output.path(), &mut skipped, &|_, _| {}, &|| true).unwrap());
        } else {
            assert!(!bundle_needs_conversion(path).unwrap());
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
