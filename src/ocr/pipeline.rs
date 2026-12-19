//! Layout → per-region UniRec → LocalTeX `doc::Block`s.
//! Recognition and label postprocess follow OpenDocONNX.__call__; markdown
//! file assembly and figure-token painting are out of scope for this app.
//! `formula_number` regions are paired with `display_formula` and folded
//! into `\tag{N}`. A trailing `(n)` in formula OCR is not promoted without
//! independent layout evidence.

mod continuation;
mod repair;

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use ort::session::Session;

use super::imgops::{self, RgbImg};
use super::layout::{self, IMAGE_LABELS, LayoutContract, Region};
use super::text::{self, IGNORE_LABELS};
use super::unirec::{DecodeEnd, DecodeMode, MAX_LEN, RETRY_LEN, RecognizeOut, Tokenizer, UniRec};
use super::{PackReport, SessionKind, build_session, inspect_onnx_pack};
use crate::doc::{Block, BlockKind, BlockRole, OcrMeta, Rect};
use crate::identity::APP_SLUG;

pub const LAYOUT_ONNX: &str = "layout.onnx";
pub const ENCODER_ONNX: &str = "encoder.onnx";
pub const DECODER_ONNX: &str = "decoder.onnx";
pub const TOKENIZER_JSON: &str = "unirec_tokenizer_mapping.json";

pub const OPENDOC_FILES: [&str; 4] = [LAYOUT_ONNX, ENCODER_ONNX, DECODER_ONNX, TOKENIZER_JSON];

#[derive(Clone)]
pub struct OcrResult {
    pub blocks: Vec<Block>,
    pub meta: Option<OcrMeta>,
}

pub struct Pipeline {
    layout: Session,
    layout_contract: LayoutContract,
    unirec: UniRec,
    pack_metadata: PackReport,
}

impl Pipeline {
    pub fn load(dir: &Path, intra: usize) -> Result<Self> {
        let layout = build_session(&dir.join(LAYOUT_ONNX), intra, SessionKind::Layout)?;
        let layout_contract = layout::validate(&layout)?;
        let encoder = build_session(&dir.join(ENCODER_ONNX), intra, SessionKind::UniRecEncoder)?;
        let decoder = build_session(&dir.join(DECODER_ONNX), intra, SessionKind::UniRecDecoder)?;
        let pack_metadata = inspect_onnx_pack(&[
            (&layout, "layout"),
            (&encoder, "unirec_encoder"),
            (&decoder, "unirec_decoder"),
        ]);
        let tokenizer = Tokenizer::load(&dir.join(TOKENIZER_JSON))?;
        let unirec = UniRec::new(encoder, decoder, tokenizer)?;
        eprintln!(
            "{APP_SLUG}: layout {} · decoder GQA",
            layout_contract.label()
        );
        Ok(Self {
            layout,
            layout_contract,
            unirec,
            pack_metadata,
        })
    }

    pub(super) fn pack_metadata(&self) -> &PackReport {
        &self.pack_metadata
    }

