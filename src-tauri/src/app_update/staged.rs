//! Each live check replaces the authorization to run or install. Nothing from a
//! previous process, a failed check or a closing webview can authorize either.
use super::cache::{CachedCurrent, app_update_cache_get, app_update_cache_store};
use super::receipt::Attempt;
#[cfg(windows)]
use super::receipt::Outcome;
use super::{UpdateTarget, distribution, download::VerifiedInstallerDownload};
use crate::models::{AppDistribution, AppUpdateCheckResult, AppUpdateInfo, AppUpdateInstallMode};
use semver::Version;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::Notify;

#[cfg(target_os = "macos")]
pub(crate) mod mac_quit;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(target_os = "macos")]
use macos::Prepared;
#[cfg(windows)]
use windows::Prepared;

const UNAVAILABLE: &str = "update.stagedUnavailable";
const IN_PROGRESS: &str = "update.inProgress";

#[derive(Default)]
pub(crate) struct AppUpdates {
    session: Mutex<Session>,
    download_finished: Condvar,
}

#[derive(Default)]
struct Session {
    decision: Decision,
    highest: Option<Version>,
    download: Option<Arc<AtomicBool>>,
    closing: bool,
}

#[derive(Default)]
enum Decision {
    #[default]
    Locked,
    Checking(Arc<Notify>),
    Current(Box<CachedCurrent>),
    Required {
        offer: Box<AppUpdateInfo>,
        ready: Option<Arc<StagedInstaller>>,
    },
}

impl AppUpdates {
    fn lock(&self) -> Result<MutexGuard<'_, Session>, String> {
        self.session.lock().map_err(|_| "lock.poisoned".into())
    }

    fn is_current(&self) -> Result<bool, String> {
        Ok(matches!(self.lock()?.decision, Decision::Current(_)))
    }

    pub(crate) fn ensure_current(&self) -> Result<(), String> {
        if tauri::is_dev()
            || distribution::current()? == AppDistribution::MicrosoftStore
            || self.is_current()?
        {
            return Ok(());
        }
        Err("update.requiredToContinue".into())
    }

    pub(crate) fn begin_check(&self, restart: bool) -> Result<Check<'_>, String> {
        let mut session = self.lock()?;
        if session.closing
            || session.download.is_some()
            || (!restart && matches!(session.decision, Decision::Checking(_)))
        {
            return Err(IN_PROGRESS.into());
        }
        let replaced = Arc::new(Notify::new());
        let previous =
            std::mem::replace(&mut session.decision, Decision::Checking(replaced.clone()));
        let minimum_version = session.highest.clone();
        drop(session);
        let cache = match previous {
            Decision::Current(cache) if !restart => Some(cache),
            Decision::Checking(previous) => {
                previous.notify_one();
                None
            }
            _ => None,
        };
        Ok(Check {
            updates: self,
            replaced,
            cache,
            minimum_version,
            hit: false,
            completed: false,
        })
    }

    pub(crate) fn start_download(
        &self,
        channel: &str,
        mode: AppUpdateInstallMode,
    ) -> Result<DownloadStart<'_>, String> {
        let mut session = self.lock()?;
        if session.closing || session.download.is_some() {
            return Err(IN_PROGRESS.into());
        }
        let Decision::Required { offer, ready } = &session.decision else {
            return Err(UNAVAILABLE.into());
        };
        if !mode.stages_installer()
            || offer.install_mode != mode
            || offer.source_channel.as_deref() != Some(channel)
        {
            return Err(UNAVAILABLE.into());
        }
        if let Some(ready) = ready {
            return Ok(DownloadStart::Ready(Box::new(ready.info.clone())));
        }
        let info = offer.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        session.download = Some(cancelled.clone());
        Ok(DownloadStart::Started(StageGuard {
            updates: self,
            cancelled,
            info,
        }))
    }

    pub(crate) fn closing(&self) -> Result<Closing<'_>, String> {
        let mut session = self.lock()?;
        if session.closing {
            return Err(IN_PROGRESS.into());
        }
        session.closing = true;
        Ok(Closing(self))
    }
}

