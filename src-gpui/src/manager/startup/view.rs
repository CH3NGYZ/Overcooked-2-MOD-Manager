//! Keep the update prompt separate from the manager. Until the host unlocks
//! operations there are no inactive navigation or catalog targets behind it.
use super::*;
use controls::glyph;
use gpui_kit::component::spinner::Spinner;

impl Manager {
    fn region_buttons(&self, cx: &Cx) -> Div {
        let p = self.palette();
        let mut regions = self.row().gap_1().p_1().bg(rgb(p.body)).rounded_lg();
        for (region, label) in [
            ("cn", "tools.mainlandChina"),
            ("global", "tools.international"),
        ] {
            let active = self.updates.region == region;
            regions = regions.child(
                self.clickable(cx, move |ui, _, _| {
                    if ui.updates.region != region {
                        ui.check_update(true, Some(region));
                    }
                })
                .debug_selector(move || format!("update-region-{region}"))
                .aria_label(self.tr(label))
                .aria_selected(active)
                .text_sm()
                .min_h_8()
                .px_4()
                .when(active, |button| {
                    button
                        .bg(rgb(p.tile))
                        .text_color(rgb(p.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .child(self.tr(label)),
            );
        }
        self.row()
            .gap_3()
            .child(self.sub("settings.region"))
            .child(regions)
    }

    fn update_notes(&self, info: &Value, cx: &Cx) -> Div {
        let p = self.palette();
        let version = |value: &Value| format!("v{}", text(value).trim_start_matches('v'));
        let installed = version(&info["current_version"]);
        let available = version(&info["version"]);
        let mut body = self
            .column()
            .gap_4()
            .child(
                self.row()
                    .gap_3()
                    .child(self.sub(&installed))
                    .child(glyph("arrow-right", p.muted))
                    .child(self.heading(&available).text_lg().text_color(rgb(p.accent))),
            )
            .child(self.sub(if info["install_mode"] == "administrator" {
                "update.adminInstallHelp"
            } else {
                "update.installHelp"
            }));
        if list(&info["changelog"]).is_empty() {
            let notes = documents::section(text(&info["body"]), &self.prefs.locale, false);
            body = body.child(self.document("update-body", notes, cx));
        }
        for (index, entry) in list(&info["changelog"]).iter().enumerate() {
            body = body
                .child(self.heading(text(&entry["version"])))
                .child(self.document(
                    ("update-note", index),
                    documents::section(text(&entry["notes"]), &self.prefs.locale, false),
                    cx,
                ));
        }
        body
    }

    pub(in crate::manager) fn update_card(&self, cx: &Cx) -> Div {
        let p = self.palette();
        let initializing = self.busy("get_app_distribution")
            || self.busy("get_install_language")
            || (self.updates.checked.is_null()
                && self.busy("native_preferences")
                && self.updates.failure.is_empty());
        let checking = self.checking_update() || initializing;
        let downloading = self.busy("stage_app_update");
        let exiting = self.exiting();
        let mut body = self.column().gap_4().p_5().w_full();
        let mut actions = self
            .row()
            .justify_end()
            .flex_shrink_0()
            .px_5()
            .py_4()
            .border_t_1()
            .border_color(rgb(p.line));
        if let Some(status) = self.activity(cx) {
            body = body.child(status);
        }
        if (checking || downloading) && !self.updates.channel.is_empty() {
            body = body.child(self.sub(&self.updates.channel));
        }
        if self.updates.recovery.is_some() {
            body = body.child(self.recovery(cx));
        } else if self.updates.staged {
            body = body.child(self.update_notes(&self.updates.checked["update"], cx));
        }
        if exiting || downloading || checking {
            let label = if self.busy("open_app_update_website_and_exit") {
                "update.openingWebsite"
            } else if self.busy("apply_staged_app_update") {
                "update.applyingUpdate"
            } else if exiting || initializing {
                "common.loading"
            } else if downloading {
                "update.downloadingInstaller"
            } else {
                "update.checking"
            };
            body = body.child(
                self.row()
                    .gap_3()
                    .child(Spinner::new().color(rgb(p.accent).into()))
                    .child(self.heading(label).text_sm()),
            );
        }
        if !exiting {
            actions = actions.child(self.button("update.quit", cx, Self::quit));
            if !downloading
                && !initializing
                && self.updates.checked["update"].is_null()
                && self.updates.recovery.is_none()
                && !self.updates.pending_installer
            {
                body = body.child(self.region_buttons(cx));
            }
            if !checking
                && !downloading
                && !self.updates.staged
                && self.updates.recovery.is_none()
                && !self.updates.failure.is_empty()
            {
                body = body.child(
                    self.row()
                        .flex_nowrap()
                        .items_start()
                        .rounded_lg()
                        .p_3()
                        .bg(p.tint(p.danger))
                        .child(glyph("circle-alert", p.danger))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_sm()
                                .text_color(rgb(p.danger))
                                .child(crate::locale::backend_message(
                                    &self.prefs.locale,
                                    &self.updates.failure,
                                )),
                        ),
                );
            }
            if self.may_exit_to_website() {
                body = body.child(self.sub("update.downloadAndExitHelp"));
                actions = actions.child(self.action_button(
                    "external-link",
                    "update.goToWebsite",
                    cx,
                    |ui, _, c| {
                        ui.request_exit(exit::Exit::Website, c);
                    },
                ));
            }
            if self.updates.staged {
                actions = actions.child(
                    self.primary_button("download", "update.applyNow", cx, |ui, _, c| {
                        ui.request_exit(exit::Exit::Install, c);
                    })
                    .debug_selector(|| "update-install".into()),
                );
            } else if !checking && !downloading && self.updates.recovery.is_none() {
                actions = actions.child(
                    self.primary_button("refresh-cw", "update.retryOnline", cx, |ui, _, _| {
                        ui.check_update(true, None);
                    })
                    .debug_selector(|| "update-retry".into()),
                );
            }
        }
        let header = self
            .row()
            .flex_nowrap()
            .gap_3()
            .px_5()
            .py_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(p.line))
            .child(img(self.icon.clone()).size_10().rounded_lg())
            .child(
                self.column()
                    .gap_1()
                    .flex_1()
                    .child(self.heading("update.managerUpdate").text_lg())
                    .child(self.sub("OC2ModHub").text_xs()),
            )
            .when(!self.updates.version.is_empty(), |row| {
                row.child(self.badge(&self.updates.version, p.muted))
            });
        self.card()
            .w(px(680. * self.zoom().clamp(0.9, 1.45)))
            .max_w(relative(0.94))
            .max_h(relative(0.90))
            .shadow_lg()
            .p_0()
            .gap_0()
            .child(header)
            .child(
                div()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id(self.update_stage())
                    .child(body),
            )
            .when(!exiting, |card| card.child(actions))
    }
}
