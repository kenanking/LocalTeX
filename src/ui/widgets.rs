use gpui::{
    AnyElement, AnyView, App, MouseButton, Pixels, SharedString, Window, div, prelude::*, px,
    relative, rgb, svg,
};

use super::icon_motion::IconButton;
use super::theme;
use crate::doc::OcrMeta;
use crate::export::CopyKind;
use crate::i18n::t;

// The pinned GPUI exposes no disabled setter for Div accessibility properties.
// Keep its layout and input handling, adding the native disabled state only.
pub(super) struct ButtonElement {
    pub(super) element: gpui::Stateful<gpui::Div>,
    pub(super) enabled: bool,
}

impl gpui::Element for ButtonElement {
    type RequestLayoutState = <gpui::Stateful<gpui::Div> as gpui::Element>::RequestLayoutState;
    type PrepaintState = <gpui::Stateful<gpui::Div> as gpui::Element>::PrepaintState;

    fn id(&self) -> Option<gpui::ElementId> {
        gpui::Element::id(&self.element)
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.element.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        self.element.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.element
            .prepaint(id, inspector_id, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element
            .paint(id, inspector_id, bounds, layout, prepaint, window, cx);
    }

    fn a11y_role(&self) -> Option<gpui::Role> {
        self.element.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        self.element.write_a11y_info(node);
        if !self.enabled {
            node.set_disabled();
        }
    }
}

/// Hover card for icon chrome. GPUI already owns delay / placement /
/// dismissal via `.tooltip()`; this is only the view it asks for.
/// Adapted from Waku's tooltip surface.
pub struct Tooltip {
    label: SharedString,
    preview: Option<SharedString>,
}

impl Tooltip {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            preview: None,
        }
    }

    pub fn build(self, _window: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|_| self).into()
    }

    pub fn text(
        label: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let label = label.into();
        move |window, cx| Tooltip::new(label.clone()).build(window, cx)
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div().pt(px(4.)).pl(px(2.)).child(
            div()
                .px(px(7.))
                .py(px(4.))
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::BORDER))
                .bg(rgb(theme::BG_RAISED))
                .text_xs()
                .text_color(rgb(theme::MUTED))
                .child(self.label.clone())
                .when_some(self.preview.clone(), |d, preview| {
                    d.flex().flex_col().text_color(rgb(theme::TEXT)).child(
                        div()
                            .max_w(px(320.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .text_color(rgb(theme::MUTED))
                            .child(preview),
                    )
                }),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Library,
    Snip,
    Upload,
    Paste,
    Draw,
    Source,
    Eraser,
    Undo,
    Redo,
    Word,
    Delete,
    Settings,
    Copy,
    Save,
    Pause,
    Resume,
    Folder,
    Check,
    Reset,
    Collapse,
    Expand,
    Corners,
    Close,
    External,
    Notice,
    Release,
    Shield,
}

impl IconKind {
    pub fn asset_path(self) -> &'static str {
        match self {
            Self::Library => "icons/library.svg",
            Self::Snip => "icons/snip.svg",
            Self::Upload => "icons/upload.svg",
            Self::Paste => "icons/paste.svg",
            Self::Draw => "icons/draw.svg",
            Self::Source => "icons/source.svg",
            Self::Eraser => "icons/eraser.svg",
            Self::Undo => "icons/undo.svg",
            Self::Redo => "icons/redo.svg",
            Self::Word => "icons/word.svg",
            Self::Delete => "icons/delete.svg",
            Self::Settings => "icons/settings.svg",
            Self::Copy => "icons/copy.svg",
            Self::Save => "icons/save.svg",
            Self::Pause => "icons/pause.svg",
            Self::Resume => "icons/resume.svg",
            Self::Folder => "icons/folder.svg",
            Self::Check => "icons/check.svg",
            Self::Reset => "icons/reset.svg",
            Self::Collapse => "icons/collapse.svg",
            Self::Expand => "icons/expand.svg",
            Self::Corners => "icons/corners.svg",
            Self::Close => "icons/close.svg",
            Self::External => "icons/external.svg",
            Self::Notice => "icons/notice.svg",
            Self::Release => "icons/release.svg",
            Self::Shield => "icons/shield.svg",
        }
    }

    #[cfg(test)]
    pub(super) const ALL: [Self; 27] = [
        Self::Library,
        Self::Snip,
        Self::Upload,
        Self::Paste,
        Self::Draw,
        Self::Source,
        Self::Eraser,
        Self::Undo,
        Self::Redo,
        Self::Word,
        Self::Delete,
        Self::Settings,
        Self::Copy,
        Self::Save,
        Self::Pause,
        Self::Resume,
        Self::Folder,
        Self::Check,
        Self::Reset,
        Self::Collapse,
        Self::Expand,
        Self::Corners,
        Self::Close,
        Self::External,
        Self::Notice,
        Self::Release,
        Self::Shield,
    ];
}