    fn recognize_region(
        &mut self,
        crop: &RgbImg,
        kind: RecKind,
        timing: &mut Timing,
        mut progress: Option<&mut super::Progress>,
    ) -> Result<RecognizeOut> {
        let tight = (kind == RecKind::Formula).then(|| imgops::crop_margin(crop));
        let crop = tight.as_ref().unwrap_or(crop);
        let mode = if kind == RecKind::Text {
            DecodeMode::Inline
        } else {
            DecodeMode::Plain
        };
        let out = self.unirec.decode(crop, mode, progress.as_deref_mut())?;
        timing.add(&out);
        if out.end == DecodeEnd::Repeated && matches!(kind, RecKind::Formula | RecKind::Text) {
            // Re-read with a margin, then with padding aligned to the encoder grid.
            let margin = (crop.w + 32, crop.h + 32);
            let grid = (crop.w.next_multiple_of(64), crop.h.next_multiple_of(64));
            let mut plain = None;
            let mut spent = out.decode_steps;
            for (i, (w, h)) in [margin, grid].into_iter().enumerate() {
                // A late loop must not turn into more work than a full decode.
                if spent > MAX_LEN - RETRY_LEN {
                    break;
                }
                if (w, h) == (crop.w, crop.h) || (i == 1 && margin == grid) {
                    continue;
                }
                let view = imgops::centered(crop, w, h);
                let retry = self.unirec.recognize(&view, DecodeMode::Retry)?;
                timing.add(&retry);
                spent += retry.decode_steps;
                if retry.end != DecodeEnd::Eos || retry.p_sum < 0.80 * retry.p_n as f32 {
                    continue;
                }
                let text = retry.text.trim();
                if text.starts_with(r"\[") {
                    let body = crate::math::unwrap_formula(&text::handle_formula(text)).0;
                    if !body.is_empty() && valid_math(&body) {
                        if let Some(s) = progress {
                            s.correct(&out.text, &retry.text);
                        }
                        return Ok(retry);
                    }
                } else if kind == RecKind::Text
                    && !text.is_empty()
                    && !text.contains(['\\', '$', '<'])
                {
                    if plain.as_deref() == Some(text) {
                        if let Some(s) = progress {
                            s.correct(&out.text, &retry.text);
                        }
                        return Ok(retry);
                    }
                    plain = Some(text.to_owned());
                }
            }
        } else if kind == RecKind::Text
            && out.end == DecodeEnd::Eos
            && looks_like_dropped_english_spaces(crop, &out.text)
        {
            let retry = self
                .unirec
                .recognize(&imgops::pad_to_unirec_height_128(crop), DecodeMode::Plain)?;
            timing.add(&retry);
            if retry.end == DecodeEnd::Eos && only_adds_whitespace(&out.text, &retry.text) {
                if let Some(s) = progress {
                    s.correct(&out.text, &retry.text);
                }
                return Ok(retry);
            }
        }
        Ok(out)
    }

