use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, anyhow, bail};
use image::RgbaImage;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;

use crate::identity::APP_SLUG;
#[cfg(test)]
use crate::identity::models_dir;

mod imgops;
pub(crate) mod inktex;
mod layout;
mod model_info;
mod onnx_meta;
pub mod packs;
use packs::Pack;
mod pipeline;
mod stream;
pub(crate) use stream::{Draft, Progress};
mod text;
mod unirec;

use crate::doc::{Block, BlockKind, OcrMeta, Rect};
use imgops::RgbImg;
use inktex::{INK_FILES, InkTex};
use pipeline::{OPENDOC_FILES, Pipeline};

#[cfg(test)]
use model_info::reconcile_pack;
use model_info::{FileStamp, PackReport, inspect_stamps};
pub use model_info::{ModelInfo, ModelManifestState, ModelRuntimeState};
pub use pipeline::OcrResult;

#[derive(Debug, Clone)]
pub enum EngineStatus {
    Ready,
    MissingModels,
}

struct Sessions {
    page: Option<Pipeline>,
    ink: Option<InkTex>,
}

/// OpenDoc and inktex sessions load on first use.
pub struct Engine {
    dir: PathBuf,
    ink_dir: PathBuf,
    model_info: Mutex<ModelInfo>,
    inner: Mutex<Sessions>,
    opendoc_ok: bool,
    ink_ok: bool,
    usage_generation: AtomicU64,
}

impl Engine {
    pub fn load() -> Arc<Self> {
        let root = crate::identity::models_dir();
        let mut info = ModelInfo::read(root.clone());
        if crate::identity::models_override().is_some() {
            info.source = "LOCALTEX_MODELS";
            for pack in Pack::ALL {
                if info.available(pack) {
                    info.bytes[pack as usize] = pack.file_bytes(&root);
                    let report = pack.metadata(&root);
                    match pack {
                        Pack::Screen => info.set_opendoc_metadata(report),
                        Pack::Ink => info.set_handwriting_metadata(report),
                    }
                }
            }
        } else {
            info.source = "User data directory";
            let legacy = crate::identity::legacy_model_dirs();
            for pack in Pack::ALL {
                info.select(pack, pack.discover(&root, &legacy));
            }
            let ids = Pack::ALL.map(|pack| {
                info.pack_id(pack)
                    .filter(|_| info.available(pack) && info.root(pack) == root)
            });
            if let Err(err) = packs::sync_manifest(&root, ids) {
                eprintln!("{APP_SLUG}: sync model manifest: {err:#}");
            }
        }
        Self::from_info(info)
    }

    pub fn from_info(model_info: ModelInfo) -> Arc<Self> {
        let opendoc_ok = model_info.opendoc_available();
        let ink_ok = model_info.handwriting_available();
        Arc::new(Self {
            dir: model_info.root(Pack::Screen).to_owned(),
            ink_dir: model_info.root(Pack::Ink).to_owned(),
            model_info: Mutex::new(model_info),
            inner: Mutex::new(Sessions {
                page: None,
                ink: None,
            }),
            opendoc_ok,
            ink_ok,
            usage_generation: AtomicU64::new(0),
        })
    }

    pub fn status(&self) -> EngineStatus {
        if self.opendoc_ok {
            EngineStatus::Ready
        } else {
            EngineStatus::MissingModels
        }
    }

    pub fn model_info(&self) -> ModelInfo {
        self.model_info.lock().expect("model info mutex").clone()
    }

    fn load_pack<T>(
        &self,
        pack: Pack,
        root: &Path,
        load: impl Fn(&Path) -> Result<T>,
    ) -> Result<T> {
        let _guard = packs::SWITCH.lock().expect("model switch");
        match load(root) {
            Ok(session) => Ok(session),
            Err(err) => {
                if crate::identity::models_override().is_some()
                    || root != crate::identity::models_dir()
                {
                    return Err(err);
                }
                let Some(previous) = pack.rollback(root) else {
                    return Err(err);
                };
                eprintln!(
                    "{APP_SLUG}: restored {} after load failure: {err:#}",
                    pack.name()
                );
                self.model_info
                    .lock()
                    .expect("model info mutex")
                    .select(pack, Some(previous));
                load(root)
            }
        }
    }

