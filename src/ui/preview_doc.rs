use std::time::Duration;

use gpui::{
    AnyElement, App, Context, EntityId, MouseButton, SharedString, canvas, div, prelude::*, px, rgb,
};

use super::main_window::MainWindow;
use super::scroll::{Bar, h_scroll_pane, hscroll_should_center};
use super::selectable::{SelectBlock, selectable_text, selection_area, selection_controller};
use super::theme;
use super::widgets::btn;
use crate::doc::DocStatus;
use crate::i18n::t;
use crate::math::ScriptKind;
use crate::prefs::ContentFontSize;
use crate::preview::{
    Eqno, Formula, InlineSeg, PreviewBlock, PreviewLayout, ScriptGlyph, segs_lines,
};
use crate::ui::corners::ContinuousCorners;
use uuid::Uuid;

const FADE: [f32; 6] = [0.62, 0.44, 0.30, 0.18, 0.09, 0.03];

fn draft_text(text: String, trailing: usize) -> AnyElement {
    if trailing >= FADE.len() {
        return SharedString::from(text).into_any_element();
    }
    let mut marks = text
        .char_indices()
        .rev()
        .zip(&FADE[trailing..])
        .map(|((i, ch), &fade)| {
            (
                i..i + ch.len_utf8(),
                gpui::HighlightStyle {
                    fade_out: Some(fade),
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();
    marks.reverse();
    gpui::StyledText::new(text)
        .with_highlights(marks)
        .into_any_element()
}

#[derive(Clone, Copy)]
struct PreviewRenderContext {
    view: EntityId,
    pane_w: f32,
    font: ContentFontSize,
}

/// Where a source-failure text run sits in the ordered selection units.
struct SourceBinding {
    key: String,
    offset: usize,
    /// Top-level failure cards own a full selectable area; an inline failure
    /// inside a paragraph is already covered by the paragraph's area.
    area: bool,
}

/// Inputs for one preview failure card.
struct FailureBlock {
    id: String,
    source: String,
    error: Option<String>,
    binding: Option<SourceBinding>,
}

impl MainWindow {
    pub(crate) fn preview_element(
        &mut self,
        doc_id: Uuid,
        status: &DocStatus,
        pane_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.preview.sel.borrow_mut().begin_frame();
        if let Some(doc) = self.state.read(cx).doc(doc_id) {
            if let Some(error) = doc
                .source_error
                .as_ref()
                .filter(|_| doc.source_feedback_ready())
            {
                let source = doc.raw_text.clone().unwrap_or_default();
                let error = error.clone();
                let font = self.state.read(cx).prefs.content_font;
                let mut units = vec![SelectBlock::flow("source-error", source.clone())];
                if !error.trim().is_empty() {
                    units.push(SelectBlock::flow("source-error-diag", error.clone()));
                }
                self.preview.sel.borrow_mut().set_blocks(units);
                return self.render_source_failure(
                    FailureBlock {
                        id: "source-error".into(),
                        source,
                        error: Some(error),
                        binding: Some(SourceBinding {
                            key: "source-error".into(),
                            offset: 0,
                            area: true,
                        }),
                    },
                    font,
                    cx,
                );
            }
            if doc.raw_text.as_ref().is_some_and(|s| s.trim().is_empty()) {
                return div()
                    .text_sm()
                    .text_color(rgb(theme::MUTED))
                    .child(t("detail.no_content"))
                    .into_any_element();
            }
        }
        let view = cx.entity_id();
        let has_derived = self.media.derived.as_ref().is_some_and(|d| d.id == doc_id);
        let blocks = if let Some(frame) = &self.preview.draft {
            frame.blocks.clone()
        } else {
            self.media
                .derived
                .as_ref()
                .filter(|d| d.id == doc_id && matches!(status, DocStatus::Ready))
                .map(|d| d.preview.clone())
                .unwrap_or_default()
        };

        if blocks.is_empty() {
            self.preview.sel.borrow_mut().set_blocks(Vec::new());
            let msg = match status {
                DocStatus::Recognizing => t("detail.recognizing"),
                DocStatus::Ready if has_derived => t("detail.no_preview_yet"),
                DocStatus::Ready => t("detail.loading"),
                DocStatus::Empty => {
                    let state = self.state.read(cx);
                    let can_retry = state
                        .doc(doc_id)
                        .is_some_and(|d| d.blocks_loaded && d.can_retry());
                    let retry = self.state.clone();
                    let capture = self.state.clone();
                    return div()
                        .flex_1()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .text_sm()
                        .text_color(rgb(theme::TEXT))
                        .child(t("detail.no_recognition"))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_center()
                                .gap_2()
                                .child(btn(
                                    "retry-empty",
                                    t("detail.recognize_again"),
                                    false,
                                    can_retry,
                                    move |_, cx| retry.update(cx, |s, cx| s.retry_selected(cx)),
                                ))
                                .child(btn(
                                    "snip-again",
                                    t("detail.snip_again"),
                                    true,
                                    !state.is_capturing(),
                                    move |_, cx| capture.update(cx, |s, cx| s.request_capture(cx)),
                                )),
                        )
                        .into_any_element();
                }
                DocStatus::Failed(_) => String::new(),
            };
            return div()
                .id("preview-empty")
                .w_full()
                .text_sm()
                .text_color(rgb(theme::MUTED))
                .child(SharedString::from(msg))
                .into_any_element();
        }

        if let [PreviewBlock::Display { math, eqno: None }] = blocks.as_ref()
            && hscroll_should_center(math.width, pane_w)
        {
            self.preview.sel.borrow_mut().set_blocks(Vec::new());
            return div()
                .w_full()
                .flex_none()
                .my(gpui::auto())
                .flex()
                .justify_center()
                .child(formula_el(math))
                .into_any_element();
        }

        // Reading-width column: paragraphs wrap here. Wide tables / display
        // math scroll inside their own `h_scroll_pane` instead of stretching
        // this column (which would also stretch wrapped text).
        let (cap, font) = {
            let prefs = &self.state.read(cx).prefs;
            (px(prefs.reading_width.cap_px()), prefs.content_font)
        };
        let mut col = div()
            .id("preview-doc")
            .font_family(theme::SERIF_FONT)
            .when(
                matches!(blocks.as_ref(), [PreviewBlock::Display { .. }]),
                |d| d.my(gpui::auto()),
            )
            .w_full()
            .max_w(cap)
            .min_w_0()
            .overflow_x_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .flex_none()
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
            });

        let raw_override = if self
            .media
            .derived
            .as_ref()
            .is_some_and(|d| d.preview.len() == 1)
        {
            self.state
                .read(cx)
                .selected_doc()
                .and_then(|doc| doc.raw_text.clone())
        } else {
            None
        };
        let show_diagnostics = self.source_feedback_current(cx);
        let units = if self.preview.draft.is_none() {
            selection_blocks(&blocks, raw_override.as_deref(), show_diagnostics)
        } else {
            Vec::new()
        };
        self.preview.sel.borrow_mut().set_blocks(units);

        for (i, block) in blocks.iter().enumerate() {
            col = col.child(self.render_preview_block(i, block, view, pane_w, font, cx));
        }
        col = col.child(selection_controller(self.preview.sel.clone(), view));
        col.into_any_element()
    }

    fn render_preview_block(
        &mut self,
        i: usize,
        block: &PreviewBlock,
        view: EntityId,
        pane_w: f32,
        font: ContentFontSize,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let m = font.metrics();
        let sel = self.preview.sel.clone();
        match block {
            PreviewBlock::Paragraph(segs) => {
                let has_math = segs_have_glyphs(segs);
                let key = format!("p-{i}");
                div()
                    .id(SharedString::from(key.clone()))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .when(!has_math, |d| {
                        d.text_size(px(m.body))
                            .line_height(px(m.body_line))
                            .text_color(rgb(theme::INK))
                            .whitespace_normal()
                    })
                    .child(self.render_segs(key.clone(), (&key, 0), segs, true, font, cx))
                    .child(selection_area(key, sel))
                    .into_any()
            }
            PreviewBlock::Heading { role, segs } => {
                let doc_title = *role == crate::doc::BlockRole::DocTitle;
                let key = format!("p-{i}");
                div()
                    .id(SharedString::from(key.clone()))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .text_color(rgb(theme::INK))
                    .when(doc_title, |d| {
                        d.pt_1()
                            .pb(px(10.))
                            .border_b_1()
                            .border_color(rgb(theme::BORDER))
                            .text_size(px(m.title))
                            .line_height(px(m.title_line))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .when(!doc_title, |d| {
                        d.pt(px(12.))
                            .pb(px(2.))
                            .text_size(px(m.heading))
                            .line_height(px(m.heading_line))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .child(self.render_segs(key.clone(), (&key, 0), segs, false, font, cx))
                    .child(selection_area(key, sel))
                    .into_any()
            }
            PreviewBlock::Caption(segs) => {
                let key = format!("p-{i}");
                div()
                    .id(SharedString::from(key.clone()))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .text_size(px(m.caption))
                    .text_color(rgb(theme::MUTED))
                    .child(self.render_segs(key.clone(), (&key, 0), segs, false, font, cx))
                    .child(selection_area(key, sel))
                    .into_any()
            }
            PreviewBlock::Display { math, eqno } => self.render_display_math(
                i,
                math,
                eqno.as_ref(),
                PreviewRenderContext { view, pane_w, font },
            ),
            PreviewBlock::Table(layout) => {
                let handle = self.preview.nested_scroll(format!("tbl-{i}"));
                let table_el = self.render_table_preview(i, layout, font, cx);
                let table = h_scroll_pane(
                    format!("tbl-{i}"),
                    handle,
                    Bar::Table,
                    view,
                    (layout.width, layout.height),
                    hscroll_should_center(layout.width, pane_w),
                    table_el,
                );
                let mut column = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(table);
                for cell in &layout.cells {
                    for (j, seg) in cell.segs.iter().enumerate() {
                        if let InlineSeg::Error { source, error } = seg {
                            let id = format!("table-error-{i}-{}-{}-{j}", cell.row, cell.col);
                            column = column.child(self.render_source_failure(
                                FailureBlock {
                                    source: source.clone(),
                                    error: Some(error.clone()),
                                    binding: Some(SourceBinding {
                                        key: id.clone(),
                                        offset: 0,
                                        area: true,
                                    }),
                                    id,
                                },
                                font,
                                cx,
                            ));
                        }
                    }
                }
                column.into_any()
            }
            PreviewBlock::Fallback(text) => {
                let key = format!("f-{i}");
                self.render_source_failure(
                    FailureBlock {
                        id: key.clone(),
                        source: text.clone(),
                        error: None,
                        binding: Some(SourceBinding {
                            key,
                            offset: 0,
                            area: true,
                        }),
                    },
                    font,
                    cx,
                )
            }
            PreviewBlock::Error { source, error } => {
                let key = format!("f-{i}");
                self.render_source_failure(
                    FailureBlock {
                        id: key.clone(),
                        source: source.clone(),
                        error: Some(error.clone()),
                        binding: Some(SourceBinding {
                            key,
                            offset: 0,
                            area: true,
                        }),
                    },
                    font,
                    cx,
                )
            }
        }
    }

    fn source_feedback_current(&self, cx: &App) -> bool {
        self.state.read(cx).selected_doc().is_some_and(|doc| {
            !doc.source_pending
                && doc.source_feedback_ready()
                && (doc.source_error.is_some()
                    || self
                        .media
                        .derived
                        .as_ref()
                        .is_some_and(|d| d.id == doc.id && d.revision == doc.revision))
        })
    }

    fn render_source_failure(
        &mut self,
        failure: FailureBlock,
        font: ContentFontSize,
        cx: &App,
    ) -> AnyElement {
        let FailureBlock {
            id,
            source,
            error,
            binding,
        } = failure;
        let source = if id.starts_with("f-")
            && self
                .media
                .derived
                .as_ref()
                .is_some_and(|d| d.preview.len() == 1)
        {
            self.state
                .read(cx)
                .selected_doc()
                .and_then(|doc| doc.raw_text.clone())
                .unwrap_or(source)
        } else {
            source
        };
        let current = self.source_feedback_current(cx);
        let diagnostics_key = format!("{id}-diag");
        let m = font.metrics();
        let copy = source.clone();
        let source_text = if let Some(SourceBinding { key, offset, .. }) = &binding {
            div()
                .w_full()
                .min_w_0()
                .child(selectable_text(
                    format!("{id}-source"),
                    key.clone(),
                    *offset,
                    source.clone(),
                    self.preview.sel.clone(),
                ))
                .into_any_element()
        } else {
            div()
                .w_full()
                .min_w_0()
                .child(SharedString::from(source.clone()))
                .into_any_element()
        };
        let own_area = binding.as_ref().is_some_and(|binding| binding.area);
        let area_key = binding
            .as_ref()
            .map(|binding| binding.key.clone())
            .unwrap_or_else(|| id.clone());
        div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .when(current, |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(6.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(rgb(theme::WARN)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(m.caption))
                                .line_height(px(m.table_line))
                                .text_color(rgb(theme::TEXT))
                                .child(t("detail.preview_unavailable")),
                        )
                        .child(div().flex_shrink_0().child(super::widgets::icon_btn_sized(
                            format!("{id}-copy"),
                            super::widgets::IconKind::Copy,
                            t("detail.copy_source"),
                            false,
                            true,
                            super::widgets::IconBtnSize {
                                hit: px(28.),
                                glyph: px(15.),
                                kbd: None,
                                group: crate::ui::tooltip::Group::Single,
                            },
                            move |_, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copy.clone(),
                                ));
                            },
                        ))),
                )
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .bg(rgb(theme::BG))
                    .continuous(theme::RADIUS_CONTROL)
                    .font_family(theme::SOURCE_FONT)
                    .text_size(px(m.body))
                    .line_height(px(m.body_line))
                    .text_color(rgb(theme::INK))
                    .when(own_area, |d| {
                        d.child(selection_area(area_key.clone(), self.preview.sel.clone()))
                    })
                    .child(source_text),
            )
            .when(current, |d| {
                d.children(error.map(|error| {
                    let scroll = self.preview.nested_scroll(format!("{id}-error"));
                    let feedback = self.preview.error_copied.clone();
                    let copied = feedback.borrow().as_deref() == Some(diagnostics_key.as_str());
                    let copy_error = error.clone();
                    let copy_key = diagnostics_key.clone();
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(theme::SOURCE_FONT)
                                        .text_size(px(m.caption))
                                        .line_height(px(m.table_line))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(theme::WARN))
                                        .child(t("detail.error_details")),
                                )
                                .child(div().flex_shrink_0().child(
                                    super::widgets::icon_btn_sized(
                                        format!("{id}-error-copy"),
                                        if copied {
                                            super::widgets::IconKind::Check
                                        } else {
                                            super::widgets::IconKind::Copy
                                        },
                                        if copied {
                                            t("detail.copied")
                                        } else {
                                            t("detail.copy_error")
                                        },
                                        copied,
                                        true,
                                        super::widgets::IconBtnSize {
                                            hit: px(24.),
                                            glyph: px(13.),
                                            kbd: None,
                                            group: crate::ui::tooltip::Group::Single,
                                        },
                                        move |window, cx| {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                copy_error.clone(),
                                            ));
                                            *feedback.borrow_mut() = Some(copy_key.clone());
                                            window.refresh();
                                            let feedback = feedback.clone();
                                            let copy_key = copy_key.clone();
                                            cx.spawn(async move |cx| {
                                                cx.background_executor()
                                                    .timer(Duration::from_millis(1200))
                                                    .await;
                                                if feedback.borrow().as_deref()
                                                    == Some(copy_key.as_str())
                                                {
                                                    *feedback.borrow_mut() = None;
                                                    cx.update(|cx| cx.refresh_windows());
                                                }
                                            })
                                            .detach();
                                        },
                                    ),
                                )),
                        )
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .min_w_0()
                                .bg(rgb(theme::BG_SUNKEN))
                                .continuous(theme::RADIUS_CONTROL)
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{id}-error-scroll")))
                                        .w_full()
                                        .min_w_0()
                                        .max_h(px(108.))
                                        .pl(px(10.))
                                        .pr(px(24.))
                                        .py(px(7.))
                                        .overflow_y_scroll()
                                        .track_scroll(&scroll.handle)
                                        .font_family(theme::SOURCE_FONT)
                                        .text_size(px(m.caption))
                                        .line_height(px(m.table_line))
                                        .text_color(rgb(theme::MUTED))
                                        .child(selectable_text(
                                            format!("{id}-diag-text"),
                                            diagnostics_key.clone(),
                                            0,
                                            error,
                                            self.preview.sel.clone(),
                                        )),
                                )
                                .child(scroll.overlay(Bar::Right(16.)))
                                .child(selection_area(
                                    diagnostics_key.clone(),
                                    self.preview.sel.clone(),
                                )),
                        )
                }))
            })
            .into_any_element()
    }

    fn render_display_math(
        &mut self,
        i: usize,
        math: &Formula,
        eqno: Option<&Eqno>,
        render: PreviewRenderContext,
    ) -> AnyElement {
        let PreviewRenderContext { view, pane_w, font } = render;
        let handle = self.preview.nested_scroll(format!("d-{i}"));
        if self.preview.draft.is_some()
            && !handle.dragging()
            && handle.handle.max_offset().x + handle.handle.offset().x <= px(4.)
        {
            handle
                .handle
                .set_offset(gpui::point(px((pane_w - math.width).min(0.)), px(0.)));
        }
        let tag_w = eqno.map(Eqno::width).unwrap_or(0.0);
        let trailing = eqno.is_some() && eqno_should_trail(math.width, tag_w, pane_w);

        if trailing {
            let eqno = eqno.expect("trailing requires eqno");
            let content_w = math.width + EQNO_GAP + tag_w.max(1.0);
            let content_h = math.height.max(eqno.height());
            let number = Self::eqno_el(eqno, font);
            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(content_h))
                .child(formula_el(math))
                .child(div().w(px(EQNO_GAP)).h(px(1.)))
                .child(number);
            return div()
                .w_full()
                .min_w_0()
                .py_3()
                .child(h_scroll_pane(
                    format!("d-{i}"),
                    handle,
                    Bar::Formula,
                    view,
                    (content_w, content_h),
                    hscroll_should_center(content_w, pane_w),
                    row,
                ))
                .into_any();
        }

        let pane = h_scroll_pane(
            format!("d-{i}"),
            handle,
            Bar::Formula,
            view,
            (math.width, math.height),
            hscroll_should_center(math.width, pane_w),
            formula_el(math),
        );
        let mut inner = div().relative().w_full().min_w_0().child(pane);
        if let Some(eqno) = eqno {
            inner = inner.child(
                div()
                    .absolute()
                    .right(px(0.))
                    .top(px(0.))
                    .h(px(math.height.max(1.0)))
                    .flex()
                    .items_center()
                    .child(Self::eqno_el(eqno, font)),
            );
        }
        div().w_full().min_w_0().py_3().child(inner).into_any()
    }

    fn eqno_el(eqno: &Eqno, font: ContentFontSize) -> AnyElement {
        if let Some(math) = &eqno.math {
            formula_el(math).into_any_element()
        } else {
            let m = font.metrics();
            div()
                .text_size(px(m.display_math))
                .line_height(px(m.display_math + 4.0))
                .text_color(rgb(theme::INK))
                .child(SharedString::from(crate::math::format_eqno(&eqno.raw)))
                .into_any()
        }
    }

    fn render_table_preview(
        &mut self,
        i: usize,
        layout: &PreviewLayout,
        font: ContentFontSize,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let sel = self.preview.sel.clone();
        let mut wrap = div()
            .id(SharedString::from(format!("tbl-{i}")))
            .relative()
            .flex_shrink_0()
            .font_family(theme::SERIF_FONT)
            .w(px(layout.width.max(1.0)))
            .h(px(layout.height.max(1.0)))
            .border_t(px(1.5))
            .border_b(px(1.5))
            .border_color(rgb(theme::TABLE_RULE))
            .overflow_hidden();
        for cell in &layout.cells {
            let header = cell.header;
            let lines = seg_lines_with_offsets(&cell.segs);
            let stacked = lines.len() > 1;
            let cell_id = format!("c-{i}-{}-{}", cell.row, cell.col);
            let body = if stacked {
                let mut col = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_0();
                for (k, (base, line)) in lines.iter().enumerate() {
                    col = col.child(self.render_segs(
                        format!("{cell_id}-{k}"),
                        (&cell_id, *base),
                        line,
                        false,
                        font,
                        cx,
                    ));
                }
                col.into_any()
            } else {
                self.render_segs(cell_id.clone(), (&cell_id, 0), &cell.segs, false, font, cx)
            };
            let is_bottom_edge = cell.y + cell.h >= layout.height - 2.0;
            wrap = wrap.child(
                div()
                    .id(SharedString::from(cell_id.clone()))
                    .absolute()
                    .left(px(cell.x))
                    .top(px(cell.y))
                    .w(px(cell.w))
                    .h(px(cell.h))
                    .px(px(layout.pad_x))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .when(cell.wrap, |d| d.whitespace_normal())
                    .when(!cell.wrap, |d| d.whitespace_nowrap())
                    .when(cell.centered, |d| d.text_center().justify_center())
                    .when(header, |d| {
                        d.border_b_1()
                            .border_color(rgb(theme::BORDER))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT))
                    })
                    .when(!header && !is_bottom_edge, |d| {
                        d.border_b_1().border_color(rgb(theme::BORDER_SOFT))
                    })
                    .when(!header, |d| d.text_color(rgb(theme::INK)))
                    .text_size(px(font.metrics().caption))
                    .line_height(px(font.metrics().table_line))
                    .child(body)
                    .child(selection_area(cell_id, sel.clone())),
            );
        }
        wrap
    }

    fn render_segs(
        &mut self,
        id: String,
        place: (&str, usize),
        segs: &[InlineSeg],
        paragraph: bool,
        font: ContentFontSize,
        cx: &mut App,
    ) -> AnyElement {
        let (key, base) = place;
        let active = self.preview.draft.as_ref().is_some_and(|frame| {
            frame.streaming_text
                && id == format!("p-{}", frame.blocks.len() - 1)
                && !super::scroll::reduced_motion(cx)
        });
        if !segs_have_glyphs(segs) {
            let text = segs
                .iter()
                .map(|s| match s {
                    InlineSeg::Text(t) => t.as_str(),
                    _ => "",
                })
                .collect::<Vec<_>>()
                .join("");
            return div()
                .w_full()
                .min_w_0()
                .child(if self.preview.draft.is_some() {
                    draft_text(text, if active { 0 } else { FADE.len() })
                } else {
                    selectable_text(id, key.to_string(), base, text, self.preview.sel.clone())
                        .into_any_element()
                })
                .into_any();
        }
        let selectable = self.preview.draft.is_none();
        let (_, ranges) = concat_inline_segs(segs);
        let m = font.metrics();
        let table_cell = id.starts_with("c-");
        let mut row = div()
            .id(SharedString::from(format!("{id}-row")))
            .min_w_0()
            .flex()
            .flex_row()
            .when(!table_cell, |d| d.w_full().flex_wrap())
            .when(table_cell, |d| d.flex_none())
            .items_baseline()
            .when(paragraph, |d| {
                d.text_size(px(m.body))
                    .line_height(px(m.body_line))
                    .text_color(rgb(theme::INK))
            });
        let sel = self.preview.sel.clone();
        let (font_size, line_h) = if paragraph {
            (m.body, m.body_line)
        } else {
            (m.caption, m.table_line)
        };
        let text = cx.text_system();
        let face = text.resolve_font(&gpui::Font::default());
        let ascent = f32::from(text.ascent(face, px(font_size)));
        let descent = f32::from(text.descent(face, px(font_size))).abs();
        let baseline = (line_h + ascent - descent) * 0.5;
        let mut before_punctuation = None;
        for (j, seg) in segs.iter().enumerate() {
            let glue = next_text_starts_with_space(segs.get(j + 1));
            let math_on = selectable && {
                let seg_range = (base + ranges[j].start)..(base + ranges[j].end);
                sel.borrow()
                    .span_in(key)
                    .is_some_and(|r| ranges_overlap(&r, &seg_range))
            };
            let text_run = |k: usize, off: usize, tok: String| {
                let run = div()
                    .flex_shrink_0()
                    .text_size(px(font_size))
                    .line_height(px(line_h))
                    .text_color(rgb(theme::INK));
                if selectable {
                    let run_id = SharedString::from(format!("{id}-t-{j}-{k}"));
                    run.id(run_id.clone())
                        .child(selectable_text(
                            run_id,
                            key.to_string(),
                            base + ranges[j].start + off,
                            tok,
                            sel.clone(),
                        ))
                        .into_any()
                } else {
                    let trailing = match seg {
                        InlineSeg::Text(t) if active && j + 1 == segs.len() => {
                            t[off + tok.len()..].chars().take(FADE.len()).count()
                        }
                        _ => FADE.len(),
                    };
                    run.child(draft_text(tok, trailing)).into_any()
                }
            };
            match seg {
                InlineSeg::Text(t) => {
                    for (k, (off, tok)) in wrap_units(t).into_iter().enumerate() {
                        if tok.is_empty() {
                            continue;
                        }
                        let run = text_run(k, off, tok);
                        row = if let Some(formula) = before_punctuation.take() {
                            row.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_baseline()
                                    .child(formula)
                                    .child(run),
                            )
                        } else {
                            row.child(run)
                        };
                    }
                }
                InlineSeg::TextScript { nucleus, glyph } => {
                    let units = wrap_units(nucleus);
                    let last = units.iter().rposition(|(_, tok)| !tok.is_empty());
                    if last.is_none() {
                        row = row.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_baseline()
                                .flex_shrink_0()
                                .when(math_on, |d| d.bg(theme::accent_soft()))
                                .child(script_el(glyph, line_h, baseline))
                                .when(glue, |d| d.child(glue_el(paragraph, font))),
                        );
                        continue;
                    }
                    for (k, (off, tok)) in units.into_iter().enumerate() {
                        if tok.is_empty() {
                            continue;
                        }
                        let run = text_run(k, off, tok);
                        if Some(k) == last {
                            row = row.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_none()
                                    .items_baseline()
                                    .flex_shrink_0()
                                    .when(math_on, |d| d.bg(theme::accent_soft()))
                                    .child(run)
                                    .child(script_el(glyph, line_h, baseline))
                                    .when(glue, |d| d.child(glue_el(paragraph, font))),
                            );
                        } else {
                            row = row.child(run);
                        }
                    }
                }
                InlineSeg::Error { source, error } => {
                    if table_cell {
                        row = row.child(div().font_family(theme::SOURCE_FONT).child(
                            selectable_text(
                                format!("{id}-error-{j}"),
                                key.to_string(),
                                base + ranges[j].start,
                                source.clone(),
                                self.preview.sel.clone(),
                            ),
                        ));
                    } else {
                        row = row.child(self.render_source_failure(
                            FailureBlock {
                                id: format!("{id}-error-{j}"),
                                source: source.clone(),
                                error: Some(error.clone()),
                                binding: selectable.then(|| SourceBinding {
                                    key: key.to_string(),
                                    offset: base + ranges[j].start,
                                    area: false,
                                }),
                            },
                            font,
                            cx,
                        ));
                    }
                }
                InlineSeg::Math { math, .. } => {
                    let glyph = inline_formula(math, line_h, baseline, 0.);
                    let formula = div()
                        .flex()
                        .flex_none()
                        .items_baseline()
                        .px_1()
                        .when(math_on, |d| d.bg(theme::accent_soft()))
                        .child(glyph)
                        .when(glue, |d| d.child(glue_el(paragraph, font)));
                    if matches!(segs.get(j + 1), Some(InlineSeg::Text(t)) if t.starts_with(closing_punctuation))
                    {
                        before_punctuation = Some(formula);
                    } else {
                        row = row.child(formula);
                    }
                }
            }
        }
        row.into_any()
    }
}

