//! UniRec-0.1B encoder/decoder inference: image processor, tokenizer,
//! encoder run, and bounded candidate search with KV cache fed by
//! reference (zero per-token copies of cross/past tensors).

mod inline;
mod operator;

use operator::Proposal;
use std::borrow::Cow;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use fast_image_resize::FilterType;
use ort::session::{IoBinding, OutputSelector, RunOptions, Session, SessionInputValue};
use ort::value::{DynValue, Tensor};

use super::imgops::{self, RgbImg};
use super::text::clean_special_tokens;

type KvCache = Vec<(DynValue, DynValue)>;

const BOS: i64 = 0;
const EOS: i64 = 2;
const PAD: i64 = 1;
pub(super) const MAX_LEN: usize = 2048;
pub(super) const RETRY_LEN: usize = 512;
const SHORT_LEN: usize = 128;

// ---------------------------------------------------------------------------
// Tokenizer (decode-only; mirrors SimpleTokenizer + clean_special_tokens)

pub struct Tokenizer {
    /// None = id absent from the mapping (decodes as `<unk_{id}>`).
    id_to_token: Vec<Option<String>>,
    name_tokens: Vec<usize>,
}

impl Tokenizer {
    pub fn load(path: &Path) -> Result<Self> {
        #[derive(serde::Deserialize)]
        struct Mapping {
            vocab_size: usize,
            id_to_token: std::collections::HashMap<usize, String>,
        }

        let raw = std::fs::read(path)
            .with_context(|| format!("read tokenizer mapping {}", path.display()))?;
        let mapping: Mapping = serde_json::from_slice(&raw)?;
        let mut id_to_token = vec![None; mapping.vocab_size];
        for (id, token) in mapping.id_to_token {
            let slot = id_to_token
                .get_mut(id)
                .with_context(|| format!("token id {id} outside vocabulary"))?;
            *slot = Some(token);
        }
        let name_tokens = id_to_token
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                matches!(
                    s.as_deref(),
                    Some(r"\operatorname{" | r"\mathrm{" | r"\text{" | r"\textrm{")
                )
                .then_some(i)
            })
            .collect();
        Ok(Self {
            id_to_token,
            name_tokens,
        })
    }

    pub fn decode(&self, ids: &[i64]) -> String {
        let mut text = String::new();
        for &id in ids {
            match self.id_to_token.get(id as usize).and_then(|t| t.as_ref()) {
                Some(tok) => text.push_str(tok),
                None => text.push_str(&format!("<unk_{}>", id)),
            }
        }
        text
    }

    fn repeated_suffix(&self, ids: &[i64]) -> Option<usize> {
        let display = || {
            clean_special_tokens(&self.decode(ids))
                .trim_start()
                .starts_with(r"\[")
        };
        let tail = ids.last_chunk::<48>()?;
        if tail[2..] == tail[..tail.len() - 2] {
            // A TeX space can be one token or a backslash followed by a space.
            let unit = if tail[0] == tail[1] {
                &tail[..1]
            } else {
                &tail[..2]
            };
            let token = self.decode(unit);
            if token == "<|unk|>" {
                // Unknown tokens disappear on cleanup. Do not cut real repeated rows.
                let prefix = clean_special_tokens(&self.decode(&ids[..ids.len() - tail.len()]));
                return (prefix.trim_start().starts_with("<table") && !prefix.contains("</table>"))
                    .then_some(tail.len());
            }
            if matches!(
                token.as_str(),
                r"\!" | r"\," | r"\;" | r"\:" | r"\quad" | r"\qquad" | r"\ " | r"\Ġ"
            ) {
                return display().then_some(tail.len());
            }
        }
        // Keep long numbers and repeated matrix cells. For other math require
        // at least 16 identical periods and at least 192 tokens.
        if ids.len() < 192 || !ids.len().is_multiple_of(32) {
            return None;
        }
        let tail = (1..=24).find_map(|p| {
            let len = (16 * p).max(192);
            let mut start = ids.len().checked_sub(len)?;
            if ids[start + p..] != ids[start..ids.len() - p] {
                return None;
            }
            // Checks are 32 tokens apart. Remove whole copies left before the window.
            while start >= p && ids[start - p..start] == ids[start..start + p] {
                start -= p;
            }
            Some(&ids[start..])
        })?;
        let s = self.decode(tail);
        (s.contains(['\\', '=', ':', '_', '^', '{', '|'])
            && !s.contains('&')
            && !s.contains(r"\\")
            && display())
        .then_some(tail.len())
    }
}

