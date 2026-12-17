use gpui::{
    AnyElement, Entity, FocusHandle, MouseButton, SharedString, Window, div, prelude::*, px,
    relative, rgb, svg,
};

use super::super::icon_motion::IconButton;
use super::super::theme;
use super::super::tooltip::{Group, Tip, Tooltip};
use super::super::transfers::{bar, link, mb, model_button, model_name, phase_label, problem_hint};
use super::super::widgets::{Control, IconKind, section_label, settings_card, settings_group};
use super::SettingsPane;
use crate::download::Phase;
use crate::i18n::t;
use crate::ocr::packs::{Pack, pack_date};
use crate::ocr::{ModelInfo, ModelManifestState, ModelRuntimeState};
use crate::state::AppState;
use crate::state::ModelCheck;
use crate::sysmon::{SysSnapshot, fmt_bytes, fmt_used_total};
use crate::ui::corners::ContinuousCorners;

pub(super) fn system_page(
    settings: Entity<SettingsPane>,
    snap: &SysSnapshot,
    models: AnyElement,
    snip_count: usize,
    ram_only: bool,
) -> impl IntoElement + use<> {
    let mem_label = match (snap.mem_used, snap.mem_total) {
        (Some(used), Some(total)) => fmt_used_total(used, total),
        _ => "—".into(),
    };
    let memory = match (snap.mem_used, snap.mem_total) {
        (Some(used), Some(total)) => {
            let rss = snap.app_rss.unwrap_or(0).min(used);
            composition_block(
                Group::Memory,
                t("settings.memory"),
                mem_label,
                total,
                vec![
                    (
                        "set-mem-sys",
                        t("settings.legend_system"),
                        used - rss,
                        theme::SEG_NEUTRAL,
                    ),
                    ("set-mem-app", "LocalTeX".into(), rss, theme::ACCENT),
                ],
            )
        }
        _ => stat_line(t("settings.memory"), None, mem_label),
    };

    let mut panel = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .w_full()
        .min_w_0()
        .child(cpu_line(snap))
        .child(memory);

    if let Some(disk) = &snap.disk {
        panel = panel.child(hairline());
        if let (Some(total), Some(free)) = (disk.drive_total, disk.drive_free) {
            let used_frac = (total - free.min(total)) as f32 / total.max(1) as f32;
            panel = panel.child(stat_line(
                t("settings.data_drive"),
                Some(used_frac),
                rust_i18n::t!(
                    "settings.drive_usage",
                    percent = format!("{:.0}", used_frac * 100.),
                    free = fmt_bytes(free)
                )
                .into_owned(),
            ));
        }
        panel = panel.child(composition_block(
            Group::Disk,
            t("settings.app_data"),
            fmt_bytes(disk.app_footprint()),
            disk.app_footprint(),
            vec![
                (
                    "set-disk-models",
                    t("settings.models"),
                    disk.models,
                    theme::ACCENT,
                ),
                ("set-disk-snips", t("settings.snips"), disk.snips, theme::OK),
                (
                    "set-disk-bin",
                    t("settings.binary"),
                    disk.binary,
                    theme::WARN,
                ),
            ],
        ));
    } else {
        panel = panel.child(hairline()).child(stat_row_shell(
            t("settings.storage"),
            div().into_any_element(),
            t("settings.measuring"),
        ));
    }

    div()
        .flex()
        .flex_col()
        .gap_4()
        .w_full()
        .min_w_0()
        .child(models)
        .child(settings_group(
            t("settings.this_machine"),
            vec![panel.into_any_element()],
        ))
        .child(settings_group(t("settings.library"), {
            let mut rows = Vec::new();
            if ram_only {
                rows.push(ram_only_library_row());
            }
            rows.push(wipe_library_row(settings, snip_count));
            rows
        }))
}

