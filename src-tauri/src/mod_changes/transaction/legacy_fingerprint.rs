//! Read compatibility for directory hashes already persisted before content-only hashing.
use super::{paths, types::Fingerprint};
use serde::Serialize;
use std::{fs, path::Path};

#[derive(Serialize)]
struct LegacyPermissions {
    readonly: bool,
    #[cfg(unix)]
    mode: u32,
    #[cfg(windows)]
    security_descriptor: Vec<u8>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum LegacyChild {
    File {
        size: u64,
        sha256: String,
        permissions: LegacyPermissions,
    },
    Directory {
        sha256: String,
        permissions: LegacyPermissions,
    },
}

pub(super) fn encode_child(
    name: String,
    child: Fingerprint,
    path: &Path,
) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| paths::io_at(path, "legacy_tree_metadata", error))?;
    if paths::is_link(&metadata) {
        return Err(paths::UNSAFE.into());
    }
    let permissions = LegacyPermissions {
        readonly: metadata.permissions().readonly(),
        #[cfg(unix)]
        mode: {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode()
        },
        #[cfg(windows)]
        security_descriptor: read_legacy_acl(path)?,
    };
    let legacy = match child {
        Fingerprint::File { size, sha256 } if metadata.is_file() => LegacyChild::File {
            size,
            sha256,
            permissions,
        },
        Fingerprint::Directory { sha256, .. } if metadata.is_dir() => LegacyChild::Directory {
            sha256,
            permissions,
        },
        _ => return Err(paths::MODIFIED.into()),
    };
    serde_json::to_vec(&(name, legacy)).map_err(paths::io_error)
}

#[cfg(windows)]
fn read_legacy_acl(path: &Path) -> Result<Vec<u8>, String> {
    use winapi::um::{securitybaseapi::GetFileSecurityW, winnt::DACL_SECURITY_INFORMATION};
    let encoded = paths::windows_path(path);
    let mut size = 0;
    let read_error = || paths::io_at(path, "legacy_tree_acl", std::io::Error::last_os_error());
    unsafe {
        GetFileSecurityW(
            encoded.as_ptr(),
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut size,
        )
    };
    if size == 0 || size > 1024 * 1024 {
        return Err(read_error());
    }
    let mut buffer = vec![0; size as usize];
    if unsafe {
        GetFileSecurityW(
            encoded.as_ptr(),
            DACL_SECURITY_INFORMATION,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(read_error());
    }
    buffer.truncate(size as usize);
    // Match the old serializer, which excluded auto-inheritance bookkeeping.
    if buffer.len() >= 4 {
        let control = u16::from_le_bytes([buffer[2], buffer[3]]) & !0x0500;
        buffer[2..4].copy_from_slice(&control.to_le_bytes());
    }
    Ok(buffer)
}