/// Block new work at the IPC boundary, even before the first webview check.
/// Allow startup, diagnostics, closing and completion of already-running work.
pub(crate) fn requires_current(command: &str) -> bool {
    !matches!(
        command,
        "get_config"
            | "get_install_language"
            | "refresh_user_region"
            | "get_app_distribution"
            | "check_app_update"
            | "stage_app_update"
            | "apply_staged_app_update"
            | "open_app_update_website_and_exit"
            | "open_app_update_website"
            | "open_update_repository"
            | "exit_app"
            | "write_frontend_log"
            | "record_ipc_failure"
            | "record_file_drop"
            | "get_mod_change_recoveries"
            | "pause_mod_change_recovery"
            | "retry_mod_change_recovery"
            | "abandon_mod_change_recovery"
            | "get_level_compression_progress"
            | "get_level_compression_recoveries"
            | "retry_level_compression_recovery"
            | "ignore_level_compression_recovery"
            // Saving on close requires a session and revision obtained before
            // the gate closed. Opening, initializing and deleting stay blocked.
            | "validate_diychef_draft"
            | "save_diychef_config"
            | "cancel_mod_changes"
            | "cancel_download"
            | "cancel_startup_probe"
            | "discard_map_source"
    )
}

pub(crate) struct Check<'a> {
    updates: &'a AppUpdates,
    replaced: Arc<Notify>,
    cache: Option<Box<CachedCurrent>>,
    minimum_version: Option<Version>,
    hit: bool,
    completed: bool,
}

impl Check<'_> {
    pub(crate) async fn replaced(&self) {
        self.replaced.notified().await;
    }

    fn owns(&self, decision: &Decision) -> bool {
        matches!(decision, Decision::Checking(owner) if Arc::ptr_eq(owner, &self.replaced))
    }

    pub(crate) fn minimum_version(&self) -> Option<&Version> {
        self.minimum_version.as_ref()
    }

    pub(crate) fn cached(&mut self, region: &str) -> Option<AppUpdateCheckResult> {
        let result = app_update_cache_get(self.cache.as_deref()?, region);
        self.hit = result.is_some();
        result
    }

    pub(crate) fn finish(
        mut self,
        mut result: AppUpdateCheckResult,
    ) -> Result<AppUpdateCheckResult, String> {
        let mut session = self.updates.lock()?;
        if session.closing {
            return Err(IN_PROGRESS.into());
        }
        if !self.owns(&session.decision) {
            return Err("download.cancelled".into());
        }
        let candidate = result
            .update
            .as_ref()
            .map(|info| Version::parse(&info.version))
            .transpose()
            .map_err(|_| "update.manifestPlatformMismatch")?;
        if !result.all_failed
            && session.highest.as_ref().is_some_and(|floor| {
                candidate
                    .as_ref()
                    .is_none_or(|version| version.cmp_precedence(floor).is_lt())
            })
        {
            log::warn!("[update] 当前渠道落后于本次会话已发现的版本，必须重新联网确认");
            result.all_failed = true;
        }
        if result.all_failed {
            result.update = None;
        } else if let Some(version) = candidate {
            session.highest = Some(version);
        }
        session.decision = if result.all_failed || result.installation_status.is_some() {
            Decision::Locked
        } else if let Some(info) = &mut result.update {
            if !info.has_signed_package() {
                info.install_mode = AppUpdateInstallMode::Unavailable;
            }
            Decision::Required {
                offer: Box::new(info.clone()),
                ready: None,
            }
        } else {
            let cached = self
                .cache
                .take()
                .filter(|_| self.hit)
                .unwrap_or_else(|| Box::new(app_update_cache_store(&result)));
            Decision::Current(cached)
        };
        self.completed = true;
        Ok(result)
    }
}

impl Drop for Check<'_> {
    fn drop(&mut self) {
        if !self.completed
            && let Ok(mut session) = self.updates.lock()
            && self.owns(&session.decision)
        {
            session.decision = Decision::Locked;
        }
    }
}

pub(crate) enum DownloadStart<'a> {
    Ready(Box<AppUpdateInfo>),
    Started(StageGuard<'a>),
}

pub(crate) struct StageGuard<'a> {
    updates: &'a AppUpdates,
    cancelled: Arc<AtomicBool>,
    pub(crate) info: Box<AppUpdateInfo>,
}

// The download transport validates the URL of each official mirror independently.
// Only route metadata can change between confirmation and publication.
fn matches_package(offer: &AppUpdateInfo, staged: &AppUpdateInfo) -> bool {
    offer.install_mode.stages_installer()
        && offer.install_mode == staged.install_mode
        && offer.version == staged.version
        && offer.installer_type == staged.installer_type
        && offer.installer_name == staged.installer_name
        && offer.installer_signature == staged.installer_signature
}

