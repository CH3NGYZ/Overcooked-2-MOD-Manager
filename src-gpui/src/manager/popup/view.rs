use super::*;

impl Manager {
    fn action_panel(&self, dialog: controls::Dialog, cx: &Cx) -> Div {
        let mut actions = self.row();
        for (label, callback) in dialog.actions {
            actions = actions.child(self.button(&label, cx, move |ui, w, c| {
                ui.close_popup(w, c);
                callback(ui, w, c);
            }));
        }
        self.column()
            .child(div().text_sm().child(dialog.body))
            .child(actions)
    }

    fn notices(&self, cx: &Cx) -> Div {
        let mut panel = self.column().child(
            self.row()
                .child(
                    self.action_button("external-link", "announcements.open", cx, |ui, _, _| {
                        ui.announcement_site()
                    }),
                )
                .when(!self.busy("get_announcements"), |row| {
                    row.child(self.action_button(
                        "refresh-cw",
                        "common.action.refetch",
                        cx,
                        |ui, _, _| ui.announcements(true),
                    ))
                }),
        );
        let entries = list(&self.data("announcements")["announcements"]);
        if entries.is_empty() {
            return panel.child(self.sub(&self.announcement_text()));
        }
        for (i, item) in entries.iter().enumerate() {
            panel = panel.child(
                self.column()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(self.palette().line))
                    .pt_3()
                    .child(self.heading(text(&item["title"])))
                    .child(
                        self.sub(&storage::local_time(text(&item["published_at"])))
                            .text_xs(),
                    )
                    .child(self.document(("notice", i), text(&item["body"]), cx)),
            );
        }
        panel
    }

    fn conversion_panel(&self, cx: &Cx) -> Div {
        let progress = self.data("get_level_compression_progress");
        let number = |key: &str| progress[key].as_u64().unwrap_or_default();
        let percent = number("percent").min(100);
        self.column()
            .gap_2()
            .child(
                self.row()
                    .child(self.sub(&format!("{} / {}", number("done"), number("total"))))
                    .child(div().flex_1())
                    .child(self.heading(&format!("{percent}%"))),
            )
            .child(self.meter(percent as f32 / 100.))
            .when(!text(&progress["current"]).is_empty(), |body| {
                body.child(self.sub(text(&progress["current"])).text_xs())
            })
            .when(number("failed") > 0, |body| {
                body.child(
                    self.sub(&format!(
                        "levelPreview.conversionFailed?count={}",
                        number("failed")
                    ))
                    .text_color(rgb(self.palette().danger)),
                )
            })
            .child(self.row().mt_2().child(self.action_button(
                "folder-search",
                "levelPreview.commonCheck",
                cx,
                |ui, w, c| {
                    ui.close_popup(w, c);
                    if !ui.changing() && !ui.busy("inspect_level_common_cleanup") {
                        ui.cleanup();
                    }
                },
            )))
    }

    pub(in crate::manager) fn popup_window(
        &self,
        popup: &Popup,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let p = self.palette();
        let anchor = popup.anchor.as_ref().map(|bounds| bounds.get());
        let compact = anchor.is_some();
        let tool = popup.panel;
        // Crossing the title-bar gap and pinning an existing hover panel are
        // direct interactions. Only the separate Tools-page window fades in.
        let opacity = if compact {
            1.
        } else {
            motion::arrival((ElementId::from("tool-window-motion"), tool.label()), w, cx)
        };
        let size = w.viewport_size();
        let (width, content) = match tool {
            Panel::Framework => (if compact { 690. } else { 850. }, self.framework(cx)),
            Panel::Recycle if compact => (440., self.bin_summary(true, cx)),
            Panel::Recycle => (860., self.recycle(cx)),
            Panel::Cache => (470., self.cache(cx).p_0().border_0()),
            Panel::Announcements => (465., self.notices(cx)),
            Panel::Compression => (350., self.conversion_panel(cx)),
            Panel::Benchmark => (385., self.action_panel(self.benchmark_details(), cx)),
            Panel::Update => (
                435.,
                self.update_menu()
                    .map(|model| self.action_panel(model, cx))
                    .unwrap_or_else(div),
            ),
        };
        let title = self.tr(tool.label());
        let header = self
            .row()
            .px_4()
            .py_3()
            .gap_2()
            .flex_nowrap()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(p.line))
            .child(glyph(tool.icon(), p.accent).size_5())
            .child(self.heading(&title).min_w_0().flex_1().truncate())
            .child(
                self.tool("x", "nav.close", cx, Self::close_popup)
                    .debug_selector(|| "panel-close".into()),
            );
        let y = anchor.map_or(px(0.), |b| b.bottom() + px(9.));
        let height = if compact {
            (size.height - y - px(12.)).min(size.height * 0.8)
        } else {
            size.height * 0.9
        };
        let panel = self
            .card()
            .p_0()
            .gap_0()
            .shadow_xl()
            .max_h(height)
            .w(px(width * self.zoom().clamp(0.8, 1.5)).min(size.width - px(24.)))
            .id(SharedString::from(format!("popup-{tool:?}")))
            .occlude()
            .track_focus(&popup.focus)
            .role(Role::Dialog)
            .aria_label(title)
            .debug_selector(|| "tool-panel".into())
            .child(header)
            .child(
                div()
                    .min_h_0()
                    .h_auto()
                    .overflow_y_scrollbar()
                    .id(SharedString::from(format!("items-{tool:?}-{compact}")))
                    .child(div().p_4().child(content)),
            );
        let layer = div().absolute().inset_0();
        if let Some(button) = anchor {
            let panel = panel
                .on_hover(cx.listener(move |ui, inside: &bool, _, c| {
                    ui.hover_panel(tool, *inside, false, c)
                }))
                .on_mouse_down_out(cx.listener(move |ui, event: &MouseDownEvent, w, c| {
                    if !button.contains(&event.position)
                        && ui.menu.is_none()
                        && ui.dialog.is_none()
                        && !ui.applying()
                    {
                        ui.close_popup(w, c);
                    }
                }));
            return layer.child(
                anchored()
                    .anchor(Anchor::TopCenter)
                    .position(point(button.center().x, y))
                    .snap_to_window_with_margin(px(10.))
                    .child(panel),
            );
        }
        layer
            .flex()
            .justify_center()
            .items_center()
            .bg(rgba(0x07091099))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("tool-shield")
                    .occlude()
                    .debug_selector(|| "tool-shield".into())
                    .on_click(cx.listener(|ui, _, w, c| {
                        c.stop_propagation();
                        ui.close_popup(w, c);
                    })),
            )
            .child(panel.opacity(opacity))
    }
}