    pub fn recognize(
        &self,
        image: &RgbaImage,
        progress: Option<&mut Progress>,
    ) -> Result<OcrResult> {
        if !self.opendoc_ok {
            bail!(
                "OpenDoc models missing in {}",
                opendoc_dir(&self.dir).display()
            );
        }
        self.usage_generation.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().expect("ocr mutex");
        if guard.page.is_none() {
            let pipeline = self.load_pack(Pack::Screen, &self.dir, load_pipeline)?;
            self.model_info
                .lock()
                .expect("model info mutex")
                .set_opendoc_metadata(pipeline.pack_metadata().clone());
            guard.page = Some(pipeline);
        }
        let pipeline = guard.page.as_mut().expect("ocr just loaded");
        let mut rgb = rgba_to_rgb(image)?;
        let result = pipeline.infer(&mut rgb, progress);
        drop(rgb);
        drop(guard);
        trim_process_heap();
        result
    }

    pub fn recognize_ink(
        &self,
        traces: &[Vec<[f32; 3]>],
        image_size: (u32, u32),
    ) -> Result<OcrResult> {
        if !self.ink_ok {
            bail!(
                "Handwriting models missing in {}",
                handwriting_dir(&self.ink_dir).display()
            );
        }
        self.usage_generation.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().expect("ocr mutex");
        if guard.ink.is_none() {
            let ink = self.load_pack(Pack::Ink, &self.ink_dir, load_ink)?;
            self.model_info
                .lock()
                .expect("model info mutex")
                .set_handwriting_metadata(ink.pack_metadata().clone());
            guard.ink = Some(ink);
        }
        let ink = guard.ink.as_mut().expect("inktex just loaded");
        let mut traces = traces.to_vec();
        inktex::deburst(&mut traces);
        let result = ink.recognize(&traces).map(|out| {
            ink_formula_result(
                out.text,
                image_size,
                (out.encode_s + out.decode_s) as f32,
                out.confidence,
            )
        });
        drop(traces);
        drop(guard);
        trim_process_heap();
        result
    }

    #[cfg(test)]
    fn sessions_are_empty(&self) -> bool {
        let guard = self.inner.lock().expect("ocr mutex");
        guard.page.is_none() && guard.ink.is_none()
    }

    pub fn usage_generation(&self) -> u64 {
        self.usage_generation.load(Ordering::Relaxed)
    }

    /// Drop lazily loaded sessions only if no newer inference started.
    /// Session destruction can be expensive, so callers run this off the UI thread.
    pub fn release_if_idle(&self, generation: u64) -> bool {
        if self.usage_generation() != generation {
            return false;
        }
        let mut guard = self.inner.lock().expect("ocr mutex");
        if self.usage_generation() != generation {
            return false;
        }
        let loaded = guard.page.is_some() || guard.ink.is_some();
        guard.page = None;
        guard.ink = None;
        drop(guard);
        if loaded {
            trim_process_heap();
        }
        loaded
    }
}

/// Return allocator pages made idle by OCR to the kernel. ORT work and session
/// destruction both run off the UI thread; non-glibc targets need no analogue.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_process_heap() {
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_process_heap() {}

fn pack_present(dir: &Path, files: &[&str]) -> bool {
    files.iter().all(|name| dir.join(name).is_file())
}

fn ort_environment() -> Result<&'static ort::environment::Environment> {
    static ENV: OnceLock<ort::Result<ort::environment::Environment>> = OnceLock::new();
    ENV.get_or_init(|| ort::init().with_name("localtex").build())
        .as_ref()
        .map_err(|err| anyhow!("initialize ONNX Runtime: {err}"))
}

enum SessionKind {
    Layout,
    UniRecEncoder,
    UniRecDecoder,
    Handwriting,
}

