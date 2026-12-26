//! Tutorial markers are only active in the isolated example. Measure them
//! during prepaint so the ring, scroll position and card use the same frame.
use super::*;
use std::time::{Duration, Instant};

mod geometry;
mod view;

#[derive(Clone)]
pub(super) struct Target {
    pub id: &'static str,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub menu_anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Target {
    pub fn new(id: &'static str) -> Self {
        Self {
            id,
            bounds: Rc::default(),
            menu_anchor: Rc::default(),
        }
    }

    pub fn reset(&self) {
        self.bounds.set(None);
    }
}

pub(super) trait TutorialTarget: ParentElement + Styled + Sized {
    // The demo opens the "more" menu without clicking it. Let the actual
    // menu button anchor it, even after a resize or a scroll.
    fn tutorial_menu_button(self, ui: &Manager) -> Self {
        let Some(target) = ui
            .onboarding
            .target
            .as_ref()
            .filter(|t| t.id == "diychef-more")
        else {
            return self;
        };
        let anchor = target.menu_anchor.clone();
        let scroll = ui.page_scroll.clone();
        self.child(
            canvas(
                move |bounds, w, _| {
                    reveal(&scroll, bounds, w);
                    if anchor.replace(Some(bounds)) != Some(bounds) {
                        w.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    fn tutorial_target(self, ui: &Manager, id: &str) -> Self {
        let Some(target) = ui
            .onboarding
            .target
            .as_ref()
            .filter(|target| target.id == id)
        else {
            return self;
        };
        let target = target.clone();
        let scroll = ui.page_scroll.clone();
        self.relative().child(
            canvas(
                move |bounds, w, _| {
                    if target.bounds.get().is_some() {
                        return;
                    }
                    let overlay = matches!(
                        target.id,
                        "mods-online-detail" | "diychef-hats" | "diychef-more"
                    ) || target.id.starts_with("mods-detail-");
                    if !overlay
                        && !target.id.starts_with("sidebar")
                        && !target.id.starts_with("titlebar-")
                    {
                        reveal(&scroll, bounds, w);
                    }
                    let visible = bounds.intersect(&w.content_mask().bounds);
                    if visible.size.width > px(0.) && visible.size.height > px(0.) {
                        target.bounds.set(Some(visible));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}
impl<E: ParentElement + Styled> TutorialTarget for E {}

fn reveal(scroll: &ScrollHandle, bounds: Bounds<Pixels>, w: &mut Window) {
    let viewport = scroll.bounds();
    let margin = px(14.);
    if viewport.size.height < margin * 2. || scroll.max_offset().y <= px(0.) {
        return;
    }
    let offset = scroll.offset();
    let delta = if bounds.size.height > viewport.size.height - margin * 2.
        || bounds.top() < viewport.top() + margin
    {
        viewport.top() + margin - bounds.top()
    } else if bounds.bottom() > viewport.bottom() - margin {
        viewport.bottom() - margin - bounds.bottom()
    } else {
        return;
    };
    let next = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
    if (next - offset.y).abs() > px(0.5) {
        scroll.set_offset(point(offset.x, next));
        w.request_animation_frame();
    }
}

pub(super) struct Guide {
    pub target: Target,
    pub index: usize,
    pub count: usize,
    step: &'static Value,
    pub(super) focus: FocusHandle,
    previous: Option<FocusHandle>,
    wheel: Wheel,
}

impl Guide {
    pub(super) fn restore_focus(&self, w: &mut Window, c: &mut Cx) {
        if self.focus.contains_focused(w, c) {
            if let Some(previous) = &self.previous {
                w.focus(previous, c);
            } else {
                w.blur(c);
            }
        }
    }
}

#[derive(Default)]
struct Wheel {
    last: Option<Instant>,
    locked_until: Option<Instant>,
    distance: f32,
}

impl Wheel {
    fn step(&mut self, delta: f32, now: Instant) -> Option<bool> {
        if delta == 0. || self.locked_until.is_some_and(|deadline| now < deadline) {
            return None;
        }
        if self
            .last
            .is_none_or(|last| now.duration_since(last) > Duration::from_millis(200))
            || self.distance.signum() != delta.signum()
        {
            self.distance = 0.;
        }
        self.last = Some(now);
        self.distance += delta;
        if self.distance.abs() < 45. {
            return None;
        }
        self.distance = 0.;
        self.locked_until = Some(now + Duration::from_millis(260));
        Some(delta < 0.)
    }
}

impl Manager {
    pub(super) fn guide_step(
        &mut self,
        step: &'static Value,
        index: usize,
        count: usize,
        w: &mut Window,
        c: &mut Cx,
    ) {
        let target = Target::new(text(&step["id"]));
        let guide = self.onboarding.guide.get_or_insert_with(|| Guide {
            index,
            count,
            step,
            target: target.clone(),
            focus: c.focus_handle(),
            previous: w.focused(c),
            wheel: Wheel::default(),
        });
        guide.index = index;
        guide.count = count;
        guide.step = step;
        guide.target = target;
        w.focus(&guide.focus, c);
    }

    fn follow_guide(&mut self, forward: bool, w: &mut Window, c: &mut Cx) {
        let Some(guide) = &self.onboarding.guide else {
            return;
        };
        if !forward && guide.index == 0 {
            return;
        }
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let action = if forward {
            dialog.actions.last()
        } else {
            dialog.actions.first()
        };
        if let Some((_, run)) = action {
            run(self, w, c);
        }
        c.notify();
    }

    fn tutorial_key(&mut self, event: &KeyDownEvent, w: &mut Window, c: &mut Cx) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "right" | "down" | "enter" | "space" => self.follow_guide(true, w, c),
            "left" | "up" => self.follow_guide(false, w, c),
            _ => return,
        }
        c.stop_propagation();
    }

    fn tutorial_scroll(&mut self, event: &ScrollEvent, w: &mut Window, c: &mut Cx) {
        c.stop_propagation();
        let delta = event.delta.pixel_delta(px(16.));
        let pixels = if delta.y.abs() >= delta.x.abs() {
            delta.y
        } else {
            delta.x
        };
        if let Some(guide) = &mut self.onboarding.guide
            && let Some(forward) = guide.wheel.step(f32::from(pixels), Instant::now())
        {
            self.follow_guide(forward, w, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Wheel};

    #[test]
    fn wheel_coalesces_trackpad_motion_and_ignores_inertia() {
        let mut wheel = Wheel::default();
        let now = Instant::now();
        assert_eq!(wheel.step(-25., now), None);
        assert_eq!(wheel.step(35., now), None);
        assert_eq!(wheel.step(-25., now), None);
        assert_eq!(wheel.step(-21., now), Some(true));
        assert_eq!(wheel.step(-70., now + Duration::from_millis(210)), None);
        assert_eq!(
            wheel.step(46., now + Duration::from_millis(300)),
            Some(false)
        );
    }
}
