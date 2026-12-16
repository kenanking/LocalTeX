//! Overlay scrollbars and nested horizontal panes for the preview.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Element, EntityId, LayoutId, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, Style, Window, div,
    prelude::*, px,
};

use super::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarTone {
    /// Settings gutter: 12px hit, 6px thumb.
    Default,
    /// Preview formula / page bars: 8px hit, 3px thumb, lighter fill.
    Subtle,
    Active,
    /// Dark gallery filmstrip: 6px hit, 2px thumb, white-on-dark.
    OnDark,
}

/// GPUI `overflow_y_scroll` enables wheel scrolling but does not
/// paint a native thumb. Overlay this on a `relative` parent that
/// `track_scroll`s the same handle. Drag is stored in `drag` and applied
/// from the window `on_mouse_move` (thumbs are too thin to track moves).
pub struct ScrollThumbDrag {
    pub vertical: bool,
    pub start_mouse: f32,
    pub start_offset: f32,
    pub travel: f32,
    pub max: f32,
    pub handle: ScrollHandle,
}

pub fn apply_thumb_drag(drag: &RefCell<Option<ScrollThumbDrag>>, pos: Point<Pixels>) -> bool {
    let Some(d) = drag.borrow().as_ref().map(|d| {
        (
            d.vertical,
            d.start_mouse,
            d.start_offset,
            d.travel,
            d.max,
            d.handle.clone(),
        )
    }) else {
        return false;
    };
    let (vertical, start_mouse, start_offset, travel, max, handle) = d;
    let mouse = if vertical {
        f32::from(pos.y)
    } else {
        f32::from(pos.x)
    };
    let ratio = if travel > 0.5 {
        (mouse - start_mouse) / travel
    } else {
        0.0
    };
    let new_off = clamp_neg(start_offset - ratio * max, max);
    let mut off = handle.offset();
    if vertical {
        off.y = px(new_off);
    } else {
        off.x = px(new_off);
    }
    handle.set_offset(off);
    true
}

pub(crate) fn clamp_neg(offset: f32, max: f32) -> f32 {
    if !offset.is_finite() {
        return 0.0;
    }
    if !max.is_finite() || max <= 0.0 {
        return 0.0;
    }
    offset.clamp(-max, 0.0)
}

/// Capture-phase move/up on the window. GPUI `on_mouse_move` on a thin
/// handle dies once the cursor leaves the hitbox.
pub fn attach_capture_mouse(
    window: &mut Window,
    on_move: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    on_up: impl Fn(&MouseUpEvent, &mut App) + 'static,
) {
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        on_move(event, window, cx);
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        on_up(event, cx);
    });
}

/// Window-level mouse capture so scrollbar thumbs stay draggable after the
/// cursor leaves the 12px hit target. GPUI `on_mouse_move` only fires when
/// that element's hitbox is hovered.
///
/// `view` is captured at render. Do not call `window.current_view()` from
/// these mouse callbacks — the view stack can be empty (`panic = "abort"`).
pub struct ThumbDragCatcher {
    drags: Vec<Rc<RefCell<Option<ScrollThumbDrag>>>>,
    view: EntityId,
}

impl ThumbDragCatcher {
    pub fn new(
        drags: impl IntoIterator<Item = Rc<RefCell<Option<ScrollThumbDrag>>>>,
        view: EntityId,
    ) -> Self {
        Self {
            drags: drags.into_iter().collect(),
            view,
        }
    }
}

impl Element for ThumbDragCatcher {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: gpui::Bounds<Pixels>,
        _state: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: gpui::Bounds<Pixels>,
        _request: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        let drags = self.drags.clone();
        let view = self.view;
        attach_capture_mouse(
            window,
            {
                let drags = drags.clone();
                move |event, _window, cx| {
                    let mut any = false;
                    for drag in &drags {
                        if apply_thumb_drag(drag, event.position) {
                            any = true;
                        }
                    }
                    if any {
                        cx.notify(view);
                    }
                }
            },
            move |event, _cx| {
                if event.button == MouseButton::Left {
                    for drag in &drags {
                        drag.borrow_mut().take();
                    }
                }
            },
        );
    }
}

