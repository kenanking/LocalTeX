//! PP-DocLayoutV2 layout detection: preprocess, postprocess, and overlap
//! filtering. Faithful port of openocr/tools/infer_doc_onnx.py
//! (LayoutDetectorONNX) and openocr/tools/utils/opendoc_onnx_utils/utils.py
//! (filter_overlap_boxes).

use anyhow::{Result, anyhow};
use fast_image_resize::FilterType;
use ort::session::{RunOptions, Session};
use ort::value::Tensor;

use super::imgops::{self, RgbImg};

const RAW_DYNAMIC_OUTPUTS: [&str; 3] = ["logits", "pred_boxes", "order_logits"];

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

fn input_sizes(image: &RgbImg) -> &'static [(usize, usize)] {
    if image.w as f32 / image.h.max(1) as f32 >= 4.0 {
        // Wide inputs favor formulas but can miss entire paragraphs near the 4:1 boundary.
        &[(320, 1280), (800, 800)]
    } else {
        &[(800, 800)]
    }
}

fn sigmoid(value: f32) -> f32 {
    1.0 / (1.0 + (-value.clamp(-80.0, 80.0)).exp())
}

struct TensorView<'a> {
    shape: &'a [i64],
    data: &'a [f32],
}

fn raw_dynamic_boxes(
    logits: TensorView<'_>,
    boxes: TensorView<'_>,
    order: TensorView<'_>,
    original_size: (f32, f32),
    threshold: f32,
) -> Result<Vec<DetBox>> {
    let (orig_h, orig_w) = original_size;
    let logits_shape = logits.shape;
    if logits_shape.len() != 3 || logits_shape[0] != 1 || logits_shape[2] != LABEL_MAP.len() as i64
    {
        return Err(anyhow!("unexpected dynamic logits shape {logits_shape:?}"));
    }
    let queries = logits_shape[1] as usize;
    let classes = logits_shape[2] as usize;
    if boxes.shape != [1, queries as i64, 4] || order.shape != [1, queries as i64, queries as i64] {
        return Err(anyhow!(
            "inconsistent dynamic layout shapes logits={logits_shape:?} boxes={:?} order={:?}",
            boxes.shape,
            order.shape
        ));
    }

    let mut ranked: Vec<(f32, usize)> = logits
        .data
        .iter()
        .enumerate()
        .map(|(index, &value)| (sigmoid(value), index))
        .filter(|(score, _)| *score > threshold)
        .collect();
    ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.truncate(queries);

    Ok(ranked
        .into_iter()
        .map(|(score, flat_index)| {
            let query = flat_index / classes;
            let class_id = flat_index % classes;
            // Only retained queries need a reading-order score. Each still votes
            // against every query, with the original index breaking ties.
            let mut vote = 0.0;
            for row in 0..query {
                vote += sigmoid(order.data[row * queries + query]);
            }
            for row in (query + 1)..queries {
                vote += 1.0 - sigmoid(order.data[query * queries + row]);
            }
            let offset = query * 4;
            let (cx, cy, width, height) = (
                boxes.data[offset],
                boxes.data[offset + 1],
                boxes.data[offset + 2],
                boxes.data[offset + 3],
            );
            DetBox {
                label: LABEL_MAP[class_id],
                coord: [
                    (cx - width * 0.5) * orig_w,
                    (cy - height * 0.5) * orig_h,
                    (cx + width * 0.5) * orig_w,
                    (cy + height * 0.5) * orig_h,
                ],
                order: (vote, query),
                score,
            }
        })
        .collect())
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

pub(super) fn validate(session: &Session) -> Result<()> {
    for name in RAW_DYNAMIC_OUTPUTS {
        if !session.outputs().iter().any(|o| o.name() == name) {
            return Err(anyhow!("expected raw_dynamic_v1 layout output {name}"));
        }
    }
    Ok(())
}

/// Return regions in reading order. The pipeline crops each region on demand.
pub fn detect(session: &mut Session, image: &RgbImg, threshold: f32) -> Result<LayoutResult> {
    let t0 = std::time::Instant::now();
    let mut regions = Vec::new();
    for &size in input_sizes(image) {
        regions = detect_at_size(session, image, threshold, size)?;
        if !regions.is_empty() {
            break;
        }
    }
    Ok(LayoutResult {
        regions,
        layout_s: t0.elapsed().as_secs_f64(),
    })
}

fn detect_at_size(
    session: &mut Session,
    image: &RgbImg,
    threshold: f32,
    (target_h, target_w): (usize, usize),
) -> Result<Vec<Region>> {
    let orig_h = image.h as f32;
    let orig_w = image.w as f32;
    let resized = imgops::resize(
        image,
        target_w as u32,
        target_h as u32,
        FilterType::Bilinear,
    )?;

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

    let image_t = Tensor::from_array((vec![1i64, 3, target_h as i64, target_w as i64], blob))?;
    let mut options = RunOptions::new()?;
    // Release layout scratch space before encoding large pages. Keep it hot for small snips.
    if cfg!(target_os = "linux") && image.w.saturating_mul(image.h) >= 512 * 1024 {
        options.set("memory.enable_memory_arena_shrinkage", "cpu:0")?;
    }
    let outputs = session.run_with_options(ort::inputs! { "image" => image_t }, &options)?;
    let mut boxes = {
        let (logits_shape, logits) = outputs["logits"].try_extract_tensor::<f32>()?;
        let (boxes_shape, raw_boxes) = outputs["pred_boxes"].try_extract_tensor::<f32>()?;
        let (order_shape, order_logits) = outputs["order_logits"].try_extract_tensor::<f32>()?;
        raw_dynamic_boxes(
            TensorView {
                shape: logits_shape,
                data: logits,
            },
            TensorView {
                shape: boxes_shape,
                data: raw_boxes,
            },
            TensorView {
                shape: order_shape,
                data: order_logits,
            },
            (orig_h, orig_w),
            threshold,
        )?
    };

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

    Ok(boxes
        .into_iter()
        .map(|b| Region {
            label: b.label,
            coord: b.coord,
            score: b.score,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_queries_still_vote_on_reading_order() {
        let mut logits = [[0.0; LABEL_MAP.len()]; 3];
        logits[0][5] = 1.0;
        logits[2][22] = 1.0;
        let boxes = raw_dynamic_boxes(
            TensorView {
                shape: &[1, 3, LABEL_MAP.len() as i64],
                data: logits.as_flattened(),
            },
            TensorView {
                shape: &[1, 3, 4],
                data: &[0.0; 12],
            },
            TensorView {
                shape: &[1, 3, 3],
                data: &[0.0, -2.0, 0.0, 0.0, 0.0, -2.0, 0.0, 0.0, 0.0],
            },
            (100.0, 100.0),
            0.5,
        )
        .unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0].label, "display_formula");
        assert_eq!(boxes[1].label, "text");
        assert!(boxes[0].order.0 > boxes[1].order.0);
    }

    #[test]
    fn only_wide_dynamic_inputs_retry_at_square_size() {
        let mut image = RgbImg {
            w: 783,
            h: 196,
            data: vec![],
        };
        assert_eq!(input_sizes(&image), &[(800, 800)]);
        image.h -= 1;
        assert_eq!(input_sizes(&image), &[(320, 1280), (800, 800)]);
        image.w = 4 * image.h;
        assert_eq!(input_sizes(&image), &[(320, 1280), (800, 800)]);
    }
}
