//! Check verified loose-file replacements inside the branch that selected them.
use super::claims::ReleaseTargetError;
use super::loose_files::{companion_enabled, exact_replacement, keeps_provider};
use super::*;

pub(super) mod map_retirements;

pub(in crate::mod_changes) struct LooseReleaseSearch<'a> {
    session: &'a PlanSession,
    roots: TransactionRoots,
    by_owner: BTreeMap<usize, BTreeMap<String, Vec<Provider>>>,
    companion_defaults: Vec<(usize, String, String, bool)>,
    map_retirements: Vec<map_retirements::MapRetirement<'a>>,
    accepted_claims: Option<ReleaseTargetClaims>,
    rejection: Option<String>,
}

struct Provider {
    index: usize,
    kind: ProviderKind,
}

enum ProviderKind {
    Loose(String),
    Retire(BTreeSet<String>),
}

impl<'a> LooseReleaseSearch<'a> {
    pub fn new(state: &AppState, session: &'a PlanSession) -> Result<Self, String> {
        let mut search = Self {
            session,
            roots: transaction_roots(state, session)?,
            by_owner: BTreeMap::new(),
            companion_defaults: Vec::new(),
            map_retirements: Vec::new(),
            accepted_claims: None,
            rejection: None,
        };
        search.collect_providers(state)?;
        Ok(search)
    }

