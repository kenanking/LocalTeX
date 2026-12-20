use gpui::{
    Bounds, HitboxBehavior, Hsla, PathBuilder, Pixels, Rgba, Window, canvas, fill, outline, point,
    prelude::*, px, rgb,
};

use super::theme;

// Two cubics per quadrant of CSS superellipse(1.25), n = 2^1.25. The first
// two handles lie on the straight edge so the curvature starts at zero.
fn contour(path: &mut PathBuilder, bounds: Bounds<Pixels>, radius: Pixels) {
    const MID: f32 = 0.25280755; // 1 - 2^(-1/n)
    let r = radius
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    let x = point(r, px(0.));
    let y = point(px(0.), r);
    path.move_to(bounds.origin + x);
    for (corner, from, to) in [
        (bounds.top_right(), -x, y),
        (bounds.bottom_right(), -y, -x),
        (bounds.bottom_left(), x, -y),
        (bounds.origin, y, x),
    ] {
        path.line_to(corner + from);
        let mid = corner + (from + to) * MID;
        path.cubic_bezier_to(mid, corner + from * 0.855, corner + from * (2. * MID));
        path.cubic_bezier_to(corner + to, corner + to * (2. * MID), corner + to * 0.855);
    }
    path.close();
}

pub(super) fn paint_fill(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    color: gpui::Background,
    window: &mut Window,
) {
    let mut shape = PathBuilder::fill();
    contour(&mut shape, bounds, radius);
    if let Ok(path) = shape.build() {
        window.paint_path(path, color);
    } else {
        window.paint_quad(fill(bounds, color).corner_radii(radius));
    }
}

pub(super) fn paint_border(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    color: Hsla,
    window: &mut Window,
) {
    let mut ring = PathBuilder::fill();
    contour(&mut ring, bounds, radius);
    contour(&mut ring, bounds.inset(px(1.)), radius - px(1.));
    if let Ok(path) = ring.build() {
        window.paint_path(path, color);
    } else {
        window.paint_quad(outline(bounds, color, Default::default()).corner_radii(radius));
    }
}

pub(super) trait ContinuousCorners:
    InteractiveElement + ParentElement + Styled + Sized
{
    // Apply after setting the fill and optional 1px border, before adding content.
    fn continuous(self, radius: Pixels) -> Self {
        self.continuous_hover(radius, None)
    }

    fn continuous_hover(mut self, radius: Pixels, hover: Option<Rgba>) -> Self {
        let bg = self.style().background.take().and_then(|fill| fill.color());
        let border = self.style().border_color.take();
        let mut element = self.rounded(radius);
        if hover.is_some() {
            // Let GPUI invalidate the view on hover transitions.
            element = element.hover(|style| style);
        } else if bg.is_none() && border.is_none() {
            return element;
        }
        element.child(
            canvas(
                move |bounds, window, _| {
                    hover.map(|_| window.insert_hitbox(bounds, HitboxBehavior::Normal))
                },
                move |bounds, hit, window, cx| {
                    let hovered = hit.is_some_and(|h| h.is_hovered(window))
                        && !window.last_input_was_touch()
                        && !cx.has_active_drag();
                    let color = hover.filter(|_| hovered).map(Into::into).or(bg);
                    if let Some(color) = color {
                        paint_fill(bounds, radius, color, window);
                    }
                    if let Some(border) = border.filter(|c| !c.is_transparent()) {
                        paint_border(bounds, radius, border, window);
                    }
                },
            )
            .absolute()
            .inset(if border.is_some() { px(-1.) } else { px(0.) }),
        )
    }

    // GPUI clips overflow to a rectangle. On white work surfaces, finish the
    // frame over edge-to-edge images, table cells and ink after they paint.
    fn continuous_frame(mut self, radius: Pixels) -> Self {
        let border = self.style().border_color.take().unwrap();
        self.rounded(radius).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mut mask = PathBuilder::fill();
                    mask.move_to(bounds.origin);
                    mask.line_to(bounds.top_right());
                    mask.line_to(bounds.bottom_right());
                    mask.line_to(bounds.bottom_left());
                    mask.close();
                    contour(&mut mask, bounds, radius);
                    if let Ok(path) = mask.build() {
                        window.paint_path(path, rgb(theme::BG_RAISED));
                    }
                    paint_border(bounds, radius, border, window);
                },
            )
            .absolute()
            .inset(px(-1.)),
        )
    }
}

impl<T: InteractiveElement + ParentElement + Styled> ContinuousCorners for T {}
