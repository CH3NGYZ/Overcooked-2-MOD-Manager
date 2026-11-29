use crate::{
    file_check,
    mod_changes::{
        mutations::{InstallBlock, InstallRecord, InstallRecords, data},
        transaction::{
            FileChange, Fingerprint, Mutation, StagedFile, TransactionRoots, copy_verified,
            path_key, validate_path, validate_relative,
        },
    },
    mods::file_state::PLUGINS_DIR,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const STAGED_VERIFY: &str = "modChanges.verifyStagedFile";
const BACKUP_WRITE: &str = "modChanges.writeInstallBackup";

pub(super) fn mutations(
    roots: &TransactionRoots,
    staged: &Path,
    backup: &Path,
    operation: &str,
) -> Result<Vec<Mutation>, String> {
    let staged_roots = TransactionRoots {
        game_root: roots.game_root.clone(),
        data_root: staged.to_path_buf(),
    };
    let old =
        InstallRecords::read_with_owner(roots, operation, |record| record.repository_id.clone())?;
    let new = InstallRecords::read_with_owner(&staged_roots, operation, |record| {
        record.repository_id.clone()
    })?;
    let mut result = BTreeMap::new();
    let mut retained = BTreeSet::new();
    let mut copies = Vec::new();
    for (key, record) in by_id(&old)? {
        if !plugins_only(record)? {
            retained.insert(key);
            continue;
        }
        let target = data(&record.relative);
        let path = target.resolve(roots)?;
        let expected = record.exact_stamp(roots, &record.owner)?.fingerprint;
        copies.push((path, backup.join(&record.relative), expected.clone()));
        result.insert(
            key,
            FileChange {
                target,
                source: None,
                expected,
                require_single_link: true,
            },
        );
    }
    for (key, record) in by_id(&new)? {
        if !plugins_only(record)? {
            return Err(InstallBlock::OutsidePackage.report(&record.owner, &record.relative));
        }
        if retained.contains(&key) {
            return Err(InstallBlock::RecordExists.report(&record.owner, &record.relative));
        }
        let target = data(&record.relative);
        let source = StagedFile {
            path: target.resolve(&staged_roots)?,
            fingerprint: record
                .exact_stamp(&staged_roots, &record.owner)?
                .fingerprint,
        };
        match result.get_mut(&key) {
            Some(change) if change.target == target => change.source = Some(source),
            Some(_) => {
                return Err(InstallBlock::AliasesOrLink.report(&record.owner, &record.relative));
            }
            None => {
                result.insert(
                    key,
                    FileChange {
                        target,
                        source: Some(source),
                        expected: Fingerprint::Missing,
                        require_single_link: true,
                    },
                );
            }
        }
    }
    if !copies.is_empty() {
        let directory = backup.join("manifests");
        validate_path(&directory)?;
        fs::create_dir(&directory).map_err(|error| {
            file_check::report_io(BACKUP_WRITE, &directory, error, file_check::WRITE)
        })?;
        for (source, target, expected) in copies {
            copy_verified(
                &source,
                &target,
                &expected,
                STAGED_VERIFY,
                BACKUP_WRITE,
                |_| Ok(()),
            )?;
        }
    }
    Ok(result.into_values().map(Mutation::File).collect())
}

fn by_id(records: &InstallRecords) -> Result<BTreeMap<String, &InstallRecord>, String> {
    let mut result = BTreeMap::new();
    for record in records.iter() {
        let id = &record.manifest.repository_id;
        if validate_relative(id).is_err()
            || id.contains('/')
            || uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() != *id)
            || record.relative != format!("manifests/{id}.toml")
        {
            return Err(InstallBlock::RecordInvalid.report(&record.owner, &record.relative));
        }
        if result.insert(path_key(Path::new(id)), record).is_some() {
            return Err(InstallBlock::AliasesOrLink.report(&record.owner, &record.relative));
        }
    }
    Ok(result)
}

fn plugins_only(record: &InstallRecord) -> Result<bool, String> {
    let plugins = path_key(Path::new(PLUGINS_DIR));
    let prefix = format!("{plugins}/");
    let mut has_plugins = false;
    let mut has_other = false;
    let mut seen = BTreeSet::new();
    for path in &record.manifest.files {
        validate_relative(path)
            .map_err(|_| InstallBlock::RecordInvalid.report(&record.owner, &record.relative))?;
        let key = path_key(Path::new(path));
        if key == plugins || !seen.insert(key.clone()) {
            return Err(InstallBlock::RecordInvalid.report(&record.owner, &record.relative));
        }
        if key.starts_with(&prefix) {
            has_plugins = true;
        } else {
            has_other = true;
        }
    }
    if has_plugins && has_other {
        return Err(InstallBlock::OutsidePackage.report(&record.owner, &record.relative));
    }
    Ok(has_plugins)
}

#[cfg(test)]
mod tests;
