use super::transaction::Fingerprint;
use crate::level_sets::ImportedLevelSet;
use crate::models::MapInstallOrigin;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Map(Option<MapInstallOrigin>),
    ModUrl,
    DroppedMod,
    DroppedMap,
    LocalModPreview(PathBuf),
    LocalMapStage,
}

struct Receipt {
    path: PathBuf,
    fingerprint: Fingerprint,
    source: Source,
    inspection: DownloadInspection,
    issued: Instant,
}

#[derive(Clone)]
pub(crate) struct DownloadInspection {
    pub(crate) file_name: String,
    pub(crate) maps: Option<Vec<ImportedLevelSet>>,
}

#[derive(Default)]
pub(crate) struct SourceReceipts(Mutex<HashMap<Uuid, Receipt>>);

impl SourceReceipts {
    pub(crate) fn take_drop(
        &self,
        id: Option<Uuid>,
        path: &Path,
        source: Source,
    ) -> Result<Option<(PathBuf, Fingerprint)>, String> {
        let Some(id) = id else { return Ok(None) };
        let path = fs::canonicalize(path).map_err(|_| "modChanges.targetChanged")?;
        let fingerprint = Fingerprint::capture(&path)?;
        let mut receipts = self.0.lock().map_err(|_| "lock.poisoned")?;
        let receipt = receipts.get(&id).ok_or("modChanges.targetChanged")?;
        if expired(receipt)
            || receipt.path != path
            || receipt.fingerprint != fingerprint
            || receipt.source != source
        {
            return Err("modChanges.targetChanged".into());
        }
        receipts.remove(&id);
        Ok(Some((path, fingerprint)))
    }

    pub(crate) fn mod_preview_source(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: &Fingerprint,
    ) -> Result<(bool, Option<PathBuf>), String> {
        let receipts = self.0.lock().map_err(|_| "lock.poisoned")?;
        let Some(receipt) = receipts.get(&id) else {
            return Ok((false, None));
        };
        validate_receipt(receipt, path, fingerprint)?;
        match &receipt.source {
            Source::ModUrl => Ok((true, None)),
            Source::LocalModPreview(original) => Ok((false, Some(original.clone()))),
            _ => Err("modChanges.payloadChanged".into()),
        }
    }

    pub(crate) fn map_inspection(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: &Fingerprint,
        origin: &Option<MapInstallOrigin>,
    ) -> Result<(DownloadInspection, bool), String> {
        let receipts = self.0.lock().map_err(|_| "lock.poisoned")?;
        let receipt = receipts.get(&id).ok_or("modChanges.targetChanged")?;
        validate_receipt(receipt, path, fingerprint)?;
        let local_drop = receipt.source == Source::LocalMapStage && origin.is_none();
        if !local_drop && receipt.source != Source::Map(origin.clone()) {
            return Err("modChanges.payloadChanged".into());
        }
        Ok((receipt.inspection.clone(), local_drop))
    }

    pub(crate) fn record(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: Fingerprint,
        source: Source,
        file_name: &str,
    ) -> Result<(), String> {
        self.record_inspection(
            id,
            path,
            fingerprint,
            source,
            DownloadInspection {
                file_name: file_name.to_owned(),
                maps: None,
            },
        )
    }

    pub(crate) fn record_inspection(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: Fingerprint,
        source: Source,
        inspection: DownloadInspection,
    ) -> Result<(), String> {
        if !matches!(fingerprint, Fingerprint::File { .. }) {
            return Err("modChanges.payloadChanged".into());
        }
        let path = fs::canonicalize(path).map_err(|_| "modChanges.payloadChanged")?;
        let mut receipts = self.0.lock().map_err(|_| "lock.poisoned")?;
        receipts.retain(|_, receipt| !expired(receipt));
        receipts.insert(
            id,
            Receipt {
                path,
                fingerprint,
                source,
                inspection,
                issued: Instant::now(),
            },
        );
        Ok(())
    }

    pub(crate) fn forget_path(&self, path: &Path) {
        if let Ok(mut receipts) = self.0.lock() {
            let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            receipts.retain(|_, receipt| {
                receipt.path != path && !receipt.path.starts_with(&path) && !expired(receipt)
            });
        }
    }
}

fn validate_receipt(
    receipt: &Receipt,
    path: &Path,
    fingerprint: &Fingerprint,
) -> Result<(), String> {
    if expired(receipt)
        || &receipt.fingerprint != fingerprint
        || fs::canonicalize(path).ok().as_ref() != Some(&receipt.path)
    {
        return Err("modChanges.payloadChanged".into());
    }
    Ok(())
}

fn expired(receipt: &Receipt) -> bool {
    receipt.issued.elapsed() >= Duration::from_secs(60 * 60)
}
