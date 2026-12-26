//! Search, status and source are independent. Each visible package or
//! mirror group contributes at most once to any one status in the header.
use super::*;
use gpui_kit::component::tooltip::Tooltip;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Counts {
    pub total: usize,
    statuses: BTreeMap<&'static str, usize>,
}

impl Counts {
    pub fn fit_in_header(&self, width: f32) -> bool {
        width > 980. && 730. + self.statuses.len() as f32 * 100. < width
    }

    pub fn add(&mut self, tags: BTreeSet<&'static str>) {
        self.total += 1;
        for tag in tags {
            *self.statuses.entry(tag).or_default() += 1;
        }
    }
}

impl Manager {
    pub(super) fn local_filters(&self, item: &Value, map: bool) -> BTreeSet<&'static str> {
        let mut tags = BTreeSet::from([if yes(&item["enabled"]) {
            "common.state.enabled"
        } else {
            "common.state.disabled"
        }]);
        tags.extend(self.relation_label(item, map));
        tags.extend(self.status_tag(item, true, map).map(|(key, _)| key));
        if !map {
            for (condition, tag) in [
                (yes(&item["duplicate_guid"]), "modsLocal.duplicate"),
                (yes(&item["duplicate_version"]), "modsLocal.multipleCopies"),
                (
                    !text(&item["load_warning"]).is_empty(),
                    "modsLocal.loadWarning",
                ),
                (text(&item["repository_id"]).is_empty(), "modsLocal.unbound"),
                (yes(&item["prerelease"]), "modsLocal.preReleaseVersion"),
                (yes(&item["is_dependency"]), "modsLocal.bundledDependency"),
            ] {
                if condition {
                    tags.insert(tag);
                }
            }
        }
        tags
    }

    pub(super) fn online_filters(
        &self,
        repo: &Value,
        map: bool,
        tags: &mut BTreeSet<&'static str>,
    ) {
        if self.installed(repo, map).is_some() {
            tags.insert("common.state.installed");
        }
        if !text(&repo["last_error"]).is_empty()
            && !yes(&repo["region_alternative"])
            && (map
                || !list(&self.data("config")["regional_repositories"])
                    .iter()
                    .any(|v| v["id"] == repo["id"]))
        {
            tags.insert("tools.refreshFailed");
        }
        tags.extend(self.status_tag(repo, false, map).map(|(key, _)| key));
    }

    pub(super) fn status_filters(&self, counts: &Counts, cx: &Cx) -> Stateful<Div> {
        let p = self.palette();
        let mut tags = self
            .row()
            .gap_2()
            .min_w_0()
            .id("status-filters")
            .role(Role::Group)
            .aria_label(self.tr("native.filter"))
            .debug_selector(|| "status-filters".into());
        let mut statuses = counts.statuses.clone();
        if !self.filter.is_empty() {
            statuses.entry(self.filter.as_str()).or_default();
        }
        for (key, count) in statuses {
            let active = self.filter == key;
            let color = match key {
                "common.state.enabled" | "common.state.installed" | "modsLocal.latest" => {
                    self.positive()
                }
                "common.action.update" | "modsLocal.preReleaseVersion" => p.accent,
                "tools.refreshFailed"
                | relations::ATTENTION
                | "modsLocal.duplicate"
                | "modsLocal.loadWarning"
                | "levelSet.parseFailed" => p.danger,
                _ => p.muted,
            };
            let label = format!("{count}  {}", self.tr(key));
            let mode = key.to_owned();
            let selector = format!("status-{key}");
            let hint = self.tr("common.filterByStatus");
            let chip = self
                .button_base(cx, move |ui, _, _| {
                    ui.filter = if active { String::new() } else { mode.clone() };
                    ui.set_page_number(0);
                })
                .debug_selector(move || selector)
                .aria_label(label.clone())
                .aria_selected(active)
                .tooltip(move |w, c| Tooltip::new(hint.clone()).build(w, c))
                .min_h_7()
                .px_2()
                .text_xs()
                .rounded_full()
                .bg(p.tint(color))
                .text_color(rgb(color))
                .border_1()
                .border_color(transparent_black())
                .hover(move |s| s.border_color(rgb(color)))
                .when(active, |b| {
                    b.border_color(rgb(color))
                        .child(glyph("check", color).size_3())
                })
                .child(label);
            tags = tags.child(chip);
        }
        tags
    }

    pub(super) fn source_filters(&self, groups: &groups::Groups<'_>, cx: &Cx) -> Option<Div> {
        let options = groups.options();
        if options.len() < 2 && self.catalog_scope.is_empty() {
            return None;
        }
        let p = self.palette();
        let mut line = self.row().gap_1().flex_nowrap().pb(px(12.));
        for (key, name) in options {
            let active = self.catalog_scope == key;
            let source = key.starts_with("source:");
            let selector = format!("scope-{key}");
            let color = if active { p.accent } else { p.muted };
            let chip = self
                .clickable(cx, move |ui, _, _| {
                    ui.catalog_scope = if active { String::new() } else { key.clone() };
                    ui.set_page_number(0);
                })
                .debug_selector(move || selector)
                .aria_label(name.clone())
                .aria_selected(active)
                .px_2()
                .min_h_7()
                .text_xs()
                .text_color(rgb(color))
                .whitespace_nowrap()
                .when(source, |c| c.child(glyph("folder", color).size_3()))
                .when(active, |c| {
                    c.bg(p.tint(p.accent)).font_weight(FontWeight::SEMIBOLD)
                })
                .child(name);
            line = line.child(chip);
        }
        Some(
            self.row()
                .flex_nowrap()
                .gap_2()
                .child(glyph("list-filter", p.muted).mb(px(12.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(24.5 * self.zoom() + 14.))
                        .overflow_x_scrollbar()
                        .id("filter-scopes")
                        .child(line),
                ),
        )
    }
}
