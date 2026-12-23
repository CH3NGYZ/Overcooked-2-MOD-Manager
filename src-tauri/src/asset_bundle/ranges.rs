//! Bounded reads of logical UnityFS node ranges, independent of the source's storage.
use super::*;
use std::{fs::File, path::Path};

pub(super) fn read_at(
    source: &mut (impl Read + Seek),
    start: usize,
    output: &mut [u8],
) -> Result<(), ParseError> {
    source.seek(SeekFrom::Start(start as u64))?;
    source.read_exact(output)?;
    Ok(())
}

pub(super) fn read_layout(
    source: &mut (impl Read + Seek),
    length: usize,
) -> Result<BundleLayout, ParseError> {
    bundle_layout_with_limit(length, usize::MAX, |start, size| {
        if start.checked_add(size).is_none_or(|end| end > length) {
            return Err(ParseError::Corrupt("bundle truncated".into()));
        }
        let mut bytes = vec![0; size];
        read_at(source, start, &mut bytes)?;
        Ok(bytes)
    })
}

pub(crate) fn read_bundle_file_range(
    path: &Path,
    name: &str,
    offset: usize,
    size: Option<usize>,
    cache: Option<&BundleBlockCache>,
) -> Result<Vec<u8>, ParseError> {
    read_bundle_file_ranges(path, name, &[(offset, size)], cache).map(|mut ranges| ranges.remove(0))
}

pub(crate) fn read_bundle_file_ranges(
    path: &Path,
    name: &str,
    requests: &[(usize, Option<usize>)],
    cache: Option<&BundleBlockCache>,
) -> Result<Vec<Vec<u8>>, ParseError> {
    let mut source = File::open(path)?;
    let length = usize::try_from(source.metadata()?.len())
        .map_err(|_| ParseError::Corrupt("file too large".into()))?;
    let layout = match cache {
        Some(cache) => cache.layout(path, || read_layout(&mut source, length))?,
        None => std::sync::Arc::new(read_layout(&mut source, length)?),
    };
    let node = layout
        .directory
        .iter()
        .find(|(node, _, _)| node == name)
        .ok_or_else(|| ParseError::Corrupt("missing node".into()))?;
    read_ranges(
        &mut source,
        &layout,
        node,
        requests,
        cache.map(|cache| (path, cache)),
    )
}

#[derive(Clone, Copy)]
struct Span {
    index: usize,
    start: usize,
    end: usize,
}

