//! Overlay indicators for GPUI scroll handles.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, EntityId, Hitbox, HitboxBehavior,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba, ScrollHandle,
    SharedString, Task, TouchDragEvent, TouchPhase, Window, bounds, canvas, div, fill, point,
    prelude::*, px, rgb, size,
};

use super::theme;

const END: f32 = 3.;
const HOLD: Duration = Duration::from_millis(800);
const TABLE_HINT: Duration = Duration::from_millis(1200);
const FADE: f32 = 0.2;
const PAGE: f32 = 0.26;
const H_GUTTER: f32 = 8.;

#[derive(Default)]
struct Preferences {
    #[cfg(target_os = "linux")]
    refresh: Option<Task<()>>,
    auto_hide: bool,
    reduced_motion: bool,
    contrast: Option<(Rgba, Rgba)>,
}

impl gpui::Global for Preferences {}

pub(super) fn reduced_motion(cx: &App) -> bool {
    cx.global::<Preferences>().reduced_motion || cx.reduce_motion()
}

impl Preferences {
    fn hide_at_rest(&self, touch: bool) -> bool {
        self.contrast.is_none() && (touch || self.auto_hide)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn refresh_preferences(cx: &mut App) {
    // GPUI 0.3 reports "always" on X11. Coalesce resize events before querying XSETTINGS.
    let initial = !cx.has_global::<Preferences>();
    let refresh = cx.spawn(async move |cx| {
        if !initial {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
        let setting = cx
            .background_spawn(async { crate::desktop::overlay_scrolling() })
            .await;
        cx.update(|cx| {
            let auto_hide = setting
                .ok()
                .flatten()
                .unwrap_or_else(|| cx.should_auto_hide_scrollbars());
            if cx.global::<Preferences>().auto_hide != auto_hide {
                cx.global_mut::<Preferences>().auto_hide = auto_hide;
                cx.refresh_windows();
            }
        });
    });
    cx.default_global::<Preferences>().refresh = Some(refresh);
}

#[cfg(not(target_os = "linux"))]
pub(super) fn refresh_preferences(cx: &mut App) {
    #[cfg(target_os = "windows")]
    let (reduced_motion, contrast) = windows_preferences();
    #[cfg(not(target_os = "windows"))]
    let (reduced_motion, contrast) = (false, None);
    cx.set_global(Preferences {
        auto_hide: cx.should_auto_hide_scrollbars(),
        reduced_motion,
        contrast,
    });
}

#[cfg(target_os = "windows")]
fn windows_preferences() -> (bool, Option<(Rgba, Rgba)>) {
    use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor};
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
    };
    let mut animations = 1i32;
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: SPI writes a BOOL and a sized HIGHCONTRASTW into live stack storage.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut animations).cast()),
            Default::default(),
        );
        let _ = SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            Default::default(),
        );
        let colors = contrast.dwFlags.contains(HCF_HIGHCONTRASTON).then(|| {
            let color = |index| rgb(GetSysColor(index).swap_bytes() >> 8);
            (color(COLOR_WINDOWTEXT), color(COLOR_WINDOW))
        });
        (animations == 0, colors)
    }
}

#[derive(Clone, Copy)]
pub enum Bar {
    Right(f32),
    Formula,
    Table,
    Film,
}

impl Bar {
    fn axis(self, p: Point<Pixels>) -> f32 {
        if matches!(self, Self::Right(_)) {
            p.y.into()
        } else {
            p.x.into()
        }
    }

    fn lane(self, pane: Bounds<Pixels>, clip: Bounds<Pixels>) -> (Bounds<Pixels>, bool) {
        if let Self::Right(width) = self {
            return (
                bounds(
                    point(pane.right() - px(width), pane.top()),
                    size(px(width), pane.size.height),
                ),
                false,
            );
        }
        let bottom = if matches!(self, Self::Table) {
            pane.bottom().min(clip.bottom() - px(2.))
        } else {
            pane.bottom()
        };
        let stuck = bottom < pane.bottom();
        let depth = if stuck {
            (f32::from(clip.size.height) * 0.25).clamp(8., 16.)
        } else if matches!(self, Self::Film) {
            6.
        } else {
            H_GUTTER
        };
        let top = (bottom - px(depth)).max(pane.top());
        (
            bounds(
                point(pane.left(), top),
                size(pane.size.width, (bottom - top).max(px(0.))),
            ),
            stuck,
        )
    }

