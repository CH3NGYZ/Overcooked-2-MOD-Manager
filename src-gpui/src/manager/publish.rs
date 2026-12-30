//! Map publishing uses the same OAuth callback and authenticated Rust client.
//! A successful ZIP inspection never writes to the remote repository.
use super::*;
use controls::{Dialog, glyph};

mod account;
mod editor;
#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests;
mod permission;
mod relations;
mod versions;
mod zip;

const PLACEHOLDER: &str = "${version}";

#[derive(Default)]
pub(super) struct Publisher {
    gitcode: bool,
    generation: u64,
    authorization: Value,
    needs_install: bool,
    all_repositories: bool,
    auth: Value,
    issue: Option<permission::Issue>,
    repos: Vec<Value>,
    repo: Value,
    releases: Vec<Value>,
    inspection: Value,
    zip: String,
    draft: Option<editor::Draft>,
}

impl Publisher {
    fn provider(&self) -> &'static str {
        if self.gitcode { "gitcode" } else { "github" }
    }
    fn coordinates(&self) -> Value {
        json!({"provider":self.provider(),"owner":self.repo["owner"],"repository":self.repo["name"]})
    }
}

fn asset_name(template: &str, version: &str) -> Option<String> {
    let version = version.trim();
    if !zip::version_text(version) || !template.contains(PLACEHOLDER) {
        return None;
    }
    let name = template.trim().replace(PLACEHOLDER, version);
    if name.len() > 200
        || name.starts_with('.')
        || !name.to_lowercase().ends_with(".zip")
        || name
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
    {
        None
    } else {
        Some(name)
    }
}

fn metadata_for(inspection: &Value, release: &Value) -> Value {
    if release["metadata"].is_object() {
        return release["metadata"].clone();
    }
    if zip::validate(inspection, &Value::Null).is_err() {
        return json!({});
    }
    let mut value = json!({});
    for key in [
        "level_set_name",
        "level_set_name_zh",
        "author",
        "level_names",
        "requires",
    ] {
        if !inspection[key].is_null() {
            value[key] = inspection[key].clone();
        }
    }
    value
}

impl Manager {
    fn same_publisher(&self, generation: u64, coords: &Value) -> bool {
        self.page == Page::Publish
            && !self.updates.locked
            && yes(&self.publish.repo["push"])
            && self.publish.generation == generation
            && self.publish.coordinates() == *coords
    }

    fn publish_releases(&mut self) {
        let coords = self.publish.coordinates();
        let revision = self.publish.generation;
        let id = self.call(
            "list_publish_releases",
            coords.clone(),
            move |ui, releases, _, _| {
                if ui.publish.coordinates() == coords && revision == ui.publish.generation {
                    ui.publish.releases = list(&releases).to_vec();
                }
            },
        );
        self.latest.insert("list_publish_releases", id);
    }

    fn release_summary(&self, request: &Value) -> String {
        format!(
            "{}  {}/{}   {}\n{}    {}\n{}\n{}",
            text(&request["provider"]),
            text(&request["owner"]),
            text(&request["repository"]),
            text(&request["tag"]),
            text(&request["metadata"]["level_set_name"]),
            text(&request["metadata"]["level_set_name_zh"]),
            text(&request["metadata"]["author"]),
            text(&request["body"])
        )
    }

    fn save_release(&mut self, request: Value) {
        let rev = self.publish.generation;
        let coords = self.publish.coordinates();
        self.ask(
            "mapPublish.publishEntry",
            &self.release_summary(&request),
            move |ui, _, _| {
                if ui.applying() || !ui.same_publisher(rev, &coords) {
                    return;
                }
                ui.publish_write(
                    "save_publish_release",
                    json!({"request":request}),
                    |ui, _| {
                        ui.publish.draft = None;
                        ui.report("mapPublish.saved", false);
                        ui.publish_releases();
                    },
                );
            },
        );
    }

    fn after_delete(&mut self, result: Value) {
        self.report(
            result["message"].as_str().unwrap_or("mapPublish.deleted"),
            result["ok"] == false,
        );
        self.publish_releases();
    }

    fn publish_drop_zone(&self, cx: &Cx) -> Stateful<Div> {
        self.drop_zone("mapPublish.dropZone", &self.publish.zip, cx, |ui, w, c| {
            ui.pick(false, w, c, |ui, path, _, _| ui.inspect_zip(path));
        })
    }

