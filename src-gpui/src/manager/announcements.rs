use super::*;
use std::sync::LazyLock;

static PROTOCOL: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../src/announcements/protocol.json")).unwrap()
});

pub(super) fn read_limit() -> usize {
    PROTOCOL["maxItems"].as_u64().unwrap() as usize * 4
}

impl Manager {
    pub(super) fn announcements(&mut self, fresh: bool) {
        let command = "get_announcements";
        let locale = &self.prefs.locale;
        self.data.remove("announcements");
        let id = self.call_result(
            command,
            json!({"language":locale,"fresh":fresh}),
            |ui, result, _, _| {
                ui.data.insert("announcements", result.unwrap_or_default());
                // Recording read IDs is tied to displaying the actual list.
                // A slow response must not reopen a dismissed dialog.
                if ui.showing_panel(Panel::Announcements) {
                    ui.read_announcements();
                }
                if ui
                    .dialog
                    .as_ref()
                    .is_some_and(|d| d.kind == DialogKind::Announcements)
                {
                    ui.show_announcements();
                }
            },
        );
        self.latest.insert(command, id);
    }

    pub(super) fn show_announcements(&mut self) {
        if !self.data.contains_key("announcements") && !self.busy("get_announcements") {
            self.announcements(false);
        }
        self.read_announcements();
        let mut actions = vec![(
            self.tr("announcements.open"),
            Rc::new(|ui: &mut Self, _: &mut Window, _: &mut Cx| ui.announcement_site()) as Handler,
        )];
        if self.data.contains_key("announcements") {
            actions.push((
                self.tr("common.action.refresh"),
                Rc::new(|ui, _, _| {
                    ui.announcements(true);
                    ui.show_announcements();
                }),
            ));
        }
        let body = self.announcement_text();
        self.choices("announcements.title", actions);
        let dialog = self.dialog.as_mut().unwrap();
        dialog.body = body;
        dialog.kind = DialogKind::Announcements;
    }

    pub(super) fn announcement_site(&mut self) {
        self.open_link(text(&PROTOCOL["origin"]));
    }

    pub(super) fn read_announcements(&mut self) {
        let mut ids = list(&self.data("announcements")["announcements"])
            .iter()
            .map(|entry| text(&entry["id"]).to_owned())
            .collect::<Vec<_>>();
        if ids
            .iter()
            .any(|id| !self.prefs.read_announcements.contains(id))
        {
            for id in &self.prefs.read_announcements {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            ids.truncate(read_limit());
            self.prefs.read_announcements = ids;
            self.save_prefs();
        }
    }

    pub(super) fn announcement_text(&self) -> String {
        match self.data.get("announcements") {
            None => self.tr("announcements.loading"),
            Some(Value::Null) => self.tr("announcements.unavailable"),
            Some(snapshot) if list(&snapshot["announcements"]).is_empty() => {
                self.tr("announcements.empty")
            }
            Some(snapshot) => {
                let mut lines = vec![];
                for entry in list(&snapshot["announcements"]) {
                    lines.push(format!(
                        "### {}   {}\n\n{}",
                        text(&entry["published_at"]),
                        text(&entry["title"]),
                        text(&entry["body"])
                    ));
                }
                lines.join("\n\n")
            }
        }
    }
}
