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

#[path = "recompress/encoding.rs"]
mod encoding;

impl Recompression {
    fn matches_source(self, layout: &BundleLayout) -> bool {
        layout.blocks.iter().any(|&(_, _, flags)| match self {
            Self::Lz4Hc3 => flags & 63 == 1,
            Self::Lzma => matches!(flags & 63, 2 | 3),
        })
    }
}

/// Inspect only the header and block table before allocating staging files.
pub(crate) fn needs_conversion(path: &Path, target: Recompression) -> Result<bool, ParseError> {
    let mut file = File::open(path)?;
    let length = file_length(&file)?;
    Ok(target.matches_source(&ranges::read_layout(&mut file, length)?))
}

fn file_length(file: &File) -> Result<usize, ParseError> {
    usize::try_from(file.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))
}

/// `output` must be a separate, readable and writable staging file. Publish it
/// only on `Ok(true)` and after checking that the source still matches the snapshot.
pub(crate) fn convert_file(
    source: &Path,
    output: &mut File,
    target: Recompression,
    progress: &dyn Fn(usize, usize),
    should_continue: &dyn Fn() -> bool,
) -> Result<bool, ParseError> {
    if !should_continue() {
        return Ok(false);
    }
    let mut source = File::open(source)?;
    let length = file_length(&source)?;
    let Some(length) = convert(
        &mut source,
        length,
        output,
        target,
        progress,
        should_continue,
    )?
    else {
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
    target: Recompression,
    progress: &dyn Fn(usize, usize),
    should_continue: &dyn Fn() -> bool,
) -> Result<Option<usize>, ParseError> {
    let ParsedBundleLayout {
        layout,
        header,
        info,
        directory_start,
    } = parse_bundle_layout(length, usize::MAX, |start, size| {
        read_range(source, start, size)
    })?;
    if !target.matches_source(&layout) {
        return Ok(None);
    }
    if header.version != 6 || header.flags & !0xff != 0 || header.flags & 0x40 == 0 {
        return Err(ParseError::Corrupt("unsupported conversion layout".into()));
    }
    if layout
        .blocks
        .iter()
        .any(|&(_, _, flags)| flags & !0x7f != 0 || flags & 63 > 3)
        || (matches!(target, Recompression::Lz4Hc3) && layout.blocks.len() != 1)
    {
        return Err(ParseError::Corrupt("unsupported conversion blocks".into()));
    }
    let data_end = if header.flags & 0x80 != 0 {
        header.info_start
    } else {
        length
    };
    if !fills_data_extent(&layout, data_end) {
        return Err(ParseError::Corrupt("data extent".into()));
    }
    // Either input or output uses the game's single LZMA block layout (u32 sizes).
    let plain = u32::try_from(layout.total)
        .map_err(|_| ParseError::Corrupt("LZMA block too large".into()))?;
    let count = match target {
        Recompression::Lz4Hc3 => (plain as usize).div_ceil(CHUNK_SIZE),
        Recompression::Lzma => 1,
    };
    let prefix = read_range(source, 0, header.size_offset)?;
    let directory = &info[directory_start..];
    let table_size = count * 10;
    let info_size = u32::try_from(20 + table_size + directory.len())
        .map_err(|_| ParseError::Corrupt("info too large".into()))?;
    output.rewind()?;
    output.write_all(&prefix)?;
    output.write_all(&0i64.to_be_bytes())?;
    output.write_all(&info_size.to_be_bytes())?;
    output.write_all(&info_size.to_be_bytes())?;
    output.write_all(&0x40u32.to_be_bytes())?; // Uncompressed front metadata.
    output.write_all(&info[..16])?;
    output.write_all(&(count as u32).to_be_bytes())?;
    let table_start = output.stream_position()?;
    output.seek(SeekFrom::Current(table_size as i64))?;
    output.write_all(directory)?;
    drop(info);
    let data_start = output.stream_position()?;

    let mut records = Vec::with_capacity(table_size);
    let mut decoded_hash = Sha256::new();
    let plain_size = plain as usize;
    let progress_total = plain_size.saturating_mul(2);
    let mut encoded_length = 0;
    let mut record_progress = |chunk: &[u8]| {
        decoded_hash.update(chunk);
        encoded_length += chunk.len();
        progress(encoded_length, progress_total);
    };
    match target {
        Recompression::Lz4Hc3 => {
            if !visit_decoded(source, &layout, should_continue, |chunk| {
                encoding::write_lz4hc3(output, &mut records, chunk)?;
                record_progress(chunk);
                Ok(())
            })? {
                return Ok(None);
            }
        }
        Recompression::Lzma => {
            let mut encoder = encoding::lzma_encoder(&mut *output)?;
            if !visit_decoded(source, &layout, should_continue, |chunk| {
                encoder.write_all(chunk)?;
                record_progress(chunk);
                Ok(())
            })? {
                return Ok(None);
            }
            encoder.finish()?;
            let packed = u32::try_from(output.stream_position()? - data_start)
                .map_err(|_| ParseError::Corrupt("compressed LZMA block too large".into()))?;
            encoding::push_record(&mut records, plain, packed, 0x41);
        }
    }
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
    if rewritten.total != plain_size || rewritten.directory_digest != layout.directory_digest {
        return Err(ParseError::Corrupt(
            "recompression directory mismatch".into(),
        ));
    }
    let valid_blocks = match target {
        Recompression::Lz4Hc3 => {
            rewritten.blocks.len() == count
                && rewritten.blocks.iter().all(|&(size, packed, flags)| {
                    matches!(flags, 0 | 3) && size <= CHUNK_SIZE && packed <= size
                })
        }
        Recompression::Lzma => matches!(rewritten.blocks.as_slice(), [(_, _, 0x41)]),
    };
    if !valid_blocks || !fills_data_extent(&rewritten, output_len) {
        return Err(ParseError::Corrupt("recompression block extent".into()));
    }
    let mut verified_hash = Sha256::new();
    let mut verified_length = 0;
    if !visit_decoded(output, &rewritten, should_continue, |chunk| {
        verified_hash.update(chunk);
        verified_length += chunk.len();
        if verified_length < plain_size {
            progress(plain_size.saturating_add(verified_length), progress_total);
        }
        Ok(())
    })? {
        return Ok(None);
    }
    if verified_length != plain_size || verified_hash.finalize() != decoded_hash.finalize() {
        return Err(ParseError::Corrupt("recompression content mismatch".into()));
    }
    progress(progress_total, progress_total);
    Ok(Some(output_len))
}

// The layout parser already bounds each packed block by the end of the file.
fn fills_data_extent(layout: &BundleLayout, end: usize) -> bool {
    layout.data_start + layout.blocks.iter().map(|block| block.1).sum::<usize>() == end
}

fn visit_decoded(
    source: &mut (impl Read + Seek),
    layout: &BundleLayout,
    should_continue: &dyn Fn() -> bool,
    mut visit: impl FnMut(&[u8]) -> Result<(), ParseError>,
) -> Result<bool, ParseError> {
    let mut chunk = vec![0; CHUNK_SIZE];
    let mut offset = layout.data_start;
    source.seek(SeekFrom::Start(offset as u64))?;
    for &(plain, packed, kind) in &layout.blocks {
        if !should_continue() {
            return Ok(false);
        }
        let compression = Compression::from_flags(kind.into())?;
        let mut read_chunks = |decoded: &mut dyn Read| -> Result<bool, ParseError> {
            let lzma = compression == Compression::Lzma;
            for start in (0..plain).step_by(CHUNK_SIZE) {
                if !should_continue() {
                    return Ok(false);
                }
                let chunk = &mut chunk[..(plain - start).min(CHUNK_SIZE)];
                decoded
                    .read_exact(chunk)
                    .map_err(|err| if lzma { lzma_error(err) } else { err.into() })?;
                visit(chunk)?;
            }
            if lzma {
                if !should_continue() {
                    return Ok(false);
                }
                if decoded.read(&mut [0]).map_err(lzma_error)? != 0 {
                    return Err(ParseError::Corrupt("LZMA size overflow".into()));
                }
            }
            Ok(true)
        };
        offset += packed;
        let completed = match compression {
            Compression::None if plain == packed => read_chunks(source)?,
            Compression::None => return Err(ParseError::Corrupt("raw block size".into())),
            Compression::Lzma => {
                let completed = read_chunks(&mut lzma_reader(&mut *source, packed)?)?;
                // A valid stream can end before the last byte of its declared block.
                if completed {
                    source.seek(SeekFrom::Start(offset as u64))?;
                }
                completed
            }
            Compression::Lz4 | Compression::Lz4HighCompression => {
                // Raw LZ4 requires one complete block, not the whole bundle, in memory.
                if plain > MAX_BUNDLE_RANGE_BYTES || packed > MAX_BUNDLE_RANGE_BYTES {
                    return Err(ParseError::Corrupt("LZ4 block too large".into()));
                }
                let mut payload = vec![0; packed];
                source.read_exact(&mut payload)?;
                let block = decompress(&payload, plain, compression)?;
                if block.len() != plain {
                    return Err(ParseError::Corrupt("LZ4 block size".into()));
                }
                read_chunks(&mut block.as_slice())?
            }
        };
        if !completed {
            return Ok(false);
        }
    }
    Ok(should_continue())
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
    convert_bytes(bytes, Recompression::Lz4Hc3, progress, should_continue)
}

#[cfg(test)]
fn convert_bytes(
    bytes: &[u8],
    target: Recompression,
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
        target,
        progress,
        should_continue,
    )?
    .map(|_| output.into_inner()))
}

#[cfg(test)]
#[path = "recompress/tests.rs"]
pub(crate) mod tests;
