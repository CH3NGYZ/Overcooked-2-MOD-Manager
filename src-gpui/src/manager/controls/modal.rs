use super::*;
use crate::manager::motion::Surface;

/// Layout and display data from the last live frame. No handlers, inputs,
/// scroll handles, or focusable entities survive the logical close.
pub(in crate::manager) struct ModalEcho {
    size: Rc<Cell<Size<Pixels>>>,
    kind: DialogKind,
    title: String,
    body: String,
    pictures: Vec<(String, Arc<Image>)>,
    labels: Vec<String>,
    choice_list: bool,
    can_close: bool,
    bottom: bool,
    install_types: &'static str,
}

impl Manager {
    pub(in crate::manager) fn animated_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<Div> {
        let sample = Surface::Modal.sample(self.dialog.is_some(), window, cx);
        if let Some(dialog) = &self.dialog {
            if cx.reduce_motion() {
                self.modal_echo = None;
                return Some(self.modal(dialog, 1., None, cx));
            }
            let size = self
                .modal_echo
                .as_ref()
                .map(|echo| echo.size.clone())
                .unwrap_or_else(|| Rc::new(Cell::new(size(px(0.), px(0.)))));
            let can_close = dialog.kind != DialogKind::Language && self.can_dismiss();
            self.modal_echo = Some(ModalEcho {
                size: size.clone(),
                kind: dialog.kind,
                title: dialog.title.clone(),
                body: dialog.body.clone(),
                pictures: dialog.pictures.clone(),
                labels: dialog
                    .actions
                    .iter()
                    .map(|(label, _)| label.clone())
                    .collect(),
                choice_list: self.modal_uses_choice_list(dialog),
                can_close,
                bottom: self.onboarding.playing,
                install_types: self.install_types(),
            });
            return Some(self.modal(dialog, sample.progress, Some(size), cx));
        }
        if !sample.should_render() {
            self.modal_echo = None;
            return None;
        }
        self.modal_echo
            .as_ref()
            .map(|echo| self.modal_exit(echo, sample.progress))
    }

    fn modal_uses_choice_list(&self, dialog: &Dialog) -> bool {
        let actions = &dialog.actions;
        !self.onboarding.playing
            && !matches!(
                dialog.kind,
                DialogKind::SourceEditor { .. } | DialogKind::Language
            )
            && (matches!(dialog.kind, DialogKind::Release | DialogKind::ReleaseList)
                || actions.len() > 3
                || actions.iter().any(|(label, _)| label.chars().count() > 36)
                || (actions.len() > 1 && dialog.body.is_empty() && dialog.fields.is_empty()))
    }

    fn modal_layer(&self, progress: f32, bottom: bool) -> Div {
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .when(bottom, |el| el.items_end().pb_6())
            .child(Surface::Modal.backdrop(progress))
    }

    fn modal_header(&self, title: &str, kind: DialogKind) -> Div {
        let p = self.palette();
        self.row()
            .flex_nowrap()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .min_h(rems(3.5))
            .border_b_1()
            .border_color(rgb(p.line))
            .when(kind == DialogKind::DownloadFailure, |row| {
                row.child(glyph("circle-alert", p.danger).size_5())
            })
            .when(kind == DialogKind::Language, |row| {
                row.child(glyph("languages", p.accent).size_5())
            })
            .child(self.heading(title).text_lg().flex_1().min_w_0().truncate())
    }

    fn modal_exit(&self, echo: &ModalEcho, progress: f32) -> Div {
        let p = self.palette();
        let size = echo.size.get();
        let mut body = self
            .column()
            .gap_2()
            .p_5()
            .min_h_0()
            .flex_1()
            .overflow_hidden();
        for (label, image) in &echo.pictures {
            body = body.child(self.sub(label)).child(
                img(image.clone())
                    .w_full()
                    .h(px(310.))
                    .object_fit(ObjectFit::Contain),
            );
        }
        if let DialogKind::InstallSource(online) = echo.kind {
            body = body.child(self.install_panel(online, echo.install_types, &echo.body, None));
        } else if !echo.body.is_empty() {
            body = if Self::dialog_uses_markdown(echo.kind) {
                body.child(documents::inert_markdown(
                    "retiring-dialog-document",
                    &echo.body,
                ))
            } else {
                body.child(div().text_sm().child(echo.body.clone()))
            };
        }
        if echo.choice_list {
            for label in &echo.labels {
                body = body.child(
                    div()
                        .px_3()
                        .py_2()
                        .min_h_10()
                        .border_b_1()
                        .border_color(rgb(p.line))
                        .child(label.clone()),
                );
            }
        }
        let mut panel = self
            .card()
            .p_0()
            .gap_0()
            .shadow_xl()
            .w(size.width)
            .h(size.height)
            .max_w(relative(0.92))
            .max_h(relative(0.90))
            .child(
                self.modal_header(&echo.title, echo.kind)
                    .when(echo.can_close, |header| {
                        header.child(div().p_2().child(glyph("x", p.muted)))
                    }),
            )
            .child(body);
        if !echo.choice_list && !echo.labels.is_empty() {
            let mut footer = self
                .row()
                .justify_end()
                .flex_shrink_0()
                .px_5()
                .py_3()
                .border_t_1()
                .border_color(rgb(p.line));
            let labels = (echo.can_close
                && !echo.bottom
                && (echo.labels.len() == 1
                    || matches!(echo.kind, DialogKind::SourceEditor { .. })))
            .then(|| {
                self.tr(if echo.kind == DialogKind::DownloadFailure {
                    "nav.close"
                } else {
                    "common.action.cancel"
                })
            });
            let count = usize::from(labels.is_some()) + echo.labels.len();
            for (i, label) in labels
                .into_iter()
                .chain(echo.labels.iter().map(|label| self.tr(label)))
                .enumerate()
            {
                let (background, foreground) = if i + 1 == count {
                    (self.brand(), self.brand_text())
                } else {
                    (p.tile, p.text)
                };
                footer = footer.child(
                    div()
                        .flex()
                        .items_center()
                        .min_h_8()
                        .px_3()
                        .py_1()
                        .rounded_lg()
                        .bg(rgb(background))
                        .text_color(rgb(foreground))
                        .child(label),
                );
            }
            panel = panel.child(footer);
        }
        self.modal_layer(progress, echo.bottom)
            .child(Surface::Modal.panel(panel, progress, None))
    }

