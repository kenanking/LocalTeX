use gpui::{
    AnyElement, App, Entity, FocusHandle, MouseButton, SharedString, Window, div, prelude::*, px,
    rgb, svg,
};

use super::super::corners::ContinuousCorners;
use super::super::theme;
use super::super::widgets::{
    IconKind, btn, seg_item_enabled, segmented, setting_row, settings_group,
};
use super::SettingsPane;
use crate::i18n::t;
use crate::state::{AppState, ExportScope};

pub(super) fn page(
    settings: Entity<SettingsPane>,
    state: Entity<AppState>,
    scope: ExportScope,
    cx: &App,
) -> impl IntoElement + use<> {
    let (wrong, correct, unrated) = state.read(cx).feedback_counts();
    let snip_count = state.read(cx).snip_count();
    let ram_only = state.read(cx).is_ram_only();
    let scope = if wrong == 0 {
        ExportScope::AllSnips
    } else {
        scope
    };
    let marks = div().flex().items_center().gap_3().children(
        [
            (wrong, "settings.mark_wrong", theme::DANGER),
            (correct, "settings.mark_correct", theme::OK),
            (unrated, "settings.mark_unrated", theme::TRACK_OFF),
        ]
        .map(|(count, key, color)| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .whitespace_nowrap()
                .text_xs()
                .text_color(rgb(theme::MUTED))
                .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
                .child(format!("{count} {}", t(key)))
        }),
    );

    let scopes = [
        (
            "export-scope-wrong",
            "settings.wrong_samples",
            ExportScope::WrongSamples,
        ),
        (
            "export-scope-all",
            "settings.all_snips",
            ExportScope::AllSnips,
        ),
    ];
    let picker = segmented(scopes.map(|(id, key, choice)| {
        let settings = settings.clone();
        let enabled = choice != ExportScope::WrongSamples || wrong > 0;
        seg_item_enabled(id, t(key), scope == choice, enabled, move |_, cx| {
            settings.update(cx, |pane, cx| {
                pane.export_scope = choice;
                cx.notify();
            });
        })
    }));
    let controls = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(204.)).child(picker))
        .child(btn(
            "export-dataset",
            t("settings.export_button"),
            true,
            snip_count > 0 && !ram_only,
            move |_, cx| {
                state.update(cx, |state, cx| state.prompt_export_dataset(scope, cx));
            },
        ));
    let dataset = settings_group(
        t("settings.dataset"),
        vec![
            setting_row(t("settings.collected_marks"), "", marks).into_any_element(),
            setting_row(
                t("settings.export_dataset"),
                t("settings.export_dataset_hint"),
                controls,
            )
            .into_any_element(),
        ],
    );
    let mut library_rows = Vec::new();
    if ram_only {
        library_rows.push(ram_only_library_row());
    }
    library_rows.push(
        setting_row(
            t("settings.library_clear"),
            t("settings.wipe_hint"),
            wipe_btn(settings, snip_count > 0),
        )
        .into_any_element(),
    );

    div()
        .flex()
        .flex_col()
        .gap_4()
        .w_full()
        .min_w_0()
        .child(
            div().flex().flex_col().gap_2().child(dataset).child(
                div()
                    .flex()
                    .items_center()
                    .px_1()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(theme::MUTED))
                    .child(
                        svg()
                            .path(IconKind::Shield.asset_path())
                            .size(px(14.))
                            .flex_shrink_0()
                            .text_color(rgb(theme::MUTED)),
                    )
                    .child(t("settings.export_privacy")),
            ),
        )
        .child(settings_group(t("settings.library"), library_rows))
}

fn ram_only_library_row() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(theme::TEXT))
                .child(t("settings.ram_only_title")),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::MUTED))
                .whitespace_normal()
                .child(t("settings.ram_only_body")),
        )
        .into_any_element()
}

fn wipe_btn(settings: Entity<SettingsPane>, enabled: bool) -> impl IntoElement {
    let label = t("settings.delete_all_snips");
    div()
        .id("wipe-library")
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .focus_visible(theme::focus_ring)
        .h(px(28.))
        .px_3()
        .flex()
        .items_center()
        .border_1()
        .border_color(gpui::rgba(0xb4231847))
        .bg(theme::danger_soft())
        .continuous(theme::RADIUS_CONTROL)
        .text_color(rgb(theme::DANGER))
        .text_xs()
        .whitespace_nowrap()
        .when(!enabled, |d| d.opacity(0.45))
        .when(enabled, |d| {
            d.focusable()
                .tab_stop(true)
                .cursor_pointer()
                .hover(|d| d.opacity(0.8))
                .on_click(move |_, window, cx| {
                    settings.update(cx, |pane, cx| pane.show_wipe_confirmation(window, cx));
                })
        })
        .child(label)
}

