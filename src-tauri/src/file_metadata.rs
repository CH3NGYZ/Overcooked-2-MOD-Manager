#[cfg(not(windows))]
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) fn has_pe_dll_header(input: &mut (impl Read + Seek)) -> io::Result<bool> {
    let mut dos = [0u8; 64];
    input.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    if &dos[..2] != b"MZ" || offset < 64 {
        return Ok(false);
    }
    input.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0u8; 24];
    input.read_exact(&mut pe)?;
    Ok(&pe[..4] == b"PE\0\0" && u16::from_le_bytes([pe[22], pe[23]]) & 0x2000 != 0)
}

/// Require file-backed PE sections and, for managed DLLs, backed CLR table rows
/// and their string/blob/GUID references before treating a missing plugin
/// identity as a dependency rather than damage.
pub(crate) fn has_complete_pe_dll(bytes: &[u8]) -> bool {
    complete_pe_dll(bytes).is_some()
}

fn complete_pe_dll(bytes: &[u8]) -> Option<()> {
    fn word(bytes: &[u8], offset: usize) -> Option<usize> {
        Some(
            u16::from_le_bytes(bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?)
                as usize,
        )
    }
    fn dword(bytes: &[u8], offset: usize) -> Option<usize> {
        Some(
            u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?)
                as usize,
        )
    }
    if !has_pe_dll_header(&mut io::Cursor::new(bytes)).ok()? {
        return None;
    }
    let pe = dword(bytes, 60)?;
    let coff = bytes.get(pe.checked_add(4)?..pe.checked_add(24)?)?;
    let count = word(coff, 2)?;
    let optional_start = pe.checked_add(24)?;
    let sections_start = optional_start.checked_add(word(coff, 16)?)?;
    let optional = bytes.get(optional_start..sections_start)?;
    let directories = match word(optional, 0)? {
        0x10b => 96,
        0x20b => 112,
        _ => return None,
    };
    let directory_count = dword(optional, directories - 4)?;
    optional.get(directories..directories.checked_add(directory_count.checked_mul(8)?)?)?;
    let sections_end = sections_start.checked_add(count.checked_mul(40)?)?;
    let sections = bytes.get(sections_start..sections_end)?;
    let headers = dword(optional, 60)?;
    if count == 0 || headers < sections_end || headers > bytes.len() {
        return None;
    }
    let image_size = dword(optional, 56)?;
    let mut ranges = Vec::new();
    for section in sections.chunks_exact(40) {
        let virtual_address = dword(section, 12)?;
        let raw_size = dword(section, 16)?;
        let raw_start = dword(section, 20)?;
        let virtual_size = dword(section, 8)?.max(raw_size);
        if virtual_address.checked_add(virtual_size)? > image_size {
            return None;
        }
        if raw_size == 0 {
            continue;
        }
        if raw_start < headers || raw_start.checked_add(raw_size)? > bytes.len() {
            return None;
        }
        ranges.push((virtual_address, raw_start, raw_size));
    }
    if ranges.is_empty() {
        return None;
    }
    let mapped = |address: usize, size: usize| {
        ranges.iter().find_map(|&(rva, start, len)| {
            let offset = address.checked_sub(rva)?;
            if offset.checked_add(size)? > len {
                return None;
            }
            let from = start.checked_add(offset)?;
            bytes.get(from..from.checked_add(size)?)
        })
    };
    if directory_count > 14 {
        let address = dword(optional, directories + 14 * 8)?;
        let size = dword(optional, directories + 14 * 8 + 4)?;
        if address != 0 || size != 0 {
            let clr = mapped(address, size)?;
            if address == 0 || size < 72 || !(72..=size).contains(&dword(clr, 0)?) {
                return None;
            }
            let metadata = mapped(dword(clr, 8)?, dword(clr, 12)?)?;
            if metadata.get(..4)? != b"BSJB" {
                return None;
            }
            let version_end = 16_usize.checked_add(dword(metadata, 12)?)?;
            let flags = version_end.checked_add(3)? & !3;
            let stream_count = word(metadata, flags.checked_add(2)?)?;
            let mut cursor = flags.checked_add(4)?;
            let mut tables = None;
            let mut strings = None;
            let mut guids = None;
            let mut blobs = None;
            let mut stream_ranges = Vec::new();
            for _ in 0..stream_count {
                let offset = dword(metadata, cursor)?;
                let len = dword(metadata, cursor.checked_add(4)?)?;
                let name_start = cursor.checked_add(8)?;
                let name_len = metadata
                    .get(name_start..)?
                    .iter()
                    .take(32)
                    .position(|&b| b == 0)?;
                let name = metadata.get(name_start..name_start.checked_add(name_len)?)?;
                let end = offset.checked_add(len)?;
                let stream = metadata.get(offset..end)?;
                if len != 0 {
                    stream_ranges.push((offset, end));
                }
                match name {
                    b"#~" | b"#-" if tables.is_none() => tables = Some((stream, name == b"#~")),
                    b"#Strings" if strings.is_none() && len != 0 => strings = Some(stream),
                    b"#GUID" if guids.is_none() => guids = Some(stream),
                    b"#Blob" if blobs.is_none() && len != 0 => blobs = Some(stream),
                    b"#~" | b"#-" | b"#Strings" | b"#GUID" | b"#Blob" | b"#JTD" | b"#Schema" => {
                        return None;
                    }
                    _ => (),
                }
                cursor = name_start.checked_add(name_len)?.checked_add(4)? & !3;
                if cursor > metadata.len() {
                    return None;
                }
            }
            // A stream cannot borrow bytes from the root header or another stream.
            stream_ranges.sort_unstable();
            for (start, end) in stream_ranges {
                if start < cursor {
                    return None;
                }
                cursor = end;
            }
            let (tables, compressed) = tables?;
            clr_tables::validate(
                tables,
                compressed,
                [strings?, guids.unwrap_or_default(), blobs?],
            )?;
        }
    }
    Some(())
}

