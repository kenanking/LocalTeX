use std::{cell::Cell, f32::consts::PI, rc::Rc, sync::Arc, time::Instant};

use gpui::{
    Bounds, BoxShadow, ContentMask, Context, Corners, CursorStyle, MouseButton, MouseDownEvent,
    ObjectFit, Pixels, RenderImage, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::*, px, rgb, rgba, size,
};
use uuid::Uuid;

use super::super::main_window::MainWindow;
use super::super::motion;
use super::super::theme;
use super::super::widgets::{IconKind, missing_image_slot};
use super::super::window_drag::{
    SPLITTER_HIT, SplitterAxis, SplitterSpec, WindowDrag, decorate_splitter,
};
use super::chrome::{orig_action_capsule, orig_hud_disc};
use crate::i18n::t;

pub const STRIP_MIN: f32 = 64.0;
pub const STRIP_DEFAULT: f32 = 96.0;
pub const STRIP_AUTO_CAP: f32 = 280.0;
pub const STRIP_MIN_PREVIEW: f32 = 168.0;
const STRIP_PAD_X: f32 = 20.0;
const STRIP_PAD_Y: f32 = 10.0;
const LOUPE_PITCH: f32 = 14.0;

pub struct OrigStrip {
    doc: Option<Uuid>,
    pub(super) fitted: Rc<Cell<gpui::Bounds<gpui::Pixels>>>,
    pub split_hover: bool,
}

impl OrigStrip {
    pub fn new() -> Self {
        Self {
            doc: None,
            fitted: Rc::default(),
            split_hover: false,
        }
    }

    /// `true` when the bound document changed. Caller must cancel `WindowDrag::Strip`.
    pub fn bind_doc(&mut self, id: Option<Uuid>) -> bool {
        if self.doc == id {
            return false;
        }
        self.doc = id;
        true
    }
}

pub(crate) struct OrigStripFrame {
    pub doc_id: Uuid,
    pub full: Option<Arc<RenderImage>>,
    pub copied: bool,
    pub reveal_enabled: bool,
    pub missing: bool,
    pub recognizing: bool,
    pub strip_h: f32,
}

