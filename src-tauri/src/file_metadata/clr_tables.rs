use std::collections::BTreeSet;

// ECMA-335 II.22/24: type-system tables occupy bits 0x00 through 0x2c.
const TABLE_COUNT: usize = 0x2d;
const UNUSED_TAG: usize = TABLE_COUNT;
const TABLE_MASK: u64 = (1 << TABLE_COUNT) - 1;
const POINTERS: u64 = (1 << 0x03) | (1 << 0x05) | (1 << 0x07) | (1 << 0x13) | (1 << 0x16);
const ENC_MAP: u64 = 1 << 0x1f;
const EXTRA_DATA: u8 = 0x40;

pub(super) fn validate(
    stream: &[u8],
    compressed: bool,
    [strings, guids, blobs]: [&[u8]; 3],
) -> Option<()> {
    let [major, minor, heaps, _] = *<&[u8; 4]>::try_from(stream.get(4..8)?).ok()?;
    let valid = u64::from_le_bytes(stream.get(8..16)?.try_into().ok()?);
    // Sorted bits may also be set for absent tables; they don't affect the layout.
    let mut data = stream.get(24..)?;
    if !matches!((major, minor), (1 | 2, 0))
        || heaps & !(7 | EXTRA_DATA) != 0
        || valid & !TABLE_MASK != 0
        || (compressed && valid & (POINTERS | ENC_MAP) != 0)
    {
        return None;
    }
    let mut rows = [0_u32; TABLE_COUNT];
    for (table, count) in rows.iter_mut().enumerate() {
        if valid & (1 << table) != 0 {
            let (bytes, rest) = data.split_first_chunk::<4>()?;
            *count = u32::from_le_bytes(*bytes);
            if *count > 0x00ff_ffff {
                return None; // The row number must fit in a metadata token.
            }
            data = rest;
        }
    }
    if rows[0] != 1 || rows[0x20] > 1 {
        return None;
    }
    if heaps & EXTRA_DATA != 0 {
        data = data.get(4..)?;
    }
    if strings.first() != Some(&0) || blobs.first() != Some(&0) || !guids.len().is_multiple_of(16) {
        return None;
    }
    // GUID indices are one-based ordinals; the other heaps use byte offsets.
    let guid_count = guids.len() / 16;
    let last_indices = [
        strings.len().saturating_sub(1),
        guid_count,
        blobs.len().saturating_sub(1),
    ];
    let mut heap_widths = [2; 3];
    for (i, (last_index, width)) in last_indices.into_iter().zip(&mut heap_widths).enumerate() {
        if heaps & (1 << i) != 0 {
            *width = 4;
        } else if last_index > usize::from(u16::MAX) {
            return None;
        }
    }
    let mut string_indices = BTreeSet::new();
    let mut blob_indices = BTreeSet::new();
    for (table, count) in rows
        .into_iter()
        .enumerate()
        .filter(|(_, count)| *count != 0)
    {
        let columns = columns(table);
        let width = |column: Column| column.width(&rows, heap_widths);
        let row_width: usize = columns.iter().copied().map(width).sum();
        let size = row_width.checked_mul(usize::try_from(count).ok()?)?;
        let (body, rest) = data.split_at_checked(size)?;
        data = rest;

        let mut offset = 0;
        for &column in columns {
            let end = offset + width(column);
            if !matches!(column, Column::Fixed(_)) {
                let mut previous = 1;
                for row in body.chunks_exact(row_width) {
                    let index = match row[offset..end] {
                        [a, b] => u32::from(u16::from_le_bytes([a, b])),
                        [a, b, c, d] => u32::from_le_bytes([a, b, c, d]),
                        _ => unreachable!("indices are two or four bytes"),
                    };
                    match column {
                        Column::Fixed(_) => unreachable!(),
                        Column::Table(target) => {
                            if index == 0 || index > rows[target] {
                                return None;
                            }
                        }
                        Column::List(target, pointer) => {
                            let count = rows[target];
                            // Mono closes the last list at the underlying table's end, even with pointers.
                            if (rows[pointer] != 0 && rows[pointer] != count)
                                || index < previous
                                || index > count + 1
                            {
                                return None;
                            }
                            previous = index;
                        }
                        Column::NullableCoded(..) if index == 0 => (),
                        Column::Coded(bits, targets) | Column::NullableCoded(bits, targets) => {
                            let target = *targets.get((index & ((1 << bits) - 1)) as usize)?;
                            let rid = index >> bits;
                            // ManifestResource cannot use the ExportedType Implementation tag.
                            if rid == 0
                                || rid > *rows.get(target)?
                                || (table == 0x28 && target == 0x27)
                            {
                                return None;
                            }
                        }
                        Column::HeapIndex(heap) => {
                            let index = index as usize;
                            if index > last_indices[heap as usize] {
                                return None;
                            }
                            if index != 0 {
                                match heap {
                                    Heap::Strings => {
                                        string_indices.insert(index);
                                    }
                                    Heap::Blob => {
                                        blob_indices.insert(index);
                                    }
                                    Heap::Guid => (),
                                }
                            }
                        }
                    }
                }
            }
            offset = end;
        }
    }
    validate_strings(strings, string_indices)?;
    validate_blobs(blobs, blob_indices)
}

