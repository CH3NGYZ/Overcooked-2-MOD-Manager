//! Lightweight, keyboard-navigable menus for selectors. Confirmation and
//! form dialogs stay separate so clicking outside cannot approve anything.
use super::*;
use controls::{ACCENTS, glyph};

pub(super) struct Menu {
    face: MenuFace,
    actions: Vec<Handler>,
    control: Option<(SharedString, controls::ControlBounds)>,
    position: Point<Pixels>,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    pub(super) scroll: ScrollHandle,
    placement: Cell<Option<Placement>>,
}

struct MenuFace {
    title: &'static str,
    labels: Vec<String>,
    selected: Option<usize>,
    cursor: Option<usize>,
}

#[derive(Clone, Copy)]
struct Placement {
    upwards: bool,
    position: Point<Pixels>,
    available: Pixels,
    trigger_width: Pixels,
}

pub(super) struct MenuEcho {
    face: MenuFace,
    placement: Placement,
    offset: Point<Pixels>,
}

enum MenuView<'a> {
    Live(&'a Menu),
    Retiring(&'a MenuEcho),
}

// Measure the control in the same frame as its click. Using the cursor
// would cover half the control and puts keyboard-opened menus elsewhere.
pub(super) fn trigger(
    ui: &Manager,
    key: impl Into<SharedString>,
    open: impl Fn(&mut Manager, &mut Window, &mut Cx) + 'static,
) -> (
    Canvas<()>,
    impl Fn(&mut Manager, &mut Window, &mut Cx) + 'static,
) {
    let key = key.into();
    let active = ui
        .menu
        .as_ref()
        .and_then(|menu| menu.control.as_ref())
        .filter(|(id, _)| id == &key)
        .map(|(_, bounds)| bounds);
    let (measure, bounds) = controls::measure_control(active);
    (measure, move |ui, w, c| {
        open(ui, w, c);
        if let Some(menu) = ui.menu.as_mut() {
            menu.control = Some((key.clone(), bounds.clone()));
        }
    })
}

impl Manager {
    pub(super) fn dropdown(
        &mut self,
        title: &'static str,
        choices: Vec<(String, Handler)>,
        selected: Option<usize>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        if choices.is_empty() {
            return;
        }
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        window.focus(&focus, cx);
        let scroll = ScrollHandle::new();
        let selected = selected.filter(|&index| index < choices.len());
        if let Some(index) = selected {
            scroll.scroll_to_item(index);
        }
        let (labels, actions) = choices.into_iter().unzip();
        self.menu_echo = None;
        self.menu = Some(Menu {
            face: MenuFace {
                title,
                labels,
                selected,
                cursor: None,
            },
            actions,
            control: None,
            position: window.mouse_position(),
            focus,
            previous,
            scroll,
            placement: Cell::new(None),
        });
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Cx) {
        if let Some(menu) = self.menu.take() {
            if menu.focus.is_focused(window) {
                if let Some(previous) = menu.previous {
                    window.focus(&previous, cx);
                } else {
                    window.blur(cx);
                }
            }
            self.menu_echo =
                menu.placement
                    .get()
                    .filter(|_| !cx.reduce_motion())
                    .map(|placement| MenuEcho {
                        face: menu.face,
                        placement,
                        offset: menu.scroll.offset(),
                    });
            cx.notify();
        }
    }

    fn pick_menu(&mut self, index: usize, window: &mut Window, cx: &mut Cx) {
        let handler = self
            .menu
            .as_ref()
            .and_then(|menu| menu.actions.get(index))
            .cloned();
        self.close_menu(window, cx);
        if let Some(handler) = handler {
            handler(self, window, cx);
        }
    }

    fn menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Cx) {
        let Some(menu) = &mut self.menu else { return };
        let current = menu.face.cursor.or(menu.face.selected);
        let len = menu.actions.len();
        let next = match event.keystroke.key.as_str() {
            "up" => Some(current.map_or(len - 1, |i| (i + len - 1) % len)),
            "down" => Some(current.map_or(0, |i| (i + 1) % len)),
            "home" => Some(0),
            "end" => Some(len - 1),
            "enter" | "space" => {
                if let Some(index) = current {
                    self.pick_menu(index, window, cx);
                }
                None
            }
            "escape" => {
                self.close_menu(window, cx);
                None
            }
            _ => return,
        };
        if let (Some(index), Some(menu)) = (next, &mut self.menu) {
            menu.face.cursor = Some(index);
            menu.scroll.scroll_to_item(index);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn menu_placement(&self, menu: &Menu, window: &Window) -> Option<Placement> {
        let size = window.viewport_size();
        let trigger = if let Some(target) = self
            .onboarding
            .target
            .as_ref()
            .filter(|t| t.id == "diychef-more")
        {
            target.menu_anchor.get()?
        } else if let Some((_, button)) = &menu.control {
            button.get()
        } else {
            // A context menu (right click on a chef) has no button.
            Bounds::new(menu.position, Size::default())
        };
        let gap = px(5.);
        let below = size.height - trigger.bottom() - gap;
        let above = trigger.top() - gap;
        let desired = px(288. * self.zoom()).min(size.height * 0.6);
        let upwards = below < desired && above > below;
        let (position, available) = if upwards {
            (trigger.origin - point(px(0.), gap), above)
        } else {
            (trigger.bottom_left() + point(px(0.), gap), below)
        };
        Some(Placement {
            upwards,
            position,
            available,
            trigger_width: trigger.size.width,
        })
    }

    pub(super) fn animated_menu(&mut self, window: &mut Window, cx: &mut Cx) -> Option<Div> {
        let sample = motion::floating(self.menu.is_some(), window, cx);
        if let Some(menu) = &self.menu {
            let placement = self.menu_placement(menu, window)?;
            menu.placement.set(Some(placement));
            return Some(self.menu_overlay(
                MenuView::Live(menu),
                placement,
                sample.progress,
                window,
                cx,
            ));
        }
        if !sample.should_render() {
            self.menu_echo = None;
        }
        self.menu_echo.as_ref().map(|echo| {
            self.menu_overlay(
                MenuView::Retiring(echo),
                echo.placement,
                sample.progress,
                window,
                cx,
            )
        })
    }

    fn menu_overlay(
        &self,
        source: MenuView<'_>,
        placement: Placement,
        progress: f32,
        window: &Window,
        cx: &Cx,
    ) -> Div {
        let face = match source {
            MenuView::Live(menu) => &menu.face,
            MenuView::Retiring(echo) => &echo.face,
        };
        let p = self.palette();
        let size = window.viewport_size();
        let scale = self.zoom();
        let desired = px(288. * scale).min(size.height * 0.6);
        let padding = window.rem_size() * 0.25;
        let row_height = window.rem_size() * 2.25;
        let max_height = desired
            .min(placement.available - px(12.) - padding * 2.)
            .max(px(36.));
        let scrollable = row_height * face.labels.len() as f32 > max_height;
        let mut rows = self.column().gap_0();
        for (index, label) in face.labels.iter().enumerate() {
            let active = face.selected == Some(index);
            let focused = face.cursor == Some(index);
            let swatch = ACCENTS.get(index).filter(|_| face.title == "nav.accent");
            let caption = if face.title == "tools.selectFile"
                && let Some((name, details)) = label.split_once('\n')
            {
                self.column()
                    .flex_1()
                    .gap_1()
                    .py_1()
                    .child(div().child(name.to_owned()))
                    .child(self.sub(details).text_xs())
            } else {
                div().min_w_0().flex_1().child(label.clone())
            };
            let row = self
                .row()
                .w_full()
                .flex_nowrap()
                .rounded_lg()
                .px_3()
                .py_1()
                .when(scrollable, |row| row.pr(px(21.)))
                .min_h(row_height)
                .text_sm()
                .flex_shrink_0()
                .when(focused, |row| row.bg(rgb(p.tile)))
                .when(active, |row| {
                    row.bg(p.tint(p.accent))
                        .text_color(rgb(p.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when_some(swatch, |row, (_, color)| {
                    row.child(
                        div()
                            .size_4()
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(rgb(*color)),
                    )
                })
                .child(caption)
                .when(active, |row| row.child(glyph("check", p.accent)));
            rows = if matches!(source, MenuView::Live(_)) {
                rows.child(
                    self.interactive_row(row, label, cx, move |ui, w, c| ui.pick_menu(index, w, c))
                        .debug_selector(|| format!("menu-{index}")),
                )
            } else {
                rows.child(row)
            };
        }
        let width = match face.title {
            "nav.theme" | "nav.uiScale" | "nav.accent" => 164.,
            "nav.language" => 202.,
            "tools.selectVersion" => {
                let longest = face
                    .labels
                    .iter()
                    .map(|v| v.chars().count())
                    .max()
                    .unwrap_or(0);
                (66. + longest as f32 * 8.).clamp(130., 330.)
            }
            "tools.selectFile" => 440.,
            "mapVersion.switchSource" => 340.,
            _ => 220.,
        };
        let panel = self
            .card()
            .p(padding)
            .gap_1()
            .shadow_lg()
            .w(px(width * scale)
                .max(placement.trigger_width)
                .min(size.width - px(16.)));
        let mut layer = div().absolute().inset_0();
        let panel = match source {
            MenuView::Live(menu) => {
                layer = layer.child(
                    div()
                        .id("menu-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_click(cx.listener(|ui, _, w, c| {
                            c.stop_propagation();
                            ui.close_menu(w, c);
                        })),
                );
                panel
                    .id("menu-panel")
                    .debug_selector(|| "menu-panel".into())
                    .tutorial_target(self, "diychef-more")
                    .occlude()
                    .track_focus(&menu.focus)
                    .on_key_down(cx.listener(Self::menu_key))
                    .child(
                        div()
                            .relative()
                            .child(
                                rows.id(face.title)
                                    .max_h(max_height)
                                    .overflow_y_scroll()
                                    .track_scroll(&menu.scroll),
                            )
                            .vertical_scrollbar(&menu.scroll),
                    )
                    .into_any_element()
            }
            MenuView::Retiring(echo) => panel
                .child(motion::frozen_scroll(
                    div().max_h(max_height),
                    rows,
                    echo.offset,
                ))
                .into_any_element(),
        };
        let floating = div().debug_selector(|| "menu-surface".into()).child(panel);
        layer.child(
            anchored()
                .anchor(if placement.upwards {
                    Anchor::BottomLeft
                } else {
                    Anchor::TopLeft
                })
                .position(placement.position)
                .snap_to_window_with_margin(px(8.))
                .child(motion::floating_panel(
                    floating,
                    progress,
                    placement.upwards,
                )),
        )
    }
}
