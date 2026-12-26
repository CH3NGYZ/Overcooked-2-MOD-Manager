use super::*;

impl Manager {
    pub(in crate::manager) fn tutorial_overlay(
        &self,
        dialog: &controls::Dialog,
        window: &Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let guide = self.onboarding.guide.as_ref().expect("tutorial is active");
        let p = self.palette();
        let screen = window.viewport_size();
        let zoom = self.zoom();
        let width = px(guide.step["cardWidth"].as_f64().unwrap_or(380.) as f32 * zoom)
            .min(screen.width - geometry::MARGIN * 2.);
        let mut actions = self.row().gap_2().flex_nowrap();
        if guide.index > 0 {
            actions = actions.child(
                self.button("tutorial.prev", cx, |ui, w, c| ui.follow_guide(false, w, c))
                    .debug_selector(|| "tutorial-prev".into()),
            );
        }
        actions = actions.child(
            self.primary_button(
                "",
                if guide.index + 1 == guide.count {
                    "tutorial.done"
                } else {
                    "tutorial.next"
                },
                cx,
                |ui, w, c| ui.follow_guide(true, w, c),
            )
            .debug_selector(|| "tutorial-next".into()),
        );
        let skip = dialog.actions[dialog.actions.len() - 2].1.clone();
        let head = self
            .row()
            .justify_between()
            .child(self.sub(&format!("{} / {}", guide.index + 1, guide.count)))
            .child(
                self.interactive_row(
                    self.sub("tutorial.skip").text_xs(),
                    "tutorial.skip",
                    cx,
                    move |ui, w, c| {
                        ui.dialog = None;
                        skip(ui, w, c);
                    },
                )
                .debug_selector(|| "tutorial-skip".into()),
            );
        let body = self
            .column()
            .gap_2()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(dialog.title.clone()),
            )
            .child(
                div()
                    .text_sm()
                    .line_height(relative(1.6))
                    .child(dialog.body.clone()),
            )
            .when(guide.target.id == "tools-feedback", |body| {
                let links = utilities::FEEDBACK_CHANNELS.map(|(key, url)| {
                    self.action_button("external-link", key, cx, move |ui, _, _| {
                        ui.open_release_link(url)
                    })
                });
                body.child(self.row().children(links))
            });
        let mut card = self
            .card()
            .id("tutorial-card")
            .role(Role::Dialog)
            .aria_label(dialog.title.clone())
            .debug_selector(|| "tutorial-card".into())
            .occlude()
            .on_click(|_, _, c| c.stop_propagation())
            .on_scroll(|_, _, c| c.stop_propagation())
            .text_color(rgb(p.text))
            .text_base()
            .p_4()
            .w(width)
            .max_h(screen.height - geometry::MARGIN * 2.)
            .gap_2()
            .shadow_xl()
            .child(head.flex_shrink_0())
            .child(
                self.meter((guide.index + 1) as f32 / guide.count as f32)
                    .h(px(3.))
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .min_h_0()
                    .h_auto()
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!(
                        "tutorial-body-{}",
                        guide.target.id
                    )))
                    .child(body),
            )
            .child(
                self.row()
                    .flex_shrink_0()
                    .justify_between()
                    .child(self.sub("tutorial.cardHint").text_xs().flex_1().min_w_0())
                    .child(actions),
            )
            .into_any_element();
        let target = guide.target.clone();
        let accent = self.brand();
        let placement = text(&guide.step["placement"]);
        let padding = px(guide.step["padding"].as_f64().unwrap_or(6.) as f32 * zoom);
        // Lay out the card *after* the example's prepaint so both the ring
        // and the hint follow resizing, font changes and scrolling together.
        div()
            .id("tutorial-shield")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&guide.focus)
            .on_key_down(cx.listener(Self::tutorial_key))
            .on_scroll(cx.listener(Self::tutorial_scroll))
            .on_click(cx.listener(|ui, _, w, c| {
                c.stop_propagation();
                ui.follow_guide(true, w, c);
            }))
            .child(
                canvas(
                    move |screen, w, c| {
                        let rect = target
                            .bounds
                            .get()
                            .map(|b| b.dilate(padding).intersect(&screen));
                        let dimensions = card.layout_as_root(screen.size.into(), w, c);
                        let origin = geometry::place(rect, dimensions, screen, placement);
                        card.prepaint_at(origin, w, c);
                        (card, rect)
                    },
                    move |screen, (mut card, rect), w, c| {
                        geometry::paint_mask(screen, rect, accent, w);
                        card.paint(w, c);
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}
