//! A verified explicit map import can replace a unique loose DLL, not its package.
use super::super::*;
use crate::mod_changes::{
    evaluate::{matches, scoped_relations, targets},
    inventory::RetiredModCopy,
    map_file_conflicts::filename_paths,
};
use crate::models::RelationKind;
use std::cmp::Ordering;

pub(in super::super) struct MapRetirement<'a> {
    pub map: usize,
    pub previous: usize,
    map_candidate: &'a str,
    provider: usize,
    provider_candidate: &'a str,
    incoming: &'a ProvidedPlugin,
    old_plugin: &'a ProvidedPlugin,
    pub copy: RetiredModCopy,
}

pub(in super::super) fn collect<'a>(builder: &Builder<'a>) -> Vec<MapRetirement<'a>> {
    let session = builder.session;
    let Some(batch) = session
        .map_payload
        .as_ref()
        .and_then(|payload| payload.explicit.as_ref())
    else {
        return Vec::new();
    };
    let original = &session.trusted.inventory;
    let roots = &session.request.roots;
    let mut result = Vec::new();
    let claims = std::cell::OnceCell::new();
    for root in roots
        .iter()
        .filter(|root| root.enabled && batch.node_ids.contains(&root.node_id))
    {
        let owner = session.trusted.files[&root.node_id]
            .summary
            .bundle_parent_node_id
            .as_ref()
            .unwrap_or(&root.node_id);
        let Some(map_candidate) = roots
            .iter()
            .find(|map| &map.node_id == owner && map.enabled && batch.node_ids.contains(owner))
            .and_then(|map| map.candidate_id.as_deref())
        else {
            continue;
        };
        let Some(map) = original
            .nodes
            .iter()
            .position(|node| node.id == *owner && node.kind == NodeKind::Map)
        else {
            continue;
        };
        let Some((provider, node)) = original
            .nodes
            .iter()
            .enumerate()
            .find(|(_, node)| node.id == root.node_id)
        else {
            continue;
        };
        let Some(candidate) = node.candidates.iter().find(|candidate| {
            Some(&candidate.id) == root.candidate_id.as_ref() && !candidate.verification_pending
        }) else {
            continue;
        };
        let Some(paths) = batch.member_files.get(&candidate.id) else {
            continue;
        };
        for incoming in candidate.provides.iter().filter(|plugin| {
            plugin.enabled
                && !plugin.guid.trim().is_empty()
                && !same_guid(&plugin.guid, mods::plugin_target::DIYLEVEL_GUID)
        }) {
            let Some(destination) = incoming.member_key.as_ref().and_then(|key| paths.get(key))
            else {
                continue;
            };
            let copies = targets(original, &incoming.guid, false);
            let &[(previous, old_plugin)] = copies.as_slice() else {
                continue;
            };
            let old = &original.nodes[previous];
            let files = &session.trusted.files[&old.id];
            let [member] = files.summary.members.as_slice() else {
                continue;
            };
            if old.kind != NodeKind::Mod
                || old.is_registered_map_plugin()
                || !old.mutable
                || !old.enabled
                || !old_plugin.enabled
                || !member.enabled
                || old_plugin.member_key.as_ref() != Some(&member.key)
                || !files.manifests.is_empty()
                || files.summary.package_id.is_some()
                || files.map_path.is_some()
                || files.summary.bundle_parent_node_id.is_some()
                || session
                    .trusted
                    .declared_bundle_switch_members
                    .contains_key(&old.id)
                || !within(&member.dll_file, mods::file_state::PLUGINS_DIR)
                || Path::new(&member.dll_file)
                    .ancestors()
                    .skip(1)
                    .any(is_map_tree_path)
                || path_key(Path::new(&member.dll_file))
                    == path_key(Path::new(&mods::canonical_dll_name(destination)))
                || session.request.repair_dependencies_of.as_ref() == Some(&old.id)
                || roots.iter().any(|root| root.node_id == old.id)
                || builder
                    .records
                    .portable_claims(&member.dll_file)
                    .next()
                    .is_some()
            {
                continue;
            }
            let Some((registry, resources)) = claims.get_or_init(|| {
                Some((
                    builder.registered_map_plugins().ok()?,
                    crate::level_sets::map_resources::MapResources::read(&builder.roots).ok()?,
                ))
            }) else {
                continue;
            };
            let Ok((relative, fingerprint, identity)) = builder.prove_guid_retirement(
                owner,
                &old.id,
                &member.dll_file,
                Some(incoming),
                registry,
                resources,
            ) else {
                continue;
            };
            if mods::canonical_dll_name(&relative) != relative {
                continue;
            }
            let target = game(&relative);
            let Ok(path) = target.resolve(&builder.roots) else {
                continue;
            };
            let details = mods::read_dll_details(&path, &relative);
            let Some(version) = details.version else {
                continue;
            };
            // Compare actual DLL version components, not the Release/tag ordering.
            if old_plugin.version.as_ref() != Some(&version)
                || details
                    .guid
                    .as_deref()
                    .is_none_or(|guid| !same_guid(guid, &incoming.guid))
                || !incoming.version.as_deref().is_some_and(|new| {
                    matches!(
                        mods::compare_mod_versions(new, &version),
                        Some(Ordering::Equal | Ordering::Greater)
                    )
                })
                || Fingerprint::capture(&path).ok().as_ref() != Some(&fingerprint)
                || FileIdentity::capture(&path).ok().flatten().as_ref() != Some(&identity)
            {
                continue;
            }
            let retirement = MapRetirement {
                map,
                previous,
                map_candidate,
                provider,
                provider_candidate: &candidate.id,
                incoming,
                old_plugin,
                copy: RetiredModCopy {
                    member_key: member.key.clone(),
                    label: files.summary.label.clone(),
                    version,
                    dll_file: relative,
                    recycle: true,
                    previous_owner: Some(old.id.clone()),
                    fingerprint,
                    identities: vec![(target, identity)],
                    resource_files: Vec::new(),
                    resources: BTreeMap::new(),
                    manifest_id: None,
                    manifest_fingerprint: None,
                    trim_manifest: false,
                },
            };
            if !retirement.has_dependents(session, original) {
                result.push(retirement);
            }
        }
    }
    result
}