    pub fn infer(
        &mut self,
        image: &mut RgbImg,
        mut progress: Option<&mut super::Progress>,
    ) -> Result<OcrResult> {
        let t0 = std::time::Instant::now();
        if !image.has_strokes(0..image.w) {
            return Ok(OcrResult {
                blocks: Vec::new(),
                meta: None,
            });
        }
        imgops::invert_if_dark(image);

        let layout_out = layout::detect(&mut self.layout, image, 0.5, self.layout_contract)?;
        let regions = layout_out.regions;
        let n_layout = regions.len();
        let try_empty = n_layout == 1
            && image.w <= 1600
            && image.h <= 220
            && matches!(regions[0].label, "image" | "chart" | "table")
            && region_area(regions[0].coord) >= 0.48 * (image.w * image.h) as f32;
        // Pair before the move: number-block index → display_formula index.
        let tag_pairs = pair_formula_numbers(&regions);

        let mut timing = Timing::default();
        let mut conf = ConfAcc::default();
        let mut pending: Vec<Option<PendingRec>> = Vec::with_capacity(regions.len());
        let mut fallback_tag = None;
        let mut retry_whole = regions.is_empty();

        for region in regions {
            let base = region.label;
            let kind = rec_kind(base);
            if kind == RecKind::Skip {
                pending.push(None);
                continue;
            }
            let [x1, y1, x2, y2] = region.coord;
            let Some(crop) = imgops::crop(image, x1, y1, x2, y2) else {
                pending.push(None);
                continue;
            };
            let cropped = crop.w < image.w || crop.h < image.h;
            let mut stream = progress
                .as_deref_mut()
                .filter(|_| matches!(kind, RecKind::Text | RecKind::Formula | RecKind::Table));
            if let Some(s) = &mut stream {
                s.begin(base, region.coord);
            }
            let out = if n_layout == 1 && cropped && kind == RecKind::Table {
                // A LaTeX matrix would be discarded by the HTML table extractor.
                let out =
                    self.unirec
                        .decode(&crop, DecodeMode::TableProbe, stream.as_deref_mut())?;
                timing.add(&out);
                if out.end == DecodeEnd::Matrix {
                    retry_whole = true;
                    continue;
                }
                out
            } else {
                self.recognize_region(&crop, kind, &mut timing, stream.as_deref_mut())?
            };
            if n_layout == 1
                && kind == RecKind::FormulaNumber
                && out.end == DecodeEnd::Eos
                && region.score >= FORMULA_NUMBER_MIN_SCORE
                && crop.w as f32 <= image.w as f32 * FORMULA_NUMBER_MAX_WIDTH_RATIO
                // A missing formula must leave ink to one side of its number.
                && (image.has_strokes(0..region.coord[0] as u32)
                    || image.has_strokes(region.coord[2] as u32..image.w))
            {
                fallback_tag = clean_tag(&out.text).filter(|tag| text::is_equation_number(tag));
            }
            // A discarded crop can miss content outside its bounds. Don't
            // override explicit image/chart exclusions or repeat a full crop.
            retry_whole |= out.end == DecodeEnd::Eos && kind != RecKind::FormulaNumber && cropped;
            // Repeated tokens can be highly probable even when the formula is incomplete.
            if out.end != DecodeEnd::Repeated {
                conf.add(out.p_sum, out.p_n, region.score, region.coord);
            }
            let processed = postprocess(kind, out.text);
            if let Some(s) = stream {
                s.finish(&processed);
            }
            pending.push(Some(PendingRec {
                base,
                coord: region.coord,
                text: processed,
            }));
        }

        for rec in pending.iter_mut().flatten() {
            if rec.base == "display_formula" {
                rec.text = text::remove_unverified_formula_tags(&rec.text);
            }
        }

        let mut tags_for: HashMap<usize, Vec<String>> = HashMap::new();
        let mut consumed = vec![false; pending.len()];
        for (bi, rec) in pending.iter().enumerate() {
            let Some(rec) = rec else {
                continue;
            };
            if let Some(&fj) = tag_pairs.get(&bi)
                && let Some(tag) = clean_tag(&rec.text)
            {
                tags_for.entry(fj).or_default().push(tag);
                consumed[bi] = true;
            }
        }
        for (fj, tags) in &tags_for {
            if let Some(Some(rec)) = pending.get_mut(*fj) {
                rec.text = text::inject_tags(&rec.text, tags);
            }
        }

        let mut blocks = Vec::new();
        for (i, rec) in pending.into_iter().enumerate() {
            if consumed[i] {
                continue;
            }
            let Some(rec) = rec else {
                continue;
            };
            // Unpaired numbers stay page-chrome (not a Text block).
            if rec.base == "formula_number" {
                continue;
            }
            if let Some(block) = to_doc_block(rec.base, rec.coord, &rec.text) {
                blocks.push(block);
            }
        }

        if blocks.is_empty() && (retry_whole || fallback_tag.is_some()) {
            // A tiny isolated glyph can disappear when UniRec resizes the page.
            let crop = (n_layout == 0)
                .then(|| imgops::crop_margin(image))
                .filter(|crop| crop.w <= image.w / 2 && crop.h <= image.h / 2);
            let coord = [0.0, 0.0, image.w as f32, image.h as f32];
            if let Some(s) = &mut progress {
                s.begin("text", coord);
            }
            let out = self.recognize_region(
                crop.as_ref().unwrap_or(image),
                RecKind::Text,
                &mut timing,
                progress.as_deref_mut(),
            )?;
            conf = ConfAcc::default();
            if out.end == DecodeEnd::Eos
                && let Some(block) = whole_image_block(out.text, coord, fallback_tag)
            {
                conf.token_sum = out.p_sum;
                conf.token_n = out.p_n;
                blocks.push(block);
            }
        }

        self.join_continuations(&mut blocks, image, &mut timing)?;
        if blocks.is_empty()
            && try_empty
            && let Some((block, confidence)) = self.rescue_empty(image, &mut timing)?
        {
            conf = ConfAcc {
                token_sum: confidence,
                token_n: 1,
                ..Default::default()
            };
            blocks.push(block);
        }
        for block in &mut blocks {
            let before = progress.as_ref().map(|_| block.text.clone());
            repair::repair(block);
            if let Some(before) = before
                && before != block.text
                && let Some(s) = &mut progress
            {
                s.correct(&before, &block.text);
            }
        }
        let elapsed_s = t0.elapsed().as_secs_f32();
        let meta = conf
            .finish()
            .filter(|_| !blocks.is_empty())
            .map(|confidence| OcrMeta {
                elapsed_s,
                confidence: Some(confidence),
            });

        eprintln!(
            "{APP_SLUG}: OpenDoc {}/{} regions in {:.2}s (layout {:.2}s encode {:.2}s decode {:.2}s / {} steps{})",
            blocks.len(),
            n_layout,
            elapsed_s,
            layout_out.layout_s,
            timing.encode_s,
            timing.decode_s,
            timing.decode_steps,
            meta.and_then(|m| m.confidence)
                .map(|c| format!(", conf {c:.2}"))
                .unwrap_or_default()
        );
        Ok(OcrResult { blocks, meta })
    }
}

