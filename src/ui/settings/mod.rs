use gpui::{AnyElement, App, Context, Entity, FocusHandle, Window, div, prelude::*, px, rgb};

use super::motion;
use super::scroll::{Bar, ScrollArea};
use super::theme;
use super::widgets::{
    IconKind, Segment, ghost_btn, pill_tab, segmented, setting_row, sliding_row, switch,
};
use crate::i18n::{self, UiLang, t};
use crate::keymap::ShortcutId;
use crate::prefs::Prefs;
use crate::state::AppState;

mod about;
mod formatting;
mod general;
mod language;
mod shortcuts;
mod system;

use formatting::formatting_page;
use general::general_page;
use shortcuts::shortcuts_page;
use system::system_page;
pub(crate) use system::wipe_confirmation;

pub(crate) use shortcuts::intercept_recording;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Formatting,
    Shortcuts,
    System,
    About,
}

const TABS: [(&str, &str, SettingsTab); 5] = [
    ("set-general", "settings.tab.general", SettingsTab::General),
    (
        "set-formatting",
        "settings.tab.formatting",
        SettingsTab::Formatting,
    ),
    (
        "set-shortcuts",
        "settings.tab.shortcuts",
        SettingsTab::Shortcuts,
    ),
    ("set-system", "settings.tab.system", SettingsTab::System),
    ("set-about", "settings.tab.about", SettingsTab::About),
];

pub struct SettingsPane {
    pub(crate) focus: FocusHandle,
    tab: SettingsTab,
    tab_focus: [FocusHandle; TABS.len()],
    models_expanded: bool,
    notes_expanded: Option<bool>,
    language_open: bool,
    language_index: usize,
    language_focus: FocusHandle,
    listen: Option<ShortcutId>,
    scroll: ScrollArea,
    sysmon: crate::sysmon::SysMon,
    sys_snap: crate::sysmon::SysSnapshot,
    sysmon_on: bool,
    visible: bool,
    wipe_confirmation_open: bool,
    wipe_cancel_focus: FocusHandle,
}

