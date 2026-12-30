//! Title bar panels share the current manager. They must not trigger page
//! navigation, discard a draft or reset a catalog's search and scroll state.
use super::*;
use controls::glyph;
mod view;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Announcements,
    Update,
    Framework,
    Compression,
    Benchmark,
    Recycle,
    Cache,
}

impl Panel {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Announcements => "announcements.title",
            Self::Update => "update.managerUpdate",
            Self::Framework => "nav.framework",
            Self::Compression => "levelPreview.conversionTitle",
            Self::Benchmark => "proxy.benchmark.title",
            Self::Recycle => "recycle.recycleBin",
            Self::Cache => "cache.title",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Announcements => "megaphone",
            Self::Update => "refresh-cw",
            Self::Framework => "box",
            Self::Compression => "gamepad-2",
            Self::Benchmark => "gauge",
            Self::Recycle => "trash",
            Self::Cache => "database",
        }
    }
}

pub(super) struct Popup {
    pub panel: Panel,
    anchor: Option<controls::ControlBounds>,
    pinned: bool,
    on_button: bool,
    on_panel: bool,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    hide: Option<Task<()>>,
}

impl Manager {
    pub(super) fn showing_panel(&self, panel: Panel) -> bool {
        self.popup.as_ref().is_some_and(|p| p.panel == panel)
    }

    pub(super) fn load_panel(&mut self, panel: Panel) {
        let command = match panel {
            Panel::Cache => "get_cache_usage",
            Panel::Recycle => "get_mod_recycle_bin",
            Panel::Announcements => {
                if !self.data.contains_key("announcements") && !self.busy("get_announcements") {
                    self.announcements(false);
                }
                self.read_announcements();
                return;
            }
            _ => return,
        };
        if !self.busy(command) {
            self.load(command);
        }
    }

    pub(super) fn close_popup(&mut self, w: &mut Window, c: &mut Cx) {
        if let Some(popup) = self.popup.take() {
            if popup.focus.contains_focused(w, c) {
                if let Some(previous) = popup.previous {
                    w.focus(&previous, c);
                } else {
                    w.blur(c);
                }
            }
            c.notify();
        }
    }

    pub(super) fn open_tool(&mut self, panel: Panel, w: &mut Window, c: &mut Cx) {
        self.show_panel(panel, None, true, w, c);
    }

    fn show_panel(
        &mut self,
        panel: Panel,
        anchor: Option<controls::ControlBounds>,
        pinned: bool,
        w: &mut Window,
        c: &mut Cx,
    ) {
        if self.updates.locked
            || self.dialog.is_some()
            || self.menu.is_some()
            || self.applying()
            || self.exiting()
            || self.onboarding.playing
        {
            return;
        }
        if let Some(open) = self.popup.as_mut() {
            if !pinned && open.pinned {
                return;
            }
            if open.panel == panel && open.anchor.is_some() == anchor.is_some() {
                open.hide = None;
                open.on_button = true;
                if pinned && open.pinned {
                    self.close_popup(w, c);
                } else if pinned {
                    open.pinned = true;
                    open.previous = w.focused(c);
                    w.focus(&open.focus, c);
                    c.notify();
                }
                return;
            }
        }
        let same_tool = self.showing_panel(panel);
        self.close_popup(w, c);
        self.diy_first = false;
        self.framework_provider = None;
        if panel == Panel::Recycle {
            self.recycle_files.clear();
        }
        let focus = c.focus_handle();
        let previous = w.focused(c);
        if pinned {
            w.focus(&focus, c);
        }
        self.popup = Some(Popup {
            panel,
            anchor,
            pinned,
            on_button: true,
            on_panel: false,
            focus,
            previous,
            hide: None,
        });
        if !same_tool {
            self.load_panel(panel);
        }
        c.notify();
    }

    // Allow the pointer to cross the small gap between button and panel.
    fn hover_panel(&mut self, panel: Panel, inside: bool, button: bool, c: &mut Cx) {
        let Some(popup) = self
            .popup
            .as_mut()
            .filter(|p| p.panel == panel && !p.pinned)
        else {
            return;
        };
        // GPUI may dispatch entry into the panel before leaving the button.
        if button {
            popup.on_button = inside;
        } else {
            popup.on_panel = inside;
        }
        if popup.on_panel || popup.on_button {
            popup.hide = None;
        } else {
            popup.hide = Some(c.spawn(async move |ui, c| {
                c.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let _ = ui.update(c, |ui, c| {
                    if ui
                        .popup
                        .as_ref()
                        .is_some_and(|p| p.panel == panel && !p.pinned)
                        && ui.menu.is_none()
                    {
                        ui.popup = None;
                        c.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn status_buttons(&self, cx: &Cx) -> Vec<Stateful<Div>> {
        let p = self.palette();
        let unread = list(&self.data("announcements")["announcements"])
            .iter()
            .any(|v| {
                !self
                    .prefs
                    .read_announcements
                    .iter()
                    .any(|id| id == text(&v["id"]))
            });
        let mut buttons = Vec::new();
        for panel in [
            Panel::Announcements,
            Panel::Update,
            Panel::Framework,
            Panel::Compression,
            Panel::Benchmark,
            Panel::Recycle,
            Panel::Cache,
        ] {
            if panel == Panel::Benchmark
                && !yes(&self.data("get_preferred_ip_status")["configured"])
            {
                continue;
            }
            let marked = match panel {
                Panel::Announcements => unread,
                Panel::Compression => yes(&self.data("get_level_compression_progress")["running"]),
                Panel::Benchmark => yes(&self.data("get_preferred_ip_status")["running"]),
                Panel::Cache => {
                    self.data("get_cache_usage")["bytes"].as_u64().unwrap_or(0) > 1 << 30
                }
                _ => false,
            };
            let open = self.popup.as_ref().filter(|p| p.panel == panel);
            let active = open.is_some();
            let (measure, click) = controls::measure_control(open.and_then(|p| p.anchor.as_ref()));
            let hover = click.clone();
            let button = div()
                .id(panel.label())
                .role(Role::Button)
                .debug_selector(move || format!("toolbar-{panel:?}"))
                .relative()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size_9()
                .flex_shrink_0()
                .rounded_lg()
                .border_1()
                .bg(rgb(p.card))
                .border_color(rgb(p.line))
                .aria_label(self.tr(panel.label()))
                .aria_expanded(active)
                .hover(move |s| s.bg(rgb(p.tile)))
                .active(|s| s.opacity(0.78))
                .when(active, |b| {
                    b.bg(p.tint(p.accent)).border_color(rgb(p.accent))
                })
                .child(
                    glyph(
                        panel.icon(),
                        if active || marked { p.accent } else { p.muted },
                    )
                    .size_5(),
                )
                .when(marked, |b| {
                    b.child(
                        div()
                            .absolute()
                            .right_1()
                            .top_1()
                            .rounded_full()
                            .size_1p5()
                            .bg(rgb(p.accent)),
                    )
                })
                .child(measure)
                .on_hover(cx.listener(move |ui, inside: &bool, w, c| {
                    if *inside {
                        ui.show_panel(panel, Some(hover.clone()), false, w, c);
                    } else {
                        ui.hover_panel(panel, false, true, c);
                    }
                }))
                .on_click(cx.listener(move |ui, _, w, c| {
                    c.stop_propagation();
                    ui.show_panel(panel, Some(click.clone()), true, w, c);
                }));
            #[cfg(feature = "visual-check")]
            let button = button.tutorial_target(self, panel.label());
            buttons.push(button);
        }
        buttons
    }
}