pub(super) fn model_group(
    settings: Entity<SettingsPane>,
    state: Entity<AppState>,
    expanded: bool,
    window: &mut Window,
    cx: &gpui::App,
) -> AnyElement {
    let models = &state.read(cx).models;
    let Some(info) = &models.info else {
        return settings_group(
            t("settings.ocr_models"),
            vec![div().text_sm().child(t("model.inspect")).into_any_element()],
        )
        .into_any_element();
    };
    let installed = Pack::ALL.iter().filter(|&&p| models.available(p)).count();
    let check = models.check;
    let hint = t(match check {
        _ if !models.managed() => "model.custom",
        ModelCheck::Checking => "model.checking_updates",
        ModelCheck::Failed => "model.check_failed",
        ModelCheck::Checked if models.jobs.iter().any(|j| j.update) => "model.update_found",
        ModelCheck::Checked => "model.current",
        _ if installed == 2 => "model.reused",
        _ => "model.local",
    });
    let rows = Pack::ALL
        .into_iter()
        .map(|pack| {
            let job = models.job(pack);
            let have = models.available(pack);
            let phase = job.transfer.phase;
            let (name, icon, hint_key) = match pack {
                Pack::Screen => ("OpenDoc", IconKind::Corners, "model.screen_use"),
                Pack::Ink => ("Handwriting", IconKind::Draw, "model.ink_use"),
            };
            let version = info.pack_id(pack).filter(|_| have).map(model_version);
            let mut subtitle = format!("{name} · {}", version.unwrap_or_else(|| t(hint_key)));
            if job.update {
                subtitle.push_str(&format!(" → {}", model_version(&job.target.id)));
            }
            let (label, color) = match phase {
                Phase::Idle if job.update => (t("model.update_available"), theme::ACCENT),
                Phase::Idle if have => (t("model.installed"), theme::OK),
                Phase::Idle => (String::new(), theme::MUTED),
                Phase::Failed(_) => (phase_label(phase), theme::DANGER),
                Phase::Paused => (phase_label(phase), theme::MUTED),
                _ => (phase_label(phase), theme::ACCENT),
            };
            let size = if have && !job.update {
                rust_i18n::t!("model.occupies", size = mb(info.bytes[pack as usize])).into_owned()
            } else {
                mb(job.target.size)
            };
            div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .min_h(px(46.))
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(px(32.))
                                .bg(rgb(theme::BG_RAISED))
                                .border_1()
                                .border_color(rgb(theme::BORDER))
                                .continuous(theme::RADIUS_CONTROL)
                                .child(
                                    svg()
                                        .path(icon.asset_path())
                                        .size(px(18.))
                                        .text_color(rgb(theme::TEXT)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(rgb(theme::TEXT))
                                                .child(model_name(pack)),
                                        )
                                        .when(color == theme::OK, |d| {
                                            d.child(
                                                svg()
                                                    .path(IconKind::Check.asset_path())
                                                    .size(px(12.))
                                                    .text_color(rgb(color)),
                                            )
                                        })
                                        .child(status_text(label, color)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::MUTED))
                                        .text_ellipsis()
                                        .child(subtitle),
                                ),
                        )
                        .when(phase == Phase::Idle && (have || models.managed()), |d| {
                            d.child(div().text_xs().text_color(rgb(theme::MUTED)).child(size))
                        })
                        .children(model_button(state.clone(), pack, false, cx)),
                )
                .children(bar(pack.name(), &job.transfer, job.target.size))
                .when_some(
                    match phase {
                        Phase::Failed(p) => Some(p),
                        _ => None,
                    },
                    |d, issue| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::DANGER))
                                .child(problem_hint(issue)),
                        )
                    },
                )
                .into_any_element()
        })
        .collect();
    let (progress, details) =
        super::motion::disclosure("model-disclosure", expanded, window, cx, || {
            let manifest = t(match info.manifest() {
                ModelManifestState::Loaded => "model.manifest_loaded",
                ModelManifestState::Missing => "model.manifest_missing",
                ModelManifestState::Invalid => "model.manifest_invalid",
            });
            let mut details = div()
                .flex()
                .flex_col()
                .px_1()
                .gap_2()
                .min_w_0()
                .child(model_pack_list(info));
            for pack in Pack::ALL {
                if pack == Pack::Ink && info.root(pack) == info.root(Pack::Screen) {
                    continue;
                }
                let path = info.root(pack).display().to_string();
                details = details.child(
                    div()
                        .id(SharedString::from(format!("path-{}", pack.name())))
                        .text_xs()
                        .text_color(rgb(theme::MUTED))
                        .text_ellipsis()
                        .child(path.clone())
                        .map(|d| Control::info(d, Group::Path, format!("{manifest} · {path}"))),
                );
            }
            details
        });
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .h(px(24.))
                .justify_between()
                .pl_1()
                .child(section_label(t("settings.ocr_models")))
                .when(
                    installed > 0
                        && models.managed()
                        && !models.busy()
                        && check != ModelCheck::Checking,
                    |d| {
                        let state = state.clone();
                        d.child(link(
                            "check-model-updates",
                            t("model.check_updates"),
                            move |_, cx| {
                                state.update(cx, |s, cx| s.check_models(cx));
                            },
                        ))
                    },
                ),
        )
        .child(settings_card(rows))
        .child(
            div()
                .mt_1()
                .px_1()
                .text_xs()
                .text_color(rgb(if check == ModelCheck::Failed {
                    theme::DANGER
                } else {
                    theme::MUTED
                }))
                .child(hint),
        )
        .child(div().flex().child(super::disclosure_button(
            "model-details",
            t("model.details"),
            progress,
            theme::MUTED,
            move |_, cx| {
                settings.update(cx, |s, cx| {
                    s.models_expanded = !s.models_expanded;
                    cx.notify();
                });
            },
        )))
        .children(details)
        .into_any_element()
}