fn validate_strings(heap: &[u8], indices: BTreeSet<usize>) -> Option<()> {
    // Visit referenced strings in order so shared suffixes need just one UTF-8 check.
    let mut indices = indices.into_iter().peekable();
    while let Some(start) = indices.next() {
        let tail = heap.get(start..)?;
        let len = tail.iter().position(|&byte| byte == 0)?;
        let text = std::str::from_utf8(&tail[..len]).ok()?;
        while let Some(&index) = indices.peek() {
            if index > start + len {
                break;
            }
            if !text.is_char_boundary(index - start) {
                return None;
            }
            indices.next();
        }
    }
    Some(())
}

fn validate_blobs(heap: &[u8], indices: BTreeSet<usize>) -> Option<()> {
    // Walk entry boundaries from the nil blob; a payload byte is not a length prefix.
    let mut start = 1;
    for index in indices {
        while start < index {
            start += blob_size(heap.get(start..)?)?;
        }
        if start != index {
            return None;
        }
        start += blob_size(heap.get(start..)?)?;
    }
    Some(())
}

fn blob_size(blob: &[u8]) -> Option<usize> {
    let (prefix, len, min) = match *blob {
        [a @ 0x00..=0x7f, ..] => (1, usize::from(a), 0),
        [a @ 0x80..=0xbf, b, ..] => (2, usize::from(u16::from_be_bytes([a & 0x3f, b])), 0x80),
        [a @ 0xc0..=0xdf, b, c, d, ..] => {
            (4, u32::from_be_bytes([a & 0x1f, b, c, d]) as usize, 0x4000)
        }
        _ => return None,
    };
    let size = prefix + len;
    (len >= min && size <= blob.len()).then_some(size)
}

// Discriminants follow the HeapSizes flag order.
#[derive(Clone, Copy)]
enum Heap {
    Strings,
    Guid,
    Blob,
}