mod clr_tables;
mod stamp;
pub(crate) use stamp::{FileIdentity, NativeStamp, Stamp};
#[cfg(windows)]
mod volume;
#[cfg(windows)]
pub(crate) use volume::{WriteVolumeError, write_transaction_volume, write_volume};

/// BepInEx and MOD assemblies remain PE files even for native Unix games.
pub fn read_file_version(path: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::null_mut;
        use winapi::shared::minwindef::{DWORD, LPVOID, UINT};
        use winapi::um::winver::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut handle = 0_u32;
        let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
        if size == 0 {
            return None;
        }
        let mut buffer = vec![0_u8; size as usize];
        let loaded = unsafe {
            GetFileVersionInfoW(wide.as_ptr(), handle, size, buffer.as_mut_ptr() as *mut _)
        };
        if loaded == 0 {
            return None;
        }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct FixedFileInfo {
            signature: DWORD,
            _struct_version: DWORD,
            file_version_ms: DWORD,
            file_version_ls: DWORD,
            _product_version_ms: DWORD,
            _product_version_ls: DWORD,
            _file_flags_mask: DWORD,
            _file_flags: DWORD,
            _file_os: DWORD,
            _file_type: DWORD,
            _file_subtype: DWORD,
            _file_date_ms: DWORD,
            _file_date_ls: DWORD,
        }
        let query = [b'\\' as u16, 0];
        let mut value: LPVOID = null_mut();
        let mut value_len: UINT = 0;
        let queried = unsafe {
            VerQueryValueW(
                buffer.as_ptr() as *const _,
                query.as_ptr(),
                &mut value,
                &mut value_len,
            )
        };
        if queried == 0
            || value.is_null()
            || value_len < std::mem::size_of::<FixedFileInfo>() as u32
        {
            return None;
        }
        let info = unsafe { std::ptr::read_unaligned(value as *const FixedFileInfo) };
        if info.signature != 0xFEEF04BD {
            return None;
        }
        Some(format!(
            "{}.{}.{}.{}",
            info.file_version_ms >> 16,
            info.file_version_ms & 0xFFFF,
            info.file_version_ls >> 16,
            info.file_version_ls & 0xFFFF
        ))
    }
    #[cfg(not(windows))]
    {
        if fs::metadata(path).ok()?.len() > 64 * 1024 * 1024 {
            return None;
        }
        portable_pe_version(&fs::read(path).ok()?)
    }
}

#[cfg(any(not(windows), test))]
fn portable_pe_version(bytes: &[u8]) -> Option<String> {
    if bytes.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32::from_le_bytes(bytes.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let offset = bytes
        .windows(8)
        .position(|window| window == [0xbd, 0x04, 0xef, 0xfe, 0x00, 0x00, 0x01, 0x00])?;
    let version = bytes.get(offset + 8..offset + 16)?;
    let ms = u32::from_le_bytes(version[..4].try_into().ok()?);
    let ls = u32::from_le_bytes(version[4..].try_into().ok()?);
    (ms != 0 || ls != 0)
        .then(|| format!("{}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff))
}

#[derive(Debug, Clone, Default)]
pub struct FileMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub product_name: Option<String>,
    pub company: Option<String>,
    pub copyright: Option<String>,
    pub original_filename: Option<String>,
}

/// Reads display metadata from file version resources.
/// On Windows: Reads PE version resource metadata.
/// On macOS: Returns empty metadata.
pub fn read_file_metadata(path: &Path) -> FileMetadata {
    #[cfg(windows)]
    {
        FileMetadata {
            title: read_version_string(path, "FileDescription"),
            description: read_version_string(path, "Comments"),
            product_name: read_version_string(path, "ProductName"),
            company: read_version_string(path, "CompanyName"),
            copyright: read_version_string(path, "LegalCopyright"),
            original_filename: read_version_string(path, "OriginalFilename"),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        log::trace!("文件元数据读取：非 Windows 平台返回空元数据");
        FileMetadata::default()
    }
}

#[cfg(windows)]
pub(crate) fn read_version_string(path: &Path, key: &str) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use winapi::shared::minwindef::{LPVOID, UINT};
    use winapi::um::winver::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut handle = 0_u32;
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0_u8; size as usize];
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), handle, size, buffer.as_mut_ptr() as *mut _) }
        == 0
    {
        return None;
    }
    for language in [
        "040904b0", "080404b0", "040904e4", "080904b0", "000004b0", "000004e4",
    ] {
        let query = format!(r"\StringFileInfo\{language}\{key}");
        let query_w: Vec<u16> = query.encode_utf16().chain(std::iter::once(0)).collect();
        let mut value: LPVOID = null_mut();
        let mut value_len: UINT = 0;
        let queried = unsafe {
            VerQueryValueW(
                buffer.as_ptr() as *const _,
                query_w.as_ptr(),
                &mut value,
                &mut value_len,
            )
        };
        if queried != 0 && !value.is_null() && value_len > 1 {
            let slice =
                unsafe { std::slice::from_raw_parts(value as *const u16, value_len as usize) };
            let end = slice
                .iter()
                .position(|item| *item == 0)
                .unwrap_or(slice.len());
            let value = String::from_utf16_lossy(&slice[..end]).trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
