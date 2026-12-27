//! Presentation only: an exiting surface never mounts its old controls.
use super::*;
use gpui_kit::base::motion::{Presence, PresenceSample, Transition};
use std::time::Duration;

const ENTER: Duration = Duration::from_millis(200);
const EXIT: Duration = Duration::from_millis(130);
const PAGE: Duration = Duration::from_millis(140);
const MODAL_TRAVEL: f32 = 8.;
const DRAWER_TRAVEL: f32 = 14.;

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

    pub(super) fn backdrop(self, progress: f32) -> Div {
        let color = match self {
            Self::Modal => 0x070910a3,
            Self::Drawer => 0x05070c77,
        };
        div()
            .absolute()
            .inset_0()
            .bg(Hsla::from(rgba(color)).opacity(progress))
    }
}

fn transition(duration: Duration) -> Transition {
    Transition::new(duration).ease(|t| 1. - (1. - t) * (1. - t))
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
