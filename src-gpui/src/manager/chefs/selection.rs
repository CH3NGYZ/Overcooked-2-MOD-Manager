//! Selection uses laid-out tile bounds, including the current DPI scale and
//! scroll offset. Preserve reading order when dragging more than one chef.
use super::*;
use std::cell::RefCell;

type TileBounds = Vec<(String, Bounds<Pixels>)>;

#[derive(Default)]
pub(super) struct Selection {
    rows: Rc<RefCell<[TileBounds; 2]>>,
    anchor: Option<String>,
    rectangle: Option<Rectangle>,
}

struct Rectangle {
    start: Point<Pixels>,
    end: Point<Pixels>,
    initial: BTreeSet<String>,
}

impl Rectangle {
    fn bounds(&self) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(self.start.x.min(self.end.x), self.start.y.min(self.end.y)),
            point(self.start.x.max(self.end.x), self.start.y.max(self.end.y)),
        )
    }
}

impl Selection {
    pub(super) fn reset(&mut self) {
        self.rectangle = None;
        self.anchor = None;
    }

    pub(super) fn measure(&self, row: Div, enabled: bool, ids: Vec<Option<String>>) -> Div {
        let rows = self.rows.clone();
        row.on_children_prepainted(move |bounds, _, _| {
            rows.borrow_mut()[usize::from(!enabled)] = ids
                .iter()
                .zip(bounds)
                .filter_map(|(id, bounds)| Some((id.clone()?, bounds)))
                .collect();
        })
    }

    pub(super) fn clear_section(&self, enabled: bool) {
        self.rows.borrow_mut()[usize::from(!enabled)].clear();
    }

    // Reuse the hit-test bounds. Load visible chefs first, then one row on
    // either side so short scrolls do not flash empty portraits.
    pub(super) fn thumbnail_ids(&self, viewport: Bounds<Pixels>) -> Vec<String> {
        let mut visible = Vec::new();
        let mut nearby = Vec::new();
        for (id, tile) in self.rows.borrow().iter().flatten() {
            if tile.intersects(&viewport) {
                visible.push(id.clone());
            } else if tile.top() < viewport.bottom() + tile.size.height
                && tile.bottom() > viewport.top() - tile.size.height
            {
                nearby.push(id.clone());
            }
        }
        visible.extend(nearby);
        visible
    }

    pub(super) fn after(&self, target: &str, position: Point<Pixels>) -> bool {
        self.rows
            .borrow()
            .iter()
            .flatten()
            .find(|(id, _)| id == target)
            .is_some_and(|(_, rect)| position.x >= rect.center().x)
    }

    fn begin(&mut self, position: Point<Pixels>, initial: BTreeSet<String>) {
        if self
            .rows
            .borrow()
            .iter()
            .flatten()
            .any(|(_, bounds)| bounds.contains(&position))
        {
            return;
        }
        self.rectangle = Some(Rectangle {
            start: position,
            end: position,
            initial,
        });
    }

    fn extend(&mut self, position: Point<Pixels>) -> Option<BTreeSet<String>> {
        let rect = self.rectangle.as_mut()?;
        rect.end = position;
        let bounds = rect.bounds();
        let mut selected = rect.initial.clone();
        selected.extend(
            self.rows
                .borrow()
                .iter()
                .flatten()
                .filter(|(_, tile)| bounds.intersects(tile))
                .map(|(id, _)| id.clone()),
        );
        Some(selected)
    }
}

impl Editor {
    pub(super) fn toggle_selection(&mut self, id: &str, range: bool) {
        if self.read_only() || self.stale {
            return;
        }
        if range && let Some(start) = self.selection.anchor.as_deref() {
            let rows = self.selection.rows.borrow();
            let items = rows
                .iter()
                .flatten()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>();
            if let (Some(from), Some(to)) = (
                items.iter().position(|&s| s == start),
                items.iter().position(|&s| s == id),
            ) {
                self.selected.extend(
                    items[from.min(to)..=from.max(to)]
                        .iter()
                        .copied()
                        .map(str::to_owned),
                );
                return;
            }
        }
        self.selection.anchor = Some(id.to_owned());
        if !self.selected.remove(id) {
            self.selected.insert(id.to_owned());
        }
    }

    /// Existing entries follow the draft order. Newly enabled custom chefs
    /// precede native ones, as in the disabled section.
    pub(super) fn ordered_chefs(&self) -> Vec<(&Value, Option<usize>)> {
        let mut positions = HashMap::with_capacity(self.draft.entries.len());
        for (index, entry) in self.draft.entries.iter().enumerate() {
            positions.entry(entry.id()).or_insert(index);
        }
        let mut items = list(&self.snapshot["chefs"])
            .iter()
            .map(|item| (item, positions.get(text(&item["id"])).copied()))
            .collect::<Vec<_>>();
        items.sort_by_key(|(item, pos)| {
            (pos.unwrap_or(usize::MAX), item["source_kind"] != "custom")
        });
        items
    }
}

impl Manager {
    pub(super) fn chef_selection_area(&self, grid: Div, cx: &Cx) -> Div {
        if self.chef.read_only() || self.chef.stale || self.chef_busy() {
            return grid;
        }
        let accent = self.palette().accent;
        grid.relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ui, e: &MouseDownEvent, _, _| {
                    let initial =
                        if e.modifiers.control || e.modifiers.platform || e.modifiers.shift {
                            ui.chef.selected.clone()
                        } else {
                            BTreeSet::new()
                        };
                    ui.chef.selection.begin(e.position, initial);
                }),
            )
            .on_mouse_move(cx.listener(|ui, e: &MouseMoveEvent, _, c| {
                if e.dragging()
                    && let Some(selected) = ui.chef.selection.extend(e.position)
                {
                    ui.chef.selected = selected;
                    c.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|ui, _, _, c| {
                    if let Some(rect) = ui.chef.selection.rectangle.take() {
                        if rect.start == rect.end {
                            ui.chef.selected = rect.initial;
                        }
                        c.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|ui, _, _, c| {
                    if ui.chef.selection.rectangle.take().is_some() {
                        c.notify();
                    }
                }),
            )
            .when_some(
                self.chef
                    .selection
                    .rectangle
                    .as_ref()
                    .map(Rectangle::bounds),
                |area, rectangle| {
                    area.child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                window.paint_quad(fill(rectangle, rgba((accent << 8) | 0x21)));
                                window.paint_quad(outline(
                                    rectangle,
                                    rgb(accent),
                                    BorderStyle::default(),
                                ));
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Selection, point, px, size};
    use std::collections::BTreeSet;

    #[test]
    fn reverse_drag_intersects_both_sections_and_respects_additive_selection() {
        let mut selection = Selection::default();
        let tile = |name: &str, y: f32| {
            (
                name.to_string(),
                Bounds::new(point(px(60.), px(y)), size(px(45.), px(40.))),
            )
        };
        *selection.rows.borrow_mut() =
            [vec![tile("a", 20.)], vec![tile("b", 70.), tile("c", 120.)]];
        selection.begin(point(px(66.), px(80.)), BTreeSet::new());
        assert!(selection.rectangle.is_none());
        selection.begin(point(px(115.), px(103.)), BTreeSet::from(["kept".into()]));
        let selected = selection.extend(point(px(84.), px(36.))).unwrap();
        assert_eq!(
            selected,
            BTreeSet::from(["a".into(), "b".into(), "kept".into()])
        );
        assert!(selection.after("a", point(px(90.), px(40.))));
        assert!(!selection.after("a", point(px(62.), px(40.))));
    }
}
