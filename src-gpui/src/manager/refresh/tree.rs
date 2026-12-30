//! A branch refresh returns the full committed map list but only the source
//! declarations and exclusions for that branch. Keep peers in their old order.
use super::*;

pub(super) fn descendants<'a>(nodes: &'a [Value], root: &'a str) -> HashSet<&'a str> {
    let mut children = HashMap::<&str, Vec<&str>>::new();
    for node in nodes {
        if let Some(parent) = node["parent_id"].as_str()
            && let Some(id) = node["id"].as_str()
        {
            children.entry(parent).or_default().push(id);
        }
    }
    let mut ids = HashSet::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if ids.insert(id)
            && let Some(next) = children.get(id)
        {
            pending.extend(next.iter().copied());
        }
    }
    ids
}

#[derive(Default)]
pub(in crate::manager) struct MapTree {
    pub nodes: Vec<Value>,
    excluded: Vec<Value>,
    unverified: HashSet<String>,
    loaded: bool,
}

impl MapTree {
    pub(super) fn begin(&mut self, branch: Option<&str>) {
        if let Some(id) = branch {
            self.unverified.insert(id.into());
        } else {
            self.loaded = false;
        }
    }

    pub(super) fn commit(&mut self, result: &mut Value, branch: Option<&str>) {
        let take = |value: &mut Value| value.as_array_mut().map(std::mem::take).unwrap_or_default();
        let nodes = take(&mut result["nodes"]);
        let excluded = take(&mut result["excluded_map_identities"]);
        let Some(root) = branch else {
            self.nodes = nodes;
            self.excluded = excluded;
            self.loaded = true;
            self.unverified.clear();
            return;
        };

        // Use both snapshots. Newly declared and removed descendants both
        // belong to this refresh, including errors left by a failed child.
        let scope: HashSet<String> = descendants(&self.nodes, root)
            .into_iter()
            .chain(descendants(&nodes, root))
            .map(str::to_owned)
            .collect();
        let scoped = |v: &Value| scope.contains(text(&v["id"]));
        let offset = self
            .nodes
            .iter()
            .position(scoped)
            .unwrap_or(self.nodes.len());
        self.nodes.retain(|v| !scoped(v));
        self.nodes
            .splice(offset..offset, nodes.into_iter().filter(scoped));
        self.excluded
            .retain(|v| !scope.contains(text(&v["source_id"])));
        self.excluded.extend(
            excluded
                .into_iter()
                .filter(|v| scope.contains(text(&v["source_id"]))),
        );
        self.unverified.retain(|id| !scope.contains(id));
    }

    pub(in crate::manager) fn ready(&self) -> bool {
        self.loaded
            && self.unverified.is_empty()
            && self.nodes.iter().any(|v| v["parent_id"].is_null())
            && self.nodes.iter().all(|v| v["status"] == "ready")
    }

    /// A missing package is unlisted only after every applicable source
    /// succeeded and none of its filtered declarations match the local set.
    pub(in crate::manager) fn confirms_absence(&self, set: &Value) -> bool {
        let name = text(&set["name"]).trim();
        if name.is_empty()
            || !self.ready()
            || !text(&set["map_id"]).is_empty()
            || yes(&set["has_map_source_snapshot"])
        {
            return false;
        }
        let author = text(&set["author"]).trim();
        let zh = text(&set["name_zh"]).trim();
        !self.excluded.iter().any(|entry| {
            let other_zh = text(&entry["level_set_name_zh"]).trim();
            name.eq_ignore_ascii_case(text(&entry["level_set_name"]).trim())
                && author.eq_ignore_ascii_case(text(&entry["author"]).trim())
                && (zh.is_empty() || other_zh.is_empty() || zh.eq_ignore_ascii_case(other_zh))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{MapTree, json};

    #[test]
    fn incomplete_or_excluded_catalogs_cannot_mark_an_installed_set_unlisted() {
        let mut tree = MapTree::default();
        let set = json!({"name":" Snow  ","author":"Studio","name_zh":"雪"});
        assert!(!tree.confirms_absence(&set));
        let mut catalog = json!({
            "nodes":[{"id":"index","status":"ready"},{"id":"a","status":"ready","parent_id":"index"},
                {"id":"old","status":"ready","parent_id":"a"},{"id":"b","status":"ready","parent_id":"index"}],
            "excluded_map_identities":[{"source_id":"old","level_set_name":"snow","author":"studio"},
                {"source_id":"b","level_set_name":"snow","author":"studio","level_set_name_zh":"冰"}]
        });
        tree.commit(&mut catalog, None);
        assert!(!tree.confirms_absence(&set));
        assert!(tree.confirms_absence(&json!({"name":"Summer"})));
        tree.begin(Some("a"));
        assert!(!tree.confirms_absence(&json!({"name":"Summer"})));
        tree.commit(
            &mut json!({"nodes":[
                {"id":"a","status":"ready","parent_id":"index"},
                {"id":"new","status":"ready","parent_id":"a"}
            ]}),
            Some("a"),
        );
        assert_eq!(
            tree.nodes
                .iter()
                .map(|n| n["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["index", "a", "new", "b"]
        );
        assert!(tree.confirms_absence(&set));
        assert!(!tree.confirms_absence(&json!({"name":"Snow","author":"Studio"})));
        tree.begin(Some("b"));
        tree.commit(
            &mut json!({"nodes":[{"id":"b","parent_id":"index","status":"error"}]}),
            Some("b"),
        );
        assert!(!tree.confirms_absence(&set));
    }

    #[test]
    fn partial_refresh_cannot_prove_absence_after_a_failed_root() {
        let mut tree = MapTree::default();
        let mut catalog = json!({"nodes":[{"id":"index","status":"ready"}]});
        tree.commit(&mut catalog, None);
        tree.begin(None);
        tree.commit(
            &mut json!({"nodes":[{"id":"a","parent_id":"index","status":"ready"}]}),
            Some("a"),
        );
        assert!(!tree.confirms_absence(&json!({"name":"Snow"})));
    }
}
