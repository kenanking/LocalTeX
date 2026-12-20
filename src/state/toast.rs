use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Task};

use crate::i18n::t;

use super::AppState;

pub(crate) struct ToastState {
    message: Option<String>,
    generation: u64,
}

impl ToastState {
    pub fn new() -> Self {
        Self {
            message: None,
            generation: 0,
        }
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn show(&mut self, message: String) -> u64 {
        self.message = Some(message);
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    pub fn clear(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.message.is_none() {
            return false;
        }
        self.message = None;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToastIcon {
    Check,
    Spinner,
    Countdown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ToastAction {
    UndoDelete,
    RevealPath(PathBuf),
    InstallUpdate,
    ReviewModels,
}

#[derive(Clone, Debug)]
pub(crate) struct ToastActionSpec {
    pub label: String,
    pub action: ToastAction,
}

#[derive(Clone, Debug)]
pub(crate) struct ToastContent {
    pub text: String,
    pub icon: ToastIcon,
    pub action: Option<ToastActionSpec>,
    pub close: bool,
    pub duration: Option<Duration>,
}

impl ToastContent {
    fn status(text: String, duration: Duration) -> Self {
        Self {
            text,
            icon: ToastIcon::Check,
            action: None,
            close: false,
            duration: Some(duration),
        }
    }

    fn progress(text: String) -> Self {
        Self {
            text,
            icon: ToastIcon::Spinner,
            action: None,
            close: false,
            duration: None,
        }
    }

    fn countdown(text: String, action: ToastActionSpec, seconds: u64) -> Self {
        Self {
            text,
            icon: ToastIcon::Countdown,
            action: Some(action),
            close: true,
            duration: Some(Duration::from_secs(seconds)),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ToastSnapshot {
    pub id: u64,
    pub revision: u64,
    pub content: ToastContent,
    pub remaining: Duration,
    pub leaving: bool,
}

#[derive(Default)]
pub(crate) struct ToastCenter {
    current: Option<ToastSnapshot>,
    next_id: u64,
    hovered: bool,
    deadline: Option<Instant>,
    timer: Option<Task<()>>,
}

impl ToastCenter {
    fn active(&self) -> Option<&ToastSnapshot> {
        self.current.as_ref().filter(|toast| !toast.leaving)
    }

    pub(super) fn action(&self) -> Option<ToastAction> {
        self.active()?
            .content
            .action
            .as_ref()
            .map(|spec| spec.action.clone())
    }

    fn is_progress(&self, token: u64) -> bool {
        self.active()
            .is_some_and(|toast| toast.id == token && toast.content.icon == ToastIcon::Spinner)
    }

    fn open(&mut self, content: ToastContent) -> Option<ToastAction> {
        let replaced = self.action();
        self.next_id = self.next_id.wrapping_add(1);
        self.hovered = false;
        self.replace(self.next_id, 1, content);
        replaced
    }

    fn transition(&mut self, content: ToastContent) {
        let toast = self.active().unwrap();
        self.replace(toast.id, toast.revision + 1, content);
    }

    fn replace(&mut self, id: u64, revision: u64, content: ToastContent) {
        self.timer = None;
        self.deadline = content
            .duration
            .filter(|_| !self.hovered)
            .map(|d| Instant::now() + d);
        self.current = Some(ToastSnapshot {
            id,
            revision,
            remaining: content.duration.unwrap_or_default(),
            content,
            leaving: false,
        });
    }

    fn set_hovered(&mut self, id: u64, hovered: bool, now: Instant) -> bool {
        let Some(toast) = self.current.as_mut().filter(|t| t.id == id && !t.leaving) else {
            return false;
        };
        if self.hovered == hovered {
            return false;
        }
        self.hovered = hovered;
        if hovered {
            if let Some(deadline) = self.deadline.take() {
                toast.remaining = deadline.saturating_duration_since(now);
            }
        } else if toast.content.duration.is_some() {
            self.deadline = Some(now + toast.remaining);
        }
        true
    }

    fn dismiss(&mut self) -> Option<ToastAction> {
        let action = self.action();
        if let Some(toast) = &mut self.current {
            toast.leaving = true;
        }
        self.deadline = None;
        self.timer = None;
        action
    }
}

impl AppState {
    pub(crate) fn active_toast(&self) -> Option<ToastSnapshot> {
        self.toast_center.current.clone()
    }

    fn open_toast(&mut self, content: ToastContent, cx: &mut Context<Self>) -> u64 {
        if let Some(ToastAction::UndoDelete) = self.toast_center.open(content) {
            self.flush_pending_delete(cx);
        }
        self.arm_toast_timer(cx);
        cx.notify();
        self.toast_center.next_id
    }

    fn transition_toast(&mut self, content: ToastContent, cx: &mut Context<Self>) {
        self.toast_center.transition(content);
        self.arm_toast_timer(cx);
        cx.notify();
    }

    // Replacing or pausing the toast drops its task. Only a visible countdown needs ticks.
    fn arm_toast_timer(&mut self, cx: &mut Context<Self>) {
        self.toast_center.timer = None;
        let Some(deadline) = self.toast_center.deadline else {
            return;
        };
        let countdown = self.toast_center.active().unwrap().content.icon == ToastIcon::Countdown;
        self.toast_center.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let delay = if countdown {
                    remaining.min(Duration::from_millis(80))
                } else {
                    remaining
                };
                cx.background_executor().timer(delay).await;
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let _ = this.update(cx, |state, cx| state.dismiss_toast(cx));
                    break;
                }
                if countdown
                    && this
                        .update(cx, |state, cx| {
                            if let Some(toast) = &mut state.toast_center.current {
                                toast.remaining = remaining;
                                cx.notify();
                            }
                        })
                        .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn show_status_toast(&mut self, text: String, cx: &mut Context<Self>) {
        let ms = (2400 + text.chars().count() as u64 * 45).clamp(3000, 5000);
        self.open_toast(ToastContent::status(text, Duration::from_millis(ms)), cx);
    }

    pub(crate) fn show_progress_toast(&mut self, text: String, cx: &mut Context<Self>) -> u64 {
        self.open_toast(ToastContent::progress(text), cx)
    }

    pub(crate) fn complete_progress_toast(
        &mut self,
        token: u64,
        text: String,
        action: Option<ToastActionSpec>,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        if self.toast_center.is_progress(token) {
            self.transition_toast(
                ToastContent {
                    action,
                    close: true,
                    ..ToastContent::status(text, duration)
                },
                cx,
            );
        }
    }

    pub(crate) fn cancel_progress_toast(&mut self, token: u64, cx: &mut Context<Self>) {
        if self.toast_center.is_progress(token) {
            self.dismiss_toast(cx);
        }
    }

    pub(crate) fn show_action_toast_undo_delete(&mut self, cx: &mut Context<Self>) {
        let action = ToastActionSpec {
            label: t("toast.undo"),
            action: ToastAction::UndoDelete,
        };
        self.open_toast(
            ToastContent::countdown(t("toast.snip_deleted"), action, 5),
            cx,
        );
    }

    pub(super) fn show_model_reminder(&mut self, cx: &mut Context<Self>) {
        if self.models.reminded
            || !self.main_window_visible()
            || !self.models.needs_review()
            || self.toast_center.active().is_some()
            || self.is_shutting_down()
        {
            return;
        }
        self.models.reminded = true;
        let action = ToastActionSpec {
            label: t("model.review"),
            action: ToastAction::ReviewModels,
        };
        self.open_toast(ToastContent::countdown(t("model.reminder"), action, 8), cx);
    }

    pub(crate) fn show_action_toast_update_ready(
        &mut self,
        version: &str,
        action_label: &str,
        cx: &mut Context<Self>,
    ) {
        let text = rust_i18n::t!("toast.update_ready", version = version).into_owned();
        let action = ToastActionSpec {
            label: action_label.to_owned(),
            action: ToastAction::InstallUpdate,
        };
        self.open_toast(ToastContent::countdown(text, action, 8), cx);
    }

    pub(crate) fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.toast_center.active().is_none() {
            return;
        }
        if let Some(ToastAction::UndoDelete) = self.toast_center.dismiss() {
            self.flush_pending_delete(cx);
        }
        self.toast_center.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(230))
                .await;
            let _ = this.update(cx, |state, cx| {
                state.toast_center.current = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn set_toast_hovered(&mut self, id: u64, hovered: bool, cx: &mut Context<Self>) {
        if self.toast_center.set_hovered(id, hovered, Instant::now()) {
            self.arm_toast_timer(cx);
        }
    }

    pub(crate) fn activate_toast_action(&mut self, has_ink: bool, cx: &mut Context<Self>) {
        let Some(action) = self.toast_center.action() else {
            return;
        };
        match action {
            ToastAction::UndoDelete => {
                if self.undo_delete(cx) {
                    self.transition_toast(
                        ToastContent::status(t("toast.snip_restored"), Duration::from_millis(1500)),
                        cx,
                    );
                } else {
                    self.dismiss_toast(cx);
                }
            }
            ToastAction::RevealPath(path) => {
                self.dismiss_toast(cx);
                cx.reveal_path(&path);
            }
            ToastAction::ReviewModels => {
                self.dismiss_toast(cx);
                if let Some(handle) = self.main_window.handle() {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |view, window, cx| view.open_models(window, cx));
                    });
                }
            }
            ToastAction::InstallUpdate => {
                self.dismiss_toast(cx);
                if self.update_blocker(has_ink).is_some() {
                    self.open_update_details(cx);
                } else {
                    self.install_update(has_ink, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_generation_does_not_clear_new_message() {
        let mut toast = ToastState::new();
        let old = toast.show("x".into());
        let current = toast.show("y".into());
        assert!(!toast.clear(old));
        assert!(toast.clear(current));
    }

    fn deletion() -> ToastContent {
        ToastContent::countdown(
            "Deleted".into(),
            ToastActionSpec {
                label: "Undo".into(),
                action: ToastAction::UndoDelete,
            },
            5,
        )
    }

    #[test]
    fn hover_pauses_and_resumes_the_toast_deadline() {
        let mut center = ToastCenter::default();
        center.open(deletion());
        let id = center.next_id;
        assert_eq!(center.active().unwrap().remaining, Duration::from_secs(5));
        let remaining = Duration::from_secs(2);
        let pause = center.deadline.unwrap() - remaining;
        assert!(center.set_hovered(id, true, pause));
        assert_eq!(center.deadline, None);
        assert_eq!(center.active().unwrap().remaining, remaining);
        let resume = pause + Duration::from_secs(10);
        assert!(center.set_hovered(id, false, resume));
        assert_eq!(center.deadline, Some(resume + remaining));
    }

    #[test]
    fn dismissal_finalizes_undo_only_once() {
        let mut center = ToastCenter::default();
        center.open(deletion());
        assert_eq!(center.open(deletion()), Some(ToastAction::UndoDelete));
        assert_eq!(center.dismiss(), Some(ToastAction::UndoDelete));
        assert!(center.active().is_none());
        assert!(center.current.as_ref().unwrap().leaving);
        assert!(center.open(ToastContent::progress("Next".into())).is_none());
    }

    #[test]
    fn undo_transitions_to_status_without_committing_the_deletion() {
        let mut center = ToastCenter::default();
        center.open(deletion());
        let id = center.next_id;
        assert_eq!(center.action(), Some(ToastAction::UndoDelete));
        center.transition(ToastContent::status(
            "Restored".into(),
            Duration::from_millis(1500),
        ));
        assert_eq!(center.active().unwrap().id, id);
        assert_eq!(center.active().unwrap().content.icon, ToastIcon::Check);
        assert!(center.dismiss().is_none());
    }

    #[test]
    fn obsolete_progress_cannot_replace_a_new_undo() {
        let mut center = ToastCenter::default();
        center.open(ToastContent::progress("Old".into()));
        let id = center.next_id;
        center.open(deletion());
        assert!(!center.is_progress(id));
        assert!(!center.set_hovered(id, true, Instant::now()));
        assert_eq!(
            center.open(ToastContent::progress("Next".into())),
            Some(ToastAction::UndoDelete)
        );
    }

    #[test]
    fn progress_transitions_in_place_and_respects_hover() {
        let mut center = ToastCenter::default();
        center.open(ToastContent::progress("Exporting".into()));
        let id = center.next_id;
        assert!(center.is_progress(id));
        center.set_hovered(id, true, Instant::now());
        center.transition(ToastContent::status(
            "Exported".into(),
            Duration::from_secs(4),
        ));
        let toast = center.active().unwrap();
        assert_eq!((toast.id, toast.revision), (id, 2));
        assert_eq!(toast.content.text, "Exported");
        assert!(!center.is_progress(id));
        assert_eq!(center.deadline, None);
    }
}
