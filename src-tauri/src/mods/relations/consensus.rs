use crate::{
    models::{
        DEFAULT_CONFLICT_LOCATION, RelationKind, RepositoryRelation, normalize_conflict_location,
    },
    releases::compare_release_versions,
    version_range::VersionRange,
};
use std::cmp::Ordering;

pub(crate) fn common_source_relations<'a>(
    sources: impl IntoIterator<Item = &'a [RepositoryRelation]>,
    bundled: &'a [RepositoryRelation],
) -> (Vec<RepositoryRelation>, bool) {
    let mut common: Option<Vec<ComparableRelation<'_>>> = None;
    let mut conflict = false;
    for source in sources {
        let declared = unique_relations(source);
        if let Some(common) = &mut common {
            // 只保留整组一致的候选。A|B 和 A|C 的交集不能变成必装 A。
            let mut mismatched = std::collections::HashSet::new();
            for (left, right) in [(&*common, &declared), (&declared, &*common)] {
                for entry in left {
                    let group = &entry.relation.group;
                    if !group.is_empty() && !entry.contained_in(right) {
                        mismatched.insert(group.as_str());
                    }
                }
            }
            let previous_count = common.len();
            common.retain(|entry| {
                let group = &entry.relation.group;
                if group.is_empty() {
                    entry.contained_in(&declared)
                } else {
                    !mismatched.contains(group.as_str())
                }
            });
            conflict |= common.len() != previous_count || common.len() != declared.len();
        } else {
            common = Some(declared);
        }
    }
    let mut required = unique_relations(bundled);
    for entry in common.into_iter().flatten() {
        if !entry.contained_in(&required) {
            required.push(entry);
        }
    }
    (
        required
            .into_iter()
            .map(|entry| entry.relation.clone())
            .collect(),
        conflict,
    )
}

struct ComparableRelation<'a> {
    relation: &'a RepositoryRelation,
    range: Option<VersionRange>,
    location: Option<Vec<String>>,
}

impl ComparableRelation<'_> {
    fn contained_in(&self, entries: &[ComparableRelation<'_>]) -> bool {
        entries.iter().any(|entry| self.equivalent(entry))
    }

    fn equivalent(&self, other: &ComparableRelation<'_>) -> bool {
        let left = self.relation;
        let right = other.relation;
        left.kind == right.kind
            && left.guid.trim().eq_ignore_ascii_case(right.guid.trim())
            && match (&left.map_id, &right.map_id) {
                (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
                (None, None) => true,
                _ => false,
            }
            && left
                .filename
                .as_deref()
                .map(crate::mod_changes::inventory::key)
                == right
                    .filename
                    .as_deref()
                    .map(crate::mod_changes::inventory::key)
            && left.hash == right.hash
            && left.prerelease == right.prerelease
            && left.optional == right.optional
            && left.group == right.group
            && left.install_by_default == right.install_by_default
            && self.location == other.location
            && (left.version.trim() == right.version.trim()
                || match (&self.range, &other.range) {
                    (Some(left), Some(right)) => clauses_in(left, right) && clauses_in(right, left),
                    _ => false,
                })
    }
}

fn unique_relations(relations: &[RepositoryRelation]) -> Vec<ComparableRelation<'_>> {
    let mut entries = Vec::new();
    for relation in relations {
        let entry = ComparableRelation {
            relation,
            range: VersionRange::parse(&relation.version).ok(),
            // An omitted GUID conflict scope covers the tree, an explicit root only its children.
            location: (relation.filename.is_some()
                || (relation.kind == RelationKind::Conflicts && relation.location.is_some()))
            .then(|| {
                relation
                    .location
                    .clone()
                    .unwrap_or_else(|| vec![DEFAULT_CONFLICT_LOCATION.to_owned()])
                    .into_iter()
                    .map(|location| {
                        let path = normalize_conflict_location(&location).unwrap_or(location);
                        crate::mod_changes::inventory::key(&path)
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect()
            }),
        };
        if !entry.contained_in(&entries) {
            entries.push(entry);
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::test_support::requires;

    #[test]
    fn source_consensus_keeps_only_complete_matching_groups() {
        let mut a = requires("fixture_loader_a", ">=1");
        a.group = "loader".into();
        a.install_by_default = true;
        let mut b = requires("fixture_loader_b", "");
        b.group = a.group.clone();
        let plain = requires("fixture_loader_b", "");
        let first = vec![a.clone(), plain.clone(), b.clone()];
        let mut mirror = vec![b, a, plain.clone()];
        mirror[1].guid = "FIXTURE_LOADER_A".into();
        let resolve =
            |other: &[RepositoryRelation]| common_source_relations([first.as_slice(), other], &[]);
        assert_eq!(resolve(&mirror), (first.clone(), false));

        for change in ["subset", "different", "default", "renamed", "version"] {
            let mut other = mirror.clone();
            match change {
                "subset" => {
                    other.remove(0);
                }
                "different" => other[0].guid = "fixture_loader_c".into(),
                "default" => other[1].install_by_default = false,
                "renamed" => other[0].group = "other".into(),
                _ => other[0].version = ">=2".into(),
            }
            assert_eq!(resolve(&other), (vec![plain.clone()], true), "{change}");
            assert_eq!(
                common_source_relations([other.as_slice(), first.as_slice()], &[]),
                (vec![plain.clone()], true),
                "{change} (reversed)"
            );
        }
    }
}

fn clauses_in(left: &VersionRange, right: &VersionRange) -> bool {
    left.clauses().iter().all(|left_clause| {
        right.clauses().iter().any(|right_clause| {
            left_clause.op == right_clause.op
                && (left_clause.version == right_clause.version
                    || compare_release_versions(&left_clause.version, &right_clause.version)
                        == Some(Ordering::Equal))
        })
    })
}
