//! Associate journal records with visible actions without persisting UI state.
use super::transaction::{Mutation, RecordProgress};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct ItemKey {
    pub(crate) node_id: String,
    pub(super) member_key: Option<String>,
}

impl ItemKey {
    pub(crate) fn new(node_id: &str, member_key: Option<&str>) -> Self {
        Self {
            node_id: node_id.into(),
            member_key: member_key.map(str::to_owned),
        }
    }
}

#[derive(Debug)]
pub(super) struct OwnedMutation {
    pub mutation: Mutation,
    pub items: BTreeSet<ItemKey>,
}

impl OwnedMutation {
    pub(super) fn new(mutation: Mutation, items: impl IntoIterator<Item = ItemKey>) -> Self {
        Self {
            mutation,
            items: items.into_iter().collect(),
        }
    }

    pub(super) fn for_node(mutation: Mutation, node_id: &str) -> Self {
        Self::new(mutation, [ItemKey::new(node_id, None)])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Applying,
    Processed,
    Applied,
    Failed,
    RolledBack,
    NotApplied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ItemProgress {
    #[serde(flatten)]
    pub(crate) key: ItemKey,
    pub(crate) stage: Stage,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ChangeApplicationProgress {
    plan_id: String,
    pub(crate) items: Vec<ItemProgress>,
}

impl ChangeApplicationProgress {
    pub(super) fn new(plan_id: &str) -> Self {
        Self {
            plan_id: plan_id.into(),
            items: Vec::new(),
        }
    }

    pub(super) fn retain_terminal(&mut self, update: &Self) {
        // Each touched key advances to exactly one terminal stage. Applying and
        // processed packets are provisional and can arrive after the command.
        self.items.extend(
            update
                .items
                .iter()
                .filter(|item| {
                    matches!(
                        item.stage,
                        Stage::Applied | Stage::Failed | Stage::RolledBack | Stage::NotApplied
                    )
                })
                .cloned(),
        );
    }
}

#[derive(Serialize)]
pub(crate) struct ChangeApplicationOutcome {
    #[serde(flatten)]
    pub result: crate::models::OperationResult,
    pub replan_available: bool,
    pub progress: ChangeApplicationProgress,
}

pub(crate) struct Recorder<'a, F> {
    plan_id: &'a str,
    report: F,
    records: Vec<BTreeSet<ItemKey>>,
    remaining: BTreeMap<ItemKey, usize>,
    touched: BTreeSet<ItemKey>,
    failed_record: Option<usize>,
}

impl<'a, F: FnMut(ChangeApplicationProgress)> Recorder<'a, F> {
    pub(crate) fn new(
        plan_id: &'a str,
        visible: impl IntoIterator<Item = ItemKey>,
        mut records: Vec<BTreeSet<ItemKey>>,
        report: F,
    ) -> Self {
        let visible = visible.into_iter().collect::<BTreeSet<_>>();
        let mut remaining = BTreeMap::new();
        for items in &mut records {
            items.retain(|key| visible.contains(key));
            for key in items.iter() {
                *remaining.entry(key.clone()).or_default() += 1;
            }
        }
        Self {
            plan_id,
            report,
            records,
            remaining,
            touched: BTreeSet::new(),
            failed_record: None,
        }
    }

    pub(crate) fn observe(&mut self, event: RecordProgress) {
        match event {
            RecordProgress::Applying(index) => {
                let keys = self.records[index]
                    .iter()
                    .filter(|key| self.touched.insert((*key).clone()))
                    .cloned()
                    .collect();
                self.emit(Stage::Applying, keys);
            }
            RecordProgress::Processed(index) => {
                let keys = self.records[index]
                    .iter()
                    .filter(|key| {
                        let remaining = self.remaining.get_mut(*key).expect("indexed record owner");
                        *remaining -= 1;
                        *remaining == 0
                    })
                    .cloned()
                    .collect();
                self.emit(Stage::Processed, keys);
            }
            RecordProgress::Failed(index) => self.failed_record = Some(index),
            RecordProgress::Finalizing => (),
            RecordProgress::Committed => self.finish(Stage::Applied),
        }
    }

    pub(crate) fn failed(&mut self, rollback_confirmed: bool) {
        if let Some(index) = self.failed_record.take() {
            let failed: Vec<_> = self.records[index].iter().cloned().collect();
            for key in &failed {
                self.touched.remove(key);
            }
            self.emit(Stage::Failed, failed);
        }
        self.finish(if rollback_confirmed {
            Stage::RolledBack
        } else {
            Stage::NotApplied
        });
    }

    fn finish(&mut self, stage: Stage) {
        let keys = std::mem::take(&mut self.touched).into_iter().collect();
        self.emit(stage, keys);
    }

    fn emit(&mut self, stage: Stage, keys: Vec<ItemKey>) {
        if !keys.is_empty() {
            (self.report)(ChangeApplicationProgress {
                plan_id: self.plan_id.into(),
                items: keys
                    .into_iter()
                    .map(|key| ItemProgress { key, stage })
                    .collect(),
            });
        }
    }
}