pub(crate) const OVERLAY_THUMB_GUTTER: f32 = 8.0;

pub(crate) fn overlay_chrome_hovered(hitbox_hovered: bool, pointer_in_pane: bool) -> bool {
    hitbox_hovered || pointer_in_pane
}

pub(crate) fn overlay_pane_bounds(mut bounds: Bounds<Pixels>, axis: ScrollAxis) -> Bounds<Pixels> {
    match axis {
        ScrollAxis::Horizontal => bounds.size.height += px(OVERLAY_THUMB_GUTTER),
        ScrollAxis::Vertical => bounds.size.width += px(OVERLAY_THUMB_GUTTER),
    }
    bounds
}

pub(crate) fn overlay_pointer_in_pane(
    handle: &ScrollHandle,
    axis: ScrollAxis,
    mouse: Point<Pixels>,
) -> bool {
    overlay_pane_bounds(handle.bounds(), axis).contains(&mouse)
}

fn thumb_visible(hovered: bool, drag: &RefCell<Option<ScrollThumbDrag>>, vertical: bool) -> bool {
    hovered
        || drag
            .borrow()
            .as_ref()
            .is_some_and(|d| d.vertical == vertical)
}

fn begin_thumb_drag(
    drag: &Rc<RefCell<Option<ScrollThumbDrag>>>,
    vertical: bool,
    mouse: f32,
    travel: f32,
    max: f32,
    handle: &ScrollHandle,
) {
    let start_offset = if vertical {
        f32::from(handle.offset().y)
    } else {
        f32::from(handle.offset().x)
    };
    *drag.borrow_mut() = Some(ScrollThumbDrag {
        vertical,
        start_mouse: mouse,
        start_offset,
        travel,
        max,
        handle: handle.clone(),
    });
}

pub fn overlay_scrollbar(
    id: impl Into<SharedString>,
    axis: ScrollAxis,
    handle: &ScrollHandle,
    drag: &Rc<RefCell<Option<ScrollThumbDrag>>>,
    visible: bool,
    tone: ScrollbarTone,
) -> AnyElement {
    let vertical = matches!(axis, ScrollAxis::Vertical);
    let max: f32 = if vertical {
        handle.max_offset().y.into()
    } else {
        handle.max_offset().x.into()
    };
    let view: f32 = if vertical {
        handle.bounds().size.height.into()
    } else {
        handle.bounds().size.width.into()
    };
    let offset: f32 = if vertical {
        handle.offset().y.into()
    } else {
        handle.offset().x.into()
    };
    let show = max > 1.0 && view > 1.0 && visible;
    if !show {
        return div().absolute().w(px(0.)).h(px(0.)).into_any();
    }
    let thumb_len = thumb_length(view, max);
    let travel = (view - thumb_len).max(0.0);
    let pos = if max > 0.0 {
        (-offset / max).clamp(0.0, 1.0) * travel
    } else {
        0.0
    };

    let handle = handle.clone();
    let drag = drag.clone();
    let (hit_px, bar_px, inset_px, fill) = match tone {
        ScrollbarTone::Default => (12.0, 6.0, 3.0, theme::scrollbar_thumb()),
        ScrollbarTone::Subtle => (8.0, 3.0, 2.5, theme::scrollbar_thumb_subtle()),
        ScrollbarTone::Active => (8.0, 3.0, 2.5, theme::scrollbar_thumb()),
        ScrollbarTone::OnDark => (6.0, 2.0, 2.0, theme::film_scroll_thumb()),
    };
    let hit = div()
        .id(id.into())
        .absolute()
        .occlude()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, {
            let drag = drag.clone();
            let handle = handle.clone();
            move |ev, _, cx| {
                let mouse = if vertical {
                    f32::from(ev.position.y)
                } else {
                    f32::from(ev.position.x)
                };
                begin_thumb_drag(&drag, vertical, mouse, travel, max, &handle);
                cx.stop_propagation();
            }
        });
    if vertical {
        hit.top(px(pos))
            .right(px(0.))
            .w(px(hit_px))
            .h(px(thumb_len))
            .child(
                div()
                    .ml(px(inset_px))
                    .w(px(bar_px))
                    .h_full()
                    .rounded_full()
                    .bg(fill),
            )
            .into_any()
    } else {
        hit.left(px(pos))
            .bottom(px(0.))
            .h(px(hit_px))
            .w(px(thumb_len))
            .child(
                div()
                    .mt(px(inset_px))
                    .h(px(bar_px))
                    .w_full()
                    .rounded_full()
                    .bg(fill),
            )
            .into_any()
    }
}