    fn dialog_uses_markdown(kind: DialogKind) -> bool {
        matches!(
            kind,
            DialogKind::Markdown
                | DialogKind::Announcements
                | DialogKind::Release
                | DialogKind::RepositoryFile
        )
    }

    fn dialog_content(&self, dialog: &Dialog, cx: &Cx) -> Div {
        if let DialogKind::DeveloperSources(map) = dialog.kind {
            return self.developer_sources(Some(map), cx);
        }
        if let DialogKind::SourceEditor { folder, error, .. } = dialog.kind {
            return self.source_fields(dialog, folder, error, cx);
        }
        if let DialogKind::FrameworkGuide { crossover, copied } = dialog.kind {
            return self.setup_steps(&dialog.body, crossover, copied, cx);
        }
        let mut content = self.column().w_full();
        for (label, picture) in &dialog.pictures {
            content = content.child(self.sub(label)).child(
                img(picture.clone())
                    .w_full()
                    .h(px(310.))
                    .object_fit(ObjectFit::Contain),
            );
        }
        if let DialogKind::InstallSource(online) = dialog.kind {
            content = self.install_panel(
                online,
                self.install_types(),
                &dialog.body,
                Some((dialog, cx)),
            );
        } else if !dialog.body.is_empty() {
            content = if Self::dialog_uses_markdown(dialog.kind) {
                content.child(self.document("dialog-document", &dialog.body, cx))
            } else {
                content.child(div().text_sm().child(dialog.body.clone()))
            };
        }
        if dialog.kind == DialogKind::PublishRepositories {
            content = content.child(self.publish_repositories(cx));
        }
        if dialog.kind == DialogKind::Release
            && let Some(details) = self.reviewed_relations(cx)
        {
            content = content.child(details);
        }
        if !matches!(dialog.kind, DialogKind::InstallSource(_)) {
            for (name, state) in &dialog.fields {
                content = content.child(self.sub(name)).child(Input::new(state));
            }
        }
        if let Some(state) = &dialog.editor {
            content = content.child(Textarea::new(state).h(px(310.)));
        }
        content
    }

    fn language_grid(&self, dialog: &Dialog, cx: &Cx) -> Div {
        let p = self.palette();
        let mut grid = self.row().gap_0().w_full();
        for (code, (label, handler)) in LABELS.keys().zip(&dialog.actions) {
            let selected = code == &self.prefs.locale;
            let handler = handler.clone();
            let item = self
                .row()
                .flex_nowrap()
                .w_full()
                .min_h_10()
                .px_3()
                .py_2()
                .border_1()
                .border_color(rgb(if selected { p.accent } else { p.line }))
                .rounded_lg()
                .text_sm()
                .when(selected, |row| {
                    row.bg(p.tint(p.accent)).font_weight(FontWeight::SEMIBOLD)
                })
                .child(div().flex_1().min_w_0().child(label.clone()))
                .when(selected, |row| row.child(glyph("check", p.accent)));
            let selector = format!("language-{code}");
            grid = grid.child(
                div().w(relative(0.5)).p_1().child(
                    self.interactive_row(item, label, cx, move |ui, w, c| handler(ui, w, c))
                        .aria_selected(selected)
                        .debug_selector(move || selector),
                ),
            );
        }
        grid
    }

