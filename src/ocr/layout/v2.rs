//! PP-DocLayoutV2: dynamic buckets, raw boxes and pairwise ordering.

use super::*;

pub(super) fn detect(session: &mut Session, image: &RgbImg, threshold: f32) -> Result<Vec<Region>> {
    for &size in input_sizes(image) {
        let regions = detect_at_size(session, image, threshold, size)?;
        if !regions.is_empty() {
            return Ok(regions);
        }
    }
    Ok(Vec::new())
}

fn input_sizes(image: &RgbImg) -> &'static [(usize, usize)] {
    if image.w as f32 / image.h.max(1) as f32 >= 4.0 {
        // Wide inputs favor formulas but can miss entire paragraphs near the 4:1 boundary.
        &[(320, 1280), (800, 800)]
    } else {
        &[(800, 800)]
    }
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

fn detect_at_size(
    session: &mut Session,
    image: &RgbImg,
    threshold: f32,
    (target_h, target_w): (usize, usize),
) -> Result<Vec<Region>> {
    let orig_h = image.h as f32;
    let orig_w = image.w as f32;
    let image_t = image_tensor(image, target_h, target_w, FilterType::Bilinear)?;
    let options = run_options(image)?;
    let outputs = session.run_with_options(ort::inputs! { "image" => image_t }, &options)?;
    let boxes = {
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

    Ok(finish_boxes(boxes, orig_h, orig_w))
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
