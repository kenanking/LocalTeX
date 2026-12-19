//! PP-DocLayoutV2/V4 layout detection: preprocess, postprocess, overlap
//! filtering, and reading-order sort. V2 is a faithful port of
//! openocr/tools/infer_doc_onnx.py (LayoutDetectorONNX) and
//! openocr/tools/utils/opendoc_onnx_utils/utils.py (filter_overlap_boxes).
//! V4 decodes its quadrilateral output and D²RO reading order.

use anyhow::{Result, anyhow};
use fast_image_resize::FilterType;
use ort::session::{RunOptions, Session};
use ort::value::Tensor;

use super::imgops::{self, RgbImg};

const RAW_DYNAMIC_OUTPUTS: [&str; 3] = ["logits", "pred_boxes", "order_logits"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutContract {
    RawDynamic,
    V4,
}

impl LayoutContract {
    pub fn label(self) -> &'static str {
        match self {
            Self::RawDynamic => "dynamic auto",
            Self::V4 => "V4 quad/D²RO",
        }
    }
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

fn v4_connected_components(n: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for &(a, b) in edges {
        let ra = find(&mut parent, a);
        let rb = find(&mut parent, b);
        if ra != rb {
            parent[ra] = rb;
        }
    }
    // Preserve Python dict insertion order: PaddleX fills the component map
    // over nodes 0..n and component ties depend on that order.
    let mut map: Vec<(usize, Vec<usize>)> = Vec::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        if let Some((_, comp)) = map.iter_mut().find(|(r, _)| *r == root) {
            comp.push(i);
        } else {
            map.push((root, vec![i]));
        }
    }
    map.into_iter().map(|(_, comp)| comp).collect()
}

fn v4_find_cycle(n: usize, edges: &[(usize, usize)]) -> Option<Vec<usize>> {
    let mut graph = vec![Vec::new(); n];
    for &(i, j) in edges {
        graph[i].push(j);
    }
    fn dfs(
        v: usize,
        graph: &[Vec<usize>],
        visited: &mut [bool],
        stack: &mut [bool],
        path: &mut Vec<usize>,
    ) -> Option<Vec<usize>> {
        visited[v] = true;
        stack[v] = true;
        path.push(v);
        for &to in &graph[v] {
            if !visited[to] {
                if let Some(cycle) = dfs(to, graph, visited, stack, path) {
                    return Some(cycle);
                }
            } else if stack[to] {
                let start = path.iter().position(|&x| x == to).unwrap();
                return Some(path[start..].to_vec());
            }
        }
        path.pop();
        stack[v] = false;
        None
    }
    let mut visited = vec![false; n];
    let mut stack = vec![false; n];
    for node in 0..n {
        if !visited[node]
            && let Some(cycle) = dfs(node, &graph, &mut visited, &mut stack, &mut Vec::new())
            && !cycle.is_empty()
        {
            return Some(cycle);
        }
    }
    None
}