pub struct IconBtnSize {
    pub hit: Pixels,
    pub glyph: Pixels,
    pub kbd: Option<char>,
}

pub fn icon_btn(
    id: impl Into<SharedString>,
    kind: IconKind,
    hint: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    icon_btn_sized(
        id,
        kind,
        hint,
        active,
        enabled,
        IconBtnSize {
            hit: px(32.),
            glyph: px(18.),
            kbd: None,
        },
        on_click,
    )
}

pub fn icon_btn_sized(
    id: impl Into<SharedString>,
    kind: IconKind,
    hint: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    size: IconBtnSize,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    let hint = hint.into();
    let element = div()
        .id(id.clone())
        .accessibility_id(id)
        .role(gpui::Role::Button)
        .aria_label(hint.clone())
        .aria_selected(active)
        .when(enabled, |d| d.focusable().tab_stop(true))
        .focus_visible(theme::focus_ring)
        .when(!enabled, |d| d.aria_description("Unavailable"))
        .size(size.hit)
        .rounded_md()
        .flex()
        .items_center()
        .justify_center()
        .when(size.kbd.is_some(), |d| d.relative())
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.38))
        .when(active, |d| d.bg(theme::accent_soft()))
        .when(enabled && !active, |d| {
            d.hover(|d| d.bg(theme::row_hover()))
        })
        .when(enabled, |d| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| on_click(window, cx))
        })
        .tooltip(Tooltip::text(hint));
    IconButton::new(element, enabled, move |d, frame| {
        d.child(
            frame
                .svg(kind)
                .size(size.glyph)
                .flex_shrink_0()
                .text_color(rgb(theme::TEXT)),
        )
        .when_some(size.kbd, |d, digit| {
            d.child(
                div()
                    .absolute()
                    .right(px(3.))
                    .bottom(px(2.))
                    .text_size(px(9.))
                    .font_family("monospace")
                    .text_color(rgb(theme::MUTED))
                    .child(digit.to_string()),
            )
        })
    })
}

pub fn icon_btn_kbd(
    id: impl Into<SharedString>,
    kind: IconKind,
    hint: impl Into<SharedString>,
    digit: char,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    icon_btn_sized(
        id,
        kind,
        hint,
        active,
        enabled,
        IconBtnSize {
            hit: px(32.),
            glyph: px(16.),
            kbd: Some(digit),
        },
        on_click,
    )
}

pub fn switch(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    checked: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    div()
        .id(id.clone())
        .role(gpui::Role::Switch)
        .aria_label(label.into())
        .accessibility_id(id)
        .aria_toggled(if checked {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focusable()
        .tab_stop(true)
        .focus_visible(theme::focus_ring)
        .w(px(34.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .flex()
        .flex_shrink_0()
        .cursor_pointer()
        .when(checked, |d| d.bg(rgb(theme::ACCENT)).justify_end())
        .when(!checked, |d| d.bg(rgb(theme::TRACK_OFF)).justify_start())
        .hover(|d| d.opacity(0.85))
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(rgb(theme::BG_RAISED))
                .border_1()
                .border_color(rgb(theme::BORDER)),
        )
}

pub fn btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    filled: bool,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    action_btn(id, label, None, filled, enabled, on_click)
}

pub(super) fn action_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Option<IconKind>,
    filled: bool,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> IconButton {
    let id = id.into();
    let label = label.into();
    let element = div()
        .id(id.clone())
        .accessibility_id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .when(enabled, |d| d.focusable().tab_stop(true))
        .focus_visible(theme::focus_ring)
        .when(!enabled, |d| d.aria_description("Unavailable"))
        .px_3()
        .h(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_sm()
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.45))
        .when(filled && enabled, |d| {
            d.bg(rgb(theme::ACCENT)).text_color(rgb(theme::ON_ACCENT))
        })
        .when(!filled, |d| {
            d.bg(rgb(theme::BG_RAISED))
                .text_color(rgb(theme::TEXT))
                .border_1()
                .border_color(rgb(theme::BORDER))
        })
        .when(enabled, |d| d.hover(|d| d.opacity(0.88)))
        .when(enabled, |d| {
            d.on_click(move |_, window, cx| on_click(window, cx))
        });
    let Some(icon) = icon else {
        return IconButton::plain(element.child(label), enabled);
    };
    let color = if filled {
        theme::ON_ACCENT
    } else {
        theme::TEXT
    };
    IconButton::new(element.gap_1(), enabled, move |d, frame| {
        d.child(frame.svg(icon).size(px(16.)).text_color(rgb(color)))
            .child(label)
    })
}

pub fn ghost_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> ButtonElement {
    let id = id.into();
    let label = label.into();
    let element = div()
        .id(id.clone())
        .accessibility_id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .when(enabled, |d| d.focusable().tab_stop(true))
        .focus_visible(theme::focus_ring)
        .when(!enabled, |d| d.aria_description("Unavailable"))
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .rounded_sm()
        .text_xs()
        .text_color(rgb(theme::MUTED))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| d.bg(theme::row_hover()))
        })
        .when(!enabled, |d| d.opacity(0.45))
        .when(enabled, |d| {
            d.on_click(move |_, window, cx| on_click(window, cx))
        })
        .child(label);
    ButtonElement { element, enabled }
}

