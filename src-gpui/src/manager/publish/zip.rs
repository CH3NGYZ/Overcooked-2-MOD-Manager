use super::*;

pub(super) fn version_text(value: &str) -> bool {
    let bytes = value.trim().as_bytes();
    bytes.first().is_some_and(u8::is_ascii_digit)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(b))
}

pub(super) fn suggested_tag(value: &str) -> String {
    value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(100)
        .collect()
}

pub(super) fn same_identity(a: &Value, b: &Value) -> bool {
    ["level_set_name", "level_set_name_zh", "author"]
        .iter()
        .all(|&field| text(&a[field]).trim() == text(&b[field]).trim())
}

pub(super) fn validate(info: &Value, identity: &Value) -> Result<(), String> {
    if info["set_count"] != 1 {
        return Err(format!(
            "mapPublish.inspectionMultiple?count={}",
            info["set_count"]
        ));
    }
    if !version_text(text(&info["info_version"])) {
        return Err("mapPublish.missingVersion".into());
    }
    if identity.is_object() && !same_identity(info, identity) {
        return Err("mapPublish.zipIdentityMismatch".into());
    }
    Ok(())
}

fn prepare(request: &mut Value, release: &Value, info: &Value) -> Result<String, String> {
    validate(info, &release["metadata"])?;
    let tag = text(&request["tag"]).to_string();
    let metadata = &mut request["metadata"];
    if text(&metadata["level_set_name"]).trim().is_empty() {
        return Err("mapPublish.missingLevelSetName".into());
    }
    validate(info, metadata)?;
    // The upload command derives the version from the archive, even if its
    // filename contains a different number. Use that same value in the table.
    let version = text(&info["info_version"]).trim();
    if text(&metadata["asset"]).trim().is_empty() {
        metadata["asset"] = json!(format!("{tag}_v{PLACEHOLDER}.zip"));
    }
    let name = asset_name(text(&metadata["asset"]), version)
        .ok_or_else(|| "mapPublish.assetNeedsVersion".to_owned())?;
    if list(&release["assets"])
        .iter()
        .any(|asset| text(&asset["name"]) == name)
    {
        let name = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC);
        return Err(format!("mapPublish.assetExists?name={name}"));
    }
    let mut versions = list(&metadata["asset_versions"]).to_vec();
    versions.retain(|v| text(&v["mapset_version"]).trim() != version);
    versions.push(json!({"mapset_version":version,"info_version":version}));
    metadata["asset_versions"] = json!(versions);
    metadata["level_names"] = json!(list(&info["level_names"]));
    Ok(name)
}

impl Manager {
    pub(in crate::manager) fn inspect_zip(&mut self, path: String) {
        let rev = self.publish.generation;
        self.publish.zip.clear();
        self.publish.inspection = Value::Null;
        let id = self.call(
            "inspect_publish_zip",
            json!({"path":path}),
            move |ui, info, w, c| {
                if ui.publish.generation != rev {
                    return;
                }
                let draft = ui.publish.draft.as_ref();
                let identity = draft.map_or(&Value::Null, |d| &d.release["metadata"]);
                let issue = validate(&info, identity).err();
                let seed = draft
                    .filter(|d| !d.dirty && d.release["metadata"].is_null())
                    .map(|d| (d.release.clone(), d.mode));
                ui.publish.zip = path;
                ui.publish.inspection = info;
                if let Some(tag) = issue {
                    ui.report(&tag, true);
                } else if let Some((release, mode)) = seed {
                    ui.edit_release(release, mode, w, c);
                } else {
                    ui.report("mapPublish.zipReadyHint", false);
                }
            },
        );
        self.latest.insert("inspect_publish_zip", id);
    }

