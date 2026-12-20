use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, MouseButton, Pixels, SharedString, Window, canvas, div, fill,
    prelude::*, px, relative, rgb, svg,
};

use super::icon_motion::IconButton;
use super::motion;
use super::theme;
use super::tooltip::{Group, Tip, Tooltip};
use crate::doc::OcrMeta;
use crate::export::CopyKind;
use crate::i18n::t;
use crate::ui::corners::ContinuousCorners;

// Reuse the Div's hitbox for tips and expose disabled state through AccessKit.
pub(super) struct Control {
    pub(super) element: gpui::Stateful<gpui::Div>,
    pub(super) enabled: bool,
    pub(super) tip: Option<Tip>,
}

impl Control {
    pub(super) fn info(
        element: gpui::Stateful<gpui::Div>,
        group: Group,
        label: String,
    ) -> IconButton {
        let label = SharedString::from(label);
        IconButton::plain(
            element
                .role(gpui::Role::Label)
                .aria_label(label.clone())
                .focus_visible(theme::focus_ring),
            true,
        )
        .tip(Tip::text(group, label))
    }
}

impl gpui::Element for Control {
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
        let hit = self
            .element
            .prepaint(id, inspector_id, bounds, layout, window, cx);
        if let Some(tip) = self.tip.take() {
            let hit = hit
                .clone()
                .unwrap_or_else(|| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal));
            tip.register(self.id().unwrap(), hit, window, cx);
        }
        hit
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
    ThumbUp,
    ThumbDown,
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
            Self::ThumbUp => "icons/thumb-up.svg",
            Self::ThumbDown => "icons/thumb-down.svg",
        }
    }

    #[cfg(test)]
    pub(super) const ALL: [Self; 29] = [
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
        Self::ThumbUp,
        Self::ThumbDown,
    ];
}

