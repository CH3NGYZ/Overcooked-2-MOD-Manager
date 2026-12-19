//! A plan's proofs authorize only the selected Release, never a switch or a
//! different candidate on its temporarily consolidated node.
use super::{Inventory, MULTIPLE_INSTALLED_COPIES, ProvidedPlugin, RetiredModCopy};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(in crate::mod_changes) struct DuplicateReleases {
    pub(in crate::mod_changes) upgrades: BTreeMap<String, DuplicateReleaseUpgrade>,
    pub(in crate::mod_changes) blocked: Vec<ProvidedPlugin>,
}

#[derive(Clone)]
pub(in crate::mod_changes) struct DuplicateReleaseUpgrade {
    pub(in crate::mod_changes) candidate_ids: BTreeSet<String>,
    pub(in crate::mod_changes) copies: Vec<RetiredModCopy>,
    pub(in crate::mod_changes) source_switch: Option<RetiredModCopy>,
    pub(in crate::mod_changes) guid_zip: bool,
}

impl DuplicateReleases {
    fn upgrade_for(&self, node_id: &str, candidate_id: &str) -> Option<&DuplicateReleaseUpgrade> {
        self.upgrades
            .get(node_id)
            .filter(|upgrade| upgrade.candidate_ids.contains(candidate_id))
    }

    pub(in crate::mod_changes) fn guid_zip(&self, node_id: &str, candidate_id: &str) -> bool {
        self.upgrade_for(node_id, candidate_id)
            .is_some_and(|upgrade| upgrade.guid_zip)
    }

    pub(in crate::mod_changes) fn copies_for(
        &self,
        node_id: &str,
        candidate_id: &str,
    ) -> Option<&[RetiredModCopy]> {
        self.upgrade_for(node_id, candidate_id)
            .filter(|upgrade| upgrade.source_switch.is_none())
            .map(|upgrade| upgrade.copies.as_slice())
    }

    pub(in crate::mod_changes) fn source_switch(
        &self,
        node_id: &str,
        candidate_id: &str,
    ) -> Option<&RetiredModCopy> {
        self.upgrade_for(node_id, candidate_id)?
            .source_switch
            .as_ref()
    }

    pub(in crate::mod_changes) fn unrecorded_source_switch(
        &self,
        node_id: &str,
        candidate_id: &str,
    ) -> Option<&RetiredModCopy> {
        self.source_switch(node_id, candidate_id)
            .filter(|copy| copy.manifest_id.is_none())
    }

    pub(in crate::mod_changes) fn selected(
        &self,
        original: &Inventory,
        solved: &Inventory,
    ) -> Result<BTreeMap<String, Vec<RetiredModCopy>>, String> {
        let mut selected = BTreeMap::new();
        for (id, upgrade) in &self.upgrades {
            let before = original.nodes.iter().find(|node| &node.id == id);
            let after = solved.nodes.iter().find(|node| &node.id == id);
            let (Some(before), Some(after)) = (before, after) else {
                return Err("modChanges.targetChanged".into());
            };
            if before.current == after.current
                && (before.enabled == after.enabled || upgrade.source_switch.is_some())
            {
                continue;
            }
            let candidate = after
                .current
                .as_ref()
                .filter(|candidate| after.enabled && upgrade.candidate_ids.contains(&candidate.id))
                .ok_or(MULTIPLE_INSTALLED_COPIES)?;
            if upgrade.source_switch.is_none()
                && (!upgrade.guid_zip || candidate.verification_pending)
            {
                selected.insert(id.clone(), upgrade.copies.clone());
            }
        }
        Ok(selected)
    }
}