// ---------------------------------------------------------------------------
// Image processor (SimpleImageProcessor): max-side downscale, 64-alignment,
// bicubic resize, /255, (x-0.5)/0.5.

fn calculate_target_size(w: u32, h: u32) -> (u32, u32) {
    let max_w = 960.0f64;
    let max_h = 1408.0f64;
    let aspect = w as f64 / h as f64;
    let (nw, nh) = if w > 960 || h > 1408 {
        if (max_w / max_h) >= aspect {
            ((max_h * aspect) as i64 as u32, 1408u32)
        } else {
            (960u32, (max_w / aspect) as i64 as u32)
        }
    } else {
        (w, h)
    };
    let fw = ((nw / 64) * 64).max(64);
    let fh = ((nh / 64) * 64).max(64);
    (fw, fh)
}

/// Returns [1,3,H,W] f32 tensor data.
fn preprocess_crop(img: &RgbImg) -> Result<(Vec<i64>, Vec<f32>)> {
    let (tw, th) = calculate_target_size(img.w, img.h);
    let resized = imgops::resize(img, tw, th, FilterType::CatmullRom)?;
    let (w, h) = (resized.w as usize, resized.h as usize);
    let mut blob = vec![0f32; 3 * w * h];
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 3;
            blob[y * w + x] = resized.data[o] as f32 / 127.5 - 1.0;
            blob[w * h + y * w + x] = resized.data[o + 1] as f32 / 127.5 - 1.0;
            blob[2 * w * h + y * w + x] = resized.data[o + 2] as f32 / 127.5 - 1.0;
        }
    }
    Ok((vec![1, 3, th as i64, tw as i64], blob))
}

// ---------------------------------------------------------------------------
// Encoder + decoder

pub struct UniRec {
    encoder: Session,
    decoder: Session,
    tokenizer: Tokenizer,
    pub num_layers: usize,
    pub num_heads: usize,
    pub head_dim: usize,
    layer_names: Vec<LayerNames>,
}

struct LayerNames {
    cross_kt: String,
    cross_v: String,
    past_key: String,
    past_value: String,
    present_key: String,
    present_value: String,
}

struct EncodedImage {
    /// Per-layer cross-K: kt[l] is [1,6,128,seq] (transposed).
    pub cross_kt: Vec<DynValue>,
    /// Per-layer cross-V: v[l] is [1,6,seq,128].
    pub cross_v: Vec<DynValue>,
}

struct Fork<'a> {
    image: &'a EncodedImage,
    past: &'a KvCache,
    pos: usize,
    limit: usize,
    calls: usize,
    seconds: f64,
}

struct KvBuffers {
    capacity: usize,
    binding: IoBinding,
}

