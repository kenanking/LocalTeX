use gpui::{AnyElement, Entity, SharedString, div, prelude::*, px, relative, rgb, svg};

use super::super::theme;
use super::super::tooltip::Group;
use super::super::transfers::{bar, link, mb, model_button, model_name, phase_label, problem_hint};
use super::super::widgets::{
    Control, IconKind, ghost_btn, section_label, settings_card, settings_group,
};
use crate::download::Phase;
use crate::i18n::t;
use crate::ocr::packs::{OPENDOC_V2, Pack, SHIPPED, pack_date};
use crate::ocr::{ModelManifestState, ModelRuntimeState};
use crate::state::AppState;
use crate::state::ModelCheck;
use crate::sysmon::{SysSnapshot, fmt_bytes, fmt_used_total};
use crate::ui::corners::ContinuousCorners;

pub(super) fn system_page(snap: &SysSnapshot, models: AnyElement) -> impl IntoElement + use<> {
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
}

pub(super) fn model_group(state: Entity<AppState>, cx: &gpui::App) -> AnyElement {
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
    let hint = match check {
        _ if !models.managed() => Some(t("model.custom")),
        ModelCheck::Checking => Some(t("model.checking_updates")),
        ModelCheck::Failed => Some(t("model.check_failed")),
        _ if models.needs_review() => Some(t("model.update_found")),
        ModelCheck::Checked
            if installed == Pack::ALL.len()
                && Pack::ALL.into_iter().all(|p| !models.has_update(p)) =>
        {
            Some(t("model.current"))
        }
        _ => None,
    };
    let mut rows: Vec<AnyElement> = Pack::ALL
        .into_iter()
        .map(|pack| {
            let job = models.job(pack);
            let have = models.available(pack);
            let update = models.has_update(pack);
            let phase = job.transfer.phase;
            let (name, icon, hint_key, declared, observed, runtime, detail) = match pack {
                Pack::Screen => (
                    "OpenDoc",
                    IconKind::Corners,
                    "model.screen_use",
                    info.opendoc_pack(),
                    info.opendoc_observed_pack(),
                    info.opendoc_runtime(),
                    info.opendoc_runtime_detail(),
                ),
                Pack::Ink => (
                    "Handwriting",
                    IconKind::Draw,
                    "model.ink_use",
                    info.handwriting_pack(),
                    info.handwriting_observed_pack(),
                    info.handwriting_runtime(),
                    info.handwriting_runtime_detail(),
                ),
            };
            let pack_id = info.pack_id(pack).filter(|_| have);
            let version = pack_id.map(model_version);
            let mut subtitle = format!("{name} · {}", version.unwrap_or_else(|| t(hint_key)));
            if !update && let Some(hash) = pack_id.and_then(pack_short_hash) {
                subtitle.push_str(&format!(" · {hash}"));
            }
            if update {
                subtitle.push_str(&format!(" → {}", model_version(&job.target.id)));
            }
            let verified =
                phase == Phase::Idle && !update && have && runtime == ModelRuntimeState::Verified;
            let (label, color) = match phase {
                Phase::Idle if update => (t("model.update_available"), theme::ACCENT),
                Phase::Idle if have => match runtime {
                    ModelRuntimeState::Verified => (t("model.verified"), theme::MUTED),
                    ModelRuntimeState::Mismatch => (t("model.mismatch"), theme::DANGER),
                    ModelRuntimeState::Declared => (t("model.declared"), theme::MUTED),
                    ModelRuntimeState::Checking => (t("model.checking"), theme::MUTED),
                    ModelRuntimeState::Unstamped => (t("model.unstamped"), theme::MUTED),
                },
                Phase::Idle => (String::new(), theme::MUTED),
                Phase::Failed(_) => (phase_label(phase), theme::DANGER),
                Phase::Paused => (phase_label(phase), theme::MUTED),
                _ => (phase_label(phase), theme::ACCENT),
            };
            let size = if have && !update {
                mb(info.bytes[pack as usize])
            } else {
                mb(job.target.size)
            };
            let identity = pack_identity(have, declared, observed);
            let tip = pack_tooltip(&identity, detail);
            let text_col = div()
                .id(SharedString::from(format!("model-row-{}", pack.name())))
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
                        .when(verified, |d| {
                            d.child(
                                svg()
                                    .path(IconKind::Check.asset_path())
                                    .size(px(12.))
                                    .text_color(rgb(theme::OK)),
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
                );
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
                        .min_h(px(40.))
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(px(30.))
                                .bg(rgb(theme::BG_RAISED))
                                .border_1()
                                .border_color(gpui::rgba(0x14141314))
                                .continuous(theme::RADIUS_CONTROL)
                                .child(
                                    svg()
                                        .path(icon.asset_path())
                                        .size(px(16.))
                                        .text_color(rgb(theme::TEXT)),
                                ),
                        )
                        .child(if have {
                            Control::info(text_col, Group::Models, tip).into_any_element()
                        } else {
                            text_col.into_any_element()
                        })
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

    let manifest = t(match info.manifest() {
        ModelManifestState::Loaded => "model.manifest_loaded",
        ModelManifestState::Missing => "model.manifest_missing",
        ModelManifestState::Invalid => "model.manifest_invalid",
    });
    let shared_root = info.root(Pack::Ink) == info.root(Pack::Screen);
    for pack in Pack::ALL {
        if pack == Pack::Ink && shared_root {
            continue;
        }
        let root_path = info.root(pack).to_path_buf();
        let path_str = root_path.display().to_string();
        rows.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .m(px(-12.))
                .px_3()
                .py_2()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::rgba(0xeae8e27a))
                        .when(shared_root || pack == Pack::Ink, |d| {
                            d.top(-theme::RADIUS_CARD).continuous(theme::RADIUS_CARD)
                        }),
                )
                .child(
                    svg()
                        .path(IconKind::Folder.asset_path())
                        .size(px(13.))
                        .flex_shrink_0()
                        .text_color(rgb(theme::MUTED)),
                )
                .child(
                    div().flex_1().min_w_0().child(Control::info(
                        div()
                            .id(SharedString::from(format!("path-{}", pack.name())))
                            .text_xs()
                            .font_family(theme::SOURCE_FONT)
                            .text_color(rgb(theme::MUTED))
                            .text_ellipsis()
                            .child(path_str.clone()),
                        Group::Path,
                        format!("{manifest} · {path_str}"),
                    )),
                )
                .child(ghost_btn(
                    SharedString::from(format!("open-models-{}", pack.name())),
                    t("model.open_folder"),
                    true,
                    move |_, cx| {
                        cx.reveal_path(&root_path);
                    },
                ))
                .into_any_element(),
        );
    }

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
                                state.update(cx, |s, cx| s.check_models(false, cx));
                            },
                        ))
                    },
                ),
        )
        .child(settings_card(rows))
        .when_some(hint, |d, text| {
            d.child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(rgb(if check == ModelCheck::Failed {
                        theme::DANGER
                    } else {
                        theme::MUTED
                    }))
                    .child(text),
            )
        })
        .into_any_element()
}

fn pack_short_hash(id: &str) -> Option<&str> {
    let tail = id.rsplit('_').next()?;
    ((6..=12).contains(&tail.len()) && tail.bytes().all(|b| b.is_ascii_hexdigit())).then_some(tail)
}

fn model_version(id: &str) -> String {
    if let Some(date) = pack_date(id) {
        let generation = if id == OPENDOC_V2.id {
            "V2 · "
        } else if id == SHIPPED[Pack::Screen as usize].id {
            "V4 · "
        } else {
            ""
        };
        format!("{generation}{}.{}.{}", &date[..4], &date[4..6], &date[6..])
    } else {
        id.to_owned()
    }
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