fn build_session(path: &Path, intra: usize, kind: SessionKind) -> Result<Session> {
    fn e<E: std::fmt::Display>(err: E) -> anyhow::Error {
        anyhow!("{}", err)
    }
    let mut builder = Session::builder(ort_environment()?)?;
    let setting = std::env::var("LOCALTEX_SPINNING").ok();
    let brief_spin = cfg!(target_os = "windows")
        && matches!(kind, SessionKind::UniRecDecoder)
        && setting.is_none();
    let spinning = setting.map_or(brief_spin, |value| value != "0");
    if brief_spin {
        // A short wait helps consecutive decoder kernels. Stop spinning between runs.
        builder = builder
            .with_config_entry("session.intra_op.spin_duration_us", "20")
            .map_err(e)?
            .with_config_entry("session.intra_op.spin_backoff_max", "8")
            .map_err(e)?
            .with_config_entry("session.force_spinning_stop", "1")
            .map_err(e)?;
    }
    // Linux can shrink the encoder arena after each run. Keep the
    // decoder's changing input sizes out of its arena on Linux instead.
    let disable_arena = match kind {
        SessionKind::UniRecEncoder => !cfg!(target_os = "linux"),
        SessionKind::UniRecDecoder => cfg!(target_os = "linux"),
        _ => false,
    };
    if disable_arena {
        builder = builder
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
            .map_err(e)?;
    }
    builder
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(e)?
        .with_intra_threads(intra)
        .map_err(e)?
        .with_inter_threads(1)
        .map_err(e)?
        .with_parallel_execution(false)
        .map_err(e)?
        .with_memory_pattern(!matches!(kind, SessionKind::Layout))
        .map_err(e)?
        .with_flush_to_zero()
        .map_err(e)?
        .with_intra_op_spinning(spinning)
        .map_err(e)?
        .with_inter_op_spinning(spinning)
        .map_err(e)?
        .commit_from_file(path)
        .with_context(|| format!("commit session {}", path.display()))
}

pub(crate) fn inspect_onnx_pack(sessions: &[(&Session, &str)]) -> PackReport {
    let mut stamps = Vec::with_capacity(sessions.len());
    for (session, expected) in sessions {
        let Ok(metadata) = session.metadata() else {
            return metadata_mismatch("ONNX metadata is unreadable");
        };
        stamps.push((
            FileStamp {
                schema: metadata.custom("localtex.metadata_schema"),
                pack_id: metadata.custom("localtex.pack_id"),
                component: metadata.custom("localtex.component"),
            },
            *expected,
        ));
    }
    inspect_stamps(&stamps)
}

fn metadata_mismatch(detail: &str) -> PackReport {
    PackReport {
        state: ModelRuntimeState::Mismatch,
        pack_id: None,
        detail: Some(detail.into()),
    }
}

fn opendoc_dir(models: &Path) -> PathBuf {
    models.join("opendoc")
}

fn handwriting_dir(models: &Path) -> PathBuf {
    models.join("handwriting")
}

fn load_pipeline(dir: &Path) -> Result<Pipeline> {
    let intra = default_intra();
    let pack = opendoc_dir(dir);
    eprintln!(
        "{APP_SLUG}: loading OpenDoc ({intra} intra-op threads, {})",
        pack.display()
    );
    Pipeline::load(&pack, intra)
}

fn load_ink(dir: &Path) -> Result<InkTex> {
    let intra = default_intra();
    let ink_dir = handwriting_dir(dir);
    eprintln!(
        "{APP_SLUG}: loading handwriting inktex ({intra} intra-op threads, {})",
        ink_dir.display()
    );
    let ink = InkTex::load(&ink_dir, intra)?;
    eprintln!("{APP_SLUG}: loaded inktex encoder + decoder-step");
    Ok(ink)
}

fn ink_formula_result(
    text: String,
    (w, h): (u32, u32),
    elapsed_s: f32,
    confidence: Option<f32>,
) -> OcrResult {
    let mut block = Block::new(
        BlockKind::Formula,
        Rect {
            x: 0,
            y: 0,
            w: w.max(1),
            h: h.max(1),
        },
        text,
    );
    block.display = true;
    OcrResult {
        blocks: vec![block],
        meta: Some(OcrMeta {
            elapsed_s,
            confidence,
        }),
    }
}

