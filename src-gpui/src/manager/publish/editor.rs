//! Keep mutable fields in a local draft until the author confirms a write.
//! Log, metadata and version saves have distinct scopes, as in mapPublishRelease.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Body,
    Metadata,
    Upload,
    Versions,
}

pub(super) struct Draft {
    pub release: Value,
    pub request: Value,
    pub mode: Mode,
    pub dirty: bool,
    pub override_edit: Option<Value>,
}

const TRANSLATIONS: [(&str, &str); 3] = [
    ("name_i18n", "mapPublish.nameI18n"),
    ("group_i18n", "mapPublish.groupI18n"),
    ("note_i18n", "mapPublish.noteI18n"),
];

fn defaults(meta: &mut Value) {
    let name = text(&meta["level_set_name"]).trim().to_owned();
    let zh = text(&meta["level_set_name_zh"]).trim().to_owned();
    let author = text(&meta["author"]).trim().to_owned();
    for (key, locale, value) in [
        ("name_i18n", "en", &name),
        (
            "name_i18n",
            "zh-CN",
            if zh.is_empty() { &name } else { &zh },
        ),
        ("group_i18n", "en", &author),
        ("group_i18n", "zh-CN", &author),
    ] {
        if !value.is_empty() && text(&meta[key][locale]).trim().is_empty() {
            meta[key][locale] = json!(value);
        }
    }
}

fn complete(table: &Value) -> bool {
    table.as_object().is_none_or(|table| {
        table.is_empty()
            || ["zh-CN", "en"]
                .iter()
                .all(|key| table.get(*key).is_some_and(|v| !text(v).trim().is_empty()))
    })
}

fn check(draft: &Draft, releases: &[Value]) -> Result<(), String> {
    let tag = text(&draft.request["tag"]);
    if draft.release["id"].is_null() {
        if tag.is_empty() || tag.len() > 100 || !tag.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let value =
                percent_encoding::utf8_percent_encode(tag, percent_encoding::NON_ALPHANUMERIC);
            return Err(format!("mapPublish.invalidTag?value={value}"));
        }
        if releases.iter().any(|other| other["tag"] == tag) {
            return Err(format!("mapPublish.tagExists?tag={tag}"));
        }
    }
    let meta = &draft.request["metadata"];
    if text(&meta["level_set_name"]).trim().is_empty() {
        return Err("mapPublish.missingLevelSetName".into());
    }
    if draft.release["metadata"].is_object()
        && !zip::same_identity(meta, &draft.release["metadata"])
    {
        return Err("mapPublish.zipIdentityMismatch".into());
    }
    if draft.mode != Mode::Versions && TRANSLATIONS.iter().any(|&(key, _)| !complete(&meta[key])) {
        return Err("mapPublish.i18nHint".into());
    }
    let template = text(&meta["asset"]);
    if !template.is_empty() && asset_name(template, "1").is_none() {
        return Err("mapPublish.assetNeedsVersion".into());
    }
    if draft.mode == Mode::Versions && list(&meta["asset_versions"]).is_empty() {
        return Err("mapPublish.versionMapEmpty".into());
    }
    Ok(())
}

impl Manager {
    pub(in crate::manager) fn draft_dirty(&self) -> bool {
        self.publish.draft.as_ref().is_some_and(|d| d.dirty)
    }

    pub(in crate::manager) fn discard_draft(&mut self) {
        self.publish.draft = None;
    }

    pub(super) fn edit_release(&mut self, release: Value, mode: Mode, w: &mut Window, c: &mut Cx) {
        let mut request = self.publish.coordinates();
        if !self.publish.repo.is_object() || !yes(&self.publish.repo["push"]) {
            return;
        }
        request["release_id"] = release["id"].clone();
        request["body"] = json!(text(&release["body"]));
        request["tag"] = release["tag"].clone();
        if mode == Mode::Body {
            self.change_log(request, w, c);
            return;
        }
        let inspection = &self.publish.inspection;
        if mode == Mode::Upload
            && let Err(tag) = zip::validate(inspection, &release["metadata"])
        {
            self.report(&tag, true);
            return;
        }
        let mut meta = metadata_for(inspection, &release);
        if release["id"].is_null() {
            let suggested = zip::suggested_tag(text(&meta["level_set_name"]));
            request["tag"] = if self.publish.releases.iter().any(|r| r["tag"] == suggested) {
                json!("")
            } else {
                json!(suggested)
            };
        }
        if mode != Mode::Versions {
            defaults(&mut meta);
        }
        super::relations::canonicalize(&mut meta);
        if mode == Mode::Versions || mode == Mode::Upload {
            meta["asset_versions"] = json!(versions::rows(&release));
        }
        request["metadata"] = meta;
        let show_form = release["metadata"].is_null();
        self.publish.draft = Some(Draft {
            release,
            request,
            mode,
            dirty: false,
            override_edit: None,
        });
        self.status.clear();
        if show_form {
            self.basic_fields(w, c);
        }
    }

