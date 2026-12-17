use gpui::{AnyElement, App, Entity, Window, div, img, prelude::*, px, rgb, svg};

use super::{SettingsPane, SettingsTab};
use crate::download::Phase;
use crate::i18n::t;
use crate::prefs::UpdateMode;
use crate::state::AppState;
use crate::ui::corners::ContinuousCorners;
use crate::ui::icon_motion::IconButton;
use crate::ui::motion;
use crate::ui::theme;
use crate::ui::tooltip::Group;
use crate::ui::transfers::{bar, link, mb, phase_label, problem_hint, transfer_btn};
use crate::ui::widgets::{
    Control, IconKind, action_btn, ghost_btn, setting_row, settings_card, settings_group, switch,
};
use crate::update::{Package, Status, Updater, VERSION, check_error};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");

pub(super) fn page(
    settings: Entity<SettingsPane>,
    state: Entity<AppState>,
    expanded: Option<bool>,
    has_ink: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let small = window.viewport_size().width < px(650.);
    let commit = env!("LOCALTEX_GIT_COMMIT");
    let os = if cfg!(target_os = "windows") {
        "Windows"
    } else {
        "Linux"
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "ARM64",
        arch => arch,
    };
    let mut version = format!("{} {VERSION} · {os} {arch}", t("update.version"));
    if !commit.is_empty() {
        version.push_str(&format!(" · {}", &commit[..7.min(commit.len())]));
    }
    let header = div()
        .flex()
        .items_center()
        .gap_3()
        .px_1()
        .child(img(crate::icon::app_tile_image()).size(px(if small { 44. } else { 54. })))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(if small { 18. } else { 21. }))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("LocalTeX"),
                )
                .child(
                    div()
                        .id("app-version")
                        .text_xs()
                        .text_color(rgb(theme::MUTED))
                        .text_ellipsis()
                        .child(version.clone())
                        .map(|d| {
                            Control::info(
                                d,
                                Group::Single,
                                if commit.is_empty() {
                                    format!("{version}\n{}", t("settings.git_unavailable_tip"))
                                } else {
                                    format!(
                                        "{} {VERSION} · {os} {arch}\n{commit}",
                                        t("update.version")
                                    )
                                },
                            )
                        }),
                ),
        )
        .child(ghost_btn("about-license", "MIT License", true, |_, cx| {
            cx.open_url(&format!("{REPO}/blob/main/LICENSE"));
        }));
    let mode = state.read(cx).prefs.update_mode;
    let compact = window.viewport_size().height < px(480.);
    let enabled = mode != UpdateMode::Manual;
    let download = mode == UpdateMode::Download;
    let preference = |id: &'static str, title: &'static str, hint, checked, next| {
        let state = state.clone();
        setting_row(
            t(title),
            t(hint),
            switch(id, t(title), checked, move |_, cx| {
                state.update(cx, |app, cx| app.set_update_mode(next, cx));
            }),
        )
    };
    let options = div()
        .flex()
        .flex_col()
        .gap(px(if compact { 8. } else { 16. }))
        .child(preference(
            "pref-update-check",
            "update.auto_check",
            "update.auto_check_hint",
            enabled,
            if enabled {
                UpdateMode::Manual
            } else {
                UpdateMode::Check
            },
        ))
        .when(enabled, |d| {
            d.child(preference(
                "pref-update-download",
                "update.auto_download",
                "update.auto_download_hint",
                download,
                if download {
                    UpdateMode::Check
                } else {
                    UpdateMode::Download
                },
            ))
        });
    let rows = vec![
        update_card(
            settings,
            state,
            expanded.unwrap_or(!small),
            has_ink,
            window,
            cx,
        ),
        options.into_any_element(),
    ];
    div()
        .flex()
        .flex_col()
        .gap(px(if compact { 8. } else { 16. }))
        .w_full()
        .min_w_0()
        .when(!small, |d| d.pt_2())
        .child(header)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(settings_card(rows))
                .child(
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
                        .child(div().flex_1().min_w_0().child(t("update.privacy"))),
                ),
        )
        .child(settings_group(
            t("update.links"),
            vec![
                external(
                    "about-releases",
                    "update.release",
                    IconKind::Release,
                    "releases",
                    window,
                    cx,
                ),
                external(
                    "about-issues",
                    "update.issue",
                    IconKind::Notice,
                    "issues/new",
                    window,
                    cx,
                ),
            ],
        ))
}

