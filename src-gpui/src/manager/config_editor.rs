//! Keep a config file's text and revision together. Errors during a save must
//! leave the user's text available for copying or another attempt.
use super::*;
use controls::Dialog;

pub(super) struct Editor {
    dll: Option<String>,
    name: String,
    revision: String,
    saved: String,
    input: Entity<TextareaState>,
}

impl Manager {
    pub(super) fn edit_config(&mut self, dll: Option<String>) {
        let command = if dll.is_some() {
            "read_mod_config"
        } else {
            "read_bepinex_config"
        };
        self.config_editor = None;
        self.info("common.loading", "");
        self.dialog.as_mut().unwrap().kind = DialogKind::Config;
        let id = self.call_result(command, json!({"dll_file":dll}), move |ui, result, w, c| {
            if ui
                .dialog
                .as_ref()
                .is_none_or(|d| d.kind != DialogKind::Config)
            {
                return;
            }
            match result {
                Ok(doc) => {
                    let saved = text(&doc["content"]).to_owned();
                    let input = c.new(|c| TextareaState::new(w, c).default_value(saved.clone()));
                    ui.config_editor = Some(Editor {
                        dll,
                        name: text(&doc["file_name"]).to_owned(),
                        revision: text(&doc["revision"]).to_owned(),
                        saved,
                        input,
                    });
                    ui.config_dialog("");
                }
                Err(error) => {
                    ui.dialog = None;
                    ui.report(&error, true);
                }
            }
        });
        self.latest.insert(command, id);
    }

    pub(super) fn config_dirty(&self, cx: &Cx) -> bool {
        self.config_editor
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).value().as_str() != editor.saved)
    }

    pub(super) fn saving_config(&self) -> bool {
        self.busy("save_mod_config") || self.busy("save_bepinex_config")
    }

    pub(super) fn config_dialog(&mut self, status: &str) {
        let Some(editor) = &self.config_editor else {
            return;
        };
        let mut actions = vec![];
        if !self.saving_config() {
            actions.push((
                self.tr("common.action.save"),
                Rc::new(|ui: &mut Self, _: &mut Window, c: &mut Cx| ui.save_config(c)) as Handler,
            ));
        }
        self.dialog = Some(Dialog {
            kind: DialogKind::Config,
            title: editor.name.clone(),
            body: crate::locale::backend_message(&self.prefs.locale, status),
            fields: vec![],
            editor: Some(editor.input.clone()),
            pictures: vec![],
            actions,
        });
    }

    pub(super) fn save_config(&mut self, cx: &Cx) {
        if self.saving_config() || self.updates.locked {
            return;
        }
        if yes(&self.data("game")["kitchen_running"]) {
            self.config_dialog("common.gameRunning");
            return;
        }
        if !self.config_dirty(cx) {
            self.config_dialog("");
            return;
        }
        let Some(editor) = &self.config_editor else {
            return;
        };
        let command = if editor.dll.is_some() {
            "save_mod_config"
        } else {
            "save_bepinex_config"
        };
        let content = editor.input.read(cx).value().to_string();
        let args = json!({"dll_file":editor.dll,"revision":editor.revision,"content":content});
        self.call_result(command, args, move |ui, result, _, c| match result {
            Ok(doc) => {
                let Some(editor) = &mut ui.config_editor else {
                    return;
                };
                editor.revision = text(&doc["revision"]).to_owned();
                editor.saved = content;
                ui.config_dialog(if ui.config_dirty(c) {
                    "tools.unsaved"
                } else {
                    "common.saved"
                });
            }
            Err(error) => ui.config_dialog(&error),
        });
        self.config_dialog("common.loading");
    }

    pub(super) fn dismiss_config(&mut self, cx: &Cx) {
        self.latest.insert("read_mod_config", self.next + 1);
        self.latest.insert("read_bepinex_config", self.next + 1);
        if self.config_dirty(cx) {
            let name = self.config_editor.as_ref().unwrap().name.clone();
            self.ask("mapPublish.discardDraftTitle", &name, |ui, _, _| {
                ui.config_editor = None;
                ui.report("tools.unsavedChangesWereDiscarded", false);
            });
            self.dialog.as_mut().unwrap().kind = DialogKind::DiscardConfig;
        } else {
            self.dialog = None;
            self.config_editor = None;
        }
    }
}

#[cfg(all(test, feature = "visual-check"))]
mod tests {
    use super::{DialogKind, Message, Value, json};
    use crate::manager::interaction_tests::Desktop;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn save_failure_keeps_the_editor_and_success_advances_its_revision(cx: &mut TestAppContext) {
        let desktop = Desktop::new(cx);
        desktop.boot(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, _, _| {
            ui.edit_config(Some("plugins/Chef.dll".into()))
        });
        desktop.answer(
            cx,
            "read_mod_config",
            json!({"file_name":"Chef.cfg","revision":"r1","content":"flag = true"}),
        );
        desktop.update(cx, |ui, w, c| {
            ui.config_editor
                .as_ref()
                .unwrap()
                .input
                .update(c, |input, c| input.set_value("flag = false", w, c));
        });
        desktop.choose(cx, "common.action.save");
        let write = desktop.request("save_mod_config");
        assert_eq!(
            write.args,
            json!({"dll_file":"plugins/Chef.dll","revision":"r1","content":"flag = false"})
        );
        desktop.update(cx, |ui, w, c| {
            assert!(!ui.can_dismiss());
            ui.receive(
                Message::Reply {
                    id: write.id,
                    result: Err("config.writeFailedReason?reason=busy".into()),
                },
                w,
                c,
            );
            assert!(ui.config_dirty(c));
            assert!(ui.dialog.as_ref().unwrap().body.contains("busy"));
            ui.quit(w, c);
            assert!(ui.dialog.as_ref().unwrap().kind == DialogKind::DiscardConfig);
            ui.dismiss(w, c);
            assert!(ui.config_dirty(c));
        });
        desktop.choose(cx, "common.action.save");
        desktop.answer(
            cx,
            "save_mod_config",
            json!({"revision":"r2","content":"flag = false"}),
        );
        desktop.update(cx, |ui, w, c| {
            assert!(!ui.config_dirty(c));
            assert_eq!(ui.config_editor.as_ref().unwrap().revision, "r2");
            ui.dismiss(w, c);
            assert!(ui.config_editor.is_none());
        });
        assert!(desktop.requests.try_recv().is_err());
    }

    #[gpui_kit::test]
    fn a_closed_read_cannot_replace_a_newer_bepinex_editor(cx: &mut TestAppContext) {
        let desktop = Desktop::new(cx);
        desktop.boot(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, w, c| {
            ui.edit_config(Some("example.dll".into()));
            ui.dismiss(w, c);
            ui.edit_config(None);
        });
        let previous = desktop.request("read_mod_config");
        desktop.answer(
            cx,
            "read_bepinex_config",
            json!({"file_name":"BepInEx.cfg","content":"[General]","revision":"v"}),
        );
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: previous.id,
                    result: Ok(Value::Null),
                },
                w,
                c,
            );
            assert_eq!(ui.dialog.as_ref().unwrap().title, "BepInEx.cfg");
        });
    }
}