/// Plumbing shared by every h_scroll_pane call: the pane's scroll handle plus
/// the window-level drag / hover / notify channels for its overlay scrollbar.
pub struct ScrollChrome<'a> {
    pub handle: &'a ScrollHandle,
    pub drag: &'a Rc<RefCell<Option<ScrollThumbDrag>>>,
    pub hover: &'a Rc<RefCell<HashSet<String>>>,
    pub view: EntityId,
}

/// Parent-width horizontal scroller. The inner child must have an explicit
/// `content_w` or GPUI will not create a scroll region. Uses `overflow_x_hidden`
/// (not `overflow_x_scroll`) so a vertical wheel is not remapped onto X —
/// GPUI's default `overflow_x_scroll` maps `delta.y → delta.x`.
#[allow(clippy::needless_borrow)]
pub fn h_scroll_pane(
    id: impl Into<SharedString>,
    chrome: ScrollChrome<'_>,
    content_w: f32,
    content_h: f32,
    center: bool,
    content: impl IntoElement,
) -> AnyElement {
    let ScrollChrome {
        handle,
        drag,
        hover,
        view,
    } = chrome;
    let id = id.into();
    let pane_key = id.to_string();
    let scroll_id = SharedString::from(format!("{id}-h"));
    let inner_id = SharedString::from(format!("{id}-inner"));
    let thumb_id = SharedString::from(format!("{id}-thumb"));
    let content_w = content_w.max(1.0);
    let content_h = content_h.max(1.0);

    let inner = div()
        .id(inner_id)
        .w(px(content_w))
        .h(px(content_h))
        .flex_none()
        .child(
            div()
                .w(px(content_w))
                .h(px(content_h))
                .flex_none()
                .child(content),
        );

    let scroller = div()
        .on_children_prepainted({
            // Scroll bounds are measured after the thumb has been rendered.
            let handle = handle.clone();
            let max = handle.max_offset().x;
            let width = handle.bounds().size.width;
            move |_, window, _| {
                if handle.max_offset().x != max || handle.bounds().size.width != width {
                    window.request_animation_frame();
                }
            }
        })
        .id(scroll_id)
        .w_full()
        .min_w_0()
        .overflow_x_hidden()
        .track_scroll(&handle)
        .when(center, |d| d.flex().justify_center())
        .on_scroll({
            let handle = handle.clone();
            move |event, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                let dx: f32 = delta.x.into();
                let dy: f32 = delta.y.into();
                let mut pan = dx;
                if pan.abs() < 0.5 && window.modifiers().shift {
                    pan = dy;
                }
                if !pan.is_finite() || pan.abs() < 0.5 {
                    return;
                }
                let max_x: f32 = handle.max_offset().x.into();
                if !max_x.is_finite() || max_x <= 1.0 {
                    return;
                }
                let x: f32 = handle.offset().x.into();
                let mut off = handle.offset();
                off.x = px(clamp_neg(x + pan, max_x));
                handle.set_offset(off);
                cx.stop_propagation();
                cx.notify(view);
            }
        })
        .child(inner);

    let hovered = hover.borrow().contains(&pane_key);
    let chrome_id = SharedString::from(format!("{id}-chrome"));
    div()
        .id(chrome_id)
        .relative()
        .w_full()
        .min_w_0()
        .pb(px(OVERLAY_THUMB_GUTTER))
        .on_hover({
            let hover = hover.clone();
            let pane_key = pane_key.clone();
            let handle = handle.clone();
            move |hovered, window, cx| {
                let mut set = hover.borrow_mut();
                let was = set.contains(&pane_key);
                let next = overlay_chrome_hovered(
                    *hovered,
                    overlay_pointer_in_pane(
                        &handle,
                        ScrollAxis::Horizontal,
                        window.mouse_position(),
                    ),
                );
                if next {
                    set.insert(pane_key.clone());
                } else {
                    set.remove(&pane_key);
                }
                if was != next {
                    cx.notify(view);
                }
            }
        })
        .child(scroller)
        .child(overlay_scrollbar(
            thumb_id,
            ScrollAxis::Horizontal,
            handle,
            drag,
            true,
            if thumb_visible(hovered, drag, false) {
                ScrollbarTone::Active
            } else {
                ScrollbarTone::Subtle
            },
        ))
        .into_any()
}