    fn rect(self, lane: Bounds<Pixels>, start: f32, length: f32, width: f32) -> Bounds<Pixels> {
        let vertical = matches!(self, Self::Right(_));
        let depth = f32::from(if vertical {
            lane.size.width
        } else {
            lane.size.height
        });
        let width = width.min(depth);
        let inset = ((depth - width) * 0.5).min(3.);
        if vertical {
            bounds(
                point(lane.right() - px(inset + width), lane.top() + px(start)),
                size(px(width), px(length)),
            )
        } else {
            bounds(
                point(lane.left() + px(start), lane.bottom() - px(inset + width)),
                size(px(length), px(width)),
            )
        }
    }
}

#[derive(Clone, Default)]
pub struct ScrollArea {
    pub handle: ScrollHandle,
    state: Rc<RefCell<BarState>>,
}

#[derive(Default)]
struct BarState {
    drag: Option<(f32, f32)>,
    page: Option<Page>,
    last_offset: f32,
    last_frame: Option<Instant>,
    length: f32,
    hover: f32,
    active: bool,
    table_hint_shown: bool,
    hide_at: Option<Instant>,
    wake: Option<Task<()>>,
}

struct Page {
    start: Instant,
    from: f32,
    to: f32,
    expected: f32,
}

#[derive(Clone, Copy)]
struct Thumb {
    view: f32,
    max: f32,
    offset: f32,
    length: f32,
}

impl Thumb {
    fn travel(self) -> f32 {
        self.view - END * 2. - self.length
    }

    fn start(self) -> f32 {
        END + (self.offset / self.max).clamp(0., 1.) * self.travel()
    }

    fn page_to(self, at: f32) -> f32 {
        let direction = if at < self.start() { -1. } else { 1. };
        (self.offset + direction * self.view * 0.9).clamp(0., self.max)
    }
}

fn thumb_length(view: f32, max: f32) -> f32 {
    let track = (view - END * 2.).max(0.);
    // In a stacked editor the entire preview track can be shorter than 32px.
    (track * view / (view + max)).max(32.).min(track * 0.4)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if (value - target).abs() <= step {
        target
    } else {
        value + (target - value).signum() * step
    }
}

fn opacity(hide_at: Option<Instant>, now: Instant, reduced: bool) -> f32 {
    match hide_at {
        Some(at) if now < at => 1.,
        Some(at) if !reduced => (1. - (now - at).as_secs_f32() / FADE).max(0.),
        _ => 0.,
    }
}

impl BarState {
    fn hold_for(&self, bar: Bar, offset: f32) -> Option<Duration> {
        if matches!(bar, Bar::Table) && !self.table_hint_shown {
            Some(TABLE_HINT)
        } else if offset != self.last_offset || self.active {
            Some(HOLD)
        } else {
            None
        }
    }

    fn sticky_hidden(&self, offset: f32, now: Instant, reduced: bool) -> bool {
        self.drag.is_none()
            && self.hold_for(Bar::Table, offset).is_none()
            && opacity(self.hide_at, now, reduced) == 0.
    }

    fn animate(&mut self, view: f32, max: f32, now: Instant, reduced: bool) -> bool {
        let dt = self
            .last_frame
            .replace(now)
            .map_or(0., |last| (now - last).as_secs_f32().min(0.04));

        let target = thumb_length(view, max);
        let track = view - END * 2.;
        if reduced || self.length == 0. || (target - self.length).abs() < 0.1 {
            self.length = target;
        } else {
            self.length += (target - self.length) * (1. - (-14. * dt).exp());
            self.length = self.length.min(track * 0.4);
        }
        let emphasis = if self.active { 1. } else { 0. };
        self.hover = if reduced {
            emphasis
        } else {
            approach(self.hover, emphasis, dt / 0.15)
        };

        self.hover != emphasis || self.length != target
    }
}

impl ScrollArea {
    pub fn with_handle(handle: ScrollHandle) -> Self {
        Self {
            handle,
            ..Self::default()
        }
    }

