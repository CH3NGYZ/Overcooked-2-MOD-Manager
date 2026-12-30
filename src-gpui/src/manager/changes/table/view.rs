use super::*;

const RESOURCE_TOGGLE: &str = "change-resources-toggle";

impl Manager {
    pub(in crate::manager) fn paint_change_risks(
        &self,
        review: &ChangeReview,
    ) -> Option<Stateful<Div>> {
        if review.risks.is_empty() {
            return None;
        }
        let p = self.palette();
        Some(
            self.row()
                .id("change-risk-summary")
                .flex_nowrap()
                .items_start()
                .flex_shrink_0()
                .mx_5()
                .mt_4()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(p.tint(p.danger))
                .text_sm()
                .debug_selector(|| "change-risk-summary".into())
                .child(controls::glyph("triangle-alert", p.danger).mt(px(2.)))
                .child(
                    self.column()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .children(review.risks.iter().map(|line| {
                            words(line)
                                .font_weight(FontWeight::MEDIUM)
                                .debug_selector(|| format!("change-risk: {line}"))
                        })),
                ),
        )
    }

    pub(in crate::manager) fn paint_change_review(
        &self,
        review: &ChangeReview,
        resources_open: bool,
        live: bool,
        cx: &Cx,
    ) -> Div {
        let p = self.palette();
        let mut view = self.column().w_full().min_w_0().gap_3().text_sm();
        if !review.projects.is_empty() || !review.more.is_empty() {
            view = view.child(
                self.column()
                    .id("change-summary")
                    .role(Role::List)
                    .aria_label(review.title.clone())
                    .min_w_0()
                    .gap_2()
                    .debug_selector(|| "change-summary".into())
                    .children(review.projects.iter().enumerate().map(|(index, project)| {
                        self.row()
                            .id(("change-project", index))
                            .role(Role::ListItem)
                            .min_w_0()
                            .gap_x_2()
                            .gap_y_1()
                            .debug_selector(move || format!("change-project-{index}"))
                            .when(!project.action.is_empty(), |row| {
                                row.child(
                                    self.badge(
                                        &project.action,
                                        if project.disruptive {
                                            p.danger
                                        } else {
                                            p.accent
                                        },
                                    )
                                    .debug_selector(
                                        move || format!("change-project-action-{index}"),
                                    ),
                                )
                            })
                            .child(words(&project.name).font_weight(FontWeight::SEMIBOLD))
                            .when(!project.version.is_empty(), |row| {
                                row.child(words(&project.version).text_color(rgb(p.muted)))
                            })
                            .when(project.remains_disabled, |row| {
                                row.child(self.sub("modChanges.remainsDisabled"))
                            })
                    }))
                    .when(!review.more.is_empty(), |summary| {
                        summary.child(words(&review.more).text_color(rgb(p.muted)))
                    }),
            );
        }
        view = view.children(review.notes.iter().map(|line| words(line)));
        if review.has_resources() {
            view = view.child(self.resource_disclosure(review, resources_open, live, cx));
        } else if review.projects.is_empty()
            && review.more.is_empty()
            && review.notes.is_empty()
            && !review.empty.is_empty()
        {
            view = view.child(words(&review.empty).text_color(rgb(p.muted)));
        }
        view
    }

    fn resource_disclosure(&self, review: &ChangeReview, open: bool, live: bool, cx: &Cx) -> Div {
        let p = self.palette();
        let row = self
            .row()
            .flex_nowrap()
            .w_full()
            .min_h_9()
            .px_3()
            .py_2()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(controls::glyph(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                p.muted,
            ))
            .child(
                words(&review.resources.title)
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM),
            );
        let disclosure = self
            .column()
            .min_w_0()
            .gap_0()
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.line));
        let disclosure = if live {
            let toggle = self.change_resource_toggle();
            disclosure.child(
                self.interactive_row(row, &review.resources.title, cx, move |ui, _, _| toggle(ui))
                    .tab_index(0)
                    .focus_visible(move |style| style.border_color(rgb(p.accent)))
                    .aria_expanded(open)
                    .debug_selector(|| RESOURCE_TOGGLE.into())
                    .tutorial_target(self, RESOURCE_TOGGLE),
            )
        } else {
            disclosure.child(row)
        };
        // Not hidden with CSS: paths and file rows do not exist in the tree
        // until this specific snapshot is opened by the user.
        disclosure.when(open, |disclosure| {
            disclosure.child(
                self.column()
                    .id("change-resources")
                    .role(Role::List)
                    .min_w_0()
                    .gap_0()
                    .debug_selector(|| "change-resources".into())
                    .children(
                        review
                            .resources
                            .rows
                            .iter()
                            .enumerate()
                            .map(|(index, resource)| {
                                self.column()
                                    .id(("change-resource", index))
                                    .role(Role::ListItem)
                                    .min_w_0()
                                    .gap_1()
                                    .px_3()
                                    .py_2()
                                    .border_t_1()
                                    .border_color(rgb(p.line))
                                    .child(
                                        words(&resource.action)
                                            .font_weight(FontWeight::MEDIUM)
                                            .debug_selector(move || {
                                                format!("change-resource-action-{index}")
                                            }),
                                    )
                                    .when(!resource.from.is_empty(), |row| {
                                        row.child(words(&resource.from).text_color(rgb(p.muted)))
                                            .child("→")
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .debug_selector(move || {
                                                format!("change-resource-path-{index}")
                                            })
                                            .child(
                                                words(&resource.path)
                                                    .text_color(rgb(p.muted))
                                                    .debug_selector(|| {
                                                        format!(
                                                            "change-resource-text: {}",
                                                            resource.path
                                                        )
                                                    }),
                                            ),
                                    )
                                    .children(resource.facts.iter().map(|(label, detail)| {
                                        self.column()
                                            .gap_0()
                                            .min_w_0()
                                            .child(words(label))
                                            .when(!detail.is_empty(), |row| {
                                                row.child(words(detail).text_color(rgb(p.muted)))
                                            })
                                    }))
                            }),
                    ),
            )
        })
    }
}
