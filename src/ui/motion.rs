use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{App, Div, ElementId, Window, div, prelude::*, px};

use super::scroll::reduced_motion;

pub(super) const QUICK: f32 = 140.;
pub(super) const STANDARD: f32 = 180.;
pub(super) const LAYOUT: f32 = 220.;

struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    ms: f32,
}

impl Tween {
    fn at(&self, now: Instant) -> f32 {
        if self.from == self.to {
            return self.to;
        }
        let t = (now - self.start).as_secs_f32() * 1000. / self.ms;
        if t >= 1. {
            return self.to;
        }
        self.to + (self.from - self.to) * (1. - t).powi(3)
    }

    fn update(&mut self, target: f32, ms: f32, now: Instant) -> f32 {
        if self.to != target {
            self.from = self.at(now);
            self.to = target;
            self.start = now;
            self.ms = ms;
        }
        self.at(now)
    }
}

// Keep progress only while the control is mounted. First paint is already at rest.
pub(super) fn value(
    id: impl Into<ElementId>,
    target: f32,
    ms: f32,
    window: &mut Window,
    cx: &App,
) -> f32 {
    if reduced_motion(cx) {
        return target;
    }
    window.with_global_id(id.into(), |id, window| {
        window.with_element_state(id, |state: Option<Tween>, window| {
            let now = Instant::now();
            let mut tween = state.unwrap_or(Tween {
                from: target,
                to: target,
                start: now,
                ms,
            });
            let position = tween.update(target, ms, now);
            if position != target {
                window.request_animation_frame();
            }
            (position, tween)
        })
    })
}

#[derive(IntoElement)]
pub(super) struct Toggle<F: FnOnce(f32) -> E + 'static, E: IntoElement + 'static> {
    pub id: gpui::SharedString,
    pub on: bool,
    pub draw: F,
}

impl<F, E> RenderOnce for Toggle<F, E>
where
    F: FnOnce(f32) -> E + 'static,
    E: IntoElement + 'static,
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ms = if self.on { 160. } else { 120. };
        (self.draw)(value(self.id, f32::from(self.on), ms, window, cx))
    }
}

pub(super) fn disclosure(
    id: &'static str,
    open: bool,
    window: &mut Window,
    cx: &App,
    content: impl FnOnce() -> Div,
) -> (f32, Option<Div>) {
    let p = value(
        id,
        f32::from(open),
        if open { LAYOUT } else { 160. },
        window,
        cx,
    );
    if !open && p == 0. {
        return (p, None);
    }
    let height = window.with_global_id(id.into(), |id, window| {
        window.with_element_state(id, |state: Option<Rc<Cell<gpui::Pixels>>>, _| {
            let height = state.unwrap_or_default();
            (height.clone(), height)
        })
    });
    (
        p,
        Some(
            div()
                .w_full()
                .overflow_hidden()
                .when(p < 1., |d| d.h(height.get() * p))
                .on_children_prepainted(move |bounds, _, _| height.set(bounds[0].size.height))
                .child(
                    content()
                        .w_full()
                        .flex_none()
                        .relative()
                        .top(px(-4. * (1. - p)))
                        .opacity(p),
                ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn interrupted_slide_continues_from_the_current_position() {
        let start = Instant::now();
        let mut slide = Tween {
            from: 0.,
            to: 0.,
            start,
            ms: STANDARD,
        };
        assert_eq!(slide.update(3., STANDARD, start), 0.);
        let midway = start + Duration::from_millis(60);
        let x = slide.at(midway);
        assert!(x > 1. && x < 3.);
        assert_eq!(slide.update(1., STANDARD, midway), x);
        assert!(slide.at(midway + Duration::from_millis(20)) < x);
        assert_eq!(slide.at(midway + Duration::from_millis(181)), 1.);
    }

    #[test]
    fn repeated_renders_do_not_restart_a_reversing_toggle() {
        let start = Instant::now();
        let mut slide = Tween {
            from: 0.,
            to: 1.,
            start,
            ms: STANDARD,
        };
        let reverse = start + Duration::from_millis(40);
        let before = slide.at(reverse);
        assert_eq!(slide.update(0., 100., reverse), before);
        let midway = slide.update(0., 100., reverse + Duration::from_millis(50));
        assert!(midway > 0. && midway < before);
        assert_eq!(
            slide.update(0., 100., reverse + Duration::from_millis(101)),
            0.
        );
    }
}