fn model_version(id: &str) -> String {
    if let Some(date) = pack_date(id) {
        format!("{}.{}.{}", &date[..4], &date[4..6], &date[6..])
    } else {
        id.to_owned()
    }
}

fn model_pack_list(models: &ModelInfo) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(pack_line(
            "pack-opendoc",
            "OpenDoc",
            models.opendoc_available(),
            models.opendoc_pack(),
            models.opendoc_observed_pack(),
            models.opendoc_runtime(),
            models.opendoc_runtime_detail(),
        ))
        .child(pack_line(
            "pack-handwriting",
            "Handwriting",
            models.handwriting_available(),
            models.handwriting_pack(),
            models.handwriting_observed_pack(),
            models.handwriting_runtime(),
            models.handwriting_runtime_detail(),
        ))
        .into_any_element()
}

fn pack_line(
    id: &'static str,
    name: &'static str,
    available: bool,
    declared: Option<&str>,
    observed: Option<&str>,
    runtime: ModelRuntimeState,
    detail: Option<&str>,
) -> impl IntoElement + use<> {
    let (label, color) = if !available {
        (t("settings.missing"), theme::DANGER)
    } else {
        (
            t(match runtime {
                ModelRuntimeState::Declared => "model.declared",
                ModelRuntimeState::Checking => "model.checking",
                ModelRuntimeState::Verified => "model.verified",
                ModelRuntimeState::Unstamped => "model.unstamped",
                ModelRuntimeState::Mismatch => "model.mismatch",
            }),
            match runtime {
                ModelRuntimeState::Verified => theme::OK,
                ModelRuntimeState::Mismatch => theme::DANGER,
                ModelRuntimeState::Declared
                | ModelRuntimeState::Checking
                | ModelRuntimeState::Unstamped => theme::WARN,
            },
        )
    };
    let identity = pack_identity(available, declared, observed);
    let tip = SharedString::from(pack_tooltip(&identity, detail));
    let text = gpui::StyledText::new(identity.clone());
    let layout = text.layout().clone();
    let has_detail = detail.is_some_and(|s| !s.is_empty());
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
        .child(
            div()
                .w(px(92.))
                .flex_shrink_0()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(rgb(theme::TEXT))
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .text_xs()
                .font_family("monospace")
                .text_color(rgb(theme::MUTED))
                .child(text),
        )
        .child(status_text(label, color))
        .map(|d| {
            if !has_detail && !available {
                return d.into_any_element();
            }
            IconButton::plain(
                d.role(gpui::Role::Group)
                    .aria_label(name)
                    .aria_description(tip.clone())
                    .focus_visible(theme::focus_ring),
                true,
            )
            .tip(Tip::new(Group::Models, move |cx| {
                (has_detail || layout.text() != identity)
                    .then(|| cx.new(|_| Tooltip::new(tip.clone())))
            }))
            .into_any_element()
        })
}

fn pack_identity(available: bool, declared: Option<&str>, observed: Option<&str>) -> String {
    if !available {
        return t("settings.files_missing");
    }
    match (declared, observed) {
        (Some(declared), Some(observed)) if declared != observed => {
            format!("{declared} ≠ {observed}")
        }
        (Some(declared), _) => declared.to_string(),
        (None, Some(observed)) => observed.to_string(),
        (None, None) => t("settings.version_unavailable"),
    }
}

fn pack_tooltip(id: &str, detail: Option<&str>) -> String {
    match detail {
        Some(detail) if !detail.is_empty() => format!("{id} · {detail}"),
        _ => id.to_string(),
    }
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

fn wipe_library_row(settings: Entity<SettingsPane>, snip_count: usize) -> AnyElement {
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
                .child(t("settings.delete_all_snips")),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::MUTED))
                .whitespace_normal()
                .child(t("settings.wipe_hint")),
        )
        .child(wipe_btn(settings, snip_count > 0))
        .into_any_element()
}

fn wipe_btn(settings: Entity<SettingsPane>, enabled: bool) -> impl IntoElement {
    div()
        .relative()
        .h(px(28.))
        .px_3()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(rgb(0xfecaca))
        .bg(theme::danger_soft())
        .continuous(theme::RADIUS_CONTROL)
        .text_color(rgb(theme::DANGER))
        .when(!enabled, |d| d.opacity(0.45))
        .child(
            div()
                .id("wipe-library")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .when(enabled, |d| {
                    d.cursor_pointer().on_click(move |_, window, cx| {
                        settings.update(cx, |pane, cx| pane.show_wipe_confirmation(window, cx));
                    })
                }),
        )
        .child(
            div()
                .text_sm()
                .whitespace_nowrap()
                .child(t("settings.delete_all_snips")),
        )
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

fn status_text(label: impl Into<SharedString>, color: u32) -> AnyElement {
    let label = label.into();
    div()
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(label)
        .into_any_element()
}

const STAT_LABEL_W: f32 = 64.0;
const STAT_VALUE_W: f32 = 128.0;
const BAR_H: f32 = 6.0;

fn stat_row_shell(label: impl Into<SharedString>, viz: AnyElement, value: String) -> AnyElement {
    let label = label.into();
    div()
        .flex()
        .items_center()
        .gap_3()
        .h(px(18.))
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(STAT_LABEL_W))
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(theme::MUTED))
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(viz))
        .child(
            div()
                .w(px(STAT_VALUE_W))
                .flex_shrink_0()
                .text_xs()
                .text_right()
                .whitespace_nowrap()
                .text_color(rgb(theme::TEXT))
                .child(SharedString::from(value)),
        )
        .into_any_element()
}

