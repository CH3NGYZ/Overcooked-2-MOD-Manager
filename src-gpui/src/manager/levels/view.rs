use super::*;
use controls::glyph;

impl Manager {
    fn level_list(&self, preview: &Preview, cx: &Cx) -> Div {
        let p = self.palette();
        let query = preview.search.read(cx).value().trim().to_lowercase();
        let mut visible = 0;
        let mut choices = self.column().gap_1();
        for (index, level) in preview.levels.iter().enumerate() {
            if !Preview::matches(level, &query) {
                continue;
            }
            visible += 1;
            let selected = preview.selected == index;
            let title = self.title(level);
            let scene = text(&level["scene_name"]);
            let row = self
                .row()
                .flex_nowrap()
                .items_start()
                .w_full()
                .p_3()
                .rounded_lg()
                .gap_3()
                .flex_shrink_0()
                .border_1()
                .border_color(rgb(p.card))
                .when(selected, |row| {
                    row.bg(p.tint(p.accent)).border_color(p.tint(p.accent))
                })
                .child(self.sub(&format!("{:02}", index + 1)).text_xs())
                .child(
                    self.column()
                        .flex_1()
                        .gap_1()
                        .child(
                            self.heading(&title)
                                .text_sm()
                                .when(selected, |row| row.text_color(rgb(p.accent))),
                        )
                        .when(!scene.is_empty(), |column| {
                            column.child(self.sub(scene).text_xs())
                        }),
                );
            choices = choices.child(
                self.interactive_row(row, &title, cx, move |ui, _, _| ui.select_level(index))
                    .aria_selected(selected)
                    .debug_selector(move || format!("level-choice-{index}")),
            );
        }
        if visible == 0 && preview.loading == 0 {
            choices = choices.child(self.sub("levelPreview.noResults"));
        }
        self.column()
            .min_h_0()
            .child(
                Input::new(&preview.search)
                    .prefix(glyph("search", p.muted))
                    .cleanable(true),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id("preview-levels")
                    .child(choices),
            )
    }