impl StageGuard<'_> {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn publish(&self, staged: StagedInstaller) -> Result<AppUpdateInfo, String> {
        let mut session = self.updates.lock()?;
        if session.closing || self.cancelled() {
            return Err("download.cancelled".into());
        }
        let Decision::Required { offer, ready } = &mut session.decision else {
            return Err(UNAVAILABLE.into());
        };
        if !matches_package(offer, &staged.info) {
            return Err(UNAVAILABLE.into());
        }
        let info = staged.info.clone();
        *ready = Some(Arc::new(staged));
        Ok(info)
    }
}

impl Drop for StageGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut session) = self.updates.lock() {
            session.download = None;
            self.updates.download_finished.notify_all();
        }
    }
}

pub(crate) struct Closing<'a>(&'a AppUpdates);

impl Closing<'_> {
    pub(crate) fn wait_for_download(&self, timeout: Duration) -> Result<bool, String> {
        let session = self.0.lock()?;
        if let Some(cancelled) = &session.download {
            cancelled.store(true, Ordering::Release);
        }
        let (session, _) = self
            .0
            .download_finished
            .wait_timeout_while(session, timeout, |session| session.download.is_some())
            .map_err(|_| "lock.poisoned")?;
        Ok(session.download.is_none())
    }

    pub(crate) fn ready(&self) -> Result<Arc<StagedInstaller>, String> {
        match &self.0.lock()?.decision {
            Decision::Required {
                ready: Some(ready), ..
            } => Ok(ready.clone()),
            _ => Err(UNAVAILABLE.into()),
        }
    }

    pub(crate) fn discard_ready(&self) {
        if let Ok(mut session) = self.0.lock()
            && let Decision::Required { ready, .. } = &mut session.decision
        {
            *ready = None;
        }
    }
}

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        if let Ok(mut session) = self.0.lock() {
            session.closing = false;
        }
    }
}

pub(crate) struct StagedInstaller {
    info: AppUpdateInfo,
    prepared: Prepared,
}

impl StagedInstaller {
    pub(crate) fn prepare(
        download: VerifiedInstallerDownload,
        info: AppUpdateInfo,
    ) -> Result<Self, String> {
        if !info.install_mode.stages_installer() || !info.has_signed_package() {
            return Err(UNAVAILABLE.into());
        }
        let prepared = Prepared::prepare(download, &info)?;
        Ok(Self { info, prepared })
    }

    pub(crate) fn handoff(&self, app: &AppHandle, locale: Option<&str>) -> Result<(), String> {
        let target = UpdateTarget::current()?;
        if target.kind != self.info.installer_type
            || target.install_mode() != self.info.install_mode
        {
            return Err(UNAVAILABLE.into());
        }
        if let Some(record) = super::receipt::status(target) {
            record.status.ensure_retryable()?;
        }
        #[cfg(windows)]
        if self.info.install_mode == AppUpdateInstallMode::Administrator {
            let language = crate::manager_data::native_notice_language(locale);
            if !windows::administrator::confirm(
                app,
                &language,
                &self.info.version,
                self.prepared.destination(),
            )? {
                return Err("update.adminInstallCancelled".into());
            }
            return self.start_windows(&self.prepared.begin_restricted_attempt(false)?);
        }
        let attempt = Attempt::begin(
            self.prepared.source(),
            self.prepared.destination(),
            &self.info.version,
            &self.info.installer_type,
            true,
        )?;
        #[cfg(windows)]
        return self.start_windows(&attempt);
        #[cfg(target_os = "macos")]
        {
            let _ = locale;
            self.prepared.apply(app, &attempt)
        }
    }

    #[cfg(windows)]
    fn start_windows(&self, attempt: &Attempt) -> Result<(), String> {
        if let Err(error) = self.prepared.start(attempt) {
            let _ = attempt.record_outcome(Outcome::Abandoned);
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn release_single_instance(app: &AppHandle) {
    static RELEASED: std::sync::Once = std::sync::Once::new();
    RELEASED.call_once(|| tauri_plugin_single_instance::destroy(app));
}

fn native_message(key: &str, locale: &str) -> &'static str {
    static MESSAGES: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../src/locale/updateNative.json"))
            .expect("bundled update translations")
    });
    MESSAGES[key][locale]
        .as_str()
        .expect("complete update translations")
}

#[cfg(test)]
mod tests;