    fn basic_fields(&mut self, w: &mut Window, c: &mut Cx) {
        let Some(draft) = &self.publish.draft else {
            return;
        };
        let initial = &draft.request["metadata"];
        let mut fields = vec![];
        let mut keys = vec![];
        if draft.release["id"].is_null() {
            fields.push((
                "mapPublish.tagLabel",
                text(&draft.request["tag"]).to_string(),
                false,
            ));
            keys.push("tag");
        }
        if draft.release["metadata"].is_null() {
            for (label, key) in [
                ("mapPublish.levelSetName", "level_set_name"),
                ("mapPublish.levelSetNameZh", "level_set_name_zh"),
                ("mapPublish.author", "author"),
            ] {
                fields.push((label, text(&initial[key]).into(), false));
                keys.push(key);
            }
        }
        fields.push((
            "mapPublish.mapidLabel",
            text(&initial["mapid"]).into(),
            false,
        ));
        keys.push("mapid");
        self.form(
            "mapPublish.stepMetadataTitle",
            &fields,
            w,
            c,
            move |ui, values, _, _| {
                let Some(draft) = &mut ui.publish.draft else {
                    return;
                };
                let old = draft.request["metadata"].clone();
                for (&key, value) in keys.iter().zip(values) {
                    let value = value.trim();
                    if key == "tag" {
                        draft.request["tag"] = json!(value);
                    } else if key == "mapid" && value.is_empty() {
                        draft.request["metadata"][key] = Value::Null;
                    } else {
                        draft.request["metadata"][key] = json!(value);
                    }
                }
                let meta = &mut draft.request["metadata"];
                let mut previous = old.clone();
                for (key, _) in TRANSLATIONS {
                    previous[key] = json!({});
                }
                defaults(&mut previous);
                for key in ["name_i18n", "group_i18n"] {
                    for locale in ["zh-CN", "en"] {
                        if meta[key][locale] == previous[key][locale]
                            && let Some(values) = meta[key].as_object_mut()
                        {
                            values.remove(locale);
                        }
                    }
                }
                defaults(meta);
                draft.dirty = true;
            },
        );
    }

    fn edit_translation(&mut self, key: &'static str, label: &str, w: &mut Window, c: &mut Cx) {
        let Some(draft) = &self.publish.draft else {
            return;
        };
        let values = &draft.request["metadata"][key];
        let fields = LABELS
            .iter()
            .map(|(code, name)| (name.as_str(), text(&values[code]).to_string(), false))
            .collect::<Vec<_>>();
        self.form(label, &fields, w, c, move |ui, values, _, _| {
            let Some(draft) = &mut ui.publish.draft else {
                return;
            };
            let table = &mut draft.request["metadata"][key];
            if !table.is_object() {
                *table = json!({});
            }
            let map = table.as_object_mut().unwrap();
            for (code, value) in LABELS.keys().zip(values) {
                if value.trim().is_empty() {
                    map.remove(code);
                } else {
                    map.insert(code.clone(), json!(value.trim()));
                }
            }
            draft.dirty = true;
        });
        self.dialog.as_mut().unwrap().body = self.tr("mapPublish.i18nHint");
    }

    // Omitting metadata on a log-only edit preserves the current remote block.
    fn change_log(&mut self, request: Value, w: &mut Window, c: &mut Cx) {
        let input =
            c.new(|c| TextareaState::new(w, c).default_value(text(&request["body"]).to_owned()));
        self.dialog = Some(Dialog {
            kind: DialogKind::Plain,
            title: self.tr("mapPublish.bodyLabel"),
            body: text(&request["tag"]).into(),
            fields: vec![],
            pictures: vec![],
            editor: Some(input.clone()),
            actions: vec![(
                self.tr("common.action.save"),
                Rc::new(move |ui, _, c| {
                    let value = json!(input.read(c).value().to_string());
                    if let Some(draft) = &mut ui.publish.draft {
                        draft.request["body"] = value;
                        draft.dirty = true;
                    } else {
                        let mut request = request.clone();
                        request["body"] = value;
                        ui.save_release(request);
                    }
                }),
            )],
        });
    }

