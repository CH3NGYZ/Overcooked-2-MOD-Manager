use super::*;

impl Captures {
    pub(super) async fn change_tables(&self, cx: &mut AsyncApp, minimum: Size<Pixels>) {
        self.wait_for(cx, |ui| {
            !ui.updates.locked && ui.data.contains_key("get_local_mods")
        })
        .await;
        let (compact, _) = crate::window_sizes(size(px(840.), px(600.)));
        for (fixture, confirmation) in [
            ("Short-Snow.zip", "native.confirmInstall"),
            (
                "Long-Snow.zip",
                "modChanges.transactionRecovery.confirmConflict",
            ),
            (
                "Overwrite-Snow.zip",
                "modChanges.review.confirmOverwriteInstall",
            ),
        ] {
            self.update(cx, |ui, w, c| {
                ui.navigate(Page::LocalMaps, w, c);
                if fixture == "Overwrite-Snow.zip" {
                    w.resize(compact);
                    ui.receive_drop(&[fixture.into()], w, c);
                } else {
                    ui.import_source(true, "local", fixture.into());
                }
            });
            self.wait_for(cx, |ui| {
                ui.changes.phase == changes::Phase::Reviewing
                    && ui.dialog.as_ref().is_some_and(|d| {
                        d.actions.len() == 1 && d.actions[0].0 == ui.tr(confirmation)
                    })
            })
            .await;
            match fixture {
                "Long-Snow.zip" => {
                    self.update(cx, |_, w, _| w.resize(minimum));
                    self.save(cx, "ChangeMinimum", 300).await;
                    self.update(cx, |_, w, _| w.resize(compact));
                    for (screenshot, toggle) in [
                        ("ChangeCompactCollapsed", false),
                        ("ChangeCompactExpanded", true),
                        ("ChangeCompactRecollapsed", true),
                    ] {
                        if toggle {
                            self.click_target(cx, "change-resources-toggle");
                        }
                        self.save(cx, screenshot, 300).await;
                        self.window
                            .update(cx, |_, _, c| {
                                let handle = self.manager.read(c).preview_modal_scroll().unwrap();
                                assert_eq!(
                                    handle.max_offset().x,
                                    px(0.),
                                    "{screenshot} shifted horizontally"
                                );
                            })
                            .unwrap();
                    }
                }
                "Overwrite-Snow.zip" => {
                    self.save(cx, "ChangeOverwriteCompact", 350).await;
                    self.click_target(cx, "change-resources-toggle");
                    self.save(cx, "ChangeOverwriteCompactExpanded", 300).await;
                }
                _ => self.save(cx, "ChangeShort", 350).await,
            }
            self.update(cx, |ui, w, c| ui.dismiss(w, c));
            self.wait_for(cx, |ui| !ui.applying() && !ui.busy("cancel_mod_changes"))
                .await;
        }
    }
}
