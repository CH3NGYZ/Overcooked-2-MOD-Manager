use super::paths::{io_at, validate_absolute};
use std::{fs, path::Path};

/// Clear the live read-only attribute only when an actual operation needs it.
pub(super) fn make_writable(path: &Path) -> Result<(), String> {
    validate_absolute(path)?;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_at(path, "permission_metadata", error)),
    };
    if super::paths::is_link(&metadata) {
        return Err(super::paths::UNSAFE.into());
    }
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)
            .map_err(|error| io_at(path, "write_permissions", error))?;
    }
    Ok(())
}