impl MapRetirement<'_> {
    pub(in super::super) fn selected(
        &self,
        session: &PlanSession,
        inventory: &Inventory,
        final_levels: Option<&str>,
    ) -> bool {
        let selected = |index: usize, id: &str| {
            let node = &inventory.nodes[index];
            node.current
                .as_ref()
                .filter(|candidate| node.enabled && candidate.id == id)
        };
        let Some(map) = selected(self.map, self.map_candidate) else {
            return false;
        };
        // An internal member's scoped location must not change in a root migration.
        if self.provider == self.map
            && !final_levels
                .zip(map.map_identity.as_ref().and_then(|identity| {
                    identity
                        .member_key
                        .as_deref()?
                        .rsplit_once('/')
                        .map(|(parent, _)| parent)
                }))
                .is_some_and(|(levels, parent)| inventory::key(levels) == inventory::key(parent))
        {
            return false;
        }
        selected(self.provider, self.provider_candidate)
            .is_some_and(|candidate| candidate.provides.contains(self.incoming))
            && targets(inventory, &self.incoming.guid, false)
                .into_iter()
                .filter(|(index, _)| *index != self.previous)
                .eq([(self.provider, self.incoming)])
            && !self.has_dependents(session, inventory)
    }

    fn has_dependents(&self, session: &PlanSession, inventory: &Inventory) -> bool {
        let owner = &inventory.nodes[self.map].id;
        let path = path_key(Path::new(&self.copy.dll_file));
        inventory.nodes.iter().enumerate().any(|(index, node)| {
            if index == self.previous {
                return false;
            }
            let same_map = index == self.map
                || session.trusted.files.get(&node.id).is_some_and(|files| {
                    files.summary.bundle_parent_node_id.as_ref() == Some(owner)
                });
            // Refuse ambiguous alternatives, and never rely on disabling an outside dependent.
            scoped_relations(node, false).any(|owned| {
                let rule = &owned.relation;
                rule.kind == RelationKind::Requires
                    && !rule.optional
                    && if rule.filename.is_some() {
                        filename_paths(rule).is_ok_and(|paths| {
                            paths
                                .iter()
                                .any(|candidate| path_key(Path::new(candidate)) == path)
                        })
                    } else {
                        !same_map
                            && rule.map_id.is_none()
                            && same_guid(&rule.guid, &self.incoming.guid)
                            && (matches(rule, self.old_plugin) != Some(false)
                                || matches(rule, self.incoming) != Some(false))
                    }
            })
        })
    }
}