fn stat_line(label: impl Into<SharedString>, frac: Option<f32>, value: String) -> AnyElement {
    stat_row_shell(
        label,
        div()
            .w_full()
            .h(px(BAR_H))
            .rounded_full()
            .bg(rgb(theme::BG_SUNKEN))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(frac.unwrap_or(0.0).clamp(0.0, 1.0)))
                    .rounded_full()
                    .bg(rgb(theme::ACCENT)),
            )
            .into_any_element(),
        value,
    )
}

fn cpu_line(snap: &SysSnapshot) -> AnyElement {
    let hist = &snap.cpu_hist;
    let mut graph = div().id("cpu-spark").w_full().h(px(18.)).flex().gap_1();
    let tip = rust_i18n::t!(
        "settings.cpu_history",
        n = crate::sysmon::CPU_HIST_LEN as u64 * crate::sysmon::SAMPLE_INTERVAL.as_millis() as u64
            / 1000
    )
    .into_owned();
    // Full-height slots give the flex_1 bars a shared baseline.
    for _ in hist.len()..crate::sysmon::CPU_HIST_LEN {
        graph = graph.child(spark_slot(1., theme::ACCENT));
    }
    for &v in hist {
        let h = (v / 100. * 17.).clamp(1., 17.);
        graph = graph.child(spark_slot(h, cpu_color(v)));
    }
    stat_row_shell(
        t("settings.cpu"),
        Control::info(graph, Group::Cpu, tip).into_any_element(),
        snap.cpu_pct
            .map(|p| format!("{p:.0}%"))
            .unwrap_or_else(|| "—".into()),
    )
}

fn spark_slot(h: f32, color: u32) -> AnyElement {
    div()
        .flex_1()
        .h_full()
        .flex()
        .flex_col()
        .justify_end()
        .child(div().w_full().h(px(h)).bg(rgb(color)))
        .into_any_element()
}

fn cpu_color(pct: f32) -> u32 {
    if pct >= 85.0 {
        theme::DANGER
    } else if pct >= 50.0 {
        theme::WARN
    } else {
        theme::ACCENT
    }
}

fn hairline() -> AnyElement {
    div()
        .h(px(1.))
        .w_full()
        .bg(rgb(theme::BORDER))
        .into_any_element()
}

fn composition_block(
    group: Group,
    row_label: impl Into<SharedString>,
    value: String,
    denom: u64,
    segs: Vec<(&'static str, String, u64, u32)>,
) -> AnyElement {
    let denom = denom.max(1) as f32;
    let cap = px(BAR_H / 2.);
    // GPUI clips overflow to a rectangle. Round the end segments to match the track.
    let visible: Vec<_> = segs
        .into_iter()
        .filter(|(_, _, bytes, _)| *bytes > 0)
        .collect();
    let last = visible.len().saturating_sub(1);
    let mut bar = div()
        .w_full()
        .h(px(BAR_H))
        .rounded_full()
        .overflow_hidden()
        .flex()
        .bg(rgb(theme::BG_SUNKEN));
    let mut legend = div().flex().items_center().gap_3().min_w_0();
    for (i, (id, label, bytes, color)) in visible.into_iter().enumerate() {
        bar = bar.child(
            div()
                .id(id)
                .h_full()
                .w(relative(bytes as f32 / denom))
                .min_w(px(3.))
                .when(i == 0, |d| d.rounded_l(cap))
                .when(i == last, |d| d.rounded_r(cap))
                .bg(rgb(color))
                .map(|d| Control::info(d, group, format!("{label} — {}", fmt_bytes(bytes)))),
        );
        legend = legend.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
                .child(
                    div()
                        .text_xs()
                        .whitespace_nowrap()
                        .text_color(rgb(theme::MUTED))
                        .child(format!("{label} {}", fmt_bytes(bytes))),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w_full()
        .min_w_0()
        .child(stat_row_shell(row_label, bar.into_any_element(), value))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .pl(px(STAT_LABEL_W + 12.))
                .child(legend),
        )
        .into_any_element()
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
