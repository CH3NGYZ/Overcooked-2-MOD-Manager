use super::*;

const METADATA_START: usize = 0x248;
const TABLES_OFFSET: usize = 0x58;
const STRINGS_OFFSET: usize = 0xd0;
const BLOB_OFFSET: usize = 0xe0;
const GUID_HEADER: usize = 72;
const STRINGS: &[u8] = b"\0Ab\0<Module>\0";
const BLOBS: &[u8] = &[0, 2, 0x06, 0x08]; // Field signature: FIELD I4.
const GUIDS: &[u8] = &[1; 16];

fn managed_pe(table_name: &[u8; 2], tables: &[u8]) -> Vec<u8> {
    fn put32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    let mut bytes = vec![0_u8; 0x400];
    bytes[..2].copy_from_slice(b"MZ");
    put32(&mut bytes, 0x3c, 0x40);
    bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
    bytes[0x46] = 1; // Section count.
    bytes[0x54] = 224; // PE32 optional header size.
    bytes[0x57] = 0x20; // DLL flag.
    let optional = &mut bytes[0x58..0x138];
    optional[..2].copy_from_slice(&0x10b_u16.to_le_bytes());
    put32(optional, 56, 0x3000); // SizeOfImage.
    put32(optional, 60, 0x200); // SizeOfHeaders.
    put32(optional, 92, 16); // NumberOfRvaAndSizes.
    put32(optional, 208, 0x2000); // CLI header RVA.
    put32(optional, 212, 72);
    let section = &mut bytes[0x138..0x160];
    put32(section, 12, 0x2000);
    put32(section, 16, 0x200);
    put32(section, 20, 0x200);
    let cli = &mut bytes[0x200..0x248];
    put32(cli, 0, 72);
    put32(cli, 8, 0x2048); // Metadata RVA.
    put32(cli, 12, 0x100);
    let metadata = &mut bytes[METADATA_START..METADATA_START + 0x100];
    metadata[..4].copy_from_slice(b"BSJB");
    put32(metadata, 12, 4);
    metadata[16..20].copy_from_slice(b"v4\0\0");
    metadata[22] = 4;
    for (header, offset, name, stream) in [
        (24, TABLES_OFFSET, table_name.as_slice(), tables),
        (36, STRINGS_OFFSET, b"#Strings", STRINGS),
        (56, BLOB_OFFSET, b"#Blob", BLOBS),
        (GUID_HEADER, 0xe8, b"#GUID", GUIDS),
    ] {
        put32(metadata, header, offset.try_into().unwrap());
        put32(metadata, header + 4, stream.len().try_into().unwrap());
        metadata[header + 8..header + 8 + name.len()].copy_from_slice(name);
        metadata[offset..offset + stream.len()].copy_from_slice(stream);
    }
    bytes
}

fn table_stream(heaps: u8, rows: &[(u8, u32)], body_len: usize) -> Vec<u8> {
    let mut stream = vec![0; 24];
    stream[4..8].copy_from_slice(&[2, 0, heaps, 1]);
    let valid = rows
        .iter()
        .fold(0_u64, |mask, (table, _)| mask | (1 << table));
    stream[8..16].copy_from_slice(&valid.to_le_bytes());
    for (_, rows) in rows {
        stream.extend(rows.to_le_bytes());
    }
    stream.resize(stream.len() + body_len, 0);
    stream
}

fn write_index(tables: &mut [u8], offset: usize, width: usize, index: u32) {
    tables[offset..offset + width].copy_from_slice(&index.to_le_bytes()[..width]);
}

