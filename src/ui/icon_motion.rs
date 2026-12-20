//! Kubai Line motion for the embedded SVG layers (Kubai Icons 0.28, MIT).
use std::f32::consts::{PI, TAU};
use std::time::Instant;

use gpui::{App, AssetSource, Div, FocusHandle, Stateful, Svg, Window, prelude::*, svg};

use super::scroll::reduced_motion;
use super::tooltip::Tip;
use super::widgets::{Control, IconKind};
use crate::icon::Assets;

type Button = Stateful<Div>;
type ButtonContent = Box<dyn FnOnce(Button, Frame) -> Button>;

#[derive(IntoElement)]
pub(super) struct IconButton {
    pub element: Button,
    enabled: bool,
    tab_stop: bool,
    content: Option<ButtonContent>,
    tip: Option<Tip>,
}

struct Playback {
    focus: Option<FocusHandle>,
    focused: bool,
    started: Option<Instant>,
}

impl IconButton {
    pub fn plain(element: Button, enabled: bool) -> Self {
        Self {
            element,
            enabled,
            tab_stop: true,
            content: None,
            tip: None,
        }
    }

    pub fn new(
        element: Button,
        enabled: bool,
        content: impl FnOnce(Button, Frame) -> Button + 'static,
    ) -> Self {
        Self {
            content: Some(Box::new(content)),
            ..Self::plain(element, enabled)
        }
    }

    pub fn tip(mut self, tip: Tip) -> Self {
        self.tip = Some(tip);
        self
    }

    pub fn mouse_only(mut self) -> Self {
        self.tab_stop = false;
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut element = self.element;
        let mut tip = self.tip;
        let animate = self.enabled && self.content.is_some() && !reduced_motion(cx);
        let mut elapsed = None;
        if tip.is_some() || animate {
            let id = gpui::Element::id(&element).unwrap();
            let playback = window.use_keyed_state(id, cx, |_, cx| Playback {
                focus: self.tab_stop.then(|| cx.focus_handle().tab_stop(true)),
                focused: false,
                started: None,
            });
            if let Some(handle) = &playback.read(cx).focus {
                element = element.track_focus(handle);
                if let Some(tip) = &mut tip {
                    tip.focus = Some(handle.clone());
                }
            }
            if animate {
                playback.update(cx, |state, _| {
                    if let Some(handle) = &state.focus {
                        let focused = handle.is_focused(window) && window.last_input_was_keyboard();
                        if focused && !state.focused {
                            state.started = Some(Instant::now());
                        }
                        state.focused = focused;
                    }
                    elapsed = state.started.map(|start| start.elapsed().as_millis());
                });
                element = element.on_hover(move |hover, _, cx| {
                    if *hover {
                        playback.update(cx, |state, cx| {
                            state.started = Some(Instant::now());
                            cx.notify();
                        });
                    }
                });
            }
        }
        if let Some(content) = self.content {
            element = content(element, Frame { window, elapsed });
        }
        Control {
            element,
            enabled: self.enabled,
            tip,
        }
    }
}

pub(super) struct Frame<'a> {
    window: &'a Window,
    elapsed: Option<u128>,
}

impl Frame<'_> {
    pub fn svg(&self, kind: IconKind) -> Svg {
        if let Some(ms) = self.elapsed
            && ms < duration(kind)
        {
            self.window.request_animation_frame();
            // GPUI keys rasterized SVGs by content. Reuse the same 60 Hz samples on every play.
            let t = (ms * 60 / 1000) as f32 * (1000. / 60.);
            svg().data(sample(kind, t).as_bytes())
        } else {
            svg().path(kind.asset_path())
        }
    }
}

fn duration(kind: IconKind) -> u128 {
    use IconKind::*;
    match kind {
        Library => 910,
        Snip | Settings | Close => 820,
        Upload | Folder | Release => 720,
        Paste | Save => 570,
        Draw => 1400,
        Source => 660,
        Eraser => 1060,
        Reset => 1050,
        Copy => 610,
        Check | Shield => 420,
        Pause | Resume => 840,
        Notice | ThumbUp | ThumbDown => 520,
        Word | Delete | Collapse | Expand | Undo | Redo | External | Corners => 760,
    }
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4. * t.powi(3)
    } else {
        1. - 4. * (1. - t).powi(3)
    }
}

fn spring(ms: f32, hz: f32, damping: f32) -> f32 {
    let w = TAU * hz;
    let d = w * damping;
    let f = w * (1. - damping * damping).sqrt();
    let t = ms / 1000.;
    (-d * t).exp() * ((f * t).cos() + d / f * (f * t).sin())
}

