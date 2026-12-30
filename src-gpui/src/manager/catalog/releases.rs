use super::*;

impl Manager {
    fn loading_release(&mut self) -> DialogKind {
        self.info("common.action.install", &self.tr("common.loading"));
        let kind = DialogKind::ReleaseLoading(self.next + 1);
        self.dialog.as_mut().unwrap().kind = kind;
        kind
    }

    fn waiting_for_release(&self, kind: DialogKind) -> bool {
        !self.updates.locked
            && self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.kind == kind)
    }

    pub(in crate::manager) fn releases(
        &mut self,
        repo: Value,
        map: bool,
        replacement: Option<String>,
    ) {
        if map || self.localized(&repo, "note").trim().is_empty() {
            self.show_releases(repo, map, replacement);
            return;
        }
        // First-install notices depend on the current manifests, including
        // legacy GUID bindings. The plan rechecks them against its own scan.
        let loading = self.loading_release();
        let id = self.call_result(
            "preview_mod_install_note",
            json!({"repository_id":repo["id"]}),
            move |ui, result, _, _| {
                if !ui.waiting_for_release(loading) {
                    return;
                }
                match result {
                    Ok(note) => {
                        let mut repo = repo;
                        repo["note"] = note["note"].clone();
                        repo["note_i18n"] = note["note_i18n"].clone();
                        ui.show_releases(repo, false, replacement);
                    }
                    Err(error) => ui.info("common.action.install", &ui.tr(&error)),
                }
            },
        );
        self.latest.insert("preview_mod_install_note", id);
    }

    fn show_releases(&mut self, repo: Value, map: bool, replacement: Option<String>) {
        if repo["download_mode"] == "repository_file" {
            let mut body = self.localized(&repo, "note");
            if let Some(path) = repo["file_path"].as_str() {
                body.push_str(&format!("\n\n`{}/{}`", text(&repo["branch"]), path));
            }
            let title = self.title(&repo);
            self.ask(&title, "", move |ui, _, _| {
                ui.install_release(&repo, false, &Value::Null, None, None)
            });
            let dialog = self.dialog.as_mut().unwrap();
            dialog.kind = DialogKind::RepositoryFile;
            dialog.body = body;
            return;
        }
        let releases = list(&repo["cached_releases"]);
        if releases.is_empty() {
            let (cmd, args) = if map {
                ("refresh_map_releases", json!({"map_id":repo["id"]}))
            } else {
                (
                    "refresh_mod_repository",
                    json!({"repository_id":repo["id"]}),
                )
            };
            let loading = self.loading_release();
            self.call_result(cmd, args, move |ui, result, _, _| {
                ui.load(if map { "get_maps" } else { "native_catalog" });
                if !ui.waiting_for_release(loading) {
                    return;
                }
                match result {
                    Err(tag) => ui.info("common.action.install", &ui.tr(&tag)),
                    Ok(result) if list(&result["cached_releases"]).is_empty() => ui.info(
                        "common.action.install",
                        &ui.tr("source.noInstallableRelease"),
                    ),
                    Ok(mut result) => {
                        let mut updated = repo;
                        updated["cached_releases"] = result["cached_releases"].take();
                        ui.show_releases(updated, map, replacement);
                    }
                }
            });
            return;
        }
        let repo = Rc::new(repo);
        let mut actions = vec![];
        for (index, release) in list(&repo["cached_releases"]).iter().enumerate() {
            let tag = text(&release["tag_name"]);
            if tag.is_empty() || yes(&release["draft"]) {
                continue;
            }
            let label = if yes(&release["prerelease"]) {
                format!("{tag} · {}", self.tr("modsOnline.preRelease"))
            } else {
                tag.to_owned()
            };
            let source = repo.clone();
            let target = replacement.clone();
            actions.push((
                label,
                Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                    ui.assets(source.clone(), map, index, target.clone());
                }) as Handler,
            ));
        }
        if actions.is_empty() {
            self.info(
                "common.action.install",
                &self.tr("source.noInstallableRelease"),
            );
            return;
        }
        self.choices(&self.title(&repo), actions);
        self.dialog.as_mut().unwrap().kind = DialogKind::ReleaseList;
    }

    fn assets(&mut self, repo: Rc<Value>, map: bool, index: usize, replacement: Option<String>) {
        // Keep the tag, asset and source from a single immutable snapshot.
        // Every install button names its file, including the default asset.
        let release = &repo["cached_releases"][index];
        let tag = text(&release["tag_name"]);
        let mut body = self.package_notes(&repo, release, map);
        let mut actions = vec![];
        let files = online::available_assets(&repo, release, map);
        if files.is_empty() {
            body.push_str("\n\n");
            body.push_str(&self.tr("tools.noAssetInThisReleaseMatchesTheAssetRules"));
        }
        let source = repo.clone();
        let target = replacement.clone();
        actions.push((
            self.tr("modsOnline.versions"),
            Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                ui.show_releases((*source).clone(), map, target.clone());
            }) as Handler,
        ));
        for file in files {
            let name = text(&file["name"]).to_owned();
            let mut label = format!("{} · {name}", self.tr("modsOnline.installThisVersion"));
            if file["size"].as_u64().is_some_and(|bytes| bytes > 0) {
                label.push_str(&format!("   {}", framework::size_text(&file["size"])));
            }
            if let Some(count) = file["download_count"].as_u64() {
                label.push_str(&format!("   {} {count}", self.tr("dialogs.downloads")));
            }
            let source = repo.clone();
            let target = replacement.clone();
            actions.push((
                label,
                Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                    ui.install_release(
                        &source,
                        map,
                        &source["cached_releases"][index],
                        Some(name.clone()),
                        target.clone(),
                    );
                }) as Handler,
            ));
        }
        self.choices(&format!("{}  {tag}", self.title(&repo)), actions);
        let dialog = self.dialog.as_mut().unwrap();
        dialog.body = body;
        dialog.kind = DialogKind::Release;
        self.review_relations(map, text(&repo["id"]), tag);
    }
}

#[cfg(test)]
mod tests {
    use super::{json, online::available_assets};

    #[test]
    fn only_downloadable_matching_files_are_offered_and_shared_maps_keep_one_asset() {
        let release = json!({"assets":[
            {"name":"notes.txt","download_url":"fixture"},
            {"name":"special.ZIP","download_url":"fixture"},
            {"name":"empty.zip","download_url":"  "},
            {"name":"optional.dll","download_url":"fixture"}
        ]});
        let repo = json!({"asset_rules":[{"type":"glob","value":"*.zip"},{"type":"exact","value":"Optional.DLL"}]});
        let files = available_assets(&repo, &release, false);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["name"], "special.ZIP");
        assert_eq!(files[1]["name"], "optional.dll");
        assert!(available_assets(&json!({}), &release, false).is_empty());
        assert_eq!(available_assets(&json!({}), &release, true).len(), 3);
        let shared = json!({"shared_release_notes":true});
        assert_eq!(available_assets(&shared, &release, true).len(), 1);
    }
}
