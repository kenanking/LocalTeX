use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, BoxShadow, Entity, PathBuilder, SharedString, canvas, div,
    linear_color_stop, linear_gradient, percentage, point, prelude::*, px, relative, rgb, rgba,
    svg,
};

use super::corners::ContinuousCorners;
use super::theme;
use super::widgets::IconKind;
use crate::i18n::t;
use crate::state::{AppState, ToastIcon, ToastSnapshot};

const TILE: f32 = 24.;

pub(super) fn overlay(
    offset: f32,
    snapshot: Option<ToastSnapshot>,
    state: Entity<AppState>,
    has_ink: bool,
    reduced: bool,
) -> AnyElement {
    let caption_h = if cfg!(target_os = "linux") {
        super::chrome::CAPTION_H
    } else {
        0.
    };
    let top = caption_h + super::chrome::TOOLBAR_H + offset + 12.;
    div()
        .id("toast-host")
        .role(gpui::Role::Status)
        .absolute()
        .top(px(top))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .px_4()
        .when_some(
            snapshot.filter(|s| !reduced || !s.leaving),
            |host, toast| {
                host.aria_label(toast.content.text.clone())
                    .child(card(toast, state, has_ink, reduced))
            },
        )
        .into_any_element()
}

fn card(toast: ToastSnapshot, state: Entity<AppState>, has_ink: bool, reduced: bool) -> AnyElement {
    let tile = icon_tile(&toast, reduced);
    let ToastSnapshot {
        id,
        revision,
        content,
        leaving,
        ..
    } = toast;
    let mut body = div()
        .flex()
        .items_center()
        .min_w_0()
        .gap_2()
        .child(tile)
        .child(
            div()
                .min_w_0()
                .text_sm()
                .line_height(px(20.))
                .text_color(rgb(theme::TEXT))
                .truncate()
                .child(content.text),
        );

    if let Some(action) = content.action {
        let click_state = state.clone();
        body = body.child(
            div()
                .id("toast-action")
                .role(gpui::Role::Button)
                .aria_label(action.label.clone())
                .flex_none()
                .h(px(TILE))
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(theme::ACCENT))
                .whitespace_nowrap()
                .continuous_hover(theme::RADIUS_CONTROL, Some(theme::accent_soft()))
                .when(!leaving, |d| {
                    d.focusable()
                        .tab_stop(true)
                        .focus_visible(theme::focus_ring)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            click_state
                                .update(cx, |state, cx| state.activate_toast_action(has_ink, cx));
                        })
                })
                .child(action.label),
        );
    }
    if content.close {
        let close_state = state.clone();
        body = body.child(
            div()
                .id("toast-close")
                .role(gpui::Role::Button)
                .aria_label(t("toast.dismiss"))
                .flex_none()
                .size(px(TILE))
                .flex()
                .items_center()
                .justify_center()
                .continuous_hover(theme::RADIUS_CONTROL, Some(theme::row_hover()))
                .when(!leaving, |d| {
                    d.focusable()
                        .tab_stop(true)
                        .focus_visible(theme::focus_ring)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            close_state.update(cx, |state, cx| state.dismiss_toast(cx));
                        })
                })
                .child(
                    svg()
                        .path(IconKind::Close.asset_path())
                        .size(px(14.))
                        .text_color(rgb(theme::MUTED)),
                ),
        );
    }

    let body = if revision > 1 && !reduced && !leaving {
        body.with_animation(
            SharedString::from(format!("toast-body-{id}-{revision}")),
            Animation::new(Duration::from_millis(240)).with_easing(gpui::ease_out_quint()),
            |d, p| d.relative().top(px(4. * (1. - p))).opacity(p),
        )
        .into_any_element()
    } else {
        body.into_any_element()
    };

    let mut row = div()
        .relative()
        .flex()
        .items_center()
        .h(px(40.))
        .px_2()
        .min_w_0()
        .max_w(px(500.))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(theme::BG_RAISED), 0.),
            linear_color_stop(rgb(0xf7f8fa), 1.),
        ))
        .border_1()
        .border_color(rgb(theme::BORDER).alpha(0.94))
        .continuous(theme::RADIUS_PANEL)
        .shadow(vec![
            BoxShadow::new(px(0.), px(16.), rgba(0x14141314).into()).blur_radius(px(36.)),
            BoxShadow::new(px(0.), px(3.), rgba(0x1414130d).into()).blur_radius(px(10.)),
        ])
        .child(body);

    if content.icon == ToastIcon::Check && !reduced && !leaving {
        let transparent = rgba(0xffffff00);
        let glint = rgba(0xffffffaa);
        let band = div().relative().flex().size_full().children(
            [(transparent, glint), (glint, transparent)].map(|(from, to)| {
                div().flex_1().h_full().bg(linear_gradient(
                    105.,
                    linear_color_stop(from, 0.),
                    linear_color_stop(to, 1.),
                ))
            }),
        );
        row = row.child(
            div()
                .absolute()
                .inset_1()
                .overflow_hidden()
                .child(band.with_animation(
                    SharedString::from(format!("toast-sheen-{id}-{revision}")),
                    Animation::new(Duration::from_millis(900)),
                    |d, p| {
                        d.left(relative(2. * p - 1.))
                            .opacity((p * 8.).min(1.) * (1. - p))
                    },
                )),
        );
    }

    if leaving {
        return row
            .with_animation(
                SharedString::from(format!("toast-leave-{id}")),
                Animation::new(Duration::from_millis(220)),
                |d, p| d.top(px(-4. * p)).opacity(1. - p),
            )
            .into_any_element();
    }

    let row = if reduced {
        row.into_any_element()
    } else {
        row.with_animation(
            SharedString::from(format!("toast-enter-{id}")),
            Animation::new(Duration::from_millis(460)).with_easing(gpui::ease_out_quint()),
            |d, p| d.top(px(-12. * (1. - p))).opacity((p * 4.).min(1.)),
        )
        .into_any_element()
    };
    div()
        .id(SharedString::from(format!("toast-hover-{id}")))
        .min_w_0()
        .max_w_full()
        .occlude()
        .on_hover(move |hovered, _, cx| {
            state.update(cx, |state, cx| state.set_toast_hovered(id, *hovered, cx));
        })
        .child(row)
        .into_any_element()
}

