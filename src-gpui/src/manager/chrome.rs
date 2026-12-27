use super::*;
use controls::{ACCENTS, glyph};

impl Page {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Overview => "nav.overview",
            Self::OnlineMods => "nav.modInstall",
            Self::LocalMods => "nav.modManager",
            Self::OnlineMaps => "levelSet.download",
            Self::LocalMaps => "levelSet.title",
            Self::Rename => "rename.colorfulName",
            Self::Chefs => "diychef.title",
            Self::Tools => "nav.tools",
            Self::Settings => "nav.settings",
            Self::Publish => "mapPublish.title",
            Self::Sources => "settings.dataSources",
            Self::Recovery => "modChanges.transactionRecovery.title",
        }
    }
}

impl Manager {
    pub(super) fn reset_window(&self, window: &mut Window, cx: &Cx) {
        if !window.is_fullscreen()
            && let Some(display) = window.display(cx)
        {
            let (_, initial) = crate::window_sizes(display.visible_bounds().size);
            if window.is_maximized() {
                window.zoom_window();
            }
            window.resize(initial);
        }
    }

    fn nav_item(&self, page: Page, image: &str, compact: bool, cx: &Cx) -> Stateful<Div> {
        let p = self.palette();
        let active = page == self.page;
        let label = self.tr(page.label());
        let tooltip = label.clone();
        self.button_base(cx, move |ui, w, c| ui.navigate(page, w, c))
            .relative()
            .w_full()
            .py_2()
            .min_h_10()
            .gap_3()
            .text_base()
            .text_color(rgb(if active { p.accent } else { p.text }))
            .when(!compact, |nav| nav.justify_start().px_4())
            .when(compact, |nav| nav.py(px(7.)).min_h(px(40.)))
            .when(!active, |nav| nav.hover(move |s| s.bg(rgb(p.tile))))
            .when(active, |nav| {
                nav.bg(p.tint(p.accent))
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(move |s| s.bg(p.tint(p.accent)))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .h_5()
                            .w(px(3.))
                            .rounded_full()
                            .bg(rgb(self.brand())),
                    )
            })
            .aria_label(label.clone())
            .tooltip(move |w, c| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(w, c)
            })
            .child(
                glyph(image, if active { p.accent } else { p.muted })
                    .size_5()
                    .when(compact, |icon| icon.size(px(21.))),
            )
            .when(!compact, |el| el.child(div().flex_1().child(label)))
    }

    fn rail(&self, width: f32, compact: bool, cx: &Cx) -> Div {
        let p = self.palette();
        let line = || {
            div()
                .mx_2()
                .my_2()
                .when(compact, |d| d.my(px(3.)))
                .h_px()
                .bg(rgb(p.line))
                .flex_shrink_0()
        };
        let item = |page, icon| self.nav_item(page, icon, compact, cx);
        self.column()
            .w(px(width))
            .gap_1()
            .flex_shrink_0()
            .px_3()
            .py_5()
            .when(compact, |rail| rail.p(px(8.)).gap(px(4.)))
            .bg(rgb(p.rail))
            .border_r_1()
            .border_color(rgb(p.line))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id("navigation")
                    .child(
                        self.column()
                            .gap_1()
                            .when(compact, |nav| nav.gap(px(4.)))
                            .child(
                                item(Page::Overview, "layout-dashboard")
                                    .tutorial_target(self, "sidebar-overview"),
                            )
                            .child(line())
                            .child(
                                item(Page::OnlineMods, "cloud-download")
                                    .tutorial_target(self, "sidebar-mods-online"),
                            )
                            .child(
                                item(Page::LocalMods, "package")
                                    .tutorial_target(self, "sidebar-mods-local"),
                            )
                            .child(line())
                            .child(
                                item(Page::OnlineMaps, "map")
                                    .tutorial_target(self, "sidebar-maps-online"),
                            )
                            .child(
                                item(Page::LocalMaps, "archive")
                                    .tutorial_target(self, "sidebar-levels"),
                            )
                            .child(line())
                            .child(
                                item(Page::Rename, "wand-sparkles")
                                    .tutorial_target(self, "sidebar-rename"),
                            )
                            .child(
                                item(Page::Chefs, "chef-hat")
                                    .tutorial_target(self, "sidebar-diychef"),
                            ),
                    ),
            )
            .child(line())
            .child(item(Page::Tools, "wrench").tutorial_target(self, "sidebar-tools"))
            .child(item(Page::Settings, "settings").tutorial_target(self, "sidebar-settings"))
    }

    fn game_button(&self, cx: &Cx) -> Stateful<Div> {
        let game = self.data("game");
        let can_launch =
            !text(&game["path"]).is_empty() && !self.updates.locked && !self.game_pending;
        let running = yes(&game["kitchen_running"]);
        let title = self.tr(if self.game_pending {
            "common.loading"
        } else if running {
            "overview.stopGame"
        } else {
            "overview.launchGame"
        });
        let p = self.palette();
        self.clickable(cx, move |ui, _, _| {
            if !can_launch {
                return;
            }
            if running {
                ui.ask("overview.stopGame", "overview.stopGame", |ui, _, _| {
                    ui.toggle_game("stop_game")
                });
            } else {
                ui.toggle_game("launch_normal");
            }
        })
        .relative()
        .size_9()
        .flex_shrink_0()
        .aria_label(title.clone())
        .tooltip(move |w, c| gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(w, c))
        .child(img(self.icon.clone()).size_full().rounded_lg())
        .when(can_launch || self.game_pending, |button| {
            button.child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_4()
                    .bg(rgb(if running { p.danger } else { self.brand() }))
                    .child(
                        glyph(
                            if self.game_pending {
                                "loader"
                            } else if running {
                                "square"
                            } else {
                                "play"
                            },
                            if running { p.rail } else { self.brand_text() },
                        )
                        .size_3(),
                    ),
            )
        })
    }

    fn toolbar_button(
        &self,
        label: &'static str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let (target, action) = menu::trigger(self, label, action);
        let label = self.tr(label);
        self.clickable(cx, action)
            .relative()
            .child(target)
            .aria_label(label.clone())
            .tooltip(move |w, c| {
                gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(w, c)
            })
            .h_9()
            .min_w_9()
            .px_2()
            .text_sm()
            .text_color(rgb(self.palette().muted))
    }

    fn toolbar(&self, compact: bool, cx: &Cx) -> Div {
        let p = self.palette();
        let zoom = self.zoom();
        let icon = |name| glyph(name, p.muted).size_5();
        let separator = || div().mx_2().h_5().w_px().bg(rgb(p.line)).flex_shrink_0();
        self.row()
            .flex_nowrap()
            .gap_1()
            .flex_shrink_0()
            .w_full()
            .px_5()
            .py_2()
            .when(compact, |row| row.gap_0().px_2())
            .bg(rgb(p.rail))
            .border_b_1()
            .border_color(rgb(p.line))
            .child(self.game_button(cx).tutorial_target(self, "titlebar-game"))
            .child(
                self.column()
                    .gap_0()
                    .ml_2()
                    .flex_1()
                    .when(!compact, |brand| {
                        brand
                            .child(
                                self.row()
                                    .flex_nowrap()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::BOLD)
                                            .child("OC2ModHub"),
                                    )
                                    .child(self.badge(&self.updates.version, p.muted)),
                            )
                            .child(
                                self.sub("nav.quicklyManageModsForOvercooked2")
                                    .text_xs()
                                    .truncate(),
                            )
                    })
                    .when(compact, |brand| {
                        brand.child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child("OC2ModHub"),
                        )
                    }),
            )
            .children(self.refresh_status(compact, cx))
            .children(self.status_buttons(cx))
            .child(separator())
            .child(
                self.toolbar_button("nav.uiScale", cx, |ui, w, c| {
                    if ui.updates.locked {
                        return;
                    }
                    let choices = [50, 75, 100, 125, 150, 175, 200]
                        .into_iter()
                        .map(|scale| {
                            (
                                format!("{scale}%"),
                                Rc::new(move |ui: &mut Self, _: &mut Window, _: &mut Cx| {
                                    ui.patch(json!({"ui_zoom":scale as f64 / 100.}));
                                }) as Handler,
                            )
                        })
                        .collect();
                    let selected = [50, 75, 100, 125, 150, 175, 200]
                        .iter()
                        .position(|n| *n == (ui.zoom() * 100.) as i32);
                    ui.dropdown("nav.uiScale", choices, selected, w, c);
                })
                .debug_selector(|| "nav.uiScale".into())
                .tutorial_target(self, "titlebar-zoom")
                .gap_2()
                .child(format!("{:.0}%", zoom * 100.))
                .when(!compact, |b| b.child(icon("chevron-down").size_4())),
            )
            .child(
                self.toolbar_button("nav.language", cx, |ui, w, c| {
                    let choices = LABELS
                        .iter()
                        .map(|(code, label)| {
                            (
                                label.clone(),
                                Rc::new(move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                                    ui.prefs.locale = code.clone();
                                    let placeholder = ui.tr("dialogs.search");
                                    ui.search
                                        .update(c, |s, c| s.set_placeholder(placeholder, w, c));
                                    ui.save_prefs();
                                    if !ui.updates.locked {
                                        ui.announcements(false);
                                    }
                                }) as Handler,
                            )
                        })
                        .collect();
                    let selected = LABELS.keys().position(|code| code == &ui.prefs.locale);
                    ui.dropdown("nav.language", choices, selected, w, c);
                })
                .debug_selector(|| "nav.language".into())
                .tutorial_target(self, "titlebar-language")
                .gap_2()
                .child(icon("languages"))
                .when(!compact, |b| {
                    b.child(
                        LABELS
                            .get(&self.prefs.locale)
                            .unwrap_or(&LABELS["zh-CN"])
                            .clone(),
                    )
                    .child(icon("chevron-down").size_4())
                }),
            )
            .child(
                self.toolbar_button("nav.theme", cx, |ui, w, c| {
                    let choices = ["auto", "light", "dark"]
                        .into_iter()
                        .map(|mode| {
                            (
                                ui.tr(&format!("nav.{mode}")),
                                Rc::new(move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                                    ui.prefs.mode = mode.into();
                                    ui.apply_theme(w, c);
                                    ui.save_prefs();
                                }) as Handler,
                            )
                        })
                        .collect();
                    let selected = ["auto", "light", "dark"]
                        .iter()
                        .position(|mode| *mode == ui.prefs.mode);
                    ui.dropdown("nav.theme", choices, selected, w, c);
                })
                .debug_selector(|| "nav.theme".into())
                .tutorial_target(self, "titlebar-theme-mode")
                .child(icon(if self.dark { "moon" } else { "sun" })),
            )
            .child(
                self.toolbar_button("nav.accent", cx, |ui, w, c| {
                    let choices = ACCENTS
                        .into_iter()
                        .map(|(name, _)| {
                            (
                                ui.tr(&format!("nav.{name}")),
                                Rc::new(move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                                    ui.prefs.accent = name.into();
                                    ui.apply_theme(w, c);
                                    ui.save_prefs();
                                }) as Handler,
                            )
                        })
                        .collect();
                    let selected = ACCENTS
                        .iter()
                        .position(|(name, _)| *name == ui.prefs.accent);
                    ui.dropdown("nav.accent", choices, selected, w, c);
                })
                .debug_selector(|| "nav.accent".into())
                .tutorial_target(self, "titlebar-accent")
                .child(
                    div()
                        .size_5()
                        .p(px(2.))
                        .border_1()
                        .border_color(rgb(p.line))
                        .rounded_full()
                        .child(div().size_full().rounded_full().bg(rgb(self.brand()))),
                ),
            )
    }

    // The web layout has a 16px root and a 14px body. In GPUI those are
    // one rem and text_sm respectively. The platform already applies DPI.
    pub(super) fn rem_size(&self) -> Pixels {
        px(16. * self.zoom())
    }

    pub(super) fn zoom(&self) -> f32 {
        let value = self
            .settings_edits
            .zoom
            .unwrap_or_else(|| self.data("config")["ui_zoom"].as_f64().unwrap_or(1.) as f32);
        // The web interface chooses the lower step for an exact tie.
        (value.clamp(0.5, 2.) * 4. - 0.5).ceil() / 4.
    }

    fn content(&self, width: f32, opacity: f32, cx: &Cx) -> Div {
        let body = match self.page {
            Page::Overview => self.overview(width, cx),
            // These pages own their heading row. Fade only the content below it.
            Page::Rename => return self.rename(opacity, cx),
            Page::Chefs => return self.chefs(opacity, cx),
            Page::OnlineMaps | Page::OnlineMods | Page::LocalMaps | Page::LocalMods => {
                return self.catalog(width, opacity, cx);
            }
            Page::Tools => self.utilities(width, cx),
            Page::Settings => self.settings(width, cx),
            Page::Sources => self.sources(cx),
            Page::Recovery => self.recovery(cx),
            Page::Publish => self.publish_page(cx),
        };
        body.opacity(opacity)
    }
}

