use super::*;

pub(super) const MARGIN: Pixels = px(12.);
const GAP: Pixels = px(14.);

/// Match the original tutorial's bottom, top, right, left preference.
/// Card height comes from this frame's localized text layout.
pub(super) fn place(
    target: Option<Bounds<Pixels>>,
    card: Size<Pixels>,
    viewport: Bounds<Pixels>,
    placement: &str,
) -> Point<Pixels> {
    let x = |cx| cx - card.width / 2.;
    let y = |cy| cy - card.height / 2.;
    let origin = if let Some(r) = target.filter(|_| placement != "center") {
        let spots = [
            (
                "bottom",
                viewport.bottom() - r.bottom(),
                card.height,
                point(x(r.center().x), r.bottom() + GAP),
            ),
            (
                "top",
                r.top() - viewport.top(),
                card.height,
                point(x(r.center().x), r.top() - GAP - card.height),
            ),
            (
                "right",
                viewport.right() - r.right(),
                card.width,
                point(r.right() + GAP, y(r.center().y)),
            ),
            (
                "left",
                r.left() - viewport.left(),
                card.width,
                point(r.left() - GAP - card.width, y(r.center().y)),
            ),
        ];
        let fits = |space: Pixels, extent: Pixels| space >= extent + MARGIN + GAP;
        spots
            .iter()
            .find(|(side, space, extent, _)| *side == placement && fits(*space, *extent))
            .or_else(|| {
                spots
                    .iter()
                    .find(|(_, space, extent, _)| fits(*space, *extent))
            })
            .or_else(|| spots.iter().max_by(|a, b| a.1.cmp(&b.1)))
            .unwrap()
            .3
    } else {
        point(x(viewport.center().x), y(viewport.center().y))
    };
    let area = viewport.inset(MARGIN);
    point(
        origin
            .x
            .round()
            .clamp(area.left(), (area.right() - card.width).max(area.left())),
        origin
            .y
            .round()
            .clamp(area.top(), (area.bottom() - card.height).max(area.top())),
    )
}

pub(super) fn paint_mask(
    viewport: Bounds<Pixels>,
    rect: Option<Bounds<Pixels>>,
    accent: u32,
    w: &mut Window,
) {
    let dim = rgba(0x05070cc4);
    let Some(r) = rect else {
        w.paint_quad(fill(viewport, dim));
        return;
    };
    // Four non-overlapping bands leave the highlighted element at full
    // brightness. The entire viewport still belongs to the interaction shield.
    for (a, b) in [
        (viewport.origin, point(viewport.right(), r.top())),
        (point(viewport.left(), r.bottom()), viewport.bottom_right()),
        (point(viewport.left(), r.top()), r.bottom_left()),
        (r.top_right(), point(viewport.right(), r.bottom())),
    ] {
        if b.x > a.x && b.y > a.y {
            w.paint_quad(fill(Bounds::from_corners(a, b), dim));
        }
    }
    w.paint_quad(
        fill(r.dilate(px(4.)), transparent_black())
            .border_widths(px(4.))
            .border_color(rgba((accent << 8) | 0x38))
            .corner_radii(px(13.)),
    );
    w.paint_quad(
        fill(r, transparent_black())
            .border_widths(px(2.))
            .border_color(rgb(accent))
            .corner_radii(px(9.)),
    );
}

#[cfg(test)]
mod tests {
    use super::{Bounds, place, point, px, size};
    #[test]
    fn sidebar_and_bottom_controls_leave_room_for_the_full_card() {
        let screen = Bounds::new(point(px(0.), px(0.)), size(px(1300.), px(720.)));
        let card = size(px(380.), px(217.));
        let sidebar = Bounds::new(point(px(0.), px(64.)), size(px(180.), px(656.)));
        let pos = place(Some(sidebar), card, screen, "right");
        assert!(pos.x > sidebar.right());
        assert!((pos.y + card.height / 2. - sidebar.center().y).abs() < px(1.));
        let button = Bounds::new(point(px(1210.), px(660.)), size(px(85.), px(36.)));
        let pos = place(Some(button), card, screen, "auto");
        assert!(pos.y + card.height < button.top());
        assert_eq!(pos.x + card.width, screen.right() - px(12.));
    }
}