impl SettingsPane {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            tab: SettingsTab::General,
            tab_focus: std::array::from_fn(|_| cx.focus_handle()),
            models_expanded: false,
            notes_expanded: None,
            language_open: false,
            language_index: 0,
            language_focus: cx.focus_handle().tab_index(0),
            listen: None,
            scroll: ScrollArea::default(),
            sysmon: crate::sysmon::SysMon::new(),
            sys_snap: crate::sysmon::SysSnapshot::default(),
            sysmon_on: false,
            visible: false,
            wipe_confirmation_open: false,
            wipe_cancel_focus: cx.focus_handle(),
        }
    }

    pub fn listening(&self) -> Option<ShortcutId> {
        self.listen
    }

    pub(super) fn showing_about(&self) -> bool {
        self.tab == SettingsTab::About
    }

    pub fn set_listen(&mut self, id: Option<ShortcutId>) {
        self.listen = id;
        crate::desktop::suspend_global_hotkeys(id.is_some());
    }

    pub fn dismiss_listen(&mut self) {
        self.set_listen(None);
        self.hide();
    }

    pub fn hide(&mut self) {
        self.set_listen(None);
        self.visible = false;
        self.language_open = false;
        self.wipe_confirmation_open = false;
    }

    pub(super) fn show_wipe_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wipe_confirmation_open = true;
        window.focus(&self.wipe_cancel_focus, cx);
        cx.notify();
    }

    pub(super) fn dismiss_wipe_confirmation(&mut self, cx: &mut Context<Self>) {
        self.wipe_confirmation_open = false;
        cx.notify();
    }

    pub(crate) fn wipe_confirmation_open(&self) -> bool {
        self.wipe_confirmation_open
    }

    pub(crate) fn wipe_cancel_focus(&self) -> FocusHandle {
        self.wipe_cancel_focus.clone()
    }

    pub fn reset_scroll(&mut self) {
        self.scroll.reset();
    }

    pub(super) fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.language_open = false;
        self.set_listen(None);
        self.reset_scroll();
        cx.notify();
    }

    fn kick_sysmon(&mut self, cx: &mut Context<Self>) {
        if self.sysmon_on {
            return;
        }
        self.sysmon_on = true;
        cx.spawn(async move |this, cx| {
            let mut ticks = 0u32;
            loop {
                // CPU/memory are cheap Win32 /proc reads. Do not wait on the
                // models/snips walk first — that walk can sit in Defender for
                // a long time and left this tab showing "—" on Windows.
                let still = this
                    .update(cx, |this, cx| {
                        let disk = this.sys_snap.disk.clone();
                        let mut snap = this.sysmon.sample();
                        snap.disk = disk;
                        this.sys_snap = snap;
                        cx.notify();
                        this.tab == SettingsTab::System && this.visible
                    })
                    .unwrap_or(false);
                if !still {
                    break;
                }
                if ticks.is_multiple_of(crate::sysmon::DISK_EVERY_TICKS) {
                    let disk = cx
                        .background_spawn(async move { crate::sysmon::disk_sample() })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.sys_snap.disk = Some(disk);
                        cx.notify();
                    });
                }
                ticks += 1;
                cx.background_executor()
                    .timer(crate::sysmon::SAMPLE_INTERVAL)
                    .await;
            }
            let _ = this.update(cx, |this, _| {
                this.sysmon_on = false;
            });
        })
        .detach();
    }

    pub fn view(
        &mut self,
        state: Entity<AppState>,
        has_ink: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.visible = true;
        if self.tab == SettingsTab::System {
            self.kick_sysmon(cx);
        }

        let prefs = state.read(cx).prefs.clone();
        let snip_count = state.read(cx).snip_count();
        let tab = self.tab;
        let listen = self.listen;
        let entity = cx.entity();
        let on_tab = {
            let entity = entity.clone();
            move |tab, cx: &mut App| {
                entity.update(cx, |this, cx| this.select_tab(tab, cx));
            }
        };
        let on_listen = {
            let entity = entity.clone();
            move |id, cx: &mut App| {
                entity.update(cx, |this, cx| {
                    this.set_listen(id);
                    cx.notify();
                });
            }
        };

        let index = TABS.iter().position(|t| t.2 == tab).unwrap();
        let offset = (index as f32
            - motion::value("settings-page", index as f32, motion::STANDARD, window, cx))
        .clamp(-1., 1.);
        let mut tabs_row = sliding_row("settings-tabs".into(), index, true)
            .gap_1()
            .p_1()
            .rounded_full()
            .bg(rgb(theme::BG_SUNKEN))
            .border_1()
            .border_color(rgb(theme::BORDER));
        for (index, (id, label, tab_id)) in TABS.into_iter().enumerate() {
            let on_tab = on_tab.clone();
            tabs_row = tabs_row.child(pill_tab(
                id,
                t(label),
                tab == tab_id,
                &self.tab_focus[index],
                move |_, cx| on_tab(tab_id, cx),
            ));
        }

        div()
            .id("settings")
            .role(gpui::Role::Pane)
            .aria_label(t("settings.aria"))
            .track_focus(&self.focus)
            .tab_stop(false)
            .on_key_down({
                let entity = entity.clone();
                move |event, window, cx| {
                    let pane = entity.read(cx);
                    if pane.language_open
                        || pane.listen.is_some()
                        || pane.wipe_confirmation_open
                        || !(pane.focus.is_focused(window)
                            || pane.tab_focus.iter().any(|f| f.is_focused(window)))
                    {
                        return;
                    }
                    let index = TABS.iter().position(|t| t.2 == pane.tab).unwrap();
                    let next = match event.keystroke.key.as_str() {
                        "left" => (index + TABS.len() - 1) % TABS.len(),
                        "right" => (index + 1) % TABS.len(),
                        "home" => 0,
                        "end" => TABS.len() - 1,
                        _ => return,
                    };
                    let focus = pane.tab_focus[next].clone();
                    entity.update(cx, |pane, cx| pane.select_tab(TABS[next].2, cx));
                    window.focus(&focus, cx);
                    cx.stop_propagation();
                }
            })
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(theme::BG_RAISED))
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .bg(rgb(theme::BG))
                    .child(tabs_row),
            )
            .child({
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .child(
                        div()
                            .id("settings-body")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll.handle)
                            .flex()
                            .flex_col()
                            .items_center()
                            .p_4()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(600.))
                                    .relative()
                                    .left(px(offset * 6.))
                                    .opacity(1. - offset.abs() * 0.35)
                                    .flex()
                                    .flex_col()
                                    .gap_4()
                                    .when(tab == SettingsTab::General, |d| {
                                        d.child(general_page(
                                            state.clone(),
                                            &prefs,
                                            self.language_picker(
                                                state.clone(),
                                                prefs.ui_lang,
                                                window,
                                                cx,
                                            ),
                                        ))
                                    })
                                    .when(tab == SettingsTab::Formatting, |d| {
                                        d.child(formatting_page(state.clone(), &prefs))
                                    })
                                    .when(tab == SettingsTab::Shortcuts, |d| {
                                        d.child(shortcuts_page(
                                            state.clone(),
                                            &prefs,
                                            listen,
                                            on_listen.clone(),
                                        ))
                                    })
                                    .when(tab == SettingsTab::About, |d| {
                                        d.child(about::page(
                                            entity.clone(),
                                            state.clone(),
                                            self.notes_expanded,
                                            has_ink,
                                            window,
                                            cx,
                                        ))
                                    })
                                    .when(tab == SettingsTab::System, |d| {
                                        d.child(system_page(
                                            entity.clone(),
                                            &self.sys_snap,
                                            system::model_group(
                                                entity.clone(),
                                                state.clone(),
                                                self.models_expanded,
                                                window,
                                                cx,
                                            ),
                                            snip_count,
                                            state.read(cx).is_ram_only(),
                                        ))
                                    }),
                            ),
                    )
                    .child(self.scroll.overlay(Bar::Right(16.)))
            })
    }
}

