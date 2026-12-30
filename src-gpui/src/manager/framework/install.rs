//! Installation follows the configured game runtime, including CrossOver on
//! macOS. Keep paths and provider bound to the user's confirmed selection.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Runtime {
    Windows,
    Mac,
    CrossOver,
}

impl Runtime {
    pub(super) fn current(config: &Value) -> Self {
        let platform = config["platform"].as_str().unwrap_or(std::env::consts::OS);
        match (platform, text(&config["game"]["runtime"])) {
            ("macos", "wine") => Self::CrossOver,
            ("macos", _) => Self::Mac,
            _ => Self::Windows,
        }
    }
}

#[derive(Clone, PartialEq)]
struct Install {
    runtime: Runtime,
    path: String,
    prefix: String,
    reinstall: bool,
    provider: &'static str,
}

impl Install {
    fn current(ui: &Manager) -> Self {
        let game = ui.data("game");
        Self {
            runtime: Runtime::current(ui.data("config")),
            path: text(&game["path"]).into(),
            prefix: text(&game["wine_prefix"]).into(),
            reinstall: yes(&game["bepinex"]["installed"]),
            provider: ui.download_provider(),
        }
    }

    fn check(&self, ui: &mut Manager) -> bool {
        if ui.updates.locked || ui.changing() {
            return false;
        }
        if self != &Self::current(ui) {
            ui.report("modChanges.targetChanged", true);
            return false;
        }
        true
    }

    fn run(&self, ui: &mut Manager) {
        if !self.check(ui) {
            return;
        }
        let install = self.clone();
        ui.status.clear();
        ui.call_result(
            "install_bepinex",
            json!({"provider":self.provider,"reinstall":self.reinstall}),
            move |ui, result, _, _| match result {
                Ok(value) if yes(&value["ok"]) => {
                    if let Some(warning) = value["wine_override_error"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                    {
                        ui.report(warning, true);
                    } else {
                        ui.report(text(&value["message"]), false);
                    }
                    if install.runtime == Runtime::Mac
                        && Runtime::current(ui.data("config")) == Runtime::Mac
                        && text(&ui.data("game")["path"]) == install.path
                        && !ui.updates.locked
                    {
                        install.repair_overlay(ui);
                    } else {
                        ui.reload();
                    }
                }
                Ok(value) => ui.report(text(&value["message"]), true),
                Err(error) => ui.download_failed(
                    ui.tr("framework.installBepinex"),
                    &error,
                    Rc::new(move |ui, _, _| install.run(ui)),
                ),
            },
        );
    }

    fn repair_overlay(self, ui: &mut Manager) {
        // Repair is best effort. The Steam launch options are still necessary
        // (and must remain accessible) when the Overlay fix fails.
        ui.call_result(
            "repair_native_bepinex_overlay",
            Value::Null,
            move |ui, result, _, _| {
                match result {
                    Err(error) => ui.report_in_app(&error, true),
                    Ok(result) if !yes(&result["ok"]) => {
                        ui.report_in_app(text(&result["message"]), true)
                    }
                    Ok(_) => {}
                }
                if text(&ui.data("game")["path"]) == self.path
                    && Runtime::current(ui.data("config")) == Runtime::Mac
                {
                    ui.show_setup(false, &self.path, Rc::new(|_, _, _| {}));
                }
                ui.reload();
            },
        );
    }
}

impl Manager {
    pub(super) fn download_provider(&self) -> &'static str {
        self.framework_provider
            .unwrap_or_else(|| match text(&self.data("config")["region"]) {
                "cn" | "chinese_mainland" | "mainland-china" => "gitee",
                _ => "github",
            })
    }

    pub(super) fn provider_button(&self, cx: &Cx) -> Stateful<Div> {
        let providers = [("github", "GitHub"), ("gitee", "Gitee")];
        let current = usize::from(self.download_provider() == "gitee");
        let (target, open) = menu::trigger(self, "framework-channel", move |ui, w, c| {
            let choices = providers
                .into_iter()
                .map(|(provider, label)| {
                    (
                        label.into(),
                        Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                            ui.framework_provider = Some(provider);
                        }) as Handler,
                    )
                })
                .collect();
            ui.dropdown(
                "framework.install.downloadChannel",
                choices,
                Some(current),
                w,
                c,
            );
        });
        self.action_button("cloud", providers[current].1, cx, open)
            .relative()
            .child(target)
            .debug_selector(|| "framework-channel".into())
            .child(glyph("chevron-down", self.palette().muted))
    }

    pub(super) fn install_framework(&mut self, diy: bool, w: &mut Window, c: &mut Cx) {
        if self.changing() || self.updates.locked {
            return;
        }
        if diy {
            let Some(repo) = self.diy_repository() else {
                self.report(
                    "framework.diylevelIsNotAvailableOnlineInstallItManuallyThenManageItHere",
                    true,
                );
                return;
            };
            let id = text(&repo["id"]).to_owned();
            self.navigate(Page::OnlineMods, w, c);
            self.open_detail(&id, true);
            return;
        }
        if self.data("config").is_null() || self.data("game").is_null() {
            self.reload();
            self.report_in_app("common.loading", false);
            return;
        }
        let install = Install::current(self);
        if install.runtime == Runtime::CrossOver {
            let prefix = install.prefix.clone();
            self.status.clear();
            self.show_setup(true, &prefix, Rc::new(move |ui, _, _| install.run(ui)));
        } else if install.reinstall {
            self.ask(
                "framework.action.reinstall",
                &display_path(&install.path),
                move |ui, _, _| install.run(ui),
            );
        } else {
            install.run(self);
        }
    }

    // Host projection already filters regions, source ancestry and platform.
    // Display names are localized and are not a stable plugin identifier.
    pub(super) fn diy_repository(&self) -> Option<&Value> {
        list(&self.data("config")["repositories"])
            .iter()
            .find(|repo| {
                yes(&repo["enabled"])
                    && !text(&repo["id"]).is_empty()
                    && text(&repo["plugin_guid"])
                        .trim()
                        .eq_ignore_ascii_case("dev.gua.overcooked.diylevel")
            })
    }
}
