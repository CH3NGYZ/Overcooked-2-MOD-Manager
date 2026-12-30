use super::*;
use crate::manager::motion::Surface;
use gpui_kit::base::motion::PresenceSample;

/// Visual data from the last live frame, not a retained dialog or input.
pub(in crate::manager) struct ModalEcho {
    size: Rc<Cell<Size<Pixels>>>,
    scroll: ScrollHandle,
    document: documents::DocumentFrame,
    relations: Option<relations::RelationFrame>,
    change_review: Option<Rc<changes::ChangeReview>>,
    change_resources_open: bool,
    change_phase: Option<changes::Phase>,
    change_caption: Option<String>,
    kind: DialogKind,
    title: String,
    body: String,
    pictures: Vec<(String, Arc<Image>)>,
    labels: Vec<String>,
    choice_list: bool,
    can_close: bool,
    bottom: bool,
    install_types: &'static str,
    body_opacity: f32,
    can_retire: bool,
}

impl Manager {
    pub(in crate::manager) fn animated_modal(
        &mut self,
        sample: PresenceSample,
        body_opacity: f32,
        scrim: Option<Div>,
        transfer: Option<Stateful<Div>>,
        cx: &Cx,
    ) -> Option<Div> {
        let last = self.modal_echo.take();
        if let Some(dialog) = &self.dialog {
            let mut frame = self.modal_frame(dialog, last);
            frame.body_opacity = body_opacity;
            let live =
                self.render_modal(&frame, Some(dialog), sample.progress, scrim, transfer, cx);
            self.modal_echo = Some(frame);
            return Some(live);
        }
        if let Some(frame) = last.filter(|frame| {
            sample.should_render() && frame.can_retire && frame.size.get().width > px(0.)
        }) {
            let exit = self.render_modal(&frame, None, sample.progress, scrim, None, cx);
            self.modal_echo = Some(frame);
            return Some(exit);
        }
        // An editable form or a finished job can disappear immediately. Don't
        // substitute a mock form, expose a typed URL, or fake a running job.
        scrim.map(|scrim| self.modal_layer(self.onboarding.playing).child(scrim))
    }

    pub(in crate::manager) fn locked_modal(&self, dialog: &Dialog, cx: &Cx) -> Div {
        self.render_modal(
            &self.modal_frame(dialog, None),
            Some(dialog),
            1.,
            Some(Surface::Modal.solid_scrim()),
            None,
            cx,
        )
    }

    #[cfg(feature = "visual-check")]
    pub(in crate::manager) fn preview_modal_scroll(&self) -> Option<ScrollHandle> {
        self.modal_echo.as_ref().map(|frame| frame.scroll.clone())
    }

    fn modal_frame(&self, dialog: &Dialog, last: Option<ModalEcho>) -> ModalEcho {
        let transaction = matches!(dialog.kind, DialogKind::ChangeTransaction(_));
        let change_phase = transaction.then_some(self.changes.phase);
        let last = last.filter(|frame| {
            frame.title == dialog.title && (!transaction || frame.kind == dialog.kind)
        });
        let (size, scroll, document) = if let Some(last) = last {
            let scroll = if change_phase == Some(changes::Phase::Reviewing)
                && last.change_phase != change_phase
            {
                ScrollHandle::new()
            } else {
                last.scroll
            };
            (last.size, scroll, last.document)
        } else {
            (
                Rc::new(Cell::new(size(px(0.), px(0.)))),
                ScrollHandle::new(),
                Default::default(),
            )
        };
        let can_retire = dialog.editor.is_none()
            && (dialog.fields.is_empty() || dialog.kind == DialogKind::InstallSource(false))
            && !matches!(
                dialog.kind,
                DialogKind::Language
                    | DialogKind::DeveloperSources(_)
                    | DialogKind::SourceEditor { .. }
                    | DialogKind::FrameworkGuide { .. }
                    | DialogKind::PublishRepositories
            );
        ModalEcho {
            size,
            scroll,
            document,
            relations: (dialog.kind == DialogKind::Release)
                .then(|| self.reviewed_relation_frame())
                .flatten(),
            change_review: transaction.then(|| self.change_review_frame()).flatten(),
            change_resources_open: transaction && self.changes.resources_open,
            change_phase,
            change_caption: transaction.then(|| self.change_stage_caption()).flatten(),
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
            can_close: dialog.kind != DialogKind::Language && self.can_dismiss(),
            bottom: self.onboarding.playing,
            install_types: self.install_types(),
            body_opacity: 1.,
            can_retire,
        }
    }

