use gpui::{AppContext, Context, DedicatedExecutor};

use super::AppState;
use crate::download::{Phase, Problem, Transfer};
use crate::i18n::t;
use crate::ocr::packs::{self, Pack, Package, SHIPPED};
use crate::ocr::{Engine, ModelInfo};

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
    pub update: bool,
}

pub struct Models {
    pub info: Option<ModelInfo>,
    pub jobs: [ModelJob; 2],
    pub check: ModelCheck,
}

impl Default for Models {
    fn default() -> Self {
        Self {
            info: None,
            check: ModelCheck::Idle,
            jobs: SHIPPED.clone().map(|target| ModelJob {
                target,
                transfer: Transfer::default(),
                update: false,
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
                            let job = &mut models.jobs[pack as usize];
                            if let Some((target, received)) = pack.pending()
                                && !models.info.as_ref().is_some_and(|m| {
                                    m.available(pack)
                                        && m.pack_id(pack).is_some_and(|id| !target.updates(id))
                                })
                            {
                                job.target = target;
                                job.transfer.received = received;
                                job.transfer.previous = received;
                                job.transfer.phase = Phase::Paused;
                                job.update =
                                    models.info.as_ref().is_some_and(|m| m.available(pack));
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

    pub fn check_models(&mut self, cx: &mut Context<Self>) {
        if !self.models.managed() || self.models.busy() || self.models.check == ModelCheck::Checking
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
                        let info = this.models.info.as_ref().unwrap();
                        for (pack, target) in Pack::ALL.into_iter().zip(packages) {
                            let job = &mut this.models.jobs[pack as usize];
                            if job.transfer.phase.busy() {
                                continue;
                            }
                            if job.target.sha256 != target.sha256 {
                                job.transfer = Transfer::default();
                            }
                            job.update = info.available(pack)
                                && info.pack_id(pack).is_some_and(|id| target.updates(id));
                            job.target = target;
                        }
                        this.models.check = ModelCheck::Checked;
                    }
                    Err(err) => {
                        eprintln!("localtex: check models: {err:#}");
                        this.models.check = ModelCheck::Failed;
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
        let job = &mut self.models.jobs[pack as usize];
        if job.transfer.phase.busy() {
            job.transfer.pause();
            cx.notify();
            return;
        }
        if available && !job.update {
            return;
        }
        let target = job.target.clone();
        let (progress, events) = job.transfer.start();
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
                let job = &mut this.models.jobs[pack as usize];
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
                        job.transfer = Transfer::default();
                        job.update = false;
                    }
                    Ok(None) => job.transfer.phase = Phase::Paused,
                    Err(err) => job.transfer.phase = Phase::Failed(Problem::from_error(&err)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