#[test]
fn rejects_truncated_or_invalid_clr_table_streams() {
    // The Module and TypeDef table rows occupy 10 and 14 bytes, respectively.
    let mut tables = table_stream(0, &[(0, 1), (2, 1)], 24);
    tables[52..56].copy_from_slice(&[1, 0, 1, 0]); // Empty Field and Method lists.
    for name in [b"#~", b"#-"] {
        assert!(has_complete_pe_dll(&managed_pe(name, &tables)));
        assert!(!has_complete_pe_dll(&managed_pe(
            name,
            &tables[..tables.len() - 1]
        )));
        assert!(!has_complete_pe_dll(&managed_pe(name, &tables[..31])));
        assert!(!has_complete_pe_dll(&managed_pe(
            name,
            &table_stream(0, &[(0, 1), (2, u32::MAX)], 24),
        )));
        assert!(!has_complete_pe_dll(&managed_pe(
            name,
            &table_stream(0, &[(0, 1), (63, 1)], 24),
        )));
        assert!(!has_complete_pe_dll(&managed_pe(
            name,
            &table_stream(0, &[], 0)
        )));
    }
}

#[test]
fn clr_table_widths_follow_heap_and_row_counts() {
    let mut wide_heaps = table_stream(0b111, &[(0, 1), (2, 1), (4, 1)], 18 + 18 + 10);
    wide_heaps[68..72].copy_from_slice(&[1, 0, 1, 0]);
    assert!(has_complete_pe_dll(&managed_pe(b"#~", &wide_heaps)));
    assert!(!has_complete_pe_dll(&managed_pe(
        b"#~",
        &wide_heaps[..wide_heaps.len() - 1],
    )));

    // ResolutionScope and TypeDefOrRef both widen at 2^14 TypeRefs (two tag bits).
    for (refs, type_ref_width, type_def_width) in [(16_383, 6, 14), (16_384, 8, 16)] {
        let mut stream = table_stream(
            0,
            &[(0, 1), (1, refs), (2, 1)],
            10 + type_ref_width * refs as usize + type_def_width,
        );
        let lists = stream.len() - 4;
        let width = type_def_width - 12;
        let extends = lists - width;
        stream[lists..].copy_from_slice(&[1, 0, 1, 0]);
        write_index(&mut stream, extends, width, (refs << 2) | 1);
        let heaps = [STRINGS, GUIDS, BLOBS];
        assert!(clr_tables::validate(&stream, true, heaps).is_some());
        assert!(clr_tables::validate(&stream[..stream.len() - 1], true, heaps).is_none());
        if width == 4 {
            write_index(&mut stream, extends, width, ((refs + 1) << 2) | 1);
            assert!(clr_tables::validate(&stream, true, heaps).is_none());
        }
    }
    // The TypeDef field list and FieldLayout field reference both widen at 2^16 Fields.
    for (fields, index_width) in [(65_535, 2), (65_536, 4)] {
        let mut stream = table_stream(
            0,
            &[(0, 1), (2, 1), (4, fields), (0x10, 1)],
            10 + 12 + index_width + 6 * fields as usize + 4 + index_width,
        );
        let field_list = 40 + 10 + 10;
        let field_ref = stream.len() - index_width;
        write_index(&mut stream, field_list, index_width, fields);
        write_index(&mut stream, field_list + index_width, 2, 1);
        write_index(&mut stream, field_ref, index_width, fields);
        let heaps = [STRINGS, GUIDS, BLOBS];
        assert!(clr_tables::validate(&stream, true, heaps).is_some());
        assert!(clr_tables::validate(&stream[..stream.len() - 1], true, heaps).is_none());
        if index_width == 4 {
            write_index(&mut stream, field_ref, index_width, fields + 1);
            assert!(clr_tables::validate(&stream, true, heaps).is_none());
        }
    }
}

