use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, DispatchPhase, ElementId, Entity, FocusHandle, Hitbox,
    LongPressEvent, MouseDownEvent, MouseExitEvent, MouseMoveEvent, Pixels, ScrollEvent,
    SharedString, Task, TouchPhase, Window, canvas, div, point, prelude::*, px, rgb,
};

use super::main_window::MainWindow;
use super::theme;
use crate::ui::corners::ContinuousCorners;

const SKIP: Duration = Duration::from_millis(400);
const FADE_IN: Duration = Duration::from_millis(140);
const FADE_OUT: Duration = Duration::from_millis(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Single,
    Toolbar,
    Actions,
    Caption,
    History,
    Strip,
    Viewer,
    Source,
    Copy,
    Draw,
    Shortcut(&'static str),
    Models,
    Path,
    Cpu,
    Memory,
    Disk,
}

impl Group {
    fn delay(self) -> Duration {
        Duration::from_millis(if self == Self::Path { 600 } else { 500 })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    id: ElementId,
    group: Group,
}

impl Key {
    fn same_group(&self, other: &Self) -> bool {
        self.group == other.group
            && (!matches!(self.group, Group::Single | Group::Path) || self.id == other.id)
    }
}

pub(super) struct Tooltip {
    pub label: SharedString,
    pub preview: Option<SharedString>,
}

impl Tooltip {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            preview: None,
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let max_width = px(360.).min(window.viewport_size().width - px(16.));
        div()
            .max_w(max_width)
            .px_2()
            .py_1()
            .border_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::BG_RAISED))
            .continuous(theme::RADIUS_CONTROL)
            .text_xs()
            .whitespace_normal()
            .text_color(rgb(theme::MUTED))
            .child(self.label.clone())
            .when_some(self.preview.clone(), |d, preview| {
                d.flex().flex_col().text_color(rgb(theme::TEXT)).child(
                    div()
                        .max_w(px(320.).min(max_width - px(16.)))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .text_color(rgb(theme::MUTED))
                        .child(preview),
                )
            })
    }
}

type Builder = Box<dyn Fn(&mut App) -> Option<Entity<Tooltip>>>;

pub(super) struct Tip {
    group: Group,
    pub focus: Option<FocusHandle>,
    build: Builder,
}

impl Tip {
    pub fn new(
        group: Group,
        build: impl Fn(&mut App) -> Option<Entity<Tooltip>> + 'static,
    ) -> Self {
        Self {
            group,
            focus: None,
            build: Box::new(build),
        }
    }

    pub fn text(group: Group, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        Self::new(group, move |cx| {
            Some(cx.new(|_| Tooltip::new(label.clone())))
        })
    }

    pub fn register(self, id: ElementId, hit: Hitbox, window: &Window, cx: &App) {
        let bounds = hit.bounds.intersect(&hit.content_mask.bounds);
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return;
        }
        let root = window.root::<MainWindow>().flatten().unwrap();
        root.read(cx).tips.borrow_mut().targets.push(Target {
            key: Key {
                id,
                group: self.group,
            },
            hit,
            bounds,
            focused: self.focus.is_some_and(|f| f.is_focused(window)),
            build: self.build,
        });
    }
}

struct Target {
    key: Key,
    hit: Hitbox,
    bounds: Bounds<Pixels>,
    focused: bool,
    build: Builder,
}

struct Visible {
    key: Key,
    view: Entity<Tooltip>,
    start: Instant,
    closing: Option<(Instant, f32)>,
}

impl Visible {
    fn opacity(&self, now: Instant) -> f32 {
        if let Some((end, from)) = self.closing {
            from * (1. - (now - end).as_secs_f32() / FADE_OUT.as_secs_f32()).max(0.)
        } else {
            ((now - self.start).as_secs_f32() / FADE_IN.as_secs_f32()).min(1.)
        }
    }
}

#[derive(Default)]
pub(super) struct Tooltips {
    targets: Vec<Target>,
    pending: Option<(Key, Task<()>)>,
    visible: Option<Visible>,
    recent: Vec<(Key, Instant)>,
    blocked: Option<Key>,
    keyboard: Option<Key>,
    long_press: bool,
}

impl Tooltips {
    pub fn begin_frame(&mut self) {
        self.targets.clear();
    }

    fn hovered(&self, window: &Window) -> Option<Key> {
        self.targets
            .iter()
            .rev()
            .find(|t| t.hit.is_hovered(window))
            .map(|t| t.key.clone())
    }

    fn group_bounds(&self, key: &Key) -> Option<Bounds<Pixels>> {
        self.targets
            .iter()
            .filter(|t| t.key.same_group(key))
            .map(|t| t.bounds)
            .reduce(|a, b| a.union(&b))
    }

    fn hide(&mut self, now: Instant) -> bool {
        self.pending = None;
        if let Some(tip) = &mut self.visible
            && tip.closing.is_none()
        {
            tip.closing = Some((now, tip.opacity(now)));
            self.recent
                .retain(|(key, at)| now - *at < SKIP && !key.same_group(&tip.key));
            self.recent.push((tip.key.clone(), now));
            return true;
        }
        false
    }