fn icon_tile(toast: &ToastSnapshot, reduced: bool) -> AnyElement {
    let tile = div()
        .flex_none()
        .size(px(TILE))
        .flex()
        .items_center()
        .justify_center();
    match toast.content.icon {
        ToastIcon::Check => tile
            .bg(theme::accent_soft())
            .continuous(theme::RADIUS_CONTROL)
            .child(
                svg()
                    .path(IconKind::Check.asset_path())
                    .size(px(14.))
                    .text_color(rgb(theme::ACCENT)),
            ),
        ToastIcon::Spinner => {
            let spinner = svg()
                .path("icons/spinner.svg")
                .size(px(TILE))
                .text_color(rgb(theme::ACCENT));
            if reduced {
                tile.child(spinner)
            } else {
                tile.child(spinner.with_animation(
                    "toast-spin",
                    Animation::new(Duration::from_millis(900)).repeat(),
                    |svg, p| svg.with_transformation(gpui::Transformation::rotate(percentage(p))),
                ))
            }
        }
        ToastIcon::Countdown => {
            let remaining = toast.remaining.as_secs_f32();
            let fraction = remaining / toast.content.duration.unwrap().as_secs_f32();
            tile.relative()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let r = px(10.);
                            let center = bounds.center();
                            let radii = point(r, r);
                            let top = center - point(px(0.), r);
                            for (portion, color) in
                                [(1., theme::BG_SUNKEN), (fraction, theme::ACCENT)]
                            {
                                let mut ring = PathBuilder::stroke(px(2.2));
                                ring.move_to(top);
                                let angle = std::f32::consts::PI * portion;
                                for a in [angle, angle * 2.] {
                                    ring.arc_to(
                                        radii,
                                        px(0.),
                                        false,
                                        true,
                                        center + point(r * a.sin(), -r * a.cos()),
                                    );
                                }
                                if let Ok(path) = ring.build() {
                                    window.paint_path(path, rgb(color));
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(theme::MUTED))
                .child((remaining.ceil() as u32).max(1).to_string())
        }
    }
    .into_any_element()
}
