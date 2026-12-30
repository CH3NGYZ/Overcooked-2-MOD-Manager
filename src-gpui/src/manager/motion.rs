//! Presentation only: an exiting surface never mounts its old controls.
use super::*;
use gpui_kit::base::{
    InteractiveElementExt as _,
    motion::{Presence, PresenceSample, Transition, TransitionState, transition as tween},
};
use std::time::Duration;

const ENTER: Duration = Duration::from_millis(200);
const EXIT: Duration = Duration::from_millis(130);
const PAGE: Duration = Duration::from_millis(140);
const CONTENT: Duration = Duration::from_millis(140);
const CONTENT_START: f32 = 0.8;
const CONNECTING: Duration = Duration::from_millis(1400);
const FLOAT_ENTER: Duration = Duration::from_millis(100);
const FLOAT_EXIT: Duration = Duration::from_millis(90);
const MODAL_TRAVEL: f32 = 8.;
const DRAWER_TRAVEL: f32 = 14.;
const FLOAT_TRAVEL: f32 = 4.;

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Modal,
    Drawer,
}

impl Surface {
    fn id(self) -> &'static str {
        match self {
            Self::Modal => "manager-modal-motion",
            Self::Drawer => "manager-drawer-motion",
        }
    }

    pub(super) fn sample(self, open: bool, window: &mut Window, cx: &mut App) -> PresenceSample {
        Presence::new(self.id(), open)
            // Keep the same curve in both directions: Presence samples the
            // previous leg with this curve before starting the next one.
            .transition(transition(if open { ENTER } else { EXIT }))
            .sample(window, cx)
    }

    pub(super) fn panel(
        self,
        panel: impl IntoElement + Styled,
        progress: f32,
        size: Option<Rc<Cell<Size<Pixels>>>>,
    ) -> impl IntoElement {
        let remaining = 1. - progress;
        let offset = match self {
            Self::Modal => point(px(0.), px(MODAL_TRAVEL * remaining)),
            Self::Drawer => point(px(DRAWER_TRAVEL * remaining), px(0.)),
        };
        Offset {
            child: panel.opacity(progress).into_any_element(),
            offset,
            size,
        }
    }

    pub(super) fn solid_scrim(self) -> Div {
        div().absolute().inset_0().bg(self.dim_color())
    }

    fn dim_color(self) -> Hsla {
        Hsla::from(rgba(match self {
            Self::Modal => 0x070910a3,
            Self::Drawer => 0x05070c77,
        }))
    }
}

/// Exactly one scrim for drawer, modal or busy state. A handoff starts at
/// the alpha already on screen, not with a second translucent layer.
pub(super) fn scrim(
    target: Option<Surface>,
    owner: Surface,
    window: &mut Window,
    cx: &mut App,
) -> Option<Div> {
    let alpha = tween(
        "manager-scrim",
        target.map_or(0., |surface| surface.dim_color().a),
        transition(if target.is_some() { ENTER } else { EXIT }),
        window,
        cx,
    );
    (alpha > 0.).then(|| {
        div()
            .absolute()
            .inset_0()
            .bg(owner.dim_color().alpha(alpha))
    })
}

pub(super) fn progress(target: f32, id: ElementId, window: &mut Window, cx: &mut App) -> f32 {
    tween(id, target, transition(FLOAT_ENTER), window, cx)
}

pub(super) fn connecting_bar(bar: Div, cx: &App) -> AnyElement {
    const BAND: f32 = 0.32;
    let bar = bar.w(relative(BAND));
    if cx.reduce_motion() {
        bar.left(relative((1. - BAND) / 2.)).into_any_element()
    } else {
        bar.with_animation(
            "download-connecting",
            Animation::new(CONNECTING).repeat(),
            |bar, t| bar.left(relative(t * (1. + BAND) - BAND)),
        )
        .into_any_element()
    }
}

/// Strip every GPUI binding on a presentation copy of a control, preserving
/// its base style. Call only on its leaf/row; child elements opt in separately.
pub(super) fn passive<E: InteractiveElement + Styled>(mut element: E) -> E {
    let style = std::mem::take(element.style());
    *element.interactivity() = Default::default();
    *element.style() = style;
    element
}

/// A retiring scroll surface clips at the same viewport but paints at the
/// last scroll offset without mounting a scroll listener or a drag target.
pub(super) fn frozen_scroll(
    viewport: Div,
    content: impl IntoElement,
    offset: Point<Pixels>,
) -> Div {
    viewport.overflow_hidden().child(Offset {
        child: content.into_any_element(),
        offset,
        size: None,
    })
}

