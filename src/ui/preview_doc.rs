use gpui::{
    AnyElement, App, Context, EntityId, MouseButton, SharedString, canvas, div, prelude::*, px, rgb,
};

use super::main_window::MainWindow;
use super::scroll::{Bar, h_scroll_pane, hscroll_should_center};
use super::selectable::{selectable_run, selectable_text};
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

impl MainWindow {
    pub(crate) fn preview_element(
        &mut self,
        doc_id: Uuid,
        status: &DocStatus,
        pane_w: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if let Some(doc) = self.state.read(cx).doc(doc_id) {
            if let Some(error) = doc
                .source_error
                .as_ref()
                .filter(|_| doc.source_feedback_ready())
            {
                let source = doc.raw_text.clone().unwrap_or_default();
                let error = error.clone();
                let font = self.state.read(cx).prefs.content_font;
                self.preview
                    .sel
                    .borrow_mut()
                    .set_flow(vec![("source-error".into(), source.clone().into())]);
                return self.render_source_failure(
                    "source-error".into(),
                    source,
                    Some(error),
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
            self.preview.sel.borrow_mut().set_flow(Vec::new());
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
            self.preview.sel.borrow_mut().set_flow(Vec::new());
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
                    if event.button != MouseButton::Left {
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

        if self.preview.draft.is_none() {
            let flow: Vec<(String, SharedString)> = blocks
                .iter()
                .enumerate()
                .filter_map(|(i, block)| match block {
                    PreviewBlock::Paragraph(segs)
                    | PreviewBlock::Heading { segs, .. }
                    | PreviewBlock::Caption(segs) => {
                        Some((format!("p-{i}"), concat_inline_segs(segs).0.into()))
                    }
                    PreviewBlock::Fallback(text) | PreviewBlock::Error { source: text, .. } => {
                        Some((format!("f-{i}"), text.clone().into()))
                    }
                    PreviewBlock::Display { .. } | PreviewBlock::Table(_) => None,
                })
                .collect();
            self.preview.sel.borrow_mut().set_flow(flow);
        }

        for (i, block) in blocks.iter().enumerate() {
            col = col.child(self.render_preview_block(i, block, view, pane_w, font, cx));
        }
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
        match block {
            PreviewBlock::Paragraph(segs) => {
                let has_math = segs_have_glyphs(segs);
                div()
                    .id(SharedString::from(format!("p-{i}")))
                    .w_full()
                    .min_w_0()
                    .when(!has_math, |d| {
                        d.text_size(px(m.body))
                            .line_height(px(m.body_line))
                            .text_color(rgb(theme::INK))
                            .whitespace_normal()
                    })
                    .child(self.render_segs(format!("p-{i}"), segs, true, font, cx))
                    .into_any()
            }
            PreviewBlock::Heading { role, segs } => {
                let doc_title = *role == crate::doc::BlockRole::DocTitle;
                div()
                    .id(SharedString::from(format!("p-{i}")))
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
                    .child(self.render_segs(format!("p-{i}"), segs, false, font, cx))
                    .into_any()
            }
            PreviewBlock::Caption(segs) => div()
                .id(SharedString::from(format!("p-{i}")))
                .w_full()
                .min_w_0()
                .text_size(px(m.caption))
                .text_color(rgb(theme::MUTED))
                .child(self.render_segs(format!("p-{i}"), segs, false, font, cx))
                .into_any(),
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
                            column = column.child(self.render_source_failure(
                                format!("table-error-{i}-{}-{}-{j}", cell.row, cell.col),
                                source.clone(),
                                Some(error.clone()),
                                font,
                                cx,
                            ));
                        }
                    }
                }
                column.into_any()
            }
            PreviewBlock::Fallback(text) => {
                self.render_source_failure(format!("f-{i}"), text.clone(), None, font, cx)
            }
            PreviewBlock::Error { source, error } => self.render_source_failure(
                format!("f-{i}"),
                source.clone(),
                Some(error.clone()),
                font,
                cx,
            ),
        }
    }

