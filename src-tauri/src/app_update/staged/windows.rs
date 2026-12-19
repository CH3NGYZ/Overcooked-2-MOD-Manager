use crate::app_update::download::VerifiedInstallerDownload;
use crate::app_update::receipt::Attempt;
use crate::app_update::windows_session::{PermissionRoute, permission_route};
use crate::app_update::{UpdateTarget, installer_directory};
use crate::elevation::{HandoffEvents, ManagerProcess, owned_handle, wide};
use crate::update_migration::MANAGER_EXECUTABLE;
use crate::{
    archive, file_metadata,
    models::{AppUpdateInfo, AppUpdateInstallMode},
};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;
use tempfile::TempDir;
use uuid::Uuid;
use winapi::shared::winerror::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_INVALID_HANDLE,
};
use winapi::um::errhandlingapi::SetLastError;
use winapi::um::synchapi::{CreateMutexW, OpenMutexW};
use winapi::um::winbase::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
use winapi::um::winnt::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, SYNCHRONIZE,
};

pub(in crate::app_update) mod administrator;
mod authorization;
mod installer;
mod payload;
mod protected;
mod restart;
mod shortcuts;
mod supervisor;
mod target;
pub(in crate::app_update) use target::installed_repair;

fn retry_io<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    use winapi::shared::winerror::{
        ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
    };
    let mut delays = [100, 200, 400, 800, 1_600].into_iter();
    loop {
        let error = match operation() {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        if !matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(
                ERROR_ACCESS_DENIED
                    | ERROR_LOCK_VIOLATION
                    | ERROR_SHARING_VIOLATION
                    | ERROR_USER_MAPPED_FILE
            )
        ) {
            return Err(error);
        }
        let Some(delay) = delays.next() else {
            return Err(error);
        };
        std::thread::sleep(std::time::Duration::from_millis(delay));
    }
}

const FLAG: &str = "--oc2-update-supervisor";
const ADMIN_FLAG: &str = "--oc2-restricted-update-supervisor";
const SUPERVISOR_FILE: &str = "update-supervisor.exe";
const SIGNATURE_FILE: &str = "update.signature";
const WAIT_MS: u32 = 30_000;
const UNAVAILABLE: &str = "update.stagedUnavailable";
const INSTALLER_BUSY: &str = "update.inProgress";
const INSTALLER_BUSY_EXIT: i32 = 2;
const REPAIR_EXIT: i32 = 3;
const INSTALLER_SLOT: &str = r"Global\OC2ModManager-Standalone-Installer";

pub(in crate::app_update) fn install_mode(kind: &str) -> AppUpdateInstallMode {
    let route = permission_route().unwrap_or(PermissionRoute::Unsupported);
    mode_for(kind, route)
}

fn mode_for(kind: &str, route: PermissionRoute) -> AppUpdateInstallMode {
    match (kind, route) {
        ("exe" | "msi", PermissionRoute::User) => AppUpdateInstallMode::Deferred,
        ("exe" | "msi", PermissionRoute::Administrator) => AppUpdateInstallMode::Administrator,
        _ => AppUpdateInstallMode::Unavailable,
    }
}

pub(crate) struct Prepared {
    work: TempDir,
    protected_root: Option<protected::Root>,
    digest: String,
    signature: String,
    source: PathBuf,
    destination: PathBuf,
    kind: &'static str,
    version: String,
}

impl Prepared {
    #[cfg(test)]
    pub(super) fn test_fixture() -> Self {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join(MANAGER_EXECUTABLE);
        Self {
            work,
            protected_root: None,
            digest: String::new(),
            signature: String::new(),
            destination: source.clone(),
            source,
            kind: "exe",
            version: "99.1.0".into(),
        }
    }

