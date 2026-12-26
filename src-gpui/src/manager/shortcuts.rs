use super::*;

actions!(
    oc2,
    [
        QuitManager,
        Dismiss,
        Find,
        RefreshPage,
        ZoomIn,
        ZoomOut,
        SaveConfig,
        ZoomReset
    ]
);

fn bind<A: Action>(
    window: AnyWindowHandle,
    cx: &mut Cx,
    action: fn(&mut Manager, &mut Window, &mut Cx),
) {
    let view = cx.weak_entity();
    App::on_action::<A>(cx, move |_: &A, cx| {
        let view = view.clone();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, c| {
                let _ = view.update(c, |ui, c| {
                    action(ui, w, c);
                    c.notify();
                });
            });
        });
    });
}

impl Manager {
    pub(super) fn zoom_step(&mut self, delta: f32) {
        if self.updates.locked || self.applying() || self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        let scale = if delta == 0. {
            1.
        } else {
            (self.zoom() + delta).clamp(0.5, 2.)
        };
        if scale != self.zoom() {
            self.patch(json!({"ui_zoom":scale}));
        }
    }

    pub(super) fn shortcuts(window: &Window, cx: &mut Cx) {
        let handle = window.window_handle();
        bind::<QuitManager>(handle, cx, Self::quit);
        bind::<SaveConfig>(handle, cx, |ui, _, c| {
            if ui.menu.is_some() || ui.applying() || (ui.popup.is_some() && ui.dialog.is_none()) {
                return;
            }
            if ui
                .dialog
                .as_ref()
                .is_some_and(|d| d.kind == DialogKind::Config)
            {
                ui.save_config(c);
            } else if ui.dialog.is_none()
                && ui.page == Page::Chefs
                && !ui.chef.fitting()
                && !ui.updates.locked
            {
                ui.save_chefs();
            }
        });
        bind::<ZoomIn>(handle, cx, |ui, _, _| ui.zoom_step(0.25));
        bind::<ZoomOut>(handle, cx, |ui, _, _| ui.zoom_step(-0.25));
        bind::<ZoomReset>(handle, cx, |ui, _, _| ui.zoom_step(0.));
        bind::<Dismiss>(handle, cx, |ui, w, c| {
            if ui.applying() && ui.dialog.is_none() {
                return;
            }
            if ui.menu.is_some() {
                ui.close_menu(w, c);
            } else if ui.dialog.is_some() {
                ui.dismiss(w, c);
            } else if ui.popup.is_some() {
                ui.close_popup(w, c);
            } else if ui.preview.is_some() {
                ui.close_preview();
            } else if ui.page == Page::Chefs && ui.chef.fitting() {
                ui.chef.close_fitting();
            } else if ui.page == Page::Chefs {
                ui.chef.clear_selected();
            } else if ui.expanded.is_some() {
                ui.expand_package(None);
            }
        });
        bind::<Find>(handle, cx, |ui, w, c| {
            if ui.menu.is_some() || ui.popup.is_some() || ui.updates.locked || ui.applying() {
                return;
            }
            if let Some(dialog) = &ui.dialog {
                if dialog.kind == DialogKind::PublishRepositories {
                    ui.search.update(c, |state, c| state.focus(w, c));
                }
                return;
            }
            if ui.page == Page::Chefs && ui.chef.fitting() {
                ui.focus_hat_search(w, c);
                return;
            }
            if let Some(preview) = &ui.preview {
                if !preview.inspecting() {
                    preview.search.update(c, |state, c| state.focus(w, c));
                }
                return;
            }
            if (ui.expanded.is_none() || matches!(ui.page, Page::LocalMods | Page::LocalMaps))
                && matches!(
                    ui.page,
                    Page::Chefs
                        | Page::LocalMaps
                        | Page::LocalMods
                        | Page::OnlineMaps
                        | Page::OnlineMods
                )
            {
                ui.search.update(c, |state, c| state.focus(w, c));
            }
        });
        bind::<RefreshPage>(handle, cx, |ui, _, _| {
            if !ui.updates.locked
                && !ui.applying()
                && ui.dialog.is_none()
                && ui.menu.is_none()
                && ui.preview.is_none()
                && !ui.chef.fitting()
            {
                ui.reload();
            }
        });
        cx.bind_keys([
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-s"
                } else {
                    "ctrl-s"
                },
                SaveConfig,
                None,
            ),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-="
                } else {
                    "ctrl-="
                },
                ZoomIn,
                None,
            ),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-+"
                } else {
                    "ctrl-+"
                },
                ZoomIn,
                None,
            ),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd--"
                } else {
                    "ctrl--"
                },
                ZoomOut,
                None,
            ),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-0"
                } else {
                    "ctrl-0"
                },
                ZoomReset,
                None,
            ),
            KeyBinding::new("escape", Dismiss, None),
            KeyBinding::new("f5", RefreshPage, None),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-f"
                } else {
                    "ctrl-f"
                },
                Find,
                None,
            ),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-r"
                } else {
                    "ctrl-r"
                },
                RefreshPage,
                None,
            ),
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    "cmd-w"
                } else {
                    "ctrl-w"
                },
                QuitManager,
                None,
            ),
        ]);
        if cfg!(target_os = "macos") {
            cx.bind_keys([KeyBinding::new("cmd-q", QuitManager, None)]);
            cx.set_menus([
                Menu::new("OC2ModHub").items([MenuItem::action("Quit OC2ModHub", QuitManager)])
            ]);
        }
    }
}
