use super::claims::selected_release;
use super::manifest_replacement::{overlaps_claim, recorded_endpoints};
use super::*;
use crate::mod_changes::mutations::records::RecordStamp;
use crate::mod_changes::progress::ManifestConflict;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HistoricalManifest {
    pub owner: String,
    pub stamp: RecordStamp,
    pub evidence: ManifestConflict,
    pub vacant_paths: Vec<String>,
    pub target: String,
}

impl Builder<'_> {
    pub(super) fn historical_conflicts(
        &self,
        solved: &Inventory,
        blocked: bool,
    ) -> Result<BTreeMap<String, HistoricalManifest>, String> {
        let mut conflicts = BTreeMap::new();
        for (node, payload) in solved
            .nodes
            .iter()
            .filter_map(|node| selected_release(self.session, node))
        {
            let Some(incoming) = payload.manifest.as_ref() else {
                continue;
            };
            if node.kind != NodeKind::Mod
                || payload.candidate.verification_pending
                || (payload.downloaded && payload.release_files.is_none())
            {
                continue;
            }
            let id = &incoming.repository_id;
            if !blocked && !node.id.starts_with("preview:") {
                continue;
            }
            let prior = self.records.exact_orphan(id, self.session);
            let old_paths = prior.into_iter().flat_map(|record| &record.manifest.files);
            let target_key = |path: &str| inventory::key(&mods::canonical_dll_name(path));
            let targets: BTreeMap<_, _> = payload
                .files
                .iter()
                .chain(old_paths)
                .map(|path| (target_key(path), path.as_str()))
                .collect();
            for record in self.records.iter() {
                let record_id = &record.manifest.repository_id;
                let Some(target) = record
                    .manifest
                    .files
                    .iter()
                    .find_map(|path| targets.get(&target_key(path)))
                    .copied()
                else {
                    continue;
                };
                // A bound record on a fresh install still needs the normal source-switch proof.
                if record_id.eq_ignore_ascii_case(id)
                    || (prior.is_none() && record.manifest.repository_binding.is_some())
                    || record.relative != records::install_record_path(record_id).relative
                    || self.records.unique_record(record_id).is_none()
                {
                    continue;
                }
                if record
                    .manifest
                    .repository_id
                    .eq_ignore_ascii_case(crate::bepinex::install::BEPINEX_MANIFEST_ID)
                    || self
                        .session
                        .trusted
                        .config
                        .map_repositories
                        .iter()
                        .any(|map| map.id.eq_ignore_ascii_case(&record.manifest.repository_id))
                    || self.session.trusted.files.values().any(|files| {
                        files.manifests.iter().any(|installed| {
                            installed
                                .repository_id
                                .eq_ignore_ascii_case(&record.manifest.repository_id)
                        })
                    })
                    || conflicts.contains_key(&record.relative)
                {
                    continue;
                }
                let Ok(endpoints) =
                    recorded_endpoints(&self.roots, &node.id, &record.manifest.files)
                else {
                    continue;
                };
                let registry = self
                    .registered_map_plugins()
                    .map_err(|_| InstallBlock::MapRecordsUnreadable.report(&node.id, target))?;
                if endpoints.iter().any(|endpoint| {
                    !endpoint.missing
                        || !within(&endpoint.relative, mods::file_state::PLUGINS_DIR)
                        || self
                            .protected_maps
                            .iter()
                            .any(|path| overlaps_claim(path, &endpoint.relative))
                        || registry
                            .iter()
                            .any(|entry| overlaps_claim(&entry.dll, &endpoint.relative))
                }) {
                    continue;
                }
                let stamp = record.exact_stamp(&self.roots, &node.id)?;
                let proof = serde_json::to_vec(&(
                    &self.roots,
                    &self.session.trusted.replan_scope,
                    &node.id,
                    &payload.candidate.id,
                    &payload.stage_fingerprint,
                    &record.relative,
                    target,
                    &stamp,
                ))
                .map_err(|_| "modChanges.targetChanged")?;
                let evidence = ManifestConflict {
                    manifest_path: crate::display_path::display_path(
                        &self.roots.data_root.join(&record.relative),
                    ),
                    recorded_paths: record.manifest.files.clone(),
                    fingerprint: format!("{:x}", Sha256::digest(proof)),
                };
                conflicts.insert(
                    record.relative.clone(),
                    HistoricalManifest {
                        owner: node.id.clone(),
                        stamp,
                        evidence,
                        target: target.into(),
                        vacant_paths: endpoints
                            .into_iter()
                            .map(|endpoint| endpoint.relative)
                            .collect(),
                    },
                );
            }
        }
        Ok(conflicts)
    }
}
