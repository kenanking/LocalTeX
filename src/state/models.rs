use gpui::{AppContext, Context, DedicatedExecutor};

use super::AppState;
use crate::download::{Phase, Problem, Transfer};
use crate::i18n::t;
use crate::ocr::packs::{self, Pack, Package, SHIPPED};
use crate::ocr::{Engine, ModelInfo};
use crate::prefs::UpdateMode;

#[derive(Default, PartialEq, Eq, Clone, Copy)]
pub enum ModelCheck {
    #[default]
    Idle,
    Checking,
    Checked,
    Failed,
}

pub struct ModelJob {
    pub target: Package,
    pub transfer: Transfer,
}

pub struct Models {
    pub info: Option<ModelInfo>,
    jobs: [ModelJob; 2],
    pub(super) reminded: bool,
    pub check: ModelCheck,
}

impl Default for Models {
    fn default() -> Self {
        Self {
            info: None,
            reminded: false,
            check: ModelCheck::Idle,
            jobs: SHIPPED.clone().map(|target| ModelJob {
                target,
                transfer: Transfer::default(),
            }),
        }
    }
}

impl Models {
    pub fn job(&self, pack: Pack) -> &ModelJob {
        &self.jobs[pack as usize]
    }

    pub fn available(&self, pack: Pack) -> bool {
        self.info.as_ref().is_some_and(|info| info.available(pack))
    }

    pub fn managed(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|info| info.source != "LOCALTEX_MODELS")
    }

    fn installed_id(&self, pack: Pack) -> Option<&str> {
        self.info
            .as_ref()
            .filter(|m| m.available(pack))?
            .pack_id(pack)
    }

    pub fn has_update(&self, pack: Pack) -> bool {
        self.managed()
            && self
                .installed_id(pack)
                .is_some_and(|id| self.job(pack).target.updates(id))
    }

    pub fn needs_review(&self) -> bool {
        Pack::ALL
            .into_iter()
            .any(|pack| self.has_update(pack) && self.job(pack).transfer.phase == Phase::Idle)
    }

    fn restore_pending(&mut self, pack: Pack, target: Package, received: u64) {
        let current = &self.job(pack).target;
        if (target.id != current.id && !target.updates(&current.id))
            || (target.id == current.id && target.sha256 != current.sha256)
            || self
                .installed_id(pack)
                .is_some_and(|id| !target.updates(id))
        {
            return;
        }
        let job = &mut self.jobs[pack as usize];
        job.target = target;
        job.transfer.received = received;
        job.transfer.previous = received;
        job.transfer.phase = Phase::Paused;
    }

    pub fn busy(&self) -> bool {
        self.jobs.iter().any(|j| j.transfer.phase.busy())
    }
}

