use super::*;
use base64::Engine;

const THUMBNAIL_CACHE_SIZE: usize = 80;

#[derive(Clone)]
struct DragChef {
    ids: Rc<[String]>,
    label: String,
    preview: Option<Arc<Image>>,
}

impl Render for DragChef {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .w_32()
            .p_2()
            .rounded_lg()
            .bg(rgba(0x23282ee0))
            .text_color(rgb(0xffffff))
            .text_sm()
            .text_center()
            .when_some(self.preview.clone(), |view, preview| {
                view.child(img(preview).w_full().h_32().object_fit(ObjectFit::Contain))
            })
            .child(self.label.clone())
    }
}

struct Tile {
    hat: String,
    picture: Option<Arc<Image>>,
    loading: bool,
}

#[derive(Default)]
pub(super) struct Grid {
    tiles: HashMap<String, Tile>,
}

impl Manager {
    fn load_visible_thumbnails(&mut self) {
        const JOB: &str = "native_chef_thumbnail";
        if self.chef.empty() || self.chef.stale || self.updates.locked || self.page != Page::Chefs {
            return;
        }
        let limit = self.data("config")["diychef_preview_concurrency"]
            .as_u64()
            .unwrap_or(2)
            .clamp(1, 8) as usize;
        let count = self.pending.values().filter(|p| p.command == JOB).count();
        if count >= limit {
            return;
        }
        let session = self.chef.snapshot["session_id"].clone();
        let ids = self.chef.selection.thumbnail_ids(self.page_scroll.bounds());
        let tiles = &mut self.chef.grid.tiles;
        if tiles.len() > THUMBNAIL_CACHE_SIZE {
            let nearby = ids.iter().collect::<std::collections::HashSet<_>>();
            tiles.retain(|id, tile| tile.loading || nearby.contains(id));
        }
        let mut slots = limit - count;
        for id in ids {
            let hat = self.chef.draft.hat(&id).to_owned();
            if self
                .chef
                .grid
                .tiles
                .get(&id)
                .is_some_and(|tile| tile.hat == hat)
            {
                continue;
            }
            self.chef.grid.tiles.insert(
                id.clone(),
                Tile {
                    hat: hat.clone(),
                    picture: None,
                    loading: true,
                },
            );
            let expected = session.clone();
            self.call_result(
                JOB,
                json!({"session_id":session,"chef_id":id,"hat_id":hat}),
                move |ui, result, _, _| {
                    if ui.chef.snapshot["session_id"] != expected {
                        return;
                    }
                    let Some(tile) = ui
                        .chef
                        .grid
                        .tiles
                        .get_mut(&id)
                        .filter(|tile| tile.hat == hat)
                    else {
                        return;
                    };
                    tile.loading = false;
                    tile.picture = result.ok().and_then(|value| {
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(value.as_str()?)
                            .ok()?;
                        bytes
                            .starts_with(b"\x89PNG\r\n\x1a\n")
                            .then(|| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
                    });
                },
            );
            slots -= 1;
            if slots == 0 {
                break;
            }
        }
    }

    fn chef_tile(
        &self,
        item: &Value,
        pos: Option<usize>,
        selected_ids: &Rc<[String]>,
        cx: &Cx,
    ) -> Stateful<Div> {
        let p = self.palette();
        let id = text(&item["id"]).to_owned();
        let selected = self.chef.selected.contains(&id);
        let tile = self.chef.grid.tiles.get(&id);
        let picture = tile.and_then(|tile| tile.picture.clone());
        let name = text(&item["display_name"]).to_owned();
        let ids = if selected {
            selected_ids.clone()
        } else {
            Rc::from([id.clone()])
        };
        let drag = DragChef {
            label: if ids.len() > 1 {
                format!("{}  × {}", name, ids.len())
            } else {
                name.clone()
            },
            ids,
            preview: picture.clone(),
        };
        let allow_selection = usable(item) && !self.chef.read_only() && !self.chef.stale;
        let select = id.clone();
        let target = id.clone();
        let toggle = id.clone();
        let context = id.clone();
        let shortcut = id.clone();
        let privacy = yes(&self.chef.snapshot["target"]["supports_privacy"]) && pos.is_some();
        let kind = if pos == Some(0) {
            "diychef.defaultChef"
        } else if item["source_kind"] == "custom" {
            "diychef.custom"
        } else {
            "diychef.native"
        };
        let top = self
            .row()
            .w_full()
            .flex_nowrap()
            .gap_1()
            .child(self.sub(kind).flex_1().min_w_0().text_xs().truncate().when(
                pos == Some(0),
                |s| {
                    s.text_color(rgb(p.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                },
            ))
            .child(
                self.button_base(cx, move |ui, w, _| {
                    if allow_selection {
                        ui.chef.toggle_selection(&select, w.modifiers().shift);
                    }
                })
                .size_6()
                .role(Role::CheckBox)
                .aria_label(self.tr("diychef.select").replace("{name}", &name))
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .debug_selector(|| format!("chef-select-{id}"))
                .when(!allow_selection, |b| b.opacity(0.4))
                .hover(move |s| s.bg(p.tint(p.accent)))
                .child(glyph(
                    if selected { "square-check" } else { "square" },
                    if selected { p.accent } else { p.muted },
                )),
            );
        let mut card = self
            .card()
            .id(SharedString::from(format!("chef-{id}")))
            .debug_selector(|| format!("chef-{id}"))
            .w(rems(9.25))
            .h(px(218. * self.zoom()))
            .gap_1()
            .p_2()
            .border_1()
            .rounded_xl()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_selected(selected)
            .tab_index(0)
            .border_color(rgb(if pos == Some(0) || selected {
                p.accent
            } else {
                p.line
            }))
            .when(selected, |tile| tile.bg(p.tint(p.accent)))
            .hover(move |s| s.bg(rgb(p.tile)).border_color(rgb(p.accent)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |ui, _: &MouseDownEvent, w, c| {
                    c.stop_propagation();
                    ui.chef_menu(&context, w, c);
                }),
            )
            .on_key_down(cx.listener(move |ui, event: &KeyDownEvent, w, c| {
                if event.keystroke.key == "contextmenu"
                    || (event.keystroke.key == "f10" && event.keystroke.modifiers.shift)
                {
                    c.stop_propagation();
                    ui.chef_menu(&shortcut, w, c);
                }
            }))
            .child(top);
        let view = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .justify_center()
            .items_center();
        card = card.child(if let Some(picture) = picture {
            view.child(img(picture).size_full().object_fit(ObjectFit::Contain))
        } else if tile.is_some_and(|t| !t.loading) || !usable(item) {
            view.child(
                self.sub("diychef.previewUnavailable")
                    .text_xs()
                    .text_center(),
            )
        } else {
            view.child(glyph("loader", p.muted).size_5())
        });
        card = card.child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_center()
                .truncate()
                .child(name.clone()),
        );
        let mut actions = self
            .row()
            .w_full()
            .gap_1()
            .flex_nowrap()
            .justify_center()
            .mt_1();
        if privacy && allow_selection {
            if item["source_kind"] == "custom" && item["resource_state"] == "valid" {
                let locked = self.chef.draft.private_chef_ids.contains(&id);
                let label = self.tr("diychef.chefPrivacy").replace("{name}", &name);
                let target = id.clone();
                actions = actions.child(
                    self.tool(
                        if locked { "lock" } else { "lock-open" },
                        &label,
                        cx,
                        move |ui, _, _| ui.chef_privacy(target.clone(), false),
                    )
                    .p_1()
                    .debug_selector(|| format!("private-chef-{id}")),
                );
            }
            let hat = self.chef.draft.hat(&id).to_owned();
            if let Some(item) = list(&self.chef.snapshot["hats"]).iter().find(|v| {
                v["id"] == hat && chef_draft::can_save_hat_privacy(&self.chef.snapshot, v)
            }) {
                let locked = self.chef.draft.private_hat_ids.contains(&hat);
                let label = self
                    .tr("diychef.hatPrivacy")
                    .replace("{name}", text(&item["display_name"]));
                actions = actions.child(
                    self.tool(
                        if locked { "lock" } else { "shirt" },
                        &label,
                        cx,
                        move |ui, _, _| ui.chef_privacy(hat.clone(), true),
                    )
                    .p_1()
                    .debug_selector(|| format!("private-hat-{id}")),
                );
            }
        }
        if allow_selection {
            let more = id.clone();
            let (measure, open) =
                menu::trigger(self, format!("chef-more-{id}"), move |ui, w, c| {
                    ui.chef_menu(&more, w, c)
                });
            actions = actions
                .child(div().flex_1())
                .child(
                    self.toggle_control(
                        pos.is_some(),
                        false,
                        if pos.is_some() {
                            "diychef.chefContextDisable"
                        } else {
                            "diychef.chefContextEnable"
                        },
                        cx,
                        move |ui, _, _| {
                            ui.chef_edit(|draft, snapshot| {
                                draft.toggle(snapshot, std::slice::from_ref(&toggle), pos.is_none())
                            })
                        },
                    )
                    .debug_selector(|| format!("chef-toggle-{id}")),
                )
                .child(
                    self.tool("ellipsis", "diychef.more", cx, open)
                        .relative()
                        .child(measure)
                        .p_1()
                        .debug_selector(|| format!("chef-more-{id}"))
                        .when(pos == Some(1), |button| button.tutorial_menu_button(self)),
                );
            card = card
                .when(
                    self.filter.is_empty() && self.search.read(cx).value().is_empty(),
                    |tile| tile.on_drag(drag, |info, _, _, cx| cx.new(|_| info.clone())),
                )
                .drag_over::<DragChef>(move |s, _, _, _| s.border_color(rgb(p.accent)))
                .on_drop(cx.listener(move |ui, from: &DragChef, window, cx| {
                    if pos.is_some() {
                        let after = ui.chef.selection.after(&target, window.mouse_position());
                        ui.chef_edit(|draft, snapshot| {
                            draft.place(snapshot, &from.ids, &target, after)
                        });
                    } else {
                        ui.chef_edit(|draft, snapshot| draft.toggle(snapshot, &from.ids, false));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }));
        }
        card.child(actions)
            .when(pos == Some(0), |card| {
                card.tutorial_target(self, "diychef-default")
            })
            .on_click(cx.listener(move |ui, event: &ClickEvent, w, c| {
                c.stop_propagation();
                let modifiers = event.modifiers();
                if allow_selection && (modifiers.shift || modifiers.control || modifiers.platform) {
                    ui.chef.toggle_selection(&id, modifiers.shift);
                } else {
                    ui.select_chef(id.clone(), w, c);
                }
                c.notify();
            }))
    }

    pub(super) fn chef_grid(
        &self,
        all: &[(&Value, Option<usize>)],
        selected_ids: &Rc<[String]>,
        cx: &Cx,
    ) -> Div {
        let matches = |item: &Value, pos: Option<usize>, filter: &str| match filter {
            "native" | "custom" => item["source_kind"] == filter,
            "enabled" => pos.is_some(),
            "disabled" => pos.is_none(),
            _ => true,
        };
        let query = self.search.read(cx).value().to_lowercase();
        let items = all
            .iter()
            .copied()
            .filter(|(item, pos)| {
                matches(item, *pos, &self.filter)
                    && (query.is_empty()
                        || ["display_name", "name", "id"]
                            .iter()
                            .any(|field| text(&item[*field]).to_lowercase().contains(&query)))
            })
            .collect::<Vec<_>>();
        let p = self.palette();
        let mut bar = self.row().child(
            div().w_56().child(
                Input::new(&self.search)
                    .prefix(glyph("search", self.palette().muted))
                    .cleanable(true),
            ),
        );
        for (tag, filter) in [
            ("diychef.custom", "custom"),
            ("diychef.native", "native"),
            ("common.state.enabled", "enabled"),
            ("common.state.disabled", "disabled"),
        ] {
            let count = all
                .iter()
                .filter(|(item, pos)| matches(item, *pos, filter))
                .count();
            let active = self.filter == filter;
            let label = format!("{}  {count}", self.tr(tag));
            bar = bar.child(
                self.clickable(cx, move |ui, _, _| {
                    ui.chef.clear_selected();
                    ui.filter = if ui.filter == filter {
                        String::new()
                    } else {
                        filter.into()
                    };
                    ui.scroll_to_top();
                })
                .aria_label(label.clone())
                .aria_selected(active)
                .px_3()
                .py_1()
                .min_h_7()
                .rounded_full()
                .text_xs()
                .bg(if active {
                    p.tint(p.accent)
                } else {
                    rgb(p.card)
                })
                .text_color(rgb(if active { p.accent } else { p.muted }))
                .child(label),
            );
        }
        if !self.filter.is_empty() || !query.is_empty() {
            bar = bar.child(self.tool("x", "diychef.clearFilters", cx, |ui, w, c| {
                ui.chef.clear_selected();
                ui.filter.clear();
                ui.scroll_to_top();
                ui.search.update(c, |v, c| v.set_value("", w, c));
            }));
        }
        let mut grid = self.column().gap_3();
        if items.is_empty() {
            grid = grid.child(
                self.card()
                    .items_center()
                    .p_6()
                    .child(self.sub("diychef.noResults")),
            );
        }
        for enabled in [true, false] {
            let mut cards = self.row().gap_3();
            let mut ids = vec![];
            let mut count = 0;
            for &(item, pos) in &items {
                if pos.is_some() != enabled {
                    continue;
                }
                ids.push(usable(item).then(|| text(&item["id"]).to_owned()));
                cards = cards.child(self.chef_tile(item, pos, selected_ids, cx));
                count += 1;
            }
            if count == 0 && (!self.filter.is_empty() || !query.is_empty()) {
                self.chef.selection.clear_section(enabled);
                continue;
            }
            let label = if enabled {
                "common.state.enabled"
            } else {
                "common.state.disabled"
            };
            let accent = self.palette().accent;
            grid = grid.child(
                self.column()
                    .id(("chef-section", usize::from(enabled)))
                    .min_h_12()
                    .rounded_md()
                    .drag_over::<DragChef>(move |s, _, _, _| s.border_1().border_color(rgb(accent)))
                    .on_drop(cx.listener(move |ui, drag: &DragChef, _, c| {
                        ui.chef_edit(|draft, snapshot| draft.toggle(snapshot, &drag.ids, enabled));
                        c.notify();
                    }))
                    .child(
                        self.row()
                            .child(self.heading(label).text_sm())
                            .child(self.badge(
                                &count.to_string(),
                                if enabled { self.positive() } else { p.muted },
                            ))
                            .child(div().flex_1().h_px().ml_1().bg(rgb(p.line))),
                    )
                    .child(self.chef.selection.measure(cards, enabled, ids)),
            );
        }
        // Both sections report their tile positions during prepaint. Schedule
        // previews after layout so a scroll or a filter uses the new viewport.
        let manager = cx.weak_entity();
        self.column().child(bar).child(
            self.chef_selection_area(grid, cx)
                .on_children_prepainted(move |_, _, cx| {
                    let manager = manager.clone();
                    cx.defer(move |cx| {
                        let _ = manager.update(cx, |ui, _| ui.load_visible_thumbnails());
                    });
                })
                .tutorial_target(self, "diychef-drag"),
        )
    }
}