struct DecodeStep {
    next: i64,
    past: KvCache,
    seconds: f64,
    probability: f32,
    alternate: Option<(i64, f32)>,
    names: Vec<Proposal>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DecodeMode {
    Plain,
    Inline,
    TableProbe,
    Short,
    Retry,
}

#[derive(PartialEq, Eq)]
pub(super) enum DecodeEnd {
    Eos,
    Limit,
    Repeated,
    Matrix,
}

pub(super) struct RecognizeOut {
    pub text: String,
    pub end: DecodeEnd,
    pub encode_s: f64,
    pub decode_s: f64,
    pub decode_steps: usize,
    /// Sum of probabilities over selected tokens (BOS/EOS excluded).
    pub p_sum: f32,
    pub p_n: usize,
}

impl UniRec {
    pub fn new(encoder: Session, decoder: Session, tokenizer: Tokenizer) -> Result<Self> {
        // Ship decoder: GQA + per-layer cross_kt_l / cross_v_l.
        if !decoder.inputs().iter().any(|i| i.name() == "cross_kt_0") {
            return Err(anyhow!(
                "decoder is not the GQA ship; expected input cross_kt_0"
            ));
        }
        if !decoder.inputs().iter().any(|i| i.name() == "seqlens_k") {
            return Err(anyhow!(
                "decoder is not the GQA ship; expected input seqlens_k"
            ));
        }
        let mut num_layers = 0usize;
        let mut num_heads = 0usize;
        let mut head_dim = 0usize;
        for inp in decoder.inputs() {
            if let Some(rest) = inp.name().strip_prefix("past_key_") {
                if let Ok(idx) = rest.parse::<usize>() {
                    num_layers = num_layers.max(idx + 1);
                }
                if let ort::value::ValueType::Tensor { shape, .. } = inp.dtype() {
                    // past_key: [batch, heads, past, dim]
                    if shape.len() == 4 && shape[1] > 0 {
                        num_heads = shape[1] as usize;
                    }
                }
            }
        }
        // past_key's head-dim axis is symbolic ("key_head_dim"); read the
        // static head dim from cross_kt_0 [batch, heads, 128, enc_seq].
        if let Some(inp) = decoder.inputs().iter().find(|i| i.name() == "cross_kt_0")
            && let ort::value::ValueType::Tensor { shape, .. } = inp.dtype()
            && shape.len() == 4
            && shape[2] > 0
        {
            head_dim = shape[2] as usize;
        }
        if num_layers == 0 {
            return Err(anyhow!("decoder exposes no past_key_* inputs"));
        }
        // Defensive: verify required I/O names exist.
        let has = |name: &str, inputs: bool| {
            if inputs {
                decoder.inputs().iter().any(|i| i.name() == name)
            } else {
                decoder.outputs().iter().any(|o| o.name() == name)
            }
        };
        for name in ["input_ids", "position_ids"] {
            if !has(name, true) {
                return Err(anyhow!("decoder missing input {}", name));
            }
        }
        for i in 0..num_layers {
            for name in [format!("cross_kt_{}", i), format!("cross_v_{}", i)] {
                if !has(&name, true) {
                    return Err(anyhow!("decoder missing input {}", name));
                }
            }
        }
        for i in 0..num_layers {
            for name in [format!("past_key_{}", i), format!("past_value_{}", i)] {
                if !has(&name, true) {
                    return Err(anyhow!("decoder missing input {}", name));
                }
            }
            for name in [format!("present_key_{}", i), format!("present_value_{}", i)] {
                if !has(&name, false) {
                    return Err(anyhow!("decoder missing output {}", name));
                }
            }
        }
        if !has("logits", false) {
            return Err(anyhow!("decoder missing logits output"));
        }
        for name in ["seqlens_k", "total_seq_len"] {
            if !has(name, true) {
                return Err(anyhow!("GQA decoder missing input {}", name));
            }
        }
        let layer_names = (0..num_layers)
            .map(|i| LayerNames {
                cross_kt: format!("cross_kt_{i}"),
                cross_v: format!("cross_v_{i}"),
                past_key: format!("past_key_{i}"),
                past_value: format!("past_value_{i}"),
                present_key: format!("present_key_{i}"),
                present_value: format!("present_value_{i}"),
            })
            .collect();
        Ok(Self {
            encoder,
            decoder,
            tokenizer,
            num_layers,
            num_heads,
            head_dim,
            layer_names,
        })
    }