fn formula_el(math: &Formula) -> impl IntoElement + use<> {
    let math = math.clone();
    let (width, height) = (px(math.width), px(math.height));
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            math.paint(bounds.origin, window, cx);
        },
    )
    .w(width)
    .h(height)
    .flex_shrink_0()
}

fn script_el(glyph: &ScriptGlyph, line_h: f32, baseline: f32) -> gpui::Div {
    let shift = match glyph.kind {
        ScriptKind::Sub => line_h * 0.12,
        ScriptKind::Super => -line_h * 0.25,
    };
    inline_formula(&glyph.math, line_h, baseline, shift)
}

fn inline_formula(math: &Formula, line_h: f32, baseline: f32, shift: f32) -> gpui::Div {
    let above = math.baseline - shift;
    let top = above.max(baseline);
    let bottom = line_h - baseline;
    // GPUI text leaves expose the line box bottom to flex. The first child
    // sets that same anchor, with extra room below for deep fractions.
    div()
        .flex()
        .flex_none()
        .items_start()
        .child(div().w_0().h(px(top + bottom)))
        .child(div().pt(px(top - above)).child(formula_el(math)))
}

const EQNO_GAP: f32 = 12.0;

fn eqno_should_trail(math_w: f32, tag_w: f32, pane_w: f32) -> bool {
    // Centering leaves only half the remaining width on the number's side.
    pane_w > 1.0 && (pane_w - math_w) / 2. < tag_w + EQNO_GAP
}

