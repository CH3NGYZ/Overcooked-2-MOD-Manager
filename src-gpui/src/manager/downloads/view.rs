use super::*;
use controls::glyph;
use std::time::Instant;

impl Manager {
    pub(super) fn download_toggle(
        &self,
        label: &str,
        open: bool,
        cx: &Cx,
        toggle: impl Fn(&mut Transfer) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        let row = self
            .row()
            .gap_2()
            .w_full()
            .py_1()
            .rounded_md()
            .flex_nowrap()
            .child(glyph(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                p.muted,
            ))
            .child(div().flex_1().text_sm().child(label.to_owned()));
        let job = self.transfer.as_ref().map(|s| s.id);
        self.interactive_row(row, label, cx, move |ui, _, _| {
            if let Some(state) = ui.transfer.as_mut().filter(|s| Some(s.id) == job) {
                toggle(state)
            }
        })
        .aria_expanded(open)
    }

    fn route_row(&self, id: u64, race: &Value, source: &Value, cx: &Cx) -> Div {
        let p = self.palette();
        let primary = source["id"] == race["primary_id"];
        let locked = source["id"] == race["locked_id"];
        let name = progress::route(self, source);
        let phase = match text(&source["phase"]) {
            "downloading" => progress::speed(self, source),
            "failed" if locked => self.tr("tools.downloadRace.lockedFailed"),
            phase => self.tr(&format!("tools.downloadRace.{phase}")),
        };
        let mut heading = self
            .row()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(name.clone()),
            )
            .when(locked || primary, |row| {
                row.child(self.badge(
                    if locked {
                        "tools.downloadRace.locked"
                    } else {
                        "tools.downloadRace.preferred"
                    },
                    p.accent,
                ))
            })
            .when(yes(&source["history_preferred"]), |row| {
                row.child(self.badge("tools.downloadRace.historyPreferred", p.muted))
            })
            .child(div().flex_1());
        for action in controls(race, source) {
            let index = matches!(action, "lock" | "requeue").then(|| source["id"].clone());
            let key = text(&race["id"]).to_owned();
            let args = json!({"id":key,"action":action,"source":index});
            let icon = match action {
                "lock" => "lock",
                "unlock" => "lock-open",
                _ => "refresh-cw",
            };
            let label = format!("tools.downloadRace.{action}");
            let selector = format!("download-{action}-{}", source["id"]);
            let busy = self.busy("control_download_race")
                || self.busy("cancel_download")
                || self.transfer.as_ref().is_some_and(|s| s.cancelled);
            let control = self
                .tool(icon, &label, cx, move |ui, _, _| {
                    ui.control_route(id, &key, args.clone())
                })
                .p_1()
                .debug_selector(move || selector)
                .when(busy, |el| el.opacity(0.4));
            heading = heading.child(control);
        }
        let status = self
            .row()
            .flex_nowrap()
            .gap_2()
            .when(source["phase"] != "queued", |row| {
                let amount = progress::amount(self, source);
                let fraction = progress::fraction(source).unwrap_or_default();
                row.child(
                    self.meter(fraction)
                        .id(SharedString::from(format!(
                            "route-{}-{}",
                            text(&race["id"]),
                            source["id"]
                        )))
                        .flex_1()
                        .role(Role::ProgressIndicator)
                        .aria_label(name)
                        .aria_value(amount.clone()),
                )
                .child(self.sub(&amount).text_xs())
            })
            .child(self.sub(&phase).text_xs());
        self.column()
            .gap_1()
            .py_2()
            .border_t_1()
            .border_color(rgb(p.line))
            .child(heading)
            .child(status)
            .when_some(
                source["error"].as_str().filter(|s| !s.is_empty()),
                |row, error| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.danger))
                            .child(crate::locale::backend_message(&self.prefs.locale, error)),
                    )
                },
            )
    }

    pub(super) fn race_details(&self, id: u64, progress: &Value, cx: &Cx) -> Option<Div> {
        let race = &progress["race"];
        let key = race["id"].as_str()?;
        let order = self.transfer.as_ref()?.routes.get(key)?;
        let rows = order.rows(race, Instant::now());
        let waiting = race["waiting"].as_u64().unwrap_or_default();
        let mut panel = self
            .column()
            .gap_1()
            .child(
                self.row()
                    .gap_2()
                    .child(self.heading("tools.downloadRace.heading").text_sm())
                    .child(
                        self.sub(&format!("tools.downloadRace.active?count={}", rows.active))
                            .text_xs(),
                    )
                    .when(waiting > 0, |row| {
                        let tag = if race["locked_id"].is_null() {
                            "waiting"
                        } else {
                            "paused"
                        };
                        row.child(
                            self.sub(&format!("tools.downloadRace.{tag}?count={waiting}"))
                                .text_xs(),
                        )
                    }),
            )
            .children(
                rows.live
                    .iter()
                    .map(|source| self.route_row(id, race, source, cx)),
            );
        if rows.can_expand() {
            let key = key.to_owned();
            let label = if order.expanded {
                self.tr("tools.downloadRace.collapse")
            } else {
                self.tr(&format!("tools.downloadRace.expand?count={}", rows.count))
            };
            panel = panel.child(
                self.download_toggle(&label, order.expanded, cx, move |state| {
                    if let Some(order) = state.routes.get_mut(&key) {
                        order.expanded = !order.expanded
                    }
                }),
            );
        }
        if !rows.retired.is_empty() {
            let key = key.to_owned();
            let mut labels = vec![self.tr(if order.show_retired {
                "tools.downloadRace.collapseRetired"
            } else {
                "tools.downloadRace.expandRetired"
            })];
            for phase in ["failed", "slow"] {
                let count = rows.retired.iter().filter(|s| s["phase"] == phase).count();
                if count > 0 {
                    labels.push(self.tr(&format!("tools.downloadRace.{phase}Count?count={count}")));
                }
            }
            panel = panel.child(self.download_toggle(
                &labels.join(" · "),
                order.show_retired,
                cx,
                move |state| {
                    if let Some(order) = state.routes.get_mut(&key) {
                        order.show_retired = !order.show_retired
                    }
                },
            ));
            if order.show_retired {
                panel = panel.children(
                    rows.retired
                        .iter()
                        .map(|source| self.route_row(id, race, source, cx)),
                );
            }
        }
        Some(panel)
    }

    pub(super) fn volume_details(&self, id: u64, progress: &Value, cx: &Cx) -> Option<Div> {
        let volumes = list(&progress["volumes"]);
        if volumes.is_empty() {
            return None;
        }
        let done = volumes.iter().filter(|v| v["state"] == "completed").count();
        let show = self.transfer.as_ref()?.volumes
            || volumes
                .iter()
                .any(|v| v["progress"]["phase"] == "locked_failed");
        let label = self.tr(&format!(
            "tools.volumeSummary?done={done}&total={}",
            volumes.len()
        ));
        let mut panel = self.column().gap_2().child(
            self.download_toggle(&label, show, cx, |state| state.volumes = !state.volumes)
                .debug_selector(|| "download-volumes".into()),
        );
        if show {
            for volume in volumes {
                let p = &volume["progress"];
                let status = match (text(&volume["state"]), text(&p["phase"])) {
                    (_, "locked_failed") => "tools.downloadRace.lockedFailed".to_owned(),
                    ("downloading", phase @ ("connecting" | "verifying")) => {
                        format!("tools.downloadRace.{phase}")
                    }
                    (state, _) => format!("tools.volumeState.{state}"),
                };
                let mut row = self
                    .row()
                    .flex_nowrap()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_sm()
                            .truncate()
                            .child(text(&volume["name"]).to_owned()),
                    )
                    .child(self.sub(&status).text_xs());
                if let Some(retry) = volume["retry"].as_u64().filter(|n| *n > 0) {
                    row = row.child(
                        self.sub(&format!("tools.volumeRetry?count={retry}"))
                            .text_xs(),
                    );
                }
                panel = panel.child(row).child(self.progress_stats(p));
                if !yes(&p["finished"])
                    && (volume["state"] == "downloading" || p["phase"] == "locked_failed")
                {
                    panel = panel.children(self.race_details(id, p, cx));
                }
            }
        }
        Some(panel)
    }

    pub(in crate::manager) fn transaction_transfer(
        &self,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<Stateful<Div>> {
        let state = self
            .transfer
            .as_ref()
            .filter(|state| self.changes.job == Some(state.id))?;
        let job = self.pending.get(&state.id)?;
        let progress = transfer::current(job.command, &job.progress)?;
        let p = self.palette();
        Some(
            self.column()
                .id("download-panel")
                .debug_selector(|| "download-panel".into())
                .track_focus(&state.focus)
                .min_w_0()
                .p_3()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.line))
                .child(
                    self.row()
                        .min_w_0()
                        .child(glyph("download", p.accent))
                        .child(self.heading(&state.file).min_w_0().flex_1().truncate())
                        .child(self.download_cancel_control(state.id, cx)),
                )
                .child(self.progress_body(state.id, progress, window, cx)),
        )
    }

    fn download_cancel_control(&self, id: u64, cx: &Cx) -> Stateful<Div> {
        self.tool("x", "common.cancelDownload", cx, move |ui, w, c| {
            ui.cancel_download(id, w, c)
        })
        .debug_selector(|| "download-cancel".into())
        .when(
            self.busy("cancel_download") || self.transfer.as_ref().is_some_and(|s| s.cancelled),
            |el| el.opacity(0.4),
        )
    }

    fn download_panel(
        &self,
        opacity: f32,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<Stateful<Div>> {
        let state = self.transfer.as_ref()?;
        let id = state.id;
        let job = self.pending.get(&id)?;
        let progress = transfer::current(job.command, &job.progress)?;
        let p = self.palette();
        let busy = self.busy("cancel_download") || state.cancelled;
        let title = if busy {
            "download.cancelling"
        } else {
            progress::title(text(&progress["phase"]))
        };
        let title_opacity = motion::content_opacity("download-phase", (id, title), window, cx);
        let title = self.tr(title);
        let heading = self
            .row()
            .flex_nowrap()
            .gap_3()
            .px_5()
            .py_4()
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_10()
                    .rounded_lg()
                    .bg(p.tint(p.accent))
                    .flex_shrink_0()
                    .child(glyph("download", p.accent).size_6()),
            )
            .child(
                self.column()
                    .flex_1()
                    .gap_1()
                    .child(self.heading(&title).truncate().opacity(title_opacity))
                    .when(!state.file.is_empty(), |col| {
                        col.child(self.sub(&state.file).text_xs().truncate())
                    }),
            )
            .when_some(progress::fraction(progress), |row, value| {
                row.child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.accent))
                        .child(format!("{:.1}%", 100. * value)),
                )
            })
            .child(self.download_cancel_control(id, cx));
        let body = self
            .progress_body(id, progress, window, cx)
            .px_5()
            .pb_5()
            .opacity(opacity)
            .when(!state.error.is_empty(), |col| {
                col.child(
                    div()
                        .text_sm()
                        .text_color(rgb(p.danger))
                        .child(state.error.clone()),
                )
            });
        Some(
            self.card()
                .p_0()
                .gap_0()
                .shadow_xl()
                .w(px(480. * self.zoom()))
                .max_w(relative(0.94))
                .max_h(relative(0.90))
                .id("download-panel")
                .debug_selector(|| "download-panel".into())
                .occlude()
                .role(Role::Dialog)
                .aria_label(title)
                .track_focus(&state.focus)
                .child(heading)
                .child(
                    div()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .id(("download-body", id))
                        .child(body),
                ),
        )
    }

    pub(in crate::manager) fn busy_panel(
        &self,
        progress: f32,
        opacity: f32,
        scrim: Option<Div>,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let layer = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .children(scrim)
            .child(
                div()
                    .id("busy-shield")
                    .debug_selector(|| "busy-shield".into())
                    .absolute()
                    .inset_0()
                    .occlude(),
            );
        let surface = motion::Surface::Modal;
        if let Some(download) = self.download_panel(opacity, window, cx) {
            layer.child(surface.panel(download, progress, None))
        } else {
            let content = self
                .activity(cx)
                .unwrap_or_else(|| self.sub("common.loading"));
            let panel = self
                .card()
                .shadow_xl()
                .w(px(690.))
                .max_w(relative(0.92))
                .max_h(relative(0.90))
                .debug_selector(|| "job-progress".into())
                .child(
                    div()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .id("job-progress")
                        .child(content.opacity(opacity)),
                );
            layer.child(surface.panel(panel, progress, None))
        }
    }
}