    fn render_source_failure(
        &mut self,
        id: String,
        source: String,
        error: Option<String>,
        font: ContentFontSize,
        cx: &App,
    ) -> AnyElement {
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
        let current = self.state.read(cx).selected_doc().is_some_and(|doc| {
            !doc.source_pending
                && doc.source_feedback_ready()
                && (doc.source_error.is_some()
                    || self
                        .media
                        .derived
                        .as_ref()
                        .is_some_and(|d| d.id == doc.id && d.revision == doc.revision))
        });
        let m = font.metrics();
        let copy = source.clone();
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
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .bg(rgb(theme::BG))
                    .continuous(theme::RADIUS_CONTROL)
                    .font_family(theme::SOURCE_FONT)
                    .text_size(px(m.body))
                    .line_height(px(m.body_line))
                    .text_color(rgb(theme::INK))
                    .child(selectable_text(
                        id.clone(),
                        source,
                        self.preview.sel.clone(),
                    )),
            )
            .when(current, |d| {
                d.children(error.map(|error| {
                    let scroll = self.preview.nested_scroll(format!("{id}-error"));
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .pl_3()
                        .border_l_1()
                        .border_color(rgb(theme::BORDER))
                        .child(
                            div()
                                .id(SharedString::from(format!("{id}-error-scroll")))
                                .w_full()
                                .min_w_0()
                                .max_h(px(108.))
                                .pr(px(16.))
                                .overflow_y_scroll()
                                .track_scroll(&scroll.handle)
                                .font_family(theme::SOURCE_FONT)
                                .text_size(px(m.caption))
                                .line_height(px(m.table_line))
                                .text_color(rgb(theme::MUTED))
                                .child(selectable_text(
                                    format!("{id}-error"),
                                    error,
                                    self.preview.sel.clone(),
                                )),
                        )
                        .child(scroll.overlay(Bar::Right(16.)))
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
            let lines = segs_lines(&cell.segs);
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
                for (k, line) in lines.iter().enumerate() {
                    col = col.child(self.render_segs(
                        format!("{cell_id}-{k}"),
                        line,
                        false,
                        font,
                        cx,
                    ));
                }
                col.into_any()
            } else {
                self.render_segs(cell_id.clone(), &cell.segs, false, font, cx)
            };
            let is_bottom_edge = cell.y + cell.h >= layout.height - 2.0;
            wrap = wrap.child(
                div()
                    .id(SharedString::from(cell_id))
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
                    .child(body),
            );
        }
        wrap
    }

    fn render_segs(
        &mut self,
        id: String,
        segs: &[InlineSeg],
        paragraph: bool,
        font: ContentFontSize,
        cx: &mut App,
    ) -> AnyElement {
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
                    selectable_text(id, text, self.preview.sel.clone()).into_any_element()
                })
                .into_any();
        }
        let selection = self
            .preview
            .draft
            .is_none()
            .then(|| concat_inline_segs(segs));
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
            let math_on = selection.as_ref().is_some_and(|(para_text, ranges)| {
                sel.borrow()
                    .span_in(&id, para_text.len())
                    .is_some_and(|r| ranges_overlap(&r, &ranges[j]))
            });
            let text_run = |k: usize, off: usize, tok: String| {
                let run = div()
                    .flex_shrink_0()
                    .text_size(px(font_size))
                    .line_height(px(line_h))
                    .text_color(rgb(theme::INK));
                if let Some((para_text, ranges)) = &selection {
                    let run_id = SharedString::from(format!("{id}-t-{j}-{k}"));
                    run.id(run_id.clone())
                        .child(selectable_run(
                            run_id,
                            id.clone(),
                            tok,
                            para_text.clone(),
                            ranges[j].start + off,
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
                                source.clone(),
                                self.preview.sel.clone(),
                            ),
                        ));
                    } else {
                        row = row.child(self.render_source_failure(
                            format!("{id}-error-{j}"),
                            source.clone(),
                            Some(error.clone()),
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
    use super::{next_text_starts_with_space, wrap_units};
    use crate::preview::InlineSeg;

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