fn is_parenthesized_number(text: &str) -> bool {
    text.trim()
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .is_some_and(|s| text::is_equation_number(s.trim()))
}

fn whole_image_block(raw: String, coord: [f32; 4], tag: Option<String>) -> Option<Block> {
    use crate::math::MathRun;

    if raw.trim_start().starts_with("<table") {
        return to_doc_block("table", coord, &postprocess(RecKind::Table, raw));
    }
    let text = text::remove_unverified_formula_tags(&postprocess(RecKind::Text, raw));
    let mut runs = crate::math::split_math(text.trim());
    // UniRec can append a guessed number outside the math delimiters.
    if let [
        MathRun::Display(_) | MathRun::Inline(_),
        MathRun::Text(suffix),
    ] = runs.as_slice()
        && is_parenthesized_number(suffix)
    {
        runs.pop();
    }
    let body = match runs.as_slice() {
        [MathRun::Text(body) | MathRun::Inline(body) | MathRun::Display(body)]
            if is_parenthesized_number(body)
                || (tag.is_some() && clean_tag(body.trim_end_matches('.')) == tag) =>
        {
            return None;
        }
        [MathRun::Display(body)] => body,
        [MathRun::Inline(body)] => return to_doc_block("inline_formula", coord, body),
        _ => return to_doc_block("text", coord, &text),
    };
    let mut formula = text::remove_unverified_formula_tags(&text::handle_formula(body));
    if let Some(tag) = tag {
        if crate::math::unwrap_formula(&formula).0.is_empty() {
            return None;
        }
        formula = text::inject_tags(&formula, &[tag]);
    }
    to_doc_block("display_formula", coord, &formula)
}

fn looks_like_dropped_english_spaces(crop: &RgbImg, text: &str) -> bool {
    if crop.w.saturating_mul(2) <= crop.h.saturating_mul(15)
        || text.chars().any(char::is_whitespace)
    {
        return false;
    }
    let latin = text.bytes().filter(u8::is_ascii_alphabetic).count();
    latin >= 20 && latin * 5 >= text.chars().count() * 4
}

fn only_adds_whitespace(baseline: &str, candidate: &str) -> bool {
    candidate.chars().any(char::is_whitespace)
        && candidate
            .chars()
            .filter(|c| !c.is_whitespace())
            .eq(baseline.chars())
}

fn postprocess(kind: RecKind, mut text: String) -> String {
    text = match kind {
        RecKind::Table => text::handle_table(&text),
        RecKind::Formula => text::handle_formula(&text),
        _ => text::handle_text(&text),
    };
    text = text::truncate_repetitive_content(&text);
    text = text::normalize_math_delimiters(&text);
    if kind == RecKind::FormulaNumber && text.contains('$') {
        text = text.replace('$', "");
    }
    if kind == RecKind::Table {
        let html = text::convert_otsl_to_html(&text);
        if !html.is_empty() {
            text = html;
        }
    }
    text
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RecKind {
    Text,
    Formula,
    Table,
    FormulaNumber,
    Skip,
}

pub(super) fn rec_kind(base: &str) -> RecKind {
    if IMAGE_LABELS.contains(&base) || IGNORE_LABELS.contains(&base) {
        RecKind::Skip
    } else if base.contains("table") {
        RecKind::Table
    } else if base == "formula_number" {
        RecKind::FormulaNumber
    } else if base.contains("formula") {
        RecKind::Formula
    } else {
        RecKind::Text
    }
}

fn role_for(base: &str) -> BlockRole {
    match base {
        "doc_title" => BlockRole::DocTitle,
        "paragraph_title" => BlockRole::SectionTitle,
        "figure_title" => BlockRole::Caption,
        _ => BlockRole::Body,
    }
}

pub(super) fn to_doc_block(base: &str, coord: [f32; 4], text: &str) -> Option<Block> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let kind = match rec_kind(base) {
        RecKind::Formula => BlockKind::Formula,
        RecKind::Table => BlockKind::Table,
        _ => BlockKind::Text,
    };
    let mut block = Block::new(kind, bbox_to_rect(coord), text).with_role(role_for(base));
    if kind == BlockKind::Formula {
        let (body, from_dollars) = crate::math::unwrap_formula(&block.text);
        if body.is_empty() {
            return None;
        }
        block.text = body;
        block.display = from_dollars
            || base.contains("display_formula")
            || crate::math::is_display_body(&block.text);
    } else if kind == BlockKind::Text {
        block.text = crate::math::canonicalize_mixed_text(&block.text);
        if block.text.is_empty() {
            return None;
        }
    }
    block.promote_html_table();
    Some(block)
}