#[test]
fn clr_heap_references_must_be_backed_at_both_index_widths() {
    for (heaps, width) in [(0, 2), (0b111, 4)] {
        let module = 36; // Stream header plus three row counts.
        let type_def = module + 2 + 4 * width;
        let field = type_def + 10 + 2 * width;
        let end = field + 2 + 2 * width;
        let mut tables = table_stream(heaps, &[(0, 1), (2, 1), (4, 1)], end - module + 2);
        write_index(&mut tables, module + 2, width, 1); // Module name.
        write_index(&mut tables, module + 2 + width, width, 1); // First GUID, not byte offset 1.
        write_index(&mut tables, type_def + 4, width, 4); // <Module> type name.
        tables[field - 4..field].copy_from_slice(&[1, 0, 1, 0]); // Field and empty Method lists.
        tables[field..field + 2].copy_from_slice(&0x0016_u16.to_le_bytes()); // public static
        write_index(&mut tables, field + 2, width, 2); // Name "b" reuses the suffix of "Ab".
        write_index(&mut tables, field + 2 + width, width, 1); // Blob ends at the heap boundary.
        assert!(has_complete_pe_dll(&managed_pe(b"#~", &tables)));

        for (heap, offset, past_end) in [
            ("#Strings", type_def + 4, STRINGS.len() as u32),
            ("#GUID", module + 2 + width, 2),
            ("#Blob", field + 2 + width, BLOBS.len() as u32),
        ] {
            let mut invalid = tables.clone();
            // A narrow read of this wide value would falsely accept index 1.
            write_index(
                &mut invalid,
                offset,
                width,
                if width == 2 { past_end } else { 0x1_0001 },
            );
            let dll = managed_pe(b"#~", &invalid);
            assert!(has_pe_dll_header(&mut io::Cursor::new(&dll)).unwrap());
            assert!(!has_complete_pe_dll(&dll), "{heap}, {width}-byte index");
        }

        for (offset, byte, reason) in [
            (
                STRINGS_OFFSET + STRINGS.len() - 1,
                b'x',
                "unterminated #Strings entry",
            ),
            (BLOB_OFFSET + 1, 3, "#Blob payload extends beyond the heap"),
            (GUID_HEADER + 4, 15, "#GUID slot is not fully backed"),
        ] {
            let mut dll = managed_pe(b"#~", &tables);
            dll[METADATA_START + offset] = byte;
            assert!(!has_complete_pe_dll(&dll), "{reason}");
        }
    }
}

#[test]
fn clr_strings_accept_utf8_suffixes_but_not_invalid_or_unterminated_references() {
    let mut stream = table_stream(0, &[(0, 1), (0x1a, 1)], 10 + 2);
    stream[34] = 1; // The Module name is "AbéZ".
    let name = stream.len() - 2;
    let strings = b"\0Ab\xc3\xa9Z\0\xffx\0tail";
    for (index, valid) in [
        (0, true),
        (3, true),   // "éZ" shares the suffix of the Module name.
        (5, true),   // "Z" starts after the multibyte character.
        (4, false),  // UTF-8 continuation byte, not a character boundary.
        (7, false),  // Invalid UTF-8 even though another NUL follows.
        (8, true),   // Unreferenced bytes before the valid string are irrelevant.
        (10, false), // No NUL before the end of the heap.
    ] {
        stream[name] = index;
        assert_eq!(
            clr_tables::validate(&stream, true, [strings, GUIDS, BLOBS]).is_some(),
            valid,
            "string offset {index}"
        );
    }
}

#[test]
fn clr_heap_nil_entries_and_guid_slots_are_well_formed() {
    let mut stream = table_stream(0, &[(0, 1)], 10);
    assert!(clr_tables::validate(&stream, true, [b"\0", &[], &[0]]).is_some());
    assert!(clr_tables::validate(&stream, true, [b"x\0", &[], &[0]]).is_none());
    assert!(clr_tables::validate(&stream, true, [b"\0", &[], &[1, 0]]).is_none());
    for (index, len, valid) in [
        (0, 17, false), // A partial slot is invalid even when not referenced.
        (1, 17, false), // A backed first slot does not excuse a partial second slot.
        (1, 0, false),
        (1, 16, true),
        (2, 32, true),
        (3, 32, false),
    ] {
        stream[32] = index;
        assert_eq!(
            clr_tables::validate(&stream, true, [STRINGS, &[1; 32][..len], BLOBS]).is_some(),
            valid,
            "GUID {index} in {len} bytes"
        );
    }
}