    pub(in crate::manager) fn preview_modal(
        &self,
        preview: &Preview,
        window: &Window,
        cx: &Cx,
    ) -> Div {
        let p = self.palette();
        let size = window.viewport_size();
        let width = (f32::from(size.width) * 0.94).min(1220.);
        let narrow = width / self.zoom() < 720.;
        let sidebar = (width * 0.22).clamp(176., 240.);
        let padding = window.rem_size() * 1.25;
        let content_width =
            width - if narrow { 0. } else { sidebar } - f32::from(padding * 2. + px(2.));
        let mut actions = self.row();
        if !preview.notice.is_empty() {
            actions = actions.child(self.sub(&preview.notice));
        }
        if preview.loading > 0 || preview.copying {
            actions = actions.child(self.sub("common.loading"));
        } else {
            if !preview.levels.is_empty() {
                actions = actions.child(self.action_button(
                    "camera",
                    "levelPreview.copyScreenshot",
                    cx,
                    Self::copy_preview,
                ));
            }
            actions =
                actions.child(
                    self.tool("refresh-cw", "levelPreview.retry", cx, |ui, w, c| {
                        let Some(preview) = &ui.preview else { return };
                        if preview.levels.is_empty() {
                            ui.levels(preview.args.clone(), w, c);
                        } else {
                            ui.select_level(preview.selected);
                        }
                    }),
                );
        }
        let bar = self
            .row()
            .justify_between()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(rgb(p.line))
            .child(self.section_title("map", "levelPreview.open"))
            .child(
                actions.child(
                    self.tool("x", "nav.close", cx, |ui, _, _| ui.preview = None)
                        .debug_selector(|| "level-close".into()),
                ),
            );
        let nav = self
            .level_list(preview, cx)
            .p_4()
            .flex_shrink_0()
            .when(!narrow, |nav| {
                nav.h_full()
                    .w(px(sidebar))
                    .border_r_1()
                    .border_color(rgb(p.line))
            })
            .when(narrow, |nav| {
                nav.w_full()
                    .max_h(relative(0.35))
                    .h(px(196.))
                    .border_b_1()
                    .border_color(rgb(p.line))
            });
        let mut detail = self.column().w_full().p(padding);
        for error in &preview.errors {
            detail = detail.child(self.sub(error).text_color(rgb(p.danger)));
        }
        if !preview.levels.is_empty() {
            detail = detail.child(self.preview_content(preview, content_width, cx));
        }
        let content = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(narrow, |body| body.flex_col())
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id(("level", preview.selected))
                    .child(detail),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x070910a3))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("preview-shield")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(cx.listener(|ui, _, _, c| {
                        c.stop_propagation();
                        ui.close_preview();
                        c.notify();
                    })),
            )
            .child(
                self.card()
                    .id("preview-panel")
                    .occlude()
                    .p_0()
                    .gap_0()
                    .w(px(width))
                    .h(relative(0.91))
                    .shadow_xl()
                    .child(bar)
                    .child(content),
            )
            .children(self.enlarged_preview(preview, size.height, cx))
    }

    fn preview_content(&self, p: &Preview, width: f32, cx: &Cx) -> Div {
        let palette = self.palette();
        let stacked = width / self.zoom() < 600.;
        let mut body = self
            .column()
            .gap_3()
            .child(self.heading(&p.sheet.title).text_lg());
        let mut photo = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded_lg()
            .bg(rgb(palette.tile))
            .w(relative(if stacked { 1. } else { 0.3 }))
            .h(px(
                (width * if stacked { 0.45 } else { 0.18 }).clamp(120., 260.)
            ));
        if let Some(image) = &p.sheet.image {
            let open = self
                .clickable(cx, |ui, _, _| {
                    if let Some(preview) = &mut ui.preview {
                        preview.zoomed = true;
                    }
                })
                .debug_selector(|| "level-cover".into())
                .relative()
                .size_full()
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    div()
                        .absolute()
                        .right_2()
                        .bottom_2()
                        .rounded_lg()
                        .p_1()
                        .bg(rgba(0x101116a8))
                        .child(glyph("zoom-in", 0xffffff)),
                );
            photo = photo.child(open);
        } else {
            photo = photo.p_2().text_center().child(self.sub(if p.loading == 0 {
                "levelPreview.missing"
            } else {
                "levelPreview.loading"
            }));
        }
        let mut facts = div()
            .grid()
            .grid_cols(if width / self.zoom() >= 820. { 2 } else { 1 })
            .min_w_0()
            .when(stacked, |el| el.w_full())
            .when(!stacked, |el| el.flex_1())
            .border_t_1()
            .border_l_1()
            .border_color(rgb(palette.line));
        for (label, value) in &p.sheet.facts {
            facts = facts.child(
                self.fact_row(label, value)
                    .items_center()
                    .min_w_0()
                    .min_h_9()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_r_1()
                    .border_color(rgb(palette.line)),
            );
        }
        body = body.child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .w_full()
                .when(stacked, |row| row.flex_col())
                .child(photo)
                .child(facts),
        );
        let dependencies = list(&p.current()["dependencies"]);
        let more = dependencies.len() > 4;
        let limit = if p.bundles_expanded {
            dependencies.len()
        } else {
            4
        };
        let mut bundles = self
            .row()
            .w_full()
            .p_3()
            .rounded_lg()
            .bg(rgb(palette.tile))
            .child(self.sub("levelPreview.dependencies").text_xs());
        if dependencies.is_empty() {
            bundles = bundles.child(self.sub("levelPreview.none").text_xs());
        }
        for name in dependencies.iter().take(limit) {
            bundles = bundles.child(self.badge(text(name), palette.muted));
        }
        if more {
            let label = if p.bundles_expanded {
                "levelPreview.collapseBundles"
            } else {
                "levelPreview.expandBundles"
            };
            bundles = bundles
                .child(div().flex_1())
                .child(self.sub(label).text_xs().text_color(rgb(palette.accent)));
            body = body.child(
                self.interactive_row(bundles, label, cx, |ui, _, _| {
                    if let Some(preview) = &mut ui.preview {
                        preview.bundles_expanded = !preview.bundles_expanded;
                    }
                })
                .aria_expanded(p.bundles_expanded)
                .debug_selector(|| "preview-bundles".into()),
            );
        } else {
            body = body.child(bundles);
        }
        if p.horde() {
            let mut players = self.row();
            for (index, player) in list(&p.detail["horde"]).iter().enumerate() {
                let label = format!("levelPreview.playerCount?count={}", player["players"]);
                players = players.child(
                    self.button(&label, cx, move |ui, _, _| ui.select_wave(index, 0))
                        .when(index == p.player, |el| {
                            el.text_color(rgb(palette.accent))
                                .border_color(rgb(palette.accent))
                                .bg(palette.tint(palette.accent))
                        }),
                );
            }
            let mut waves = self.row();
            for (index, _) in list(&p.selected_player()["waves"]).iter().enumerate() {
                let label = format!("levelPreview.hordeWave?number={}", index + 1);
                let player = p.player;
                waves = waves.child(
                    self.button(&label, cx, move |ui, _, _| ui.select_wave(player, index))
                        .when(index == p.wave, |el| {
                            el.text_color(rgb(palette.accent))
                                .border_color(rgb(palette.accent))
                                .bg(palette.tint(palette.accent))
                        }),
                );
            }
            body = body
                .child(players)
                .child(waves)
                .child(self.sub("levelPreview.hordeEnemyHelp"))
                .child(self.heading("levelPreview.hordeDishes"))
                .child(self.sub("levelPreview.hordeRandomDishes"));
        } else {
            let resolved = list(&p.detail["recipes"])
                .iter()
                .filter(|row| yes(&row["resolved"]))
                .count();
            body = body.child(self.sub(&format!(
                "levelPreview.counts?resolved={resolved}&total={}&active={}",
                p.current()["recipe_count"],
                p.current()["active_recipe_count"]
            )));
        }
        if p.sheet.recipes.is_empty() {
            return body.child(self.sub(if p.loading > 0 {
                "levelPreview.loading"
            } else {
                "levelPreview.empty"
            }));
        }
        body.child(self.recipe_grid(&p.sheet.recipes, width, cx))
            .child(self.sub("levelPreview.static").text_xs())
    }

    pub(super) fn fact_row(&self, label: &str, value: &str) -> Div {
        div()
            .flex()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .w(relative(0.36))
                    .text_color(rgb(self.palette().muted))
                    .child(label.to_string()),
            )
            .child(div().flex_1().min_w_0().child(value.to_string()))
    }
}
