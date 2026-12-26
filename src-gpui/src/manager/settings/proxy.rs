use super::*;

pub(super) struct Address {
    input: Entity<InputState>,
    saved: String,
}

impl Manager {
    pub(in crate::manager) fn prepare_proxy_field(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.page != Page::Settings {
            self.settings_edits.proxy = None;
            return;
        }
        let saved = text(&self.data("config")["network"]["proxy_url"]).to_owned();
        if let Some(field) = &mut self.settings_edits.proxy {
            if field.saved != saved {
                if field.input.read(cx).value().as_str() == field.saved {
                    field
                        .input
                        .update(cx, |s, c| s.set_value(saved.clone(), window, c));
                }
                field.saved = saved;
            }
            return;
        }
        let input = cx.new(|c| {
            InputState::new(window, c)
                .placeholder("127.0.0.1:7890")
                .default_value(saved.clone())
        });
        cx.subscribe(&input, |ui, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => ui.save_proxy(None, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        self.settings_edits.proxy = Some(Address { input, saved });
    }

    pub(super) fn save_proxy(&mut self, enabled: Option<bool>, cx: &Cx) {
        let Some(field) = &self.settings_edits.proxy else {
            return;
        };
        if self.settings_edits.active {
            return;
        }
        let mut patch = json!({});
        let address = field.input.read(cx).value();
        if let Some(enabled) = enabled {
            patch["proxy_enabled"] = json!(enabled);
        }
        // Saving an address must never opt into routing traffic through it.
        // Conversely, an invalid draft must not prevent switching the proxy off.
        if enabled != Some(false) && address.as_str() != field.saved {
            patch["proxy_url"] = json!(address.trim());
        } else if enabled.is_none() {
            return;
        }
        self.patch(patch);
    }

    pub(super) fn accept_proxy(
        &mut self,
        patch: &Value,
        network: &Value,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(config) = self.data.get_mut("config") else {
            return;
        };
        for key in ["proxy_enabled", "proxy_url"] {
            if patch.get(key).is_some() && !network[key].is_null() {
                config["network"][key] = network[key].clone();
            }
        }
        if let Some(field) = &mut self.settings_edits.proxy
            && let Some(saved) = network["proxy_url"].as_str()
            && patch["proxy_url"].as_str() == Some(field.input.read(cx).value().trim())
        {
            field.saved = saved.into();
            field
                .input
                .update(cx, |s, c| s.set_value(saved.to_owned(), w, c));
        }
    }

    pub(super) fn proxy_settings(&self, cx: &Cx) -> Div {
        let network = &self.data("config")["network"];
        let mut section = self
            .section("server", "settings.proxySettings")
            .child(self.setting(
                "proxy_enabled",
                "settings.proxyEnabled",
                yes(&network["proxy_enabled"]),
                cx,
            ));
        if let Some(field) = &self.settings_edits.proxy {
            let saving = self.settings_edits.active;
            let disabled = saving || field.input.read(cx).value().as_str() == field.saved;
            section = section.child(
                self.column()
                    .gap_2()
                    .p_4()
                    .w_full()
                    .child(div().text_sm().child(self.tr("settings.proxyAddress")))
                    .child(self.sub("settings.proxyAddressHint").text_xs())
                    .child(
                        self.row()
                            .flex_nowrap()
                            .w_full()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&field.input).disabled(saving)),
                            )
                            .child(
                                self.primary_button("", "common.action.save", cx, |ui, _, c| {
                                    ui.save_proxy(None, c)
                                })
                                .debug_selector(|| "save-proxy".into())
                                .when(disabled, |b| b.opacity(0.45).cursor_default()),
                            ),
                    ),
            );
        }
        section.child(
            self.row()
                .px_4()
                .pb_4()
                .child(self.run_button(
                    "common.action.refresh",
                    "refresh_github_proxies",
                    Value::Null,
                    cx,
                ))
                .when(
                    yes(&self.data("get_preferred_ip_status")["configured"]),
                    |row| {
                        row.child(self.action_button(
                            "gauge",
                            "proxy.benchmark.title",
                            cx,
                            |ui, _, _| ui.benchmark(),
                        ))
                    },
                ),
        )
    }
}

#[cfg(all(test, feature = "visual-check"))]
mod tests {
    use super::{Message, Page, TestAppContext, json};
    use crate::manager::interaction_tests::Desktop;

    #[gpui_kit::test]
    fn proxy_address_is_visible_and_enabling_requires_a_separate_action(cx: &mut TestAppContext) {
        let desktop = Desktop::new(cx);
        desktop.boot(cx);
        while desktop.requests.try_recv().is_ok() {}
        desktop.update(cx, |ui, w, c| {
            ui.page = Page::Settings;
            ui.data.insert(
                "config",
                json!({"network":{"proxy_url":"127.0.0.1:7890","proxy_enabled":false}}),
            );
            ui.prepare_proxy_field(w, c);
            let input = ui.settings_edits.proxy.as_ref().unwrap().input.clone();
            assert!(!input.read(c).presentation().is_masked());
            assert_eq!(input.read(c).value().as_str(), "127.0.0.1:7890");
            input.update(c, |s, c| s.set_value("127.0.0.1:8888", w, c));
            ui.save_proxy(None, c);
        });
        let saved = desktop.request("save_settings");
        assert_eq!(saved.args["patch"], json!({"proxy_url":"127.0.0.1:8888"}));
        desktop.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id: saved.id,
                    result: Ok(
                        json!({"network":{"proxy_url":"127.0.0.1:8888","proxy_enabled":false}}),
                    ),
                },
                w,
                c,
            );
            let input = ui.settings_edits.proxy.as_ref().unwrap().input.clone();
            input.update(c, |s, c| s.set_value("invalid", w, c));
            ui.save_proxy(Some(false), c);
        });
        desktop.request("native_catalog");
        assert_eq!(
            desktop.request("save_settings").args["patch"],
            json!({"proxy_enabled":false})
        );
    }
}