    pub fn dismiss(&mut self) -> bool {
        if let Some(tip) = &self.visible
            && tip.closing.is_none()
        {
            self.blocked = Some(tip.key.clone());
        }
        self.hide(Instant::now())
    }

    fn open(&mut self, key: Key, cx: &mut App) {
        self.pending = None;
        let Some(target) = self.targets.iter().find(|t| t.key == key) else {
            return;
        };
        let now = Instant::now();
        let Some(view) = (target.build)(cx) else {
            self.blocked = Some(key);
            self.hide(now);
            return;
        };
        let start = match &self.visible {
            Some(v) if v.closing.is_none() => v.start,
            Some(v) if v.key == key => now - FADE_IN.mul_f32(v.opacity(now)),
            _ if self.warm(&key, now) => now - FADE_IN,
            _ => now,
        };
        self.visible = Some(Visible {
            key,
            view,
            start,
            closing: None,
        });
    }

    fn warm(&self, key: &Key, now: Instant) -> bool {
        self.visible
            .as_ref()
            .is_some_and(|v| v.closing.is_none() && key.same_group(&v.key))
            || self
                .recent
                .iter()
                .any(|(k, at)| key.same_group(k) && now - *at < SKIP)
    }

    fn pointer_delay(&self, key: &Key, now: Instant) -> Option<Duration> {
        if self.blocked.as_ref() == Some(key)
            || self.pending.as_ref().is_some_and(|(k, _)| k == key)
            || self
                .visible
                .as_ref()
                .is_some_and(|v| &v.key == key && v.closing.is_none())
        {
            None
        } else if self.warm(key, now) {
            Some(Duration::ZERO)
        } else {
            Some(key.group.delay())
        }
    }

    fn pointer(&mut self, window: &mut Window, cx: &mut App) {
        let now = Instant::now();
        let next = self.hovered(window);
        if self.blocked != next {
            self.blocked = None;
        }
        let Some(key) = next else {
            if let Some(v) = &self.visible
                && v.closing.is_none()
                && self
                    .group_bounds(&v.key)
                    .is_some_and(|b| b.contains(&window.mouse_position()))
            {
                return;
            }
            if self.hide(now) {
                window.refresh();
            }
            return;
        };
        let Some(delay) = self.pointer_delay(&key, now) else {
            return;
        };
        if delay.is_zero() {
            self.open(key, cx);
            window.refresh();
        } else {
            if self.hide(now) {
                window.refresh();
            }
            let task = window.spawn(cx, async move |cx| {
                cx.background_executor().timer(delay).await;
                let _ = cx.update(|window, cx| {
                    let root = window.root::<MainWindow>().flatten().unwrap();
                    let tips = root.read(cx).tips.clone();
                    let mut tips = tips.borrow_mut();
                    if let Some((key, _)) = tips.pending.take()
                        && tips.hovered(window).as_ref() == Some(&key)
                    {
                        tips.open(key, cx);
                        window.refresh();
                    }
                });
            });
            self.pending = Some((key, task));
        }
    }

    fn prepaint(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        if !window.is_window_active() {
            return None;
        }
        let now = Instant::now();
        if self
            .blocked
            .as_ref()
            .is_some_and(|k| !self.targets.iter().any(|t| &t.key == k))
        {
            self.blocked = None;
        }
        self.recent
            .retain(|(k, at)| now - *at < SKIP && self.targets.iter().any(|t| t.key.same_group(k)));
        if self.pending.as_ref().is_some_and(|(k, _)| {
            !self
                .targets
                .iter()
                .any(|t| &t.key == k && t.bounds.contains(&window.mouse_position()))
        }) {
            self.pending = None;
        }
        let focus = self
            .targets
            .iter()
            .find(|t| t.focused)
            .map(|t| t.key.clone());
        if self.keyboard != focus {
            self.keyboard = focus.clone();
            if window.last_input_was_keyboard() {
                if let Some(key) = focus {
                    self.open(key, cx);
                } else {
                    self.hide(now);
                }
            }
        }
        let v = self.visible.as_ref()?;
        let Some(t) = self.targets.iter().find(|t| t.key == v.key) else {
            self.visible = None;
            return None;
        };
        let alpha = v.opacity(now);
        if alpha == 0. && v.closing.is_some() {
            self.visible = None;
            return None;
        }
        if alpha < 1. || v.closing.is_some() {
            window.request_animation_frame();
        }
        let mut element = div()
            .opacity(alpha)
            .child(v.view.clone())
            .into_any_element();
        let size = element.layout_as_root(AvailableSpace::min_size(), window, cx);
        let viewport = window.viewport_size();
        let group = v.key.group;
        let mut anchor = t.bounds;
        let above = matches!(
            group,
            Group::Source | Group::Copy | Group::Draw | Group::Memory | Group::Disk | Group::Cpu
        );
        if matches!(group, Group::Copy | Group::Source) {
            let area = self.group_bounds(&v.key).unwrap();
            anchor.origin.y = area.top();
            anchor.size.height = area.size.height;
        }
        let gap = px(if group == Group::Toolbar || group == Group::Actions {
            12.
        } else {
            8.
        });
        let mut x = anchor.center().x - size.width / 2.;
        let mut y = if above || anchor.bottom() + gap + size.height > viewport.height {
            anchor.top() - gap - size.height
        } else {
            anchor.bottom() + gap
        };
        let offset = if super::scroll::reduced_motion(cx) {
            px(0.)
        } else {
            px(3. * (1. - alpha).powi(2))
        };
        if group == Group::History && anchor.right() + gap + size.width < viewport.width {
            x = anchor.right() + gap - offset;
            y = anchor.center().y - size.height / 2.;
        } else if y < anchor.top() {
            y += offset;
        } else {
            y -= offset;
        }
        let x = x.min(viewport.width - size.width - px(4.)).max(px(4.));
        let y = y.min(viewport.height - size.height - px(4.)).max(px(4.));
        element.prepaint_at(point(x, y), window, cx);
        Some(element)
    }

