//! Preserve unknown rows and row identifiers when editing older DIYChef files.
use super::{Value, json, list, text, yes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub(super) struct Entry {
    pub entry_id: String,
    pub row_id: Option<String>,
    pub chef_ref: Value,
    pub hat_ref: Value,
}

impl Entry {
    pub fn id(&self) -> &str {
        text(&self.chef_ref["chef_id"])
    }
}

#[derive(Default, Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub(super) struct Draft {
    base_revision: String,
    catalog_revision: String,
    target_generation: u64,
    pub entries: Vec<Entry>,
    pub hat_bindings: BTreeMap<String, Value>,
    pub private_chef_ids: BTreeSet<String>,
    pub private_hat_ids: BTreeSet<String>,
    pub lobby_switch: bool,
    pub removed_problem_row_ids: BTreeSet<String>,
    pub acknowledged_change_ids: Vec<String>,
    pub reset_intent: Option<String>,
}

fn chef<'a>(snapshot: &'a Value, id: &str) -> Option<&'a Value> {
    list(&snapshot["chefs"])
        .iter()
        .find(|v| text(&v["id"]) == id)
}

pub(super) fn usable(value: &Value) -> bool {
    matches!(text(&value["resource_state"]), "valid" | "known_name")
}

impl Draft {
    pub fn load(snapshot: &Value) -> Option<Self> {
        let mut draft: Self = serde_json::from_value(snapshot["selection"].clone()).ok()?;
        draft.base_revision = snapshot["source"]["revision"].as_str()?.into();
        draft.catalog_revision = snapshot["catalog_revision"].as_str()?.into();
        draft.target_generation = snapshot["target"]["generation"].as_u64()?;
        for entry in &draft.entries {
            if !entry.id().is_empty() {
                draft
                    .hat_bindings
                    .entry(entry.id().into())
                    .or_insert_with(|| entry.hat_ref.clone());
            }
        }
        Some(draft)
    }

    pub fn rebase(&mut self, baseline: &Self) {
        self.base_revision.clone_from(&baseline.base_revision);
        self.catalog_revision.clone_from(&baseline.catalog_revision);
        self.target_generation = baseline.target_generation;
        self.acknowledged_change_ids.clear();
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.id() == id)
    }

    pub fn hat(&self, id: &str) -> &str {
        self.hat_bindings
            .get(id)
            .and_then(|v| v["hat_id"].as_str())
            .unwrap_or("hat:")
    }

    pub fn set_hat(&mut self, ids: &[String], hat: &str) {
        for id in ids {
            let reference = json!({"kind":"known","hat_id":hat});
            self.hat_bindings.insert(id.clone(), reference.clone());
            for entry in self.entries.iter_mut().filter(|e| e.id() == id) {
                entry.hat_ref = reference.clone();
            }
        }
    }

    fn enable(&mut self, snapshot: &Value, id: &str) {
        if self.position(id).is_some() || !chef(snapshot, id).is_some_and(usable) {
            return;
        }
        let original = list(&snapshot["selection"]["entries"])
            .iter()
            .find(|v| text(&v["chef_ref"]["chef_id"]) == id);
        self.entries.push(Entry {
            entry_id: original
                .map(|v| text(&v["entry_id"]).into())
                .unwrap_or_else(|| format!("draft:{id}")),
            row_id: original
                .and_then(|v| v["row_id"].as_str())
                .map(str::to_owned),
            chef_ref: json!({"kind":"known","chef_id":id}),
            hat_ref: self
                .hat_bindings
                .get(id)
                .cloned()
                .unwrap_or_else(|| json!({"kind":"known","hat_id":"hat:"})),
        });
    }

    pub fn toggle(&mut self, snapshot: &Value, ids: &[String], enabled: bool) {
        if enabled {
            for id in ids {
                self.enable(snapshot, id);
            }
        } else {
            let native = self.native(snapshot);
            let keep = if ids.len() > 1
                && !self
                    .entries
                    .iter()
                    .any(|e| !ids.iter().any(|id| id == e.id()) && is_native(snapshot, e.id()))
            {
                native
            } else {
                None
            };
            let first = self
                .entries
                .iter()
                .find(|e| chef(snapshot, e.id()).is_some_and(usable))
                .map(|e| e.entry_id.clone());
            let keep_default = ids.len() > 1
                && self
                    .entries
                    .iter()
                    .all(|e| ids.iter().any(|id| id == e.id()) || e.id().is_empty());
            let mut index = 0;
            self.entries.retain(|e| {
                let retained = keep == Some(index)
                    || (keep_default && first.as_ref() == Some(&e.entry_id))
                    || !ids.iter().any(|id| id == e.id());
                index += 1;
                retained
            });
        }
    }

    pub fn place(&mut self, snapshot: &Value, ids: &[String], target: &str, after: bool) {
        if self.position(target).is_none()
            || ids
                .iter()
                .any(|id| id == target || !chef(snapshot, id).is_some_and(usable))
        {
            return;
        }
        let mut moving = vec![];
        let mut seen = BTreeSet::new();
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            self.enable(snapshot, id);
            if let Some(index) = self.position(id) {
                moving.push(self.entries.remove(index));
            }
        }
        if let Some(position) = self.position(target) {
            let at = position + usize::from(after);
            self.entries.splice(at..at, moving);
        }
    }

    pub fn reposition(&mut self, snapshot: &Value, id: &str, index: usize) {
        self.enable(snapshot, id);
        if let Some(from) = self.position(id) {
            let entry = self.entries.remove(from);
            self.entries.insert(index.min(self.entries.len()), entry);
        }
    }

    fn native(&self, snapshot: &Value) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| is_native(snapshot, e.id()))
    }

    pub fn validate_edit(&mut self, snapshot: &Value) -> Result<(), &'static str> {
        let native = self
            .native(snapshot)
            .ok_or("diychef.nativeFallbackRequired")?;
        if !yes(&snapshot["target"]["supports_custom_default"])
            && self
                .entries
                .iter()
                .take(native)
                .any(|e| chef(snapshot, e.id()).is_some_and(usable))
        {
            let first = self.entries.remove(native);
            self.entries.insert(0, first);
        }
        self.private_chef_ids
            .retain(|id| self.entries.iter().any(|e| e.id() == id));
        self.acknowledged_change_ids.clear();
        Ok(())
    }

    pub fn reset(&mut self, snapshot: &Value) {
        let Some(black) = list(&snapshot["chefs"]).iter().find(|v| {
            text(&v["config_name"]) == "Chef_Black_cat" && text(&v["source_kind"]) == "native"
        }) else {
            return;
        };
        self.entries.clear();
        self.hat_bindings.clear();
        self.enable(snapshot, text(&black["id"]));
        self.lobby_switch = true;
        self.reset_intent = Some("restore_default".into());
        self.removed_problem_row_ids = list(&snapshot["document_rows"])
            .iter()
            .filter(|r| text(&r["category"]) != "blank")
            .map(|r| text(&r["row_id"]).into())
            .collect();
    }
}