/// ORT binds thread pools at session commit. Default: at most half the
/// cores, clamped to [2, 4] — decode is bandwidth-bound; 4 vs 8 costs ~5%
/// latency and keeps the desktop responsive. Override with
/// `LOCALTEX_INTRA_THREADS`.
fn default_intra() -> usize {
    if let Ok(v) = std::env::var("LOCALTEX_INTRA_THREADS")
        && let Ok(n) = v.parse::<usize>()
    {
        return n.max(1);
    }
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    (cores / 2).clamp(2, 4)
}

fn rgba_to_rgb(image: &RgbaImage) -> Result<RgbImg> {
    let (w, h) = image.dimensions();
    let mut data = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in image.pixels() {
        data.push(px[0]);
        data.push(px[1]);
        data.push(px[2]);
    }
    RgbImg::new(w, h, data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{BlockKind, BlockRole};
    use crate::math::unwrap_formula;
    use pipeline::{RecKind, rec_kind, to_doc_block};

    #[test]
    fn formula_label_excludes_formula_number() {
        assert_eq!(rec_kind("display_formula"), RecKind::Formula);
        assert_eq!(rec_kind("inline_formula"), RecKind::Formula);
        assert_eq!(rec_kind("formula_number"), RecKind::FormulaNumber);
        assert_eq!(rec_kind("text"), RecKind::Text);
    }

    #[test]
    fn recs_map_formula_and_skip_empty() {
        let formula =
            to_doc_block("display_formula", [0.0, 0.0, 10.0, 10.0], "$$a+b$$").expect("formula");
        assert_eq!(formula.kind, BlockKind::Formula);
        assert_eq!(formula.text, "a+b");
        assert!(formula.display);
        let numbered = to_doc_block(
            "display_formula",
            [0.0, 0.0, 10.0, 10.0],
            "$$a+b \\tag{1}$$\n\n",
        )
        .expect("numbered");
        assert_eq!(numbered.text, r"a+b \tag{1}");
        assert!(numbered.display);
        let inline = to_doc_block("inline_formula", [0.0, 0.0, 10.0, 10.0], "$x$").expect("inline");
        assert_eq!(inline.text, "x");
        assert!(!inline.display);
        let text = to_doc_block("text", [0.0, 0.0, 10.0, 10.0], "hello").expect("text");
        assert_eq!(text.kind, BlockKind::Text);
        assert_eq!(text.role, BlockRole::Body);
        assert_eq!(text.text, "hello");
        let title = to_doc_block("doc_title", [0.0, 0.0, 10.0, 10.0], "Intro").expect("title");
        assert_eq!(title.role, BlockRole::DocTitle);
        let section =
            to_doc_block("paragraph_title", [0.0, 0.0, 10.0, 10.0], "Method").expect("section");
        assert_eq!(section.role, BlockRole::SectionTitle);
        let cap = to_doc_block("figure_title", [0.0, 0.0, 10.0, 10.0], "Table 1").expect("cap");
        assert_eq!(cap.role, BlockRole::Caption);
        let table = to_doc_block(
            "table",
            [0.0, 0.0, 10.0, 10.0],
            "<table><tr><td>a</td></tr></table>",
        )
        .expect("table");
        assert_eq!(table.kind, BlockKind::Table);
        assert!(to_doc_block("text", [0.0, 0.0, 10.0, 10.0], "  ").is_none());
    }

    #[test]
    fn text_region_with_html_table_becomes_table_kind() {
        let block = to_doc_block(
            "text",
            [0.0, 0.0, 10.0, 10.0],
            "<table><tr><td>a</td></tr></table>",
        )
        .expect("block");
        assert_eq!(block.kind, BlockKind::Table);
    }

    #[test]
    fn strip_display_wrappers() {
        assert_eq!(unwrap_formula("$$a+b$$\n\n").0, "a+b");
        assert_eq!(unwrap_formula("$x$").0, "x");
        assert_eq!(unwrap_formula(r"$$a+b \tag{1}$$").0, r"a+b \tag{1}");
    }

    #[test]
    fn handle_formula_keeps_trailing_number_unverified() {
        let out = text::handle_formula(
            r"\[{\rm ACC}=\frac{1}{N}I\left[\hat{y}_{i}=y_{i}\right]\] (1)

",
        );
        assert!(
            out.starts_with("$$") && out.contains("ACC"),
            "expected $$ wrap, got {out:?}"
        );
        assert!(!out.contains(r"\tag{"), "text alone cannot prove an eqno");
        assert!(out.contains("(1)"));
    }

    #[test]
    fn handle_formula_does_not_promote_spaced_trailing_paren() {
        let out = text::handle_formula("a+b (2.1)");
        assert!(!out.contains(r"\tag{"));
        let leave = text::handle_formula("f(1)");
        assert!(
            !leave.contains(r"\tag{"),
            "f(1) is math, not an eqno, got {leave:?}"
        );
    }

    #[test]
    fn packs_live_beside_models_root() {
        let root = PathBuf::from("/models");
        assert_eq!(opendoc_dir(&root), root.join("opendoc"));
        assert_eq!(handwriting_dir(&root), root.join("handwriting"));
    }

    #[test]
    fn missing_weights_are_an_error() {
        let dir = PathBuf::from("/no/such/localtex-models");
        let engine = Engine {
            model_info: Mutex::new(ModelInfo::read(dir.clone())),
            ink_dir: dir.clone(),
            dir,
            inner: Mutex::new(Sessions {
                page: None,
                ink: None,
            }),
            opendoc_ok: false,
            ink_ok: false,
            usage_generation: AtomicU64::new(0),
        };
        assert!(matches!(engine.status(), EngineStatus::MissingModels));
        let img = RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
        assert!(engine.recognize(&img, None).is_err());
        let traces = vec![vec![[0.0, 0.0, 0.0], [1.0, 0.0, 1.0]]];
        assert!(engine.recognize_ink(&traces, (8, 8)).is_err());
    }

    #[test]
    fn model_info_reads_pack_versions_without_loading_sessions() {
        let dir = std::env::temp_dir().join(format!("localtex-model-info-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            br#"{"packs":{"opendoc":"open-v2","handwriting":"ink-v1"}}"#,
        )
        .unwrap();

        let info = ModelInfo::read(dir);
        assert_eq!(info.manifest(), ModelManifestState::Loaded);
        assert_eq!(info.opendoc_pack(), Some("open-v2"));
        assert_eq!(info.handwriting_pack(), Some("ink-v1"));
        assert!(!info.opendoc_available());
        assert!(!info.handwriting_available());
        assert_eq!(info.opendoc_runtime(), ModelRuntimeState::Declared);
        assert_eq!(info.handwriting_runtime(), ModelRuntimeState::Declared);
    }

    #[test]
    fn present_packs_start_as_checking() {
        let dir =
            std::env::temp_dir().join(format!("localtex-model-checking-{}", std::process::id()));
        let opendoc = dir.join("opendoc");
        let ink = dir.join("handwriting");
        std::fs::create_dir_all(&opendoc).unwrap();
        std::fs::create_dir_all(&ink).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            br#"{"packs":{"opendoc":"open-v2","handwriting":"ink-v1"}}"#,
        )
        .unwrap();
        for name in OPENDOC_FILES {
            std::fs::write(opendoc.join(name), []).unwrap();
        }
        for name in INK_FILES {
            std::fs::write(ink.join(name), []).unwrap();
        }
        let info = ModelInfo::read(dir.clone());
        assert_eq!(info.opendoc_runtime(), ModelRuntimeState::Checking);
        assert_eq!(info.handwriting_runtime(), ModelRuntimeState::Checking);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_verifies_installed_packs_without_sessions() {
        let dir = models_dir();
        if !pack_present(&opendoc_dir(&dir), &OPENDOC_FILES)
            && !pack_present(&handwriting_dir(&dir), &INK_FILES)
        {
            return;
        }
        let engine = Engine::load();
        assert!(engine.sessions_are_empty());
        let info = engine.model_info();
        if pack_present(&opendoc_dir(&dir), &OPENDOC_FILES) {
            assert_eq!(info.opendoc_runtime(), ModelRuntimeState::Verified);
        }
        if pack_present(&handwriting_dir(&dir), &INK_FILES) {
            assert_eq!(info.handwriting_runtime(), ModelRuntimeState::Verified);
        }
    }

    #[test]
    fn file_metadata_reads_stamped_layout_without_ort() {
        let path = models_dir().join("opendoc").join(pipeline::LAYOUT_ONNX);
        if !path.is_file() {
            return;
        }
        let map = onnx_meta::read_onnx_metadata(&path).expect("read layout metadata");
        assert_eq!(
            map.get("localtex.metadata_schema").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            map.get("localtex.component").map(String::as_str),
            Some("layout")
        );
        assert!(map.contains_key("localtex.pack_id"));
    }

    #[test]
    fn runtime_pack_must_match_manifest() {
        let verified = PackReport {
            state: ModelRuntimeState::Verified,
            pack_id: Some("open-v2".into()),
            detail: None,
        };
        assert_eq!(
            reconcile_pack(Some("open-v2"), &verified),
            ModelRuntimeState::Verified
        );
        assert_eq!(
            reconcile_pack(Some("open-v1"), &verified),
            ModelRuntimeState::Mismatch
        );
        assert_eq!(reconcile_pack(None, &verified), ModelRuntimeState::Mismatch);

        let unstamped = PackReport {
            state: ModelRuntimeState::Unstamped,
            pack_id: None,
            detail: Some("legacy".into()),
        };
        assert_eq!(
            reconcile_pack(Some("open-v1"), &unstamped),
            ModelRuntimeState::Unstamped
        );
    }

    #[test]
    fn ink_result_is_display_formula() {
        let out = ink_formula_result("a+b".into(), (64, 32), 0.01, Some(0.81));
        assert_eq!(out.blocks.len(), 1);
        assert_eq!(out.blocks[0].kind, BlockKind::Formula);
        assert_eq!(out.blocks[0].text, "a+b");
        assert!(out.blocks[0].display);
        assert_eq!(out.blocks[0].bbox.w, 64);
        assert_eq!(out.blocks[0].bbox.h, 32);
        let meta = out.meta.expect("ink meta");
        assert!((meta.elapsed_s - 0.01).abs() < 1e-6);
        assert_eq!(meta.confidence, Some(0.81));
    }

    #[test]
    fn normalize_text_ligature_fullwidth() {
        assert_eq!(text::normalize_text("ﬁ"), "fi");
        assert_eq!(text::normalize_text("Ａ"), "A");
        assert_eq!(
            text::normalize_text("# heading"),
            "# heading",
            "leading # stays in Block.text; Markdown export escapes it"
        );
    }

    #[test]
    #[ignore]
    fn opendoc_smoke_if_weights_exist() {
        let dir = models_dir();
        assert!(
            pack_present(&opendoc_dir(&dir), &OPENDOC_FILES),
            "OpenDoc models missing in {}",
            dir.display()
        );
        let engine = Engine::load();
        for (width, height, level) in [
            (64, 32, 255),
            (783, 195, 255),
            (1000, 160, 0),
            (1000, 160, 255),
        ] {
            let img = RgbaImage::from_pixel(width, height, image::Rgba([level, level, level, 255]));
            let out = engine.recognize(&img, None).expect("OpenDoc recognize");
            assert!(out.blocks.is_empty(), "blank {width}x{height} image");
            assert!(out.meta.is_none());
        }
        for case in ["gradient", "faint_edge", "single_speck", "solid_box"] {
            let img = RgbaImage::from_fn(512, 128, |x, y| {
                let level = match case {
                    "gradient" => 255 - (y / 24) as u8,
                    "faint_edge" if y < 2 => 246,
                    "single_speck" if (x, y) == (260, 62) => 0,
                    "solid_box" if (140..372).contains(&x) && (28..100).contains(&y) => 99,
                    _ => 255,
                };
                image::Rgba([level, level, level, 255])
            });
            let out = engine.recognize(&img, None).expect("OpenDoc recognize");
            assert!(out.blocks.is_empty(), "unexpected content for {case}");
            assert!(out.meta.is_none());
        }
        // V2 missed these isolated plus signs and exercised the whole-image
        // fallback. V4 detects them, but may classify a sparse synthetic glyph
        // as a formula or an image; that model boundary is accepted. An image
        // classification produces no text block, so accept at most one block.
        for (height, stroke) in [(64, 4), (128, 1)] {
            let mut plus = RgbaImage::from_pixel(512, height, image::Rgba([255; 4]));
            let black = image::Rgba([0, 0, 0, 255]);
            for i in 0..32 {
                for j in 0..stroke {
                    plus.put_pixel(240 + i, height / 2 - stroke / 2 + j, black);
                    plus.put_pixel(256 - stroke / 2 + j, height / 2 - 16 + i, black);
                }
            }
            let out = engine
                .recognize(&plus, None)
                .expect("whole-image recognition");
            assert!(out.blocks.len() <= 1);
        }
        assert_eq!(
            engine.model_info().opendoc_runtime(),
            ModelRuntimeState::Verified
        );
    }

    #[test]
    #[ignore]
    fn inktex_smoke_if_weights_exist() {
        let dir = models_dir();
        assert!(
            pack_present(&handwriting_dir(&dir), &INK_FILES),
            "Handwriting models missing in {}",
            dir.display()
        );
        let engine = Engine::load();
        let traces = vec![vec![
            [10.0, 10.0, 0.0],
            [40.0, 12.0, 80.0],
            [42.0, 40.0, 160.0],
        ]];
        let out = engine
            .recognize_ink(&traces, (64, 64))
            .expect("inktex recognize");
        assert_eq!(out.blocks[0].kind, BlockKind::Formula);
        assert!(out.blocks[0].display);
        assert_eq!(
            engine.model_info().handwriting_runtime(),
            ModelRuntimeState::Verified
        );
    }

    /// End-to-end check against converted dataset samples (sidecar-format
    /// traces JSON + expected label TXT in INKTEX_E2E_DIR). Prints EM and the
    /// first mismatches for inspection.
    #[test]
    #[ignore]
    fn inktex_e2e_dataset_dir() {
        let dir = std::env::var("INKTEX_E2E_DIR").expect("INKTEX_E2E_DIR");
        let dir = std::path::Path::new(&dir);
        if !pack_present(&handwriting_dir(&models_dir()), &INK_FILES) {
            eprintln!("inktex e2e skipped: weights missing (set LOCALTEX_MODELS)");
            return;
        }
        let mut ids: Vec<std::path::PathBuf> = Vec::new();
        for entry in std::fs::read_dir(dir).expect("read e2e dir") {
            let p = entry.expect("entry").path();
            if p.extension().is_some_and(|e| e == "json") {
                ids.push(p);
            }
        }
        ids.sort();
        let engine = Engine::load();
        let mut exact = 0usize;
        let mut shown = 0usize;
        let mut total_ms = 0u128;
        for json_path in &ids {
            let id = json_path.file_stem().unwrap().to_string_lossy().to_string();
            let mut traces: Vec<Vec<[f32; 3]>> =
                serde_json::from_slice(&std::fs::read(json_path).expect("read traces"))
                    .expect("parse traces");
            if std::env::var("INKTEX_E2E_DEBURST").is_ok_and(|v| v == "1") {
                inktex::deburst(&mut traces);
            }
            let expected_path = json_path.with_extension("txt");
            let expected = std::fs::read_to_string(&expected_path)
                .unwrap_or_default()
                .trim()
                .to_string();
            let t0 = std::time::Instant::now();
            let out = engine
                .recognize_ink(&traces, (64, 64))
                .unwrap_or_else(|e| panic!("{id}: recognize failed: {e}"));
            total_ms += t0.elapsed().as_millis();
            let got = out.blocks[0].text.trim().to_string();
            if got == expected {
                exact += 1;
            } else if shown < 15 {
                eprintln!("MISMATCH {id}\n  want: {expected}\n  got : {got}");
                shown += 1;
            }
        }
        eprintln!(
            "inktex e2e: EM {exact}/{} = {:.2}% (avg {:.1} ms/sample)",
            ids.len(),
            100.0 * exact as f64 / ids.len() as f64,
            total_ms as f64 / ids.len().max(1) as f64
        );
    }
}