    pub fn overlay(tips: Rc<RefCell<Self>>) -> impl IntoElement {
        let layout = tips.clone();
        canvas(
            move |_, window, cx| layout.borrow_mut().prepaint(window, cx),
            move |_, tip, window, cx| {
                if let Some(mut tip) = tip {
                    tip.paint(window, cx);
                }
                let state = tips.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.pressed_button.is_none()
                        && !window.last_input_was_touch()
                        && !cx.has_active_drag()
                    {
                        state.borrow_mut().pointer(window, cx);
                    }
                });
                let state = tips.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture {
                        let mut tips = state.borrow_mut();
                        tips.blocked = tips.hovered(window);
                        if tips.hide(Instant::now()) {
                            window.refresh();
                        }
                    }
                });
                let state = tips.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture && state.borrow_mut().hide(Instant::now()) {
                        window.refresh();
                    }
                });
                let state = tips.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture {
                        let mut tips = state.borrow_mut();
                        tips.blocked = None;
                        if tips.hide(Instant::now()) {
                            window.refresh();
                        }
                    }
                });
                window.on_mouse_event(move |ev: &LongPressEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let mut tips = tips.borrow_mut();
                    match ev.phase {
                        TouchPhase::Started if !window.default_prevented() => {
                            let Some(key) = tips.hovered(window) else {
                                return;
                            };
                            tips.open(key, cx);
                            tips.long_press = true;
                            window.prevent_default();
                        }
                        TouchPhase::Ended | TouchPhase::Cancelled if tips.long_press => {
                            tips.long_press = false;
                            tips.hide(Instant::now());
                        }
                        _ => return,
                    }
                    window.refresh();
                    cx.stop_propagation();
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(group: Group, id: &'static str) -> Key {
        Key {
            group,
            id: id.into(),
        }
    }

    #[test]
    fn moving_before_open_restarts_the_delay_only_on_a_new_target() {
        let now = Instant::now();
        let paste = key(Group::Toolbar, "paste");
        let draw = key(Group::Toolbar, "draw");
        let mut tips = Tooltips {
            pending: Some((paste.clone(), Task::ready(()))),
            ..Default::default()
        };
        assert_eq!(tips.pointer_delay(&paste, now), None);
        assert_eq!(
            tips.pointer_delay(&draw, now),
            Some(Duration::from_millis(500))
        );
        assert_eq!(
            tips.pointer_delay(&key(Group::Path, "path"), now),
            Some(Duration::from_millis(600))
        );
        tips.hide(now);
        assert!(tips.pending.is_none());
    }

    #[test]
    fn reentry_skips_the_delay_only_inside_the_same_group_for_400ms() {
        let now = Instant::now();
        let paste = key(Group::Toolbar, "paste");
        let draw = key(Group::Toolbar, "draw");
        let tips = Tooltips {
            recent: vec![(paste.clone(), now)],
            blocked: Some(paste.clone()),
            ..Default::default()
        };
        assert_eq!(tips.pointer_delay(&paste, now), None);
        assert_eq!(
            tips.pointer_delay(&draw, now + Duration::from_millis(399)),
            Some(Duration::ZERO)
        );
        assert_eq!(
            tips.pointer_delay(&draw, now + Duration::from_millis(400)),
            Some(Duration::from_millis(500))
        );
        assert!(!tips.warm(&key(Group::Actions, "settings"), now));
    }

    #[test]
    fn standalone_controls_and_separate_shortcut_rows_do_not_share_delays() {
        assert!(!key(Group::Single, "clear").same_group(&key(Group::Single, "fold")));
        let remove = key(Group::Shortcut("copy"), "remove");
        assert!(remove.same_group(&key(Group::Shortcut("copy"), "reset")));
        assert!(!remove.same_group(&key(Group::Shortcut("paste"), "reset")));
    }
}