fn external(
    id: &'static str,
    title: &str,
    icon: IconKind,
    path: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let hover = window.use_keyed_state(id, cx, |_, _| false);
    let hovered = *hover.read(cx) && !window.last_input_was_touch();
    let progress = motion::value(
        id,
        f32::from(hovered),
        if hovered { 120. } else { 90. },
        window,
        cx,
    );
    let color = theme::row_hover();
    let label = t(title);
    let element = div()
        .id(id)
        .accessibility_id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_stop(true)
        .focus_visible(theme::focus_ring)
        .cursor_pointer()
        .w_full()
        .h(px(40.))
        .flex()
        .items_center()
        .gap_2()
        .pl(px(14.))
        .pr(px(6.))
        .text_sm()
        .text_color(rgb(theme::TEXT))
        .bg(color.alpha(color.a * progress))
        .continuous(theme::RADIUS_GROUP)
        .on_click(move |_, _, cx| cx.open_url(&format!("{REPO}/{path}")));
    let button = IconButton::new(element, true, move |d, frame| {
        d.child(frame.svg(icon).size(px(16.)).text_color(rgb(theme::TEXT)))
            .child(div().flex_1().child(label))
            .child(
                frame
                    .svg(IconKind::External)
                    .size(px(14.))
                    .text_color(rgb(theme::MUTED)),
            )
    });
    // Inset the link 6px horizontally and 4px vertically inside the card's 12px padding.
    div()
        .id(id)
        .mx(px(-6.))
        .my(px(-8.))
        .on_hover(move |over, _, cx| {
            hover.update(cx, |hover, cx| {
                *hover = *over;
                cx.notify();
            });
        })
        .child(button)
        .into_any_element()
}

fn message(updater: &Updater) -> (String, String, u32) {
    match updater.status {
        Status::Idle => (t("update.title"), t("update.intro"), theme::TEXT),
        Status::Checking => (t("update.checking"), t("update.intro"), theme::TEXT),
        Status::Current => (t("update.current"), t("update.no_newer"), theme::OK),
        Status::Updated => (
            rust_i18n::t!("update.done", version = VERSION).into_owned(),
            t("update.kept"),
            theme::OK,
        ),
        Status::CheckFailed(problem) => {
            (t("update.failed"), t(check_error(problem)), theme::DANGER)
        }
        Status::Available => {
            let target = updater.target.as_ref().unwrap();
            let version = &target.version;
            let package = t(match target.package {
                Package::Setup => "update.package_setup",
                Package::Zip => "update.package_zip",
                Package::AppImage => "update.package_appimage",
                Package::Deb => "update.package_deb",
                Package::Tar => "update.package_tar",
            });
            let details = format!("{package} · {} · {}", mb(target.size), t("update.light"));
            match updater.transfer.phase {
                Phase::Idle => (
                    rust_i18n::t!("update.found", version = version).into_owned(),
                    details,
                    theme::TEXT,
                ),
                Phase::Downloading => (
                    rust_i18n::t!("update.downloading", version = version).into_owned(),
                    t("update.keep_working"),
                    theme::TEXT,
                ),
                Phase::Failed(p) => (
                    phase_label(updater.transfer.phase),
                    problem_hint(p),
                    theme::DANGER,
                ),
                phase => (
                    format!("{} · {version}", phase_label(phase)),
                    details,
                    theme::TEXT,
                ),
            }
        }
        Status::Ready => {
            let update = updater.target.as_ref().unwrap();
            let hint = match update.package {
                Package::Setup | Package::AppImage => "update.restart_hint",
                Package::Deb => "update.deb_hint",
                _ => "update.extract_hint",
            };
            (
                rust_i18n::t!("update.ready", version = &update.version).into_owned(),
                t(hint),
                theme::OK,
            )
        }
        Status::InstallFailed if updater.target.as_ref().unwrap().package == Package::AppImage => (
            t("transfer.install_failed"),
            t("update.appimage_failed"),
            theme::DANGER,
        ),
        Status::InstallFailed => (
            t("transfer.install_failed"),
            rust_i18n::t!("update.finish_failed", version = VERSION).into_owned(),
            theme::DANGER,
        ),
        Status::Installing if updater.target.as_ref().unwrap().package.restarts() => {
            (t("transfer.installing"), t("update.saving"), theme::TEXT)
        }
        Status::Installing => (t("transfer.verifying"), t("update.handoff"), theme::TEXT),
    }
}

