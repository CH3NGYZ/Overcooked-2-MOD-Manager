use super::*;

impl Captures {
    pub(super) async fn managed_groups(&self, cx: &mut AsyncApp) {
        self.wait_for(cx, |ui| {
            !ui.updates.locked
                && ui.data.contains_key("config")
                && ui.data.contains_key("get_local_mods")
                && ui.data.contains_key("get_level_sets")
        })
        .await;
        for (page, filename, expanded) in [
            (Page::LocalMods, "ModManagement", "pkg:tools"),
            (Page::LocalMaps, "MapManagement", "winter"),
        ] {
            self.update(cx, |ui, w, c| {
                demo::managed_catalog::populate(ui);
                w.resize(size(px(1280.), px(800.)));
                ui.navigate(page, w, c);
                ui.expanded = Some(expanded.into());
            });
            self.save(cx, filename, 350).await;
            self.update(cx, |_, w, _| w.resize(size(px(840.), px(600.))));
            self.save(cx, &format!("{filename}Compact"), 300).await;
        }
        self.update(cx, |ui, w, c| {
            w.resize(size(px(1280.), px(800.)));
            ui.navigate(Page::Settings, w, c);
        });
        self.save(cx, "Settings", 350).await;
        self.update(cx, |ui, _, _| {
            let scroll = &ui.page_scroll;
            scroll.set_offset(point(px(0.), -scroll.max_offset().y));
        });
        self.save(cx, "SettingsBottom", 250).await;
    }
}