    pub fn reset(&self) {
        self.handle.set_offset(Point::default());
        *self.state.borrow_mut() = BarState::default();
    }

    pub fn dragging(&self) -> bool {
        self.state.borrow().drag.is_some()
    }

    fn set_offset(&self, bar: Bar, offset: f32) {
        let mut p = self.handle.offset();
        if matches!(bar, Bar::Right(_)) {
            p.y = px(-offset);
        } else {
            p.x = px(-offset);
        }
        self.handle.set_offset(p);
    }

    // The sibling scroller has already measured and clamped its handle this frame.
    pub fn overlay(&self, bar: Bar) -> impl IntoElement + use<> {
        let area = self.clone();
        canvas(
            move |_, window, cx| {
                let pane = area.handle.bounds();
                let clip = window.content_mask().bounds;
                let max = bar.axis(area.handle.max_offset());
                let view = bar.axis(pane.size.into());
                let offset = -bar.axis(area.handle.offset());
                let (lane, stuck) = bar.lane(pane, clip);
                if max <= 0.
                    || view <= END * 2.
                    || !lane.intersects(&clip)
                    || lane.size.height <= px(0.)
                {
                    let mut s = area.state.borrow_mut();
                    let shown = s.table_hint_shown;
                    *s = BarState::default();
                    if shown {
                        s.table_hint_shown = true;
                        s.last_offset = offset;
                    }
                    return None;
                }
                let now = Instant::now();
                let prefs = cx.global::<Preferences>();
                let auto_hide = prefs.hide_at_rest(window.last_input_was_touch());
                let reduced = reduced_motion(cx);
                let hit = if stuck
                    && auto_hide
                    && area.state.borrow().sticky_hidden(offset, now, reduced)
                {
                    // A hidden sticky track sits over selectable cells. Only watch the edge
                    // for pointer motion, leaving clicks and selection drags to the text.
                    let mut edge = lane;
                    edge.size.height = lane.size.height.min(px(6.));
                    edge.origin.y = lane.bottom() - edge.size.height;
                    window.insert_hitbox(edge, HitboxBehavior::Normal)
                } else {
                    window.insert_hitbox(lane, HitboxBehavior::BlockMouseExceptScroll)
                };
                Some((area, hit, view, max, stuck, now, auto_hide, reduced))
            },
            move |_, frame, window, cx| {
                let Some((area, hit, view, max, stuck, now, auto_hide, reduced)) = frame else {
                    return;
                };
                if hit.behavior == HitboxBehavior::Normal {
                    let view_id = window.current_view();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture
                            && !ev.dragging()
                            && window.is_window_active()
                            && window.is_window_hovered()
                            && hit.is_hovered(window)
                        {
                            area.state.borrow_mut().active = true;
                            cx.notify(view_id);
                        }
                    });
                    return;
                }
                let hovered = window.is_window_active()
                    && window.is_window_hovered()
                    && !window.last_input_was_touch()
                    && hit.is_hovered(window);
                let mut s = area.state.borrow_mut();
                if !window.is_window_active() {
                    s.drag = None;
                    s.page = None;
                }
                let active = hovered || s.drag.is_some();
                let offset = -bar.axis(area.handle.offset());
                let track = view - END * 2.;
                if let Some(page) = &mut s.page {
                    if (offset - page.expected).abs() > 0.1 {
                        s.page = None;
                    } else {
                        let t = if reduced {
                            1.
                        } else {
                            ((now - page.start).as_secs_f32() / PAGE).min(1.)
                        };
                        page.expected =
                            (page.from + (page.to - page.from) * (1. - (1. - t).powi(3))).min(max);
                        area.set_offset(bar, page.expected);
                        if t >= 1. {
                            s.page = None;
                        }
                        window.request_animation_frame();
                    }
                }

                let alpha = if !auto_hide || active {
                    s.wake = None;
                    s.hide_at = None;
                    1.
                } else {
                    if let Some(hold) = s.hold_for(bar, offset) {
                        s.hide_at = Some(now + hold);
                        let view_id = window.current_view();
                        s.wake = Some(cx.spawn(async move |cx| {
                            cx.background_executor().timer(hold).await;
                            cx.update(|cx| cx.notify(view_id));
                        }));
                    }
                    opacity(s.hide_at, now, reduced)
                };
                s.table_hint_shown |= matches!(bar, Bar::Table);
                s.active = active;
                s.last_offset = offset;
                let animating = s.animate(view, max, now, reduced);
                if alpha > 0. && (animating || alpha < 1.) {
                    window.request_animation_frame();
                }

                let metrics = Thumb {
                    view,
                    max,
                    offset,
                    length: s.length,
                };
                let lane = hit.bounds;
                if alpha > 0. {
                    let contrast = cx.global::<Preferences>().contrast;
                    let ink = if matches!(bar, Bar::Film) {
                        theme::ON_ACCENT
                    } else {
                        theme::INK
                    };
                    let mut thumb = rgb(ink);
                    let mut rail = thumb;
                    let base = if auto_hide { 0.30 } else { 0.40 };
                    thumb.a = alpha
                        * if s.drag.is_some() {
                            0.6
                        } else {
                            base + (0.5 - base) * s.hover
                        };
                    rail.a = alpha * 0.06 * s.hover;
                    let mut width = 4. + 4. * s.hover;
                    if let Some((fg, bg)) = contrast {
                        thumb = fg;
                        rail = bg;
                        width = 8.;
                    }
                    if rail.a > 0. {
                        window.paint_quad(
                            fill(bar.rect(lane, END, track, 8.), rail).corner_radii(px(4.)),
                        );
                    }
                    let rect = bar.rect(lane, metrics.start(), s.length, width);
                    if stuck && !active && contrast.is_none() {
                        let mut ring = rgb(theme::BG_RAISED);
                        ring.a = alpha;
                        window.paint_quad(fill(rect.dilate(px(2.)), ring).corner_radii(px(6.)));
                        thumb = rgb(0xd6d6d6);
                        thumb.a = alpha;
                    }
                    window.paint_quad(fill(rect, thumb).corner_radii(px(width / 2.)));
                }
                drop(s);
                area.bind_input(bar, hit, metrics, reduced, alpha > 0., window);
            },
        )
        .absolute()
        .inset_0()
    }

    fn drag_to(&self, bar: Bar, position: Point<Pixels>, max: f32, travel: f32) {
        if let Some((start, offset)) = self.state.borrow().drag
            && travel > 0.
        {
            let delta = (bar.axis(position) - start) * max / travel;
            self.set_offset(bar, (offset + delta).clamp(0., max));
        }
    }

    fn bind_input(
        &self,
        bar: Bar,
        hit: Hitbox,
        metrics: Thumb,
        reduced: bool,
        visible: bool,
        window: &mut Window,
    ) {
        let Thumb {
            max,
            offset,
            length,
            ..
        } = metrics;
        let travel = metrics.travel();
        let pos = metrics.start();
        let lane = hit.bounds;
        let hovered = hit.is_hovered(window);
        window.set_cursor_style(CursorStyle::PointingHand, &hit);
        let view_id = window.current_view();
        let origin = bar.axis(lane.origin);
        let area_down = self.clone();
        let hit_id = hit.id;
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || ev.button != MouseButton::Left
                || window.last_input_was_touch()
                || !hit_id.is_hovered(window)
            {
                return;
            }
            let mouse = bar.axis(ev.position);
            let at = mouse - origin;
            let mut s = area_down.state.borrow_mut();
            s.page = None;
            if (pos..=pos + length).contains(&at) && travel > 0. {
                s.drag = Some((mouse, offset));
            } else {
                let to = metrics.page_to(at);
                if reduced {
                    area_down.set_offset(bar, to);
                } else {
                    s.page = Some(Page {
                        start: Instant::now(),
                        from: offset,
                        to,
                        expected: offset,
                    });
                }
            }
            cx.notify(view_id);
            cx.stop_propagation();
        });
        if visible && travel > 0. {
            let thumb = bar.rect(lane, pos, length, 8.);
            let touch_area = self.clone();
            let touch_hit = hit.clone();
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                match ev.phase {
                    TouchPhase::Started => {
                        let p = ev.start_position;
                        if !thumb.dilate(px(8.)).contains(&p)
                            || !touch_hit
                                .is_hovered_at(p.clamp(&lane.origin, &lane.bottom_right()), window)
                        {
                            return;
                        }
                        let mut state = touch_area.state.borrow_mut();
                        state.page = None;
                        state.drag = Some((bar.axis(p), offset));
                        window.prevent_default();
                    }
                    _ if !touch_area.dragging() => return,
                    TouchPhase::Moved => touch_area.drag_to(bar, ev.position, max, travel),
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        touch_area.state.borrow_mut().drag = None
                    }
                }
                cx.notify(view_id);
                cx.stop_propagation();
            });
        }

        let area = self.clone();
        let state = self.state.clone();
        attach_capture_mouse(
            window,
            move |ev, window, cx| {
                if area.dragging() {
                    if ev.dragging() {
                        area.drag_to(bar, ev.position, max, travel);
                    } else {
                        area.state.borrow_mut().drag = None;
                    }
                    cx.notify(view_id);
                } else if hovered != hit.is_hovered(window) {
                    cx.notify(view_id);
                }
            },
            move |ev, cx| {
                if ev.button == MouseButton::Left && state.borrow_mut().drag.take().is_some() {
                    cx.notify(view_id);
                }
            },
        );
    }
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

