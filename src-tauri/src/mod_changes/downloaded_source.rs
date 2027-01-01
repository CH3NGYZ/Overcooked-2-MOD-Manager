use super::transaction::Fingerprint;
use crate::{
    archive::release_download::SplitZipProof, level_sets::ImportedLevelSet,
    map_sources::progress::MapReleaseClaim, models::MapInstallOrigin,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Map(Option<MapInstallOrigin>),
    ModUrl,
}

struct Receipt {
    path: PathBuf,
    fingerprint: Fingerprint,
    source: Source,
    inspection: DownloadInspection,
    map_release: Option<Arc<MapReleaseReceipt>>,
    issued: Instant,
}

pub(crate) struct MapReleaseReceipt {
    pub(crate) claim: MapReleaseClaim,
    pub(crate) split_proof: Option<SplitZipProof>,
}

#[derive(Clone)]
pub(crate) struct DownloadInspection {
    pub(crate) file_name: String,
    pub(crate) maps: Option<Vec<ImportedLevelSet>>,
}

#[derive(Default)]
pub(crate) struct Downloads(Mutex<HashMap<Uuid, Receipt>>);

impl Downloads {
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
        self.record_with_map_release(id, path, fingerprint, source, inspection, None)
    }

    pub(crate) fn record_with_map_release(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: Fingerprint,
        source: Source,
        inspection: DownloadInspection,
        map_release: Option<MapReleaseReceipt>,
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
                map_release: map_release.map(Arc::new),
                issued: Instant::now(),
            },
        );
        Ok(())
    }

    pub(crate) fn verify(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: &Fingerprint,
        source: &Source,
        required: bool,
    ) -> Result<Option<String>, String> {
        Ok(self
            .verify_inspection(id, path, fingerprint, source, required)?
            .map(|result| result.file_name))
    }

    pub(crate) fn verify_inspection(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: &Fingerprint,
        source: &Source,
        required: bool,
    ) -> Result<Option<DownloadInspection>, String> {
        Ok(self
            .verify_with_map_release(id, path, fingerprint, source, required)?
            .map(|(inspection, _)| inspection))
    }

    pub(crate) fn verify_with_map_release(
        &self,
        id: Uuid,
        path: &Path,
        fingerprint: &Fingerprint,
        source: &Source,
        required: bool,
    ) -> Result<Option<(DownloadInspection, Option<Arc<MapReleaseReceipt>>)>, String> {
        let receipts = self.0.lock().map_err(|_| "lock.poisoned")?;
        let Some(receipt) = receipts.get(&id) else {
            return if required {
                Err("modChanges.targetChanged".into())
            } else {
                Ok(None)
            };
        };
        if expired(receipt)
            || &receipt.source != source
            || &receipt.fingerprint != fingerprint
            || fs::canonicalize(path).ok().as_ref() != Some(&receipt.path)
        {
            return Err("modChanges.payloadChanged".into());
        }
        Ok(Some((
            receipt.inspection.clone(),
            receipt.map_release.clone(),
        )))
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

fn expired(receipt: &Receipt) -> bool {
    receipt.issued.elapsed() >= Duration::from_secs(60 * 60)
}