#[test]
fn clr_blob_references_point_to_entry_starts_with_valid_lengths() {
    let mut stream = table_stream(0, &[(0, 1), (0x11, 1)], 10 + 2);
    let sig = stream.len() - 2;
    let blob = &[0, 2, 1, 0, 1, 0, 0xff]; // Entries start at 0, 1, and 4; tail is unreferenced.
    for (index, valid) in [
        (0, true),
        (1, true),
        (2, false),
        (3, false),
        (4, true),
        (5, false),
        (6, false),
    ] {
        stream[sig] = index;
        assert_eq!(
            clr_tables::validate(&stream, true, [STRINGS, GUIDS, blob]).is_some(),
            valid,
            "blob offset {index}"
        );
    }
    stream[sig] = 1;
    for invalid in [
        &[0, 0xe0, 0, 0, 0][..], // Reserved prefix.
        &[0, 0x80, 1, 0],        // Overlong encoding of length 1.
        &[0, 0xc0, 0, 0, 1, 0],  // Overlong encoding of length 1.
    ] {
        assert!(clr_tables::validate(&stream, true, [STRINGS, GUIDS, invalid]).is_none());
    }
}

#[test]
fn clr_blob_prefix_and_payload_must_fit_in_the_heap() {
    let mut stream = table_stream(0, &[(0, 1), (0x11, 1)], 10 + 2);
    let sig = stream.len() - 2;
    stream[sig] = 1; // StandAloneSig points just after the nil blob.
    for (prefix, len) in [
        (&[0x80, 0x80][..], 128),
        (&[0xc0, 0x00, 0x40, 0x00], 16_384),
    ] {
        let mut blob = vec![0];
        blob.extend_from_slice(prefix);
        assert!(
            clr_tables::validate(&stream, true, [STRINGS, GUIDS, &blob[..prefix.len()]]).is_none()
        );
        blob.resize(blob.len() + len, 0);
        assert!(clr_tables::validate(&stream, true, [STRINGS, GUIDS, &blob]).is_some());
        assert!(
            clr_tables::validate(&stream, true, [STRINGS, GUIDS, &blob[..blob.len() - 1]])
                .is_none()
        );
    }
}

#[test]
fn clr_table_references_distinguish_null_from_out_of_range_rows() {
    let rows = [
        (0, 1),
        (1, 1),
        (2, 1),
        (9, 1),
        (0x26, 1),
        (0x27, 1),
        (0x28, 1),
    ];
    let mut stream = table_stream(0, &rows, 10 + 6 + 14 + 4 + 8 + 14 + 12);
    let scope = 24 + 4 * rows.len() + 10;
    let extends = scope + 6 + 8;
    let class = extends + 6;
    let exported = class + 4 + 8 + 12;
    let resource = exported + 12;
    stream[extends + 2..class].copy_from_slice(&[1, 0, 1, 0]);
    stream[class] = 1; // TypeDef RID 1 (simple index).
    stream[class + 2] = 5; // TypeRef RID 1, tag 1.
    stream[exported] = 4; // File RID 1, tag 0.
    let heaps = [STRINGS, GUIDS, BLOBS];
    // ResolutionScope, Extends and embedded ManifestResource.Implementation may be nil.
    assert!(clr_tables::validate(&stream, true, heaps).is_some());
    for (offset, value) in [
        (scope, 1),     // A tag with RID 0 isn't the nil encoding.
        (scope, 8),     // Module RID 2.
        (extends, 6),   // TypeSpec RID 1, but no TypeSpec table.
        (class, 0),     // Required simple reference.
        (class, 2),     // TypeDef RID 2 is not a list sentinel here.
        (class + 2, 0), // Required coded reference.
        (class + 2, 7), // Unused TypeDefOrRef tag 3.
        (class + 2, 9), // TypeRef RID 2.
        (exported, 0),  // Unlike ManifestResource, ExportedType requires Implementation.
        (resource, 6),  // ExportedType isn't a valid ManifestResource target.
    ] {
        let mut invalid = stream.clone();
        invalid[offset] = value;
        assert!(
            clr_tables::validate(&invalid, true, heaps).is_none(),
            "index {value} at {offset}"
        );
    }
}

