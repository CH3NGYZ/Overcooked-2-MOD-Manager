use super::application_progress::OwnedMutation;
use super::transaction::{Mutation, RootKind, TransactionRoots};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileChangeKind {
    Added,
    Replaced,
    Removed,
    Moved,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PlannedFileChange {
    pub node_id: String,
    pub kind: FileChangeKind,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_path: Option<String>,
}

pub(crate) fn planned_file_changes(
    roots: &TransactionRoots,
    changes: &[OwnedMutation],
) -> Result<Vec<PlannedFileChange>, String> {
    let mut result = Vec::new();
    for owned in changes {
        let node_ids: Vec<_> = owned
            .items
            .iter()
            .map(|item| item.node_id.clone())
            .collect();
        if node_ids.is_empty() {
            continue;
        }
        match &owned.mutation {
            Mutation::File(change) if change.target.root == RootKind::Game => {
                let kind = if change.source.is_none() {
                    FileChangeKind::Removed
                } else if matches!(&change.expected, super::transaction::Fingerprint::Missing) {
                    FileChangeKind::Added
                } else {
                    FileChangeKind::Replaced
                };
                append_for_nodes(&mut result, &node_ids, kind, &change.target.relative, None);
            }
            Mutation::Tree(change) if change.target.root == RootKind::Game => {
                let target = roots.game_root.join(&change.target.relative);
                let previous = tree_files(&target)?;
                let next = match &change.source {
                    Some(source) => tree_files(&source.path)?,
                    None => BTreeSet::new(),
                };
                append_tree_changes(
                    &mut result,
                    &node_ids,
                    &change.target.relative,
                    &previous,
                    &next,
                );
            }
            Mutation::Move(change)
                if change.from.root == RootKind::Game && change.to.root == RootKind::Game =>
            {
                append_for_nodes(
                    &mut result,
                    &node_ids,
                    FileChangeKind::Moved,
                    &change.to.relative,
                    Some(change.from.relative.as_str()),
                );
            }
            _ => {}
        }
    }
    result.sort_by(|left, right| {
        (&left.path, &left.node_id, left.kind, &left.from_path).cmp(&(
            &right.path,
            &right.node_id,
            right.kind,
            &right.from_path,
        ))
    });
    result.dedup_by(|left, right| {
        left.node_id == right.node_id
            && left.path == right.path
            && left.from_path == right.from_path
            && std::mem::discriminant(&left.kind) == std::mem::discriminant(&right.kind)
    });
    Ok(result)
}

fn append_for_nodes(
    result: &mut Vec<PlannedFileChange>,
    node_ids: &[String],
    kind: FileChangeKind,
    path: &str,
    from_path: Option<&str>,
) {
    result.extend(node_ids.iter().map(|node_id| PlannedFileChange {
        node_id: node_id.clone(),
        kind,
        path: path.to_owned(),
        from_path: from_path.map(str::to_owned),
    }));
}

fn append_tree_changes(
    result: &mut Vec<PlannedFileChange>,
    node_ids: &[String],
    target_root: &str,
    previous: &BTreeSet<String>,
    next: &BTreeSet<String>,
) {
    for path in previous.union(next) {
        let kind = match (previous.contains(path), next.contains(path)) {
            (true, true) => FileChangeKind::Replaced,
            (true, false) => FileChangeKind::Removed,
            (false, true) => FileChangeKind::Added,
            (false, false) => continue,
        };
        let full_path = Path::new(target_root)
            .join(path)
            .to_string_lossy()
            .replace('\\', "/");
        append_for_nodes(result, node_ids, kind, &full_path, None);
    }
}

fn tree_files(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut files = BTreeSet::new();
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(error) => return Err(error.to_string()),
    };
    if metadata.file_type().is_symlink() {
        return Err("archive.pathEscape".into());
    }
    if !metadata.is_dir() {
        return Ok(files);
    }
    visit_tree(root, root, &mut files)?;
    Ok(files)
}

fn visit_tree(root: &Path, directory: &Path, files: &mut BTreeSet<String>) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_symlink() {
            return Err("archive.pathEscape".into());
        }
        if kind.is_dir() {
            visit_tree(root, &path, files)?;
        } else if kind.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            files.insert(relative);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_changes::application_progress::OwnedMutation;
    use crate::mod_changes::transaction::{
        FileChange, Fingerprint, StagedFile, StagedTree, TransactionPath, TreeChange,
    };

    #[test]
    fn reports_added_replaced_and_removed_game_files_from_frozen_mutations() {
        let workspace = tempfile::tempdir().unwrap();
        let game = workspace.path().join("game");
        let data = workspace.path().join("data");
        let target = game.join("BepInEx/plugins");
        let stage = workspace.path().join("stage/plugins");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(target.join("replaced.dll"), b"old").unwrap();
        fs::write(target.join("removed.dll"), b"old").unwrap();
        fs::write(stage.join("replaced.dll"), b"new").unwrap();
        fs::write(stage.join("added.dll"), b"new").unwrap();

        let replacements = [
            OwnedMutation::for_node(
                Mutation::Tree(TreeChange {
                    target: TransactionPath {
                        root: RootKind::Game,
                        relative: "BepInEx/plugins".into(),
                    },
                    source: Some(StagedTree {
                        path: stage,
                        fingerprint: Fingerprint::capture(&workspace.path().join("stage/plugins"))
                            .unwrap(),
                    }),
                    expected: Fingerprint::capture(&target).unwrap(),
                }),
                "map:example",
            ),
            OwnedMutation::for_node(
                Mutation::File(FileChange {
                    target: TransactionPath {
                        root: RootKind::Game,
                        relative: "BepInEx/plugins/another.dll".into(),
                    },
                    source: Some(StagedFile {
                        path: workspace.path().join("stage/plugins/added.dll"),
                        fingerprint: Fingerprint::capture(
                            &workspace.path().join("stage/plugins/added.dll"),
                        )
                        .unwrap(),
                    }),
                    expected: Fingerprint::Missing,
                    require_single_link: false,
                }),
                "mod:new",
            ),
        ];

        let changes = planned_file_changes(
            &TransactionRoots {
                game_root: game,
                data_root: data,
            },
            &replacements,
        )
        .unwrap();

        let entries: BTreeSet<_> = changes
            .iter()
            .map(|change| (change.node_id.as_str(), change.kind, change.path.as_str()))
            .collect();
        assert!(entries.contains(&(
            "map:example",
            FileChangeKind::Added,
            "BepInEx/plugins/added.dll"
        )));
        assert!(entries.contains(&(
            "map:example",
            FileChangeKind::Replaced,
            "BepInEx/plugins/replaced.dll"
        )));
        assert!(entries.contains(&(
            "map:example",
            FileChangeKind::Removed,
            "BepInEx/plugins/removed.dll"
        )));
        assert!(entries.contains(&(
            "mod:new",
            FileChangeKind::Added,
            "BepInEx/plugins/another.dll"
        )));
    }
}