    fn encode(&mut self, img: &RgbImg) -> Result<(EncodedImage, f64)> {
        let t0 = std::time::Instant::now();
        let (shape, blob) = preprocess_crop(img)?;
        let mut selector = OutputSelector::no_default().with("cross_k").with("cross_v");
        let mut options = RunOptions::new()?;
        if cfg!(target_os = "linux") {
            // UniRec downsamples each aligned axis by 32. Allocate the two
            // live outputs separately so they don't pin encoder scratch space.
            let seq = (shape[2] as usize / 32) * (shape[3] as usize / 32);
            let dims = [self.num_layers, 1, self.num_heads, seq, self.head_dim];
            let cpu = ort::memory::Allocator::default();
            for name in ["cross_k", "cross_v"] {
                selector = selector.preallocate(name, Tensor::<f32>::new(&cpu, dims)?);
            }
            options.set("memory.enable_memory_arena_shrinkage", "cpu:0")?;
        }
        let options = options.with_outputs(selector);
        let pixel_values = Tensor::from_array((shape, blob))?;
        let mut outputs = self
            .encoder
            .run_with_options(ort::inputs! { "pixel_values" => pixel_values }, &options)?;
        let cross_k = outputs
            .remove("cross_k")
            .ok_or_else(|| anyhow!("encoder missing cross_k output"))?;
        let cross_v = outputs
            .remove("cross_v")
            .ok_or_else(|| anyhow!("encoder missing cross_v output"))?;
        // One-time per block: split [6,1,6,seq,128] into per-layer
        // tensors; K additionally transposed to [1,6,128,seq].
        let (k_shape, k_data) = cross_k.try_extract_tensor::<f32>()?;
        let (v_shape, v_data) = cross_v.try_extract_tensor::<f32>()?;
        if k_shape.len() != 5 || v_shape.len() != 5 {
            return Err(anyhow!(
                "unexpected cross shape {:?} / {:?}",
                k_shape,
                v_shape
            ));
        }
        let layers = k_shape[0] as usize;
        let heads = k_shape[2] as usize;
        let seq = k_shape[3] as usize;
        let dim = k_shape[4] as usize;
        if layers != self.num_layers || heads != self.num_heads || dim != self.head_dim {
            return Err(anyhow!(
                "cross shape {:?} mismatches decoder config L{} H{} D{}",
                k_shape,
                self.num_layers,
                self.num_heads,
                self.head_dim
            ));
        }
        let mut kt = Vec::with_capacity(layers);
        let mut vv = Vec::with_capacity(layers);
        for l in 0..layers {
            // kt[l][0][h][d][s] = cross_k[l][0][h][s][d]
            let mut buf = vec![0f32; heads * dim * seq];
            for h in 0..heads {
                for s in 0..seq {
                    let src_base = (((l * heads + h) * seq) + s) * dim;
                    let dst_base = (h * dim) * seq + s;
                    for d in 0..dim {
                        buf[dst_base + d * seq] = k_data[src_base + d];
                    }
                }
            }
            kt.push(
                Tensor::from_array((vec![1i64, heads as i64, dim as i64, seq as i64], buf))?.into(),
            );
            // v[l] is a contiguous layer slice: [1,6,seq,128]
            let start = l * heads * seq * dim;
            let slice = v_data[start..start + heads * seq * dim].to_vec();
            vv.push(
                Tensor::from_array((vec![1i64, heads as i64, seq as i64, dim as i64], slice))?
                    .into(),
            );
        }
        let enc = EncodedImage {
            cross_kt: kt,
            cross_v: vv,
        };
        Ok((enc, t0.elapsed().as_secs_f64()))
    }

    fn empty_cache(&self) -> Result<KvCache> {
        let shape = [1, self.num_heads, 0, self.head_dim];
        let empty = || Tensor::from_array((shape, Vec::<f32>::new())).map(Tensor::into_dyn);
        (0..self.num_layers)
            .map(|_| Ok((empty()?, empty()?)))
            .collect()
    }