fn region_area(coord: [f32; 4]) -> f32 {
    layout::bbox_area(&coord).max(1.0)
}

#[derive(Default)]
struct Timing {
    encode_s: f64,
    decode_s: f64,
    decode_steps: usize,
}

impl Timing {
    fn add(&mut self, out: &RecognizeOut) {
        self.encode_s += out.encode_s;
        self.decode_s += out.decode_s;
        self.decode_steps += out.decode_steps;
    }
}

fn valid_math(tex: &str) -> bool {
    crate::preview::layout_math(tex, true).is_ok()
}

#[derive(Default)]
struct ConfAcc {
    token_sum: f32,
    token_n: usize,
    layout_wsum: f32,
    layout_w: f32,
}

impl ConfAcc {
    fn add(&mut self, p_sum: f32, p_n: usize, score: f32, coord: [f32; 4]) {
        self.token_sum += p_sum;
        self.token_n += p_n;
        let area = region_area(coord);
        self.layout_wsum += score * area;
        self.layout_w += area;
    }

    fn finish(self) -> Option<f32> {
        let token = (self.token_n > 0).then(|| self.token_sum / self.token_n as f32);
        let layout = (self.layout_w > 0.0).then(|| self.layout_wsum / self.layout_w);
        mix_confidence(token, layout)
    }
}

const TOKEN_CONF_WEIGHT: f32 = 0.8;
const LAYOUT_CONF_WEIGHT: f32 = 0.2;
const FORMULA_NUMBER_MIN_SCORE: f32 = 0.65;
const FORMULA_NUMBER_Y_BAND: f32 = 0.25;
const FORMULA_NUMBER_MAX_WIDTH_RATIO: f32 = 0.20;
const FORMULA_NUMBER_MAX_OVERLAP_RATIO: f32 = 0.70;

pub(super) fn mix_confidence(token: Option<f32>, layout: Option<f32>) -> Option<f32> {
    match (token, layout) {
        (Some(t), Some(l)) => {
            Some((TOKEN_CONF_WEIGHT * t + LAYOUT_CONF_WEIGHT * l).clamp(0.0, 1.0))
        }
        (Some(t), None) => Some(t.clamp(0.0, 1.0)),
        (None, Some(l)) => Some(l.clamp(0.0, 1.0)),
        (None, None) => None,
    }
}

struct PendingRec {
    base: &'static str,
    coord: [f32; 4],
    text: String,
}

fn pair_formula_numbers(regions: &[Region]) -> HashMap<usize, usize> {
    let formulas: Vec<usize> = regions
        .iter()
        .enumerate()
        .filter(|(_, r)| r.label == "display_formula")
        .map(|(i, _)| i)
        .collect();
    let mut pairs = HashMap::new();
    for (i, r) in regions.iter().enumerate() {
        if r.label != "formula_number" {
            continue;
        }
        if r.score < FORMULA_NUMBER_MIN_SCORE {
            continue;
        }
        let yc = (r.coord[1] + r.coord[3]) * 0.5;
        let nw = (r.coord[2] - r.coord[0]).max(1.0);
        let nxc = (r.coord[0] + r.coord[2]) * 0.5;
        let mut best: Option<(usize, f32)> = None;
        for &j in &formulas {
            let f = &regions[j].coord;
            let fw = (f[2] - f[0]).max(1.0);
            if nw > fw * FORMULA_NUMBER_MAX_WIDTH_RATIO {
                continue;
            }
            let band = (f[3] - f[1]) * FORMULA_NUMBER_Y_BAND;
            if yc < f[1] - band || yc > f[3] + band {
                continue;
            }
            let overlap = (f[2].min(r.coord[2]) - f[0].max(r.coord[0])).max(0.0);
            if overlap / nw > FORMULA_NUMBER_MAX_OVERLAP_RATIO {
                continue;
            }
            let separation = if nxc >= (f[0] + f[2]) * 0.5 {
                (r.coord[0] - f[2]).max(0.0)
            } else {
                (f[0] - r.coord[2]).max(0.0)
            };
            let rank = separation + overlap * 0.25;
            if best.is_none_or(|(_, previous)| rank < previous) {
                best = Some((j, rank));
            }
        }
        if let Some((j, _)) = best {
            pairs.insert(i, j);
        }
    }
    pairs
}

