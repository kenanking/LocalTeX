//! PP-DocLayoutV4: fixed 800×800 input, quadrilaterals and D²RO ordering.

use super::*;

fn connected_components(n: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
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

fn find_cycle(n: usize, edges: &[(usize, usize)]) -> Option<Vec<usize>> {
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
fn reading_order(roor: &[f32], rel: &[f32], n: usize) -> Vec<usize> {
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
        let Some(cycle) = find_cycle(n, &pairs) else {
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
    let components = connected_components(n, &edges);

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

#[allow(clippy::too_many_arguments)]
fn boxes(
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
    let ranks = reading_order(&local_roor, &local_rel, m);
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

pub(super) fn detect(session: &mut Session, image: &RgbImg, threshold: f32) -> Result<Vec<Region>> {
    const SIZE: usize = 800;
    let orig_h = image.h as f32;
    let orig_w = image.w as f32;
    let image_t = image_tensor(image, SIZE, SIZE, FilterType::CatmullRom)?;
    let im_shape = Tensor::from_array((vec![1i64, 2], vec![SIZE as f32, SIZE as f32]))?;
    let scale_factor = Tensor::from_array((
        vec![1i64, 2],
        vec![SIZE as f32 / orig_h, SIZE as f32 / orig_w],
    ))?;
    let options = run_options(image)?;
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
    let boxes = boxes(
        rows_shape, rows, qi_shape, qi, rel_shape, rel, roor_shape, roor, threshold,
    )?;
    Ok(finish_boxes(boxes, orig_h, orig_w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn d2ro_reading_order_matches_paddlex_case() {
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
        assert_eq!(reading_order(&roor, &rel, 5), vec![1, 4, 0, 3, 2]);
    }
}