impl MainWindow {
    pub(crate) fn render_orig_strip(
        &self,
        frame: OrigStripFrame,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let OrigStripFrame {
            doc_id,
            full,
            copied,
            reveal_enabled,
            missing,
            recognizing,
            strip_h,
        } = frame;
        let reduced = super::super::scroll::reduced_motion(cx);
        let scan_phase = if recognizing && !reduced {
            let start = window.with_id(doc_id, |window| {
                window.with_global_id("orig-scan-start".into(), |id, window| {
                    window.with_element_state(id, |state: Option<Instant>, _| {
                        let s = state.unwrap_or_else(Instant::now);
                        (s, s)
                    })
                })
            });
            window.request_animation_frame();
            let period = 1.6_f32;
            let phase = (start.elapsed().as_secs_f32() % period) / period;
            if phase < 0.78 {
                let u = phase / 0.78;
                let y_frac = if u < 0.846 {
                    let t = u / 0.846;
                    0.5 - 0.5 * (PI * t).cos()
                } else {
                    1.0 + 0.10 * ((u - 0.846) / 0.154)
                };
                let alpha = if u < 0.10 {
                    u / 0.10
                } else if u < 0.846 {
                    1.0
                } else {
                    (1.0 - (u - 0.846) / 0.154).clamp(0.0, 1.0)
                };
                Some((y_frac, alpha))
            } else {
                None
            }
        } else {
            None
        };
        let card = if missing {
            missing_image_slot(px(720.), px(strip_h), px(0.))
                .id("orig-thumb")
                .size_full()
                .into_any()
        } else {
            let entity = cx.entity();
            let keyboard_focus =
                window.last_input_was_keyboard() && self.strip_focus.contains_focused(window, cx);
            let show_actions =
                keyboard_focus || (self.orig.strip_hover && !window.last_input_was_touch());
            let actions = motion::value(
                "strip-tools",
                f32::from(show_actions),
                if show_actions { motion::QUICK } else { 100. },
                window,
                cx,
            );
            let image_bounds = self.orig_strip.fitted.clone();
            div()
                .id("orig-thumb")
                .size_full()
                .overflow_hidden()
                .bg(rgb(theme::BG_SUNKEN))
                .when(keyboard_focus, |d| {
                    d.border_1().border_color(rgb(theme::ACCENT))
                })
                .when_some(full.clone(), |d, img_data| {
                    d.child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                paint_loupe_dots(bounds, window);
                                let inner_w =
                                    (f32::from(bounds.size.width) - 2. * STRIP_PAD_X).max(1.);
                                let inner_h =
                                    (f32::from(bounds.size.height) - 2. * STRIP_PAD_Y).max(1.);
                                let inner = Bounds::new(
                                    point(
                                        bounds.origin.x + px(STRIP_PAD_X),
                                        bounds.origin.y + px(STRIP_PAD_Y),
                                    ),
                                    size(px(inner_w), px(inner_h)),
                                );
                                let fitted = ObjectFit::Contain.get_bounds(inner, img_data.size(0));
                                image_bounds.set(fitted);
                                let sheet_radius = Corners::all(px(3.));
                                let shadows = if recognizing {
                                    scan_sheet_shadows()
                                } else {
                                    theme::sheet_shadow()
                                };
                                window.paint_drop_shadows(fitted, sheet_radius, &shadows);
                                window.paint_quad(
                                    fill(fitted, rgb(theme::BG_RAISED)).corner_radii(sheet_radius),
                                );
                                window
                                    .paint_image(fitted, fitted, sheet_radius, img_data, 0, false)
                                    .ok();
                                if recognizing
                                    && let Some((y_frac, alpha)) = scan_phase
                                    && alpha > 0.005
                                {
                                    paint_scan_beam(fitted, y_frac, alpha, window);
                                }
                            },
                        )
                        .size_full(),
                    )
                })
                .when(full.is_some(), |d| {
                    d.child(
                        div()
                            .id("orig-hit")
                            .track_focus(&self.strip_focus)
                            .role(gpui::Role::Button)
                            .aria_label(t("orig.open"))
                            .absolute()
                            .inset_0()
                            .occlude()
                            .cursor_pointer()
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if this.orig.strip_hover != *hovered {
                                    this.orig.strip_hover = *hovered;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.zoom_original(doc_id, window, cx);
                            }))
                            .flex()
                            .items_start()
                            .justify_end()
                            .pt(px(8.))
                            .pr(px(8.))
                            .when(show_actions || actions > 0., |d| {
                                d.child(
                                    div()
                                        .id("strip-actions")
                                        .relative()
                                        .top(px(-3. * (1. - actions)))
                                        .opacity(actions)
                                        .h(px(28.))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(orig_action_capsule(
                                            doc_id,
                                            copied,
                                            reveal_enabled,
                                            "strip",
                                            cx,
                                        ))
                                        .child(orig_hud_disc(
                                            "strip-zoom",
                                            IconKind::Corners,
                                            t("orig.open"),
                                            {
                                                let entity = entity.clone();
                                                move |_, window, cx| {
                                                    entity.update(cx, |this, cx| {
                                                        this.zoom_original(doc_id, window, cx);
                                                    });
                                                }
                                            },
                                        )),
                                )
                            }),
                    )
                })
                .into_any()
        };

        div()
            .id("orig-wrap")
            .flex_none()
            .h(px(strip_h))
            .bg(rgb(theme::BG_SUNKEN))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .overflow_hidden()
            .child(card)
    }

    pub(crate) fn render_orig_split(
        &self,
        strip_h: f32,
        max_h: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.window_drag.as_ref().is_some_and(WindowDrag::is_strip);
        let hovered = self.orig_strip.split_hover && !window.last_input_was_touch();
        let handle = div()
            .id("orig-strip-resize")
            .absolute()
            .left_0()
            .right_0()
            .top(px(strip_h - SPLITTER_HIT / 2.))
            .h(px(SPLITTER_HIT))
            .cursor(CursorStyle::ResizeUpDown)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.orig_strip.split_hover != *hovered {
                    this.orig_strip.split_hover = *hovered;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        let expanded = STRIP_AUTO_CAP.min(max_h);
                        let collapsed = STRIP_DEFAULT.min(max_h);
                        let next = if (strip_h - expanded).abs() < 4. {
                            collapsed
                        } else {
                            expanded
                        };
                        this.state.update(cx, |s, cx| {
                            s.prefs.orig_strip_h = next;
                            s.persist_prefs();
                            cx.notify();
                        });
                    } else {
                        this.window_drag = Some(WindowDrag::Strip {
                            start_y: f32::from(ev.position.y),
                            start_h: strip_h,
                            max_h,
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        decorate_splitter(
            handle,
            SplitterSpec {
                id: "orig-strip-resize",
                axis: SplitterAxis::Horizontal,
                quiet_rest: false,
                guide_at_start: false,
                guide_inset: 0.,
                rest_len: 36.,
                hover_len: 56.,
                active_len: 72.,
            },
            hovered,
            active,
            window,
            cx,
        )
    }
}

pub fn clamp_strip_h(h: f32, max_h: f32) -> f32 {
    let lo = STRIP_MIN.min(max_h);
    let hi = max_h.max(lo);
    h.clamp(lo, hi)
}

fn paint_loupe_dots(bounds: Bounds<Pixels>, window: &mut gpui::Window) {
    let dot = theme::loupe_dot();
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let right = ox + f32::from(bounds.size.width);
    let bottom = oy + f32::from(bounds.size.height);
    let mut y = oy + LOUPE_PITCH * 0.5;
    while y < bottom {
        let mut x = ox + LOUPE_PITCH * 0.5;
        while x < right {
            window.paint_quad(
                fill(
                    Bounds::new(point(px(x), px(y)), size(px(1.5), px(1.5))),
                    dot,
                )
                .corner_radii(px(0.75)),
            );
            x += LOUPE_PITCH;
        }
        y += LOUPE_PITCH;
    }
}

fn scan_sheet_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(4.), rgba(0x1414131c).into()).blur_radius(px(16.)),
        BoxShadow::new(px(0.), px(0.), rgba(0x14141314).into()).spread_radius(px(1.)),
    ]
}