impl AppState {
    pub fn start_model_inspect(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (engine, models) = cx
                .background_spawn(async {
                    let engine = Engine::load();
                    let mut models = Models {
                        info: Some(engine.model_info()),
                        ..Models::default()
                    };
                    if models.managed() {
                        for pack in Pack::ALL {
                            if let Some((target, received)) = pack.pending() {
                                models.restore_pending(pack, target, received);
                            }
                        }
                    }
                    (engine, models)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.engine = Some(engine);
                this.models = models;
                if std::mem::take(&mut this.capture_after_bootstrap) {
                    this.request_capture(cx);
                }
                this.pump_ocr(cx);
                this.show_model_reminder(cx);
                if this.prefs.update_mode != UpdateMode::Manual {
                    this.check_models(true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn require_screen_model(&mut self, cx: &mut Context<Self>) -> bool {
        if self.models.available(Pack::Screen) {
            return true;
        }
        self.dismiss_main_sheet(cx);
        if !self.main_window_visible() {
            self.restore_main(cx);
        }
        self.flash_error(t("model.need_screen"), cx);
        false
    }

    pub fn check_models(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if !self.models.managed()
            || self.models.busy()
            || self.models.check == ModelCheck::Checking
            || self.is_shutting_down()
            || (automatic
                && (!Pack::ALL.into_iter().any(|p| self.models.available(p))
                    || self
                        .models
                        .jobs
                        .iter()
                        .any(|j| j.transfer.phase != Phase::Idle)))
        {
            return;
        }
        self.models.check = ModelCheck::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { packs::check() }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(packages) => {
                        for (pack, target) in Pack::ALL.into_iter().zip(packages) {
                            let job = &mut this.models.jobs[pack as usize];
                            if job.transfer.phase.busy()
                                || (automatic && job.transfer.phase != Phase::Idle)
                                || (job.target.id != target.id && !target.updates(&job.target.id))
                            {
                                continue;
                            }
                            if job.target.sha256 != target.sha256 {
                                job.transfer = Transfer::default();
                            }
                            job.target = target;
                        }
                        this.models.check = ModelCheck::Checked;
                        if automatic {
                            this.show_model_reminder(cx);
                        }
                    }
                    Err(err) => {
                        eprintln!("localtex: check models: {err:#}");
                        this.models.check = if automatic {
                            ModelCheck::Idle
                        } else {
                            ModelCheck::Failed
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn model_action(&mut self, pack: Pack, cx: &mut Context<Self>) {
        if !self.models.managed() || self.is_shutting_down() {
            return;
        }
        let available = self.models.available(pack);
        if self.models.jobs[pack as usize].transfer.phase.busy() {
            self.models.jobs[pack as usize].transfer.pause();
            if let Some(token) = self.model_toast_tokens[pack as usize].take() {
                self.cancel_progress_toast(token, cx);
            }
            cx.notify();
            return;
        }
        if available && !self.models.has_update(pack) {
            return;
        }
        let target = self.models.jobs[pack as usize].target.clone();
        let name = t(match pack {
            Pack::Screen => "model.screen_short",
            Pack::Ink => "model.ink_short",
        });
        let progress_text = rust_i18n::t!("toast.downloading_model", name = name).into_owned();
        let token = self.show_progress_toast(progress_text, cx);
        self.model_toast_tokens[pack as usize] = Some(token);
        let (progress, events) = self.models.jobs[pack as usize].transfer.start();
        cx.notify();
        let worker = DedicatedExecutor::new(&cx.background_executor().scheduler_executor());
        cx.spawn(async move |this, cx| {
            let task = worker.spawn(async move { pack.download(&target, progress) });
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.models.jobs[pack as usize].transfer.apply(event);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.model_toast_tokens[pack as usize] = None;
                match result {
                    Ok(Some(installed)) => {
                        let info = this.models.info.as_mut().unwrap();
                        info.select(pack, Some(installed));
                        let old = this.engine.replace(Engine::from_info(info.clone()));
                        this.engine_release_task = None;
                        cx.background_spawn(async move {
                            drop(old);
                        })
                        .detach();
                        let job = &mut this.models.jobs[pack as usize];
                        job.transfer = Transfer::default();
                        let done =
                            rust_i18n::t!("toast.model_downloaded", name = name).into_owned();
                        this.complete_progress_toast(
                            token,
                            done,
                            None,
                            std::time::Duration::from_secs(3),
                            cx,
                        );
                    }
                    Ok(None) => {
                        this.models.jobs[pack as usize].transfer.phase = Phase::Paused;
                        this.cancel_progress_toast(token, cx);
                    }
                    Err(err) => {
                        this.models.jobs[pack as usize].transfer.phase =
                            Phase::Failed(Problem::from_error(&err));
                        this.cancel_progress_toast(token, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::packs::{Installed, OPENDOC_V2};

    #[test]
    fn managed_v2_offers_v4_offline_and_respects_pause_and_rollback() {
        let root = tempfile::tempdir().unwrap();
        let mut models = Models {
            info: Some(ModelInfo::read(root.path().to_owned())),
            ..Models::default()
        };
        let installed = |package: &Package| {
            Some(Installed {
                root: root.path().to_owned(),
                id: package.id.clone(),
                bytes: 1,
            })
        };
        let screen = Pack::Screen;
        assert!(!models.needs_review());
        models.restore_pending(screen, OPENDOC_V2.clone(), 10);
        assert_eq!(models.job(screen).transfer.phase, Phase::Idle);
        models
            .info
            .as_mut()
            .unwrap()
            .select(screen, installed(&OPENDOC_V2));
        assert!(models.needs_review());
        assert!(!models.has_update(Pack::Ink));
        models.info.as_mut().unwrap().source = "LOCALTEX_MODELS";
        assert!(!models.needs_review());
        models.info.as_mut().unwrap().source = "User data directory";
        models.restore_pending(screen, SHIPPED[0].clone(), 42);
        assert_eq!(models.job(screen).transfer.phase, Phase::Paused);
        assert_eq!(models.job(screen).transfer.previous, 42);
        assert!(models.has_update(screen));
        assert!(!models.needs_review());
        models.jobs[0].transfer = Transfer::default();
        models
            .info
            .as_mut()
            .unwrap()
            .select(screen, installed(&SHIPPED[0]));
        assert!(!models.needs_review());
        models
            .info
            .as_mut()
            .unwrap()
            .select(screen, installed(&OPENDOC_V2));
        assert!(models.needs_review());
    }
}