#[test]
fn clr_custom_attribute_type_uses_sparse_tags() {
    let mut stream = table_stream(0, &[(0, 1), (6, 1), (0x0a, 1), (0x0c, 1)], 10 + 14 + 6 + 6);
    let attr = stream.len() - 6;
    stream[attr - 8] = 1; // Empty MethodDef.ParamList.
    stream[attr - 6] = 11; // MemberRef parent: MethodDef RID 1, tag 3.
    stream[attr] = 39; // CustomAttribute parent: Module RID 1, tag 7.
    for (ctor, valid) in [
        (0, false),
        (2, false),
        (8, false),
        (9, false),
        (10, true),
        (11, true),
        (12, false),
        (18, false),
    ] {
        stream[attr + 2] = ctor;
        assert_eq!(
            clr_tables::validate(&stream, true, [STRINGS, GUIDS, BLOBS]).is_some(),
            valid,
            "constructor index {ctor}"
        );
    }
}

#[test]
fn clr_lists_allow_equal_starts_and_end_sentinels_but_not_zero_or_decreases() {
    let rows = [
        (0, 1),
        (2, 2),
        (4, 1),
        (6, 2),
        (8, 1),
        (0x12, 2),
        (0x14, 1),
        (0x15, 2),
        (0x17, 1),
    ];
    let mut stream = table_stream(0, &rows, 10 + 28 + 6 + 28 + 6 + 8 + 6 + 8 + 6);
    let type_def = 24 + 4 * rows.len() + 10;
    let method = type_def + 28 + 6;
    let event_map = method + 28 + 6;
    let prop_map = event_map + 8 + 6;
    stream[event_map] = 1;
    stream[event_map + 4] = 2;
    stream[event_map + 8 + 4] = 4; // EventType: TypeDef RID 1, tag 0.
    stream[prop_map] = 1;
    stream[prop_map + 4] = 2;
    let lists = [
        (type_def + 10, 14, 2), // FieldList
        (type_def + 12, 14, 3), // MethodList
        (method + 12, 14, 2),   // ParamList
        (event_map + 2, 4, 2),  // EventList
        (prop_map + 2, 4, 2),   // PropertyList
    ];
    for (first, stride, sentinel) in lists {
        stream[first] = 1;
        stream[first + stride] = sentinel;
    }
    let heaps = [STRINGS, GUIDS, BLOBS];
    assert!(clr_tables::validate(&stream, true, heaps).is_some());
    for (first, stride, sentinel) in lists {
        for (a, b, valid) in [
            (1, 1, true),
            (0, sentinel, false),
            (sentinel, 1, false),
            (1, sentinel + 1, false),
        ] {
            let mut changed = stream.clone();
            changed[first] = a;
            changed[first + stride] = b;
            assert_eq!(
                clr_tables::validate(&changed, true, heaps).is_some(),
                valid,
                "list at {first}: [{a}, {b}]"
            );
        }
    }
}

