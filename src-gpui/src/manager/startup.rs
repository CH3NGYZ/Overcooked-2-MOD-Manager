use super::*;

mod view;

#[derive(Default)]
pub(super) struct Updates {
    pub development: bool,
    pub version: String,
    pub locked: bool,
    pub failure: String,
    store: bool,
    pub staged: bool,
    pub channel: String,
    pub recovery: Option<exit::Recovery>,
    pending_installer: bool,
    region: String,
    checked: Value,
    pub catalog_loaded: bool,
}

pub(super) fn language(install: &str) -> String {
    if LABELS.contains_key(install) {
        return install.into();
    }
    for code in sys_locale::get_locales() {
        if LABELS.contains_key(&code) {
            return code;
        }
        let first = code.split('-').next().unwrap_or_default();
        match first {
            "zh" if ["Hant", "TW", "HK", "MO"]
                .iter()
                .any(|region| code.contains(region)) =>
            {
                return "zh-TW".into();
            }
            "zh" => return "zh-CN".into(),
            "es" => return "es-ES".into(),
            "pt" => return "pt-BR".into(),
            short if LABELS.contains_key(short) => return short.into(),
            _ => {}
        }
    }
    "zh-CN".into()
}

enum Decision {
    Current,
    Download(String),
    Blocked(&'static str),
}

fn package_error(update: &Value) -> Option<&'static str> {
    if text(&update["installer_url"]).trim().is_empty()
        || text(&update["installer_signature"]).trim().is_empty()
    {
        return Some("update.manifestOrSignatureUnavailable");
    }
    if !matches!(text(&update["install_mode"]), "deferred" | "administrator") {
        return Some("update.formatUnsupported");
    }
    text(&update["version"])
        .trim()
        .is_empty()
        .then_some("update.manifestInvalid")
}

// A different mirror can serve the package. The payload and installation mode
// must still match the release which was offered by the verified manifest.
fn same_package(offer: &Value, staged: &Value) -> bool {
    package_error(staged).is_none()
        && [
            "version",
            "install_mode",
            "installer_signature",
            "installer_name",
            "installer_type",
        ]
        .iter()
        .all(|key| offer[*key] == staged[*key])
}

fn decision(result: &Value) -> Decision {
    if text(&result["distribution"]) == "microsoft_store" {
        return Decision::Current;
    }
    if let Some(status) = result["installation_status"].as_str() {
        return Decision::Blocked(match status {
            "reboot_required" => "update.rebootRequired",
            "restart_failed" => "update.restartFailed",
            _ => "update.inProgress",
        });
    }
    if text(&result["distribution"]) != "standalone"
        || result["all_failed"] != false
        || result.get("update").is_none()
    {
        return Decision::Blocked("dialogs.updateCheckFailed");
    }
    let update = &result["update"];
    if update.is_null() {
        return Decision::Current;
    }
    if let Some(error) = package_error(update) {
        return Decision::Blocked(error);
    }
    let source = text(&update["source_channel"]);
    if source.trim().is_empty() {
        return Decision::Blocked("update.channelUnavailable");
    }
    Decision::Download(source.into())
}

