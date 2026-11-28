use super::receipt::Attempt;
#[cfg(windows)]
use super::receipt::Outcome;
use super::{UpdateTarget, download::VerifiedInstallerDownload};
use crate::models::{AppUpdateInfo, AppUpdateInstallMode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tauri::AppHandle;

pub(crate) fn release_single_instance(app: &AppHandle) {
    static RELEASED: std::sync::Once = std::sync::Once::new();
    RELEASED.call_once(|| tauri_plugin_single_instance::destroy(app));
}

#[cfg(any(windows, target_os = "macos"))]
fn native_message(key: &str, locale: &str) -> &'static str {
    static MESSAGES: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../src/locale/updateNative.json"))
            .expect("bundled update translations")
    });
    MESSAGES[key][locale]
        .as_str()
        .expect("complete update translations")
}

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
    slot: Mutex<Slot>,
    stage_finished: Condvar,
}

#[derive(Default)]
struct Slot {
    download: Option<Arc<AtomicBool>>,
    ready: Option<Arc<StagedInstaller>>,
    offer: Option<AppUpdateInfo>,
    closing: bool,
}

pub(crate) enum DownloadStart<'a> {
    Ready(Box<AppUpdateInfo>),
    Started(StageGuard<'a>),
}

impl AppUpdates {
    pub(crate) fn start_download(&self, version: &str) -> Result<DownloadStart<'_>, String> {
        let mut slot = self.slot.lock().map_err(|_| "lock.poisoned")?;
        slot.check_staging(version)?;
        if slot.closing || slot.download.is_some() {
            return Err(IN_PROGRESS.into());
        }
        if let Some(ready) = &slot.ready {
            return Ok(DownloadStart::Ready(Box::new(ready.info.clone())));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        slot.download = Some(cancelled.clone());
        Ok(DownloadStart::Started(StageGuard {
            updates: self,
            cancelled,
        }))
    }

    pub(crate) fn closing(&self) -> Result<Closing<'_>, String> {
        let mut slot = self.slot.lock().map_err(|_| "lock.poisoned")?;
        if slot.closing {
            return Err(IN_PROGRESS.into());
        }
        slot.closing = true;
        Ok(Closing(self))
    }

    pub(crate) fn defer(
        &self,
        version: &str,
        mode: AppUpdateInstallMode,
        approve: impl FnOnce(&StagedInstaller) -> Result<(), String>,
    ) -> Result<(), String> {
        let staged = {
            let slot = self.slot.lock().map_err(|_| "lock.poisoned")?;
            let ready = slot.deferrable(version, mode)?;
            if ready.install_on_quit {
                return Ok(());
            }
            Arc::clone(ready)
        };
        approve(&staged)?;
        let mut slot = self.slot.lock().map_err(|_| "lock.poisoned")?;
        if !Arc::ptr_eq(slot.deferrable(version, mode)?, &staged) {
            return Err(UNAVAILABLE.into());
        }
        drop(staged);
        Arc::get_mut(slot.ready.as_mut().ok_or(UNAVAILABLE)?)
            .ok_or(IN_PROGRESS)?
            .install_on_quit = true;
        Ok(())
    }

    pub(crate) fn confirm_offer(
        &self,
        checked: Option<AppUpdateInfo>,
        receipt_offer: Option<AppUpdateInfo>,
        mode: AppUpdateInstallMode,
    ) -> Result<Option<AppUpdateInfo>, String> {
        let mut slot = self.slot.lock().map_err(|_| "lock.poisoned")?;
        if slot.closing {
            return Ok(slot.offer.clone());
        }
        slot.consider_offer(checked, true);
        slot.consider_offer(receipt_offer, false);
        if let Some(offer) = &mut slot.offer {
            offer.install_mode = match mode {
                mode if mode.stages_installer() && !offer.has_signed_package() => {
                    AppUpdateInstallMode::Manual
                }
                mode => mode,
            };
        }
        if slot.ready.as_ref().is_some_and(|ready| {
            slot.offer
                .as_ref()
                .is_none_or(|offer| !matches_package(offer, &ready.info))
        }) {
            slot.ready = None;
        }
        Ok(slot.offer.clone())
    }

    pub(crate) fn offer(&self) -> Result<Option<AppUpdateInfo>, String> {
        Ok(self.slot.lock().map_err(|_| "lock.poisoned")?.offer.clone())
    }
}

fn matches_package(offer: &AppUpdateInfo, staged: &AppUpdateInfo) -> bool {
    offer.install_mode.stages_installer()
        && offer.install_mode == staged.install_mode
        && offer.version == staged.version
        && offer.installer_type == staged.installer_type
        && offer.installer_name == staged.installer_name
        && offer.installer_url == staged.installer_url
        && offer.installer_signature == staged.installer_signature
}

impl Slot {
    fn deferrable(
        &self,
        version: &str,
        mode: AppUpdateInstallMode,
    ) -> Result<&Arc<StagedInstaller>, String> {
        if self.closing {
            return Err(IN_PROGRESS.into());
        }
        let offer = self.offer.as_ref().ok_or(UNAVAILABLE)?;
        let ready = self.ready.as_ref().ok_or(UNAVAILABLE)?;
        if offer.version != version
            || offer.install_mode != mode
            || !matches_package(offer, &ready.info)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(ready)
    }

