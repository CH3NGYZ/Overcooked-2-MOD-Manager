//! Provider selection is a local preference. Pending authorizations, tokens
//! and repository permissions must never carry over to a different account.
mod view;
use super::*;
use std::time::Duration;

impl Publisher {
    pub(in crate::manager) fn for_provider(provider: &str) -> Self {
        Self {
            gitcode: provider == "gitcode",
            ..Default::default()
        }
    }

    fn reset_repositories(&mut self) {
        self.repos.clear();
        self.repo = Value::Null;
        self.releases.clear();
        self.needs_install = false;
        self.all_repositories = false;
    }

    pub(super) fn filtered_repositories<'a>(
        &'a self,
        query: &str,
    ) -> impl Iterator<Item = &'a Value> {
        let query = query.trim().to_lowercase();
        self.repos
            .iter()
            .filter(move |r| text(&r["full_name"]).to_lowercase().contains(&query))
    }
}

impl Manager {
    pub(in crate::manager) fn stop_authorization(&mut self) {
        self.publish.generation += 1;
        if !self.publish.authorization.take().is_null() {
            self.call("cancel_publish_authorization", Value::Null, |_, _, _, _| {});
        }
    }

    pub(super) fn switch_publish_provider(&mut self, provider: &str) {
        if self.publish.provider() == provider || self.applying() || self.publish.draft.is_some() {
            return;
        }
        self.stop_authorization();
        self.publish = Publisher {
            generation: self.publish.generation,
            ..Publisher::for_provider(provider)
        };
        self.prefs.publish_provider = self.publish.provider().into();
        self.save_prefs();
        self.load_publisher();
    }

    pub(super) fn loading_publish_account(&self) -> bool {
        [
            "start_publish_authorization",
            "cancel_publish_authorization",
            "sign_out_map_publish",
            "check_publish_session",
            "map_publish_state",
            "list_publish_repositories",
        ]
        .iter()
        .any(|command| self.busy(command))
    }

    pub(in crate::manager) fn load_publisher(&mut self) {
        if self.page != Page::Publish
            || self.publish.draft.is_some()
            || !self.publish.authorization.is_null()
            || self.busy("sign_out_map_publish")
        {
            return;
        }
        // The session check can refresh or revoke the persisted credentials.
        // Adopt only the resulting account and discard any older list replies.
        self.publish.generation += 1;
        let rev = self.publish.generation;
        self.call_result(
            "check_publish_session",
            json!({"provider":self.publish.provider()}),
            move |ui, result, _, _| {
                if ui.publish.generation != rev {
                    return;
                }
                let session = match result {
                    Ok(value) => value,
                    Err(tag) => {
                        ui.report(&tag, true);
                        return;
                    }
                };
                let outcome = &session["outcome"];
                if let Some(reason) = outcome["reason"].as_str() {
                    if outcome["status"] == "unavailable" {
                        let detail = crate::locale::backend_message(&ui.prefs.locale, reason);
                        ui.report(
                            &ui.tr("mapPublish.sessionCheckUnavailable")
                                .replace("{reason}", &detail),
                            true,
                        );
                    } else {
                        ui.report(reason, true);
                    }
                }
                ui.adopt_publish_account(session["auth"].clone());
            },
        );
    }

    fn adopt_publish_account(&mut self, auth: Value) {
        if self.publish.auth["login"] != auth["login"] || !yes(&auth["authenticated"]) {
            self.publish.reset_repositories();
        }
        self.publish.auth = auth;
        if !yes(&self.publish.auth["authenticated"]) {
            return;
        }
        let rev = self.publish.generation;
        self.call_result(
            "list_publish_repositories",
            json!({"provider":self.publish.provider()}),
            move |ui, result, _, _| {
                if ui.publish.generation != rev {
                    return;
                }
                match result {
                    Err(tag) => ui.report(&tag, true),
                    Ok(result) => ui.adopt_publish_repositories(&result),
                }
            },
        );
    }

    pub(super) fn adopt_publish_repositories(&mut self, result: &Value) {
        let p = &mut self.publish;
        p.needs_install = !p.gitcode && result["installations"] == 0;
        p.all_repositories = yes(&result["all_repositories"]);
        p.repos = list(&result["repositories"])
            .iter()
            .filter(|v| yes(&v["push"]) && !text(&v["full_name"]).is_empty())
            .cloned()
            .collect();
        if let Some(draft) = &p.draft {
            // A reauthorization can grant access to a different account. The
            // existing draft is never rebound to that account's first repo.
            p.repo = p
                .repos
                .iter()
                .find(|repo| {
                    draft.request["provider"] == p.provider()
                        && draft.request["owner"] == repo["owner"]
                        && draft.request["repository"] == repo["name"]
                })
                .cloned()
                .unwrap_or(Value::Null);
            if p.repo.is_null() {
                p.releases.clear();
                self.report("mapPublish.selectRepository", true);
            } else {
                self.publish_releases();
            }
            return;
        }
        let selected = p
            .repos
            .iter()
            .find(|v| v["full_name"] == p.repo["full_name"])
            .or_else(|| p.repos.first())
            .cloned();
        if let Some(selected) = selected {
            self.select_publish_repository(&selected);
        } else {
            p.repo = Value::Null;
            p.releases.clear();
        }
    }