/// The game normalizes an optional Hat_ prefix and compares names without
/// case. Only a unique custom key can be written to PRIVATE_HAT.
pub(super) fn can_save_hat_privacy(snapshot: &Value, hat: &Value) -> bool {
    fn key(hat: &Value) -> Option<String> {
        if hat["kind"] != "custom" || hat["resource_state"] != "valid" {
            return None;
        }
        let name = text(&hat["config_value"]).to_lowercase();
        let key = name.strip_prefix("hat_").unwrap_or(&name);
        (!matches!(
            key,
            "" | "@default" | "none" | "fancy" | "santa" | "festive" | "baseballcap" | "baseball"
        ))
        .then(|| key.to_string())
    }
    let Some(target) = key(hat) else { return false };
    list(&snapshot["hats"])
        .iter()
        .filter_map(key)
        .filter(|k| k == &target)
        .count()
        == 1
}

fn is_native(snapshot: &Value, id: &str) -> bool {
    chef(snapshot, id).is_some_and(|v| usable(v) && text(&v["source_kind"]) == "native")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_an_ordered_selection_with_disabled_and_unresolved_rows() {
        let snapshot = json!({"target":{"generation":3},"catalog_revision":"r","source":{"revision":"s"},
        "chefs":(["a","b","c","d"].map(|id|json!({"id":id,"source_kind":"native","resource_state":"valid"}))),
        "selection":{"entries":[
            {"entry_id":"first","row_id":"row-a","chef_ref":{"kind":"known","chef_id":"a"},"hat_ref":{"kind":"known","hat_id":"hat:1"}},
            {"entry_id":"unknown","row_id":"row-x","chef_ref":{"kind":"unresolved"},"hat_ref":{}},
            {"entry_id":"last","row_id":"row-b","chef_ref":{"kind":"known","chef_id":"b"},"hat_ref":{}}
        ]}});
        let mut draft = Draft::load(&snapshot).unwrap();
        draft.place(&snapshot, &["a".into(), "c".into(), "a".into()], "b", true);
        assert_eq!(
            draft.entries.iter().map(Entry::id).collect::<Vec<_>>(),
            ["", "b", "a", "c"]
        );
        assert_eq!(draft.entries[2].row_id.as_deref(), Some("row-a"));
        assert_eq!(draft.hat("a"), "hat:1");
        let previous = draft.clone();
        draft.place(&snapshot, &["c".into(), "b".into()], "b", false);
        draft.place(&snapshot, &["d".into(), "unknown".into()], "b", true);
        assert_eq!(draft, previous);
    }

    #[test]
    fn private_hat_flags_require_an_unambiguous_writable_key() {
        let snapshot = json!({"hats":(["Hat_Santa","hat_Cat","cat","hat_Fox"].map(|name|json!({"kind":"custom","config_value":name,"resource_state":"valid"})))});
        for i in 0..3 {
            assert!(!can_save_hat_privacy(&snapshot, &snapshot["hats"][i]));
        }
        assert!(can_save_hat_privacy(&snapshot, &snapshot["hats"][3]));
    }

    #[test]
    fn retain_native_fallback_and_restore_original_row_when_reenabled() {
        let snapshot = json!({"target":{"generation":1},"catalog_revision":"c","source":{"revision":"s"},
            "chefs":[{"id":"a","source_kind":"native","resource_state":"valid"},{"id":"b","source_kind":"native","resource_state":"valid"}],
            "selection":{"entries":[{"entry_id":"original","row_id":"row","chef_ref":{"kind":"known","chef_id":"a"},"hat_ref":{"kind":"known","hat_id":"hat:1"}}]}});
        let mut draft = Draft::load(&snapshot).unwrap();
        draft.toggle(&snapshot, &["a".into()], false);
        assert!(draft.validate_edit(&snapshot).is_err());
        draft.toggle(&snapshot, &["a".into(), "b".into()], true);
        assert_eq!(draft.entries[0].entry_id, "original");
        assert_eq!(draft.hat("a"), "hat:1");
        draft.toggle(&snapshot, &["a".into(), "b".into()], false);
        assert_eq!(draft.entries.len(), 1);
        draft.validate_edit(&snapshot).unwrap();
    }
}