/// Split a cell into rendered lines and remember where each line starts in
/// the cell's whole text, so a selection can continue across its newlines.
fn seg_lines_with_offsets(segs: &[InlineSeg]) -> Vec<(usize, Vec<InlineSeg>)> {
    let mut base = 0;
    segs_lines(segs)
        .into_iter()
        .map(|line| {
            let start = base;
            base += concat_inline_segs(&line).0.len() + 1;
            (start, line)
        })
        .collect()
}

/// Read-only selection units in visual/document reading order.
///
/// The old implementation only listed paragraphs; table cells could only be
/// selected in place. Cells now join the same ordered list, with tabs inside
/// a row and newlines between rows for copied text. Display math stays
/// outside the list: it is painted from outlines, not text.
fn selection_blocks(
    blocks: &[PreviewBlock],
    raw_fallback: Option<&str>,
    show_diagnostics: bool,
) -> Vec<SelectBlock> {
    let mut units = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        match block {
            PreviewBlock::Paragraph(segs)
            | PreviewBlock::Heading { segs, .. }
            | PreviewBlock::Caption(segs) => {
                units.push(SelectBlock::flow(
                    format!("p-{i}"),
                    concat_inline_segs(segs).0,
                ));
                if show_diagnostics {
                    for (j, seg) in segs.iter().enumerate() {
                        if let InlineSeg::Error { error, .. } = seg {
                            units.push(SelectBlock::flow(
                                format!("p-{i}-error-{j}-diag"),
                                error.clone(),
                            ));
                        }
                    }
                }
            }
            PreviewBlock::Fallback(text) => {
                let text = raw_fallback.unwrap_or(text);
                units.push(SelectBlock::flow(format!("f-{i}"), text.to_string()));
            }
            PreviewBlock::Error { source, error } => {
                let text = raw_fallback.unwrap_or(source);
                units.push(SelectBlock::flow(format!("f-{i}"), text.to_string()));
                if show_diagnostics {
                    units.push(SelectBlock::flow(format!("f-{i}-diag"), error.clone()));
                }
            }
            PreviewBlock::Table(layout) => {
                let mut previous_row: Option<usize> = None;
                for cell in &layout.cells {
                    let separator = match previous_row {
                        None => "\n\n",
                        Some(row) if row == cell.row => "\t",
                        Some(_) => "\n",
                    };
                    units.push(SelectBlock {
                        key: format!("c-{i}-{}-{}", cell.row, cell.col),
                        text: concat_inline_segs(&cell.segs).0.into(),
                        separator,
                    });
                    previous_row = Some(cell.row);
                }
                if show_diagnostics {
                    for cell in &layout.cells {
                        for (j, seg) in cell.segs.iter().enumerate() {
                            if let InlineSeg::Error { source, error } = seg {
                                let id = format!("table-error-{i}-{}-{}-{j}", cell.row, cell.col);
                                units.push(SelectBlock::flow(id.clone(), source.clone()));
                                units.push(SelectBlock::flow(format!("{id}-diag"), error.clone()));
                            }
                        }
                    }
                }
            }
            PreviewBlock::Display { .. } => {}
        }
    }
    units
}