    pub(super) fn select_publish_repository(&mut self, repo: &Value) {
        if !self.publish.repos.contains(repo)
            || !yes(&repo["push"])
            || self.publish.draft.is_some()
            || !self.publish.authorization.is_null()
        {
            return;
        }
        self.publish.generation += 1;
        self.publish.repo = repo.clone();
        self.publish.releases.clear();
        self.publish_releases();
    }

    pub(super) fn login(&mut self, force: bool) {
        if self.applying()
            || self.busy("start_publish_authorization")
            || self.busy("cancel_publish_authorization")
            || self.publish.auth["secret_configured"] == false
        {
            return;
        }
        // Only one backend callback listener can own the port. When changing
        // from installation to direct OAuth, close the previous listener first.
        self.publish.generation += 1;
        let rev = self.publish.generation;
        self.publish.authorization = Value::Null;
        self.call(
            "cancel_publish_authorization",
            Value::Null,
            move |ui, _, _, _| {
                if ui.publish.generation != rev {
                    return;
                }
                ui.call(
                    "start_publish_authorization",
                    json!({"provider":ui.publish.provider(),"force_authorize":force}),
                    move |ui, auth, window, cx| {
                        if ui.publish.generation != rev {
                            ui.call("cancel_publish_authorization", Value::Null, |_, _, _, _| {});
                            return;
                        }
                        ui.publish.authorization = auth;
                        ui.poll_login(rev, window, cx);
                    },
                );
            },
        );
    }

    pub(super) fn reopen_authorization(&mut self) {
        let url = text(&self.publish.authorization["authorize_url"]).to_owned();
        if !url.is_empty() && self.page == Page::Publish && !self.busy("open_release_page") {
            self.open_release_link(&url);
        }
    }

    fn poll_login(&mut self, revision: u64, w: &mut Window, c: &mut Cx) {
        c.spawn_in(w, async move |ui, c| {
            c.background_executor().timer(Duration::from_secs(1)).await;
            let _ = ui.update_in(c, |ui, _, _| {
                if ui.publish.generation != revision || ui.publish.authorization.is_null() {
                    return;
                }
                ui.call_result(
                    "poll_publish_authorization",
                    json!({"provider":ui.publish.provider()}),
                    move |ui, result, w, c| {
                        if ui.publish.generation != revision {
                            return;
                        }
                        let result = match result {
                            Ok(value) => value,
                            Err(tag) => {
                                ui.stop_authorization();
                                ui.report(&tag, true);
                                return;
                            }
                        };
                        if result["status"] == "pending" {
                            ui.poll_login(revision, w, c);
                            return;
                        }
                        ui.publish.authorization = Value::Null;
                        match text(&result["status"]) {
                            "authorized" => {
                                ui.publish.issue = None;
                                ui.publish.reset_repositories();
                                ui.report("mapPublish.signInSuccess", false);
                                ui.call(
                                    "map_publish_state",
                                    json!({"provider":ui.publish.provider()}),
                                    move |ui, auth, _, _| {
                                        if ui.publish.generation == revision {
                                            ui.adopt_publish_account(auth);
                                        }
                                    },
                                );
                            }
                            "expired" => ui.report("mapPublish.expired", true),
                            "denied" => ui.report("mapPublish.denied", true),
                            _ => ui.report(
                                result["reason"]
                                    .as_str()
                                    .unwrap_or("mapPublish.authorizationDenied"),
                                true,
                            ),
                        }
                    },
                );
            });
        })
        .detach();
    }

    fn sign_out(&mut self) {
        if self.applying() {
            return;
        }
        let provider = self.publish.provider();
        self.stop_authorization();
        let rev = self.publish.generation;
        self.call(
            "sign_out_map_publish",
            json!({"provider":provider}),
            move |ui, auth, _, _| {
                if ui.publish.generation == rev {
                    ui.publish = Publisher {
                        auth,
                        generation: rev + 1,
                        ..Publisher::for_provider(provider)
                    };
                }
            },
        );
    }
}