pub(super) fn scroll_body(
    viewport: Div,
    content: Div,
    id: impl Into<ElementId>,
    scroll: &ScrollHandle,
    live: bool,
) -> Div {
    let viewport = viewport.flex().flex_col().relative().overflow_hidden();
    let content = content.flex_shrink_0().w_full().min_h_full();
    if !live {
        return frozen_scroll(viewport, content, scroll.offset());
    }
    let id = id.into();
    let area = div()
        .id(id.clone())
        .flex()
        .flex_col()
        .w_full()
        .min_h_0()
        .overflow_y_scroll()
        .lock_scroll_axis()
        .track_scroll(scroll)
        .child(content);
    viewport
        .child(gpui_kit::base::ScrollBounce::new(
            (id, "bounce"),
            scroll,
            area,
        ))
        .vertical_scrollbar(scroll)
}

fn transition(duration: Duration) -> Transition {
    Transition::new(duration).ease(|t| 1. - (1. - t) * (1. - t))
}

/// A local expansion starts on the button gesture, not when a filtered row
/// happens to mount again. The header, scroll and collapsed state are direct.
#[derive(Clone)]
pub(super) struct BodyReveal(TransitionState<f32>);

impl BodyReveal {
    pub(super) fn start(window: &mut Window, cx: &mut App) -> Self {
        let value = TransitionState::default();
        value.sample(CONTENT_START, transition(CONTENT), window, cx);
        value.sample(1., transition(CONTENT), window, cx);
        Self(value)
    }

    pub(super) fn wrap<E: IntoElement + Styled + 'static>(&self, body: E) -> impl IntoElement {
        RevealBody {
            value: self.clone(),
            body,
        }
    }
}

#[derive(IntoElement)]
struct RevealBody<E: IntoElement + Styled + 'static> {
    value: BodyReveal,
    body: E,
}

impl<E: IntoElement + Styled + 'static> RenderOnce for RevealBody<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.body.opacity(
            self.value
                .0
                .sample(1., transition(CONTENT), window, cx)
                .value,
        )
    }
}

pub(super) fn arrival(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> f32 {
    let id: ElementId = id.into();
    let progress = Presence::new(id, true)
        .transition(transition(CONTENT))
        .sample(window, cx)
        .progress;
    CONTENT_START + (1. - CONTENT_START) * progress
}

pub(super) fn floating(open: bool, window: &mut Window, cx: &mut App) -> PresenceSample {
    Presence::new("manager-menu-motion", open)
        .transition(transition(if open { FLOAT_ENTER } else { FLOAT_EXIT }))
        .sample(window, cx)
}

pub(super) fn floating_panel(
    panel: impl IntoElement + Styled,
    progress: f32,
    upwards: bool,
) -> impl IntoElement {
    let direction = if upwards { 1. } else { -1. };
    Offset {
        child: panel.opacity(progress).into_any_element(),
        offset: point(px(0.), px(direction * FLOAT_TRAVEL * (1. - progress))),
        size: None,
    }
}

/// A lighter, local handoff when a visible surface changes semantic stages.
/// The first mount belongs to the surface entrance; data refreshes in the
/// same stage are not new transitions.
pub(super) fn content_opacity<K: Clone + PartialEq + 'static>(
    id: &'static str,
    key: K,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let state = window.use_keyed_state((ElementId::from(id), "stage"), cx, |_, _| {
        (key.clone(), 0usize)
    });
    if state.read(cx).0 != key {
        state.update(cx, |(last, generation), _| {
            *last = key;
            *generation = generation.wrapping_add(1);
        });
    }
    let generation = state.read(cx).1;
    if generation == 0 {
        return 1.;
    }
    arrival((id, generation), window, cx)
}

pub(super) fn page_opacity(generation: u64, window: &mut Window, cx: &mut App) -> f32 {
    if generation == 0 {
        return 1.;
    }
    Presence::new(
        ElementId::NamedChild(
            Arc::new("manager-page-motion".into()),
            generation.to_string().into(),
        ),
        true,
    )
    .transition(transition(PAGE))
    .sample(window, cx)
    .progress
}

/// Apply presentation travel after layout. GPUI resolves hitboxes, clipping,
/// accessibility bounds and paint origin from the same translated bounds.
struct Offset {
    child: AnyElement,
    offset: Point<Pixels>,
    size: Option<Rc<Cell<Size<Pixels>>>>,
}

impl Element for Offset {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(size) = &self.size {
            size.set(bounds.size);
        }
        window.with_element_offset(self.offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