    fn collect_providers(&mut self, state: &AppState) -> Result<(), String> {
        let session = self.session;
        let nodes = &session.trusted.inventory.nodes;
        let loose_nodes = nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                node.id
                    .strip_prefix("dll:")
                    .filter(|_| session.trusted.toggle_unbound_nodes.contains(&node.id))
                    .map(|key| (key, index))
            })
            .collect::<BTreeMap<_, _>>();
        let payloads = session
            .verified_payloads
            .iter()
            .map(|((node, _), payload)| (node, payload))
            .chain(&session.payloads)
            .filter(|(_, payload)| payload.release_files.is_some() && !payload.candidate.raw);
        let mut builder = None;
        let registry = std::cell::OnceCell::new();
        for (id, payload) in payloads {
            let Some((owner, old)) = nodes.iter().enumerate().find(|(_, node)| &node.id == id)
            else {
                continue;
            };
            let candidate = &payload.candidate;
            if !exact_replacement(old, candidate, payload, old) {
                continue;
            }
            let same_source = session
                .trusted
                .duplicate_releases
                .source_switch(id, &candidate.id)
                .is_none();
            let scope = std::cell::OnceCell::new();
            for source in &payload.files {
                let dll = mods::canonical_dll_name(source);
                let key = inventory::key(&dll);
                let index = loose_nodes.get(key.as_str()).copied();
                if index.is_none() {
                    if !same_source || payload.member_roles.get(&key) != Some(&DllRole::Dependency)
                    {
                        continue;
                    }
                    let alternate = if companion_enabled(source) {
                        mods::disabled_dll_file(&dll)
                    } else {
                        dll.clone()
                    };
                    if !self.roots.game_root.join(alternate).is_file() {
                        continue;
                    }
                }
                let builder = match &builder {
                    Some(builder) => builder,
                    None => builder.insert(Builder::indexed(
                        session,
                        self.roots.clone(),
                        installed_map_roots(session)?,
                    )?),
                };
                let Ok(scope) = scope.get_or_init(|| builder.package_scope(id, payload)) else {
                    break;
                };
                let Some(incoming) = candidate
                    .provides
                    .iter()
                    .find(|p| p.member_key.as_deref() == Some(&key))
                else {
                    continue;
                };
                let Ok(Some((physical, before))) = builder.live_endpoint(&dll, true) else {
                    continue;
                };
                let Ok(replacement) =
                    scope.file_replacement(payload, source, &key, &physical, &before, false)
                else {
                    continue;
                };
                if index.is_none()
                    && (replacement != FileReplacement::IdenticalCompanion
                        || builder.ownership.contains_key(&key))
                {
                    continue;
                }
                let companion = replacement.is_companion();
                if companion
                    && builder
                        .verify_companion(id, scope, payload, source, &physical, true)
                        .is_err()
                {
                    continue;
                }
                let allowed = if let Some(index) = index {
                    if !builder
                        .loose_owner(id, payload, Some(incoming), &key, &physical, replacement)
                        .is_ok_and(|loose| loose.id == nodes[index].id)
                    {
                        continue;
                    }
                    Some(AllowedClaim::Scanned(&nodes[index].id))
                } else {
                    None
                };
                let Ok(registered) = registry.get_or_init(|| builder.registered_map_plugins())
                else {
                    continue;
                };
                if builder
                    .ensure_loose_path_unclaimed(
                        &physical,
                        (!companion).then_some(scope.directory),
                        registered,
                        allowed,
                        false,
                        None,
                    )
                    .is_err()
                {
                    continue;
                }
                // Keep the physical state even when the companion is indexed as a loose node.
                let enabled = companion_enabled(&physical);
                if same_source
                    && replacement == FileReplacement::IdenticalCompanion
                    && incoming.enabled != enabled
                {
                    self.companion_defaults.push((
                        owner,
                        candidate.id.clone(),
                        key.clone(),
                        enabled,
                    ));
                }
                let Some(index) = index else {
                    continue;
                };
                let providers = self
                    .by_owner
                    .entry(owner)
                    .or_default()
                    .entry(candidate.id.clone())
                    .or_default();
                if !providers.iter().any(|provider| provider.index == index) {
                    providers.push(Provider {
                        index,
                        kind: ProviderKind::Loose(key),
                    });
                }
            }
        }
        let mut seen = BTreeSet::new();
        for (id, payload) in session
            .verified_payloads
            .iter()
            .map(|((id, _), payload)| (id, payload))
            .chain(&session.payloads)
        {
            let Some((owner, old)) = nodes.iter().enumerate().find(|(_, node)| node.id == *id)
            else {
                continue;
            };
            if !seen.insert((owner, &payload.candidate.id))
                || old.kind != NodeKind::Mod
                || payload.candidate.verification_pending
                || old
                    .current
                    .as_ref()
                    .is_some_and(|current| current.id == payload.candidate.id)
            {
                continue;
            }
            let builder = match &builder {
                Some(builder) => builder,
                None => builder.insert(Builder::indexed(
                    session,
                    self.roots.clone(),
                    installed_map_roots(session)?,
                )?),
            };
            if let Ok(copies) =
                builder.guid_retirements(old, payload, None, None, true, |_, _| true)
            {
                let providers = self
                    .by_owner
                    .entry(owner)
                    .or_default()
                    .entry(payload.candidate.id.clone())
                    .or_default();
                let mut retired = BTreeMap::<usize, BTreeSet<String>>::new();
                for (index, copy) in copies {
                    retired.entry(index).or_default().insert(copy.member_key);
                }
                providers.extend(retired.into_iter().map(|(index, keys)| Provider {
                    index,
                    kind: ProviderKind::Retire(keys),
                }));
            }
        }
        if session
            .map_payload
            .as_ref()
            .and_then(|payload| payload.explicit.as_ref())
            .is_some_and(|batch| batch.member_files.values().any(|paths| !paths.is_empty()))
        {
            let builder = match &builder {
                Some(builder) => builder,
                None => builder.insert(Builder::indexed(
                    session,
                    self.roots.clone(),
                    installed_map_roots(session)?,
                )?),
            };
            self.map_retirements = map_retirements::collect(builder);
        }
        if registry.get().is_some_and(Result::is_err) {
            // A failed read can change which branch the solver chooses, even
            // before it encounters a conflict in an otherwise valid solution.
            // Recheck the inventory before requesting any alternate downloads.
            crate::mod_changes::preparation::ensure_fresh(state, &session.trusted.revision)?;
        }
        Ok(())
    }

    pub fn project_companion_defaults(&self, input: &mut std::borrow::Cow<'_, Inventory>) {
        // Preserve the physical state as a candidate default, before explicit roots
        // and filename relationships are evaluated. Only the final claim authorizes registration.
        for (owner, id, key, enabled) in &self.companion_defaults {
            if let Some(member) = input.to_mut().nodes[*owner]
                .candidates
                .iter_mut()
                .find(|candidate| candidate.id == *id)
                .and_then(|candidate| {
                    candidate
                        .provides
                        .iter_mut()
                        .find(|member| member.member_key.as_ref() == Some(key))
                })
            {
                member.enabled = *enabled;
            }
        }
    }

    fn claims(&self, solved: &Inventory) -> Result<ReleaseTargetClaims, ReleaseTargetError> {
        // An earlier asset may be verified before DIYLevel has an actual DLL
        // path. Neither a search branch nor the final plan can guess its roots.
        if solved.nodes.iter().any(|node| {
            node.current
                .as_ref()
                .is_some_and(|candidate| candidate.verification_pending)
        }) {
            return Ok(ReleaseTargetClaims::default());
        }
        ReleaseTargetClaims::collect(self.session, self.roots.clone(), solved)
    }

    pub(in crate::mod_changes) fn file_blocker(
        &self,
        solved: &Inventory,
    ) -> Result<Option<Diagnostic>, String> {
        use crate::mod_changes::{evaluate, file_relations, map_file_conflicts};
        if !solved
            .nodes
            .iter()
            .flat_map(|node| node.current.iter())
            .flat_map(|candidate| &candidate.relations)
            .any(|owned| owned.relation.filename.is_some())
        {
            return Ok(None);
        }
        let mut rows = evaluate(solved);
        let removals = map_file_conflicts::collect(self.session, solved)?;
        Ok(
            file_relations::planned_evaluations(self.session, solved, &mut rows, &removals)
                .into_iter()
                .min_by_key(|blocker| blocker.incomplete),
        )
    }

    pub fn accept(&mut self, solved: &Inventory) -> Result<bool, String> {
        match self.claims(solved) {
            Ok(claims) => {
                self.accepted_claims = Some(claims);
                Ok(true)
            }
            Err(ReleaseTargetError::ForeignManifest { owner, message })
                if !self
                    .session
                    .request
                    .roots
                    .iter()
                    .any(|root| root.node_id == owner) =>
            {
                self.rejection.get_or_insert(message);
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn finish(
        self,
        state: &AppState,
        solved: Option<&Inventory>,
    ) -> Result<ReleaseTargetClaims, String> {
        if self.rejection.is_some() {
            // Before proceeding with a different plan or a different download,
            // distinguish a stable conflict from a stale game/manifest snapshot.
            crate::mod_changes::preparation::ensure_fresh(state, &self.session.trusted.revision)?;
            crate::mod_changes::preparation::verify_fingerprints(
                &self.session.payload_fingerprints,
            )?;
        }
        if let Some(claims) = self.accepted_claims {
            return Ok(claims);
        }
        match solved {
            Some(inventory) => self.claims(inventory).map_err(Into::into),
            None => self
                .rejection
                .map_or_else(|| Ok(ReleaseTargetClaims::default()), Err),
        }
    }

    pub fn project(
        &self,
        inventory: &mut Inventory,
        original: &Inventory,
        projected: &mut BTreeSet<usize>,
    ) {
        if self.by_owner.is_empty() && self.map_retirements.is_empty() {
            return;
        }
        // A later branch can turn the selected owner off or restore its old
        // candidate. Recompute the projection before checking relations again.
        for index in std::mem::take(projected) {
            inventory.nodes[index].clone_from(&original.nodes[index]);
        }
        let final_levels = final_package(inventory)
            .ok()
            .flatten()
            .map(|root| format!("{root}/levels"));
        let mut retired = BTreeMap::<usize, BTreeSet<String>>::new();
        for (&owner, releases) in &self.by_owner {
            let node = &inventory.nodes[owner];
            let Some(providers) = node.current.as_ref().and_then(|c| releases.get(&c.id)) else {
                continue;
            };
            for provider in providers {
                let loose = &inventory.nodes[provider.index];
                if loose != &original.nodes[provider.index] {
                    continue;
                }
                let outside_levels = |key: &str| {
                    final_levels
                        .as_ref()
                        .is_none_or(|levels| !within(key, levels))
                };
                match &provider.kind {
                    ProviderKind::Loose(key)
                        if outside_levels(key) && keeps_provider(node, key, loose) =>
                    {
                        projected.insert(provider.index);
                    }
                    ProviderKind::Retire(keys) if keys.iter().all(|key| outside_levels(key)) => {
                        retired
                            .entry(provider.index)
                            .or_default()
                            .extend(keys.iter().cloned());
                    }
                    _ => {}
                }
            }
        }
        for claim in &self.map_retirements {
            let index = claim.previous;
            if inventory.nodes[index] == original.nodes[index]
                && !retired.contains_key(&index)
                && final_levels
                    .as_ref()
                    .is_none_or(|levels| !within(&claim.copy.dll_file, levels))
                && claim.selected(self.session, inventory, final_levels.as_deref())
            {
                projected.insert(index);
            }
        }
        for &index in projected.iter() {
            let loose = &mut inventory.nodes[index];
            loose.current = None;
            loose.enabled = false;
        }
        for (index, keys) in retired {
            let node = &mut inventory.nodes[index];
            let Some(current) = &mut node.current else {
                continue;
            };
            current.provides.retain(|member| {
                member
                    .member_key
                    .as_ref()
                    .is_none_or(|key| !keys.contains(key))
            });
            current.relations.retain(|relation| {
                relation
                    .owner_member_key
                    .as_ref()
                    .is_none_or(|key| !keys.contains(key))
            });
            if current.provides.is_empty() {
                node.current = None;
                node.enabled = false;
            } else {
                node.enabled &= current.provides.iter().any(|member| member.enabled);
            }
            projected.insert(index);
        }
    }
}
