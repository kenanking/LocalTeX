use gpui::{
    Context, CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, SharedString, div, img,
    prelude::*, px, rgb,
};
use uuid::Uuid;

use super::main_window::MainWindow;
use super::motion;
use super::orig_view::{
    OrigStripFrame, clamp_strip_h, max_strip_h, source_done_disc, source_hud_bar, source_hud_disc,
    source_hud_sep,
};
use super::scroll::Bar;
use super::theme;
use super::widgets::{IconKind, btn, copy_chip, kbd_chip, ocr_meta_bar};
use super::window_drag::{SPLITTER_HIT, SplitterAxis, SplitterSpec, WindowDrag, decorate_splitter};
use crate::doc::{DocStatus, Feedback, ImageSlot, OcrMeta};
use crate::export::CopyKind;
use crate::i18n::t;
use crate::keymap::{self, ShortcutId};
use crate::ocr::packs::Pack;
use crate::preview::DerivedCopyRow;
use crate::state::AppState;
use crate::ui::corners::ContinuousCorners;

const PREVIEW_PAD_X: f32 = 28.0;
const PREVIEW_PAD_Y: f32 = 22.0;
const PANEL_PAD: f32 = 8.0;
pub(super) const DETAIL_GUTTERS: f32 = 32.;
pub(super) const MIN_SPLIT_W: f32 = 688.;

