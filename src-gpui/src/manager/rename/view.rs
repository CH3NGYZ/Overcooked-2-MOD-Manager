use super::*;
use gpui_kit::component::{color_picker::ColorSelect, input::NumberInput, slider::Slider};

impl Manager {
    fn submit_buttons(&self, draft: &Draft, cx: &Cx) -> Div {
        let copy = draft.clone();
        let push = draft.clone();
        let over_limit = self.name.draft.is_some() && self.name.code.encode_utf16().count() > 119;
        self.row()
            .child(
                self.primary_button("copy", "rename.copyNow", cx, move |ui, _, _| {
                    ui.submit_name(copy.clone(), false)
                })
                .when(over_limit, |b| b.opacity(0.55)),
            )
            .when(yes(self.data("colorful_name_ready")), |row| {
                row.child(
                    self.action_button(
                        "cloud-upload",
                        "rename.pushToHostutilities",
                        cx,
                        move |ui, _, _| ui.submit_name(push.clone(), true),
                    )
                    .when(over_limit, |b| b.opacity(0.55)),
                )
            })
    }

    fn name_preview(&self, draft: &Draft, cx: &Cx) -> Stateful<Div> {
        let brand = self.brand();
        let mut preview = self
            .row()
            .id("name-preview")
            .w_full()
            .gap_0()
            .p_3()
            .min_h_20()
            .bg(rgb(0xf1f3f7))
            .rounded_lg()
            .cursor_text()
            .debug_selector(|| "name-preview".into())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ui, _, w, c| {
                    ui.name.dragging = false;
                    ui.name.select(None, w, c);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|ui, _, _, _| ui.name.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|ui, _, _, _| ui.name.dragging = false),
            );
        for (i, (ch, style)) in draft.name.chars().zip(&draft.styles).enumerate() {
            let selected = self.name.range().is_some_and(|range| range.contains(&i));
            preview = preview.child(
                div()
                    .id(("char", i))
                    .debug_selector(|| format!("name-char-{i}"))
                    .text_size(px(style.size as f32 * self.zoom()))
                    .line_height(px(style.size.max(35) as f32 * 1.26 * self.zoom()))
                    .text_color(rgb(style.color))
                    .cursor_text()
                    .border_1()
                    .border_color(rgba(0))
                    .rounded_sm()
                    .hover(move |s| s.bg(rgba((brand << 8) | 0x22)))
                    .when(selected, |s| {
                        s.bg(rgba((brand << 8) | 0x40))
                            .border_color(rgba((brand << 8) | 0x99))
                    })
                    .child(if ch == ' ' {
                        "\u{a0}".into()
                    } else {
                        ch.to_string()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ui, event: &MouseDownEvent, w, c| {
                            c.stop_propagation();
                            let start = ui
                                .name
                                .selection
                                .filter(|_| event.modifiers.shift)
                                .map_or(i, |(a, _)| a);
                            ui.name.dragging = true;
                            ui.name.select(Some((start, i)), w, c);
                        }),
                    )
                    .on_mouse_move(cx.listener(move |ui, event: &MouseMoveEvent, w, c| {
                        if ui.name.dragging
                            && event.pressed_button == Some(MouseButton::Left)
                            && let Some((a, b)) = ui.name.selection
                            && b != i
                        {
                            ui.name.select(Some((a, i)), w, c);
                        }
                    })),
            );
        }
        preview
    }

    fn name_palette(&self, cx: &Cx) -> Div {
        let p = self.palette();
        let selected = self.name.selected_color();
        let mut palette = self.row().gap_1();
        for color in PALETTE {
            let label = format!("#{color:06x}");
            let active = color == selected && self.name.selection.is_some();
            palette = palette.child(
                self.button_base(cx, move |ui, w, c| ui.set_name_color(color, w, c))
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .debug_selector(|| format!("name-color-{color:x}"))
                    .size_7()
                    .p(px(2.))
                    .border_1()
                    .rounded_md()
                    .border_color(if active { rgb(p.accent) } else { rgba(0) })
                    .hover(move |s| s.border_color(rgb(p.muted)))
                    .tooltip(move |w, c| {
                        gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(w, c)
                    })
                    .child(div().size_full().rounded_sm().bg(rgb(color))),
            );
        }
        palette.child(
            div().ml_2().w(rems(9.)).child(
                ColorSelect::new(&self.name.picker)
                    .featured_colors(PALETTE.iter().map(|&v| rgb(v).into()).collect())
                    .accessibility_label(self.tr("rename.moreColors")),
            ),
        )
    }

    fn name_editor(&self, draft: &Draft, opacity: f32, cx: &Cx) -> Div {
        let size_label = self.tr("rename.sizeDelta");
        let bytes = self.name.code.encode_utf16().count() * 2;
        let p = self.palette();
        let meter = if bytes > 238 { p.danger } else { self.brand() };
        let size = self
            .row()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_32()
                    .id("name-size-slider")
                    .debug_selector(|| "name-size-slider".into())
                    .child(
                        Slider::new(&self.name.slider)
                            .bg(rgb(self.brand()))
                            .text_color(rgb(0xffffff))
                            .accessibility_label(size_label.clone()),
                    ),
            )
            .child(
                div()
                    .w(rems(7.))
                    .child(NumberInput::new(&self.name.delta).accessibility_label(size_label)),
            )
            .child(
                self.action_button("rotate-ccw", "rename.resetStyle", cx, |ui, w, c| {
                    ui.style_name(|s| *s = Style::default());
                    ui.name.reset_delta(w, c);
                    ui.name.sync_picker(w, c);
                }),
            );
        let editor = self
            .card()
            .gap_3()
            .child(
                self.row()
                    .gap_3()
                    .child(self.heading("rename.selectTextToEdit"))
                    .child(
                        self.sub("rename.dragSelectCharactersInThePreviewThenApplyColorOrSize")
                            .text_xs(),
                    ),
            )
            .child(self.name_preview(draft, cx))
            .child(self.sub("rename.chooseColor"))
            .child(self.name_palette(cx))
            .child(self.sub("rename.sizeDelta"))
            .child(size);
        let code = self
            .card()
            .child(
                self.row()
                    .gap_3()
                    .child(self.section_title("code", "rename.generatedNameCode"))
                    .child(
                        div()
                            .h_2()
                            .w_32()
                            .bg(rgb(p.tile))
                            .rounded_full()
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .bg(rgb(meter))
                                    .rounded_full()
                                    .w(relative((bytes as f32 / 238.).min(1.))),
                            ),
                    )
                    .child(self.sub(&format!("{bytes} / 238 B")).text_xs()),
            )
            .child(
                div()
                    .text_sm()
                    .min_h(rems(3.5))
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(p.body))
                    .child(self.name.code.clone()),
            )
            .when(bytes > 238, |card| {
                card.child(
                    self.sub("rename.nameCodeIsOverTheLimit")
                        .text_color(rgb(p.danger)),
                )
            });
        self.column()
            .gap_4()
            .child(
                self.row()
                    .gap_3()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child(self.tr("rename.startCustomizing")),
                    )
                    .child(
                        self.action_button("rotate-ccw", "rename.startOver", cx, |ui, w, c| {
                            ui.name.select(None, w, c);
                            ui.name.draft = None;
                            ui.name.input.update(c, |input, c| input.focus(w, c));
                        }),
                    )
                    .child(div().flex_1())
                    .child(self.submit_buttons(draft, cx)),
            )
            .child(editor.opacity(opacity))
            .child(code.opacity(opacity))
    }

    fn name_history(&self, cx: &Cx) -> Div {
        let p = self.palette();
        let mut history = self.card().child(
            self.row()
                .justify_between()
                .child(self.section_title("clock-arrow-left", "rename.nameHistory"))
                .when(!self.prefs.names.is_empty(), |row| {
                    row.child(
                        self.action_button("trash", "rename.clearNameHistory", cx, |ui, _, _| {
                            ui.ask(
                                "rename.clearNameHistory",
                                "rename.nameHistory",
                                |ui, _, _| {
                                    ui.name.revision += 1;
                                    ui.prefs.names.clear();
                                    ui.save_prefs();
                                },
                            );
                        })
                        .text_color(rgb(p.danger)),
                    )
                }),
        );
        if self.prefs.names.is_empty() {
            return history.child(self.sub("rename.nameHistoryEmpty"));
        }
        for draft in self.prefs.names.iter().filter(|v| v.valid()).take(20) {
            let edit = draft.clone();
            let remove = draft.clone();
            let mut preview = self
                .row()
                .flex_1()
                .min_w_32()
                .gap_0()
                .rounded_md()
                .px_3()
                .py_2()
                .bg(rgb(0xf1f3f7));
            for (ch, style) in draft.name.chars().zip(&draft.styles) {
                preview = preview.child(
                    div()
                        .text_color(rgb(style.color))
                        .text_size(px((style.size as f32 * 0.5).clamp(10., 28.) * self.zoom()))
                        .child(if ch == ' ' {
                            "\u{a0}".into()
                        } else {
                            ch.to_string()
                        }),
                );
            }
            let row = self
                .row()
                .w_full()
                .p_2()
                .gap_3()
                .rounded_lg()
                .child(preview)
                .child(self.submit_buttons(draft, cx))
                .child(
                    self.tool("trash", "rename.removeHistoryName", cx, move |ui, _, _| {
                        ui.name.revision += 1;
                        ui.prefs.names.retain(|v| *v != remove);
                        ui.save_prefs();
                    }),
                );
            history = history.child(
                self.interactive_row(row, &draft.name, cx, move |ui, w, c| {
                    ui.name
                        .input
                        .update(c, |state, c| state.set_value(edit.name.clone(), w, c));
                    ui.name.edit(edit.clone());
                    ui.name.select(None, w, c);
                })
                .debug_selector(|| "name-history-entry".into()),
            );
        }
        history
    }

    pub(in crate::manager) fn rename(&self, opacity: f32, cx: &Cx) -> Div {
        if let Some(draft) = &self.name.draft {
            return self
                .name_editor(draft, opacity, cx)
                .tutorial_target(self, "rename-editor");
        }
        self.column()
            .gap_4()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(self.tr("rename.colorfulName")),
            )
            .child(
                self.card()
                    .opacity(opacity)
                    .child(self.section_title("wand-sparkles", "rename.enterName"))
                    .child(self.sub("rename.anyCharactersEGChineseEnglishSymbols"))
                    .child(
                        self.row()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_48()
                                    .child(Input::new(&self.name.input).cleanable(true)),
                            )
                            .child(self.primary_button(
                                "pencil",
                                "rename.startCustomizing",
                                cx,
                                Self::start_name,
                            )),
                    ),
            )
            .child(self.name_history(cx).opacity(opacity))
    }
}