impl Render for Manager {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.button_id.set(0);
        window.set_rem_size(self.rem_size());
        if let Some(target) = &self.onboarding.target {
            target.reset();
        }
        if let (Some(example), Some(dialog)) = (&self.onboarding.example, &self.dialog) {
            self.modal_echo = None;
            self.drawer_echo = None;
            let overlay = self.tutorial_overlay(dialog, window, cx);
            return div()
                .relative()
                .size_full()
                .text_color(rgb(self.palette().text))
                .child(example.clone())
                .child(overlay);
        }
        let p = self.palette();
        let root = self
            .column()
            .relative()
            .on_drop(cx.listener(|ui, paths: &ExternalPaths, w, c| {
                ui.receive_drop(&paths.0, w, c);
                c.notify();
            }))
            .size_full()
            .gap_0()
            .bg(rgb(p.body))
            .text_color(rgb(p.text))
            .text_sm();
        if self.updates.locked {
            self.modal_echo = None;
            self.drawer_echo = None;
            self.close_menu(window, cx);
            self.close_popup(window, cx);
            let mut content = root.items_center().justify_center();
            let language = self
                .dialog
                .as_ref()
                .is_some_and(|d| d.kind == DialogKind::Language);
            if !language {
                content = content.child(self.update_card(cx));
            }
            if let Some(dialog) = &self.dialog {
                content = content.child(self.locked_modal(dialog, cx));
            } else if self.updates.failure.is_empty()
                && let Some(message) = self.notification(window, cx)
            {
                content = content.child(message);
            }
            return content;
        }
        self.prepare_proxy_field(window, cx);
        let viewport = f32::from(window.viewport_size().width);
        let scale = self.zoom();
        let compact = viewport / scale < 1000.;
        let rail = if compact {
            66.
        } else if matches!(self.prefs.locale.as_str(), "zh-CN" | "zh-TW" | "ko" | "ja") {
            180. * scale
        } else {
            204. * scale
        };
        let padding = window.rem_size() * 1.5;
        let width = viewport - rail - f32::from(padding * 2.);
        let listing = matches!(
            self.page,
            Page::LocalMods | Page::LocalMaps | Page::OnlineMods | Page::OnlineMaps
        );
        let mut page = self.column().gap_5().p(padding).w_full().when(
            !listing && !matches!(self.page, Page::Rename | Page::Chefs),
            |page| {
                page.child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .child(self.tr(self.page.label())),
                )
            },
        );
        if !self.applying()
            && let Some(activity) = self.activity(cx)
        {
            page = page.child(activity);
        }
        if self.page != Page::Recovery
            && (!list(self.data("get_level_compression_recoveries")).is_empty()
                || list(self.data("get_mod_change_recoveries"))
                    .iter()
                    .any(|v| !yes(&v["archived"])))
        {
            page = page.child(
                self.row().child(
                    self.go("modChanges.transactionRecovery.title", Page::Recovery, cx)
                        .text_color(rgb(p.danger)),
                ),
            );
        }
        let opacity = motion::page_opacity(self.page_motion, window, cx);
        page = page.child(self.content(width, opacity, cx));
        self.cards.reveal = None;
        if self.dialog.is_some() || self.applying() {
            self.close_menu(window, cx);
        }
        let mut root = root.child(self.toolbar(compact, cx)).child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(
                    self.rail(rail, compact, cx)
                        .tutorial_target(self, "sidebar"),
                )
                .child(
                    // The track must remain a sibling of the scrolling area.
                    // A child of the viewport moves with the content in GPUI.
                    div()
                        .relative()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .id(SharedString::from(self.page.label()))
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.page_scroll)
                                .when(
                                    self.expanded.is_some()
                                        && matches!(self.page, Page::LocalMods | Page::LocalMaps),
                                    |pane| {
                                        pane.on_click(cx.listener(|ui, _, _, c| {
                                            ui.click_outside_card();
                                            c.notify();
                                        }))
                                    },
                                )
                                .child(page),
                        )
                        .vertical_scrollbar(&self.page_scroll),
                ),
        );
        if self.page == Page::Chefs
            && let Some(fitting) = self.fitting_modal(window, cx)
        {
            root = root.child(fitting);
        }
        // Review, preparation/download and confirmation hand off one scrim.
        // Logical overlays still switch immediately; only presentation lags.
        use motion::Surface::{Drawer, Modal};
        let applying = self.applying();
        let dialog = self.dialog.is_some();
        let foreground = dialog || applying;
        let cancelling = applying && !dialog && self.change_cancelling();
        let drawer = self.active_drawer().is_some();
        let sample = Modal.sample(foreground && !cancelling, window, cx);
        let modal_owns_scrim = foreground || (!drawer && sample.should_render());
        let target = if foreground {
            Some(Modal)
        } else {
            drawer.then_some(Drawer)
        };
        let mut scrim = motion::scrim(
            target,
            if modal_owns_scrim { Modal } else { Drawer },
            window,
            cx,
        );
        let drawer_scrim = if modal_owns_scrim { None } else { scrim.take() };
        root = root.children(self.catalog_drawer(drawer_scrim, window, cx));
        let body_opacity = if dialog || applying {
            let step = self.dialog.as_ref().map(|d| (d.kind, d.title.clone()));
            let transfer = !dialog && self.transfer.is_some();
            motion::content_opacity(
                "manager-modal-step",
                (step, transfer, self.changes.phase),
                window,
                cx,
            )
        } else {
            1.
        };
        if !dialog {
            if applying && !cancelling {
                self.modal_echo = None;
            } else {
                // The retired layer stays behind freshly opened tools.
                root = root.children(self.animated_modal(
                    sample,
                    body_opacity,
                    scrim.take(),
                    None,
                    cx,
                ));
            }
        }
        if let Some(popup) = &self.popup {
            root = root.child(self.popup_window(popup, window, cx));
        }
        let mut menu = self.animated_menu(window, cx);
        if self.menu.is_none() {
            root = root.children(menu.take());
        }
        if let Some(message) = self.notification(window, cx) {
            root = root.child(message);
        }
        if cancelling {
            root = root.child(
                div()
                    .id("busy-shield")
                    .debug_selector(|| "busy-shield".into())
                    .absolute()
                    .inset_0()
                    .occlude(),
            );
        } else if applying && !dialog {
            root = root.child(self.busy_panel(
                sample.progress,
                body_opacity,
                scrim.take(),
                window,
                cx,
            ));
        }
        if let Some(preview) = &self.preview {
            root = root.child(self.preview_modal(preview, window, cx));
        }
        if dialog {
            let transfer = self.transaction_transfer(window, cx);
            root = root.children(self.animated_modal(sample, body_opacity, scrim, transfer, cx));
        } else {
            root = root.children(menu);
        }
        root
    }
}