    pub(super) fn submit_draft(&mut self, upload: bool) {
        let Some(draft) = &self.publish.draft else {
            return;
        };
        if draft.override_edit.is_some() {
            return;
        }
        if let Err(tag) = check(draft, &self.publish.releases) {
            self.report(&tag, true);
            return;
        }
        let mut request = draft.request.clone();
        if upload {
            request["metadata"]["asset_versions"] = json!(versions::rows(&draft.release));
            self.confirm_zip(draft.release.clone(), request);
        } else {
            self.save_release(request);
        }
    }

    pub(super) fn edit_page(&self, draft: &Draft, cx: &Cx) -> Div {
        let request = &draft.request;
        let meta = &request["metadata"];
        let mut actions = self.row().child(self.button(
            "modChanges.compressionRecovery.cancelIgnore",
            cx,
            |ui, _, _| {
                if ui.draft_dirty() {
                    ui.ask(
                        "mapPublish.discardDraftTitle",
                        "mapPublish.discardDraftConfirm",
                        |ui, _, _| ui.discard_draft(),
                    );
                } else {
                    ui.discard_draft();
                }
            },
        ));
        let mut page = self.column().child(
            self.card()
                .child(self.heading("mapPublish.documentCardTitle"))
                .child(self.sub(&self.release_summary(request))),
        );
        if draft.mode == Mode::Versions {
            page = page.child(self.version_editor(meta, draft.override_edit.as_ref(), cx));
            if draft.override_edit.is_some() {
                return page;
            }
            actions = actions.child(self.primary_button(
                "save",
                "mapPublish.saveVersions",
                cx,
                |ui, _, _| ui.submit_draft(false),
            ));
        } else {
            let mut form = self.row().child(self.button(
                "mapPublish.stepMetadataTitle",
                cx,
                Self::basic_fields,
            ));
            if draft.release["id"].is_null() || draft.mode == Mode::Upload {
                form = form.child(self.button("mapPublish.bodyLabel", cx, |ui, w, c| {
                    if let Some(draft) = &ui.publish.draft {
                        ui.change_log(draft.request.clone(), w, c);
                    }
                }));
            }
            for (key, label) in TRANSLATIONS {
                form = form.child(self.button(label, cx, move |ui, w, c| {
                    ui.edit_translation(key, label, w, c)
                }));
            }
            page = page.child(form).child(self.relation_editor(meta, None, cx));
            if draft.mode != Mode::Upload {
                actions = actions.child(self.primary_button(
                    "save",
                    "mapPublish.saveMetadata",
                    cx,
                    |ui, _, _| ui.submit_draft(false),
                ));
            }
            let mut zip = self.column().child(self.publish_drop_zone(cx));
            if !self.publish.zip.is_empty() {
                let info = &self.publish.inspection;
                zip = zip.child(self.sub(&format!(
                    "{}   {}",
                    self.tr("mapPublish.inspectionInfoVersion"),
                    text(&info["info_version"])
                )));
                actions = actions.child(self.primary_button(
                    "cloud-upload",
                    "mapPublish.continueToUpload",
                    cx,
                    |ui, _, _| ui.submit_draft(true),
                ));
            }
            page = page.child(zip);
        }
        page.child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::{complete, defaults, json};

    #[test]
    fn i18n_defaults_keep_explicit_and_extra_locales() {
        let mut meta =
            json!({"level_set_name":"Test","author":"A","name_i18n":{"zh-CN":"名字","sv":"Namn"}});
        defaults(&mut meta);
        assert_eq!(
            meta["name_i18n"],
            json!({"zh-CN":"名字","en":"Test","sv":"Namn"})
        );
        assert_eq!(meta["group_i18n"]["en"], "A");
        assert!(complete(&meta["group_i18n"]));
        assert!(!complete(&json!({"en":"Note"})));
        assert!(complete(&json!({})));
    }
}