/// Parent-width horizontal scroller. The inner child must have an explicit
/// `content_w` or GPUI will not create a scroll region. Uses `overflow_x_hidden`
/// (not `overflow_x_scroll`) so a vertical wheel is not remapped onto X —
/// GPUI's default `overflow_x_scroll` maps `delta.y → delta.x`.
pub fn h_scroll_pane(
    id: String,
    area: ScrollArea,
    bar: Bar,
    view: EntityId,
    content_size: (f32, f32),
    center: bool,
    content: impl IntoElement,
) -> AnyElement {
    let (content_w, content_h) = content_size;
    let handle = &area.handle;
    let scroll_id = SharedString::from(format!("{id}-h"));
    let inner_id = SharedString::from(format!("{id}-inner"));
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
        .id(scroll_id)
        .w_full()
        .min_w_0()
        .overflow_x_hidden()
        .pb(px(H_GUTTER))
        .track_scroll(handle)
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

    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(scroller)
        .child(area.overlay(bar))
        .into_any()
}

/// Center only when the pane is measured and the content fits. Unmeasured
/// (`view_w == 0`) must not center: that clips a wide formula on the first frame.
pub fn hscroll_should_center(content_w: f32, view_w: f32) -> bool {
    view_w > 1.0 && content_w <= view_w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_length_respects_floor_cap_and_short_tracks() {
        assert_eq!(thumb_length(31., 300.), 10.);
        assert_eq!(thumb_length(46., 300.), 16.);
        assert_eq!(thumb_length(106., 500.), 32.);
        assert_eq!(thumb_length(106., 1.), 40.);
        assert_eq!(thumb_length(206., 618.), 50.);
    }

    #[test]
    fn dragging_and_paging_use_the_capped_thumb_travel() {
        let thumb = Thumb {
            view: 206.,
            max: 100.,
            offset: 50.,
            length: thumb_length(206., 100.),
        };
        assert_eq!(thumb.start(), 63.);
        assert_eq!(thumb.page_to(20.), 0.);
        assert_eq!(thumb.page_to(180.), 100.);
        assert_eq!(Thumb { max: 500., ..thumb }.page_to(180.), 235.4);

        let area = ScrollArea::default();
        area.state.borrow_mut().drag = Some((70., 50.));
        area.drag_to(
            Bar::Right(16.),
            point(px(0.), px(100.)),
            thumb.max,
            thumb.travel(),
        );
        assert_eq!(area.handle.offset().y, px(-75.));
        area.drag_to(
            Bar::Table,
            point(px(180.), px(0.)),
            thumb.max,
            thumb.travel(),
        );
        assert_eq!(area.handle.offset(), point(px(-100.), px(-75.)));
    }

    #[test]
    fn contrast_keeps_the_bar_visible_and_touch_suppresses_idle_bars() {
        let mut prefs = Preferences::default();
        assert!(!prefs.hide_at_rest(false));
        assert!(prefs.hide_at_rest(true));
        prefs.auto_hide = true;
        assert!(prefs.hide_at_rest(false));
        prefs.contrast = Some((rgb(0xffffff), rgb(0)));
        assert!(!prefs.hide_at_rest(false));
        assert!(!prefs.hide_at_rest(true));
    }

    #[test]
    fn length_eases_on_content_changes_and_reduced_motion_snaps() {
        let now = Instant::now();
        let mut state = BarState::default();
        assert!(!state.animate(206., 100., now, false));
        assert_eq!(state.length, 80.);
        state.active = true;
        let next = now + Duration::from_millis(16);
        assert!(state.animate(206., 618., next, false));
        assert!((50.0..80.).contains(&state.length));
        assert!((0.0..1.).contains(&state.hover));
        assert!(!state.animate(206., 618., next, true));
        assert_eq!(state.length, 50.);
        assert_eq!(state.hover, 1.);
    }

    #[test]
    fn auto_hide_waits_then_fades_unless_motion_is_reduced() {
        let now = Instant::now();
        assert_eq!(opacity(None, now, false), 0.);
        assert_eq!(opacity(Some(now + HOLD), now, false), 1.);
        assert_eq!(
            opacity(Some(now), now + Duration::from_millis(100), false),
            0.5
        );
        assert_eq!(
            opacity(Some(now), now + Duration::from_millis(200), false),
            0.
        );
        assert_eq!(opacity(Some(now), now, true), 0.);
    }

    #[test]
    fn only_wide_tables_get_a_first_view_hint() {
        let mut state = BarState::default();
        assert_eq!(state.hold_for(Bar::Right(16.), 0.), None);
        assert_eq!(state.hold_for(Bar::Formula, 0.), None);
        assert_eq!(state.hold_for(Bar::Film, 0.), None);
        assert_eq!(state.hold_for(Bar::Table, 0.), Some(TABLE_HINT));
        state.table_hint_shown = true;
        assert_eq!(state.hold_for(Bar::Table, 0.), None);
        assert_eq!(state.hold_for(Bar::Table, 10.), Some(HOLD));
        state.active = true;
        assert_eq!(state.hold_for(Bar::Table, 0.), Some(HOLD));
    }

    #[test]
    fn sticky_track_releases_the_cells_when_the_hint_disappears() {
        let now = Instant::now();
        let mut state = BarState::default();
        assert!(!state.sticky_hidden(0., now, false));
        state.table_hint_shown = true;
        state.hide_at = Some(now);
        assert!(state.sticky_hidden(0., now, true));
        assert!(!state.sticky_hidden(0., now, false));
        let faded = now + Duration::from_millis(200);
        assert!(state.sticky_hidden(0., faded, false));
        assert!(!state.sticky_hidden(20., faded, false));
        state.drag = Some((10., 0.));
        assert!(!state.sticky_hidden(0., faded, false));
    }

    #[test]
    fn only_table_bars_follow_the_preview_bottom() {
        let pane = bounds(point(px(10.), px(-80.)), size(px(300.), px(600.)));
        let clip = bounds(point(px(0.), px(20.)), size(px(330.), px(400.)));
        let (lane, stuck) = Bar::Table.lane(pane, clip);
        assert!(stuck);
        assert_eq!(lane.bottom(), px(418.));
        assert_eq!(lane.left(), pane.left());
        assert_eq!(lane.size.width, pane.size.width);
        assert_eq!(Bar::Formula.lane(pane, clip).0.bottom(), pane.bottom());
        let small = bounds(point(px(10.), px(20.)), size(px(300.), px(100.)));
        let (lane, stuck) = Bar::Table.lane(small, clip);
        assert!(!stuck);
        assert_eq!(lane.bottom(), small.bottom());
    }

    #[test]
    fn hscroll_centers_only_when_content_fits_a_measured_pane() {
        assert!(hscroll_should_center(120.0, 400.0));
        assert!(!hscroll_should_center(800.0, 400.0));
        assert!(!hscroll_should_center(800.0, 0.0));
        assert!(!hscroll_should_center(120.0, 0.0));
    }
}