    fn kv_buffers(&self, enc: &EncodedImage, past: &KvCache, len: usize) -> Result<KvBuffers> {
        let capacity = (len + 1).next_power_of_two();
        let live = len * self.head_dim;
        let mut binding = self.decoder.create_binding()?;
        let cpu = ort::memory::Allocator::default();
        binding.bind_output_to_device("logits", cpu.memory_info())?;
        for (i, names) in self.layer_names.iter().enumerate() {
            binding.bind_input(&names.cross_kt, &enc.cross_kt[i])?;
            binding.bind_input(&names.cross_v, &enc.cross_v[i])?;
            for (input, output, tensor) in [
                (&names.past_key, &names.present_key, &past[i].0),
                (&names.past_value, &names.present_value, &past[i].1),
            ] {
                // Keep each head's live prefix. GQA appends to the same tensor
                // when its past and present point to the same storage.
                let shape = [1, self.num_heads, capacity, self.head_dim];
                let mut cache = Tensor::<f32>::new(&cpu, shape)?;
                let (_, src) = tensor.try_extract_tensor::<f32>()?;
                let (_, dst) = cache.extract_tensor_mut();
                for (from, to) in src
                    .chunks_exact(src.len() / self.num_heads)
                    .zip(dst.chunks_exact_mut(capacity * self.head_dim))
                {
                    to[..live].copy_from_slice(&from[..live]);
                    to[live..].fill(0.0);
                }
                binding.bind_input(input, &cache)?;
                binding.bind_output(output, cache)?;
            }
        }
        Ok(KvBuffers { capacity, binding })
    }

    fn decode_step(
        &mut self,
        token: i64,
        past_len: usize,
        enc: &EncodedImage,
        past: &[(DynValue, DynValue)],
        buffers: Option<&mut KvBuffers>,
    ) -> Result<DecodeStep> {
        let input_ids = Tensor::from_array(([1, 1], vec![token]))?;
        let position_ids = Tensor::from_array(([1, 1], vec![PAD + 1 + past_len as i64]))?;

        let seqlens_k = Tensor::from_array(([1], vec![past_len as i32]))?;
        let total_seq_len = Tensor::from_array(([1], vec![past_len as i32 + 1]))?;
        let t0 = std::time::Instant::now();
        let mut outputs = if let Some(b) = buffers {
            let io = &mut b.binding;
            io.bind_input("input_ids", &input_ids)?;
            io.bind_input("position_ids", &position_ids)?;
            io.bind_input("seqlens_k", &seqlens_k)?;
            io.bind_input("total_seq_len", &total_seq_len)?;
            self.decoder.run_binding(io)?
        } else {
            let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> = ort::inputs! {
                "input_ids" => input_ids,
                "position_ids" => position_ids,
                "seqlens_k" => seqlens_k,
                "total_seq_len" => total_seq_len,
            };
            inputs.reserve(4 * self.num_layers);
            for (i, names) in self.layer_names.iter().enumerate() {
                inputs.push((Cow::Borrowed(&names.cross_kt), (&enc.cross_kt[i]).into()));
                inputs.push((Cow::Borrowed(&names.cross_v), (&enc.cross_v[i]).into()));
                inputs.push((Cow::Borrowed(&names.past_key), (&past[i].0).into()));
                inputs.push((Cow::Borrowed(&names.past_value), (&past[i].1).into()));
            }
            self.decoder.run(inputs)?
        };
        let step_s = t0.elapsed().as_secs_f64();

        let (next, p_top1, alternate, choices) = {
            let (_shape, logits) = outputs["logits"].try_extract_tensor::<f32>()?;
            let (idx, p) = softmax_top1(logits);
            let token = self
                .tokenizer
                .id_to_token
                .get(idx)
                .and_then(Option::as_deref);
            let alternate = if token == Some(r"\)") {
                let mut second = if idx == 0 { 1 } else { 0 };
                for (i, &v) in logits.iter().enumerate() {
                    if i != idx && v > logits[second] {
                        second = i;
                    }
                }
                Some((second as i64, p * (logits[second] - logits[idx]).exp()))
            } else {
                None
            };
            let mut choices = Vec::new();
            if p < 0.92 && token.is_some_and(operator::unary) {
                for &j in &self.tokenizer.name_tokens {
                    let probability = p * (logits[j] - logits[idx]).exp();
                    if probability >= 0.001 {
                        choices.push(Proposal {
                            id: j as i64,
                            probability,
                        });
                    }
                }
                choices.sort_by(|a, b| b.probability.total_cmp(&a.probability));
            }
            (idx as i64, p, alternate, choices)
        };

        let mut new_past = Vec::with_capacity(self.num_layers);
        for names in &self.layer_names {
            let pk = outputs
                .remove(&names.present_key)
                .ok_or_else(|| anyhow!("missing {}", names.present_key))?;
            let pv = outputs
                .remove(&names.present_value)
                .ok_or_else(|| anyhow!("missing {}", names.present_value))?;
            new_past.push((pk, pv));
        }
        Ok(DecodeStep {
            next,
            past: new_past,
            seconds: step_s,
            probability: p_top1,
            alternate,
            names: choices,
        })
    }

