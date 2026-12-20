//! PP-DocLayoutV2/V4 layout detection: preprocess, postprocess, overlap
//! filtering, and reading-order sort. V2 is a faithful port of
//! openocr/tools/infer_doc_onnx.py (LayoutDetectorONNX) and
//! openocr/tools/utils/opendoc_onnx_utils/utils.py (filter_overlap_boxes).
//! V4 decodes its quadrilateral output and D²RO reading order.

mod v2;
mod v4;

use anyhow::{Result, anyhow};
use fast_image_resize::FilterType;
use ort::session::{RunOptions, Session};
use ort::value::Tensor;

use super::imgops::{self, RgbImg};

pub(super) enum LayoutPipeline {
    V2(Session),
    V4(Session),
}

impl LayoutPipeline {
    pub(super) fn new(session: Session) -> Result<Self> {
        let inputs = session
            .inputs()
            .iter()
            .map(|i| i.name())
            .collect::<Vec<_>>();
        let outputs = session
            .outputs()
            .iter()
            .map(|o| o.name())
            .collect::<Vec<_>>();
        if inputs == ["image"]
            && ["logits", "pred_boxes", "order_logits"]
                .iter()
                .all(|n| outputs.contains(n))
        {
            Ok(Self::V2(session))
        } else if inputs.len() == 3
            && ["image", "im_shape", "scale_factor"]
                .iter()
                .all(|n| inputs.contains(n))
            && [
                "fetch_name_0",
                "fetch_name_2",
                "fetch_name_3",
                "fetch_name_4",
            ]
            .iter()
            .all(|n| outputs.contains(n))
        {
            Ok(Self::V4(session))
        } else {
            Err(anyhow!(
                "expected raw_dynamic_v1 or v4_quad_d2ro_v1 layout inputs and outputs"
            ))
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::V2(_) => "PP-DocLayoutV2 (dynamic)",
            Self::V4(_) => "PP-DocLayoutV4 (quad/D²RO)",
        }
    }

    pub(super) fn detect(&mut self, image: &RgbImg, threshold: f32) -> Result<LayoutResult> {
        let t0 = std::time::Instant::now();
        let regions = match self {
            Self::V2(session) => v2::detect(session, image, threshold)?,
            Self::V4(session) => v4::detect(session, image, threshold)?,
        };
        Ok(LayoutResult {
            regions,
            layout_s: t0.elapsed().as_secs_f64(),
        })
    }
}

fn image_tensor(
    image: &RgbImg,
    target_h: usize,
    target_w: usize,
    filter: FilterType,
) -> Result<Tensor<f32>> {
    let resized = imgops::resize(image, target_w as u32, target_h as u32, filter)?;
    // NCHW f32, /255 only.
    let plane = target_h * target_w;
    let mut blob = vec![0f32; 3 * plane];
    for y in 0..target_h {
        for x in 0..target_w {
            let o = (y * target_w + x) * 3;
            let i = y * target_w + x;
            blob[i] = resized.data[o] as f32 / 255.0;
            blob[plane + i] = resized.data[o + 1] as f32 / 255.0;
            blob[2 * plane + i] = resized.data[o + 2] as f32 / 255.0;
        }
    }
    Ok(Tensor::from_array((
        vec![1i64, 3, target_h as i64, target_w as i64],
        blob,
    ))?)
}

fn run_options(image: &RgbImg) -> Result<RunOptions> {
    let mut options = RunOptions::new()?;
    // Release layout scratch space before encoding large pages on Linux.
    if cfg!(target_os = "linux") && image.w.saturating_mul(image.h) >= 512 * 1024 {
        options.set("memory.enable_memory_arena_shrinkage", "cpu:0")?;
    }
    Ok(options)
}

const LABEL_MAP: [&str; 25] = [
    "abstract",
    "algorithm",
    "aside_text",
    "chart",
    "content",
    "display_formula",
    "doc_title",
    "figure_title",
    "footer",
    "footer_image",
    "footnote",
    "formula_number",
    "header",
    "header_image",
    "image",
    "inline_formula",
    "number",
    "paragraph_title",
    "reference",
    "reference_content",
    "seal",
    "table",
    "text",
    "vertical_text",
    "vision_footnote",
];

pub(super) const IMAGE_LABELS: [&str; 4] = ["image", "header_image", "footer_image", "seal"];

#[derive(Clone, Debug)]
pub struct Region {
    pub label: &'static str,
    pub coord: [f32; 4], // x1, y1, x2, y2 in original image coords
    pub score: f32,
}

pub struct LayoutResult {
    pub regions: Vec<Region>,
    pub layout_s: f64,
}

pub(super) fn bbox_area(b: &[f32; 4]) -> f32 {
    ((b[2] - b[0]) * (b[3] - b[1])).abs()
}

/// calculate_overlap_ratio from utils.py.
fn overlap_ratio(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let ix = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let iy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = ix * iy;
    let ref_area = bbox_area(a).min(bbox_area(b));
    if ref_area == 0.0 {
        0.0
    } else {
        inter / ref_area
    }
}

struct DetBox {
    label: &'static str,
    coord: [f32; 4],
    order: (f32, usize),
    score: f32,
}

fn sigmoid(value: f32) -> f32 {
    1.0 / (1.0 + (-value.clamp(-80.0, 80.0)).exp())
}

/// filter_overlap_boxes from utils.py.
fn filter_overlap_boxes(boxes: Vec<DetBox>) -> Vec<DetBox> {
    let mut boxes: Vec<DetBox> = boxes
        .into_iter()
        .filter(|b| b.label != "reference")
        .collect();
    let mut dropped: Vec<bool> = vec![false; boxes.len()];
    for i in 0..boxes.len() {
        for j in (i + 1)..boxes.len() {
            if dropped[i] || dropped[j] {
                continue;
            }
            let r = overlap_ratio(&boxes[i].coord, &boxes[j].coord);
            if r > 0.7 {
                let ai = bbox_area(&boxes[i].coord);
                let aj = bbox_area(&boxes[j].coord);
                if (boxes[i].label == "image" || boxes[j].label == "image")
                    && boxes[i].label != boxes[j].label
                {
                    continue;
                }
                if ai >= aj {
                    dropped[j] = true;
                } else {
                    dropped[i] = true;
                }
            }
        }
    }
    let mut out = Vec::new();
    for (i, b) in boxes.drain(..).enumerate() {
        if !dropped[i] {
            out.push(b);
        }
    }
    out
}

fn finish_boxes(mut boxes: Vec<DetBox>, orig_h: f32, orig_w: f32) -> Vec<Region> {
    for b in &mut boxes {
        b.coord = [
            b.coord[0].clamp(0.0, orig_w),
            b.coord[1].clamp(0.0, orig_h),
            b.coord[2].clamp(0.0, orig_w),
            b.coord[3].clamp(0.0, orig_h),
        ];
    }
    let mut boxes = filter_overlap_boxes(boxes);
    boxes.sort_by(|a, b| {
        a.order
            .0
            .total_cmp(&b.order.0)
            .then_with(|| a.order.1.cmp(&b.order.1))
    });
    boxes
        .into_iter()
        .map(|b| Region {
            label: b.label,
            coord: b.coord,
            score: b.score,
        })
        .collect()
}
