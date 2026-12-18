use gpui::{
    AnyElement, Context, Entity, MouseButton, ObjectFit, SharedString, Window, div, img,
    prelude::*, px, rgb,
};
#[cfg(target_os = "linux")]
use gpui::{Bounds, CursorStyle, Decorations, HitboxBehavior, canvas};
#[cfg(any(test, target_os = "linux"))]
use gpui::{Pixels, Point, ResizeEdge, Size, Tiling, point};

use super::corners::ContinuousCorners;
use super::icon_motion::IconButton;
use super::main_window::{MainWindow, View};
use super::theme;
use super::tooltip::{Group, Tip};
use super::widgets::{IconKind, action_btn, ghost_btn, icon_btn, status_dot};
use crate::doc::DocStatus;
use crate::download::Phase;
use crate::i18n::t;
use crate::keymap::{self, ShortcutId};
use crate::ocr::EngineStatus;
use crate::ocr::packs::Pack;
use crate::state::AppState;
use crate::update::{Package, Status};

pub(crate) const CAPTION_H: f32 = 32.0;
pub(crate) const TOOLBAR_H: f32 = 44.0;
pub(crate) const FOOTER_H: f32 = 28.0;

struct ToolbarState {
    capturing: bool,
    has_selected: bool,
    can_open_docx: bool,
    capture_tip: String,
    view: View,
    state: Entity<AppState>,
}

fn footer_height(reminder: bool) -> f32 {
    if reminder { 44.0 } else { FOOTER_H }
}

pub(crate) fn workspace_height(viewport_h: f32, reminder: bool) -> f32 {
    let caption_h = if cfg!(target_os = "linux") {
        CAPTION_H
    } else {
        0.0
    };
    (viewport_h - caption_h - TOOLBAR_H - footer_height(reminder)).max(0.0)
}

impl MainWindow {
    pub(crate) fn render_topbar(
        &self,
        capturing: bool,
        has_selected: bool,
        can_open_docx: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = self.state.clone();
        let capture_tip = {
            let over = &self.state.read(cx).prefs.shortcuts;
            let label = t(keymap::spec(ShortcutId::Capture).label);
            match keymap::effective(over, ShortcutId::Capture) {
                Some(chord) => format!("{label}  {}", keymap::chips(&chord).join("+")),
                None => label,
            }
        };
        let view = self.view.clone();

        div()
            .flex()
            .flex_col()
            .w_full()
            .when(cfg!(target_os = "linux"), |chrome| {
                chrome.child(self.render_caption(window))
            })
            .child(self.render_toolbar(
                ToolbarState {
                    capturing,
                    has_selected,
                    can_open_docx,
                    capture_tip,
                    view,
                    state,
                },
                cx,
            ))
    }

