//! Explicit approval for exact existing files replaced by a user-dropped ZIP.
use super::{
    application_progress::OwnedMutation,
    mutations::InstallBlock,
    session::{OverwriteApproval, PlanSession},
    transaction::{
        Fingerprint, Mutation, RootKind, TransactionPath, TransactionRoots, has_single_link,
        verify_frozen_targets,
    },
};
use crate::file_metadata::FileIdentity;
use std::{collections::BTreeMap, fs::File};

pub(super) const APPROVAL_REQUIRED: &str = "modChanges.overwriteApprovalRequired";
const CHANGED: &str = "modChanges.targetChanged";

pub(super) fn check_regular(
    roots: &TransactionRoots,
    target: &TransactionPath,
    owner: &str,
) -> Result<(), String> {
    let path = target.resolve(roots)?;
    let file =
        File::open(path).map_err(|_| InstallBlock::Unreadable.report(owner, &target.relative))?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) || !has_single_link(&file) {
        return Err(InstallBlock::AliasesOrLink.report(owner, &target.relative));
    }
    Ok(())
}

pub(super) fn review(
    session: &PlanSession,
    roots: &TransactionRoots,
    changes: &[OwnedMutation],
) -> Result<Option<OverwriteApproval>, String> {
    let mut staging = session
        .payloads
        .values()
        .filter(|payload| payload.local_drop.is_some())
        .map(|payload| payload.stage_root.as_path())
        .collect::<Vec<_>>();
    if let Some(batch) = session
        .map_payload
        .as_ref()
        .and_then(|payload| payload.explicit.as_ref())
        && batch.is_local_drop()
    {
        staging.push(&batch.stage_root);
    }
    let mut targets = BTreeMap::new();
    if !staging.is_empty() {
        for owned in changes {
            if let Mutation::File(change) = &owned.mutation
                && change.target.root == RootKind::Game
                && matches!(change.expected, Fingerprint::File { .. })
                && change.source.as_ref().is_some_and(|source| {
                    change.expected != source.fingerprint
                        && staging.iter().any(|root| source.path.starts_with(root))
                })
            {
                let identity = target_identity(roots, &change.target.relative)?;
                verify_frozen_targets(roots, [&owned.mutation]).map_err(|_| CHANGED)?;
                targets.insert(change.target.relative.clone(), identity);
            }
        }
    }
    Ok((!targets.is_empty()).then(|| OverwriteApproval {
        token: uuid::Uuid::new_v4().to_string(),
        paths: targets.keys().cloned().collect(),
        targets,
    }))
}

pub(super) fn verify_sources(session: &PlanSession) -> Result<(), String> {
    for (path, expected) in session
        .payloads
        .values()
        .chain(session.verified_payloads.values())
        .filter_map(|payload| payload.local_drop.as_ref())
    {
        verify_source(path, expected)?;
    }
    if let Some(batch) = session
        .map_payload
        .as_ref()
        .and_then(|payload| payload.explicit.as_ref())
        && batch.is_local_drop()
    {
        verify_source(&batch.source_path, &batch.source_fingerprint)?;
    }
    Ok(())
}

fn verify_source(path: &std::path::Path, expected: &Fingerprint) -> Result<(), String> {
    if Fingerprint::capture(path).as_ref() != Ok(expected) {
        return Err(CHANGED.into());
    }
    Ok(())
}

pub(super) fn authorize(
    session: &PlanSession,
    roots: &TransactionRoots,
    token: Option<&str>,
) -> Result<(), String> {
    let Some(offer) = &session.plan.overwrite_approval else {
        return if token.is_none() {
            Ok(())
        } else {
            Err(APPROVAL_REQUIRED.into())
        };
    };
    if token != Some(offer.token.as_str()) {
        return Err(APPROVAL_REQUIRED.into());
    }
    let changes = session.mutations.as_ref().ok_or("modChanges.notPrepared")?;
    verify_frozen_targets(
        roots,
        changes.iter().filter_map(|owned| match &owned.mutation {
            Mutation::File(change)
                if change.target.root == RootKind::Game
                    && offer.paths.binary_search(&change.target.relative).is_ok() =>
            {
                Some(&owned.mutation)
            }
            _ => None,
        }),
    )
    .map_err(|_| CHANGED)?;
    verify_identities(session, roots)
}

pub(super) fn verify_identities(
    session: &PlanSession,
    roots: &TransactionRoots,
) -> Result<(), String> {
    if let Some(offer) = &session.plan.overwrite_approval {
        for (path, identity) in &offer.targets {
            if &target_identity(roots, path)? != identity {
                return Err(CHANGED.into());
            }
        }
    }
    Ok(())
}

fn target_identity(roots: &TransactionRoots, path: &str) -> Result<FileIdentity, String> {
    let path = super::mutations::game(path)
        .resolve(roots)
        .map_err(|_| CHANGED)?;
    FileIdentity::capture(&path)
        .ok()
        .flatten()
        .ok_or_else(|| CHANGED.into())
}