    fn modal_uses_choice_list(&self, dialog: &Dialog) -> bool {
        let actions = &dialog.actions;
        if matches!(dialog.kind, DialogKind::ChangeTransaction(_)) {
            return matches!(
                self.changes.phase,
                changes::Phase::Conflict | changes::Phase::Recovery
            ) && actions.len() > 1;
        }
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

    fn modal_layer(&self, bottom: bool) -> Div {
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .when(bottom, |el| el.items_end().pb_6())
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

    fn dialog_content(&self, frame: &ModalEcho, dialog: Option<&Dialog>, cx: &Cx) -> Div {
        match frame.kind {
            DialogKind::DeveloperSources(map) => return self.developer_sources(Some(map), cx),
            DialogKind::SourceEditor { folder, error, .. } => {
                return self.source_fields(dialog.expect("live source editor"), folder, error, cx);
            }
            DialogKind::FrameworkGuide { crossover, copied } => {
                return self.setup_steps(&frame.body, crossover, copied, cx);
            }
            DialogKind::InstallSource(online) => {
                return self.install_panel(
                    online,
                    frame.install_types,
                    &frame.body,
                    frame.body_opacity,
                    dialog.map(|dialog| (dialog, cx)),
                );
            }
            _ => {}
        }
        let mut content = self.column().w_full();
        for (label, picture) in &frame.pictures {
            content = content.child(self.sub(label)).child(
                img(picture.clone())
                    .w_full()
                    .h(px(310.))
                    .object_fit(ObjectFit::Contain),
            );
        }
        if !frame.body.is_empty() {
            if matches!(
                frame.kind,
                DialogKind::Markdown
                    | DialogKind::Announcements
                    | DialogKind::Release
                    | DialogKind::RepositoryFile
            ) {
                content = if dialog.is_some() {
                    content.child(self.document_frame(
                        "dialog-document",
                        &frame.body,
                        Some(&frame.document),
                        cx,
                    ))
                } else {
                    content.children(frame.document.paint(self))
                };
            } else {
                content = content.child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .text_sm()
                        .child(frame.body.clone()),
                );
            }
        }
        if frame.kind == DialogKind::PublishRepositories {
            content = content.child(self.publish_repositories(cx));
        }
        if let Some(details) = frame
            .relations
            .as_ref()
            .and_then(|frame| self.paint_relation_frame(frame, &Value::Null, dialog.is_some(), cx))
        {
            content = content.child(details);
        }
        if let Some(dialog) = dialog {
            for (name, state) in &dialog.fields {
                content = content.child(self.sub(name)).child(Input::new(state));
            }
            if let Some(state) = &dialog.editor {
                content = content.child(Textarea::new(state).h(px(310.)));
            }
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

    fn choice_list(&self, frame: &ModalEcho, dialog: Option<&Dialog>, cx: &Cx) -> Div {
        let p = self.palette();
        let mut rows = self
            .column()
            .gap_0()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.line));
        for (index, label) in frame.labels.iter().enumerate() {
            let icon = match frame.kind {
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
            rows = if let Some(dialog) = dialog {
                let handler = dialog.actions[index].1.clone();
                rows.child(
                    self.interactive_row(row, label, cx, {
                        let transaction = frame.change_phase.is_some();
                        move |ui, w, c| {
                            if !transaction {
                                ui.dialog = None;
                            }
                            handler(ui, w, c);
                        }
                    })
                    .debug_selector(move || format!("dialog-choice-{index}")),
                )
            } else {
                rows.child(row)
            };
        }
        rows
    }

    fn dialog_footer(
        &self,
        frame: &ModalEcho,
        first: usize,
        dialog: Option<&Dialog>,
        cx: &Cx,
    ) -> Div {
        let p = self.palette();
        let live = dialog.is_some();
        let mut footer = self
            .row()
            .justify_end()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(rgb(p.line));
        let source_editor = matches!(frame.kind, DialogKind::SourceEditor { .. });
        let transaction = frame.change_phase.is_some();
        let overwrite = frame.change_phase == Some(changes::Phase::Reviewing)
            && frame
                .change_review
                .as_ref()
                .is_some_and(|review| review.warns_overwrite());
        if frame.can_close
            && !frame.bottom
            && ((!transaction && (frame.labels.len() - first == 1 || source_editor)) || overwrite)
        {
            footer = footer.child(
                self.button(
                    if frame.kind == DialogKind::DownloadFailure {
                        "nav.close"
                    } else {
                        "common.action.cancel"
                    },
                    cx,
                    Self::dismiss,
                )
                .debug_selector(|| "dialog-cancel".into())
                .when(!live, motion::passive),
            );
        }
        for (index, label) in frame.labels[first..].iter().enumerate() {
            let handler = dialog.map(|dialog| dialog.actions[first + index].1.clone());
            let pick = move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                if let Some(handler) = &handler {
                    if !source_editor && !transaction {
                        ui.dialog = None;
                    }
                    handler(ui, w, c);
                }
            };
            let button = if frame.kind == DialogKind::DownloadFailure {
                self.primary_button("refresh-cw", label, cx, pick)
            } else if frame.kind == DialogKind::Destructive {
                self.danger_button("trash", label, cx, pick)
            } else if first + index + 1 == frame.labels.len() {
                self.primary_button("", label, cx, pick)
            } else {
                self.button(label, cx, pick)
            };
            footer = footer.child(
                button
                    .debug_selector(move || format!("dialog-action-{index}"))
                    .when(!live, motion::passive),
            );
        }
        footer
    }

    fn render_modal(
        &self,
        frame: &ModalEcho,
        dialog: Option<&Dialog>,
        progress: f32,
        scrim: Option<Div>,
        transfer: Option<Stateful<Div>>,
        cx: &Cx,
    ) -> Div {
        let live = dialog.is_some();
        let language = frame.kind == DialogKind::Language;
        let mut content = self
            .dialog_content(frame, dialog, cx)
            .children(transfer)
            .when_some(frame.change_review.as_deref(), |content, review| {
                content.child(self.paint_change_review(
                    review,
                    frame.change_resources_open,
                    live,
                    cx,
                ))
            });
        let mut first_action = 0;
        if language {
            content = content.child(self.language_grid(dialog.expect("live language grid"), cx));
            first_action = LABELS.len();
        } else if frame.choice_list {
            content = content.child(self.choice_list(frame, dialog, cx));
            first_action = frame.labels.len();
        }
        let wide = matches!(
            frame.kind,
            DialogKind::Markdown
                | DialogKind::Config
                | DialogKind::Release
                | DialogKind::RepositoryFile
                | DialogKind::Announcements
        );
        let width = if frame.change_phase.is_some() {
            640.
        } else if frame.kind == DialogKind::DownloadFailure {
            480.
        } else if wide {
            820.
        } else if language {
            530.
        } else {
            610.
        };
        let header = self
            .modal_header(&frame.title, frame.kind)
            .when_some(frame.change_caption.as_ref(), |row, caption| {
                row.child(
                    self.sub(caption)
                        .text_xs()
                        .min_w_0()
                        .max_w(relative(0.58))
                        .truncate()
                        .debug_selector(|| "change-phase".into()),
                )
            })
            .when(frame.can_close, |row| {
                row.child(
                    self.tool("x", "nav.close", cx, Self::dismiss)
                        .debug_selector(|| "dialog-close".into())
                        .when(!live, motion::passive),
                )
            });
        let body = content.p_5().when(
            !matches!(frame.kind, DialogKind::InstallSource(_)),
            |body| body.opacity(frame.body_opacity),
        );
        let scroller = motion::scroll_body(
            div().min_h_0().when(!live, |body| body.flex_1()),
            body,
            "modal-body-scroll",
            &frame.scroll,
            live,
        );
        let panel = self
            .card()
            .p_0()
            .gap_0()
            .w(px(width * self.zoom().clamp(0.9, 1.45)))
            .when(!live, |panel| {
                let size = frame.size.get();
                panel.w(size.width).h(size.height)
            })
            .max_w(relative(0.92))
            .max_h(relative(0.90))
            .shadow_xl()
            .child(header)
            .children(
                matches!(
                    frame.change_phase,
                    Some(changes::Phase::Reviewing | changes::Phase::Executing)
                )
                .then(|| {
                    frame
                        .change_review
                        .as_deref()
                        .and_then(|review| self.paint_change_risks(review))
                })
                .flatten(),
            )
            .child(scroller)
            .when(first_action < frame.labels.len(), |panel| {
                panel.child(self.dialog_footer(frame, first_action, dialog, cx))
            });
        let layer = self.modal_layer(frame.bottom).children(scrim);
        if let Some(dialog) = dialog {
            // Typed input and recovery decisions must never discard/approve
            // merely because the user clicked outside the panel.
            let backdrop_dismiss = frame.can_close
                && !frame.bottom
                && !self.updates.locked
                && !matches!(
                    frame.kind,
                    DialogKind::ChangeTransaction(_)
                        | DialogKind::DownloadFailure
                        | DialogKind::DiscardConfig
                        | DialogKind::FrameworkGuide { .. }
                )
                && dialog.editor.is_none()
                && (dialog.fields.is_empty() || frame.kind == DialogKind::InstallSource(false));
            layer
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
                .child(
                    Surface::Modal.panel(
                        panel
                            .id("modal-panel")
                            .occlude()
                            .role(Role::Dialog)
                            .aria_label(frame.title.clone())
                            .debug_selector(|| "modal-panel".into()),
                        progress,
                        Some(frame.size.clone()),
                    ),
                )
        } else {
            layer.child(Surface::Modal.panel(panel, progress, None))
        }
    }
}