    fn consider_offer(&mut self, candidate: Option<AppUpdateInfo>, accept_same_version: bool) {
        if let Some(candidate) = candidate
            && let Ok(version) = semver::Version::parse(&candidate.version)
            && self
                .offer
                .as_ref()
                .and_then(|offer| semver::Version::parse(&offer.version).ok())
                .is_none_or(|previous| {
                    let order = version.cmp_precedence(&previous);
                    order.is_gt() || accept_same_version && order.is_eq()
                })
        {
            self.offer = Some(candidate);
        }
    }

    fn check_staging(&self, version: &str) -> Result<(), String> {
        if self
            .offer
            .as_ref()
            .is_some_and(|offer| offer.install_mode.stages_installer() && offer.version == version)
        {
            Ok(())
        } else {
            Err(UNAVAILABLE.into())
        }
    }
}

pub(crate) struct StageGuard<'a> {
    updates: &'a AppUpdates,
    cancelled: Arc<AtomicBool>,
}

impl StageGuard<'_> {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn publish(&self, staged: StagedInstaller) -> Result<AppUpdateInfo, String> {
        let mut slot = self.updates.slot.lock().map_err(|_| "lock.poisoned")?;
        if self.cancelled() || slot.closing {
            return Err("download.cancelled".into());
        }
        if !slot
            .offer
            .as_ref()
            .is_some_and(|offer| matches_package(offer, &staged.info))
        {
            return Err(UNAVAILABLE.into());
        }
        let info = staged.info.clone();
        slot.ready = Some(Arc::new(staged));
        Ok(info)
    }
}

impl Drop for StageGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.updates.slot.lock() {
            slot.download = None;
            self.updates.stage_finished.notify_all();
        }
    }
}

pub(crate) struct Closing<'a>(&'a AppUpdates);

impl Closing<'_> {
    pub(crate) fn installs_on_quit(&self) -> Result<bool, String> {
        let slot = self.0.slot.lock().map_err(|_| "lock.poisoned")?;
        Ok(slot
            .ready
            .as_ref()
            .is_some_and(|ready| ready.install_on_quit))
    }

    pub(crate) fn wait_for_download(&self, timeout: Duration) -> Result<bool, String> {
        let slot = self.0.slot.lock().map_err(|_| "lock.poisoned")?;
        if let Some(cancelled) = &slot.download {
            cancelled.store(true, Ordering::Release);
        }
        let (slot, _) = self
            .0
            .stage_finished
            .wait_timeout_while(slot, timeout, |slot| slot.download.is_some())
            .map_err(|_| "lock.poisoned")?;
        Ok(slot.download.is_none())
    }

    pub(crate) fn ready(&self, version: &str) -> Result<Arc<StagedInstaller>, String> {
        let slot = self.0.slot.lock().map_err(|_| "lock.poisoned")?;
        slot.check_staging(version)?;
        slot.ready.clone().ok_or_else(|| UNAVAILABLE.into())
    }

    pub(crate) fn discard_ready(&self) {
        if let Ok(mut slot) = self.0.slot.lock() {
            slot.ready = None;
        }
    }
}

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.slot.lock() {
            slot.closing = false;
        }
    }
}

pub(crate) struct StagedInstaller {
    info: AppUpdateInfo,
    prepared: Prepared,
    install_on_quit: bool,
}

impl StagedInstaller {
    pub(crate) fn prepare(
        download: VerifiedInstallerDownload,
        info: AppUpdateInfo,
    ) -> Result<Self, String> {
        if !info.install_mode.stages_installer() {
            return Err(UNAVAILABLE.into());
        }
        let prepared = Prepared::prepare(download, &info)?;
        Ok(Self {
            info,
            prepared,
            install_on_quit: false,
        })
    }

    pub(crate) fn confirm(
        &self,
        app: &AppHandle,
        locale: Option<&str>,
        on_quit: bool,
    ) -> Result<(), String> {
        #[cfg(windows)]
        if self.info.install_mode == AppUpdateInstallMode::Administrator {
            let locale = crate::manager_data::native_notice_language(locale);
            if !windows::administrator::confirm(
                app,
                &locale,
                &self.info.version,
                self.prepared.destination(),
                on_quit,
            )? {
                return Err("update.adminInstallCancelled".into());
            }
        }
        let _ = (app, locale, on_quit);
        Ok(())
    }

    pub(crate) fn handoff(
        &self,
        app: &AppHandle,
        restart: bool,
        locale: Option<&str>,
    ) -> Result<(), String> {
        let mode = UpdateTarget::current()?.install_mode();
        if !mode.stages_installer() || self.info.install_mode != mode {
            return Err(UNAVAILABLE.into());
        }
        if restart {
            self.confirm(app, locale, false)?;
        } else if !self.install_on_quit {
            return Err(UNAVAILABLE.into());
        }
        #[cfg(windows)]
        if mode == AppUpdateInstallMode::Administrator {
            let attempt = self.prepared.begin_restricted_attempt(restart)?;
            return self.start_windows(&attempt);
        }
        let attempt = Attempt::begin(
            self.prepared.source(),
            self.prepared.destination(),
            &self.info.version,
            &self.info.installer_type,
            restart,
        )?;
        #[cfg(windows)]
        {
            let _ = app;
            self.start_windows(&attempt)
        }
        #[cfg(target_os = "macos")]
        {
            self.prepared.apply(app, &attempt)
        }
    }

    #[cfg(windows)]
    fn start_windows(&self, attempt: &Attempt) -> Result<(), String> {
        if let Err(error) = self.prepared.start(attempt) {
            attempt.record_outcome(Outcome::Abandoned)?;
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