/// D²RO reading-order decode, ported from PaddleX 3.8
/// `layout_analysis/utils.py`. `roor` and `rel` are the submatrices for the
/// unique queries, sorted by query index. Returns each query's 0-based rank.
fn v4_reading_order(roor: &[f32], rel: &[f32], n: usize) -> Vec<usize> {
    if n == 0 {
        return Vec::new();
    }
    let mut edges_conf: Vec<(usize, usize, f32)> = Vec::new();
    for i in 0..n {
        for j in 0..n {
            if i != j && roor[i * n + j] > 0.0 {
                edges_conf.push((i, j, roor[i * n + j]));
            }
        }
    }
    // Greedily remove the weakest edge of the first cycle found.
    loop {
        let pairs: Vec<(usize, usize)> = edges_conf.iter().map(|&(i, j, _)| (i, j)).collect();
        let Some(cycle) = v4_find_cycle(n, &pairs) else {
            break;
        };
        let cycle_pairs: Vec<(usize, usize)> = cycle
            .iter()
            .enumerate()
            .map(|(idx, &v)| (v, cycle[(idx + 1) % cycle.len()]))
            .collect();
        let mut min: Option<(usize, f32)> = None;
        for (idx, &(i, j)) in cycle_pairs.iter().enumerate() {
            if let Some(&(_, _, conf)) = edges_conf.iter().find(|&&(a, b, _)| a == i && b == j)
                && min.is_none_or(|(_, c)| conf < c)
            {
                min = Some((idx, conf));
            }
        }
        if let Some((idx, _)) = min {
            let (i, j) = cycle_pairs[idx];
            edges_conf.retain(|&(a, b, _)| !(a == i && b == j));
        } else {
            break;
        }
    }
    let edges: Vec<(usize, usize)> = edges_conf.iter().map(|&(i, j, _)| (i, j)).collect();
    let components = v4_connected_components(n, &edges);

    let mut rel_scores = vec![0.0f32; n * n];
    for i in 0..n {
        for j in 0..n {
            rel_scores[i * n + j] = if i == j { 0.0 } else { sigmoid(rel[i * n + j]) };
        }
    }
    let mut node_votes = vec![0.0f32; n];
    for (j, vote) in node_votes.iter_mut().enumerate() {
        *vote = (0..n).map(|i| rel_scores[i * n + j]).sum();
    }

    let mut comp_seqs: Vec<Vec<usize>> = Vec::new();
    for comp in &components {
        if comp.len() == 1 {
            comp_seqs.push(comp.clone());
            continue;
        }
        let m = comp.len();
        // Components are collected in ascending node order by the helper above;
        // this mirrors PaddleX's `sorted(comp)` localization.
        let new2old = comp;
        let mapped_edges: Vec<(usize, usize)> = edges
            .iter()
            .filter_map(|&(u, v)| {
                let a = new2old.iter().position(|&x| x == u)?;
                let b = new2old.iter().position(|&x| x == v)?;
                Some((a, b))
            })
            .collect();
        let mut local_rel = vec![0.0f32; m * m];
        for a in 0..m {
            for b in 0..m {
                local_rel[a * m + b] = rel_scores[new2old[a] * n + new2old[b]];
            }
        }
        let mut in_degree = vec![0usize; m];
        let mut graph = vec![Vec::new(); m];
        for &(a, b) in &mapped_edges {
            graph[a].push(b);
            in_degree[b] += 1;
        }
        let mut candidates: Vec<usize> = (0..m).filter(|&a| in_degree[a] == 0).collect();
        let mut result = Vec::with_capacity(m);
        while !candidates.is_empty() {
            let best = if candidates.len() == 1 {
                candidates[0]
            } else {
                let mut best = candidates[0];
                let mut best_score = f32::NEG_INFINITY;
                for &c in &candidates {
                    let score: f32 = candidates
                        .iter()
                        .filter(|&&o| o != c)
                        .map(|&o| local_rel[c * m + o])
                        .sum();
                    if score > best_score || (score == best_score && c < best) {
                        best_score = score;
                        best = c;
                    }
                }
                best
            };
            candidates.retain(|&c| c != best);
            result.push(best);
            for &to in &graph[best] {
                in_degree[to] -= 1;
                if in_degree[to] == 0 {
                    candidates.push(to);
                }
            }
        }
        comp_seqs.push(result.iter().map(|&i| new2old[i]).collect());
    }
    let mut order = Vec::with_capacity(n);
    let mut comp_avg: Vec<(f32, usize)> = components
        .iter()
        .enumerate()
        .map(|(ci, comp)| {
            (
                comp.iter().map(|&x| node_votes[x]).sum::<f32>() / comp.len() as f32,
                ci,
            )
        })
        .collect();
    comp_avg.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, ci) in comp_avg {
        order.extend(comp_seqs[ci].iter().copied());
    }
    let mut pos = vec![0usize; n];
    for (rank, &node) in order.iter().enumerate() {
        pos[node] = rank;
    }
    pos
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