pub(super) fn read_ranges(
    source: &mut (impl Read + Seek),
    layout: &BundleLayout,
    (_, node_start, node_size): &(String, usize, usize),
    requests: &[(usize, Option<usize>)],
    cache: Option<(&Path, &BundleBlockCache)>,
) -> Result<Vec<Vec<u8>>, ParseError> {
    let mut spans = Vec::with_capacity(requests.len());
    let mut sizes = Vec::with_capacity(requests.len());
    let mut sum = 0usize;
    for (index, &(offset, size)) in requests.iter().enumerate() {
        let size = size.unwrap_or(*node_size);
        let (start, end) = checked_node_range(*node_start, *node_size, offset, size, layout.total)?;
        sum = sum
            .checked_add(size)
            .filter(|&n| n <= MAX_BUNDLE_RANGE_BYTES)
            .ok_or_else(|| ParseError::Corrupt("range too large".into()))?;
        sizes.push(size);
        if start < end {
            spans.push(Span { index, start, end });
        }
    }
    let mut output: Vec<_> = sizes.iter().map(|&size| Vec::with_capacity(size)).collect();
    spans.sort_unstable_by_key(|span| span.start);
    let mut pending = spans.into_iter().peekable();
    let mut active: Vec<Span> = Vec::new();
    let mut overlaps = Vec::new();
    let mut packed = layout.data_start;
    let mut unpacked = 0usize;
    // The block table already checked these accumulations and packed extents.
    for &(block_size, compressed, flags) in &layout.blocks {
        active.retain(|span| span.end > unpacked);
        if active.is_empty() && pending.peek().is_none() {
            break;
        }
        let block_end = unpacked + block_size;
        while pending.peek().is_some_and(|span| span.start < block_end) {
            active.push(pending.next().unwrap());
        }
        if !active.is_empty() && block_size != 0 {
            overlaps.clear();
            overlaps.extend(active.iter().map(|span| Span {
                index: span.index,
                start: span.start.saturating_sub(unpacked),
                end: span.end.min(block_end) - unpacked,
            }));
            let compression = Compression::from_flags(u32::from(flags))?;
            if compression == Compression::None {
                if compressed != block_size {
                    return Err(ParseError::Corrupt("block size".into()));
                }
                for span in &overlaps {
                    let bytes = &mut output[span.index];
                    let start = bytes.len();
                    bytes.resize(start + span.end - span.start, 0);
                    read_at(source, packed + span.start, &mut bytes[start..])?;
                }
            } else {
                #[cfg(feature = "bundle-recompression")]
                if compression == Compression::Lzma
                    && (cache.is_none()
                        || block_size > block_cache::BUDGET
                        || compressed > MAX_BUNDLE_RANGE_BYTES)
                {
                    source.seek(SeekFrom::Start(packed as u64))?;
                    let decoded = recompress::lzma_reader(&mut *source, compressed)?;
                    copy_lzma_ranges(decoded, &overlaps, &mut output, block_size)?;
                    packed += compressed;
                    unpacked = block_end;
                    continue;
                }
                if compressed > MAX_BUNDLE_RANGE_BYTES || block_size > MAX_BUNDLE_RANGE_BYTES {
                    return Err(ParseError::Corrupt("block too large".into()));
                }
                let load = || {
                    let mut bytes = vec![0; compressed];
                    read_at(source, packed, &mut bytes)?;
                    let bytes = decompress(&bytes, block_size, compression)?;
                    if bytes.len() != block_size {
                        return Err(ParseError::Corrupt("block size".into()));
                    }
                    Ok(bytes)
                };
                let bytes = match cache {
                    Some((path, cache)) => cache.block(
                        (path.to_path_buf(), packed, compressed, block_size, flags),
                        load,
                    )?,
                    None => std::sync::Arc::new({
                        let mut load = load;
                        load()?
                    }),
                };
                for span in &overlaps {
                    output[span.index].extend_from_slice(&bytes[span.start..span.end]);
                }
            }
        }
        packed += compressed;
        unpacked = block_end;
    }
    if output
        .iter()
        .zip(sizes)
        .any(|(bytes, size)| bytes.len() != size)
    {
        return Err(ParseError::Corrupt("node truncated".into()));
    }
    Ok(output)
}

#[cfg(feature = "bundle-recompression")]
fn copy_lzma_ranges(
    mut decoded: impl Read,
    spans: &[Span],
    output: &mut [Vec<u8>],
    block_size: usize,
) -> Result<(), ParseError> {
    let end = spans.iter().map(|span| span.end).max().unwrap_or(0);
    let mut scratch = [0u8; 128 * 1024];
    let mut pending = spans.iter().peekable();
    let mut active = Vec::<&Span>::new();
    let mut cursor = 0;
    while cursor < end {
        let count = scratch.len().min(end - cursor);
        decoded
            .read_exact(&mut scratch[..count])
            .map_err(recompress::lzma_error)?;
        let chunk_end = cursor + count;
        active.retain(|span| span.end > cursor);
        while pending.peek().is_some_and(|span| span.start < chunk_end) {
            active.push(pending.next().unwrap());
        }
        for span in &active {
            let from = span.start.max(cursor) - cursor;
            let until = span.end.min(chunk_end) - cursor;
            output[span.index].extend_from_slice(&scratch[from..until]);
        }
        cursor = chunk_end;
    }
    if end == block_size && decoded.read(&mut [0]).map_err(recompress::lzma_error)? != 0 {
        return Err(ParseError::Corrupt("block size".into()));
    }
    Ok(())
}