impl Manager {
    pub(super) fn update_stage(&self) -> &'static str {
        if self.busy("apply_staged_app_update") {
            return "applying";
        }
        if self.busy("open_app_update_website_and_exit") {
            return "openingWebsite";
        }
        if !self.updates.locked {
            return "current";
        }
        if self.checking_update() {
            return "checking";
        }
        if self.busy("stage_app_update") {
            return "downloading";
        }
        if self.updates.staged {
            return "ready";
        }
        match text(&self.updates.checked["installation_status"]) {
            "reboot_required" => "systemReboot",
            "applying" => "systemApplying",
            "restart_failed" => "restartFailed",
            _ if self.updates.failure.is_empty() => "idle",
            _ if self.updates.checked["update"].is_null() => "checkFailed",
            _ => "stageFailed",
        }
    }

    pub(super) fn startup(&mut self) {
        self.updates.locked = true;
        self.call(
            "get_app_distribution",
            Value::Null,
            |ui, distribution, _, _| {
                ui.updates.store = text(&distribution) == "microsoft_store";
                if ui.updates.store || ui.updates.development {
                    ui.updates.locked = false;
                    ui.reload();
                } else {
                    ui.check_update(false, None);
                }
            },
        );
    }

    pub(super) fn start_sources(&mut self) {
        if self.updates.catalog_loaded || self.updates.locked {
            return;
        }
        self.updates.catalog_loaded = true;
        self.refresh_tree(false, None, false);
        self.refresh_tree(true, None, false);
        self.load("get_preferred_ip_status");
    }

    // Opening the public website from the title bar must not trigger the
    // separate recovery flow that exits the manager after a failed update.
    pub(super) fn update_menu(&self) -> Option<controls::Dialog> {
        if self.updates.locked || self.exiting() {
            return None;
        }
        let status = if self.updates.store {
            "update.microsoftStoreOnly"
        } else if self.updates.checked.is_null() {
            "update.notChecked"
        } else {
            "update.alreadyLatest"
        };
        let mut actions: Vec<(String, Handler)> = vec![
            (
                self.tr("update.openWebsite"),
                Rc::new(|ui, _, _| ui.open_update_link("open_app_update_website")),
            ),
            (
                self.tr("overview.check"),
                Rc::new(|ui, _, _| {
                    if !ui.updates.locked {
                        ui.check_update(true, None);
                    }
                }),
            ),
        ];
        if !self.updates.store {
            actions.push((
                self.tr("dialogs.openReleasePage"),
                Rc::new(|ui, _, _| ui.open_update_link("open_update_repository")),
            ));
        }
        Some(controls::Dialog {
            kind: DialogKind::Plain,
            title: self.tr("update.managerUpdate"),
            body: self.tr(status),
            actions,
            fields: vec![],
            editor: None,
            pictures: vec![],
        })
    }

    fn open_update_link(&mut self, command: &'static str) {
        if self.updates.locked || self.exiting() || self.busy(command) {
            return;
        }
        self.call(command, Value::Null, |ui, result, _, _| {
            if result["ok"] == false {
                ui.report(text(&result["message"]), true);
            }
        });
    }

    pub(super) fn check_update(&mut self, force: bool, region: Option<&str>) {
        if self.updates.store {
            if let Some(region) = region {
                self.patch(json!({"region":region}));
            } else {
                self.open_update_link("open_update_repository");
            }
            return;
        }
        if self.exiting()
            || self.updates.recovery.is_some()
            || self.busy("stage_app_update")
            || self.updates.staged
            || (self.checking_update() && region.is_none())
        {
            return;
        }
        if let Some(region) = region {
            self.updates.region = region.to_owned();
            self.updates.catalog_loaded = false;
        }
        self.updates.channel.clear();
        self.updates.locked = true;
        self.updates.failure.clear();
        self.updates.checked = Value::Null;
        let id = self.call(
            "check_app_update",
            json!({"force":force,"region":region}),
            move |ui, result, _, _| {
                let action = decision(&result);
                if let Some(region) = result["region"].as_str() {
                    ui.updates.region = region.into();
                }
                if result["installation_status"].is_string() {
                    ui.updates.pending_installer = true;
                } else if result["all_failed"] == false && result["distribution"] == "standalone" {
                    ui.updates.pending_installer = false;
                }
                ui.updates.checked = result;
                match action {
                    Decision::Current => {
                        ui.updates.store = ui.updates.checked["distribution"] == "microsoft_store";
                        ui.updates.locked = false;
                        if force {
                            ui.report("update.alreadyLatest", false);
                        }
                        ui.reload();
                    }
                    Decision::Blocked("update.restartFailed") => {
                        ui.updates.failure = ui
                            .tr("update.restartFailed")
                            .replace("{reason}", text(&ui.updates.checked["restart_path"]));
                    }
                    Decision::Blocked(reason) => {
                        ui.updates.failure = if reason == "dialogs.updateCheckFailed" {
                            list(&ui.updates.checked["channels"])
                                .iter()
                                .find_map(|row| row["error"].as_str().filter(|s| !s.is_empty()))
                                .unwrap_or(reason)
                                .into()
                        } else {
                            reason.into()
                        };
                    }
                    Decision::Download(channel) => {
                        ui.call(
                            "stage_app_update",
                            json!({"channel":channel}),
                            |ui, staged, _, _| {
                                if same_package(&ui.updates.checked["update"], &staged) {
                                    ui.updates.checked["update"] = staged;
                                    ui.updates.staged = true;
                                } else {
                                    ui.updates.failure = "update.stagedUnavailable".into();
                                }
                            },
                        );
                    }
                }
            },
        );
        self.latest.insert("check_app_update", id);
    }

    fn checking_update(&self) -> bool {
        self.latest
            .get("check_app_update")
            .is_some_and(|id| self.pending.contains_key(id))
    }

    pub(super) fn may_exit_to_website(&self) -> bool {
        self.updates.locked
            && !self.updates.store
            && !self.updates.pending_installer
            && !self.checking_update()
            && !self.busy("stage_app_update")
            && ((!self.updates.failure.is_empty() && !self.updates.staged)
                || (self.updates.staged
                    && self.updates.recovery == Some(exit::Recovery::Transaction)))
    }

    #[cfg(feature = "visual-check")]
    pub(super) fn display_staged_example(&mut self) {
        self.updates.failure.clear();
        self.updates.staged = true;
        self.updates.checked = json!({"update":{
            "version":"0.0.2-demo","current_version":"0.0.1-demo","body":"### 示例更新说明\n\n- 支持整行展开 MOD 和地图详情\n- 新增本地文件和在线直链安装选项"
        }});
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, decision, json, same_package};

    #[test]
    fn mirrors_can_change_the_route_but_not_the_confirmed_package() {
        let offer = json!({"version":"2", "installer_url":"https://example.org/setup",
            "installer_signature":"test","installer_name":"setup","installer_type":"bundle",
            "install_mode":"administrator"});
        let mut staged = offer.clone();
        staged["installer_url"] = json!("https://example.invalid/mirror");
        assert!(same_package(&offer, &staged));
        for key in [
            "version",
            "installer_signature",
            "installer_name",
            "installer_type",
            "install_mode",
            "installer_url",
        ] {
            let mut invalid = staged.clone();
            invalid[key] = json!("");
            assert!(!same_package(&offer, &invalid), "{key}");
        }
    }

    #[test]
    fn offline_and_reboot_receipts_keep_the_window_locked() {
        for result in [
            json!({}),
            json!({"distribution":"standalone","update":null,"all_failed":true}),
            json!({"distribution":"standalone","update":null,"all_failed":false,"installation_status":"reboot_required"}),
            json!({"distribution":"standalone","update":{"source_channel":"a"},"all_failed":false}),
        ] {
            assert!(matches!(decision(&result), Decision::Blocked(_)));
        }
        assert!(matches!(
            decision(&json!({"distribution":"microsoft_store"})),
            Decision::Current
        ));
        assert!(matches!(
            decision(&json!({"distribution":"standalone","update":null,"all_failed":false})),
            Decision::Current
        ));
    }
}