pub struct IconBtnSize {
    pub hit: Pixels,
    pub glyph: Pixels,
    pub kbd: Option<char>,
    pub group: Group,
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
            hit: if matches!(kind, IconKind::Delete | IconKind::Settings) {
                px(32.)
            } else {
                px(28.)
            },
            glyph: px(18.),
            kbd: None,
            group: if matches!(kind, IconKind::Delete | IconKind::Settings) {
                Group::Actions
            } else {
                Group::Toolbar
            },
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
        .when(matches!(size.group, Group::Toolbar), |d| d.w(px(30.)))
        .flex()
        .items_center()
        .justify_center()
        .when(size.kbd.is_some(), |d| d.relative())
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.38))
        .when(active && matches!(size.group, Group::Toolbar), |d| {
            d.bg(rgb(theme::BG_RAISED)).shadow(theme::pill_shadow())
        })
        .when(active && !matches!(size.group, Group::Toolbar), |d| {
            d.bg(theme::accent_soft())
        })
        .continuous_hover(
            theme::RADIUS_CONTROL,
            (enabled && !active).then(theme::row_hover),
        )
        .when(enabled, |d| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| on_click(window, cx))
        });
    IconButton::new(element, enabled, move |d, frame| {
        d.child(
            frame
                .svg(kind)
                .size(size.glyph)
                .flex_shrink_0()
                .text_color(rgb(if active { theme::ACCENT } else { theme::TEXT })),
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
    .tip(Tip::text(size.group, hint))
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
            group: Group::Draw,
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
    let track = div()
        .id(id.clone())
        .role(gpui::Role::Switch)
        .aria_label(label.into())
        .accessibility_id(id.clone())
        .aria_toggled(if checked {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focusable()
        .tab_stop(true)
        .focus_visible(theme::focus_ring)
        .w(px(36.))
        .h(px(24.))
        .p_1()
        .rounded_full()
        .flex()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(|d| d.opacity(0.85))
        .on_click(move |_, window, cx| on_click(window, cx));
    motion::Toggle {
        id,
        on: checked,
        draw: move |p: f32| {
            track
                .bg(rgb(theme::TRACK_OFF).blend(rgb(theme::ACCENT).alpha(p)))
                .child(
                    div()
                        .ml(px(12. * p))
                        .size(px(16.))
                        .rounded_full()
                        .bg(rgb(theme::BG_RAISED))
                        .border_1()
                        .border_color(rgb(theme::BORDER)),
                )
        },
    }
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
                .border_color(gpui::rgba(0x14141312))
                .shadow(theme::pill_shadow())
        })
        .continuous(theme::RADIUS_CONTROL)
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
) -> Control {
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
        .text_xs()
        .text_color(rgb(theme::MUTED))
        .when(enabled, |d| d.cursor_pointer())
        .continuous_hover(theme::RADIUS_CONTROL, enabled.then(theme::row_hover))
        .when(!enabled, |d| d.opacity(0.45))
        .when(enabled, |d| {
            d.on_click(move |_, window, cx| on_click(window, cx))
        })
        .child(label);
    Control {
        element,
        enabled,
        tip: None,
    }
}

pub fn kbd_chip(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px_2()
        .h(px(22.))
        .flex()
        .items_center()
        .bg(rgb(theme::BG_RAISED))
        .border_1()
        .border_color(gpui::rgba(0x14141312))
        .shadow(theme::pill_shadow())
        .continuous(theme::RADIUS_TAG)
        .text_xs()
        .font_family("monospace")
        .text_color(rgb(theme::TEXT))
        .child(label.into())
}

pub(super) struct Segment {
    id: SharedString,
    active: bool,
    button: AnyElement,
}

pub(super) fn sliding_row(id: SharedString, active: usize, pill: bool) -> gpui::Div {
    let rect = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let paint = rect.clone();
    div()
        .flex()
        .relative()
        .child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let bounds = paint.get();
                    let color = rgb(theme::BG_RAISED);
                    let border = gpui::rgba(0x14141312);
                    if pill {
                        window.paint_quad(
                            fill(bounds, color)
                                .border_widths(px(1.))
                                .border_color(border)
                                .corner_radii(bounds.size.height / 2.),
                        );
                    } else {
                        super::corners::paint_fill(bounds, theme::RADIUS_TAG, color.into(), window);
                        super::corners::paint_border(
                            bounds,
                            theme::RADIUS_TAG,
                            border.into(),
                            window,
                        );
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .on_children_prepainted(move |children, window, cx| {
            // Interpolate actual button bounds so resizing and variable-width tabs stay aligned.
            let buttons = &children[1..];
            let p = motion::value(id.clone(), active as f32, motion::STANDARD, window, cx);
            let mut b = buttons[p.floor() as usize];
            let next = buttons[p.ceil() as usize];
            b.origin.x += (next.left() - b.left()) * p.fract();
            b.size.width += (next.size.width - b.size.width) * p.fract();
            rect.set(b);
        })
}

pub(super) fn segmented<const N: usize>(items: [Segment; N]) -> impl IntoElement {
    let active = items.iter().position(|item| item.active).unwrap();
    let row = sliding_row(items[0].id.clone(), active, false)
        .w_full()
        .min_w_0()
        .children(items.map(|item| item.button));
    div()
        .flex()
        .w_full()
        .min_w_0()
        .p_1()
        .bg(rgb(theme::BG_SUNKEN))
        .continuous(theme::RADIUS_CONTROL)
        .child(row)
}

pub fn missing_image_slot(width: Pixels, height: Pixels, radius: Pixels) -> gpui::Div {
    div()
        .w(width)
        .h(height)
        .bg(rgb(theme::BG_SUNKEN))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .continuous(radius)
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
) -> Segment {
    seg_item_enabled(id, label, active, true, on_click)
}

pub(super) fn seg_item_enabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Segment {
    let id = id.into();
    let label = label.into();
    let button = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .id(id.clone())
                .role(gpui::Role::RadioButton)
                .aria_label(label.clone())
                .aria_toggled(if active {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(enabled, |d| d.focusable().tab_stop(true).cursor_pointer())
                .when(!enabled, |d| d.opacity(0.45))
                .border_1()
                .border_color(gpui::rgba(0))
                .focus_visible(|style| style.border_color(rgb(theme::ACCENT)))
                .h(px(24.))
                .w_full()
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .when(active, |d| {
                    d.text_color(rgb(theme::TEXT))
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!active, |d| d.text_color(rgb(theme::MUTED)))
                .when(!active && enabled, |d| {
                    d.hover(|d| d.text_color(rgb(theme::TEXT)))
                })
                .continuous(theme::RADIUS_TAG)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(enabled, |d| {
                    d.on_click(move |_, window, cx| on_click(window, cx))
                })
                .child(label),
        )
        .into_any();
    Segment { id, active, button }
}

pub fn status_dot(kind: theme::StatusKind) -> impl IntoElement {
    div()
        .size(px(7.))
        .rounded_full()
        .bg(theme::status_color(kind))
}

pub fn section_label(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(theme::MUTED))
        .child(text.into().to_uppercase())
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
        .border_1()
        .border_color(gpui::rgba(0))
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
            d.text_color(rgb(theme::TEXT))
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
        .bg(rgb(theme::BG_EDITOR))
        .continuous(theme::RADIUS_CARD);
    let n = rows.len();
    for (i, row) in rows.into_iter().enumerate() {
        card = card.child(
            div()
                .p_3()
                .w_full()
                .min_w_0()
                .when(i + 1 < n, |d| {
                    d.border_b_1().border_color(rgb(theme::BORDER_SOFT))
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
        .min_h(px(22.))
        .gap_4()
        .w_full()
        .min_w_0()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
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
    let tip = if enabled && !copied {
        let preview = hint.clone();
        let action = action.clone();
        Tip::new(Group::Copy, move |cx| {
            Some(cx.new(|_| Tooltip {
                label: action.clone(),
                preview: Some(preview.clone()),
            }))
        })
    } else {
        Tip::text(Group::Copy, hint.clone())
    };
    let element = div()
        .id(id.clone())
        .role(gpui::Role::Button)
        .aria_label(action)
        .aria_description(hint)
        .size_full()
        .px(px(if compact { 4. } else { 8. }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(if compact { 4. } else { 8. }))
        .whitespace_nowrap()
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.38))
        .when(enabled, |d| {
            d.on_click(move |_, window, cx| on_copy(window, cx))
        });
    motion::Toggle {
        id,
        on: copied,
        draw: move |p: f32| {
            let copied_bg = rgb(theme::BG_RAISED).blend(rgb(theme::OK).alpha(0.11));
            let element = element
                .border_1()
                .border_color(rgb(theme::OK).alpha(0.30 * p))
                .bg(rgb(theme::BG_SUNKEN).blend(copied_bg.alpha(p)))
                .text_color(rgb(theme::TEXT).blend(rgb(theme::OK).alpha(p)))
                .focus_visible(theme::focus_ring)
                .continuous_hover(
                    theme::RADIUS_CONTROL,
                    (enabled && !copied).then_some(rgb(theme::BORDER)),
                )
                .child(
                    div()
                        .relative()
                        .h(px(16.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_family(theme::SOURCE_FONT)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(theme::MUTED))
                                .opacity(1. - p)
                                .child(kind.symbol()),
                        )
                        .when(p > 0., |d| {
                            d.child(
                                svg()
                                    .absolute()
                                    .path(IconKind::Check.asset_path())
                                    .size(px(10. + 2. * p + 4. * p * (1. - p)))
                                    .opacity(p)
                                    .text_color(rgb(theme::OK)),
                            )
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(label),
                );
            div()
                .flex_1()
                .min_w(px(min_width))
                .h(px(32.))
                .child(IconButton::plain(element, enabled).tip(tip))
        },
    }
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
    let mut row = div().flex().items_center().gap_2().min_w_0();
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
                .bg(rgb(theme::BORDER))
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
