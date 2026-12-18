use gpui::{
    App, Bounds, Element, Entity, GlobalElementId, LayoutId, MouseButton, Rgba, Style, Window, div,
    prelude::*, px, rgb,
};

use super::main_window::MainWindow;
use super::motion;
use super::orig_view::clamp_strip_h;
use super::scroll::attach_capture_mouse;
use super::theme;

pub(crate) const SPLITTER_HIT: f32 = 12.0;

#[derive(Clone, Copy)]
pub(crate) enum SplitterAxis {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy)]
pub(crate) struct SplitterSpec {
    pub id: &'static str,
    pub axis: SplitterAxis,
    pub quiet_rest: bool,
    /// When true, the 1px guide line sits on the leading edge (`left_0`) while
    /// the pill stays centered in the trailing gutter (used by the sidebar so it
    /// never collides with the inner scrollbar).
    pub guide_at_start: bool,
    pub guide_inset: f32,
    pub rest_len: f32,
    pub hover_len: f32,
    pub active_len: f32,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: lerp(a.r, b.r, t),
        g: lerp(a.g, b.g, t),
        b: lerp(a.b, b.b, t),
        a: lerp(a.a, b.a, t),
    }
}

/// Decorate a splitter hit container with a centered micro-pill grabber and an
/// inset hover/drag guide line.
pub(crate) fn decorate_splitter<D: ParentElement + Styled + FluentBuilder>(
    container: D,
    spec: SplitterSpec,
    hovered: bool,
    active: bool,
    window: &mut Window,
    cx: &App,
) -> D {
    let hover_t = motion::value(
        (spec.id, 0u32),
        f32::from(hovered || active),
        motion::QUICK,
        window,
        cx,
    );
    let active_t = motion::value(
        (spec.id, 1u32),
        f32::from(active),
        motion::QUICK,
        window,
        cx,
    );

    let len = lerp(
        lerp(spec.rest_len, spec.hover_len, hover_t),
        spec.active_len,
        active_t,
    );
    let rest_alpha = if spec.quiet_rest { 0.0 } else { 0.22 };
    let rest = Rgba {
        a: rest_alpha,
        ..rgb(theme::SPLITTER_INK)
    };
    let hover = Rgba {
        a: 0.44,
        ..rgb(theme::SPLITTER_INK)
    };
    let active_color = rgb(theme::ACCENT);
    let pill_color = mix_rgba(mix_rgba(rest, hover, hover_t), active_color, active_t);

    let guide_hover = if spec.guide_at_start {
        Rgba {
            a: 0.22,
            ..rgb(theme::SPLITTER_INK)
        }
    } else {
        Rgba {
            a: 1.0,
            ..rgb(theme::BORDER)
        }
    };
    let guide_active = Rgba {
        a: 0.28,
        ..rgb(theme::ACCENT)
    };
    let guide_color = mix_rgba(
        Rgba {
            a: 0.0,
            ..guide_hover
        },
        mix_rgba(guide_hover, guide_active, active_t),
        hover_t,
    );

    let guide = match spec.axis {
        SplitterAxis::Vertical => div()
            .absolute()
            .when(spec.guide_at_start, |d| d.left_0())
            .w(px(1.))
            .top(px(spec.guide_inset))
            .bottom(px(spec.guide_inset))
            .rounded_full()
            .bg(guide_color),
        SplitterAxis::Horizontal => div()
            .absolute()
            .h(px(1.))
            .left(px(spec.guide_inset))
            .right(px(spec.guide_inset))
            .rounded_full()
            .bg(guide_color),
    };

    let pill = match spec.axis {
        SplitterAxis::Vertical => div().w(px(3.)).h(px(len)).rounded_full().bg(pill_color),
        SplitterAxis::Horizontal => div().w(px(len)).h(px(3.)).rounded_full().bg(pill_color),
    };

    container
        .flex()
        .items_center()
        .justify_center()
        .when(spec.guide_at_start, |d| d.pl(px(1.)))
        .when(hover_t > 0.0, |d| d.child(guide))
        .when(pill_color.a > 0.0, |d| d.child(pill))
}

pub(crate) enum WindowDrag {
    Strip {
        start_y: f32,
        start_h: f32,
        max_h: f32,
    },
    Source {
        start_x: f32,
        start_pct: f32,
        work_w: f32,
    },
    Sidebar {
        start_x: f32,
        start_w: f32,
    },
}

impl WindowDrag {
    pub fn is_strip(&self) -> bool {
        matches!(self, Self::Strip { .. })
    }

    pub fn is_source(&self) -> bool {
        matches!(self, Self::Source { .. })
    }

    pub fn is_sidebar(&self) -> bool {
        matches!(self, Self::Sidebar { .. })
    }

    pub fn persist_on_end(&self) -> bool {
        matches!(self, Self::Strip { .. } | Self::Sidebar { .. })
    }

    pub fn strip_h_for(&self, y: f32) -> Option<f32> {
        let Self::Strip {
            start_y,
            start_h,
            max_h,
        } = self
        else {
            return None;
        };
        Some(clamp_strip_h(start_h + (y - start_y), *max_h))
    }
}

pub(crate) struct WindowDragCatcher {
    pub view: Entity<MainWindow>,
}

impl Element for WindowDragCatcher {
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
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<gpui::Pixels>,
        _state: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<gpui::Pixels>,
        _request: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        let view = self.view.clone();
        attach_capture_mouse(
            window,
            {
                let view = view.clone();
                move |event, window, cx| {
                    if view.read(cx).window_drag.is_none() {
                        return;
                    }
                    view.update(cx, |this, cx| this.apply_window_drag(event, window, cx));
                }
            },
            {
                let view = view.clone();
                move |event, cx| {
                    if event.button != MouseButton::Left {
                        return;
                    }
                    if view.read(cx).window_drag.is_none() {
                        return;
                    }
                    view.update(cx, |this, cx| this.end_window_drag(cx));
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persist_on_end_only_strip_and_sidebar() {
        let strip = WindowDrag::Strip {
            start_y: 0.0,
            start_h: 160.0,
            max_h: 500.0,
        };
        let source = WindowDrag::Source {
            start_x: 0.0,
            start_pct: 0.5,
            work_w: 400.0,
        };
        let sidebar = WindowDrag::Sidebar {
            start_x: 0.0,
            start_w: 232.0,
        };
        assert!(strip.persist_on_end());
        assert!(!source.persist_on_end());
        assert!(sidebar.persist_on_end());
    }

    #[test]
    fn strip_h_for_is_relative_to_press() {
        let drag = WindowDrag::Strip {
            start_y: 10.0,
            start_h: 180.0,
            max_h: 240.0,
        };
        let next = drag.strip_h_for(40.0).expect("strip");
        assert!((next - 210.0).abs() < 0.5, "got {next}");
        assert_eq!(drag.strip_h_for(100.), Some(240.));
        assert!(
            WindowDrag::Sidebar {
                start_x: 0.0,
                start_w: 200.0
            }
            .strip_h_for(40.0)
            .is_none()
        );
    }
}