    pub(super) fn recognize(&mut self, img: &RgbImg, mode: DecodeMode) -> Result<RecognizeOut> {
        self.decode(img, mode, None)
    }

    pub(super) fn decode(
        &mut self,
        img: &RgbImg,
        mode: DecodeMode,
        mut progress: Option<&mut super::Progress>,
    ) -> Result<RecognizeOut> {
        let limit = match mode {
            DecodeMode::Short => SHORT_LEN,
            DecodeMode::Retry => RETRY_LEN,
            _ => MAX_LEN,
        };
        let (enc, encode_s) = self.encode(img)?;

        let mut past = self.empty_cache()?;
        let mut buffers: Option<KvBuffers> = None;

        let mut generated: Vec<i64> = vec![BOS];
        let mut decode_s = 0.0f64;
        let mut steps = 0usize;
        let mut p_sum = 0.0f32;
        let mut p_n = 0usize;
        let mut branch = None;
        let mut tried_name = false;
        let mut end = DecodeEnd::Limit;
        while generated.len() < limit {
            let step = generated.len() - 1;
            let current = *generated.last().unwrap();
            // Short reads stay dynamic. Only the main path can overwrite its
            // previous cache. Candidate branches must preserve their common prefix.
            if step >= SHORT_LEN && buffers.as_ref().is_none_or(|b| step >= b.capacity) {
                buffers = Some(self.kv_buffers(&enc, &past, step)?);
            }
            if step > 0
                && let Some(s) = &mut progress
            {
                s.prefix(&self.tokenizer, &generated);
            }
            let prediction = self.decode_step(current, step, &enc, &past, buffers.as_mut())?;
            let next = prediction.next;
            let p = prediction.probability;
            steps += 1;
            decode_s += prediction.seconds;
            let mut fork = Fork {
                image: &enc,
                past: &prediction.past,
                pos: step,
                limit,
                calls: 0,
                seconds: 0.,
            };
            // Limit speculative work to one name and one inline boundary per region.
            if mode != DecodeMode::Retry
                && !tried_name
                && prediction.names.len() >= 2
                && step + 40 < limit
                && prediction.names[0].probability >= p * 0.01
            {
                tried_name = true;
                let picked = self.choose_call(
                    &mut fork,
                    Proposal {
                        id: next,
                        probability: p,
                    },
                    &prediction.names,
                )?;
                if let Some(path) = picked {
                    steps += fork.calls;
                    decode_s += fork.seconds;
                    // The selected branch owns a different prefix.
                    buffers = None;
                    past = path.cache;
                    p_sum += path.sum;
                    p_n += path.ids.len();
                    if let Some(s) = &mut progress {
                        let selected = self.tokenizer.decode(&path.ids);
                        if let Some((_, call)) = selected.split_once('{')
                            && let Some((name, _)) = call.split_once('}')
                        {
                            let primary = self.tokenizer.decode(&[next]);
                            s.correct(primary.trim_start_matches('\\'), name);
                        }
                    }
                    generated.extend(path.ids);
                    continue;
                }
            }
            if mode == DecodeMode::Inline
                && branch.is_none()
                && let Some(other) = prediction.alternate
            {
                let before = clean_special_tokens(&self.tokenizer.decode(&generated));
                if let Some(start) = before.rfind(r"\(") {
                    let left = &before[start..];
                    if !left.contains(r"\)") && inline::suspicious(&left[2..]) {
                        branch = Some(self.explore(&mut fork, other, start, left)?);
                    }
                }
            }
            steps += fork.calls;
            decode_s += fork.seconds;
            past = prediction.past;
            generated.push(next);
            if next == EOS {
                end = DecodeEnd::Eos;
                break;
            }
            p_sum += p;
            p_n += 1;
            if mode == DecodeMode::TableProbe && generated.len() == 13 {
                let prefix = clean_special_tokens(&self.tokenizer.decode(&generated));
                if prefix.trim_start().starts_with(r"\[")
                    && prefix.contains(r"\begin{array}")
                    && !prefix.contains(r"\]")
                {
                    end = DecodeEnd::Matrix;
                    break;
                }
            }
            if let Some(repeated) = self.tokenizer.repeated_suffix(&generated) {
                generated.truncate(generated.len() - repeated);
                end = DecodeEnd::Repeated;
                break;
            }
        }

        let raw = self.tokenizer.decode(&generated);
        let mut text = clean_special_tokens(&raw);
        if let Some(b) = branch
            && end == DecodeEnd::Eos
        {
            let selected = b.apply(&text);
            if let Some(s) = &mut progress
                && text != selected
            {
                s.correct_inline();
            }
            text = selected;
        }
        Ok(RecognizeOut {
            text,
            end,
            encode_s,
            decode_s,
            decode_steps: steps,
            p_sum,
            p_n,
        })
    }
}

/// Numerically stable softmax of the argmax: p = 1 / Σ exp(x − max).
pub(super) fn softmax_top1(logits: &[f32]) -> (usize, f32) {
    let mut best = 0usize;
    let mut best_v = f32::NEG_INFINITY;
    for (i, &v) in logits.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best = i;
        }
    }
    if !best_v.is_finite() {
        return (best, 0.0);
    }
    let mut sum = 0.0f32;
    for &v in logits {
        sum += (v - best_v).exp();
    }
    let p = if sum > 0.0 {
        (1.0 / sum).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (best, p)
}