#[allow(clippy::too_many_arguments)]
fn v4_boxes(
    rows_shape: &[i64],
    rows: &[f32],
    qi_shape: &[i64],
    qi: &[i64],
    rel_shape: &[i64],
    rel: &[f32],
    roor_shape: &[i64],
    roor: &[f32],
    threshold: f32,
) -> Result<Vec<DetBox>> {
    if rows_shape.len() != 2 || rows_shape[1] != 10 {
        return Err(anyhow!("unexpected V4 row shape {rows_shape:?}"));
    }
    let n = rows_shape[0] as usize;
    let queries = qi_shape.get(1).copied().unwrap_or(0) as usize;
    if qi_shape.len() != 2
        || qi_shape[0] != 1
        || queries != n
        || rel_shape != [1, queries as i64, queries as i64]
        || roor_shape != rel_shape
    {
        return Err(anyhow!(
            "inconsistent V4 shapes rows={rows_shape:?} qi={qi_shape:?} rel={rel_shape:?} roor={roor_shape:?}"
        ));
    }
    let mut query_set: Vec<usize> = Vec::new();
    for row in 0..n {
        if rows[row * 10 + 1] > threshold {
            query_set.push(qi[row] as usize);
        }
    }
    query_set.sort_unstable();
    query_set.dedup();
    let m = query_set.len();
    let mut local_roor = vec![0.0f32; m * m];
    let mut local_rel = vec![0.0f32; m * m];
    for (a, &qa) in query_set.iter().enumerate() {
        for (b, &qb) in query_set.iter().enumerate() {
            local_roor[a * m + b] = roor[qa * queries + qb];
            local_rel[a * m + b] = rel[qa * queries + qb];
        }
    }
    let ranks = v4_reading_order(&local_roor, &local_rel, m);
    let mut rank_by_query = vec![0usize; queries];
    for (a, &query) in query_set.iter().enumerate() {
        rank_by_query[query] = ranks[a];
    }

    let mut out = Vec::new();
    for row in 0..n {
        let r = &rows[row * 10..(row + 1) * 10];
        let score = r[1];
        if score <= threshold {
            continue;
        }
        let class_id = r[0] as i64;
        let label = LABEL_MAP
            .get(class_id as usize)
            .copied()
            .ok_or_else(|| anyhow!("unknown V4 label class {class_id}"))?;
        let xs = [r[2], r[4], r[6], r[8]];
        let ys = [r[3], r[5], r[7], r[9]];
        let x1 = xs.iter().copied().fold(f32::INFINITY, f32::min);
        let y1 = ys.iter().copied().fold(f32::INFINITY, f32::min);
        let x2 = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let y2 = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let q = qi[row] as usize;
        out.push(DetBox {
            label,
            score,
            coord: [x1, y1, x2, y2],
            order: (rank_by_query[q] as f32, row),
        });
    }
    Ok(out)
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

pub(super) fn validate(session: &Session) -> Result<LayoutContract> {
    let has = |name: &str| session.outputs().iter().any(|o| o.name() == name);
    if RAW_DYNAMIC_OUTPUTS.iter().all(|&name| has(name)) {
        Ok(LayoutContract::RawDynamic)
    } else if has("fetch_name_3") && has("fetch_name_4") {
        Ok(LayoutContract::V4)
    } else {
        Err(anyhow!(
            "expected raw_dynamic_v1 or v4_quad_d2ro_v1 layout outputs"
        ))
    }
}

/// Return regions in reading order. The pipeline crops each region on demand.
pub fn detect(
    session: &mut Session,
    image: &RgbImg,
    threshold: f32,
    contract: LayoutContract,
) -> Result<LayoutResult> {
    let t0 = std::time::Instant::now();
    let mut regions = Vec::new();
    match contract {
        LayoutContract::RawDynamic => {
            for &size in input_sizes(image) {
                regions = detect_at_size(session, image, threshold, size)?;
                if !regions.is_empty() {
                    break;
                }
            }
        }
        LayoutContract::V4 => regions = detect_v4(session, image, threshold)?,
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

fn detect_v4(session: &mut Session, image: &RgbImg, threshold: f32) -> Result<Vec<Region>> {
    const SIZE: usize = 800;
    let orig_h = image.h as f32;
    let orig_w = image.w as f32;
    let resized = imgops::resize(image, SIZE as u32, SIZE as u32, FilterType::CatmullRom)?;

    // NCHW f32, /255 only. Official V4 stretches to 800x800; do not use the
    // V2 wide bucket or a letterbox here.
    let plane = SIZE * SIZE;
    let mut blob = vec![0f32; 3 * plane];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let o = (y * SIZE + x) * 3;
            let i = y * SIZE + x;
            blob[i] = resized.data[o] as f32 / 255.0;
            blob[plane + i] = resized.data[o + 1] as f32 / 255.0;
            blob[2 * plane + i] = resized.data[o + 2] as f32 / 255.0;
        }
    }

    let image_t = Tensor::from_array((vec![1i64, 3, SIZE as i64, SIZE as i64], blob))?;
    let im_shape = Tensor::from_array((vec![1i64, 2], vec![SIZE as f32, SIZE as f32]))?;
    let scale_factor = Tensor::from_array((
        vec![1i64, 2],
        vec![SIZE as f32 / orig_h, SIZE as f32 / orig_w],
    ))?;
    let mut options = RunOptions::new()?;
    if cfg!(target_os = "linux") && image.w.saturating_mul(image.h) >= 512 * 1024 {
        options.set("memory.enable_memory_arena_shrinkage", "cpu:0")?;
    }
    let outputs = session.run_with_options(
        ort::inputs! {
            "im_shape" => im_shape,
            "image" => image_t,
            "scale_factor" => scale_factor
        },
        &options,
    )?;
    let (rows_shape, rows) = outputs["fetch_name_0"].try_extract_tensor::<f32>()?;
    let (qi_shape, qi) = outputs["fetch_name_2"].try_extract_tensor::<i64>()?;
    let (rel_shape, rel) = outputs["fetch_name_3"].try_extract_tensor::<f32>()?;
    let (roor_shape, roor) = outputs["fetch_name_4"].try_extract_tensor::<f32>()?;
    let boxes = v4_boxes(
        rows_shape, rows, qi_shape, qi, rel_shape, rel, roor_shape, roor, threshold,
    )?;
    Ok(finish_boxes(boxes, orig_h, orig_w))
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

    #[test]
    fn v4_d2ro_reading_order_matches_paddlex_case() {
        // Matrices and expected ranks produced by PaddleX 3.8.0
        // layout_analysis/utils.py::_get_order_single_image. The graph has
        // cycles and multiple components.
        let roor = [
            0.0, 0.2, 0.8, 1.4, -0.5, -0.5, 0.0, 0.8, 0.2, 0.2, 1.4, 1.4, 0.0, 0.2, 0.2, 0.2, 1.4,
            -0.5, 0.0, 0.2, -0.5, 0.8, -0.5, 0.8, 0.0,
        ];
        let rel = [
            0.0,
            0.37899807,
            1.6806265,
            -0.44956565,
            1.1524354,
            -0.37899807,
            0.0,
            -0.29226047,
            0.9125039,
            0.30763864,
            -1.6806265,
            0.29226047,
            0.0,
            1.856375,
            -1.4634036,
            0.44956565,
            -0.9125039,
            -1.856375,
            0.0,
            -0.53792137,
            -1.1524354,
            -0.30763864,
            1.4634036,
            0.53792137,
            0.0,
        ];
        assert_eq!(v4_reading_order(&roor, &rel, 5), vec![1, 4, 0, 3, 2]);
    }
}