// Values are displacements from the resting pose. The last key springs back.
fn keys(ms: f32, attack: f32, values: &[f32]) -> f32 {
    if ms >= attack {
        return values.last().unwrap() * spring(ms - attack, 2.2, 0.55);
    }
    let position = ms * values.len() as f32 / attack;
    let i = position as usize;
    if i == 0 {
        return values[0] * ease_out(position);
    }
    values[i - 1] + (values[i] - values[i - 1]) * ease_in_out(position.fract())
}

fn translate(x: f32, y: f32) -> String {
    format!(r#"transform="translate({x:.3} {y:.3})""#)
}

fn sample(kind: IconKind, ms: f32) -> String {
    use IconKind::*;
    let bytes = Assets.load(kind.asset_path()).unwrap().unwrap();
    let mut svg = std::str::from_utf8(&bytes).unwrap().to_owned();
    let mut layer = |name: &str, attrs: String| {
        let tag = format!(r#"class="{name}""#);
        debug_assert!(svg.contains(&tag));
        svg = svg.replace(&tag, &attrs);
    };
    let line = |length: f32, delay: f32| {
        // The native renderer needs dash lengths in viewBox units, not SVG pathLength fractions.
        let fraction = ease_out((ms - delay) / 380.);
        if fraction < 0.01 {
            r#"stroke-opacity="0""#.to_owned()
        } else {
            format!(r#"stroke-dasharray="{:.3} 60""#, length * fraction)
        }
    };
    match kind {
        Library => {
            let x = 1. + keys(ms, 490., &[-0.7, -0.7, 0.03]);
            svg = svg.replace(r#"opacity="0""#, r#"opacity="1""#);
            // Scale the door geometry but leave the width of the pen unchanged.
            svg = svg.replace(
                "M9.75 20.25v-2.75A2.25 2.25 0 0 1 14.25 17.5v2.75",
                &format!(
                    "M{:.3} 20.25V17.5A{:.3} 2.25 0 0 1 {:.3} 17.5V20.25",
                    10. - 0.25 * x,
                    2.25 * x,
                    10. + 4.25 * x
                ),
            );
        }
        Snip | Settings | Reset | Close => {
            let (degrees, hz, damping, dip) = match kind {
                Reset => (-360., 1.25, 0.62, 0.07),
                Snip => (90., 1.9, 0.5, 0.08),
                _ => (90., 1.9, 0.5, 0.),
            };
            let angle = degrees * (1. - spring(ms, hz, damping));
            let scale =
                1. - dip * (ms / 50.).min(1.) * ((duration(kind) as f32 - ms) / 260.).min(1.);
            layer(
                "all",
                format!(
                    r#"transform="translate(12 12) rotate({angle:.3}) scale({scale:.3}) translate(-12 -12)""#
                ),
            );
        }
        Upload => layer("badge", translate(0., keys(ms, 300., &[-1.]))),
        Paste | Release => {
            layer("l1", line(7.5, 0.));
            if kind == Release {
                layer("l2", line(7.5, 150.));
                layer("l3", line(4.125, 300.));
            } else {
                layer("l2", line(4.125, 150.));
            }
        }
        Draw => {
            let angle = 2. * TAU * ease_in_out(ms / 1400.);
            let shift = translate(0.6 * angle.sin(), 0.54 * (angle.cos() - 1.));
            layer("pencil", shift.clone());
            layer("band", shift);
            layer("ink", line(7.5, 0.));
        }
        Source => {
            layer("left", line(13.454, 0.));
            layer("slash", line(16.125, 120.));
            layer("right", line(13.454, 240.));
        }
        Word | External => {
            let x = if kind == Word {
                keys(ms, 340., &[1.05, -0.15])
            } else {
                keys(ms, 340., &[1.2, -0.2])
            };
            layer("arrow", translate(x, -x));
        }
        Delete => {
            let y = keys(ms, 340., &[-1.6, -1.3]);
            let angle = keys(ms, 340., &[-12., -10.]);
            layer(
                "lid",
                format!(r#"transform="translate(0 {y:.3}) rotate({angle:.3} 19.5 6.1)""#),
            );
        }
        Collapse | Expand | Undo | Redo => {
            let x = match kind {
                Collapse => keys(ms, 340., &[-1.6, 0.3]),
                Expand => keys(ms, 340., &[1.6, -0.3]),
                Undo => keys(ms, 340., &[-1.4, 0.25]),
                _ => keys(ms, 340., &[1.4, -0.25]),
            };
            layer("all", translate(x, 0.));
        }
        Eraser => {
            let angle = keys(ms, 640., &[-6., 5., -3., 1.5]);
            let rotation = format!(r#"transform="rotate({angle:.3} 8.064 20.2)""#);
            layer("eraser", rotation.clone());
            layer("band", rotation);
        }
        Check => layer("check", line(24.1, 0.)),
        Shield => layer("check", line(11.032, 0.)),
        Copy => {
            let offset = keys(ms, 190., &[1.]);
            layer("front", translate(offset, offset));
            layer("back", translate(-0.9 * offset, -0.9 * offset));
        }
        Save => {
            layer("shaft", line(11.85, 0.));
            layer("head", line(14.142, 150.));
        }
        Folder => {
            let y = -7.75 * keys(ms, 300., &[-0.5]);
            layer("front", translate(0., y));
            let t = (ms - 70.).max(0.) / 1000.;
            let impulse = |hz: f32, damping: f32| {
                let d = TAU * hz * damping;
                let f = TAU * hz * (1. - damping * damping).sqrt();
                let peak = (f / d).atan() / f;
                ((peak - t) * d).exp() * (f * t).sin() / (f * peak).sin()
            };
            let press = (PI * (ms / 70.).min(1.)).sin();
            let dx = 1. + 0.04 * press;
            let dy = 1. - 0.07 * press + 0.03 * impulse(3.8, 0.5).max(-0.6);
            let pivot = 20. - 0.5 * impulse(1.9, 0.45).max(-0.35);
            layer(
                "all",
                format!(
                    r#"transform="translate(12 {pivot:.3}) scale({dx:.3} {dy:.3}) translate(-12 -20)""#
                ),
            );
        }
        Corners => {
            let scale = 1. + keys(ms, 340., &[0.12, -0.01]);
            layer(
                "screen",
                format!(r#"transform="translate(12 12) scale({scale:.3}) translate(-12 -12)""#),
            );
            let x = keys(ms, 340., &[0.6, 0.]);
            layer("c0", translate(-x, -x));
            layer("c1", translate(x, -x));
            layer("c2", translate(x, x));
            layer("c3", translate(-x, x));
        }
        Pause => {
            for (name, delay) in [("p1", 0.), ("p2", 70.)] {
                let scale = 1. + keys(ms - delay, 420., &[-0.2]);
                layer(
                    name,
                    format!(r#"transform="translate(0 12) scale(1 {scale:.3}) translate(0 -12)""#),
                );
            }
        }
        Resume => layer("all", translate(keys(ms, 420., &[1.2]), 0.)),
        ThumbUp | ThumbDown => {
            let y = 1.1 * keys(ms, 300., &[-0.35]);
            layer("all", translate(0., y));
        }
        Notice => {
            let t = ms / 520.;
            let shift = translate(0.8 * (TAU * 7. * t).sin() * (PI * t).sin(), 0.);
            layer("stem", shift.clone());
            layer("dot", shift);
        }
    }
    svg
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn every_icon_renders_and_moves_in_gpui() {
        let renderer = gpui::SvgRenderer::new(Arc::new(Assets));
        for kind in IconKind::ALL {
            let path = kind.asset_path();
            let render = |bytes: &[u8]| renderer.render_single_frame(bytes, 0.25).unwrap();
            let rest = render(&Assets.load(path).unwrap().unwrap());
            let pixels = rest.as_bytes(0).unwrap();
            assert!(pixels.iter().any(|&v| v > 0), "empty icon: {path}");
            let mut moved = false;
            for frame in 0..(duration(kind) * 60).div_ceil(1000) {
                let image = render(sample(kind, frame as f32 * (1000. / 60.)).as_bytes());
                let animated = image.as_bytes(0).unwrap();
                assert_eq!(pixels.len(), animated.len(), "{path}");
                moved |= animated != pixels;
            }
            assert!(moved, "no motion: {path}");
        }
    }

    #[test]
    fn word_only_moves_the_open_arrow() {
        let peak = sample(IconKind::Word, 170.);
        let rest = peak.replace(r#"transform="translate(1.050 -1.050)""#, r#"class="arrow""#);
        assert_eq!(
            rest.as_bytes(),
            &*Assets.load(IconKind::Word.asset_path()).unwrap().unwrap()
        );
    }
}
