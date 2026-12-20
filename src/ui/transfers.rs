use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Entity, SharedString, Window, div, img,
    prelude::*, px, relative, rgb, svg,
};

use super::main_window::MainWindow;
use super::settings::SettingsTab;
use super::theme;
use super::widgets::{IconKind, action_btn, ghost_btn};
use crate::download::{Phase, Problem, Transfer};
use crate::i18n::t;
use crate::ocr::packs::Pack;
use crate::state::AppState;
use crate::ui::corners::ContinuousCorners;

pub(super) const MODEL_BANNER_H: f32 = 72.;

pub(super) fn mb(bytes: u64) -> String {
    let amount = format!("{:.1}", bytes as f64 / 1_000_000.);
    format!("{} MB", amount.strip_suffix(".0").unwrap_or(&amount))
}

pub(super) fn phase_label(phase: Phase) -> String {
    t(match phase {
        Phase::Idle => "transfer.download",
        Phase::Downloading => "transfer.downloading",
        Phase::Pausing => "transfer.pausing",
        Phase::Paused => "transfer.paused",
        Phase::Verifying => "transfer.verifying",
        Phase::Installing => "transfer.installing",
        Phase::Failed(Problem::Integrity) => "transfer.invalid",
        Phase::Failed(Problem::Install) => "transfer.install_failed",
        Phase::Failed(_) => "transfer.interrupted",
    })
}

pub(super) fn problem_hint(problem: Problem) -> String {
    t(match problem {
        Problem::Network => "transfer.connection",
        Problem::Integrity => "transfer.corrupt",
        Problem::Space => "transfer.space",
        Problem::Write => "transfer.write",
        Problem::Install => "transfer.install_error",
    })
}

pub(super) fn percent(received: u64, total: u64) -> String {
    format!("{}%", (received * 100 / total).min(100))
}

pub(super) fn bar(id: &str, transfer: &Transfer, total: u64) -> Option<AnyElement> {
    if transfer.phase == Phase::Idle || (transfer.received == 0 && !transfer.phase.busy()) {
        return None;
    }
    let progress = percent(transfer.received, total);
    let end = (transfer.received as f32 / total as f32).min(1.);
    let start = if transfer.phase == Phase::Downloading {
        (transfer.previous as f32 / total as f32).min(end)
    } else {
        end
    };
    let color = if transfer.phase.busy() {
        theme::ACCENT
    } else {
        theme::SEG_NEUTRAL
    };
    let label = format!("{} / {}", mb(transfer.received), mb(total));
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .id(SharedString::from(format!("{id}-bar")))
                    .role(gpui::Role::ProgressIndicator)
                    .aria_label(format!("{label} · {progress}"))
                    .w_full()
                    .h(px(5.))
                    .rounded_full()
                    .bg(rgb(theme::BORDER))
                    .overflow_hidden()
                    .child(div().h_full().rounded_full().bg(rgb(color)).with_animation(
                        SharedString::from(format!("{id}-{}", transfer.received)),
                        Animation::new(Duration::from_millis(95)),
                        move |d, delta| d.w(relative(start + (end - start) * delta)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(theme::MUTED))
                    .child(label)
                    .child(div().text_color(rgb(theme::ACCENT)).child(progress)),
            )
            .into_any_element(),
    )
}

pub(super) fn link(
    id: &'static str,
    label: String,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut button = ghost_btn(id, label, true, on_click);
    button.element = button.element.text_color(rgb(theme::ACCENT));
    button
}

pub(super) fn transfer_btn(
    id: impl Into<SharedString>,
    transfer: &Transfer,
    initial: String,
    primary: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let (label, icon, filled) = match transfer.phase {
        Phase::Idle => (initial, primary.then_some(IconKind::Save), primary),
        Phase::Downloading => (t("transfer.pause"), Some(IconKind::Pause), false),
        Phase::Paused => (t("transfer.resume"), Some(IconKind::Resume), primary),
        Phase::Failed(Problem::Network) if transfer.received > 0 => {
            (t("transfer.resume"), Some(IconKind::Resume), primary)
        }
        Phase::Failed(Problem::Integrity) => (t("transfer.again"), Some(IconKind::Reset), primary),
        Phase::Failed(_) => (t("transfer.retry"), Some(IconKind::Reset), primary),
        _ => return None,
    };
    let mut button = action_btn(id, label, icon, filled, true, on_click);
    button.element = button
        .element
        .h(px(if filled { 36. } else { 32. }))
        .flex_shrink_0()
        .whitespace_nowrap();
    Some(button.into_any_element())
}

pub(super) fn model_name(pack: Pack) -> String {
    t(match pack {
        Pack::Screen => "model.screen",
        Pack::Ink => "model.ink",
    })
}

pub(super) fn model_button(
    state: Entity<AppState>,
    pack: Pack,
    home: bool,
    cx: &App,
) -> Option<AnyElement> {
    let models = &state.read(cx).models;
    let job = models.job(pack);
    let update = models.has_update(pack);
    if !models.managed() || (models.available(pack) && !update) {
        return None;
    }
    let label = if home {
        let key = match pack {
            Pack::Screen => "model.get_screen",
            Pack::Ink => "model.get_ink",
        };
        format!("{}  ·  {}", t(key), mb(job.target.size))
    } else if update {
        t("transfer.update")
    } else {
        t("transfer.download")
    };
    transfer_btn(
        format!("get-{}", pack.name()),
        &job.transfer,
        label,
        home || update,
        {
            let state = state.clone();
            move |_, cx| state.update(cx, |s, cx| s.model_action(pack, cx))
        },
    )
}

