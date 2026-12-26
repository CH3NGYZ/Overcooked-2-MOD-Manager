use super::*;

impl Manager {
    pub(in crate::manager::publish) fn publish_account(&self, cx: &Cx) -> Div {
        let publisher = &self.publish;
        let p = self.palette();
        let mut row = self
            .row()
            .child(self.section_title("cloud-upload", "mapPublish.channel"));
        for (name, provider) in [("GitHub", "github"), ("GitCode", "gitcode")] {
            row = row.child(
                self.button(name, cx, move |ui, _, _| {
                    ui.switch_publish_provider(provider)
                })
                .when(publisher.provider() == provider, |el| {
                    el.text_color(rgb(p.accent))
                        .bg(p.tint(p.accent))
                        .border_color(rgb(p.accent))
                }),
            );
        }
        let mut account = self.card();
        if !publisher.authorization.is_null() {
            let waiting = &publisher.authorization;
            row = row
                .child(self.button("mapPublish.reopenBrowser", cx, |ui, _, _| {
                    ui.reopen_authorization()
                }))
                .child(self.button("mapPublish.cancelSignIn", cx, |ui, _, _| {
                    ui.stop_authorization()
                }));
            if waiting["mode"] == "install" {
                row = row
                    .child(self.button("mapPublish.signInAnyway", cx, |ui, _, _| ui.login(true)));
                account = account.child(self.sub("mapPublish.installFallbackHint"));
            }
            return account
                .child(row)
                .child(self.sub("mapPublish.waiting"))
                .child(self.sub(text(&waiting["authorize_url"])));
        }
        if self.loading_publish_account() {
            return account.child(row).child(self.sub("common.loading"));
        }
        if !yes(&publisher.auth["authenticated"]) {
            if publisher.auth.is_null() {
                return account.child(row.child(self.button(
                    "common.action.retry",
                    cx,
                    |ui, _, _| ui.load_publisher(),
                )));
            }
            if publisher.auth["secret_configured"] == false {
                return account.child(row).child(
                    self.sub(if publisher.gitcode {
                        "mapPublish.missingOAuthConfig"
                    } else {
                        "mapPublish.secretMissing"
                    })
                    .text_color(rgb(self.palette().danger)),
                );
            }
            let (sign_in, hint) = if publisher.gitcode {
                ("mapPublish.oauthSignIn", "mapPublish.gitcodeHint")
            } else if yes(&publisher.auth["installed"]) {
                ("mapPublish.signIn", "mapPublish.connectRequired")
            } else {
                ("mapPublish.installAppNow", "mapPublish.installStepHint")
            };
            row = row.child(self.primary_button("log-in", sign_in, cx, |ui, _, _| ui.login(false)));
            account = account.child(row).child(self.sub(hint));
            if !publisher.gitcode {
                account = account.child(
                    self.row()
                        .child(
                            self.button("mapPublish.signInAnyway", cx, |ui, _, _| ui.login(true)),
                        )
                        .child(self.sub("mapPublish.installFallbackHint")),
                );
            }
            return account;
        }

        row = row
            .child(div().flex_1())
            .child(glyph("user", p.muted))
            .child(self.heading(text(&publisher.auth["login"])))
            .child(
                self.tool("refresh-cw", "common.action.refresh", cx, |ui, _, _| {
                    ui.load_publisher()
                }),
            )
            .child(
                self.action_button("key-round", "mapPublish.reauthorize", cx, |ui, _, _| {
                    ui.login(true)
                }),
            )
            .child(
                self.action_button("log-out", "mapPublish.signOut", cx, |ui, _, _| {
                    let login = text(&ui.publish.auth["login"]).to_string();
                    let rev = ui.publish.generation;
                    ui.ask("mapPublish.signOut", &login, move |ui, _, _| {
                        if rev == ui.publish.generation {
                            ui.sign_out()
                        }
                    });
                }),
            );
        if publisher.needs_install {
            return account
                .child(row)
                .child(self.sub("mapPublish.installStepHint"))
                .child(self.row().child(self.button(
                    "mapPublish.installAppNow",
                    cx,
                    |ui, _, _| ui.login(false),
                )));
        }
        if !publisher.gitcode
            && let Some(url) = publisher.auth["install_url"]
                .as_str()
                .filter(|v| !v.is_empty())
        {
            let url = url.to_owned();
            row = row.child(self.button("mapPublish.installApp", cx, move |ui, _, _| {
                ui.open_release_link(&url)
            }));
        }
        account = account.child(row);
        if publisher.repos.is_empty() {
            return account.child(self.sub(if publisher.gitcode {
                "mapPublish.gitcodeRepositoryEmpty"
            } else {
                "mapPublish.repositoryEmpty"
            }));
        }
        let name = text(&publisher.repo["full_name"]);
        let repository = self
            .row()
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .rounded_lg()
            .bg(rgb(p.body))
            .child(glyph("folder-git", p.muted))
            .child(self.sub("mapPublish.selectRepository"))
            .child(self.heading(name).flex_1())
            .when(self.busy("list_publish_releases"), |row| {
                row.child(self.sub("common.loading"))
            })
            .child(glyph("chevron-down", p.muted));
        account.child(
            self.interactive_row(repository, "mapPublish.selectRepository", cx, |ui, w, c| {
                ui.search.update(c, |input, c| input.set_value("", w, c));
                ui.info("mapPublish.repositories", "");
                ui.dialog.as_mut().unwrap().kind = DialogKind::PublishRepositories;
            })
            .debug_selector(|| "publish-repository".into()),
        )
    }

    pub(in crate::manager) fn publish_repositories(&self, cx: &Cx) -> Div {
        let mut content = self.column().child(
            Input::new(&self.search)
                .prefix(glyph("search", self.palette().muted))
                .cleanable(true),
        );
        let query = self.search.read(cx).value();
        let mut matches = self.publish.filtered_repositories(&query).peekable();
        if matches.peek().is_none() {
            content = content.child(self.sub("mapPublish.searchRepositoryEmpty"));
        }
        for entry in matches {
            let repo = entry.clone();
            let active = entry == &self.publish.repo;
            let p = self.palette();
            let title = text(&entry["full_name"]);
            let row = self
                .row()
                .px_3()
                .py_2()
                .w_full()
                .rounded_lg()
                .when(active, |r| r.bg(p.tint(p.accent)))
                .child(glyph("folder-git", p.muted))
                .child(div().text_sm().flex_1().child(title.to_owned()))
                .when(active, |r| r.child(glyph("check", p.accent)));
            content = content.child(
                self.interactive_row(row, title, cx, move |ui, _, _| {
                    ui.dialog = None;
                    ui.select_publish_repository(&repo);
                })
                .aria_selected(active)
                .debug_selector(|| "publish-repo-row".into()),
            );
        }
        content = content.child(self.sub(if self.publish.gitcode {
            "mapPublish.gitcodeHint"
        } else {
            "mapPublish.repositoryHint"
        }));
        if !self.publish.gitcode {
            if !self.publish.all_repositories {
                content = content.child(self.sub("mapPublish.repositoryScopeHint"));
            }
            content = content.child(self.sub("mapPublish.manualRepositoryHint"));
        }
        content
    }
}
