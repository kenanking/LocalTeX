use super::*;
use regex::Regex;
use std::sync::OnceLock;

// A parser also accepts mismatched visible delimiters and invisible endpoints.
fn closing_suffix(s: &str) -> Option<String> {
    static DELIM: OnceLock<Regex> = OnceLock::new();
    let re = DELIM.get_or_init(|| Regex::new(r"\\(left|right)\s*(\\[{}]|[\[\]().])").unwrap());
    let mut stack = Vec::new();
    let mut count = 0;
    for m in re.captures_iter(s) {
        count += 1;
        match (&m[1], &m[2]) {
            ("left", "(") => stack.push(")"),
            ("left", "[") => stack.push("]"),
            ("left", r"\{") => stack.push(r"\}"),
            ("right", d) if stack.pop() == Some(d) => (),
            _ => return None,
        }
    }
    if count != s.matches(r"\left").count() + s.matches(r"\right").count() || stack.len() > 2 {
        return None;
    }
    Some(
        stack
            .into_iter()
            .rev()
            .map(|d| format!(r"\right{d}"))
            .collect(),
    )
}

fn bridge(a: &Block, b: &Block) -> Option<(Rect, String, String)> {
    if a.kind != BlockKind::Formula || b.kind != BlockKind::Formula || !a.display || !b.display {
        return None;
    }
    let (r, s) = (a.bbox, b.bbox);
    let h = r.h.min(s.h);
    let overlap = (r.x + r.w).min(s.x + s.w).saturating_sub(r.x.max(s.x));
    if s.y <= r.y
        || r.bottom() > s.y + h / 4
        || s.y > r.bottom() + h / 2
        || overlap * 2 < r.w.min(s.w)
        || r.h.max(s.h) > 2 * h
    {
        return None;
    }
    let x = a.text.trim_end();
    let y = b.text.trim_start();
    if !x.contains(r"\left")
        || !y.contains(r"\right")
        || [x, y]
            .iter()
            .any(|t| t.contains(r"\tag") || t.contains(r"\begin"))
    {
        return None;
    }
    let top = x.trim_end_matches(r"\right.").trim_end();
    let bottom = y.trim_start_matches(r"\left.").trim_start();
    if !bottom.starts_with(['+', '-', '=', '−'])
        && !bottom.starts_with(r"\times")
        && !bottom.starts_with(r"\cdot")
    {
        return None;
    }
    if valid_math(x) && valid_math(y) {
        return None;
    }
    let debt = closing_suffix(top)?;
    if debt.is_empty() {
        return None;
    }
    let joint = format!("{top}{bottom}");
    let suffix = closing_suffix(&joint)?;
    if suffix.len() >= debt.len() || !valid_math(&format!("{joint}{suffix}")) {
        return None;
    }
    let rect = Rect::from_points(r.x.min(s.x), r.y, (r.x + r.w).max(s.x + s.w), s.bottom());
    Some((rect, joint, suffix))
}

fn surface(s: &str) -> String {
    let mut t = s.replace(r"\ ", "").replace(r"\,", "").replace(r"\;", "");
    t.retain(|c| !c.is_whitespace());
    t
}

fn confirms(predicted: &str, joint: &str, suffix: &str) -> bool {
    let tail = surface(joint);
    let tail = &tail[tail
        .char_indices()
        .rev()
        .nth(29)
        .map(|(i, _)| i)
        .unwrap_or(0)..];
    let candidate = surface(predicted);
    let t = candidate
        .trim_end_matches(r"\]")
        .trim_end_matches(r"\end{aligned}")
        .trim_end_matches(r"\end{split}");
    t.strip_suffix(suffix).is_some_and(|p| p.ends_with(tail))
}

impl Pipeline {
    pub(super) fn join_continuations(
        &mut self,
        blocks: &mut Vec<Block>,
        image: &RgbImg,
        timing: &mut Timing,
    ) -> Result<()> {
        for index in 1..blocks.len() {
            let Some((rect, joint, suffix)) = bridge(&blocks[index - 1], &blocks[index]) else {
                continue;
            };
            if !suffix.is_empty() {
                let Some(crop) = imgops::crop(
                    image,
                    rect.x as f32,
                    rect.y as f32,
                    (rect.x + rect.w) as f32,
                    rect.bottom() as f32,
                ) else {
                    continue;
                };
                let crop = imgops::crop_margin(&crop);
                let mut view = RgbImg::blank(crop.w + 28, crop.h + 16, 255);
                imgops::paste(&mut view, &crop, 14, 8);
                let check = self.unirec.recognize(&view, false)?;
                timing.add(&check);
                if !check.complete || !confirms(&check.text, &joint, &suffix) {
                    continue;
                }
            }
            blocks[index - 1].bbox = rect;
            blocks[index - 1].text = format!("{joint}{suffix}");
            blocks.remove(index);
            break;
        }
        Ok(())
    }
}

#[test]
fn bridge_needs_complementary_structure() {
    let formula = |y, text| {
        let mut b = Block::new(
            BlockKind::Formula,
            Rect {
                x: 10,
                y,
                w: 120,
                h: 30,
            },
            text,
        );
        b.display = true;
        b
    };
    let a = formula(0, r"F=\left(x+\left[y\right.");
    let b = formula(35, r"-z\right]");
    let (_, j, s) = bridge(&a, &b).unwrap();
    assert_eq!(s, r"\right)");
    assert!(confirms(r"\[F=\left(x+\left[y-z\right]\right)\]", &j, &s));
    assert!(!confirms(r"\[F=\left(x+\left[y-z\right]\]", &j, &s));
    assert!(bridge(&a, &formula(90, r"-z\right]")).is_none());
    assert!(bridge(&a, &formula(35, r"-z\right)")).is_none());
    assert!(bridge(&formula(0, r"F=\left(x\right)"), &formula(35, "-z")).is_none());
}