impl MainWindow {
    pub(crate) fn render_detail(
        &mut self,
        capturing: bool,
        copy_pane_w: f32,
        workspace_h: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if self.orig_strip.bind_doc(self.state.read(cx).selected())
            && self.window_drag.as_ref().is_some_and(|d| d.is_strip())
        {
            self.window_drag = None;
        }
        let snap = {
            let state = self.state.read(cx);
            let Some(doc) = state.selected_doc() else {
                if state.has_search() {
                    let search = self.search.clone();
                    return div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .bg(rgb(theme::BG_RAISED))
                        .text_sm()
                        .text_color(rgb(theme::TEXT))
                        .child(t("history.no_match"))
                        .child(btn(
                            "clear-unmatched-search",
                            t("history.clear_search"),
                            false,
                            true,
                            move |_, cx| search.update(cx, |field, cx| field.clear(cx)),
                        ));
                }
                if !state.models.available(Pack::Screen) {
                    return self.model_prompt(Pack::Screen, workspace_h < 384., cx);
                }
                let capture_chord = keymap::effective(&state.prefs.shortcuts, ShortcutId::Capture)
                    .map(|c| keymap::chips(&c).join("+"));
                return empty_state(self.state.clone(), capturing, capture_chord);
            };
            DetailSnap {
                id: doc.id,
                status: doc.status.clone(),
                first_line: doc.first_line(),
                can_retry: doc.can_retry(),
                ocr: doc.ocr,
                image_missing: matches!(doc.image, ImageSlot::Missing),
                show_original: state.prefs.show_original,
                orig_strip_h: state.prefs.orig_strip_h,
                reading_cap: state.prefs.reading_width.cap_px(),
                ready: matches!(doc.status, DocStatus::Ready),
            }
        };

        let failed = matches!(snap.status, DocStatus::Failed(_));
        let recognizing = matches!(snap.status, DocStatus::Recognizing);
        let ready = snap.ready;
        let copy_rows = self
            .media
            .derived
            .as_ref()
            .filter(|d| d.id == snap.id)
            .map(|d| d.copy_rows.clone())
            .unwrap_or_default();
        let retry_state = self.state.clone();
        let full = self.full(snap.id);
        let doc_id = snap.id;
        self.preview.reset_for(doc_id);
        let source_open = self.source_panel.open;
        let reveal = window.with_id(doc_id, |window| {
            motion::value(
                "source-reveal",
                f32::from(source_open),
                if source_open { motion::LAYOUT } else { 160. },
                window,
                cx,
            )
        });
        let updating = self.state.read(cx).selected_doc().is_some_and(|doc| {
            doc.source_error.is_none()
                && doc.source_updated_at.is_some()
                && doc.source_feedback_ready()
                && (doc.source_pending
                    || self
                        .media
                        .derived
                        .as_ref()
                        .is_none_or(|d| d.id != doc.id || d.revision != doc.revision))
                && doc
                    .raw_text
                    .as_ref()
                    .is_some_and(|text| !text.trim().is_empty())
        });
        let detail_w = copy_pane_w + DETAIL_GUTTERS;
        let showing = source_open || reveal > 0.;
        // Keep the outgoing editor's layout while the sidebar reclaims its width.
        if source_open || !showing {
            self.source_panel.side_width =
                source_panel_width(detail_w, copy_pane_w, source_open, self.source_panel.split);
        }
        let side_w = self.source_panel.side_width;
        let stacked = showing && side_w.is_none();
        let preview_w = preview_column(
            detail_w,
            side_w.filter(|_| source_open),
            stacked,
            snap.reading_cap,
        );
        let preview = self.preview_element(doc_id, &snap.status, preview_w, cx);
        let copied = self.copied.filter(|(id, _)| *id == doc_id);
        let image_missing = snap.image_missing;
        let can_retry = snap.can_retry
            && !self
                .state
                .read(cx)
                .selected_doc()
                .is_some_and(|d| d.is_edited());
        let ocr = snap.ocr;
        let edited = self
            .state
            .read(cx)
            .selected_doc()
            .is_some_and(|d| d.is_edited());
        let (orig_copied, reveal_enabled) = {
            let state = self.state.read(cx);
            (
                state.orig_copy_flashed(doc_id),
                state.can_reveal_original(doc_id),
            )
        };
        let (img_w, img_h) = full
            .as_ref()
            .map(|im| {
                let s = im.size(0);
                (u32::from(s.width) as f32, u32::from(s.height) as f32)
            })
            .unwrap_or((0.0, 0.0));
        let copy = CopyLayout::new(copy_pane_w, copy_rows.len());
        let copy_h = if ready { copy.height() } else { 0. };
        let show_banner = self.shows_model_banner(cx);
        let content_h = if show_banner {
            workspace_h - super::transfers::MODEL_BANNER_H
        } else {
            workspace_h
        };
        let max_h = max_strip_h(content_h, copy_h, img_w, img_h, detail_w);
        let strip_h = clamp_strip_h(snap.orig_strip_h, max_h);
        let orig = self.render_orig_strip(
            OrigStripFrame {
                doc_id,
                full,
                copied: orig_copied,
                reveal_enabled,
                missing: image_missing,
                recognizing,
                strip_h,
            },
            window,
            cx,
        );

        let orig_split = snap
            .show_original
            .then(|| self.render_orig_split(strip_h, max_h, window, cx));
        let source_split = side_w
            .filter(|_| showing && reveal >= 0.99)
            .map(|w| self.render_source_split(detail_w, w, window, cx));

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(theme::BG_RAISED))
            .when(show_banner, |d| d.child(self.model_banner(detail_w, cx)))
            .when(failed, |d| {
                d.child(
                    div()
                        .mx_4()
                        .mt_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .bg(theme::danger_soft())
                        .continuous(theme::RADIUS_PANEL)
                        .text_color(rgb(theme::DANGER))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .child(snap.first_line.clone()),
                        )
                        .child(btn(
                            "retry",
                            t("detail.retry"),
                            true,
                            can_retry,
                            move |_, cx| {
                                retry_state.update(cx, |s, cx| s.retry_selected(cx));
                            },
                        )),
                )
            })
            .child({
                let preview_pane = div()
                    .id("preview")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .bg(rgb(theme::BG_RAISED))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("preview-scroll")
                            .size_full()
                            .px(px(if stacked { 16. } else { PREVIEW_PAD_X }))
                            .py(px(if stacked { 10. } else { PREVIEW_PAD_Y }))
                            .when(recognizing, |d| d.opacity(0.72))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .items_center()
                            .track_scroll(&self.preview.vscroll.handle)
                            .capture_any_mouse_down({
                                let sel = self.preview.sel.clone();
                                let view = cx.entity_id();
                                move |event, _, cx| {
                                    if event.button != MouseButton::Left || event.modifiers.shift {
                                        return;
                                    }
                                    let mut state = sel.borrow_mut();
                                    if state.anchor.key.is_empty() {
                                        return;
                                    }
                                    state.clear();
                                    cx.notify(view);
                                }
                            })
                            .child(preview),
                    )
                    .child(self.preview.vscroll.overlay(Bar::Right(PANEL_PAD)))
                    .when(updating, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(PANEL_PAD))
                                .right(px(PANEL_PAD))
                                .px_2()
                                .bg(rgb(theme::BG_RAISED))
                                .continuous(theme::RADIUS_CONTROL)
                                .text_sm()
                                .text_color(rgb(theme::MUTED))
                                .child(t("detail.updating")),
                        )
                    });
                let split_row = div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(stacked, |d| d.flex_col())
                    .when(showing, |d| {
                        let pane = div()
                            .flex()
                            .relative()
                            .overflow_hidden()
                            .when_some(side_w, |d, w| d.flex_none().w(px(w * reveal)))
                            .when(stacked, |d| {
                                d.flex_1()
                                    .flex_grow(reveal)
                                    .min_h(px(if copy.wrapped { 70. } else { 102. }) * reveal)
                            })
                            .opacity(reveal)
                            .child(self.render_source_panel(
                                edited,
                                side_w,
                                copy.wrapped,
                                recognizing,
                                window,
                                cx,
                            ))
                            .when(!source_open, |d| {
                                d.child(div().absolute().inset_0().occlude())
                            });
                        d.child(pane)
                    })
                    .child(preview_pane)
                    .when_some(source_split, |d, split| d.child(split));
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when(snap.show_original, |d| d.child(orig))
                    .child(split_row)
                    .when_some(orig_split, |d, split| d.child(split))
            })
            .when(ready, |d| {
                d.child(self.render_copy_rows(doc_id, &copy_rows, copied, ocr, copy, cx))
            })
    }

    fn render_source_panel(
        &self,
        edited: bool,
        side_w: Option<f32>,
        copy_wrapped: bool,
        recognizing: bool,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let (cap, font) = {
            let prefs = &self.state.read(cx).prefs;
            (px(prefs.reading_width.cap_px()), prefs.content_font)
        };
        self.source_panel
            .editor
            .update(cx, |ed, cx| ed.set_content_font(font, cx));
        let editor = self.source_panel.editor.read(cx);
        let can_undo = editor.can_undo();
        let can_redo = editor.can_redo();
        let focused = editor.focus_handle(cx).is_focused(window);
        let stacked = side_w.is_none();
        let scroll = editor.scroll.clone();
        div()
            .relative()
            .id("source-panel")
            .flex()
            .min_w_0()
            .when_some(side_w, |d, w| d.flex_col().w(px(w)).flex_none().min_h_0())
            .when(stacked, |d| {
                d.flex_1()
                    .min_h(px(if copy_wrapped { 70. } else { 102. }))
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
            })
            .when(!stacked, |d| {
                d.border_r_1().border_color(rgb(theme::BORDER))
            })
            .bg(rgb(theme::BG_EDITOR))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("source-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .px(px(20.))
                    .py(px(if copy_wrapped { 8. } else { 16. }))
                    .when(recognizing, |d| d.opacity(0.72))
                    .overflow_y_scroll()
                    .track_scroll(&scroll.handle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(cap)
                            .min_w_0()
                            .child(self.source_panel.editor.clone()),
                    ),
            )
            .child(scroll.overlay(Bar::Right(PANEL_PAD)))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .when(stacked, |d| {
                        d.px_2().flex_col().flex_wrap().content_center()
                    })
                    .when(!stacked, |d| d.h(px(36.)))
                    .justify_center()
                    .items_center()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        source_hud_bar()
                            .when(stacked, |d| {
                                d.w(px(24.)).h(px(66.)).px_0().flex_col().justify_center()
                            })
                            .when(!stacked, |d| {
                                d.child(
                                    div()
                                        .px_1()
                                        .text_xs()
                                        .text_color(rgb(theme::MUTED))
                                        .child(self.source_panel.lang),
                                )
                                .child(source_hud_sep())
                            })
                            .child(div().opacity(if edited { 1. } else { 0.38 }).child(
                                source_hud_disc(
                                    "src-revert",
                                    IconKind::Reset,
                                    t("detail.revert_ocr"),
                                    edited,
                                    {
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.revert_source(window, cx);
                                            });
                                        }
                                    },
                                ),
                            ))
                            .when(!stacked, |d| d.child(source_hud_sep()))
                            .child(div().opacity(if can_undo { 1. } else { 0.38 }).child(
                                source_hud_disc(
                                    "src-undo",
                                    IconKind::Undo,
                                    t("detail.undo"),
                                    can_undo,
                                    {
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.source_panel.editor.update(cx, |ed, cx| {
                                                    ed.undo_click(window, cx);
                                                });
                                            });
                                        }
                                    },
                                ),
                            ))
                            .child(div().opacity(if can_redo { 1. } else { 0.38 }).child(
                                source_hud_disc(
                                    "src-redo",
                                    IconKind::Redo,
                                    t("detail.redo"),
                                    can_redo,
                                    {
                                        let entity = entity.clone();
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.source_panel.editor.update(cx, |ed, cx| {
                                                    ed.redo_click(window, cx);
                                                });
                                            });
                                        }
                                    },
                                ),
                            )),
                    )
                    .child(source_done_disc(
                        "src-hide",
                        IconKind::Check,
                        t("detail.done"),
                        {
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.set_source_open(false, window, cx);
                                });
                            }
                        },
                    )),
            )
            .when(focused, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.))
                        .bg(rgb(theme::ACCENT)),
                )
            })
    }

    fn render_source_split(
        &self,
        pane_w: f32,
        side_w: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let start_split = self.source_panel.split;
        let active = self.window_drag.as_ref().is_some_and(WindowDrag::is_source);
        let hovered = self.source_panel.split_hover && !window.last_input_was_touch();
        let handle = div()
            .id("source-split")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(side_w - SPLITTER_HIT / 2.))
            .w(px(SPLITTER_HIT))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.source_panel.split_hover != *hovered {
                    this.source_panel.split_hover = *hovered;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.source_panel.split = 0.5;
                    } else {
                        this.window_drag = Some(WindowDrag::Source {
                            start_x: f32::from(ev.position.x),
                            start_pct: start_split,
                            work_w: pane_w.max(1.0),
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        decorate_splitter(
            handle,
            SplitterSpec {
                id: "source-split",
                axis: SplitterAxis::Vertical,
                quiet_rest: false,
                guide_at_start: false,
                guide_inset: 0.,
                rest_len: 32.,
                hover_len: 48.,
                active_len: 64.,
            },
            hovered,
            active,
            window,
            cx,
        )
    }

    fn render_copy_rows(
        &self,
        doc_id: Uuid,
        rows: &[DerivedCopyRow],
        copied: Option<(Uuid, CopyKind)>,
        ocr: Option<OcrMeta>,
        layout: CopyLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let current = self.state.read(cx).selected_doc().is_some_and(|doc| {
            !doc.source_pending
                && doc.source_error.is_none()
                && self
                    .media
                    .derived
                    .as_ref()
                    .is_some_and(|d| d.id == doc.id && d.revision == doc.revision)
        });
        let chip = |row: &DerivedCopyRow| {
            let kind = row.kind;
            let text = row.payload.clone();
            let is_copied = current && copied.is_some_and(|(_, k)| k == kind);
            let hint = if !current {
                SharedString::from(t("detail.preview_stale"))
            } else if is_copied {
                SharedString::from(t("detail.copied"))
            } else if kind == CopyKind::MsWord {
                SharedString::from(t("copy.word_hint"))
            } else {
                row.hint.clone()
            };
            let entity = cx.entity();
            let state = self.state.clone();
            copy_chip(
                kind,
                copy_kind_label(kind),
                layout.compact,
                hint,
                is_copied,
                current && !text.is_empty(),
                move |_, cx| {
                    state.update(cx, |s, cx| s.copy_chip_payload(kind, text.to_string(), cx));
                    entity.update(cx, |this, cx| this.flash_copied(doc_id, kind, cx));
                },
            )
        };
        let (first, second) = rows.split_at(layout.first_row);
        let line = || {
            div()
                .w_full()
                .h(px(32.))
                .flex()
                .items_center()
                .gap(px(if layout.compact { 4. } else { 8. }))
        };
        let feedback = self
            .state
            .read(cx)
            .selected_doc()
            .and_then(|doc| doc.feedback);
        let ratings = div()
            .flex()
            .flex_none()
            .gap_1()
            .p_1()
            .rounded_full()
            .bg(rgb(theme::BG_SUNKEN))
            .children([Feedback::Good, Feedback::Bad].map(|value| {
                rating_button(doc_id, value, feedback == Some(value), self.state.clone())
            }));
        let feedback_row = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(div().flex_1().min_w_0().children(ocr.map(ocr_meta_bar)))
            .child(ratings);
        div()
            .w_full()
            .px_4()
            .py_2()
            .bg(rgb(theme::BG))
            .border_t_1()
            .border_color(rgb(theme::BORDER))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(line().children(first.iter().map(chip)))
            .when(!second.is_empty(), |d| {
                d.child(line().children(second.iter().map(chip)))
            })
            .child(feedback_row)
    }
}

fn rating_button(
    doc_id: Uuid,
    value: Feedback,
    active: bool,
    state: Entity<AppState>,
) -> impl IntoElement + use<> {
    let (id, icon, label, color) = match value {
        Feedback::Good => (
            "rate-good",
            IconKind::ThumbUp,
            "detail.mark_correct",
            theme::OK,
        ),
        Feedback::Bad => (
            "rate-bad",
            IconKind::ThumbDown,
            "detail.mark_wrong",
            theme::DANGER,
        ),
    };
    let button = div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(t(label))
        .aria_toggled(if active {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focusable()
        .tab_stop(true)
        .focus_visible(theme::focus_ring)
        .w(px(32.))
        .h(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .when(active, |d| {
            d.bg(rgb(theme::BG_RAISED)).shadow(theme::pill_shadow())
        })
        .when(!active, |d| d.hover(|d| d.bg(theme::row_hover())))
        .on_click(move |_, _, cx| {
            state.update(cx, |state, cx| state.toggle_feedback(doc_id, value, cx));
        });
    super::icon_motion::IconButton::new(button, true, move |d, frame| {
        d.child(frame.svg(icon).size(px(16.)).text_color(rgb(if active {
            color
        } else {
            theme::MUTED
        })))
    })
}

struct DetailSnap {
    id: Uuid,
    status: DocStatus,
    first_line: String,
    can_retry: bool,
    ocr: Option<OcrMeta>,
    image_missing: bool,
    show_original: bool,
    orig_strip_h: f32,
    reading_cap: f32,
    ready: bool,
}

struct CopyLayout {
    first_row: usize,
    compact: bool,
    wrapped: bool,
}

impl CopyLayout {
    fn new(pane_w: f32, count: usize) -> Self {
        let compact = pane_w < count as f32 * 104.;
        let wrapped = (count == 5 && pane_w < 432.) || (count == 3 && pane_w < 344.);
        Self {
            first_row: if wrapped { count / 2 } else { count },
            compact,
            wrapped,
        }
    }

    fn height(&self) -> f32 {
        // Top rule, vertical padding, copy rows and the always-visible rating row.
        let rows = if self.wrapped { 2. } else { 1. };
        1. + 16. + rows * (32. + 8.) + 32.
    }
}

fn source_panel_width(detail_w: f32, copy_pane_w: f32, open: bool, split: f32) -> Option<f32> {
    (open && copy_pane_w >= MIN_SPLIT_W).then_some((detail_w * split).round())
}

fn preview_column(detail_w: f32, side_w: Option<f32>, stacked: bool, reading_cap: f32) -> f32 {
    let frame_w = detail_w - side_w.unwrap_or(0.);
    let pad_x = if stacked { 16. } else { PREVIEW_PAD_X };
    let inner_w = frame_w - 2. * pad_x;
    inner_w.min(reading_cap).max(1.)
}

fn copy_kind_label(kind: CopyKind) -> String {
    match kind {
        CopyKind::MdInline => t("copy.inline"),
        CopyKind::MdDisplay => t("copy.display"),
        CopyKind::Equation => t("copy.equation"),
        CopyKind::MdTable => t("copy.md_table"),
        CopyKind::LatexTable => t("copy.latex_table"),
        other => other.label().to_string(),
    }
}

fn empty_state(
    state: Entity<AppState>,
    capturing: bool,
    capture_chord: Option<String>,
) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .bg(rgb(theme::BG_RAISED))
        .child(
            img(crate::icon::app_tile_image())
                .size(px(72.))
                .rounded(theme::RADIUS_GROUP)
                .object_fit(gpui::ObjectFit::Contain),
        )
        .child(
            div()
                .text_lg()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT))
                .child(t("detail.empty_title")),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(theme::MUTED))
                .child(t("detail.empty_body")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .mt_2()
                .child(btn("empty-snip", t("detail.snip"), true, !capturing, {
                    let state = state.clone();
                    move |_, cx| {
                        state.update(cx, |s, cx| s.request_capture(cx));
                    }
                }))
                .children(capture_chord.map(kbd_chip)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(btn(
                    "empty-paste",
                    t("detail.paste"),
                    false,
                    !capturing,
                    move |_, cx| {
                        state.update(cx, |s, cx| s.request_paste(cx));
                    },
                ))
                .child(kbd_chip("Ctrl+V")),
        )
}

#[cfg(test)]
mod tests {
    use super::{CopyLayout, preview_column, source_panel_width};

    #[test]
    fn formula_formats_fit_one_row_at_normal_and_minimum_widths() {
        for width in [716., 536., 436.] {
            let layout = CopyLayout::new(width, 5);
            assert_eq!(layout.first_row, 5);
            assert_eq!(layout.height(), 89.);
        }
        assert!(!CopyLayout::new(536., 5).compact);
        assert!(CopyLayout::new(436., 5).compact);
    }

    #[test]
    fn copy_rows_wrap_before_the_format_badges_crowd_the_labels() {
        assert_eq!(CopyLayout::new(432., 5).first_row, 5);
        assert_eq!(CopyLayout::new(431., 5).first_row, 2);
        assert_eq!(CopyLayout::new(344., 3).first_row, 3);
        assert_eq!(CopyLayout::new(343., 3).first_row, 1);
    }

    #[test]
    fn manually_expanded_narrow_sidebar_keeps_all_formats_in_two_rows() {
        let formula = CopyLayout::new(280., 5);
        assert_eq!(formula.first_row, 2);
        assert_eq!(formula.height(), 129.);
        let table = CopyLayout::new(280., 3);
        assert_eq!(table.first_row, 1);
        assert_eq!(table.height(), 129.);
        assert_eq!(CopyLayout::new(280., 2).first_row, 2);
    }

    #[test]
    fn preview_column_uses_current_frame_and_reading_cap() {
        assert_eq!(preview_column(500., None, false, 720.), 444.);
        assert_eq!(preview_column(900., None, false, 720.), 720.);
    }

    #[test]
    fn preview_column_accounts_for_source_split() {
        assert_eq!(preview_column(800., Some(400.), false, 720.), 344.);
        let side_w = source_panel_width(748., 716., true, 0.38);
        assert!(side_w.is_some());
        assert_eq!(preview_column(748., side_w, false, 720.), 408.);
    }

    #[test]
    fn narrow_editor_gives_preview_the_full_row() {
        let side_w = source_panel_width(468., 436., true, 0.72);
        assert_eq!(side_w, None);
        assert_eq!(preview_column(468., side_w, true, 576.), 436.);
        assert_eq!(source_panel_width(748., 716., false, 0.38), None);
    }
}