pub(crate) fn wipe_confirmation(
    state: Entity<AppState>,
    settings: Entity<SettingsPane>,
    snip_count: usize,
    cancel_focus: FocusHandle,
    progress: f32,
    window: &Window,
) -> AnyElement {
    let title = if snip_count == 1 {
        t("settings.delete_this_snip_q")
    } else {
        rust_i18n::t!("settings.delete_all_snips_q", n = format_count(snip_count)).into_owned()
    };
    let delete_label = if snip_count == 1 {
        t("settings.delete_snip")
    } else {
        rust_i18n::t!("settings.delete_n_snips", n = format_count(snip_count)).into_owned()
    };
    let cancel_focused = cancel_focus.is_focused(window);
    let settings_for_scrim = settings.clone();
    let settings_for_cancel = settings.clone();
    let settings_for_delete = settings.clone();

    div()
        .id("wipe-confirmation-scrim")
        .opacity((progress * 1.6).min(1.))
        .absolute()
        .inset_0()
        .p_4()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::overlay_scrim())
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            settings_for_scrim.update(cx, |pane, cx| pane.dismiss_wipe_confirmation(cx));
        })
        .child(
            div()
                .id("wipe-confirmation-dialog")
                .relative()
                .top(px(6. * (1. - progress)))
                .w(px(360.))
                .max_w_full()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(0xd5d5db))
                .bg(rgb(theme::BG_RAISED))
                .continuous(theme::RADIUS_CARD)
                .shadow_lg()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .p_3()
                        .flex()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .size(px(34.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_1()
                                .border_color(rgb(0xf2c9c5))
                                .bg(theme::danger_soft())
                                .continuous(theme::RADIUS_CONTROL)
                                .child(
                                    svg()
                                        .path("icons/delete.svg")
                                        .size(px(17.))
                                        .text_color(rgb(theme::DANGER)),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .mb_1()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::TEXT))
                                        .child(SharedString::from(title)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::MUTED))
                                        .whitespace_normal()
                                        .child(t("settings.wipe_body")),
                                ),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .border_t_1()
                        .border_color(rgb(theme::BORDER))
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .top(-theme::RADIUS_CARD)
                                .bg(rgb(theme::BG))
                                .continuous(theme::RADIUS_CARD),
                        )
                        .child(
                            div()
                                .id("wipe-confirmation-cancel")
                                .track_focus(&cancel_focus)
                                .h(px(30.))
                                .px_3()
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_1()
                                .border_color(rgb(if cancel_focused {
                                    theme::ACCENT
                                } else {
                                    0xd5d5db
                                }))
                                .bg(rgb(theme::BG_RAISED))
                                .text_sm()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .cursor_pointer()
                                .continuous_hover(theme::RADIUS_CONTROL, Some(theme::row_hover()))
                                .on_click(move |_, _, cx| {
                                    settings_for_cancel
                                        .update(cx, |pane, cx| pane.dismiss_wipe_confirmation(cx));
                                })
                                .child(t("settings.cancel")),
                        )
                        .child(
                            div()
                                .id("wipe-confirmation-delete")
                                .h(px(30.))
                                .px_3()
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_1()
                                .border_color(rgb(0xb91c1c))
                                .bg(rgb(theme::DANGER))
                                .continuous(theme::RADIUS_CONTROL)
                                .text_color(rgb(theme::ON_ACCENT))
                                .text_sm()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(|d| d.opacity(0.88))
                                .on_click(move |_, _, cx| {
                                    settings_for_delete
                                        .update(cx, |pane, cx| pane.dismiss_wipe_confirmation(cx));
                                    state.update(cx, |state, cx| state.wipe_library(cx));
                                })
                                .child(SharedString::from(delete_label)),
                        ),
                ),
        )
        .into_any_element()
}

fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(digit);
    }
    formatted
}

#[cfg(test)]
mod tests {
    use super::format_count;

    #[test]
    fn dialog_count_uses_grouping_separators() {
        assert_eq!(format_count(1), "1");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_248), "1,248");
        assert_eq!(format_count(1_000_000), "1,000,000");
    }
}
