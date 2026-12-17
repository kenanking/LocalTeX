use super::*;
use regex::Regex;
use std::sync::OnceLock;

// Only presentational tokens may disappear in an invalid single-line display.
fn fixed_delimiters(s: &str) -> Option<String> {
    static SIZE: OnceLock<Regex> = OnceLock::new();
    let size = SIZE.get_or_init(|| {
        Regex::new(concat!(
            r"\\(left|right|[bB]igg?[lrm]?)\s*",
            r"(\{(?:\\[{}|]|\\[A-Za-z]+|[|()\[\]])\}|\\[{}|]|\\[A-Za-z]+|[.()\[\]|])"
        ))
        .unwrap()
    });
    // A symmetric delimiter is also directional when qualified by \left or \right.
    for d in ["|", r"\|", r"\vert", r"\Vert"] {
        if s.matches(&format!(r"\left{d}")).count() > s.matches(&format!(r"\right{d}")).count() {
            return None;
        }
    }
    if !size.is_match(s) || s.contains(r"\\") || s.contains(r"\begin") {
        return None;
    }
    let mut ok = true;
    let mut stack = Vec::new();
    let t = size.replace_all(s, |m: &regex::Captures| {
        let d = m[2]
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .unwrap_or(&m[2]);
        match d {
            "(" => stack.push(")"),
            "[" => stack.push("]"),
            r"\{" => stack.push(r"\}"),
            r"\langle" => stack.push(r"\rangle"),
            ")" | "]" | r"\}" | r"\rangle" => {
                if stack.pop() != Some(d) {
                    ok = false
                }
            }
            "." => return String::new(),
            "|" | r"\|" | r"\vert" | r"\Vert" => (),
            _ => ok = false,
        }
        if d.ends_with(|c: char| c.is_ascii_alphabetic()) {
            format!("{d} ")
        } else {
            d.to_owned()
        }
    });
    if !ok || !stack.is_empty() || !valid_math(&t) {
        return None;
    }
    Some(t.into_owned())
}

