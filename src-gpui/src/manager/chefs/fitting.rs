//! A fitting session keeps assignment and shared hat privacy separate from
//! the editor draft. Applying both is one undo step. Dismissal drops both.
use super::*;

pub(super) struct Picker {
    targets: Vec<String>,
    pub(super) selected: String,
    private: BTreeSet<String>,
    search: Entity<InputState>,
}

impl Editor {
    pub(in crate::manager) fn fitting(&self) -> bool {
        self.picker.is_some()
    }

    pub(in crate::manager) fn close_fitting(&mut self) {
        self.picker = None;
        self.active.clear();
        self.generation += 1;
        self.portrait = None;
        self.scene = None;
        self.rotating = None;
        self.rendering = false;
    }
}

impl Manager {
    pub(in crate::manager) fn select_chef(&mut self, id: String, w: &mut Window, c: &mut Cx) {
        self.try_hats(vec![id], w, c);
    }

    pub(super) fn try_hats(&mut self, targets: Vec<String>, w: &mut Window, c: &mut Cx) {
        let Some(id) = targets.first().cloned() else {
            return;
        };
        if !list(&self.chef.snapshot["chefs"])
            .iter()
            .any(|item| item["id"] == id)
        {
            return;
        }
        let placeholder = self.tr("diychef.hatSearch");
        let search = c.new(|c| InputState::new(w, c).placeholder(placeholder));
        c.subscribe(&search, |_, _, event: &InputEvent, c| {
            if matches!(event, InputEvent::Change) {
                c.notify();
            }
        })
        .detach();
        let selected = if self
            .chef
            .draft
            .hat_bindings
            .get(&id)
            .is_some_and(|h| h["kind"] == "unresolved")
        {
            String::new()
        } else {
            self.chef.draft.hat(&id).to_owned()
        };
        self.chef.active = id;
        self.chef.picker = Some(Picker {
            targets,
            selected,
            search,
            private: self.chef.draft.private_hat_ids.clone(),
        });
        self.preview_fitting();
    }

    pub(in crate::manager) fn focus_hat_search(&self, w: &mut Window, c: &mut Cx) {
        if let Some(picker) = &self.chef.picker {
            picker.search.update(c, |s, c| s.focus(w, c));
        }
    }

    fn hat_label(&self, hat: &Value) -> String {
        self.tr(match (text(&hat["kind"]), text(&hat["config_value"])) {
            ("auto", _) => "diychef.hatAuto",
            ("none", _) => "diychef.hatNone",
            ("native", "Fancy") => "diychef.hatFancy",
            ("native", "Santa") => "diychef.hatSanta",
            ("native", "Baseballcap") => "diychef.hatBaseball",
            _ => text(&hat["display_name"]),
        })
    }

    fn apply_fitting(&mut self, assign: bool) {
        if self.chef.read_only() || self.chef.stale || self.chef_busy() {
            return;
        }
        let Some(picker) = self.chef.picker.as_ref() else {
            return;
        };
        if assign
            && !list(&self.chef.snapshot["hats"])
                .iter()
                .any(|hat| hat["id"] == picker.selected && usable(hat))
        {
            self.report("diychef.invalidResource", true);
            return;
        }
        let targets = picker.targets.clone();
        let selected = picker.selected.clone();
        let private = picker.private.clone();
        match self.chef.edit(|draft, _| {
            draft.private_hat_ids = private;
            if assign {
                draft.set_hat(&targets, &selected);
            }
        }) {
            Ok(()) => self.chef.close_fitting(),
            Err(tag) => self.report(tag, true),
        }
    }