fn concat_inline_segs(segs: &[InlineSeg]) -> (String, Vec<std::ops::Range<usize>>) {
    let mut text = String::new();
    let mut ranges = Vec::with_capacity(segs.len());
    for seg in segs {
        let start = text.len();
        match seg {
            InlineSeg::Text(t) => text.push_str(t),
            InlineSeg::Error { source, .. } => text.push_str(source),
            InlineSeg::TextScript { nucleus, glyph } => {
                text.push_str(nucleus);
                text.push('$');
                text.push_str(&glyph.tex);
                text.push('$');
            }
            InlineSeg::Math { tex, .. } => {
                text.push('$');
                text.push_str(tex);
                text.push('$');
            }
        }
        ranges.push(start..text.len());
    }
    (text, ranges)
}

fn ranges_overlap(a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn segs_have_glyphs(segs: &[InlineSeg]) -> bool {
    segs.iter().any(|s| !matches!(s, InlineSeg::Text(_)))
}

fn next_text_starts_with_space(next: Option<&InlineSeg>) -> bool {
    let text = match next {
        Some(InlineSeg::Text(t)) => t.as_str(),
        Some(InlineSeg::TextScript { nucleus, .. }) => nucleus.as_str(),
        _ => return false,
    };
    text.chars().next().is_some_and(char::is_whitespace)
}

fn glue_el(paragraph: bool, font: ContentFontSize) -> gpui::Div {
    let m = font.metrics();
    // A flex item whose only text is U+0020 collapses to zero width.
    div()
        .flex_shrink_0()
        .when(paragraph, |d| {
            d.text_size(px(m.body)).line_height(px(m.body_line))
        })
        .when(!paragraph, |d| {
            d.text_size(px(m.caption)).line_height(px(m.table_line))
        })
        .child("\u{00A0}")
}

/// Break a text run at wrap opportunities: Latin words and CJK characters.
///
/// Whitespace is glue, not a box. CSS `white-space: normal` discards
/// collapsible spaces at the start of a line; a space that is its own flex
/// item would wrap onto the next row and indent it. Trailing glue stays on
/// the previous word so the gap sits at the end of the line, never the start.
fn wrap_units(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let ch = text[i..]
            .chars()
            .next()
            .expect("byte index at char boundary");
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        let start = i;
        if is_cjk(ch) {
            i += ch.len_utf8();
        } else {
            i += ch.len_utf8();
            while i < text.len() {
                let c = text[i..].chars().next().expect("char");
                if c.is_whitespace() || is_cjk(c) {
                    break;
                }
                i += c.len_utf8();
            }
        }
        while i < text.len() {
            let c = text[i..].chars().next().expect("char");
            if !c.is_whitespace() && !closing_punctuation(c) {
                break;
            }
            i += c.len_utf8();
        }
        out.push((start, text[start..i].to_string()));
    }
    out
}