fn score_math(s: &str) -> Option<String> {
    let t = s.trim().strip_prefix(r"\[")?.strip_suffix(r"\]")?.trim();
    if t.is_empty()
        || t.contains(r"\[")
        || t.contains(r"\]")
        || t.contains(r"\tag")
        || t.contains(r"\\")
        || t.contains("begin{")
        || t.chars().count() > 320
    {
        return None;
    }
    if !t.chars().any(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if !t.contains(['^', '_', '='])
        && ![
            r"\frac", r"\div", r"\sqrt", r"\sum", r"\int", r"\approx", r"\leq", r"\geq",
        ]
        .iter()
        .any(|q| t.contains(q))
    {
        return None;
    }
    if !valid_math(t) {
        return None;
    }
    Some(t.to_owned())
}

fn signature(s: &str) -> String {
    let mut t = s.to_owned();
    for token in [
        r"\,", r"\;", r"\!", r"\ ", r"\left(", r"\right)", r"\left[", r"\right]",
    ] {
        t = t.replace(
            token,
            if token.ends_with(['(', ')', '[', ']']) {
                &token[token.len() - 1..]
            } else {
                ""
            },
        );
    }
    t.retain(|c| !c.is_whitespace());
    t
}

fn structure(t: &str) -> [usize; 4] {
    [r"\frac", r"\sqrt", "^", "_"].map(|token| t.matches(token).count())
}

// A screen crop with multiple full-height rules can distinguish a pair of
// norm bars from an absolute-value delimiter even when the model cannot.
fn supports_lines(img: &RgbImg, t: &str) -> bool {
    let count = t.matches('|').count()
        + t.matches(r"\|").count()
        + t.matches(r"\vert").count()
        + 2 * t.matches(r"\Vert").count();
    if count == 0 || img.h < 16 {
        return true;
    }
    let mut lines = 0;
    let mut prev = false;
    for x in 0..img.w {
        let dark = (0..img.h)
            .filter(|y| {
                let start = ((y * img.w + x) * 3) as usize;
                imgops::luma_of(img.data[start], img.data[start + 1], img.data[start + 2]) < 135
            })
            .count();
        let stroke = dark * 100 >= 85 * img.h as usize;
        if stroke && !prev {
            lines += 1
        }
        prev = stroke;
    }
    lines <= count + 1
}

// Keep the formula style the reader already saw when only a boundary was lost.
fn linked_subject(text: &str) -> Option<String> {
    static GAP: OnceLock<Regex> = OnceLock::new();
    let re = GAP.get_or_init(|| {
        Regex::new(r"\$([^\n$]+)\$[ \t]*[,，][ \t]*([A-Za-z][A-Za-z0-9]{1,20})[ \t]*\$([^\n$]+)\$")
            .unwrap()
    });
    for m in re.captures_iter(text) {
        let (left, name, right) = (m[1].trim(), &m[2], m[3].trim());
        if !left.ends_with([']', ')'])
            || !left.contains(r"\in")
            || !text::starts_with_relation(right)
        {
            continue;
        }
        let Some(mark) = [r"\mathrm", r"\text", r"\textrm", r"\operatorname"]
            .iter()
            .map(|style| format!("{style}{{{name}}}"))
            .find(|x| left.matches(x).count() >= 2)
        else {
            continue;
        };
        let candidate = format!(r"{left},\ {mark}{right}");
        if !valid_math(&candidate) {
            continue;
        }
        let range = m.get(0).unwrap().range();
        let mut out = text.to_owned();
        out.replace_range(range, &format!("${candidate}$"));
        return Some(out);
    }
    None
}

pub(super) fn repair(block: &mut Block) {
    if block.kind == BlockKind::Text
        && block.text.contains(r"\in")
        && block.text.contains('$')
        && let Some(t) = linked_subject(&block.text)
    {
        block.text = t;
    }
    if block.kind == BlockKind::Formula
        && block.text.len() <= 3000
        && block.text.contains('\\')
        && !valid_math(&block.text)
        && let Some(t) = fixed_delimiters(&block.text)
    {
        block.text = t;
    }
}

impl Pipeline {
    pub(super) fn rescue_empty(
        &mut self,
        image: &RgbImg,
        timing: &mut Timing,
    ) -> Result<Option<(Block, f32)>> {
        let ink = imgops::crop_margin(image);
        let mut proposals: Vec<(String, f32, String)> = Vec::new();
        for (x, y, h) in [(14, 16, 84), (14, 30, 132), (0, 0, 0)] {
            let mut view = RgbImg::blank(ink.w + 2 * x, (ink.h + y).max(h), 255);
            let top = (view.h - ink.h) / 2;
            imgops::paste(&mut view, &ink, x, top);
            let rec = self.unirec.short_candidate(&view)?;
            timing.add(&rec);
            let conf = rec.p_sum / rec.p_n.max(1) as f32;
            if rec.complete
                && conf >= 0.80
                && let Some(t) = score_math(&rec.text)
            {
                let key = signature(&t);
                if let Some((_, p, s)) = proposals.iter().find(|(k, _, _)| k == &key) {
                    let chosen = if *p > conf { s } else { &t };
                    if proposals
                        .iter()
                        .any(|(_, _, v)| structure(v) != structure(chosen))
                    {
                        return Ok(None);
                    }
                    if !supports_lines(&ink, chosen) {
                        return Ok(None);
                    }
                    let rect = [0., 0., image.w as f32, image.h as f32];
                    let out = to_doc_block(
                        "display_formula",
                        rect,
                        &postprocess(RecKind::Formula, chosen.to_owned()),
                    );
                    return Ok(out
                        .filter(|b| valid_math(&b.text))
                        .map(|b| (b, p.max(conf))));
                }
                proposals.push((key, conf, t));
            }
            if proposals.is_empty() && y == 30 {
                break;
            }
        }
        Ok(None)
    }
}

#[test]
fn preserve_meaning() {
    let s = r"\mathbb{E}\left[X\right|Y\right]";
    assert_eq!(fixed_delimiters(s).as_deref(), Some(r"\mathbb{E}[X|Y]"));
    assert!(fixed_delimiters(r"\left(x\right]").is_none());
    assert!(fixed_delimiters(r"\left(x").is_none());
    assert!(score_math(r"\[213\]").is_none());
    assert!(score_math(r"\[x^{13}\]").is_some());
    assert!(linked_subject(r"$x\in[-\mathrm{rate},\mathrm{rate}]$, height $\approx 5$").is_none());
    assert_eq!(
        linked_subject(r"$x\in[-\mathrm{rate},\mathrm{rate}]$, rate $\approx 5$").unwrap(),
        r"$x\in[-\mathrm{rate},\mathrm{rate}],\ \mathrm{rate}\approx 5$"
    );
}

#[test]
fn reject_unsupported_structure() {
    assert!(fixed_delimiters(r"\left|x+y").is_none());
    assert_ne!(structure("x^{a}"), structure(r"\frac{a}{b}"));
    let mut ink = RgbImg::blank(28, 32, 255);
    for y in 0..32 {
        for x in [0, 3, 24, 27] {
            let i = (y * 28 + x) * 3;
            ink.data[i..i + 3].fill(0)
        }
    }
    assert!(!supports_lines(&ink, r"|x|"));
    assert!(supports_lines(&ink, r"\|x\|"));
}