    fn render_caption(&self, window: &Window) -> impl IntoElement + use<> {
        let maximize = if window.is_maximized() {
            t("chrome.restore")
        } else {
            t("chrome.maximize")
        };
        let close_state = self.state.clone();
        let minimize_state = self.state.clone();
        // Move only after the pointer actually travels. Starting a compositor
        // move on mouse-down swallows the second click of a title-bar double-click.
        let pending_move = self.caption_pending_move.clone();
        div()
            .id("window-caption")
            .flex()
            .items_center()
            .h(px(CAPTION_H))
            .pl_3()
            .bg(rgb(theme::BG))
            .on_mouse_down(MouseButton::Left, {
                let pending_move = pending_move.clone();
                move |event, window, _| {
                    if event.click_count >= 2 {
                        pending_move.set(false);
                        window.zoom_window();
                        return;
                    }
                    pending_move.set(true);
                }
            })
            .on_mouse_up(MouseButton::Left, {
                let pending_move = pending_move.clone();
                move |_, _, _| pending_move.set(false)
            })
            .on_mouse_move({
                let pending_move = pending_move.clone();
                move |event, window, _| {
                    if pending_move.get() && event.dragging() {
                        pending_move.set(false);
                        window.start_window_move();
                    }
                }
            })
            .child(
                div()
                    .id("window-title")
                    .pr_2()
                    .h(px(CAPTION_H))
                    .flex()
                    .items_center()
                    .text_sm()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(theme::TEXT))
                    .child(
                        img(crate::icon::app_tile_image())
                            .size(px(18.))
                            .mr_2()
                            .rounded(theme::RADIUS_TAG)
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(crate::identity::APP_NAME),
            )
            .child(div().flex_1())
            .child(
                IconButton::plain(
                    window_control("window-minimize", false, move |window, cx| {
                        minimize_state.update(cx, |state, cx| {
                            state.minimize_main(window, cx);
                        });
                    })
                    .child(div().w(px(11.)).h(px(1.)).bg(rgb(theme::TEXT)))
                    .aria_label(t("chrome.minimize")),
                    true,
                )
                .tip(Tip::text(Group::Caption, t("chrome.minimize"))),
            )
            .child(
                IconButton::plain(
                    window_control("window-maximize", false, |window, _| window.zoom_window())
                        .child(
                            div()
                                .size(px(10.))
                                .border_1()
                                .border_color(rgb(theme::TEXT)),
                        )
                        .aria_label(maximize.clone()),
                    true,
                )
                .tip(Tip::text(Group::Caption, maximize)),
            )
            .child(
                IconButton::new(
                    window_control("window-close", true, move |window, cx| {
                        let action = close_state.read(cx).prefs.close_action;
                        close_state.update(cx, |state, cx| {
                            state.handle_main_close(action, window, cx);
                        });
                    })
                    .aria_label(t("chrome.close")),
                    true,
                    |d, frame| {
                        d.child(
                            frame
                                .svg(IconKind::Close)
                                .size(px(14.))
                                .text_color(rgb(theme::TEXT))
                                .group_hover("window-close", |s| {
                                    s.text_color(rgb(theme::ON_ACCENT))
                                }),
                        )
                    },
                )
                .tip(Tip::text(Group::Caption, t("chrome.close"))),
            )
    }