#[derive(Clone, Copy)]
enum Column {
    Fixed(usize),
    Table(usize),
    List(usize, usize),
    Coded(u32, &'static [usize]),
    NullableCoded(u32, &'static [usize]),
    HeapIndex(Heap),
}

impl Column {
    fn width(self, rows: &[u32; TABLE_COUNT], heaps: [usize; 3]) -> usize {
        let simple = |table: usize| if rows[table] < (1 << 16) { 2 } else { 4 };
        match self {
            Self::Fixed(width) => width,
            Self::Table(table) => simple(table),
            Self::List(table, pointer) => simple(table).max(simple(pointer)),
            Self::Coded(tag_bits, tables) | Self::NullableCoded(tag_bits, tables) => {
                if tables
                    .iter()
                    .filter_map(|&table| rows.get(table))
                    .any(|&count| count >= (1 << (16 - tag_bits)))
                {
                    4
                } else {
                    2
                }
            }
            Self::HeapIndex(heap) => heaps[heap as usize],
        }
    }
}

fn columns(table: usize) -> &'static [Column] {
    use Column::*;
    const STRING: Column = HeapIndex(Heap::Strings);
    const GUID: Column = HeapIndex(Heap::Guid);
    const BLOB: Column = HeapIndex(Heap::Blob);
    const TYPE_TARGETS: &[usize] = &[0x02, 0x01, 0x1b];
    const TYPE_DEF_OR_REF: Column = Coded(2, TYPE_TARGETS);
    const METHOD_DEF_OR_REF: Column = Coded(1, &[0x06, 0x0a]);
    const IMPLEMENTATION_TARGETS: &[usize] = &[0x26, 0x23, 0x27];
    match table {
        0x00 => &[Fixed(2), STRING, GUID, GUID, GUID], // Module
        0x01 => &[NullableCoded(2, &[0x00, 0x1a, 0x23, 0x01]), STRING, STRING], // TypeRef
        0x02 => &[
            Fixed(4),
            STRING,
            STRING,
            NullableCoded(2, TYPE_TARGETS),
            List(0x04, 0x03),
            List(0x06, 0x05),
        ], // TypeDef
        0x03 => &[Table(0x04)],                        // FieldPtr
        0x04 => &[Fixed(2), STRING, BLOB],             // Field
        0x05 => &[Table(0x06)],                        // MethodPtr
        0x06 => &[Fixed(8), STRING, BLOB, List(0x08, 0x07)], // MethodDef
        0x07 => &[Table(0x08)],                        // ParamPtr
        0x08 => &[Fixed(4), STRING],                   // Param
        0x09 => &[Table(0x02), TYPE_DEF_OR_REF],       // InterfaceImpl
        0x0a => &[Coded(3, &[0x02, 0x01, 0x1a, 0x06, 0x1b]), STRING, BLOB], // MemberRef
        0x0b => &[Fixed(2), Coded(2, &[0x04, 0x08, 0x17]), BLOB], // Constant
        0x0c => &[
            // CustomAttribute: HasCustomAttribute, CustomAttributeType, Value.
            Coded(
                5,
                &[
                    0x06, 0x04, 0x01, 0x02, 0x08, 0x09, 0x0a, 0x00, 0x0e, 0x17, 0x14, 0x11, 0x1a,
                    0x1b, 0x20, 0x23, 0x26, 0x27, 0x28, 0x2a, 0x2c, 0x2b,
                ],
            ),
            Coded(3, &[UNUSED_TAG, UNUSED_TAG, 0x06, 0x0a]),
            BLOB,
        ],
        0x0d => &[Coded(1, &[0x04, 0x08]), BLOB], // FieldMarshal
        0x0e => &[Fixed(2), Coded(2, &[0x02, 0x06, 0x20]), BLOB], // DeclSecurity
        0x0f => &[Fixed(6), Table(0x02)],         // ClassLayout
        0x10 => &[Fixed(4), Table(0x04)],         // FieldLayout
        0x11 => &[BLOB],                          // StandAloneSig
        0x12 => &[Table(0x02), List(0x14, 0x13)], // EventMap
        0x13 => &[Table(0x14)],                   // EventPtr
        0x14 => &[Fixed(2), STRING, TYPE_DEF_OR_REF], // Event
        0x15 => &[Table(0x02), List(0x17, 0x16)], // PropertyMap
        0x16 => &[Table(0x17)],                   // PropertyPtr
        0x17 => &[Fixed(2), STRING, BLOB],        // Property
        0x18 => &[Fixed(2), Table(0x06), Coded(1, &[0x14, 0x17])], // MethodSemantics
        0x19 => &[Table(0x02), METHOD_DEF_OR_REF, METHOD_DEF_OR_REF], // MethodImpl
        0x1a => &[STRING],                        // ModuleRef
        0x1b => &[BLOB],                          // TypeSpec
        0x1c => &[Fixed(2), Coded(1, &[0x04, 0x06]), STRING, Table(0x1a)], // ImplMap
        0x1d => &[Fixed(4), Table(0x04)],         // FieldRVA
        0x1e => &[Fixed(8)],                      // ENCLog
        0x1f => &[Fixed(4)],                      // ENCMap
        0x20 => &[Fixed(16), BLOB, STRING, STRING], // Assembly
        0x21 => &[Fixed(4)],                      // AssemblyProcessor
        0x22 => &[Fixed(12)],                     // AssemblyOS
        0x23 => &[Fixed(12), BLOB, STRING, STRING, BLOB], // AssemblyRef
        0x24 => &[Fixed(4), Table(0x23)],         // AssemblyRefProcessor
        0x25 => &[Fixed(12), Table(0x23)],        // AssemblyRefOS
        0x26 => &[Fixed(4), STRING, BLOB],        // File
        0x27 => &[Fixed(8), STRING, STRING, Coded(2, IMPLEMENTATION_TARGETS)], // ExportedType
        0x28 => &[Fixed(8), STRING, NullableCoded(2, IMPLEMENTATION_TARGETS)], // ManifestResource
        0x29 => &[Table(0x02), Table(0x02)],      // NestedClass
        0x2a => &[Fixed(4), Coded(1, &[0x02, 0x06]), STRING], // GenericParam
        0x2b => &[METHOD_DEF_OR_REF, BLOB],       // MethodSpec
        0x2c => &[Table(0x2a), TYPE_DEF_OR_REF],  // GenericParamConstraint
        _ => unreachable!("only type-system tables have row counts"),
    }
}
