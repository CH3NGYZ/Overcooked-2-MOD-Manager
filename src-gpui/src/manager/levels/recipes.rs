//! The in-game menu is a tree of a finished dish, ingredients and preparation
//! steps. Reuse the decoded icons in the gallery, detail dialog and clipboard.
use super::*;
use controls::glyph;
use gpui_kit::component::tooltip::Tooltip;

impl Manager {
    fn menu_icons(&self, icons: &[MenuIcon], size: f32) -> Div {
        let mut row = self.row().gap_1().justify_center().max_w(relative(1.));
        for icon in icons {
            let name = if icon.name.is_empty() {
                self.tr("levelPreview.unresolved")
            } else {
                icon.name.clone()
            };
            let id = self.button_id.get();
            self.button_id.set(id + 1);
            let mut slot = div()
                .id(("menu-icon", id))
                .flex()
                .justify_center()
                .items_center()
                .size(rems(size))
                .tooltip(move |w, c| Tooltip::new(name.clone()).build(w, c));
            slot = if let Some(image) = &icon.image {
                slot.child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            } else {
                slot.child(glyph("circle-question-mark", self.palette().muted).size_5())
            };
            row = row.child(slot);
        }
        row
    }

    fn menu_branch(
        &self,
        tiles: &[MenuTile],
        index: usize,
        ancestors: &mut Vec<usize>,
        remaining: &mut usize,
    ) -> Option<Div> {
        let tile = tiles.get(index)?;
        // Reject cycles and bound the work for a malformed graph with many
        // shared children, while preserving repeated ingredients in recipes.
        if *remaining == 0 || ancestors.len() >= 8 || ancestors.contains(&index) {
            return None;
        }
        *remaining -= 1;
        ancestors.push(index);
        let p = self.palette();
        let mut children = self
            .row()
            .justify_center()
            .items_start()
            .gap_1()
            .max_w(relative(1.));
        let mut has_children = false;
        for child in &tile.children {
            if *remaining == 0 {
                break;
            }
            if let Some(item) = self.menu_branch(tiles, *child, ancestors, remaining) {
                children = children.child(item);
                has_children = true;
            }
        }
        ancestors.pop();
        let root = index == 0;
        let mut main = self
            .row()
            .justify_center()
            .gap_1()
            .max_w(relative(1.))
            .child(self.menu_icons(&tile.pictures, if root { 4.5 } else { 2.1 }));
        if !root && has_children {
            main = main.child(children);
            children = div();
        }
        let mut branch = self
            .column()
            .gap_1()
            .max_w(relative(1.))
            .items_center()
            .when(!root, |tile| {
                tile.p_1()
                    .bg(rgb(p.tile))
                    .border_1()
                    .border_color(rgb(p.line))
                    .rounded_lg()
            })
            .child(main);
        if !tile.modifiers.is_empty() {
            branch = branch.child(
                self.menu_icons(&tile.modifiers, 1.8)
                    .pt_1()
                    .border_t_1()
                    .border_color(rgb(p.line)),
            );
        }
        if root && has_children {
            branch = branch.child(children.pt_2().border_t_1().border_color(rgb(p.line)));
        }
        Some(branch)
    }

    fn dish(&self, recipe: &Recipe) -> Div {
        let mut remaining = 256;
        let area = self.row().justify_center().w_full().gap_2();
        if !recipe.tiles.is_empty() {
            if let Some(tree) = self.menu_branch(&recipe.tiles, 0, &mut Vec::new(), &mut remaining)
            {
                return area.child(tree);
            }
        } else if let Some(image) = recipe.icons.first() {
            return area.child(
                img(image.clone())
                    .size(rems(4.5))
                    .object_fit(ObjectFit::Contain),
            );
        }
        area.text_color(rgb(self.palette().muted))
            .text_xl()
            .min_h(rems(4.))
            .child("?")
    }

    pub(super) fn recipe_grid(&self, recipes: &[Recipe], width: f32, cx: &Cx) -> Div {
        let p = self.palette();
        let columns = ((width / (215. * self.zoom())).floor() as usize).clamp(1, 4);
        let mut gallery = self.column().gap_3();
        for (line, chunk) in recipes.chunks(columns).enumerate() {
            let mut row = div().flex().gap_3().w_full();
            for (slot, recipe) in chunk.iter().enumerate() {
                let index = line * columns + slot;
                let label = format!("{} · {}", self.tr("levelPreview.details"), recipe.name);
                let card = self
                    .column()
                    .flex_1()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.line))
                    .when(!recipe.active, |el| el.opacity(0.6))
                    .child(
                        self.row()
                            .justify_between()
                            .flex_nowrap()
                            .child(self.sub(&format!("#{}", index + 1)).text_xs())
                            .child(self.sub(&recipe.score).text_xs()),
                    )
                    .child(self.dish(recipe))
                    .child(
                        self.heading(&recipe.name)
                            .text_sm()
                            .text_center()
                            .truncate(),
                    );
                row = row.child(
                    self.interactive_row(card, &label, cx, move |ui, _, _| {
                        if let Some(p) = &mut ui.preview {
                            p.recipe = Some(index);
                        }
                    })
                    .tab_index(0)
                    .focus_visible(move |s| s.border_color(rgb(p.accent)))
                    .debug_selector(move || format!("recipe-{index}")),
                );
            }
            for _ in chunk.len()..columns {
                row = row.child(div().flex_1());
            }
            gallery = gallery.child(row);
        }
        gallery
    }

    pub(super) fn enlarged_preview(
        &self,
        preview: &Preview,
        height: Pixels,
        cx: &Cx,
    ) -> Option<Div> {
        let p = self.palette();
        let (title, body, width) = if preview.zoomed {
            let image = preview.sheet.image.clone()?;
            let photo = self
                .clickable(cx, |ui, _, _| ui.close_preview())
                .w_full()
                .h(height * 0.65)
                .child(img(image).size_full().object_fit(ObjectFit::Contain));
            (
                preview.sheet.title.clone(),
                self.column().child(photo),
                1080.,
            )
        } else {
            let recipe = preview.sheet.recipes.get(preview.recipe?)?;
            let mut body = self
                .column()
                .gap_3()
                .child(self.dish(recipe).py_2())
                .child(self.fact_row(&self.tr("levelPreview.score"), &recipe.score))
                .child(self.fact_row(
                    &self.tr("levelPreview.status"),
                    &self.tr(if recipe.active {
                        "levelPreview.active"
                    } else {
                        "levelPreview.inactive"
                    }),
                ));
            for (label, value) in &recipe.details {
                body = body.child(self.fact_row(label, value));
            }
            (recipe.name.clone(), body, 620.)
        };
        let panel = self
            .card()
            .id("level-inspector")
            .occlude()
            .debug_selector(|| "preview-detail".into())
            .w(px(width))
            .max_w(relative(0.88))
            .max_h(relative(0.85))
            .p_0()
            .gap_0()
            .shadow_xl()
            .child(
                self.row()
                    .flex_nowrap()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .child(self.heading(&title).truncate().min_w_0().flex_1())
                    .child(
                        self.tool("x", "nav.close", cx, |ui, _, _| ui.close_preview())
                            .debug_selector(|| "preview-detail-close".into()),
                    ),
            )
            .child(
                div()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id("dish-details")
                    .child(body.p_5()),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .bg(rgba(0x07091099))
                .child(
                    div()
                        .id("preview-detail-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_click(cx.listener(|ui, _, _, c| {
                            c.stop_propagation();
                            ui.close_preview();
                            c.notify();
                        })),
                )
                .child(panel),
        )
    }
}