    pub(crate) fn prepare(
        download: VerifiedInstallerDownload,
        info: &AppUpdateInfo,
    ) -> Result<Self, String> {
        let kind = UpdateTarget::current()?.kind;
        if kind != info.installer_type {
            return Err("update.manifestPlatformMismatch".into());
        }
        let administrator = info.install_mode == AppUpdateInstallMode::Administrator;
        ensure_process(administrator)?;
        let source = std::env::current_exe().map_err(stage_error)?;
        let destination = target::select(&source, kind, administrator)?;
        let size = download.bytes.len();
        let protected_root = if administrator {
            Some(administrator::protected_root(true)?.ok_or(UNAVAILABLE)?)
        } else {
            None
        };
        let mut builder = tempfile::Builder::new();
        builder.prefix("OC2ModManager-update-");
        let work = match &protected_root {
            Some(root) => builder.tempdir_in(root.path()),
            None => builder.tempdir(),
        }
        .map_err(stage_error)?;
        let digest = archive::sha256_reader(download.bytes.as_slice()).map_err(stage_error)?;
        let path = package_path(work.path(), kind)?;
        write_new(&path, &mut download.bytes.as_slice()).map_err(stage_error)?;
        let _locked = lock_verified(work.path(), &path, &digest).map_err(stage_error)?;
        verify_installer_format(&path, kind, &info.version)?;
        log::info!(
            "更新已暂存：版本={}，格式={kind}，字节数={}，当前程序={}，安装目标={}",
            info.version,
            size,
            source.display(),
            destination.display()
        );
        Ok(Self {
            work,
            protected_root,
            digest,
            signature: info.installer_signature.clone(),
            source,
            destination,
            kind,
            version: info.version.clone(),
        })
    }

    pub(crate) fn source(&self) -> &Path {
        &self.source
    }

    pub(crate) fn destination(&self) -> &Path {
        &self.destination
    }

    pub(crate) fn begin_restricted_attempt(&self, restart: bool) -> Result<Attempt, String> {
        let root = self.protected_root.as_ref().ok_or(UNAVAILABLE)?;
        Attempt::create(
            root.path(),
            &self.source,
            &self.destination,
            &self.version,
            self.kind,
            restart,
        )
    }

    pub(crate) fn start(&self, attempt: &Attempt) -> Result<(), String> {
        let administrator = self.protected_root.is_some();
        ensure_process(administrator)?;
        let staged_work = self.work.path();
        let current = std::env::current_exe().map_err(start_error)?;
        if current != self.source
            || attempt.source != self.source
            || attempt.destination != self.destination
            || attempt.version != self.version
            || attempt.source_version != env!("CARGO_PKG_VERSION")
            || attempt.installer_type != self.kind
        {
            return Err(UNAVAILABLE.into());
        }
        if let Some(root) = &self.protected_root {
            administrator::check_work(root.path(), attempt)?;
        }
        let authorize = !administrator
            && self.kind == "exe"
            && self.source == self.destination
            && retry_io(|| authorization::required(&self.source)).map_err(start_error)?;
        let _target = target::pin(attempt, administrator)?;
        if !administrator && self.destination != self.source {
            administrator::confirm_repair(&self.source, &self.destination, &self.version)?;
        }
        let work = attempt.work_path();
        let _work_lock = lock_directory(work).map_err(start_error)?;
        let path = package_path(staged_work, self.kind)?;
        let (_staged_dir, mut package) =
            lock_verified(staged_work, &path, &self.digest).map_err(|error| {
                log::warn!("暂存包复核失败：尝试={}，原因={error}", attempt.id);
                UNAVAILABLE
            })?;
        package.rewind().map_err(start_error)?;
        let installed_package = package_path(work, self.kind)?;
        write_new(&installed_package, &mut package).map_err(start_error)?;
        let installed_package_lock =
            lock_verified(work, &installed_package, &self.digest).map_err(start_error)?;
        write_new(&work.join(SIGNATURE_FILE), &mut self.signature.as_bytes())
            .map_err(start_error)?;

        let owner = ManagerProcess::current().map_err(start_error)?;
        if authorize {
            let result = authorization::request(attempt, &owner, &self.digest);
            if !matches!(&result, Err(reason) if authorization::can_offer_repair(reason)) {
                drop(installed_package_lock);
                let _ = fs::remove_file(installed_package);
                return result;
            }
            // The ordinary supervisor re-verifies this copy before any fallback.
            log::info!("[update] 无法交接管理员安装，继续普通权限更新");
        }
        spawn_supervisor(attempt, &owner, administrator, &installed_package)
    }
}