    fn render_toolbar(
        &self,
        toolbar: ToolbarState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ToolbarState {
            capturing,
            has_selected,
            can_open_docx,
            capture_tip,
            view,
            state,
        } = toolbar;
        let editing = matches!(view, View::Library) && self.source_panel.open;
        let can_edit = editing
            || (matches!(view, View::Library)
                && state
                    .read(cx)
                    .selected_doc()
                    .is_some_and(|doc| doc.has_ready_blocks()));
        let tools = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .bg(rgb(theme::BG_SUNKEN))
            .continuous(px(10.))
            .child(icon_btn(
                "topbar-home",
                IconKind::Library,
                t("chrome.library"),
                matches!(view, View::Library),
                true,
                {
                    let entity = cx.entity();
                    move |_, cx| {
                        entity.update(cx, |this, cx| this.dismiss_sheet(cx));
                    }
                },
            ))
            .child(div().w(px(1.)).h(px(14.)).mx_1().bg(rgb(theme::BORDER)))
            .child(icon_btn(
                "tool-snip",
                IconKind::Snip,
                capture_tip,
                false,
                !capturing,
                {
                    let entity = cx.entity();
                    move |_, cx| {
                        entity.update(cx, |this, cx| {
                            this.dismiss_sheet(cx);
                            this.state.update(cx, |s, cx| s.request_capture(cx));
                        });
                    }
                },
            ))
            .child(icon_btn(
                "tool-upload",
                IconKind::Upload,
                t("chrome.upload_tip"),
                false,
                !capturing,
                {
                    let state = state.clone();
                    move |_, cx| {
                        state.update(cx, |s, cx| s.request_upload(cx));
                    }
                },
            ))
            .child(icon_btn(
                "tool-paste",
                IconKind::Paste,
                t("chrome.paste_tip"),
                false,
                !capturing,
                {
                    let entity = cx.entity();
                    move |_, cx| {
                        entity.update(cx, |this, cx| {
                            this.dismiss_sheet(cx);
                            this.state.update(cx, |s, cx| s.request_paste(cx));
                        });
                    }
                },
            ))
            .child(icon_btn(
                "tool-draw",
                IconKind::Draw,
                t("chrome.draw_tip"),
                matches!(view, View::Draw),
                !capturing,
                {
                    let entity = cx.entity();
                    move |window, cx| {
                        entity.update(cx, |this, cx| this.toggle_draw(window, cx));
                    }
                },
            ))
            .child(div().w(px(1.)).h(px(14.)).mx_1().bg(rgb(theme::BORDER)))
            .child(icon_btn(
                "edit-source",
                IconKind::Source,
                format!("{}  Ctrl+E", t("detail.edit_source")),
                editing,
                can_edit,
                {
                    let entity = cx.entity();
                    move |window, cx| {
                        entity.update(cx, |this, cx| {
                            this.set_source_open(!this.source_panel.open, window, cx);
                        });
                    }
                },
            ))
            .child(icon_btn(
                "tool-word",
                IconKind::Word,
                t("chrome.open_word"),
                false,
                can_open_docx,
                {
                    let state = state.clone();
                    move |_, cx| {
                        state.update(cx, |s, cx| s.open_docx_selected(cx));
                    }
                },
            ));
        div()
            .flex()
            .items_center()
            .h(px(TOOLBAR_H))
            .px_3()
            .bg(rgb(theme::BG))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .child(div().w(px(64.)).h(px(32.)))
            .child(div().flex_1())
            .child(tools)
            .child(div().flex_1())
            .child(
                div()
                    .w(px(64.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(icon_btn(
                        "tool-delete",
                        IconKind::Delete,
                        t("chrome.delete_tip"),
                        false,
                        has_selected && matches!(view, View::Library),
                        {
                            let state = state.clone();
                            move |_, cx| {
                                state.update(cx, |s, cx| s.delete_selected(cx));
                            }
                        },
                    ))
                    .child(icon_btn(
                        "tool-settings",
                        IconKind::Settings,
                        t("chrome.settings_tip"),
                        matches!(view, View::Settings),
                        true,
                        {
                            let entity = cx.entity();
                            move |window, cx| {
                                entity.update(cx, |this, cx| this.toggle_settings(window, cx));
                            }
                        },
                    )),
            )
    }

    pub(crate) fn render_footer(
        &self,
        status_kind: theme::StatusKind,
        status_label: String,
        reminder: Option<(String, Package)>,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        use theme::StatusKind;
        let state = self.state.read(cx);
        let drawing = matches!(self.view, View::Draw);
        let current = if drawing { Pack::Ink } else { Pack::Screen };
        let phase = state.models.job(current).transfer.phase;
        let (status_kind, status_label) =
            if !matches!(status_kind, StatusKind::Error | StatusKind::Busy) && phase != Phase::Idle
            {
                (
                    transfer_status(phase),
                    format!(
                        "{} · {}",
                        super::transfers::model_name(current),
                        super::transfers::phase_label(phase)
                    ),
                )
            } else if drawing && !state.is_bootstrapping() && state.error_message().is_none() {
                if state.models.available(Pack::Ink) {
                    ready_library_status(state.is_ram_only())
                } else {
                    (theme::StatusKind::Idle, t("model.need_ink"))
                }
            } else {
                (status_kind, status_label)
            };
        let model = Pack::ALL.into_iter().find(|&p| {
            state.models.job(p).transfer.phase.busy()
                && (p != current
                    || (matches!(self.view, View::Library) && state.models.available(p)))
        });
        let about = matches!(self.view, View::Settings) && self.settings.read(cx).showing_about();
        let updater = &state.updater;
        let update_status = match updater.status {
            Status::Ready
                if about && let Some(block) = state.update_blocker(self.board.has_ink()) =>
            {
                let key = if block == "update.wait_models" {
                    "update.footer_wait"
                } else {
                    "update.footer_saved"
                };
                Some((StatusKind::Busy, t(key)))
            }
            Status::Ready => Some((StatusKind::Ready, t("update.footer_ready"))),
            Status::InstallFailed => Some((StatusKind::Error, t("transfer.install_failed"))),
            Status::CheckFailed(_) if about => Some((StatusKind::Error, t("update.failed"))),
            Status::Checking if about => Some((StatusKind::Busy, t("update.checking"))),
            Status::Installing if about => Some((StatusKind::Busy, t("transfer.verifying"))),
            Status::Available if updater.transfer.phase == Phase::Idle => {
                Some((StatusKind::Ready, t("update.footer_available")))
            }
            Status::Available if updater.transfer.phase != Phase::Idle => {
                let phase = updater.transfer.phase;
                let mut label = format!(
                    "{} · {}",
                    t("update.footer"),
                    super::transfers::phase_label(phase)
                );
                if updater.transfer.received > 0 {
                    label.push(' ');
                    label.push_str(&super::transfers::percent(
                        updater.transfer.received,
                        updater.target.as_ref().unwrap().size,
                    ));
                }
                Some((transfer_status(phase), label))
            }
            _ => None,
        };
        let (status_kind, status_label) = if about && state.error_message().is_none() {
            update_status.clone().unwrap_or((status_kind, status_label))
        } else {
            (status_kind, status_label)
        };
        let mut change = None;
        if matches!(self.view, View::Library)
            && self
                .intake
                .as_ref()
                .is_none_or(|batch| batch.counts.single_image())
            && let Some(doc) = state.selected_doc()
        {
            if matches!(doc.status, DocStatus::Recognizing)
                && let Some(frame) = &self.preview.draft
            {
                change = frame.correction.as_ref();
            } else if let Some((id, revision, text)) = &self.preview.correction
                && (*id, *revision) == (doc.id, doc.revision)
            {
                change = Some(text);
            }
        }
        let open_update = cx.entity();
        let main = cx.entity();
        let compact = reminder.is_some() && window.viewport_size().width < px(620.);
        div()
            .flex()
            .items_center()
            .h(px(footer_height(reminder.is_some())))
            .flex_shrink_0()
            .px_4()
            .gap_2()
            .bg(rgb(theme::BG))
            .border_t_1()
            .border_color(rgb(theme::BORDER))
            .when(compact, |d| d.child(status_dot(StatusKind::Ready)))
            .when(!compact, |d| {
                d.child(status_dot(status_kind)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_ellipsis()
                        .text_color(rgb(theme::MUTED))
                        .child(SharedString::from(status_label)),
                )
            })
            .when_some(change, |d, text| {
                d.child(
                    div()
                        .max_w(px(f32::from(window.viewport_size().width) * 0.55))
                        .text_xs()
                        .text_ellipsis()
                        .text_color(rgb(theme::ACCENT))
                        .bg(theme::accent_soft())
                        .px_1()
                        .rounded(theme::RADIUS_TAG)
                        .child(SharedString::from(text.clone())),
                )
            })
            .when_some(model, |d, pack| {
                let job = state.models.job(pack);
                let label = format!(
                    "{} · {} {}",
                    super::transfers::model_name(pack),
                    super::transfers::phase_label(job.transfer.phase),
                    super::transfers::percent(job.transfer.received, job.target.size)
                );
                d.child(super::transfers::link(
                    "model-status",
                    label,
                    move |window, cx| {
                        main.update(cx, |this, cx| {
                            this.open_tab(super::settings::SettingsTab::System, window, cx)
                        });
                    },
                ))
            })
            .when_some(
                update_status.filter(|_| !about && reminder.is_none()),
                |d, (_, label)| {
                    d.child(super::transfers::link(
                        "update-status",
                        label,
                        move |window, cx| {
                            open_update.update(cx, |this, cx| this.open_about(window, cx));
                        },
                    ))
                },
            )
            .when_some(reminder, |d, (version, package)| {
                let details = cx.entity();
                let later = self.state.clone();
                let install = self.state.clone();
                let has_ink = self.board.has_ink();
                let label = rust_i18n::t!("update.reminder", version = version).into_owned();
                d.child(super::transfers::link(
                    "update-details",
                    label,
                    move |window, cx| {
                        details.update(cx, |this, cx| this.open_about(window, cx));
                    },
                ))
                .when(compact, |d| d.child(div().flex_1()))
                .child(ghost_btn(
                    "update-later",
                    t("update.later"),
                    true,
                    move |_, cx| {
                        later.update(cx, |app, cx| app.defer_update(cx));
                    },
                ))
                .child(action_btn(
                    "update-install",
                    t(package.action_label()),
                    None,
                    true,
                    true,
                    move |_, cx| {
                        install.update(cx, |app, cx| app.install_update(has_ink, cx));
                    },
                ))
            })
    }
}

fn transfer_status(phase: Phase) -> theme::StatusKind {
    match phase {
        Phase::Failed(_) => theme::StatusKind::Error,
        Phase::Paused | Phase::Idle => theme::StatusKind::Idle,
        _ => theme::StatusKind::Busy,
    }
}

fn window_control(
    id: &'static str,
    close: bool,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(40.))
        .h(px(CAPTION_H))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(close, |button| button.group("window-close"))
        .continuous_hover(
            theme::RADIUS_CONTROL,
            Some(if close {
                rgb(theme::DANGER)
            } else {
                theme::row_hover()
            }),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
        .role(gpui::Role::Button)
        .focus_visible(theme::focus_ring)
}

pub(crate) fn client_frame(content: impl IntoElement, window: &mut Window) -> AnyElement {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        content.into_any_element()
    }

    #[cfg(target_os = "linux")]
    {
        let tiling = match window.window_decorations() {
            Decorations::Client { tiling } => tiling,
            Decorations::Server => Tiling::default(),
        };

        const RESIZE_INSET: Pixels = px(5.);

        div()
            .id("client-frame")
            .relative()
            .size_full()
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                let size = window.window_bounds().get_bounds().size;
                if let Some(edge) = resize_edge(event.position, RESIZE_INSET, size, tiling) {
                    window.start_window_resize(edge);
                }
            })
            .child(
                div()
                    .size_full()
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .child(content),
            )
            .child(
                canvas(
                    |_bounds, window, _| {
                        window.insert_hitbox(
                            Bounds::new(
                                point(px(0.), px(0.)),
                                window.window_bounds().get_bounds().size,
                            ),
                            HitboxBehavior::Normal,
                        )
                    },
                    move |_bounds, hitbox, window, _| {
                        let size = window.window_bounds().get_bounds().size;
                        let Some(edge) =
                            resize_edge(window.mouse_position(), RESIZE_INSET, size, tiling)
                        else {
                            return;
                        };
                        window.set_cursor_style(resize_cursor(edge), &hitbox);
                    },
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }
}

#[cfg(any(test, target_os = "linux"))]
fn resize_edge(
    position: Point<Pixels>,
    inset: Pixels,
    window_size: Size<Pixels>,
    tiling: Tiling,
) -> Option<ResizeEdge> {
    let left = position.x < inset;
    let right = position.x > window_size.width - inset;
    let top = position.y < inset;
    let bottom = position.y > window_size.height - inset;

    if top && left && !tiling.top && !tiling.left {
        Some(ResizeEdge::TopLeft)
    } else if top && right && !tiling.top && !tiling.right {
        Some(ResizeEdge::TopRight)
    } else if bottom && left && !tiling.bottom && !tiling.left {
        Some(ResizeEdge::BottomLeft)
    } else if bottom && right && !tiling.bottom && !tiling.right {
        Some(ResizeEdge::BottomRight)
    } else if top && !tiling.top {
        Some(ResizeEdge::Top)
    } else if bottom && !tiling.bottom {
        Some(ResizeEdge::Bottom)
    } else if left && !tiling.left {
        Some(ResizeEdge::Left)
    } else if right && !tiling.right {
        Some(ResizeEdge::Right)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn resize_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

pub(crate) fn chrome(state: &AppState) -> (theme::StatusKind, String) {
    if state.is_bootstrapping() {
        return (theme::StatusKind::Busy, t("chrome.loading_library"));
    }
    if state.is_capturing() {
        return (theme::StatusKind::Busy, t("chrome.capturing"));
    }
    if let Some(err) = state.error_message() {
        return (theme::StatusKind::Error, err.to_string());
    }
    if let Some(doc) = state.selected_doc() {
        match &doc.status {
            DocStatus::Recognizing => return (theme::StatusKind::Busy, t("detail.recognizing")),
            DocStatus::Failed(err) => return (theme::StatusKind::Error, err.clone()),
            DocStatus::Empty => return (theme::StatusKind::Idle, t("detail.no_recognition")),
            DocStatus::Ready => {}
        }
    }
    match state.engine_status() {
        EngineStatus::MissingModels => (theme::StatusKind::Idle, t("model.need_screen")),
        EngineStatus::Ready => ready_library_status(state.is_ram_only()),
    }
}

fn ready_library_status(ram_only: bool) -> (theme::StatusKind, String) {
    if ram_only {
        (theme::StatusKind::Idle, t("chrome.ram_only_status"))
    } else {
        (theme::StatusKind::Ready, t("chrome.ready"))
    }
}

#[cfg(test)]
mod client_frame_tests {
    use super::*;
    use gpui::size;

    #[test]
    fn ready_status_warns_when_library_is_ram_only() {
        assert!(matches!(
            ready_library_status(true).0,
            theme::StatusKind::Idle
        ));
        assert_eq!(ready_library_status(true).1, t("chrome.ram_only_status"));
        assert!(matches!(
            ready_library_status(false).0,
            theme::StatusKind::Ready
        ));
        assert_eq!(ready_library_status(false).1, t("chrome.ready"));
    }

    #[test]
    fn resize_edges_respect_tiling() {
        let window = size(px(800.), px(560.));
        assert_eq!(
            resize_edge(point(px(1.), px(1.)), px(5.), window, Tiling::default()),
            Some(ResizeEdge::TopLeft)
        );
        assert_eq!(
            resize_edge(point(px(400.), px(300.)), px(5.), window, Tiling::default()),
            None
        );
        assert_eq!(
            resize_edge(point(px(1.), px(1.)), px(5.), window, Tiling::tiled()),
            None
        );
    }

    #[test]
    fn caption_minimize_updates_tracked_visibility() {
        let src = include_str!("chrome.rs");
        let caption = src
            .split("fn render_caption")
            .nth(1)
            .expect("render_caption")
            .split("fn render_toolbar")
            .next()
            .expect("body");
        assert!(
            !caption.contains("window.minimize_window()"),
            "caption minimize must go through AppState so main_window_visible stays in sync"
        );
        assert!(caption.contains("minimize_main"));
    }

    #[test]
    fn workspace_excludes_rendered_chrome() {
        #[cfg(target_os = "linux")]
        assert_eq!(workspace_height(560.0, false), 456.0);
        #[cfg(not(target_os = "linux"))]
        assert_eq!(workspace_height(560.0, false), 488.0);
        assert_eq!(
            workspace_height(560., true),
            workspace_height(560., false) - 16.
        );
        assert_eq!(workspace_height(10.0, true), 0.0);
    }
}
