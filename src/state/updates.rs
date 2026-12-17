use std::time::Duration;

use gpui::{AppContext, Context, DedicatedExecutor};

use super::{AppState, PersistenceState};
use crate::download::{Phase, Problem, Transfer};
use crate::prefs::UpdateMode;
use crate::update::{self, Package, Status, Updater, check_error};

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(1);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

impl AppState {
    pub fn restore_update(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { Updater::restore() }).await;
            let _ = this.update(cx, |this, cx| {
                if this.updater.status != Status::Idle {
                    return;
                }
                match result {
                    Ok(updater) => {
                        this.updater = updater;
                        this.show_update_result(cx);
                        cx.notify();
                    }
                    Err(err) => eprintln!("localtex: restore update: {err:#}"),
                }
            });
            let mut delay = FIRST_CHECK_DELAY;
            loop {
                cx.background_executor().timer(delay).await;
                if this
                    .update(cx, |this, cx| {
                        if this.prefs.update_mode != UpdateMode::Manual {
                            this.check_for_updates(true, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
                delay = CHECK_INTERVAL;
            }
        })
        .detach();
    }

    pub(super) fn show_update_result(&self, cx: &mut Context<Self>) {
        if matches!(self.updater.status, Status::Updated | Status::InstallFailed)
            && let Some(handle) = self.main_window.handle()
        {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |view, window, cx| view.open_about(window, cx));
            });
        }
    }

    pub fn set_update_mode(&mut self, mode: UpdateMode, cx: &mut Context<Self>) {
        if self.is_shutting_down() || mode == self.prefs.update_mode {
            return;
        }
        self.update_prefs(cx, |prefs| prefs.update_mode = mode);
        if mode == UpdateMode::Manual && self.updater.status != Status::Checking {
            self.update_check = None;
        }
        if mode != UpdateMode::Download && self.updater.auto_downloading {
            self.updater.transfer.pause();
        } else if self.updater.should_download(&self.prefs) {
            self.download_update(true, cx);
        } else if mode != UpdateMode::Manual {
            self.check_for_updates(true, cx);
        }
    }

    pub fn check_for_updates(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.is_shutting_down()
            || self.updater.transfer.phase.busy()
            || (automatic && self.update_check.is_some())
            || matches!(self.updater.status, Status::Checking | Status::Installing)
        {
            return;
        }
        let previous = self.updater.status;
        if !automatic {
            self.updater.status = Status::Checking;
            cx.notify();
        }
        let worker = DedicatedExecutor::new(&cx.background_executor().scheduler_executor());
        self.update_check = Some(cx.spawn(async move |this, cx| {
            let result = worker.spawn(async { update::check() }).await;
            let _ = this.update(cx, |this, cx| {
                this.update_check = None;
                match result {
                    Ok(updater) => {
                        if automatic
                            && ((previous == Status::Updated && updater.status == Status::Current)
                                || (previous == Status::InstallFailed
                                    && updater.status == Status::Ready
                                    && this.updater.target.as_ref().map(|t| &t.version)
                                        == updater.target.as_ref().map(|t| &t.version)))
                        {
                            return;
                        }
                        this.updater = updater;
                        if this.updater.should_download(&this.prefs) {
                            this.download_update(true, cx);
                        }
                    }
                    Err(err) if automatic => {
                        eprintln!("localtex: background update check: {err:#}");
                        return;
                    }
                    Err(err) if this.updater.target.is_some() => {
                        this.updater.status = previous;
                        this.flash_error(
                            crate::i18n::t(check_error(Problem::from_error(&err))),
                            cx,
                        );
                    }
                    Err(err) => {
                        this.updater.status = Status::CheckFailed(Problem::from_error(&err))
                    }
                };
                cx.notify();
            });
        }));
    }

    pub fn download_update(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.is_shutting_down() || self.updater.status != Status::Available {
            return;
        }
        let target = self.updater.target.clone().unwrap();
        if self.updater.transfer.phase.busy() {
            if !automatic && self.updater.transfer.phase == Phase::Downloading {
                self.updater.transfer.pause();
                self.update_prefs(cx, |prefs| prefs.paused_update = Some(target.version));
            }
            return;
        }
        // A slower background check must not replace an active transfer.
        self.update_check = None;
        if self.prefs.paused_update.is_some() {
            self.update_prefs(cx, |prefs| prefs.paused_update = None);
        }
        self.updater.auto_downloading = automatic;
        let (progress, events) = self.updater.transfer.start();
        let worker = DedicatedExecutor::new(&cx.background_executor().scheduler_executor());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let task = worker.spawn(async move { target.download(progress) });
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.updater.transfer.apply(event);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let updater = &mut this.updater;
                updater.auto_downloading = false;
                match result {
                    Ok(true) => {
                        updater.status = Status::Ready;
                        updater.transfer = Transfer::default();
                    }
                    Ok(false) => updater.transfer.phase = Phase::Paused,
                    Err(err) => updater.transfer.phase = Phase::Failed(Problem::from_error(&err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn update_blocker(&self, has_ink: bool) -> Option<&'static str> {
        if self.updater.target.as_ref()?.package != Package::Setup {
            return None;
        }
        if self.models.busy() {
            Some("update.wait_models")
        } else if has_ink {
            Some("update.save_ink")
        } else if self.is_ram_only() || self.prefs_writer.is_none() {
            Some("update.storage")
        } else if !matches!(self.persistence, PersistenceState::Ready { .. })
            || !self.ocr.is_idle()
            || self.capture.is_grabbing()
            || self.capture.clipboard_loading()
            || self.file_intake.loading
            || self.intake.as_ref().is_some_and(|b| !b.all_terminal())
            || self.autostart_pending
            || self.models.info.is_none()
        {
            Some("update.wait_work")
        } else {
            None
        }
    }

    pub fn install_update(&mut self, has_ink: bool, cx: &mut Context<Self>) {
        if self.is_shutting_down()
            || !matches!(self.updater.status, Status::Ready | Status::InstallFailed)
            || self.update_blocker(has_ink).is_some()
        {
            return;
        }
        let target = self.updater.target.clone().unwrap();
        self.update_check = None;
        self.updater.status = Status::Installing;
        cx.notify();
        if target.package == Package::Setup {
            self.quit_after_save(Some(target), cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { target.handoff() }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(path) => {
                    this.updater.status = Status::Ready;
                    if let Some(path) = path {
                        cx.reveal_path(&path);
                    }
                    cx.notify();
                }
                Err(err) => this.update_handoff_failed(&err, cx),
            });
        })
        .detach();
    }

    pub(super) fn update_handoff_failed(&mut self, err: &anyhow::Error, cx: &mut Context<Self>) {
        match err.downcast_ref::<Problem>() {
            Some(Problem::Integrity) => {
                self.updater.status = Status::Available;
                self.updater.transfer.phase = Phase::Failed(Problem::Integrity);
            }
            None => {
                self.updater.status = Status::Ready;
                self.flash_error(crate::i18n::t("err.save_before_quit"), cx);
            }
            Some(_) => self.updater.status = Status::InstallFailed,
        }
        cx.notify();
    }
}