fn picker<const N: usize>(width: f32, items: [Segment; N]) -> impl IntoElement {
    div().w(px(width)).flex_shrink_0().child(segmented(items))
}

fn disclosure_button(
    id: &'static str,
    label: String,
    progress: f32,
    color: u32,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut button = ghost_btn(id, label, true, on_click);
    button.element = button
        .element
        .relative()
        .pl(px(23.))
        .text_color(rgb(color))
        .child(
            gpui::svg()
                .absolute()
                .left(px(6.))
                .size(px(12.))
                .path(IconKind::Expand.asset_path())
                .text_color(rgb(color))
                .with_transformation(gpui::Transformation::rotate(gpui::Radians(
                    progress * std::f32::consts::FRAC_PI_2,
                ))),
        );
    button
}

fn bool_row(
    state: &Entity<AppState>,
    id: &'static str,
    title_key: &'static str,
    hint_key: &'static str,
    value: bool,
    set: fn(&mut Prefs, bool),
) -> AnyElement {
    let state = state.clone();
    let title = t(title_key);
    let hint = t(hint_key);
    let switch_label = title.clone();
    setting_row(
        title,
        hint,
        switch(id, switch_label, value, move |_, cx| {
            state.update(cx, |s, cx| {
                s.update_prefs(cx, |p| set(p, !value));
            });
        }),
    )
    .into_any_element()
}

fn patch_prefs(state: &Entity<AppState>, cx: &mut App, f: impl FnOnce(&mut Prefs)) {
    state.update(cx, |s, cx| s.update_prefs(cx, f));
}

fn patch_ui_lang(state: &Entity<AppState>, cx: &mut App, lang: UiLang) {
    i18n::set_language(lang);
    state.update(cx, |s, cx| s.update_prefs(cx, |p| p.ui_lang = lang));
    crate::set_app_menus(cx);
    state.read(cx).refresh_update_tray();
}
