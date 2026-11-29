use crate::mod_changes::{
    application_progress::{ChangeApplicationProgress, Stage},
    progress::{ChangePreparationProgress, PreparationItem},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(super) const BACKUP: &str = "backup";
pub(super) const DOWNLOAD: &str = "download";
pub(super) const REMOVE: &str = "remove";
pub(super) const INSTALL: &str = "install";
pub(super) const SAVES: &str = "saves";
pub(super) const LEVELS: &str = "levels";

#[derive(Clone, Default, Serialize)]
pub(crate) struct RepairProgress {
    pub(super) steps: BTreeMap<String, Stage>,
    packages: Vec<PreparationItem>,
}

#[derive(Clone)]
pub(super) struct Reporter {
    snapshot: Arc<Mutex<RepairProgress>>,
    emit: Arc<dyn Fn(RepairProgress) + Send + Sync>,
}

impl Reporter {
    pub(super) fn new(emit: impl Fn(RepairProgress) + Send + Sync + 'static) -> Self {
        Self {
            snapshot: Arc::default(),
            emit: Arc::new(emit),
        }
    }

    fn update(&self, update: impl FnOnce(&mut RepairProgress)) {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        update(&mut snapshot);
        (self.emit)(snapshot.clone());
    }

    pub(super) fn step(&self, name: &str, stage: Stage) {
        self.update(|snapshot| {
            snapshot.steps.insert(name.into(), stage);
        });
    }

    pub(super) fn preparation(&self, progress: ChangePreparationProgress) {
        if !progress.items.is_empty() {
            self.update(|snapshot| snapshot.packages = progress.items);
        }
    }

    pub(super) fn application(&self, progress: ChangeApplicationProgress) {
        self.update(|snapshot| {
            snapshot.steps.extend(
                progress
                    .items
                    .into_iter()
                    .map(|item| (item.key.node_id, item.stage)),
            );
        });
    }

    pub(super) fn finish(&self, ok: bool) -> RepairProgress {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !ok {
            for stage in snapshot.steps.values_mut() {
                *stage = match *stage {
                    Stage::Applying => Stage::Failed,
                    Stage::Processed => Stage::NotApplied,
                    previous => previous,
                };
            }
        }
        snapshot.clone()
    }
}
