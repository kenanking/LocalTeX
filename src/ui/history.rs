use std::ops::Range;
use std::time::{Instant, SystemTime};

use chrono::{DateTime, Local};
use gpui::{
    App, Context, CursorStyle, MouseButton, MouseDownEvent, SharedString, UniformListScrollHandle,
    Window, div, img, prelude::*, px, rgb, uniform_list,
};
use uuid::Uuid;

use super::detail::{DETAIL_GUTTERS, MIN_SPLIT_W};
use super::main_window::MainWindow;
use super::motion;
use super::scroll::{Bar, ScrollArea};
use super::theme;
use super::tooltip::{Group, Tip, Tooltip};
use super::widgets::{
    Control, IconBtnSize, IconKind, ghost_btn, icon_btn_sized, missing_image_slot, section_label,
    seg_item, segmented,
};
use super::window_drag::{SplitterAxis, SplitterSpec, WindowDrag, decorate_splitter};
use crate::cache::{ROW_HEIGHT_PX, THUMB_VIEWPORT_MULT};
use crate::doc::{Feedback, ImageSlot};
use crate::i18n::t;
use crate::library::DATE_PRESETS;
use crate::ui::corners::ContinuousCorners;

pub(crate) const SIDEBAR_MIN: f32 = 208.0;
pub(crate) const SIDEBAR_MAX: f32 = 420.0;
pub(crate) const SIDEBAR_RAIL: f32 = 52.0;
pub(crate) const SIDEBAR_AUTO_COLLAPSE: f32 = 720.0;
const SIDEBAR_HYSTERESIS: f32 = 24.0;
pub(crate) const SIDEBAR_AUTO_EXPAND: f32 = SIDEBAR_AUTO_COLLAPSE + SIDEBAR_HYSTERESIS;

const COLLAPSED_ROW_H: f32 = 48.0;
const COLLAPSED_THUMB_W: f32 = 36.0;
const COLLAPSED_THUMB_H: f32 = 28.0;

#[derive(Clone, Copy)]
pub(crate) struct SidebarFold {
    pub collapsed: bool,
    last_w: f32,
}

impl SidebarFold {
    pub fn seed(win_w: f32, pinned: bool) -> Self {
        Self {
            collapsed: pinned || win_w < SIDEBAR_AUTO_COLLAPSE,
            last_w: win_w,
        }
    }

    pub fn on_resize(&mut self, now_w: f32, pinned: bool) -> bool {
        let next =
            if pinned || (self.last_w >= SIDEBAR_AUTO_COLLAPSE && now_w < SIDEBAR_AUTO_COLLAPSE) {
                true
            } else if self.last_w < SIDEBAR_AUTO_EXPAND && now_w >= SIDEBAR_AUTO_EXPAND {
                false
            } else {
                self.collapsed
            };
        self.last_w = now_w;
        if next == self.collapsed {
            return false;
        }
        self.collapsed = next;
        true
    }

    pub fn toggle_pin(&mut self, win_w: f32) -> bool {
        if self.collapsed {
            self.collapsed = false;
            self.last_w = win_w;
            false
        } else {
            self.collapsed = true;
            true
        }
    }

    pub fn for_editor(mut self, expanded: f32) -> Self {
        self.collapsed |= self.last_w - self.width(false, expanded) - DETAIL_GUTTERS < MIN_SPLIT_W;
        self
    }

    pub fn width(self, has_docs: bool, expanded: f32) -> f32 {
        if has_docs && self.collapsed {
            SIDEBAR_RAIL
        } else {
            expanded.clamp(
                SIDEBAR_MIN,
                (self.last_w - 360.).clamp(SIDEBAR_MIN, SIDEBAR_MAX),
            )
        }
    }

    #[cfg(test)]
    fn at(last_w: f32, collapsed: bool) -> Self {
        Self { collapsed, last_w }
    }
}

pub(crate) struct HistoryPane {
    pub fold: SidebarFold,
    pub scroll: UniformListScrollHandle,
    pub area: ScrollArea,
    last_count: Option<usize>,
    arriving: Option<(Uuid, Instant)>,
    pub(crate) split_hover: bool,
    pub(crate) split_x: Option<f32>,
}