    pub(super) fn confirm_zip(&mut self, release: Value, mut request: Value) {
        let info = self.publish.inspection.clone();
        let path = self.publish.zip.clone();
        if path.is_empty() {
            self.report("mapPublish.needZip", true);
            return;
        }
        let name = match prepare(&mut request, &release, &info) {
            Ok(name) => name,
            Err(tag) => {
                self.report(&tag, true);
                return;
            }
        };
        let body = format!(
            "{}\n\n{path}\n→  {name}    {} B\n\n{}",
            self.release_summary(&request),
            info["file_size"],
            self.tr("mapPublish.uploadConfirmationHint")
        );
        let revision = self.publish.generation;
        let coords = self.publish.coordinates();
        self.ask("mapPublish.confirmUpload", &body, move |ui, _, _| {
            if !ui.same_publisher(revision, &coords) || ui.applying() {
                return;
            }
            let name = name.clone();
            let request = request.clone();
            let info = info.clone();
            let path = path.clone();
            let mut coords = coords.clone();
            // Re-check the source before writing any remote metadata. The
            // authenticated host also verifies identity at upload time.
            ui.call(
                "inspect_publish_zip",
                json!({"path":path}),
                move |ui, current, _, _| {
                    if !ui.same_publisher(revision, &coords) {
                        return;
                    }
                    if info != current {
                        ui.report("native.zipChanged", true);
                        return;
                    }
                    ui.publish_write(
                        "save_publish_release",
                        json!({"request":request}),
                        move |ui, saved| {
                            if text(&saved["id"]).is_empty() || saved["tag"] != request["tag"] {
                                let tag = text(&saved["tag"]);
                                let value = percent_encoding::utf8_percent_encode(
                                    tag,
                                    percent_encoding::NON_ALPHANUMERIC,
                                );
                                ui.report(&format!("mapPublish.invalidTag?value={value}"), true);
                                ui.publish_releases();
                                return;
                            }
                            ui.publish.draft = None;
                            coords["release_id"] = saved["id"].clone();
                            coords["path"] = json!(path);
                            ui.publish_write(
                                "upload_publish_asset",
                                json!({"request":coords}),
                                move |ui, asset| {
                                    if asset["name"] == name {
                                        ui.publish.zip.clear();
                                        ui.publish.inspection = Value::Null;
                                        ui.report("mapPublish.uploaded", false);
                                    } else {
                                        ui.report("mapPublish.zipIdentityMismatch", true);
                                    }
                                    ui.publish_releases();
                                },
                            );
                        },
                    );
                },
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Value, json, prepare, suggested_tag, validate};

    #[test]
    fn bad_zip_cannot_seed_the_draft_or_change_an_existing_identity() {
        assert_eq!(suggested_tag("冰原 No. 2 - 雪"), "No2");
        assert_eq!(suggested_tag("中文"), "");
        let mut info = json!({"set_count":1,"level_set_name":"Kitchen","author":" A ","info_version":"2.1-fix"});
        assert!(validate(&info, &json!({"level_set_name":"Kitchen","author":"A"})).is_ok());
        assert!(validate(&info, &json!({"level_set_name":"kitchen","author":"A"})).is_err());
        info["info_version"] = json!("../3");
        assert!(validate(&info, &Value::Null).is_err());
        info["info_version"] = json!("1");
        info["set_count"] = json!(2);
        assert!(validate(&info, &Value::Null).is_err());
    }

    #[test]
    fn attachment_and_table_both_use_the_version_inside_the_zip() {
        let info =
            json!({"set_count":1,"level_set_name":"A","info_version":"2-fix","mapset_version":"1"});
        let mut request = json!({"tag":"A","metadata":{"level_set_name":"A","asset_versions":[{"mapset_version":"1","info_version":"1"}]}});
        let name = prepare(&mut request, &Value::Null, &info).unwrap();
        assert_eq!(name, "A_v2-fix.zip");
        let versions = &request["metadata"]["asset_versions"];
        assert_eq!(
            versions[1],
            json!({"mapset_version":"2-fix","info_version":"2-fix"})
        );
        let duplicate = json!({"assets":[{"name":"A_v2-fix.zip"}]});
        assert!(
            prepare(&mut request, &duplicate, &info)
                .unwrap_err()
                .starts_with("mapPublish.assetExists")
        );
    }
}
