use super::*;
use controls::Dialog;

impl Manager {
    pub(super) fn form(
        &mut self,
        title: &str,
        fields: &[(&str, String, bool)],
        window: &mut Window,
        cx: &mut Cx,
        submit: impl Fn(&mut Self, Vec<String>, &mut Window, &mut Cx) + 'static,
    ) {
        let fields: Vec<_> = fields
            .iter()
            .map(|(label, value, secret)| {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(*secret)
                        .default_value(value.clone())
                });
                (self.tr(label), state)
            })
            .collect();
        let inputs = fields.clone();
        self.dialog = Some(Dialog {
            kind: DialogKind::Plain,
            title: self.tr(title),
            body: String::new(),
            fields,
            editor: None,
            pictures: vec![],
            actions: vec![(
                self.tr("common.action.ok"),
                Rc::new(move |ui, w, c| {
                    let values = inputs
                        .iter()
                        .map(|(_, state)| state.read(c).value().to_string())
                        .collect();
                    submit(ui, values, w, c);
                }),
            )],
        });
    }

    pub(super) fn pick(
        &self,
        directory: bool,
        window: &mut Window,
        cx: &mut Cx,
        selected: impl FnOnce(&mut Self, String, &mut Window, &mut Cx) + 'static,
    ) {
        let task = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |ui, cx| {
            let result = task.await;
            let _ = ui.update_in(cx, |ui, w, c| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            selected(ui, path.to_string_lossy().into_owned(), w, c);
                        }
                    }
                    Ok(Err(error)) => ui.report(&error.to_string(), true),
                    _ => {}
                }
                c.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_release_link(&mut self, url: &str) {
        self.call(
            "open_release_page",
            json!({"url":url}),
            |ui, result, _, _| {
                if result["ok"] == false {
                    ui.report(text(&result["message"]), true);
                }
            },
        );
    }

    pub(super) fn open_link(&mut self, url: &str) {
        self.call("open_external_page", json!({"url":url}), |_, _, _, _| {});
    }
}