pub fn kbd_chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px_2()
        .h(px(22.))
        .flex()
        .items_center()
        .rounded_sm()
        .bg(rgb(theme::BG_SUNKEN))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .text_xs()
        .font_family("monospace")
        .text_color(rgb(theme::MUTED))
        .child(label.into())
}

pub fn segmented(items: impl IntoIterator<Item = AnyElement>) -> impl IntoElement {
    let mut row = div()
        .flex()
        .w_full()
        .min_w_0()
        .p_1()
        .rounded_md()
        .bg(rgb(theme::BG_SUNKEN))
        .border_1()
        .border_color(rgb(theme::BORDER));
    for item in items {
        row = row.child(item);
    }
    row
}

pub fn missing_image_slot(width: Pixels, height: Pixels) -> gpui::Div {
    div()
        .w(width)
        .h(height)
        .rounded_sm()
        .bg(rgb(theme::BG_SUNKEN))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(rgb(theme::MUTED))
        .child(t("detail.image_missing"))
}

pub fn seg_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = label.into();
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .id(id.into())
                .role(gpui::Role::RadioButton)
                .aria_label(label.clone())
                .aria_toggled(if active {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focusable()
                .tab_stop(true)
                .border_1()
                .border_color(gpui::rgba(0))
                .focus_visible(|style| style.border_color(rgb(theme::ACCENT)))
                .h(px(24.))
                .w_full()
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .text_xs()
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(rgb(theme::BG_RAISED)).text_color(rgb(theme::TEXT))
                })
                .when(!active, |d| {
                    d.text_color(rgb(theme::MUTED))
                        .hover(|d| d.text_color(rgb(theme::TEXT)))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| on_click(window, cx))
                .child(label),
        )
        .into_any()
}

pub fn status_dot(kind: theme::StatusKind) -> impl IntoElement {
    div()
        .size(px(7.))
        .rounded_full()
        .bg(theme::status_color(kind))
}

pub fn section_label(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(theme::MUTED))
        .child(text.into())
}

/// Pill tab for the settings header (reference-style segmented switcher).
pub fn pill_tab(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    focus: &gpui::FocusHandle,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = label.into();
    div()
        .id(id.into())
        .role(gpui::Role::Tab)
        .aria_label(label.clone())
        .aria_selected(active)
        .track_focus(focus)
        .tab_stop(active)
        .focus_visible(theme::focus_ring)
        .h(px(26.))
        .px_3()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .cursor_pointer()
        .when(active, |d| {
            d.bg(rgb(theme::BG_RAISED))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .text_color(rgb(theme::TEXT))
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!active, |d| {
            d.text_color(rgb(theme::MUTED))
                .hover(|d| d.text_color(rgb(theme::TEXT)))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label)
        .into_any()
}

/// Titled group of hairline-divided setting rows (reference card style).
pub fn settings_group(title: impl Into<SharedString>, rows: Vec<AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(div().px_1().child(section_label(title)))
        .child(settings_card(rows))
}

pub fn settings_card(rows: Vec<AnyElement>) -> impl IntoElement {
    let mut card = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::BG));
    let n = rows.len();
    for (i, row) in rows.into_iter().enumerate() {
        card = card.child(
            div()
                .px_4()
                .py_3()
                .w_full()
                .min_w_0()
                .when(i + 1 < n, |d| {
                    d.border_b_1().border_color(rgb(theme::BORDER))
                })
                .child(row),
        );
    }
    card
}

/// Title + hint on the left, control pinned to the right.
pub fn setting_row(
    title: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    control: impl IntoElement,
) -> impl IntoElement {
    let hint = hint.into();
    div()
        .flex()
        .items_center()
        .gap_4()
        .w_full()
        .min_w_0()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(theme::TEXT))
                        .child(title.into()),
                )
                .when(!hint.is_empty(), |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::MUTED))
                            .whitespace_normal()
                            .child(hint),
                    )
                }),
        )
        .child(div().flex_shrink_0().child(control))
}