#[cfg(test)]
mod tests {
    use super::{Tokenizer, softmax_top1};

    #[test]
    #[ignore]
    fn kv_reuse_smoke_if_weights_exist() -> anyhow::Result<()> {
        use super::{BOS, UniRec};
        use crate::ocr::{RgbImg, SessionKind, build_session, models_dir, opendoc_dir, pipeline};

        let dir = opendoc_dir(&models_dir());
        let mut model = UniRec::new(
            build_session(
                &dir.join(pipeline::ENCODER_ONNX),
                1,
                SessionKind::UniRecEncoder,
            )?,
            build_session(
                &dir.join(pipeline::DECODER_ONNX),
                1,
                SessionKind::UniRecDecoder,
            )?,
            Tokenizer::load(&dir.join(pipeline::TOKENIZER_JSON))?,
        )?;
        let (image, _) = model.encode(&RgbImg::blank(128, 64, 255))?;
        let mut past = model.empty_cache()?;
        let mut original = model.empty_cache()?;
        let mut buffers = None;
        let mut token = BOS;
        for step in 0usize..8 {
            if step.is_power_of_two() {
                buffers = Some(model.kv_buffers(&image, &past, step)?);
            }
            let reference = model.decode_step(token, step, &image, &original, None)?;
            let actual = model.decode_step(token, step, &image, &past, buffers.as_mut())?;
            assert_eq!(reference.next, actual.next);
            assert_eq!(reference.probability, actual.probability);
            if step > 0 {
                let old = past[0].0.try_extract_tensor::<f32>()?.1;
                let new = actual.past[0].0.try_extract_tensor::<f32>()?.1;
                assert_eq!(old.as_ptr() == new.as_ptr(), !step.is_power_of_two());
            }
            token = actual.next;
            past = actual.past;
            original = reference.past;
        }
        Ok(())
    }

