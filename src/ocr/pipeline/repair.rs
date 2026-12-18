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
    if !size.is_match(s) || s.contains(r"\\") || s.contains(r"\begin") || valid_math(s) {
        return None;
    }
    // A symmetric delimiter is also directional when qualified by \left or \right.
    for d in ["|", r"\|", r"\vert", r"\Vert"] {
        if s.matches(&format!(r"\left{d}")).count() > s.matches(&format!(r"\right{d}")).count() {
            return None;
        }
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

fn has_math_notation(t: &str) -> bool {
    t.contains(['^', '_', '='])
        || [
            r"\frac", r"\div", r"\sqrt", r"\sum", r"\int", r"\approx", r"\leq", r"\geq",
        ]
        .iter()
        .any(|q| t.contains(q))
}

fn math_aspect(t: &str) -> Option<f32> {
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
    let numeric = t.chars().any(|c| c.is_ascii_digit())
        && (t.contains(['+', '*', '/']) || t.contains(r"\%") || t.contains(r"\times"));
    if !numeric && !has_math_notation(t) {
        return None;
    }
    let layout = crate::preview::layout_math(t, true).ok()?;
    Some(layout.width / layout.total_height())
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

struct Candidate {
    text: String,
    key: String,
    confidence: f32,
    missing_base: bool,
    aspect: f32,
}

impl Candidate {
    fn parse(raw: &str, confidence: f32) -> Option<Self> {
        let body = raw.trim().strip_prefix(r"\[")?.strip_suffix(r"\]")?.trim();
        let (text, missing_base) = if let Some(rest) = body.strip_prefix(['^', '_']) {
            let (inner, suffix) = crate::math::split_braced(rest.strip_prefix('{')?)?;
            let suffix = suffix.trim();
            if suffix.is_empty() {
                (inner, true)
            } else if !suffix.starts_with(['^', '_']) && has_math_notation(suffix) {
                // A raised numerator followed by a slash and a denominator is not an orphan.
                (body.to_owned(), false)
            } else {
                return None;
            }
        } else {
            (body.to_owned(), false)
        };
        Some(Self {
            aspect: math_aspect(&text)?,
            key: signature(&text),
            text,
            confidence,
            missing_base,
        })
    }

    fn fits(&self, ink: &RgbImg) -> bool {
        // Side bearings can be significant for small glyphs.
        let ratio = self.aspect * ink.h as f32 / ink.w as f32;
        (1.0 / 1.75..=1.75).contains(&ratio)
    }

    fn needs_confirmation(&self) -> bool {
        self.missing_base || self.text.starts_with(['^', '_']) || !has_math_notation(&self.text)
    }

    fn confirms(&self, other: &Self) -> bool {
        !self.missing_base && self.key == other.key
    }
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
        && let Some(t) = fixed_delimiters(&block.text)
    {
        block.text = t;
    }
}

impl Pipeline {
    fn candidate(&mut self, view: &RgbImg, timing: &mut Timing) -> Result<Option<Candidate>> {
        let rec = self.unirec.recognize(view, DecodeMode::Short)?;
        timing.add(&rec);
        let confidence = rec.p_sum / rec.p_n.max(1) as f32;
        if rec.end != DecodeEnd::Eos || confidence < 0.80 {
            return Ok(None);
        }
        Ok(Candidate::parse(&rec.text, confidence))
    }

    fn rescue_candidate(&mut self, ink: &RgbImg, timing: &mut Timing) -> Result<Option<Candidate>> {
        let mut padded = Vec::with_capacity(2);
        for (y, h) in [(16, 84), (30, 132)] {
            let view = imgops::centered(ink, ink.w + 28, (ink.h + y).max(h));
            if let Some(candidate) = self.candidate(&view, timing)? {
                padded.push(candidate);
            }
        }
        if padded.is_empty() {
            return Ok(None);
        }
        let needs_confirmation = padded.iter().any(Candidate::needs_confirmation);
        let small = ink.h < 64 && ink.w <= 10 * ink.h;
        if let [a, b] = &padded[..]
            && (structure(&a.text) != structure(&b.text) || (needs_confirmation && a.key != b.key))
        {
            return Ok(None);
        }
        // Padding can turn a unit into a mathematical operator in both views.
        // Require an independent reading for weak numeric cues and orphan scripts.
        if needs_confirmation {
            if !small {
                return Ok(None);
            }
            for enlarge in [false, true] {
                let view = if enlarge {
                    let big = imgops::resize(
                        ink,
                        ink.w * 2,
                        ink.h * 2,
                        fast_image_resize::FilterType::CatmullRom,
                    )?;
                    imgops::centered(&big, big.w + 28, (big.h + 16).max(84))
                } else {
                    imgops::centered(ink, ink.w + 12, ink.h + 8)
                };
                if let Some(c) = self.candidate(&view, timing)? {
                    return Ok((c.confirms(&padded[0]) && c.fits(ink)).then_some(c));
                }
            }
            return Ok(None);
        }
        if padded.len() == 1 || padded[0].key != padded[1].key {
            let Some(tight) = self.candidate(ink, timing)? else {
                return Ok(None);
            };
            return Ok(padded.into_iter().find(|c| tight.confirms(c)).map(|c| {
                if c.confidence > tight.confidence {
                    c
                } else {
                    tight
                }
            }));
        }

        // Both padded views can reproduce the same error. Require a second
        // tight view to confirm any change, keeping the same math structure.
        let strong = padded.iter().all(|c| c.confidence >= 0.90);
        let best = padded
            .into_iter()
            .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
            .unwrap();
        let fits = best.fits(ink);
        if (!strong || !fits)
            && small
            && let Some(tight) = self.candidate(ink, timing)?
            && !tight.missing_base
            && tight.key != best.key
            && (!fits || tight.confidence > best.confidence)
            && structure(&tight.text) == structure(&best.text)
            && tight.fits(ink)
        {
            let view = imgops::resize(
                ink,
                (ink.w * 96 / ink.h).max(1),
                96,
                fast_image_resize::FilterType::CatmullRom,
            )?;
            if self
                .candidate(&view, timing)?
                .is_some_and(|v| v.confirms(&tight))
            {
                return Ok(Some(tight));
            }
        }
        Ok(Some(best))
    }

    pub(super) fn rescue_empty(
        &mut self,
        image: &RgbImg,
        timing: &mut Timing,
    ) -> Result<Option<(Block, f32)>> {
        let ink = imgops::crop_margin(image);
        let Some(chosen) = self.rescue_candidate(&ink, timing)? else {
            return Ok(None);
        };
        if !supports_lines(&ink, &chosen.text) {
            return Ok(None);
        }
        let rect = [0., 0., image.w as f32, image.h as f32];
        let text = postprocess(RecKind::Formula, chosen.text);
        Ok(to_doc_block("display_formula", rect, &text)
            .filter(|b| valid_math(&b.text))
            .map(|b| (b, chosen.confidence)))
    }
}

#[test]
fn an_orphan_script_needs_an_independent_reading() {
    let hint = Candidate::parse(r"\[_{9\%}\]", 0.92).unwrap();
    let direct = Candidate::parse(r"\[9\,\%\]", 0.86).unwrap();
    assert!(!hint.confirms(&direct));
    assert!(!hint.confirms(&hint));
    assert!(direct.confirms(&hint));
    assert!(!Candidate::parse(r"\[8\%\]", 0.93).unwrap().confirms(&hint));
    assert!(Candidate::parse(r"\[^{92}\]", 0.93).is_none());
    assert!(Candidate::parse(r"\[^z\]", 0.9).is_none());
    assert!(Candidate::parse(r"\[^{4}。 \]", 0.9).is_none());
    assert!(Candidate::parse(r"\[^{n}_{k}\]", 0.9).is_none());
    assert!(Candidate::parse("9%", 0.94).is_none());
    let fraction = Candidate::parse(r"\[^{3}/_{8}\]", 0.9).unwrap();
    assert!(!fraction.missing_base);
    assert!(fraction.needs_confirmation());
    assert!(
        Candidate::parse(r"\[_{a}.~_{b}\]", 0.95)
            .unwrap()
            .needs_confirmation()
    );
    assert!(
        !Candidate::parse(r"\[a_{b}\]", 0.95)
            .unwrap()
            .needs_confirmation()
    );
    assert_eq!(fraction.text, r"^{3}/_{8}");
}

#[test]
fn rendered_width_distinguishes_extra_delimiters() {
    let ink = RgbImg::blank(31, 26, 255);
    let plain = Candidate::parse(r"\[a_{i}\]", 0.82).unwrap();
    let wide = Candidate::parse(r"\[（a_{i}）\]", 0.90).unwrap();
    assert!(plain.fits(&ink));
    assert!(!wide.fits(&ink));
    assert!(!plain.confirms(&wide));
}

#[test]
fn preserve_meaning() {
    let s = r"\mathbb{E}\left[X\right|Y\right]";
    assert_eq!(fixed_delimiters(s).as_deref(), Some(r"\mathbb{E}[X|Y]"));
    assert!(fixed_delimiters(r"\left(x\right]").is_none());
    assert!(fixed_delimiters(r"\left(x").is_none());
    assert!(Candidate::parse(r"\[213\]", 0.9).is_none());
    assert!(Candidate::parse(r"\[x^{13}\]", 0.9).is_some());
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
