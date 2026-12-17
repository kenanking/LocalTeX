use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    Context, Corners, CursorStyle, MouseButton, MouseDownEvent, ObjectFit, RenderImage, canvas,
    div, prelude::*, px, rgb,
};
use uuid::Uuid;

use super::super::main_window::MainWindow;
use super::super::motion;
use super::super::theme;
use super::super::widgets::{IconKind, missing_image_slot};
use super::super::window_drag::WindowDrag;
use super::chrome::{orig_action_capsule, orig_hud_disc};
use crate::i18n::t;
use crate::ui::corners::ContinuousCorners;

pub const STRIP_MIN: f32 = 64.0;
pub const STRIP_DEFAULT: f32 = 96.0;
pub const STRIP_AUTO_CAP: f32 = 280.0;
pub const STRIP_MIN_PREVIEW: f32 = 168.0;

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
    pub strip_h: f32,
    pub max_h: f32,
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
            strip_h,
            max_h,
        } = frame;
        let split_on =
            self.orig_strip.split_hover || self.window_drag.as_ref().is_some_and(|d| d.is_strip());
        let card = if missing {
            missing_image_slot(px(720.), px(strip_h), theme::RADIUS_PANEL)
                .id("orig-thumb")
                .size_full()
                .when(split_on, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(8.))
                            .right(px(8.))
                            .bottom_0()
                            .h(px(2.))
                            .rounded_full()
                            .bg(rgb(theme::ACCENT)),
                    )
                })
                .child(self.orig_strip_handle(strip_h, max_h, cx))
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
                .border_1()
                .border_color(rgb(if keyboard_focus {
                    theme::ACCENT
                } else {
                    theme::BORDER
                }))
                .when_some(full.clone(), |d, img_data| {
                    d.child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let fitted =
                                    ObjectFit::Contain.get_bounds(bounds, img_data.size(0));
                                image_bounds.set(fitted);
                                window
                                    .paint_image(
                                        fitted,
                                        fitted,
                                        Corners::default(),
                                        img_data,
                                        0,
                                        false,
                                    )
                                    .ok();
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
                            .top_0()
                            .left_0()
                            .right_0()
                            .bottom(px(12.))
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
                .when(split_on, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(8.))
                            .right(px(8.))
                            .bottom_0()
                            .h(px(2.))
                            .rounded_full()
                            .bg(rgb(theme::ACCENT)),
                    )
                })
                .child(self.orig_strip_handle(strip_h, max_h, cx))
                .continuous_frame(theme::RADIUS_PANEL)
                .into_any()
        };

        div()
            .id("orig-wrap")
            .px_4()
            .pt_3()
            .flex_none()
            .h(px(strip_h))
            .overflow_hidden()
            .child(card)
    }

    fn orig_strip_handle(
        &self,
        strip_h: f32,
        max_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id("orig-strip-resize")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(12.))
            .occlude()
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
                        let next = STRIP_AUTO_CAP.min(max_h);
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
            )
    }
}

pub fn clamp_strip_h(h: f32, max_h: f32) -> f32 {
    let lo = STRIP_MIN.min(max_h);
    let hi = max_h.max(lo);
    h.clamp(lo, hi)
}

pub fn max_strip_h(workspace_h: f32, copy_h: f32, img_w: f32, img_h: f32, pane_w: f32) -> f32 {
    // The strip includes 12 px above the image and a 1 px border on each side.
    let fitted = if img_w > 0. {
        ((pane_w - 2.) * img_h / img_w).ceil() + 14.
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
        assert_eq!(max_strip_h(488., 72., 757., 107., 536.), 90.);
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