    fn publish_card(&self, release: &Value, cx: &Cx) -> Div {
        let p = self.palette();
        let mut title = self
            .row()
            .child(self.section_title("map", text(&release["metadata"]["level_set_name"])))
            .child(self.badge(text(&release["tag"]), p.muted));
        if let Some(latest) = list(&release["metadata"]["asset_versions"]).last() {
            title = title
                .child(div().flex_1())
                .child(self.sub("mapPublish.latestVersion").text_xs())
                .child(self.badge(text(&latest["mapset_version"]), self.positive()));
        }
        let mut card = self
            .card()
            .child(title)
            .child(self.sub(text(&release["body"])));
        let mut buttons = self.row();
        for (icon, label, mode) in [
            ("pencil", "mapPublish.editTitle", editor::Mode::Metadata),
            ("file-text", "mapPublish.bodyLabel", editor::Mode::Body),
            (
                "git-branch",
                "mapPublish.stepVersionsTitle",
                editor::Mode::Versions,
            ),
        ] {
            if mode == editor::Mode::Versions && release["metadata"].is_null() {
                continue;
            }
            let release = release.clone();
            buttons = buttons.child(self.action_button(icon, label, cx, move |ui, w, c| {
                ui.edit_release(release.clone(), mode, w, c)
            }));
        }
        if !self.publish.zip.is_empty() {
            let release = release.clone();
            buttons = buttons.child(self.primary_button(
                "cloud-upload",
                "mapPublish.uploadNewVersion",
                cx,
                move |ui, w, c| {
                    ui.edit_release(release.clone(), editor::Mode::Upload, w, c);
                },
            ));
        }
        if !self.publish.gitcode {
            let mut request = self.publish.coordinates();
            request["release_id"] = release["id"].clone();
            request["tag"] = release["tag"].clone();
            buttons = buttons.child(
                self.action_button("trash", "mapPublish.deleteRelease", cx, move |ui, _, _| {
                    let mut choices = vec![];
                    for delete_tag in [false, true] {
                        let mut req = request.clone();
                        req["delete_tag"] = json!(delete_tag);
                        let label = if delete_tag {
                            "mapPublish.deleteTagToo"
                        } else {
                            "mapPublish.deleteRelease"
                        };
                        choices.push((
                            ui.tr(label),
                            Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                let req = req.clone();
                                let body = format!(
                                    "{}/{}   {}",
                                    text(&req["owner"]),
                                    text(&req["repository"]),
                                    text(&req["tag"])
                                );
                                ui.ask(label, &body, move |ui, _, _| {
                                    ui.publish_write(
                                        "delete_publish_release",
                                        json!({"request":req}),
                                        Self::after_delete,
                                    );
                                });
                            }) as Handler,
                        ));
                    }
                    ui.choices("mapPublish.deleteRelease", choices);
                })
                .text_color(rgb(p.danger)),
            );
        }
        card = card.child(buttons);
        for asset in list(&release["assets"]) {
            let mut args = self.publish.coordinates();
            args["asset_id"] = asset["id"].clone();
            args["tag"] = release["tag"].clone();
            let desc = format!(
                "{}   {}   {} B",
                text(&release["tag"]),
                text(&asset["name"]),
                asset["size"]
            );
            card = card.child(
                self.row()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .pt_3()
                    .child(glyph("file-archive", p.muted))
                    .child(
                        div()
                            .text_sm()
                            .flex_1()
                            .min_w_0()
                            .child(text(&asset["name"]).to_owned()),
                    )
                    .child(self.sub(&framework::size_text(&asset["size"])))
                    .child(
                        self.tool("trash", "mapPublish.deleteAsset", cx, move |ui, _, _| {
                            let args = args.clone();
                            ui.ask("mapPublish.deleteAsset", &desc, move |ui, _, _| {
                                ui.publish_write(
                                    "delete_publish_asset",
                                    args.clone(),
                                    Self::after_delete,
                                );
                            });
                        }),
                    ),
            );
        }
        card
    }

    pub(super) fn publish_page(&self, cx: &Cx) -> Div {
        let mut page = self.column();
        if self.publish.authorization.is_null()
            && let Some(issue) = &self.publish.issue
        {
            page = page.child(self.publish_help(issue, cx));
        }
        if let Some(draft) = &self.publish.draft
            && self.publish.authorization.is_null()
            && !self.loading_publish_account()
        {
            return page.child(self.edit_page(draft, cx));
        }
        let publisher = &self.publish;
        let account = self.publish_account(cx);
        if self.loading_publish_account()
            || !publisher.repo.is_object()
            || !publisher.authorization.is_null()
        {
            return page.child(account);
        }
        page = page.child(account).child(self.publish_drop_zone(cx));
        let info = &publisher.inspection;
        if info.is_object() {
            page = page.child(
                self.card()
                    .child(self.heading(text(&info["level_set_name"])))
                    .child(self.sub(&format!(
                        "{}   {}   {}   {} B",
                        text(&info["level_set_name_zh"]),
                        text(&info["author"]),
                        text(&info["info_version"]),
                        info["file_size"]
                    ))),
            );
        }
        page = page.child(
            self.row()
                .child(
                    self.primary_button("plus", "mapPublish.newMapSet", cx, |ui, w, c| {
                        ui.edit_release(Value::Null, editor::Mode::Metadata, w, c)
                    }),
                )
                .child(self.action_button(
                    "refresh-cw",
                    "common.action.refresh",
                    cx,
                    |ui, _, _| ui.publish_releases(),
                )),
        );
        for release in &publisher.releases {
            page = page.child(self.publish_card(release, cx));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{asset_name, json, metadata_for};
    #[test]
    fn asset_version_never_becomes_a_path() {
        let rule = format!("kitchen_v{}.zip", super::PLACEHOLDER);
        assert_eq!(
            asset_name(&rule, "2.1-fix").as_deref(),
            Some("kitchen_v2.1-fix.zip")
        );
        assert_eq!(asset_name(&rule, "../other"), None);
        assert_eq!(asset_name("fixed.zip", "2.1"), None);
    }
    #[test]
    fn zip_cannot_rewrite_existing_release_identity() {
        let release = json!({"metadata":{"level_set_name":"saved","release_relations":[1]}});
        let metadata = metadata_for(&json!({"level_set_name":"other"}), &release);
        assert_eq!(metadata, release["metadata"]);
    }
}