fn spawn_supervisor(
    attempt: &Attempt,
    owner: &ManagerProcess,
    administrator: bool,
    package: &Path,
) -> Result<(), String> {
    let work = attempt.work_path();
    let helper = work.join(SUPERVISOR_FILE);
    let digest = if administrator && attempt.installer_type == "exe" {
        administrator::authenticated_supervisor(package, &helper, attempt)?
    } else {
        let mut source = lock_file(&attempt.source).map_err(start_error)?;
        let digest = archive::sha256_reader(&source).map_err(start_error)?;
        source.rewind().map_err(start_error)?;
        write_new(&helper, &mut source).map_err(start_error)?;
        digest
    };
    let (_helper_dir, _helper_lock) = lock_verified(work, &helper, &digest).map_err(start_error)?;
    let (events, mut command) = if administrator {
        let descriptor = protected::Descriptor::new(protected::EVENTS).map_err(start_error)?;
        let events = HandoffEvents::with_security(attempt.id, true, &mut descriptor.attributes())
            .map_err(start_error)?;
        (
            events,
            administrator::command(&helper, work).map_err(start_error)?,
        )
    } else {
        (
            HandoffEvents::named(attempt.id, true).map_err(start_error)?,
            Command::new(&helper),
        )
    };
    command
        .arg(if administrator { ADMIN_FLAG } else { FLAG })
        .arg(owner.pid.to_string())
        .arg(owner.created.to_string())
        .arg(attempt.id.to_string())
        .current_dir(work);
    let mut child = retry_io(|| command.spawn()).map_err(start_error)?;
    if let Err(error) = events.commit_when_ready(child.as_raw_handle().cast(), WAIT_MS) {
        return Err(handoff_error(&mut child, error));
    }
    log::info!(
        "已交接 Windows 更新：尝试={}，旧进程={}，辅助进程={}，目标版本={}，重启={}",
        attempt.id,
        owner.pid,
        child.id(),
        attempt.version,
        attempt.restart
    );
    Ok(())
}

pub(crate) fn run_if_requested() {
    let mut args = std::env::args_os().skip(1);
    let flag = match args.next().as_deref().and_then(OsStr::to_str) {
        Some(ADMIN_FLAG) => ADMIN_FLAG,
        Some(FLAG) => FLAG,
        Some(authorization::FLAG) => authorization::FLAG,
        _ => return,
    };
    let result = (|| {
        let owner =
            ManagerProcess::parse(args.next(), args.next()).map_err(|error| error.to_string())?;
        let id = parse_attempt_id(args.next()).map_err(|error| error.to_string())?;
        if flag == authorization::FLAG {
            let approval = args
                .next()
                .filter(|_| args.next().is_none())
                .ok_or(UNAVAILABLE)?;
            authorization::relay(&owner, id, approval.to_str().ok_or(UNAVAILABLE)?)
        } else if args.next().is_some() {
            Err(UNAVAILABLE.into())
        } else {
            supervisor::run(&owner, id, flag == ADMIN_FLAG)
        }
    })();
    if let Err(error) = &result {
        eprintln!("OC2 update supervisor: {error}");
    }
    let code = match result {
        Ok(()) => 0,
        Err(error) if error == INSTALLER_BUSY => INSTALLER_BUSY_EXIT,
        Err(error) if flag == authorization::FLAG && authorization::can_offer_repair(&error) => {
            REPAIR_EXIT
        }
        Err(_) => 1,
    };
    std::process::exit(code);
}

fn handoff_error(child: &mut std::process::Child, error: io::Error) -> String {
    if child
        .try_wait()
        .is_ok_and(|status| status.and_then(|status| status.code()) == Some(INSTALLER_BUSY_EXIT))
    {
        return INSTALLER_BUSY.into();
    }
    let _ = child.kill();
    let _ = child.wait();
    start_error(error)
}

fn parse_attempt_id(id: Option<OsString>) -> io::Result<Uuid> {
    id.and_then(|id| Uuid::parse_str(id.to_str()?).ok())
        .filter(|id| id.get_version_num() == 4)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid update attempt"))
}

