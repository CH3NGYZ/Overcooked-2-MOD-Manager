use super::*;
use gpui_kit::InputEvent as _;

impl Captures {
    pub(super) async fn change_tables(&self, cx: &mut AsyncApp, minimum: Size<Pixels>) {
        self.wait_for(cx, |ui| {
            !ui.updates.locked && ui.data.contains_key("get_local_mods")
        })
        .await;
        for (fixture, screenshot) in [
            ("Short-Snow.zip", "ChangeShort"),
            ("Long-Snow.zip", "ChangeLong"),
        ] {
            self.update(cx, |ui, w, c| {
                ui.navigate(Page::LocalMaps, w, c);
                ui.import_source(true, "local", fixture.into());
            });
            let confirmation = if fixture == "Long-Snow.zip" {
                "modChanges.transactionRecovery.confirmConflict"
            } else {
                "native.confirmInstall"
            };
            self.wait_for(cx, |ui| {
                ui.changes.phase == changes::Phase::Reviewing
                    && ui.dialog.as_ref().is_some_and(|d| {
                        d.actions.len() == 1 && d.actions[0].0 == ui.tr(confirmation)
                    })
            })
            .await;
            self.save(cx, screenshot, 350).await;
            if fixture == "Long-Snow.zip" {
                self.update(cx, |_, w, _| w.resize(minimum));
                self.save(cx, "ChangeMinimum", 300).await;
                // On a smaller effective desktop, the production minimum is
                // clamped to the available size (for example at high OS DPI).
                let (compact, _) = crate::window_sizes(size(px(840.), px(600.)));
                self.update(cx, |_, w, _| w.resize(compact));
                self.save(cx, "ChangeCompact", 300).await;
                self.window
                    .update(cx, |_, w, c| {
                        let handle = self.manager.read(c).preview_modal_scroll().unwrap();
                        let position = handle.bounds().center();
                        assert!(handle.max_offset().y > px(0.));
                        w.dispatch_event(
                            MouseMoveEvent {
                                position,
                                ..Default::default()
                            }
                            .to_platform_input(),
                            c,
                        );
                        w.dispatch_event(
                            ScrollEvent {
                                position,
                                delta: ScrollDelta::Pixels(point(px(0.), -handle.max_offset().y)),
                                modifiers: Default::default(),
                                touch_phase: TouchPhase::Moved,
                                source: ScrollSource::Pointer,
                            }
                            .to_platform_input(),
                            c,
                        );
                        w.refresh();
                        w.draw(c).clear(c);
                        assert!(
                            handle.offset().y < px(0.),
                            "the change table must scroll inside the dialog"
                        );
                    })
                    .unwrap();
                self.save(cx, "ChangeCompactScrolled", 300).await;
            }
            self.update(cx, |ui, w, c| ui.dismiss(w, c));
            self.wait_for(cx, |ui| !ui.applying() && !ui.busy("cancel_mod_changes"))
                .await;
        }
    }
}