fn update_card(
    settings: Entity<SettingsPane>,
    state: Entity<AppState>,
    expanded: bool,
    has_ink: bool,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    let app = state.read(cx);
    let updater = &app.updater;
    let ready = matches!(updater.status, Status::Ready | Status::InstallFailed);
    let block = if ready {
        app.update_blocker(has_ink)
    } else {
        None
    };
    let (title, hint, color) = if updater.status == Status::Ready && block.is_some() {
        let version = &updater.target.as_ref().unwrap().version;
        (
            rust_i18n::t!("update.downloaded", version = version).into_owned(),
            t("update.restart_hint"),
            theme::TEXT,
        )
    } else {
        message(updater)
    };
    let mut row = div()
        .flex()
        .items_center()
        .gap_3()
        .w_full()
        .min_w_0()
        .py_1()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(color))
                        .when(color != theme::TEXT, |d| {
                            d.child(
                                svg()
                                    .path(if color == theme::OK {
                                        "icons/check.svg"
                                    } else {
                                        "icons/notice.svg"
                                    })
                                    .size(px(16.))
                                    .text_color(rgb(color)),
                            )
                        })
                        .child(title),
                )
                .child(div().text_xs().text_color(rgb(theme::MUTED)).child(hint)),
        );

    let action = state.clone();
    row = match updater.status {
        Status::Available => row.children(transfer_btn(
            "app-download",
            &updater.transfer,
            t("update.download"),
            true,
            move |_, cx| action.update(cx, |app, cx| app.download_update(false, cx)),
        )),
        Status::Ready | Status::InstallFailed => {
            let package = updater.target.as_ref().unwrap().package;
            let label = if package.restarts() && updater.status == Status::InstallFailed {
                "update.retry"
            } else {
                package.action_label()
            };
            let mut button = action_btn(
                "app-install",
                t(label),
                None,
                true,
                block.is_none(),
                move |_, cx| {
                    action.update(cx, |app, cx| app.install_update(has_ink, cx));
                },
            );
            button.element = button
                .element
                .h(px(32.))
                .whitespace_nowrap()
                .flex_shrink_0()
                .when(block.is_some(), |d| {
                    d.bg(rgb(theme::ACCENT)).text_color(rgb(theme::ON_ACCENT))
                });
            let later = state.clone();
            row.child(ghost_btn(
                "app-later",
                t("update.later"),
                true,
                move |window, cx| {
                    later.update(cx, |app, cx| app.defer_update(cx));
                    window.dispatch_action(Box::new(crate::actions::CloseSheet), cx);
                },
            ))
            .child(button)
        }
        Status::Installing => row,
        status => {
            let label = match status {
                Status::Current | Status::Updated => "update.recheck",
                Status::CheckFailed(_) => "transfer.retry",
                _ => "update.check",
            };
            let mut button = action_btn(
                "app-check",
                t(label),
                None,
                matches!(status, Status::Idle | Status::CheckFailed(_)),
                status != Status::Checking,
                move |_, cx| action.update(cx, |app, cx| app.check_for_updates(false, cx)),
            );
            button.element = button
                .element
                .h(px(32.))
                .whitespace_nowrap()
                .flex_shrink_0();
            row.child(button)
        }
    };

    let mut content = div()
        .flex()
        .flex_col()
        .gap_3()
        .min_w_0()
        .w_full()
        .child(row);
    if let Some(block) = block {
        let pane = settings.clone();
        content = content.child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .text_xs()
                .text_color(rgb(theme::WARN))
                .child(
                    svg()
                        .path("icons/notice.svg")
                        .size(px(14.))
                        .text_color(rgb(theme::WARN)),
                )
                .child(div().flex_1().child(t(block)))
                .when(block == "update.wait_models", |d| {
                    d.child(link(
                        "app-system",
                        t("update.go_system"),
                        move |window, cx| {
                            pane.update(cx, |pane, cx| pane.select_tab(SettingsTab::System, cx));
                            window.focus(&pane.read(cx).focus.clone(), cx);
                        },
                    ))
                }),
        );
    }
    if let Some(target) = &updater.target
        && (updater.status == Status::Available || ready)
    {
        content = content.children(bar("app", &updater.transfer, target.size));
        let label = rust_i18n::t!("update.notes", version = &target.version);
        let (progress, details) =
            super::motion::disclosure("release-disclosure", expanded, window, cx, || {
                let mut details = div().flex().flex_col().gap_1();
                let mut lines = target
                    .notes
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && !line.starts_with('#'))
                    .peekable();
                if lines.peek().is_none() {
                    let tag = target.version.clone();
                    details = details.child(link(
                        "release-details",
                        t("update.release"),
                        move |_, cx| {
                            cx.open_url(&format!("{REPO}/releases/tag/v{tag}"));
                        },
                    ));
                }
                for line in lines.take(4) {
                    let line = line
                        .trim_start_matches(['-', '*', ' '])
                        .split(" by @")
                        .next()
                        .unwrap_or(line);
                    details = details.child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .child(format!(
                                " •  {}",
                                line.chars().take(200).collect::<String>()
                            )),
                    );
                }
                details
            });
        let notes = div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(rgb(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(super::disclosure_button(
                        "app-notes",
                        label.to_string(),
                        progress,
                        theme::ACCENT,
                        move |_, cx| {
                            settings.update(cx, |pane, cx| {
                                pane.notes_expanded = Some(!expanded);
                                cx.notify();
                            });
                        },
                    ))
                    .when(!updater.transfer.phase.busy(), |d| {
                        d.child(link("app-recheck", t("update.recheck"), move |_, cx| {
                            state.update(cx, |app, cx| app.check_for_updates(false, cx));
                        }))
                    }),
            );
        content = content.child(notes.children(details));
    }
    content.into_any_element()
}