fn closing_punctuation(c: char) -> bool {
    "，。；：！？、）】》」』".contains(c)
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3000}'..='\u{303F}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FFEF}'
    )
}

#[cfg(test)]
mod tests {
    use super::{
        concat_inline_segs, next_text_starts_with_space, seg_lines_with_offsets, selection_blocks,
        wrap_units,
    };
    use crate::preview::{InlineSeg, PlacedCell, PreviewBlock, PreviewLayout};

    fn placed(row: usize, col: usize, text: &str) -> PlacedCell {
        PlacedCell {
            row,
            col,
            x: 0.,
            y: 0.,
            w: 10.,
            h: 10.,
            segs: vec![InlineSeg::Text(text.into())],
            header: false,
            centered: false,
            wrap: false,
            colspan: 1,
            rowspan: 1,
        }
    }

    #[test]
    fn selection_blocks_include_table_cells_in_reading_order() {
        let table = PreviewLayout {
            width: 20.,
            height: 20.,
            pad_x: 8.,
            cells: vec![
                placed(0, 0, "A"),
                placed(0, 1, "B"),
                placed(1, 0, "C"),
                placed(1, 1, "D"),
            ],
        };
        let blocks = selection_blocks(
            &[
                PreviewBlock::Paragraph(vec![InlineSeg::Text("Intro".into())]),
                PreviewBlock::Table(table),
                PreviewBlock::Caption(vec![InlineSeg::Text("Cap".into())]),
            ],
            None,
            false,
        );
        let keys: Vec<&str> = blocks.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(
            keys,
            ["p-0", "c-1-0-0", "c-1-0-1", "c-1-1-0", "c-1-1-1", "p-2"]
        );
        let separators: Vec<&str> = blocks.iter().map(|b| b.separator).collect();
        assert_eq!(separators, ["\n\n", "\n\n", "\t", "\n", "\t", "\n\n"]);
        assert_eq!(blocks[1].text.as_ref(), "A");
        assert_eq!(blocks[4].text.as_ref(), "D");
    }