    #[test]
    fn periodic_math_does_not_cut_numbers_or_matrix_cells() {
        let tokenizer = Tokenizer {
            id_to_token: [r"\!", "\\", "Ġ", "0", "&", r"\\", "=", "x", r"\["]
                .into_iter()
                .map(|t| Some(t.to_string()))
                .collect(),
            name_tokens: Vec::new(),
        };
        let display = |ids: &[i64]| {
            let mut prefix = vec![7; 32];
            prefix[0] = 8;
            prefix.extend_from_slice(ids);
            tokenizer.repeated_suffix(&prefix)
        };
        assert_eq!(tokenizer.repeated_suffix(&[0; 48]), None);
        assert_eq!(display(&[0; 47]), None);
        assert_eq!(display(&[0; 48]), Some(48));
        assert_eq!(display(&[1, 2].repeat(24)), Some(48));
        assert_eq!(display(&[7, 6].repeat(80)), None);
        assert_eq!(display(&[7, 6].repeat(96)), Some(192));
        let mut off_grid = vec![8; 23];
        off_grid.push(6);
        off_grid.extend([7, 6].repeat(100));
        assert_eq!(tokenizer.repeated_suffix(&off_grid), Some(200));
        let mut period = [7; 24];
        period[0] = 6;
        assert_eq!(display(&period.repeat(12)), None);
        assert_eq!(display(&period.repeat(16)), Some(384));
        assert_eq!(display(&[3; 768]), None);
        assert_eq!(display(&[7, 6, 3, 4].repeat(128)), None);
        assert_eq!(display(&[7, 6, 3, 5].repeat(128)), None);
    }

    #[test]
    fn only_an_unclosed_table_stops_on_unknown_tokens() {
        let tokenizer = Tokenizer {
            id_to_token: ["<table><tr><td>", "<|unk|>", "</td></tr></table>", "abc"]
                .into_iter()
                .map(|t| Some(t.to_string()))
                .collect(),
            name_tokens: Vec::new(),
        };
        let mut ids = vec![0];
        ids.extend([1; 47]);
        assert_eq!(tokenizer.repeated_suffix(&ids), None);
        ids.push(1);
        assert_eq!(tokenizer.repeated_suffix(&ids), Some(48));
        ids[0] = 3;
        assert_eq!(tokenizer.repeated_suffix(&ids), None);
        ids.splice(..1, [0, 2]);
        assert_eq!(tokenizer.repeated_suffix(&ids), None);
    }

    #[test]
    fn softmax_top1_peaks_at_known_index() {
        let (idx, p) = softmax_top1(&[1.0, 10.0, 1.0]);
        assert_eq!(idx, 1);
        assert!(p > 0.99, "p={p}");
        let (idx, p) = softmax_top1(&[0.0, 0.0, 0.0]);
        assert_eq!(idx, 0);
        assert!((p - 1.0 / 3.0).abs() < 1e-5, "p={p}");
    }
}