impl HistoryPane {
    pub fn new(win_w: f32, pinned: bool) -> Self {
        let scroll = UniformListScrollHandle::new();
        let area = ScrollArea::with_handle(scroll.0.borrow().base_handle.clone());
        Self {
            fold: SidebarFold::seed(win_w, pinned),
            scroll,
            area,
            last_count: None,
            arriving: None,
            split_hover: false,
            split_x: None,
        }
    }
}

impl MainWindow {
    pub(crate) fn render_history(
        &mut self,
        n_docs: usize,
        fold: SidebarFold,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = motion::value(
            "sidebar-fold",
            f32::from(!fold.collapsed),
            motion::STANDARD,
            window,
            cx,
        );
        let collapsed = open <= 0.25;
        let (date_preset, width, ids, selected, searching, paused) = {
            let state = self.state.read(cx);
            let width = fold.width(false, state.prefs.sidebar_width);
            let count = state.snip_count();
            if !state.is_bootstrapping()
                && self
                    .history
                    .last_count
                    .replace(count)
                    .is_some_and(|n| count > n)
            {
                self.history.arriving = state
                    .visible_ids()
                    .first()
                    .copied()
                    .map(|id| (id, Instant::now()));
            }
            (
                state.date_preset(),
                width,
                state.visible_snapshot(),
                state.selected(),
                state.has_search(),
                state.search_paused(),
            )
        };
        let mut arrival = None;
        if let Some((id, start)) = self.history.arriving {
            let t = start.elapsed().as_secs_f32() / 0.16;
            if t < 1. && !super::scroll::reduced_motion(cx) && ids.first() == Some(&id) {
                arrival = Some((1. - t).powi(3));
                window.request_animation_frame();
            } else {
                self.history.arriving = None;
            }
        }
        let mut list = div()
            .id("history")
            .role(gpui::Role::ListBox)
            .aria_label(t("history.aria"))
            .key_context("SnipList")
            .track_focus(&self.snip_list_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.snip_list_focus, cx);
                }),
            )
            .relative()
            .w(px(if collapsed { SIDEBAR_RAIL } else { width }))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::BG))
            .border_r_1()
            .border_color(rgb(theme::BORDER));

        list = list.child(self.render_history_header(n_docs, collapsed, cx));

        if !collapsed {
            let search = self.search.clone();
            list = list.child(
                div()
                    .px_2()
                    .pb_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(search.clone()))
                    .when(searching || paused, |d| {
                        d.child(icon_btn_sized(
                            "clear-search",
                            IconKind::Close,
                            t("history.clear_search"),
                            false,
                            true,
                            IconBtnSize {
                                hit: px(24.),
                                glyph: px(14.),
                                kbd: None,
                                group: Group::Single,
                            },
                            move |_, cx| search.update(cx, |field, cx| field.clear(cx)),
                        ))
                    }),
            );
            if paused {
                let state = self.state.clone();
                list = list.child(
                    div()
                        .id("search-paused")
                        .px_2()
                        .pb_1()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(theme::MUTED))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(t("history.search_paused"))
                        .child(ghost_btn(
                            "resume-search",
                            t("history.resume_search"),
                            true,
                            move |_, cx| {
                                state.update(cx, |s, cx| s.resume_search(cx));
                            },
                        )),
                );
            }

            let state_ent = self.state.clone();
            list = list.child(div().px_2().pb_2().child(segmented(DATE_PRESETS.map(
                |(id, label, preset)| {
                    let state = state_ent.clone();
                    seg_item(id, t(label), date_preset == preset, move |_, cx| {
                        state.update(cx, |s, cx| s.set_date_preset(preset, cx));
                    })
                },
            ))));
        }

        let lane = if collapsed { 4. } else { 8. };
        let has_rows = !ids.is_empty();
        let rows = if ids.is_empty() {
            div()
                .id("history-rows")
                .flex_1()
                .min_h_0()
                .when(!collapsed, |d| {
                    d.px_2()
                        .pt_4()
                        .text_xs()
                        .text_color(rgb(theme::MUTED))
                        .child(t(if searching {
                            "history.no_match"
                        } else {
                            "history.empty"
                        }))
                })
                .into_any_element()
        } else {
            let media = self.media.cache.clone();
            let state_ent = self.state.clone();
            let list_focus = self.snip_list_focus.clone();
            let thumb_keep = self.media.thumb_keep.clone();
            let window_ent = cx.entity();
            let scroll = self.history.scroll.clone();
            uniform_list(
                "history-rows",
                ids.len(),
                move |range: Range<usize>, window: &mut Window, cx: &mut App| {
                    let vis = (range.end - range.start).max(1);
                    let pad = vis.saturating_mul(THUMB_VIEWPORT_MULT.saturating_sub(1)) / 2;
                    let keep_start = range.start.saturating_sub(pad);
                    let keep_end = (range.end + pad).min(ids.len());
                    *thumb_keep.borrow_mut() = ids[keep_start..keep_end].to_vec();
                    let entity = window_ent.clone();
                    cx.defer(move |cx| {
                        entity.update(cx, |this, cx| this.schedule_media_gc(cx));
                    });
                    let mut need_thumbs = Vec::new();
                    {
                        let state = state_ent.read(cx);
                        for &id in &ids[keep_start..keep_end] {
                            let Some(doc) = state.doc(id) else {
                                continue;
                            };
                            if media.borrow().thumb(id).is_some() {
                                continue;
                            }
                            if !doc.thumb_jpeg.is_empty()
                                || doc.image.pixels().is_some()
                                || !matches!(doc.image, crate::doc::ImageSlot::Missing)
                            {
                                need_thumbs.push(id);
                            }
                        }
                    }
                    if !need_thumbs.is_empty() {
                        let entity = window_ent.clone();
                        cx.defer(move |cx| {
                            entity.update(cx, |this, cx| this.ensure_thumbs(&need_thumbs, cx));
                        });
                    }
                    let state = state_ent.read(cx);
                    let keyboard_focus =
                        list_focus.is_focused(window) && window.last_input_was_keyboard();
                    range
                        .map(|idx| {
                            let id = ids[idx];
                            let selected = selected == Some(id);
                            history_row(
                                id,
                                selected,
                                collapsed,
                                state,
                                media.borrow().thumb(id),
                                list_focus.clone(),
                                state_ent.clone(),
                            )
                            .map(|mut control| {
                                if idx == 0
                                    && let Some(remaining) = arrival
                                {
                                    control.element = control
                                        .element
                                        .relative()
                                        .top(px(5. * remaining))
                                        .opacity(1. - remaining);
                                }
                                if selected && keyboard_focus {
                                    control.element =
                                        control.element.border_color(rgb(theme::ACCENT));
                                }
                                control
                            })
                            .into_any_element()
                        })
                        .collect()
                },
            )
            .track_scroll(&scroll)
            .pr(px(lane))
            .h_full()
            .into_any_element()
        };

        let wrap = div()
            .id("history-rows-wrap")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .pl(px(lane))
            .pb(px(if collapsed { 4. } else { 8. }))
            .child(rows)
            .when(has_rows, |d| {
                d.child(self.history.area.overlay(Bar::Right(lane)))
            });

        list = list.child(wrap);

        self.history.split_x = (!collapsed && open >= 1.).then_some(width);
        if self.history.split_x.is_none() {
            self.history.split_hover = false;
        }

        let opacity = if collapsed {
            1. - open * 4.
        } else {
            (open - 0.25) / 0.75
        };
        div()
            .flex()
            .flex_none()
            .h_full()
            .w(px(SIDEBAR_RAIL + (width - SIDEBAR_RAIL) * open))
            .bg(rgb(theme::BG))
            .when(open < 1., |d| d.overflow_hidden())
            .child(list.opacity(opacity))
    }

    pub(crate) fn render_sidebar_split(
        &self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self
            .window_drag
            .as_ref()
            .is_some_and(WindowDrag::is_sidebar);
        let hovered = self.history.split_hover && !window.last_input_was_touch();
        // Starts on the 1px border and extends into the detail pane's left gutter
        // so hover/drag and the grabber pill never overlap the inner scrollbar.
        let handle = div()
            .id("sidebar-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(width - 1.))
            .w(px(13.))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.history.split_hover != *hovered {
                    this.history.split_hover = *hovered;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.state.update(cx, |s, cx| {
                            s.prefs.sidebar_width = crate::prefs::DEFAULT_SIDEBAR_WIDTH;
                            s.persist_prefs();
                            cx.notify();
                        });
                    } else {
                        this.window_drag = Some(WindowDrag::Sidebar {
                            start_x: f32::from(ev.position.x),
                            start_w: width,
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        decorate_splitter(
            handle,
            SplitterSpec {
                id: "sidebar-resize",
                axis: SplitterAxis::Vertical,
                quiet_rest: true,
                guide_at_start: true,
                guide_inset: 0.,
                rest_len: 28.,
                hover_len: 44.,
                active_len: 56.,
            },
            hovered,
            active,
            window,
            cx,
        )
    }

    fn render_history_header(
        &self,
        n_docs: usize,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let chevron = icon_btn_sized(
            "sidebar-toggle",
            if collapsed {
                IconKind::Expand
            } else {
                IconKind::Collapse
            },
            if collapsed {
                t("history.expand")
            } else {
                t("history.collapse")
            },
            false,
            true,
            IconBtnSize {
                hit: px(22.),
                glyph: px(14.),
                kbd: None,
                group: Group::Single,
            },
            move |window, cx| {
                entity.update(cx, |this, cx| this.toggle_sidebar(window, cx));
            },
        );

        div()
            .flex()
            .items_center()
            .h(px(36.))
            .when(collapsed, |d| d.justify_center())
            .when(!collapsed, |d| d.px_3().gap_1())
            .when(!collapsed, |d| {
                d.child(section_label(t("history.snips")))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .child(SharedString::from(n_docs.to_string())),
                    )
            })
            .child(chevron)
    }
}

pub(super) fn history_metadata(created_at: SystemTime, dimensions: Option<(u32, u32)>) -> String {
    let local = DateTime::<Local>::from(created_at);
    let stamp = local.format("%Y-%m-%d %H:%M:%S%.3f");
    match dimensions {
        Some((width, height)) => format!("{stamp} · {width} × {height} px"),
        None => stamp.to_string(),
    }
}

fn history_row(
    id: Uuid,
    selected: bool,
    collapsed: bool,
    state: &crate::state::AppState,
    thumb: Option<std::sync::Arc<gpui::RenderImage>>,
    list_focus: gpui::FocusHandle,
    state_ent: gpui::Entity<crate::state::AppState>,
) -> Control {
    let doc = state.doc(id);
    let missing = doc.is_some_and(|d| matches!(d.image, ImageSlot::Missing)) && thumb.is_none();
    let title = SharedString::from(doc.map(|d| d.first_line()).unwrap_or_default());
    let title_text = gpui::StyledText::new(title.clone());
    let age = doc.map(|d| d.age_label()).unwrap_or_default();
    let feedback = doc.and_then(|d| d.feedback);
    let (row_h, thumb_w, thumb_h) = if collapsed {
        (COLLAPSED_ROW_H, COLLAPSED_THUMB_W, COLLAPSED_THUMB_H)
    } else {
        (ROW_HEIGHT_PX, 56.0, 40.0)
    };

    let tip = doc.map(|doc| {
        let state = state_ent.clone();
        let created_at = doc.created_at;
        let size = doc.image.pixels().map(|image| image.dimensions());
        let on_disk = matches!(doc.image, ImageSlot::OnDisk);
        let title = title.clone();
        let layout = title_text.layout().clone();
        let mut tip = Tip::new(Group::History, move |cx| {
            let clipped = collapsed || layout.text() != title.as_ref();
            let title = if clipped && !title.is_empty() {
                format!("{title}\n")
            } else {
                String::new()
            };
            Some(cx.new(|cx| {
                if on_disk {
                    let dimensions = state.read(cx).stored_image_dimensions(id, cx);
                    let prefix = title.clone();
                    cx.spawn(async move |tooltip, cx| {
                        if let Some(size) = dimensions.await {
                            let _ = tooltip.update(cx, |tooltip: &mut Tooltip, cx| {
                                tooltip.label =
                                    format!("{prefix}{}", history_metadata(created_at, Some(size)))
                                        .into();
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
                Tooltip::new(format!("{title}{}", history_metadata(created_at, size)))
            }))
        });
        if selected {
            tip.focus = Some(list_focus.clone());
        }
        tip
    });
    let element = div()
        .id(SharedString::from(id.to_string()))
        .role(gpui::Role::ListBoxOption)
        .aria_label(title)
        .aria_selected(selected)
        .when_some(doc, |d, doc| {
            d.aria_description(history_metadata(
                doc.created_at,
                doc.image.pixels().map(|image| image.dimensions()),
            ))
        })
        .when(selected, |d| d.aria_active_descendant())
        .w_full()
        .h(px(row_h))
        .relative()
        .border_1()
        .border_color(gpui::rgba(0))
        .overflow_hidden()
        .flex()
        .items_center()
        .when(!collapsed, |d| d.gap_2().px_2())
        .when(collapsed, |d| d.justify_center())
        .cursor_pointer()
        .when(selected && !collapsed, |d| {
            d.bg(rgb(theme::BG_RAISED)).shadow(theme::pill_shadow())
        })
        .continuous_hover(
            if collapsed {
                theme::RADIUS_CONTROL
            } else {
                theme::RADIUS_GROUP
            },
            (!selected).then(theme::row_hover),
        )
        .on_a11y_action(gpui::AccessibleAction::Click, {
            let state_ent = state_ent.clone();
            let list_focus = list_focus.clone();
            move |_, window, cx| {
                window.focus(&list_focus, cx);
                state_ent.update(cx, |s, cx| s.select(id, cx));
            }
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.focus(&list_focus, cx);
            state_ent.update(cx, |s, cx| s.select(id, cx));
        })
        .when(selected && !collapsed, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(13.))
                    .bottom(px(13.))
                    .w(px(2.5))
                    .rounded_full()
                    .bg(rgb(theme::ACCENT)),
            )
        })
        .child(if missing {
            missing_image_slot(px(thumb_w), px(thumb_h), theme::RADIUS_TAG)
        } else {
            div()
                .w(px(thumb_w))
                .h(px(thumb_h))
                .bg(rgb(theme::BG_RAISED))
                .when(selected && collapsed, |d| {
                    d.border_2().border_color(rgb(theme::ACCENT))
                })
                .when(!(selected && collapsed), |d| {
                    d.border_1().border_color(gpui::rgba(0x14141317))
                })
                .continuous(theme::RADIUS_TAG)
                .overflow_hidden()
                .when_some(thumb, |d, img_data| {
                    d.child(
                        img(img_data)
                            .size_full()
                            .rounded(theme::RADIUS_TAG)
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                })
        })
        .when_some(feedback.filter(|_| collapsed), |d, mark| {
            d.child(
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    .size(px(8.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(theme::BG))
                    .bg(rgb(match mark {
                        Feedback::Good => theme::OK,
                        Feedback::Bad => theme::DANGER,
                    })),
            )
        })
        .when(!collapsed, |d| {
            d.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(rgb(if selected { theme::ACCENT } else { theme::TEXT }))
                            .child(title_text),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(SharedString::from(age)),
                            )
                            .when_some(feedback, |d, feedback| {
                                let (label, color, bg) = match feedback {
                                    Feedback::Good => (
                                        t("history.feedback_correct"),
                                        theme::OK,
                                        rgb(theme::OK).alpha(0.12),
                                    ),
                                    Feedback::Bad => (
                                        t("history.feedback_wrong"),
                                        theme::DANGER,
                                        theme::danger_soft(),
                                    ),
                                };
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .h(px(20.))
                                        .flex()
                                        .items_center()
                                        .rounded_full()
                                        .bg(bg)
                                        .text_size(px(11.))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(color))
                                        .child(SharedString::from(label)),
                                )
                            }),
                    ),
            )
        });
    Control {
        element,
        tip,
        enabled: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_metadata_distinguishes_near_identical_snips_in_the_same_second() {
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(1_800_000_000_100);
        let later = time + std::time::Duration::from_millis(71);
        assert!(history_metadata(time, Some((783, 195))).ends_with(".100 · 783 × 195 px"));
        assert!(history_metadata(later, Some((783, 196))).ends_with(".171 · 783 × 196 px"));
        assert!(history_metadata(later, None).ends_with(".171"));
    }

    #[test]
    fn seed_matches_scheme_a() {
        assert!(
            !SidebarFold::seed(800.0, false).collapsed,
            "seed at 800 unpinned = expanded"
        );
        assert!(
            SidebarFold::seed(700.0, false).collapsed,
            "seed at 700 unpinned = collapsed"
        );
        assert!(
            SidebarFold::seed(800.0, true).collapsed,
            "seed pinned always collapsed"
        );
        assert!(SidebarFold::seed(700.0, true).collapsed);
    }

    #[test]
    fn resize_hysteresis() {
        let mut f = SidebarFold::at(800.0, false);
        assert!(f.on_resize(700.0, false), "800→700 unpinned collapses");
        assert!(f.collapsed);

        let mut f = SidebarFold::at(700.0, true);
        assert!(
            f.on_resize(800.0, false),
            "700→800 unpinned expands (crosses 744)"
        );
        assert!(!f.collapsed);

        let mut f = SidebarFold::at(700.0, true);
        assert!(
            !f.on_resize(743.0, false),
            "700→743 stays collapsed (must pass 744)"
        );
        assert!(f.collapsed);
        assert!(f.on_resize(744.0, false));
        assert!(!f.collapsed);

        let mut f = SidebarFold::at(730.0, true);
        assert!(
            !f.on_resize(710.0, false),
            "730→710 already collapsed stays collapsed"
        );
        assert!(f.collapsed);

        let mut f = SidebarFold::at(730.0, false);
        assert!(
            f.on_resize(710.0, false),
            "730→710 already expanded folds across 720, no bounce expand"
        );
        assert!(f.collapsed);

        let mut f = SidebarFold::at(800.0, false);
        assert!(f.on_resize(700.0, true), "pinned ignores resize");
        assert!(f.collapsed);
        assert!(!f.on_resize(800.0, true));
        assert!(f.collapsed);

        let mut f = SidebarFold::at(700.0, false);
        assert!(
            !f.on_resize(700.0, false),
            "manual expand while narrow: same-size resize keeps expanded"
        );
        assert!(!f.collapsed);
    }

    #[test]
    fn toggle_expand_while_narrow_does_not_snap_shut() {
        let mut f = SidebarFold::seed(700.0, false);
        assert!(f.collapsed);
        assert!(!f.toggle_pin(700.0));
        assert!(!f.collapsed);
        assert!(!f.on_resize(700.0, false));
        assert!(!f.collapsed);
    }

    #[test]
    fn editor_folds_only_when_the_two_columns_need_the_space() {
        let mut fold = SidebarFold::seed(800., false);
        assert!(fold.for_editor(232.).collapsed);
        assert!(!fold.collapsed);
        fold.on_resize(1000., false);
        assert!(!fold.for_editor(232.).collapsed);
        assert!(fold.for_editor(320.).collapsed);
        assert!(SidebarFold::seed(1200., true).for_editor(232.).collapsed);
    }

    #[test]
    fn width_uses_rail_only_when_docs_and_collapsed() {
        let expanded = SidebarFold::seed(800.0, false);
        assert_eq!(expanded.width(true, 232.0), 232.0);
        assert_eq!(expanded.width(false, 232.0), 232.0);
        assert_eq!(expanded.width(false, 500.0), SIDEBAR_MAX);

        let collapsed = SidebarFold::seed(700.0, false);
        assert_eq!(collapsed.width(true, 232.0), SIDEBAR_RAIL);
        assert_eq!(collapsed.width(false, 232.0), 232.0);
        assert_eq!(SidebarFold::at(520., false).width(true, 420.), SIDEBAR_MIN);
    }
}