pub fn copy_chip(
    kind: CopyKind,
    label: impl Into<SharedString>,
    compact: bool,
    hint: impl Into<SharedString>,
    copied: bool,
    enabled: bool,
    on_copy: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = SharedString::from(format!("copy-{}", kind.id()));
    let label = label.into();
    let action = SharedString::from(format!("{} {label}", t("detail.copy")));
    let min_width = match kind {
        CopyKind::Equation if compact => 112.,
        CopyKind::Equation => 124.,
        CopyKind::LatexTable => 112.,
        CopyKind::MdTable => 136.,
        _ => 0.,
    };
    let hint = hint.into();
    div().flex_1().min_w(px(min_width)).h(px(32.)).child(
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(action.clone())
            .when(copied, |d| d.aria_description(t("detail.copied")))
            .size_full()
            .px(px(if compact { 3. } else { 8. }))
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(if compact { 3. } else { 4. }))
            .whitespace_nowrap()
            .border_1()
            .border_color(rgb(if copied {
                theme::ACCENT_BORDER
            } else {
                theme::BORDER
            }))
            .when(copied, |d| {
                d.bg(theme::accent_soft()).text_color(rgb(theme::ACCENT))
            })
            .when(!copied, |d| {
                d.bg(rgb(theme::BG_RAISED)).text_color(rgb(theme::TEXT))
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(theme::focus_ring)
            })
            .when(!enabled, |d| d.opacity(0.38))
            .when(enabled && !copied, |d| {
                d.hover(|d| d.bg(rgb(theme::BG_SUNKEN)))
            })
            .when(enabled, |d| {
                d.on_click(move |_, window, cx| on_copy(window, cx))
            })
            .tooltip(move |window, cx| {
                let tooltip = if enabled && !copied {
                    Tooltip {
                        label: action.clone(),
                        preview: Some(hint.clone()),
                    }
                } else {
                    Tooltip::new(hint.clone())
                };
                tooltip.build(window, cx)
            })
            .child(
                div()
                    .relative()
                    .h(px(16.))
                    .px(px(if compact { 3. } else { 4. }))
                    .rounded_sm()
                    .when(!copied, |d| d.bg(rgb(theme::BG_SUNKEN)))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::MUTED))
                            .when(copied, |d| d.opacity(0.))
                            .child(kind.symbol()),
                    )
                    .when(copied, |d| {
                        d.child(
                            svg()
                                .absolute()
                                .path(IconKind::Check.asset_path())
                                .size(px(13.))
                                .text_color(rgb(theme::ACCENT)),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(label),
            ),
    )
}

pub fn ocr_bar_label(meta: OcrMeta) -> String {
    match meta.confidence {
        Some(confidence) => format!(
            "{} {}% · {:.2} s",
            t("detail.confidence"),
            (confidence * 100.0).round() as i32,
            meta.elapsed_s
        ),
        None => format!("{:.2} s", meta.elapsed_s),
    }
}

pub fn ocr_meta_bar(meta: OcrMeta) -> impl IntoElement {
    let shown = meta.confidence;
    let label = ocr_bar_label(meta);
    let mut row = div().flex().items_center().gap_2().pt_1().min_w_0();
    if let Some(confidence) = shown {
        let color = if confidence >= 0.85 {
            theme::OK
        } else if confidence >= 0.65 {
            theme::WARN
        } else {
            theme::DANGER
        };
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(4.))
                .rounded_full()
                .bg(rgb(theme::BG_SUNKEN))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(confidence.clamp(0.0, 1.0)))
                        .rounded_full()
                        .bg(rgb(color)),
                ),
        );
    }
    row.child(
        div()
            .flex_shrink_0()
            .whitespace_nowrap()
            .text_xs()
            .text_color(rgb(theme::MUTED))
            .child(label),
    )
}

#[cfg(test)]
mod tests {
    use super::IconKind;
    use super::ocr_bar_label;
    use crate::doc::OcrMeta;
    use crate::icon::Assets;
    use gpui::AssetSource;

    #[test]
    fn ocr_bar_omits_percentage_without_confidence() {
        let meta = OcrMeta {
            elapsed_s: 0.41,
            confidence: None,
        };
        assert_eq!(ocr_bar_label(meta), "0.41 s");
        let scored = OcrMeta {
            elapsed_s: 0.41,
            confidence: Some(0.72),
        };
        assert!(matches!(
            ocr_bar_label(scored).as_str(),
            "Confidence 72% · 0.41 s" | "置信度 72% · 0.41 s"
        ));
    }

    #[test]
    fn every_toolbar_kind_has_an_embedded_asset() {
        for kind in IconKind::ALL {
            let path = kind.asset_path();
            assert!(
                Assets.load(path).expect("load").is_some(),
                "missing embedded icon: {path}"
            );
        }
    }
}
