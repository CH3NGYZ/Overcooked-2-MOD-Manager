use super::*;

pub(super) fn write_lz4hc3(
    output: &mut impl Write,
    records: &mut Vec<u8>,
    chunk: &[u8],
) -> Result<(), ParseError> {
    // UnityFS stores raw blocks without a frame header or an in-band size.
    let compressed = lz4::block::compress(
        chunk,
        Some(lz4::block::CompressionMode::HIGHCOMPRESSION(3)),
        false,
    )
    .map_err(|err| ParseError::Corrupt(format!("LZ4HC3 compression: {err}")))?;
    let (payload, kind) = if compressed.len() < chunk.len() {
        (compressed.as_slice(), 3)
    } else {
        (chunk, 0)
    };
    output.write_all(payload)?;
    push_record(records, chunk.len() as u32, payload.len() as u32, kind);
    Ok(())
}

pub(super) fn push_record(records: &mut Vec<u8>, plain: u32, packed: u32, kind: u16) {
    records.extend_from_slice(&plain.to_be_bytes());
    records.extend_from_slice(&packed.to_be_bytes());
    records.extend_from_slice(&kind.to_be_bytes());
}

pub(super) fn lzma_encoder(
    output: impl Write,
) -> Result<xz2::write::XzEncoder<impl Write>, ParseError> {
    use xz2::stream::{LzmaOptions, Stream};
    let stream = LzmaOptions::new_preset(6)
        .and_then(|options| Stream::new_lzma_encoder(&options))
        .map_err(|err| ParseError::Corrupt(format!("LZMA compression: {err}")))?;
    Ok(xz2::write::XzEncoder::new_stream(
        UnityLzmaWriter {
            output,
            header_written: 0,
        },
        stream,
    ))
}

struct UnityLzmaWriter<W> {
    output: W,
    header_written: usize,
}

impl<W: Write> Write for UnityLzmaWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Keep the five property bytes and the EOS-terminated data, not the .lzma size field.
        let written = match self.header_written {
            n @ 0..5 => self.output.write(&bytes[..bytes.len().min(5 - n)])?,
            n @ 5..13 => bytes.len().min(13 - n),
            _ => return self.output.write(bytes),
        };
        self.header_written += written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}
