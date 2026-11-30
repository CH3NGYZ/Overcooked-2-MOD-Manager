use crate::mod_changes::{
    application_progress::{ChangeApplicationProgress, ItemKey, Recorder, Stage},
    progress::{ChangePreparationProgress, ItemStage, PreparationItem},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

pub(super) const BACKUP: &str = "backup";
pub(super) const DOWNLOAD: &str = "download";
pub(super) const PREPARE: &str = "prepare";
pub(super) const REMOVE: &str = "remove";
pub(super) const INSTALL: &str = "install";
pub(super) const SAVES: &str = "saves";
pub(super) const LEVELS: &str = "levels";
pub(super) const FINALIZE: &str = "finalize";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Unit {
    Bytes,
    Items,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct Amount {
    pub(super) completed: u64,
    pub(super) total: u64,
    pub(super) unit: Unit,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct RepairProgress {
    pub(super) steps: BTreeMap<String, Stage>,
    pub(super) amounts: BTreeMap<String, Amount>,
    packages: Vec<PreparationItem>,
    activity: Option<Activity>,
}

#[derive(Clone, Copy, Serialize)]
struct Activity {
    step: &'static str,
    phase: &'static str,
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
            if stage != Stage::Applying && snapshot.activity.is_some_and(|value| value.step == name)
            {
                snapshot.activity = None;
            }
        });
    }

    pub(super) fn phase(&self, step: &'static str, phase: &'static str) {
        self.update(|snapshot| {
            snapshot.steps.insert(step.into(), Stage::Applying);
            snapshot.activity = Some(Activity { step, phase });
        });
    }

    pub(super) fn amount(&self, name: &str, completed: u64, total: u64, unit: Unit) {
        self.update(|snapshot| {
            snapshot.amounts.insert(
                name.into(),
                Amount {
                    completed,
                    total,
                    unit,
                },
            );
        });
    }

    pub(super) fn preparation(&self, progress: ChangePreparationProgress) {
        if !progress.items.is_empty() {
            let total = progress.items.len() as u64;
            let completed = progress
                .items
                .iter()
                .filter(|item| item.stage == ItemStage::Ready)
                .count() as u64;
            self.update(|snapshot| {
                snapshot.packages = progress.items;
                snapshot.amounts.insert(
                    DOWNLOAD.into(),
                    Amount {
                        completed,
                        total,
                        unit: Unit::Items,
                    },
                );
            });
        }
    }

    pub(super) fn record_totals(&self, records: &[BTreeSet<ItemKey>]) {
        self.update(|snapshot| {
            for key in records.iter().flatten() {
                snapshot
                    .amounts
                    .entry(key.node_id.clone())
                    .or_insert(Amount {
                        completed: 0,
                        total: 0,
                        unit: Unit::Items,
                    })
                    .total += 1;
            }
        });
    }

    pub(super) fn processed_record(&self, items: &BTreeSet<ItemKey>) {
        self.update(|snapshot| {
            for key in items {
                if let Some(amount) = snapshot.amounts.get_mut(&key.node_id) {
                    amount.completed += 1;
                }
            }
        });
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

    pub(super) fn failed(
        &self,
        recorder: &mut Recorder<'_, impl FnMut(ChangeApplicationProgress)>,
        rollback_confirmed: bool,
    ) {
        if rollback_confirmed {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            for step in [REMOVE, INSTALL, SAVES, LEVELS] {
                if let Some(amount) = snapshot.amounts.get_mut(step) {
                    amount.completed = 0;
                }
            }
        }
        recorder.failed(rollback_confirmed);
    }

    pub(super) fn finish(&self, ok: bool) -> RepairProgress {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        snapshot.activity = None;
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