struct InstallerSlot {
    _handle: std::os::windows::io::OwnedHandle,
}

impl InstallerSlot {
    fn enter() -> Result<Self, String> {
        Self::open(OsStr::new(INSTALLER_SLOT))
    }

    fn open(name: &OsStr) -> Result<Self, String> {
        let name = wide(name);
        let (handle, status) = unsafe {
            SetLastError(0);
            let handle = CreateMutexW(null_mut(), 0, name.as_ptr());
            (handle, io::Error::last_os_error().raw_os_error())
        };
        let handle = owned_handle(handle);
        match status.map(|code| code as u32) {
            Some(ERROR_ALREADY_EXISTS | ERROR_ACCESS_DENIED | ERROR_INVALID_HANDLE) => {
                Err(INSTALLER_BUSY.into())
            }
            _ => handle
                .map(|handle| Self { _handle: handle })
                .map_err(start_error),
        }
    }

    fn visible(name: &OsStr) -> bool {
        let handle = unsafe { OpenMutexW(SYNCHRONIZE, 0, wide(name).as_ptr()) };
        match owned_handle(handle) {
            Ok(_) => true,
            Err(error) => error.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32),
        }
    }
}

pub(in crate::app_update) fn installation_in_progress() -> bool {
    InstallerSlot::visible(OsStr::new(INSTALLER_SLOT))
}

fn matches_installed_version(path: &Path, expected: &str) -> bool {
    file_metadata::read_version_string(path, "ProductVersion").as_deref() == Some(expected)
}

fn package_path(work: &Path, kind: &str) -> Result<PathBuf, String> {
    match kind {
        "exe" => Ok(work.join("update.exe")),
        "msi" => Ok(work.join("update.msi")),
        _ => Err("update.formatUnsupported".into()),
    }
}

fn write_new(path: &Path, bytes: &mut impl Read) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    io::copy(bytes, &mut file)?;
    file.flush()?;
    file.sync_all()
}

fn read_signature(work: &Path) -> Result<String, String> {
    let mut signature = String::new();
    lock_file(&work.join(SIGNATURE_FILE))
        .and_then(|file| file.take(16_385).read_to_string(&mut signature))
        .map_err(start_error)?;
    if signature.is_empty() || signature.len() > 16_384 {
        return Err(UNAVAILABLE.into());
    }
    Ok(signature)
}

fn lock_verified(work: &Path, path: &Path, digest: &str) -> io::Result<(File, File)> {
    let directory = lock_directory(work)?;
    let file = retry_io(|| lock_file(path))?;
    protected::single_link(&file)?;
    if archive::sha256_reader(&file)? != digest {
        return Err(io::Error::other("staged installer digest changed"));
    }
    Ok((directory, file))
}

fn lock_directory(path: &Path) -> io::Result<File> {
    let directory = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    check_type(&directory, true)?;
    Ok(directory)
}

fn lock_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    check_type(&file, false)?;
    Ok(file)
}

fn check_type(file: &File, directory: bool) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    let metadata = file.metadata()?;
    let expected = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !expected || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("unexpected staged path type"));
    }
    Ok(())
}

fn ensure_process(administrator: bool) -> Result<(), String> {
    let expected = if administrator {
        PermissionRoute::Administrator
    } else {
        PermissionRoute::User
    };
    if permission_route().ok() != Some(expected) {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

pub(in crate::app_update) fn verify_installer_format(
    path: &Path,
    kind: &str,
    version: &str,
) -> Result<(), String> {
    match kind {
        "exe" => payload::verify_package(path, version),
        "msi" => installer::verify_msi(path).map_err(start_error),
        _ => Err("update.formatUnsupported".into()),
    }
}

fn stage_error(error: io::Error) -> String {
    log::error!("保存更新安装器失败：{error}");
    "update.stageFailed".into()
}

fn start_error(error: io::Error) -> String {
    log::error!("Windows 更新交接失败：{error}");
    "update.installFailed".into()
}

#[cfg(test)]
mod tests;