fn paint_scan_beam(bounds: Bounds<Pixels>, y_frac: f32, alpha: f32, window: &mut gpui::Window) {
    let beam_y = bounds.origin.y + bounds.size.height * y_frac;
    let w = bounds.size.width;
    let x = bounds.origin.x;
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // Quiet warm-graphite trailing veil above the scan hairline.
        let trail_h = px(54.);
        let trail = Bounds::new(point(x, beam_y - trail_h), size(w, trail_h));
        window.paint_quad(fill(
            trail,
            linear_gradient(
                180.,
                linear_color_stop(rgba(0x14141300), 0.),
                linear_color_stop(rgb(0x141413).alpha(0.11 * alpha), 1.),
            ),
        ));
        // Subtle forward scatter ahead of the line.
        let lead_h = px(4.);
        let lead = Bounds::new(point(x, beam_y), size(w, lead_h));
        window.paint_quad(fill(
            lead,
            linear_gradient(
                180.,
                linear_color_stop(rgb(0x141413).alpha(0.025 * alpha), 0.),
                linear_color_stop(rgba(0x14141300), 1.),
            ),
        ));
        // Feathered 1px neutral ink hairline (fades softly toward left and right edges).
        let half = w * 0.5;
        let core_y = beam_y - px(0.5);
        let core_h = px(1.);
        window.paint_quad(fill(
            Bounds::new(point(x, core_y), size(half, core_h)),
            linear_gradient(
                90.,
                linear_color_stop(rgba(0x14141300), 0.),
                linear_color_stop(rgb(0x141413).alpha(0.50 * alpha), 1.),
            ),
        ));
        window.paint_quad(fill(
            Bounds::new(point(x + half, core_y), size(half, core_h)),
            linear_gradient(
                90.,
                linear_color_stop(rgb(0x141413).alpha(0.50 * alpha), 0.),
                linear_color_stop(rgba(0x14141300), 1.),
            ),
        ));
    });
}

pub fn max_strip_h(workspace_h: f32, copy_h: f32, img_w: f32, img_h: f32, pane_w: f32) -> f32 {
    // Full-bleed strip: STRIP_PAD_X left/right, STRIP_PAD_Y top/bottom, plus 1 px bottom rule.
    let pad_x = 2. * STRIP_PAD_X;
    let pad_y = 2. * STRIP_PAD_Y + 1.;
    let fitted = if img_w > 0. {
        ((pane_w - pad_x).max(0.) * img_h / img_w).ceil() + pad_y
    } else {
        STRIP_DEFAULT
    };
    let budget = workspace_h - copy_h - STRIP_MIN_PREVIEW - 24.;
    fitted.min(budget).max(STRIP_MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_image_auto_height_near_natural() {
        assert_eq!(max_strip_h(488., 72., 757., 107., 536.), 92.);
    }

    #[test]
    fn tall_image_respects_tight_max_h() {
        assert_eq!(max_strip_h(488., 72., 900., 1280., 700.), 224.);
    }

    #[test]
    fn unknown_image_uses_default() {
        let h = max_strip_h(488., 72., 0., 0., 700.);
        assert_eq!(h, STRIP_DEFAULT);
    }

    #[test]
    fn bind_doc_reports_change_only() {
        let mut strip = OrigStrip::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        assert!(strip.bind_doc(Some(a)));
        assert!(!strip.bind_doc(Some(a)));
        assert!(strip.bind_doc(Some(b)));
        assert!(strip.bind_doc(None));
        assert!(!strip.bind_doc(None));
    }

    #[test]
    fn clamp_strip_h_respects_max_h() {
        assert!(clamp_strip_h(400.0, 200.0) <= 200.0);
        assert_eq!(clamp_strip_h(400.0, 200.0), 200.0);
        assert_eq!(clamp_strip_h(10.0, 200.0), STRIP_MIN);
        assert_eq!(clamp_strip_h(50.0, 50.0), 50.0);
    }

    #[test]
    fn minimum_window_preserves_result_space() {
        let h = max_strip_h(328., 72., 757., 107., 436.);
        assert_eq!(h, STRIP_MIN);
        assert_eq!(328. - h - 72. - 24., STRIP_MIN_PREVIEW);
        assert_eq!(max_strip_h(296., 72., 757., 107., 436.), STRIP_MIN);
        assert_eq!(max_strip_h(328., 0., 900., 1280., 436.), 136.);
    }

    #[test]
    fn stored_height_stays_when_max_h_grows() {
        let h1 = clamp_strip_h(220.0, 250.0);
        let h2 = clamp_strip_h(220.0, 500.0);
        assert!((h1 - 220.0).abs() < 0.5, "got {h1}");
        assert!((h2 - 220.0).abs() < 0.5, "got {h2}");
    }
}