    fn hat_list(&self, picker: &Picker, cx: &Cx) -> Div {
        let p = self.palette();
        let query = picker.search.read(cx).value().trim().to_lowercase();
        let privacy = yes(&self.chef.snapshot["target"]["supports_privacy"]);
        let mut rows = self.column().gap_2().pr_2().pb_1();
        let mut found = false;
        for hat in list(&self.chef.snapshot["hats"]) {
            let name = self.hat_label(hat);
            if !query.is_empty()
                && ![
                    &name,
                    text(&hat["display_name"]),
                    text(&hat["config_value"]),
                ]
                .iter()
                .any(|value| value.to_lowercase().contains(&query))
            {
                continue;
            }
            found = true;
            let id = text(&hat["id"]).to_owned();
            let selected = id == picker.selected;
            let valid = usable(hat);
            let color = if selected { p.accent } else { p.muted };
            let hint = if !valid {
                "diychef.invalidResource"
            } else if hat["kind"] == "auto" {
                "diychef.hatAutoHint"
            } else {
                ""
            };
            let mut row = self
                .row()
                .flex_nowrap()
                .w_full()
                .min_h(rems(2.75))
                .gap_2()
                .flex_shrink_0()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(rgb(if selected { p.accent } else { p.line }))
                .when(selected, |r| r.bg(p.tint(p.accent)))
                .child(glyph(
                    if selected { "circle-check" } else { "circle" },
                    color,
                ))
                .child(
                    self.column()
                        .gap_0()
                        .flex_1()
                        .child(div().text_sm().child(name.clone()))
                        .when(!hint.is_empty(), |text| {
                            text.child(self.sub(hint).text_xs())
                        }),
                );
            if privacy
                && !self.chef.read_only()
                && chef_draft::can_save_hat_privacy(&self.chef.snapshot, hat)
            {
                let key = id.clone();
                let locked = picker.private.contains(&id);
                let label = self.tr("diychef.hatPrivacy").replace("{name}", &name);
                row = row.child(
                    self.tool(
                        if locked { "lock" } else { "lock-open" },
                        &label,
                        cx,
                        move |ui, _, _| {
                            if let Some(state) = &mut ui.chef.picker
                                && !state.private.remove(&key)
                            {
                                state.private.insert(key.clone());
                            }
                        },
                    )
                    .debug_selector(|| format!("hat-lock-{id}")),
                );
            }
            if valid {
                let key = id.clone();
                rows = rows.child(
                    self.interactive_row(row, &name, cx, move |ui, _, _| {
                        if let Some(state) = &mut ui.chef.picker
                            && state.selected != key
                        {
                            state.selected = key.clone();
                            ui.preview_fitting();
                        }
                    })
                    .aria_selected(selected)
                    .debug_selector(|| format!("hat-{id}")),
                );
            } else {
                rows = rows.child(row.opacity(0.55));
            }
        }
        if !found {
            rows = rows.child(self.sub("diychef.noHats"));
        }
        self.column()
            .flex_1()
            .min_h_0()
            .child(
                Input::new(&picker.search)
                    .prefix(glyph("search", p.muted))
                    .cleanable(true),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id("hat-list")
                    .child(rows),
            )
    }

