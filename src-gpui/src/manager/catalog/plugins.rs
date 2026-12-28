//! A DLL shipped with a level set is read-only in both catalogs. Its actual
//! suffix determines its enabled state independently of the parent map.
use super::*;

pub(super) const GROUP: &str = "map-bundled-dlls";

fn path(plugin: &Value) -> &str {
    plugin["path"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| text(&plugin["file_name"]))
}

fn plugin_name(plugin: &Value) -> &str {
    let name = text(&plugin["name"]).trim();
    if !name.is_empty() {
        return name;
    }
    let file = text(&plugin["file_name"]);
    let lower = file.to_ascii_lowercase();
    for suffix in [".dll.disabled", ".dll"] {
        if lower.ends_with(suffix) {
            return &file[..file.len() - suffix.len()];
        }
    }
    file
}

pub(super) fn match_plugin(set: &Value, plugin: &Value, query: &str) -> bool {
    query
        .split_whitespace()
        .all(|token| matches_query(set, token) || matches_query(plugin, token))
}

impl Manager {
    pub(super) fn bundled_plugin(&self, set: &Value, plugin: &Value, nested: bool, cx: &Cx) -> Div {
        let p = self.palette();
        let name = plugin_name(plugin);
        let source = self
            .repository(self.target_repository(set, true), true)
            .map(|repo| self.title(repo))
            .unwrap_or_else(|| self.title(set));
        let role = if plugin["role"] == "dependency" {
            "modsLocal.mapBundledDependency"
        } else {
            "modsLocal.mapBundledPlugin"
        };
        let enabled = yes(&plugin["enabled"]);
        let parent = nested.then(|| row_key(set).to_owned());
        // Two maps can contain DLLs with the same path. Use both parts for
        // the top-level MOD view, and the path alone inside its own parent.
        let key = if nested {
            path(plugin).to_owned()
        } else {
            format!("bundle:{}\0{}", text(&set["path"]), path(plugin))
        };
        let open = self.card_open(&key, parent.as_deref());
        let header = self
            .row()
            .w_full()
            .px_3()
            .py_2()
            .min_h_10()
            .child(self.item_title(name, text(&plugin["version"]), open))
            .child(self.sub(&format!("{} · {source}", self.tr(role))).text_xs())
            .child(self.badge(
                if enabled {
                    "common.state.enabled"
                } else {
                    "common.state.disabled"
                },
                if enabled { self.positive() } else { p.muted },
            ));
        let target = key.clone();
        let selector = format!("bundled-{}", path(plugin));
        let header = self
            .interactive_row(header, name, cx, move |ui, w, c| {
                ui.toggle_card_from_header(&target, parent.as_deref(), false, w, c);
            })
            .debug_selector(move || selector)
            .aria_expanded(open);
        let card = self
            .card()
            .p_0()
            .gap_0()
            .w_full()
            .overflow_hidden()
            .when(nested, |card| card.bg(rgb(p.body)))
            .when(open, |card| card.border_color(rgb(p.accent)))
            .child(header)
            .when(open, |card| {
                let body = self
                    .metadata_grid(plugin, true, true)
                    .px_4()
                    .pb_4()
                    .id("bundled-details")
                    .on_click(|_, _, c| c.stop_propagation());
                card.child(self.card_body(&key, body))
            });
        #[cfg(all(test, feature = "visual-check", debug_assertions))]
        let card = card.when(nested, |card| {
            card.debug_selector(|| format!("managed-plugin-{key}"))
        });
        self.reveal_card(card, &key, open)
    }
}

#[cfg(test)]
mod tests {
    use super::{json, match_plugin, plugin_name};

    #[test]
    fn map_and_plugin_names_share_the_search_field() {
        let plugin = json!({"file_name":"Cooking.DLL.DISABLED", "company":"Studio"});
        assert_eq!(plugin_name(&plugin), "Cooking");
        let set = json!({"name":"Snowy Kitchen"});
        assert!(match_plugin(&set, &plugin, "snowy cooking"));
        assert!(!match_plugin(&set, &plugin, "snowy wrong"));
    }
}