impl MainWindow {
    pub(super) fn shows_model_banner(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.selected().is_some()
            && state.models.info.is_some()
            && !state.models.available(Pack::Screen)
    }

    pub(super) fn model_prompt(&self, pack: Pack, compact: bool, cx: &Context<Self>) -> gpui::Div {
        let models = &self.state.read(cx).models;
        let job = models.job(pack);
        let phase = job.transfer.phase;
        let checking = models.info.is_none();
        let title = match phase {
            Phase::Idle => model_name(pack),
            Phase::Downloading => t(match pack {
                Pack::Screen => "model.downloading_screen",
                Pack::Ink => "model.downloading_ink",
            }),
            _ => format!("{} · {}", model_name(pack), phase_label(phase)),
        };
        let hint = match phase {
            _ if checking => t("model.inspect"),
            _ if !models.managed() => t("model.custom"),
            Phase::Idle => t(match pack {
                Pack::Screen => "model.screen_help",
                Pack::Ink => "model.ink_help",
            }),
            Phase::Failed(problem) => problem_hint(problem),
            Phase::Paused => t("transfer.progress_saved"),
            _ => t("transfer.background"),
        };
        let entity = cx.entity();
        let tile_size = if compact { 54. } else { 68. };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(if compact { 8. } else { 12. }))
            .bg(rgb(theme::BG_RAISED))
            .child(match pack {
                Pack::Screen => img(crate::icon::app_tile_image())
                    .size(px(tile_size))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element(),
                Pack::Ink => div()
                    .size(px(tile_size - 4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::accent_soft())
                    .continuous(theme::RADIUS_GROUP)
                    .child(
                        svg()
                            .path(IconKind::Draw.asset_path())
                            .size(px(28.))
                            .text_color(rgb(theme::ACCENT)),
                    )
                    .into_any_element(),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT))
                            .child(title),
                    )
                    .child(div().text_sm().text_color(rgb(theme::MUTED)).child(hint)),
            )
            .when(!checking, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .max_w(px(356.))
                        .px_3()
                        .mt_1()
                        .children(bar(pack.name(), &job.transfer, job.target.size))
                        .children(model_button(self.state.clone(), pack, true, cx))
                        .child(link(
                            "manage-models",
                            format!("{}  ›", t("model.manage")),
                            move |window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.open_tab(SettingsTab::System, window, cx)
                                });
                            },
                        )),
                )
            })
    }

    pub(super) fn model_banner(&self, width: f32, cx: &Context<Self>) -> gpui::Div {
        let models = &self.state.read(cx).models;
        let job = models.job(Pack::Screen);
        let label = if job.transfer.phase == Phase::Idle {
            t("model.need_screen")
        } else {
            phase_label(job.transfer.phase)
        };
        let compact = width < 440.;
        let mut hint = match job.transfer.phase {
            Phase::Failed(problem) => problem_hint(problem),
            _ if !models.managed() => t("model.custom"),
            _ if compact => t("model.history_short"),
            _ => t("model.history"),
        };
        if job.transfer.phase != Phase::Idle && job.transfer.received > 0 {
            hint = format!(
                "{} / {} · {}",
                mb(job.transfer.received),
                mb(job.target.size),
                percent(job.transfer.received, job.target.size)
            );
        }
        let state = self.state.clone();
        let idle = job.transfer.phase == Phase::Idle;
        let action = if idle && models.managed() {
            let mut button = action_btn(
                "history-get-screen",
                t("transfer.download"),
                Some(IconKind::Save),
                false,
                true,
                move |_, cx| state.update(cx, |s, cx| s.model_action(Pack::Screen, cx)),
            );
            button.element = button
                .element
                .h(px(if compact { 24. } else { 32. }))
                .px_2()
                .text_xs()
                .whitespace_nowrap();
            Some(button.into_any_element())
        } else {
            model_button(state, Pack::Screen, false, cx)
        };
        let size = || {
            div()
                .flex_none()
                .text_xs()
                .line_height(px(12.))
                .text_color(rgb(theme::MUTED))
                .child(mb(job.target.size))
        };
        let show_size = idle && models.managed();
        div().h(px(MODEL_BANNER_H)).flex_none().px_3().py_2().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .size_full()
                .bg(rgb(theme::BG_EDITOR))
                .continuous(theme::RADIUS_PANEL)
                .when(width >= 496., |d| {
                    d.child(
                        div()
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(theme::accent_soft())
                            .continuous(theme::RADIUS_CONTROL)
                            .child(
                                svg()
                                    .path(IconKind::Snip.asset_path())
                                    .size(px(16.))
                                    .text_color(rgb(theme::ACCENT)),
                            ),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_xs()
                        .line_height(px(16.))
                        .text_color(rgb(theme::MUTED))
                        .child(
                            div()
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::TEXT))
                                .child(label),
                        )
                        .child(div().truncate().child(hint)),
                )
                .when(!compact && show_size, |d| d.child(size()))
                .when_some(action, |d, action| {
                    d.child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .child(action)
                            .when(compact && show_size, |d| d.child(size())),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_numbers_are_decimal_and_never_round_up_to_complete() {
        assert_eq!(mb(223630055), "223.6 MB");
        assert_eq!(mb(20248824), "20.2 MB");
        assert_eq!(percent(99999, 100000), "99%");
        assert_eq!(percent(100000, 100000), "100%");
    }
}