    fn fitting_portrait(&self, cx: &Cx) -> Div {
        let p = self.palette();
        let mut stage = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .rounded_xl()
            .overflow_hidden()
            .bg(linear_gradient(
                155.,
                linear_color_stop(p.tint(p.accent), 0.),
                linear_color_stop(rgb(p.body), 0.9),
            ));
        if let Some(picture) = &self.chef.portrait {
            stage = stage
                .child(
                    div()
                        .id("chef-preview")
                        .flex()
                        .min_h_0()
                        .flex_1()
                        .w_full()
                        .cursor_move()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|ui, e: &MouseDownEvent, _, _| {
                                ui.chef.rotating = Some(e.position.x);
                            }),
                        )
                        .on_mouse_move(cx.listener(|ui, e: &MouseMoveEvent, w, c| {
                            if e.dragging()
                                && let Some(last) = ui.chef.rotating
                            {
                                ui.chef.rotating = Some(e.position.x);
                                ui.turn_chef(f32::from(e.position.x - last) * 0.8, w, c);
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|ui, _, _, _| ui.chef.rotating = None),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|ui, _, _, _| ui.chef.rotating = None),
                        )
                        .child(
                            img(picture.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .child(
                    self.row()
                        .justify_center()
                        .pb_2()
                        .child(
                            self.tool("rotate-ccw", "diychef.rotateHint", cx, |ui, w, c| {
                                ui.turn_chef(-30., w, c)
                            }),
                        )
                        .child(self.sub("diychef.rotateHint").text_xs())
                        .child(
                            self.tool("rotate-cw", "diychef.rotateHint", cx, |ui, w, c| {
                                ui.turn_chef(30., w, c)
                            }),
                        ),
                );
        } else if self.fitting_loading() {
            stage = stage.child(self.sub("common.loading"));
        } else {
            stage = stage
                .gap_3()
                .child(glyph("chef-hat", p.muted).size_10())
                .child(self.sub("diychef.previewUnavailable"))
                .child(
                    self.action_button("refresh-cw", "diychef.retry", cx, |ui, _, _| {
                        ui.preview_fitting()
                    }),
                );
        }
        stage
    }

    fn fitting_loading(&self) -> bool {
        self.chef.rendering
            || self.busy("get_diychef_preview")
            || self.busy("read_diychef_preview_asset")
    }

    pub(in crate::manager) fn fitting_modal(&self, window: &Window, cx: &Cx) -> Option<Div> {
        let picker = self.chef.picker.as_ref()?;
        let chef = &self.chef;
        let p = self.palette();
        let multiple = picker.targets.len() > 1;
        let item = list(&chef.snapshot["chefs"])
            .iter()
            .find(|v| v["id"] == chef.active)?;
        let title = self
            .tr(if multiple {
                "diychef.bulkHatTitle"
            } else {
                "diychef.hatTitle"
            })
            .replace("{name}", text(&item["display_name"]));
        let valid = list(&chef.snapshot["hats"])
            .iter()
            .any(|hat| hat["id"] == picker.selected && usable(hat));
        let editable = !chef.read_only() && !chef.stale && !self.chef_busy();
        let mut actions = self.row().justify_end().child(
            self.button("diychef.cancel", cx, |ui, _, _| ui.chef.close_fitting())
                .debug_selector(|| "hat-cancel".into()),
        );
        if editable && picker.private != chef.draft.private_hat_ids {
            actions = actions.child(
                self.action_button("lock", "diychef.hatApplyPrivacyOnly", cx, |ui, _, _| {
                    ui.apply_fitting(false)
                })
                .debug_selector(|| "hat-privacy-only".into()),
            );
        }
        if editable && valid {
            let caption = if multiple {
                "diychef.hatApplyAll"
            } else if !self.fitting_loading() && chef.portrait.is_none() {
                "diychef.hatApplyWithoutPreview"
            } else {
                "diychef.hatApply"
            };
            actions = actions.child(
                self.primary_button("check", caption, cx, |ui, _, _| ui.apply_fitting(true))
                    .debug_selector(|| "hat-apply".into()),
            );
        }
        let mut notes = self.column().gap_1();
        if multiple {
            notes = notes.child(self.sub("diychef.bulkHatHint").text_xs());
        } else if chef.draft.position(&chef.active).is_none() {
            notes = notes.child(self.sub("diychef.hatDisabledHint").text_xs());
        }
        if yes(&chef.snapshot["target"]["supports_privacy"]) {
            notes = notes.child(
                self.sub(if multiple {
                    "diychef.hatPrivacyShared"
                } else {
                    "diychef.hatSinglePrivacyHint"
                })
                .text_xs(),
            );
        }
        if chef.stale {
            notes = notes.child(self.sub("diychef.staleScan").text_color(rgb(p.danger)));
        }
        if let Some(value) = chef
            .draft
            .hat_bindings
            .get(&chef.active)
            .filter(|v| v["kind"] == "unresolved")
        {
            notes = notes.child(
                self.sub(
                    &self
                        .tr("diychef.currentUnknownHat")
                        .replace("{name}", text(&value["raw_value"])),
                ),
            );
        }
        let compact = f32::from(window.viewport_size().width) / self.zoom() < 690.;
        let body = self
            .column()
            .gap_3()
            .child(
                div()
                    .flex()
                    .w_full()
                    .gap_4()
                    .h(px(if compact {
                        620.
                    } else {
                        335. * self.zoom().clamp(0.9, 1.4)
                    }))
                    .when(compact, |r| r.flex_col())
                    .child(self.fitting_portrait(cx))
                    .child(self.hat_list(picker, cx)),
            )
            .child(notes);
        let panel = self
            .card()
            .id("fitting")
            .tutorial_target(self, "diychef-hats")
            .occlude()
            .w(px(820. * self.zoom().clamp(0.9, 1.4)))
            .max_w(relative(0.94))
            .max_h(relative(0.92))
            .gap_4()
            .shadow_xl()
            .child(
                self.row()
                    .flex_nowrap()
                    .gap_3()
                    .child(glyph("chef-hat", p.accent).size_6())
                    .child(self.heading(&title).flex_1().min_w_0().text_lg())
                    .child(self.tool("x", "nav.close", cx, |ui, _, _| ui.chef.close_fitting())),
            )
            .child(
                div()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id("hat-body")
                    .child(body),
            )
            .child(actions);
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x060911a6))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("hat-shield")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_click(cx.listener(|ui, _, _, c| {
                            ui.chef.close_fitting();
                            c.stop_propagation();
                            c.notify();
                        })),
                )
                .child(panel),
        )
    }
}