/// `(11)` / `$$(11)$$` → `11`. None if the crop is not a tag.
fn clean_tag(text: &str) -> Option<String> {
    let mut t = text.trim().to_string();
    for pat in ["$$", "\\(", "\\)", "\\[", "\\]", "\\\\", "$"] {
        t = t.replace(pat, "");
    }
    let t = t
        .trim()
        .trim_matches(|c| c == '(' || c == ')' || c == '[' || c == ']')
        .trim()
        .to_string();
    text::eqno_payload(&t)
}

fn bbox_to_rect(coord: [f32; 4]) -> Rect {
    let x0 = coord[0].max(0.0).round() as u32;
    let y0 = coord[1].max(0.0).round() as u32;
    let x1 = coord[2].max(0.0).round() as u32;
    let y1 = coord[3].max(0.0).round() as u32;
    Rect::from_points(x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(label: &'static str, coord: [f32; 4]) -> Region {
        Region {
            label,
            coord,
            score: 1.0,
        }
    }

    #[test]
    fn rec_kind_classifies_labels() {
        assert_eq!(rec_kind("text"), RecKind::Text);
        assert_eq!(rec_kind("doc_title"), RecKind::Text);
        assert_eq!(rec_kind("display_formula"), RecKind::Formula);
        assert_eq!(rec_kind("inline_formula"), RecKind::Formula);
        assert_eq!(rec_kind("formula_number"), RecKind::FormulaNumber);
        assert_eq!(rec_kind("table"), RecKind::Table);
        assert_eq!(rec_kind("image"), RecKind::Skip);
        assert_eq!(rec_kind("header"), RecKind::Skip);
    }

    #[test]
    fn mix_confidence_weights() {
        assert_eq!(mix_confidence(Some(1.0), None), Some(1.0));
        assert_eq!(mix_confidence(None, Some(0.4)), Some(0.4));
        assert!((mix_confidence(Some(1.0), Some(0.0)).unwrap() - TOKEN_CONF_WEIGHT).abs() < 1e-6);
        assert_eq!(mix_confidence(Some(0.5), Some(0.5)), Some(0.5));
        assert_eq!(mix_confidence(None, None), None);
    }

    #[test]
    fn whole_image_preserves_content_kind_and_bounds() {
        let coord = [0.0, 0.0, 748.0, 129.0];
        let mixed = whole_image_block(r"Find \(x\)".into(), coord, None).unwrap();
        assert_eq!(mixed.kind, BlockKind::Text);
        assert_eq!(mixed.text, "Find $x$");
        assert_eq!(mixed.bbox, Rect::from_points(0, 0, 748, 129));

        let formula = whole_image_block(r"\[f(1)\]".into(), coord, None).unwrap();
        assert_eq!(formula.kind, BlockKind::Formula);
        assert!(formula.display);
        assert_eq!(formula.text, "f(1)");
        let table =
            whole_image_block("<table><tr><td>1</td></tr></table>".into(), coord, None).unwrap();
        assert_eq!(table.kind, BlockKind::Table);
        assert!(table.text.contains("<td>1</td>"));
        assert!(whole_image_block(" ".into(), coord, None).is_none());
    }

    #[test]
    fn whole_image_uses_only_the_layout_number() {
        let coord = [0.0, 0.0, 748.0, 129.0];
        let raw = r"\[a+b\] (11)";
        let block = whole_image_block(raw.into(), coord, Some("11".into())).unwrap();
        assert_eq!(block.text, r"a+b \tag{11}");
        let block = whole_image_block(raw.into(), coord, None).unwrap();
        assert_eq!(block.text, "a+b");
        let block =
            whole_image_block(r"\[a \tag{4}\] (100)".into(), coord, Some("D3".into())).unwrap();
        assert_eq!(block.text, r"a \tag{D3}");
        for raw in [
            "(11)",
            "(A.3)",
            "(2.1a)",
            r"\[(11)\]",
            r"\[(11)\] (2)",
            r"\((11)\)",
            r"\[\] (11)",
        ] {
            for tag in [None, Some("11".into()), Some("1".into())] {
                assert!(whole_image_block(raw.into(), coord, tag).is_none(), "{raw}");
            }
        }
        assert!(whole_image_block("11.".into(), coord, Some("11".into())).is_none());
        let inline = whole_image_block(r"\(x\) (7)".into(), coord, None).unwrap();
        assert_eq!(inline.text, "x");
        assert!(!inline.display);
        for raw in [r"\(x\tag{9}\)", r"\[x\tag{9}\] and more"] {
            let block = whole_image_block(raw.into(), coord, None).unwrap();
            assert!(!block.text.contains(r"\tag"));
            assert!(block.text.contains('x'));
        }
        for raw in ["42", r"\[(x+1)\]", r"\[(x-1)\]", r"\[(-1)\]", r"\[f(1)\]"] {
            assert!(
                whole_image_block(raw.into(), coord, None).is_some(),
                "{raw}"
            );
        }
    }

    #[test]
    fn space_retry_is_narrow_and_content_preserving() {
        let crop = RgbImg::blank(1650, 91, 255);
        let padded = imgops::pad_to_unirec_height_128(&crop);
        assert_eq!((padded.w, padded.h), (1650, 220));
        assert!(looks_like_dropped_english_spaces(
            &crop,
            "Itaddressesstructuralvariabilityandsemanticentanglement"
        ));
        assert!(!looks_like_dropped_english_spaces(
            &crop,
            "It addresses structural variability and semantic entanglement"
        ));
        assert!(only_adds_whitespace(
            "Itaddressesstructuralvariability",
            "It addresses structural variability"
        ));
        assert!(!only_adds_whitespace(
            "Itaddressesstructuralvariability",
            "It addresses structure variability"
        ));
    }

    #[test]
    fn pair_formula_numbers_same_line() {
        let regions = vec![
            region("display_formula", [10.0, 10.0, 110.0, 40.0]),
            region("formula_number", [120.0, 14.0, 138.0, 36.0]),
            region("formula_number", [120.0, 80.0, 138.0, 100.0]),
        ];
        let pairs = pair_formula_numbers(&regions);
        assert_eq!(pairs.get(&1), Some(&0));
        assert!(
            !pairs.contains_key(&2),
            "below-band number must stay unpaired"
        );
    }

    #[test]
    fn clean_tag_accepts_parenthesized_digits() {
        assert_eq!(clean_tag("$$(11)$$").as_deref(), Some("11"));
        assert_eq!(clean_tag("(2.1)").as_deref(), Some("2.1"));
        assert_eq!(clean_tag("hello"), None);
    }

    #[test]
    fn inject_tags_then_unwrap_yields_tag() {
        let wrapped = text::handle_formula("a+b");
        let tagged = text::inject_tags(&wrapped, &["1".into()]);
        let block =
            to_doc_block("display_formula", [0.0, 0.0, 10.0, 10.0], &tagged).expect("formula");
        assert_eq!(block.text, r"a+b \tag{1}");
        assert!(block.display);
    }

    #[test]
    fn layout_tag_replaces_unverified_inline_number() {
        let wrapped = text::handle_formula("\\[a+b\\] (1)\n\n");
        assert!(!wrapped.contains(r"\tag{"));
        let cleaned = text::remove_unverified_formula_tags(&wrapped);
        let tagged = text::inject_tags(&cleaned, &["1".into()]);
        assert_eq!(
            tagged.matches(r"\tag{1}").count(),
            1,
            "layout pairing should be the only source of the eqno, got {tagged:?}"
        );
    }

    #[test]
    fn inject_tags_does_not_treat_tag11_as_tag1() {
        let wrapped = "$$a \\tag{11}$$\n\n";
        let tagged = text::inject_tags(wrapped, &["1".into()]);
        let core = tagged.trim_end();
        let body = core.strip_suffix("$$").expect("display wrap");
        let inner = body.strip_prefix("$$").unwrap_or(body);
        let (_, tags) = crate::math::split_display_tag(inner);
        assert_eq!(tags, vec!["11".to_string(), "1".to_string()]);
    }
}
