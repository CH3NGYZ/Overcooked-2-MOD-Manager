//! Paint cached plan evidence and request-scoped status in the review body.
use super::*;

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
            div()
                .id("change-risk-summary")
                .flex_shrink_0()
                .px_5()
                .py_2()
                .border_b_1()
                .border_color(rgb(p.line))
                .bg(p.tint(p.danger))
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .debug_selector(|| "change-risk-summary".into())
                .children(
                    review
                        .risks
                        .iter()
                        .map(|line| words(line).debug_selector(|| format!("change-risk: {line}"))),
                ),
        )
    }

    pub(in crate::manager) fn paint_change_review(
        &self,
        review: &ChangeReview,
        progress: Option<&Value>,
        executing: bool,
    ) -> Div {
        let progress = progress.filter(|p| {
            !review.plan_id.is_empty()
                && field(p, "plan_id") == review.plan_id
                && (!executing || p.get("stage").is_none())
        });
        let application = progress.is_some_and(|p| p.get("stage").is_none());
        let items: HashMap<_, _> = progress
            .into_iter()
            .flat_map(|p| list(&p["items"]))
            .map(|i| {
                (
                    (
                        field(i, "node_id"),
                        field(
                            i,
                            if application {
                                "member_key"
                            } else {
                                "candidate_id"
                            },
                        ),
                    ),
                    field(i, "stage"),
                )
            })
            .collect();
        let p = self.palette();
        let mut view = self.column().w_full().min_w_0().gap_3().text_sm();
        if !review.rows.is_empty() {
            let header = div()
                .id("change-table-header")
                .role(Role::Row)
                .flex()
                .w_full()
                .py_2()
                .bg(rgb(p.tile))
                .debug_selector(|| "change-table-header".into())
                .children(review.columns.iter().enumerate().map(|(i, name)| {
                    cell(i, true)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(words(name))
                }));
            let table = div()
                .id("change-table")
                .role(Role::Table)
                .aria_label(review.title.clone())
                .w_full()
                .min_w_0()
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.line))
                .overflow_hidden()
                .debug_selector(|| "change-table".into())
                .child(header)
                .children(review.rows.iter().enumerate().map(|(index, row)| {
                    let status = if !row.blocked.is_empty() {
                        row.blocked.as_str()
                    } else if let Some((id, member)) = &row.status_key {
                        let stage = if application {
                            items.get(&(id.as_str(), member.as_deref().unwrap_or_default()))
                        } else {
                            row.candidate
                                .as_deref()
                                .and_then(|candidate| items.get(&(id.as_str(), candidate)))
                        };
                        let stages = if application { 5..11 } else { 0..5 };
                        let fallback = row
                            .candidate
                            .as_ref()
                            .filter(|_| !executing)
                            .map(|_| if review.prepared { 3 } else { 11 });
                        stage
                            .and_then(|stage| stages.into_iter().find(|&i| STAGES[i].0 == *stage))
                            .or(fallback)
                            .map(|i| review.stages[i].as_str())
                            .unwrap_or_default()
                    } else {
                        ""
                    };
                    div()
                        .id(("change-row", index))
                        .role(Role::Row)
                        .w_full()
                        .min_w_0()
                        .py_1()
                        .border_t_1()
                        .border_color(rgb(p.line))
                        .debug_selector(move || format!("change-row-{index}"))
                        .child(
                            div()
                                .flex()
                                .w_full()
                                .min_w_0()
                                .child(cell(0, false).child(words(&row.operation)))
                                .child(
                                    cell(1, false)
                                        .text_color(rgb(p.muted))
                                        .child(words(&row.category)),
                                )
                                .child(
                                    cell(2, false)
                                        .when(!row.blocked.is_empty(), |d| {
                                            d.text_color(rgb(p.danger))
                                        })
                                        .child(words(status)),
                                )
                                .child(
                                    cell(3, false)
                                        .pl(px(4. + row.depth.min(4) as f32 * 10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(words(&row.item)),
                                )
                                .child(
                                    cell(4, false)
                                        .text_color(rgb(p.muted))
                                        .child(words(&row.version)),
                                )
                                .child(
                                    cell(5, false)
                                        .children(row.reasons.iter().map(|reason| words(reason))),
                                ),
                        )
                        .children(
                            row.paths
                                .iter()
                                .map(|path| words(path).pl_3().text_color(rgb(p.muted))),
                        )
                }));
            view = view.child(table);
        }
        // The summary is pinned above the table; file and recovery details
        // stay in the body, ahead of the potentially long resource list.
        view = view.children(
            review
                .evidence
                .iter()
                .enumerate()
                .filter(|(_, group)| group.before_resources)
                .map(|(index, group)| group.paint(index, p.line, p.muted)),
        );
        if !review.resources.is_empty() {
            view = view.child(
                self.column()
                    .id("change-resources")
                    .role(Role::Table)
                    .aria_label(review.resource_title.clone())
                    .w_full()
                    .min_w_0()
                    .debug_selector(|| "change-resources".into())
                    .child(words(&review.resource_title).font_weight(FontWeight::SEMIBOLD))
                    .children(review.resources.iter().enumerate().map(|(index, group)| {
                        div()
                            .id(("change-resource", index))
                            .role(Role::Row)
                            .flex()
                            .w_full()
                            .min_w_0()
                            .py_2()
                            .border_t_1()
                            .border_color(rgb(p.line))
                            .debug_selector(move || format!("change-resource-{index}"))
                            .child(
                                div()
                                    .id("resource-action")
                                    .role(Role::Cell)
                                    .flex_shrink_0()
                                    .w(relative(0.15))
                                    .min_w_0()
                                    .px_1()
                                    .debug_selector(|| "change-resource-action".into())
                                    .child(words(&group.action)),
                            )
                            .child(
                                div()
                                    .id("resource-owner")
                                    .role(Role::Cell)
                                    .flex_shrink_0()
                                    .w(relative(0.21))
                                    .min_w_0()
                                    .px_1()
                                    .debug_selector(|| "change-resource-owner".into())
                                    .child(words(&group.owner)),
                            )
                            .child(
                                div()
                                    .id("resource-paths")
                                    .role(Role::Cell)
                                    .flex_shrink_0()
                                    .w(relative(0.64))
                                    .min_w_0()
                                    .px_1()
                                    .debug_selector(|| "change-resource-paths".into())
                                    .children(group.paths.iter().enumerate().map(
                                        |(path_index, (from, path))| {
                                            div()
                                                .id(("change-resource-path", path_index))
                                                .min_w_0()
                                                .pb_1()
                                                .debug_selector(move || {
                                                    format!(
                                                        "change-resource-{index}-path-{path_index}"
                                                    )
                                                })
                                                .when(!from.is_empty(), |d| {
                                                    d.child(words(from)).child("→")
                                                })
                                                .child(words(path))
                                        },
                                    )),
                            )
                    })),
            );
        }
        if review.rows.is_empty() && review.resources.is_empty() && review.evidence.is_empty() {
            view = view.child(words(&review.empty));
        }
        view.children(
            review
                .evidence
                .iter()
                .enumerate()
                .filter(|(_, group)| !group.before_resources)
                .map(|(index, group)| group.paint(index, p.line, p.muted)),
        )
    }
}
