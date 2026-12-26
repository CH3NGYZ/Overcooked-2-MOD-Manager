//! The catalog and publishing flows share a full-sized file target. A drop
//! still goes through the application-level classification and audit path.
use super::*;
use controls::{Dialog, DialogKind, glyph};

impl Manager {
    pub(in crate::manager) fn drop_zone(
        &self,
        label: &str,
        hint: &str,
        cx: &Cx,
        choose: impl Fn(&mut Manager, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        let title = self.tr(label);
        self.button_base(cx, choose)
            .role(Role::Button)
            .tab_index(0)
            .aria_label(title.clone())
            .debug_selector(|| "drop-zone".into())
            .flex_col()
            .gap_2()
            .w_full()
            .min_h_32()
            .p_5()
            .bg(p.tint(p.accent))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_xl()
            .hover(move |s| s.border_color(rgb(p.accent)))
            .focus_visible(move |s| s.border_color(rgb(p.accent)))
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.bg(rgb(p.card).blend(rgba((p.accent << 8) | 0x3a)))
                    .border_color(rgb(p.accent))
            })
            .child(glyph("file-up", p.accent).size_7())
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_center()
                    .child(title),
            )
            .when(!hint.is_empty(), |area| {
                area.child(self.sub(hint).text_center().text_xs())
            })
    }

    pub(in crate::manager) fn open_install(&mut self, w: &mut Window, c: &mut Cx) {
        if self.dialog.is_some() || self.updates.locked || self.applying() {
            return;
        }
        let map = matches!(self.page, Page::OnlineMaps | Page::LocalMaps);
        let title = if map {
            "levelSet.installMap"
        } else {
            "tools.installMod"
        };
        let url = c.new(|c| InputState::new(w, c).placeholder("https://example.com/package.zip"));
        c.subscribe(&url, |ui, _, event: &InputEvent, c| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                ui.submit_install_url(c);
            }
        })
        .detach();
        self.dialog = Some(Dialog {
            kind: DialogKind::InstallSource(false),
            title: self.tr(title),
            body: String::new(),
            actions: vec![],
            fields: vec![("URL".into(), url)],
            editor: None,
            pictures: vec![],
        });
    }

    pub(super) fn choosing_source(&self) -> bool {
        matches!(
            self.dialog.as_ref().map(|d| d.kind),
            Some(DialogKind::InstallSource(_))
        )
    }

    pub(super) fn install_types(&self) -> &'static str {
        if matches!(
            self.page,
            Page::OnlineMaps | Page::LocalMaps | Page::Publish
        ) {
            ".zip"
        } else {
            ".dll / .zip"
        }
    }

    pub(super) fn install_error(&mut self, message: &str) {
        if self.choosing_source() {
            let body = self.tr(message);
            self.dialog.as_mut().unwrap().body = body;
        } else {
            self.report(message, true);
        }
    }

    fn submit_install_url(&mut self, c: &mut Cx) {
        let Some(dialog) = self
            .dialog
            .as_ref()
            .filter(|d| d.kind == DialogKind::InstallSource(true))
        else {
            return;
        };
        let input = dialog.fields[0].1.read(c).value().trim().to_string();
        if url::Url::parse(&input)
            .is_ok_and(|v| matches!(v.scheme(), "http" | "https") && v.host_str().is_some())
        {
            let map = matches!(self.page, Page::OnlineMaps | Page::LocalMaps);
            self.dialog = None;
            self.import_source(map, "url", input);
        } else {
            self.install_error(&format!(
                "tools.enterADirectUrlForFiles?types={}",
                self.install_types()
            ));
        }
        c.notify();
    }

    fn choose_install_file(&mut self, w: &mut Window, c: &mut Cx) {
        self.pick(false, w, c, |ui, path, w, c| {
            if !ui.choosing_source() {
                return;
            }
            let lower = path.to_ascii_lowercase();
            let supported = lower.ends_with(".zip")
                || (ui.install_types() != ".zip" && lower.ends_with(".dll"));
            if !supported {
                ui.install_error(&format!(
                    "tools.onlyFileTypesAreSupported?types={}",
                    ui.install_types()
                ));
            } else {
                ui.dialog = None;
                ui.dropped(path, w, c);
            }
        });
    }

    pub(in crate::manager) fn install_panel(&self, dialog: &Dialog, online: bool, cx: &Cx) -> Div {
        let p = self.palette();
        let mut tabs = self
            .row()
            .flex_nowrap()
            .rounded_lg()
            .bg(rgb(p.body))
            .gap_1()
            .p_1();
        for (link, label, icon) in [
            (false, "tools.localFile", "folder-open"),
            (true, "tools.directUrl", "link"),
        ] {
            let active = online == link;
            let caption = self.tr(label);
            tabs = tabs.child(
                self.clickable(cx, move |ui, w, c| {
                    if let Some(dialog) = ui.dialog.as_mut() {
                        dialog.kind = DialogKind::InstallSource(link);
                        dialog.body.clear();
                        if link {
                            dialog.fields[0].1.update(c, |s, c| s.focus(w, c));
                        }
                    }
                })
                .aria_selected(active)
                .aria_label(caption.clone())
                .debug_selector(|| label.into())
                .flex_1()
                .flex_shrink(1.)
                .min_w_0()
                .gap_2()
                .min_h_9()
                .px_2()
                .text_sm()
                .when(active, |b| {
                    b.bg(rgb(p.tile)).font_weight(FontWeight::SEMIBOLD)
                })
                .child(glyph(icon, if active { p.accent } else { p.muted }))
                .child(caption),
            );
        }
        let mut body = self.column().gap_4().child(tabs);
        let kinds = self.install_types();
        body = if online {
            body.child(self.sub(&format!(
                "tools.pasteADirectDownloadUrlForFiles?types={kinds}"
            )))
            .child(Input::new(&dialog.fields[0].1).cleanable(true))
            .child(
                self.row().justify_end().child(
                    self.primary_button("download", "tools.downloadAndAnalyze", cx, |ui, _, c| {
                        ui.submit_install_url(c)
                    })
                    .debug_selector(|| "install-download".into()),
                ),
            )
        } else {
            body.child(
                self.drop_zone(
                    &format!("tools.dropFilesHereOrClickToChoose?types={kinds}"),
                    "",
                    cx,
                    Self::choose_install_file,
                )
                .min_h_48(),
            )
        };
        body.when(!dialog.body.is_empty(), |body| {
            body.child(self.sub(&dialog.body).text_color(rgb(p.danger)))
        })
    }
}