#[test]
fn accepts_unoptimized_pointer_tables_but_not_in_optimized_streams() {
    let mut stream = table_stream(0, &[(0, 1), (2, 2), (3, 2), (4, 2)], 10 + 28 + 4 + 12);
    let list = 40 + 10 + 10;
    let pointers = list + 18;
    stream[list..list + 4].copy_from_slice(&[1, 0, 1, 0]);
    stream[list + 14..pointers].copy_from_slice(&[2, 0, 1, 0]);
    stream[pointers..pointers + 4].copy_from_slice(&[2, 0, 1, 0]); // FieldPtr reorders Field.
    assert!(has_complete_pe_dll(&managed_pe(b"#-", &stream)));
    assert!(!has_complete_pe_dll(&managed_pe(b"#~", &stream)));
    assert!(!has_complete_pe_dll(&managed_pe(
        b"#-",
        &stream[..stream.len() - 1]
    )));

    let heaps = [STRINGS, GUIDS, BLOBS];
    for bad in [0, 3] {
        stream[pointers] = bad;
        assert!(clr_tables::validate(&stream, false, heaps).is_none());
    }
    // An empty pointer table falls back to the underlying Field table.
    stream[32..36].copy_from_slice(&0_u32.to_le_bytes());
    stream.drain(pointers..pointers + 4);
    stream[list + 14] = 3;
    assert!(clr_tables::validate(&stream, false, heaps).is_some());
    // A pointer table cannot shorten the implicit end of the last Mono list.
    stream[32..36].copy_from_slice(&1_u32.to_le_bytes());
    stream.splice(pointers..pointers, [1, 0]);
    stream[list + 14] = 1; // Both explicit starts fit; the implicit end does not.
    assert!(clr_tables::validate(&stream, false, heaps).is_none());
}

#[test]
fn rejects_tables_overlapping_metadata_stream_headers_or_heaps() {
    let mut stream = table_stream(0, &[(0, 1), (2, 1)], 24);
    stream[52..56].copy_from_slice(&[1, 0, 1, 0]);
    let mut dll = managed_pe(b"#~", &stream);
    assert!(has_complete_pe_dll(&dll));
    dll[METADATA_START + 36..METADATA_START + 40]
        .copy_from_slice(&(TABLES_OFFSET as u32).to_le_bytes());
    assert!(!has_complete_pe_dll(&dll));

    let mut dll = managed_pe(b"#~", &stream);
    let start = METADATA_START + TABLES_OFFSET;
    dll.copy_within(start..start + stream.len(), start - 2);
    dll[METADATA_START + 24..METADATA_START + 28]
        .copy_from_slice(&((TABLES_OFFSET - 2) as u32).to_le_bytes());
    assert!(!has_complete_pe_dll(&dll));
}

#[test]
#[ignore = "requires the independently verified OC2_KITCHENSTYLE_FIXTURES ZIPs"]
fn accepts_clr_tables_in_existing_kitchenstyle_releases() {
    let dir = std::path::PathBuf::from(std::env::var_os("OC2_KITCHENSTYLE_FIXTURES").unwrap());
    for version in ["2.9.6", "2.9.8"] {
        let file =
            std::fs::File::open(dir.join(format!("OC2kitchenstyle-v{version}.zip"))).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        for path in [
            "BepInEx/patchers/OC2KitchenStyle.PackFilter.dll",
            "BepInEx/plugins/OC2KitchenStyle/OC2KitchenStyle.dll",
        ] {
            let mut bytes = Vec::new();
            archive
                .by_name(path)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            assert!(has_complete_pe_dll(&bytes), "v{version}: {path}");
        }
    }
}

#[test]
fn reads_fixed_pe_file_version_without_windows_apis() {
    let mut bytes = vec![0_u8; 80];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&64_u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes.extend([0xbd, 0x04, 0xef, 0xfe, 0x00, 0x00, 0x01, 0x00]);
    bytes.extend(((5_u32 << 16) | 4).to_le_bytes());
    bytes.extend(((23_u32 << 16) | 5).to_le_bytes());
    assert_eq!(portable_pe_version(&bytes).as_deref(), Some("5.4.23.5"));
    assert!(portable_pe_version(&bytes[..88]).is_none());
    bytes[64] = 0;
    assert!(portable_pe_version(&bytes).is_none());
    assert!(portable_pe_version(b"ELF fixture").is_none());
}