fn thumb_length(view: f32, max: f32) -> f32 {
    (view * view / (view + max)).max(24.0).min(view)
}

/// Center only when the pane is measured and the content fits. Unmeasured
/// (`view_w == 0`) must not center: that clips a wide formula on the first frame.
pub fn hscroll_should_center(content_w: f32, view_w: f32) -> bool {
    view_w > 1.0 && content_w <= view_w
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{bounds, point, size};

    #[test]
    fn scroll_thumb_never_exceeds_a_shrinking_viewport() {
        assert_eq!(thumb_length(17.142857, 300.), 17.142857);
        assert_eq!(thumb_length(40., 300.), 24.);
        assert_eq!(thumb_length(100., 100.), 50.);
    }

    #[test]
    fn hscroll_centers_only_when_content_fits_a_measured_pane() {
        assert!(hscroll_should_center(120.0, 400.0));
        assert!(!hscroll_should_center(800.0, 400.0));
        assert!(!hscroll_should_center(800.0, 0.0));
        assert!(!hscroll_should_center(120.0, 0.0));
    }

    #[test]
    fn overlay_chrome_stays_hovered_when_an_occluding_thumb_covers_the_pane() {
        assert!(overlay_chrome_hovered(true, false));
        assert!(overlay_chrome_hovered(true, true));
        assert!(overlay_chrome_hovered(false, true));
        assert!(!overlay_chrome_hovered(false, false));
    }

    #[test]
    fn overlay_pane_bounds_include_the_thumb_gutter() {
        let pane = bounds(point(px(10.), px(20.)), size(px(100.), px(40.)));
        let on_h_thumb = point(px(50.), px(64.));
        let on_v_thumb = point(px(114.), px(40.));
        assert!(!pane.contains(&on_h_thumb));
        assert!(!pane.contains(&on_v_thumb));
        assert!(overlay_pane_bounds(pane, ScrollAxis::Horizontal).contains(&on_h_thumb));
        assert!(!overlay_pane_bounds(pane, ScrollAxis::Horizontal).contains(&on_v_thumb));
        assert!(overlay_pane_bounds(pane, ScrollAxis::Vertical).contains(&on_v_thumb));
        assert!(!overlay_pane_bounds(pane, ScrollAxis::Vertical).contains(&on_h_thumb));
        assert!(overlay_pane_bounds(pane, ScrollAxis::Vertical).contains(&point(px(50.), px(30.))));
    }
}