    #[test]
    fn single_fallback_can_use_the_raw_source_text() {
        let blocks = selection_blocks(
            &[PreviewBlock::Fallback("<table>broken</table>".into())],
            Some("edited raw source"),
            false,
        );
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].key, "f-0");
        assert_eq!(blocks[0].text.as_ref(), "edited raw source");
    }

    #[test]
    fn diagnostics_join_the_selection_order_after_their_source() {
        let failed_inline = PreviewBlock::Paragraph(vec![
            InlineSeg::Text("before ".into()),
            InlineSeg::Error {
                source: r"$\frac{$".into(),
                error: "ratex parse: unexpected end".into(),
            },
            InlineSeg::Text(" after".into()),
        ]);
        let failed_block = PreviewBlock::Error {
            source: r"$$\frac{$$".into(),
            error: "display parse: unexpected end".into(),
        };
        let blocks = selection_blocks(&[failed_inline, failed_block], None, true);
        let keys: Vec<&str> = blocks.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, ["p-0", "p-0-error-1-diag", "f-1", "f-1-diag",]);
        assert_eq!(blocks[0].text.as_ref(), r"before $\frac{$ after");
        assert_eq!(blocks[1].text.as_ref(), "ratex parse: unexpected end");
        assert_eq!(blocks[3].text.as_ref(), "display parse: unexpected end");

        let without_diagnostics = selection_blocks(
            &[
                PreviewBlock::Paragraph(vec![InlineSeg::Error {
                    source: r"$\frac{$".into(),
                    error: "ratex parse: unexpected end".into(),
                }]),
                PreviewBlock::Error {
                    source: r"$$\frac{$$".into(),
                    error: "display parse: unexpected end".into(),
                },
            ],
            None,
            false,
        );
        assert_eq!(
            without_diagnostics
                .iter()
                .map(|b| b.key.as_str())
                .collect::<Vec<_>>(),
            ["p-0", "f-1"]
        );

        let table = PreviewLayout {
            width: 20.,
            height: 20.,
            pad_x: 8.,
            cells: vec![PlacedCell {
                segs: vec![InlineSeg::Error {
                    source: r"$\frac{$".into(),
                    error: "table cell parse error".into(),
                }],
                ..placed(0, 0, "")
            }],
        };
        let with_table = selection_blocks(&[PreviewBlock::Table(table)], None, true);
        assert_eq!(
            with_table
                .iter()
                .map(|b| b.key.as_str())
                .collect::<Vec<_>>(),
            ["c-0-0-0", "table-error-0-0-0-0", "table-error-0-0-0-0-diag",]
        );
        assert_eq!(with_table[2].text.as_ref(), "table cell parse error");
    }

    #[test]
    fn cell_line_offsets_match_the_cell_text() {
        let segs = vec![InlineSeg::Text("PASCAL\nmulti-line".into())];
        let full = concat_inline_segs(&segs).0;
        let lines = seg_lines_with_offsets(&segs);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0, 0);
        assert_eq!(lines[1].0, "PASCAL".len() + 1);
        let mut joined = String::new();
        for (i, (base, line)) in lines.iter().enumerate() {
            let text = concat_inline_segs(line).0;
            assert_eq!(&full[*base..*base + text.len()], text);
            if i > 0 {
                joined.push('\n');
            }
            joined.push_str(&text);
        }
        assert_eq!(joined, full);
    }

    #[test]
    fn wrap_units_breaks_on_spaces() {
        let parts = wrap_units("hello world");
        assert_eq!(parts, vec![(0, "hello ".into()), (6, "world".into())]);
    }

    #[test]
    fn wrap_units_does_not_emit_leading_space() {
        let parts = wrap_units(" world");
        assert_eq!(parts, vec![(1, "world".into())]);
    }

    #[test]
    fn glue_follows_atom_when_next_text_has_space() {
        assert!(next_text_starts_with_space(Some(&InlineSeg::Text(
            " by 2.65%".into()
        ))));
        let runs = crate::preview::inline_preview("$x$ by 2.65%, and AP${}_{75}$");
        assert!(matches!(runs.get(1), Some(InlineSeg::TextScript { .. })));
        assert!(next_text_starts_with_space(runs.get(1)));
        assert!(!next_text_starts_with_space(Some(&InlineSeg::Text(
            ", and".into()
        ))));
        assert!(!next_text_starts_with_space(None));
    }

    #[test]
    fn mixed_selection_preserves_the_original_formula() {
        let text = r"亮核宽度$W\sim U(220,500)$像素";
        let (copy, ranges) = super::concat_inline_segs(&crate::preview::inline_preview(text));
        assert_eq!(copy, text);
        assert_eq!(&copy[ranges[1].clone()], r"$W\sim U(220,500)$");
    }

    #[test]
    fn wrap_units_attaches_double_space_to_previous_word() {
        let parts = wrap_units("hello  world");
        assert_eq!(parts, vec![(0, "hello  ".into()), (7, "world".into())]);
    }

    #[test]
    fn wrap_units_breaks_cjk_per_char() {
        let parts = wrap_units("你好");
        assert_eq!(parts, vec![(0, "你".into()), ("你".len(), "好".into())]);
    }

    #[test]
    fn wrap_units_keep_closing_punctuation_with_the_previous_word() {
        let parts = wrap_units("弧度。坐标");
        assert_eq!(parts[1], ("弧".len(), "度。".into()));
        assert_eq!(parts[2].0, "弧度。".len());
    }

    #[test]
    fn wrap_units_keeps_latin_word() {
        let parts = wrap_units("E=mc^2");
        assert_eq!(parts, vec![(0, "E=mc^2".into())]);
    }

    #[test]
    fn eqno_mode_ignores_unmeasured_pane() {
        assert!(!super::eqno_should_trail(200.0, 24.0, 0.0));
        assert!(!super::eqno_should_trail(200.0, 24.0, 400.0));
        assert!(super::eqno_should_trail(200.0, 24.0, 220.0));
    }

    #[test]
    fn equation_number_needs_a_gap_to_the_right_of_centered_math() {
        assert!(super::eqno_should_trail(372., 24., 418.));
        assert!(!super::eqno_should_trail(372., 24., 444.));
    }
}