    fn choice_list(&self, dialog: &Dialog, cx: &Cx) -> Div {
        let p = self.palette();
        let mut rows = self
            .column()
            .gap_0()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.line));
        for (index, (label, handler)) in dialog.actions.iter().enumerate() {
            let handler = handler.clone();
            let icon = match dialog.kind {
                DialogKind::ReleaseList => "tag",
                DialogKind::Release if index == 0 => "arrow-left",
                DialogKind::Release => "download",
                _ => "chevron-right",
            };
            let row = self
                .row()
                .flex_nowrap()
                .w_full()
                .min_h_10()
                .px_3()
                .py_2()
                .text_sm()
                .flex_shrink_0()
                .when(index > 0, |row| row.border_t_1().border_color(rgb(p.line)))
                .child(glyph(icon, p.accent))
                .child(div().flex_1().min_w_0().child(label.clone()));
            rows = rows.child(
                self.interactive_row(row, label, cx, move |ui, w, c| {
                    ui.dialog = None;
                    handler(ui, w, c);
                })
                .debug_selector(move || format!("dialog-choice-{index}")),
            );
        }
        rows
    }

    fn dialog_footer(
        &self,
        can_close: bool,
        kind: DialogKind,
        actions: &[(String, Handler)],
        cx: &Cx,
    ) -> Div {
        let p = self.palette();
        let mut footer = self
            .row()
            .justify_end()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(rgb(p.line));
        let source_editor = matches!(kind, DialogKind::SourceEditor { .. });
        if can_close && !self.onboarding.playing && (actions.len() == 1 || source_editor) {
            footer = footer.child(
                self.button(
                    if kind == DialogKind::DownloadFailure {
                        "nav.close"
                    } else {
                        "common.action.cancel"
                    },
                    cx,
                    Self::dismiss,
                )
                .debug_selector(|| "dialog-cancel".into()),
            );
        }
        for (index, (label, handler)) in actions.iter().enumerate() {
            let handler = handler.clone();
            let pick = move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                if !source_editor {
                    ui.dialog = None;
                }
                handler(ui, w, c);
            };
            let button = if kind == DialogKind::DownloadFailure {
                self.primary_button("refresh-cw", label, cx, pick)
            } else if kind == DialogKind::Destructive {
                self.danger_button("trash", label, cx, pick)
            } else if index + 1 == actions.len() {
                self.primary_button("", label, cx, pick)
            } else {
                self.button(label, cx, pick)
            };
            footer = footer.child(button.debug_selector(move || format!("dialog-action-{index}")));
        }
        footer
    }

    pub(in crate::manager) fn modal(
        &self,
        dialog: &Dialog,
        progress: f32,
        size: Option<Rc<Cell<Size<Pixels>>>>,
        cx: &Cx,
    ) -> Div {
        let language = dialog.kind == DialogKind::Language;
        let can_close = !language && self.can_dismiss();
        // Never discard typed input, skip onboarding or resolve a recovery
        // decision merely because a pointer slipped outside the panel.
        let backdrop_dismiss = can_close
            && !self.onboarding.playing
            && !self.updates.locked
            && !matches!(
                dialog.kind,
                DialogKind::RecoveryApproval
                    | DialogKind::DownloadFailure
                    | DialogKind::DiscardConfig
                    | DialogKind::FrameworkGuide { .. }
            )
            && dialog.editor.is_none()
            && (dialog.fields.is_empty() || dialog.kind == DialogKind::InstallSource(false));
        let mut content = self.dialog_content(dialog, cx);
        let mut actions = dialog.actions.as_slice();
        if language {
            content = content.child(self.language_grid(dialog, cx));
            actions = &actions[LABELS.len()..];
        } else if self.modal_uses_choice_list(dialog) {
            content = content.child(self.choice_list(dialog, cx));
            actions = &[];
        }
        let wide = matches!(
            dialog.kind,
            DialogKind::Markdown
                | DialogKind::Config
                | DialogKind::Release
                | DialogKind::RepositoryFile
                | DialogKind::Announcements
        );
        let width = if dialog.kind == DialogKind::DownloadFailure {
            480.
        } else if wide {
            820.
        } else if language {
            530.
        } else {
            610.
        };
        let header = self
            .modal_header(&dialog.title, dialog.kind)
            .when(can_close, |row| {
                row.child(
                    self.tool("x", "nav.close", cx, Self::dismiss)
                        .debug_selector(|| "dialog-close".into()),
                )
            });
        let panel = self
            .card()
            .id("modal-panel")
            .debug_selector(|| "modal-panel".into())
            .occlude()
            .p_0()
            .gap_0()
            .w(px(width * self.zoom().clamp(0.9, 1.45)))
            .max_w(relative(0.92))
            .max_h(relative(0.90))
            .shadow_xl()
            .child(header)
            .child(
                div()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id(SharedString::from(dialog.title.clone()))
                    .child(content.p_5()),
            )
            .when(!actions.is_empty(), |panel| {
                panel.child(self.dialog_footer(can_close, dialog.kind, actions, cx))
            });
        self.modal_layer(progress, self.onboarding.playing)
            .child(
                div()
                    .id("modal-shield")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .debug_selector(|| "modal-shield".into())
                    .when(backdrop_dismiss, |shield| {
                        shield.on_click(cx.listener(|ui, _, w, c| {
                            c.stop_propagation();
                            ui.dismiss(w, c);
                            c.notify();
                        }))
                    }),
            )
            .child(Surface::Modal.panel(panel, progress, size))
    }
}
