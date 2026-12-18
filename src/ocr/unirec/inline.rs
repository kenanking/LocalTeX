//! Reuse the greedy prefix and keep the original prose after the formula.
use super::*;
use crate::ocr::text::starts_with_relation;

// A long continuation must supply a missing operand that also appears
// in the expression being repaired. Preserve a complete second expression.
fn linked(gap: &str, right: &str) -> bool {
    let Some((lhs, name)) = gap.rsplit_once([',', '，', ';', '；']) else {
        return false;
    };
    let name = name.trim();
    if name.is_empty()
        || !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !name.bytes().all(|c| c.is_ascii_alphanumeric())
        || !lhs
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == name)
    {
        return false;
    }
    starts_with_relation(right)
}

#[cfg(test)]
#[test]
fn continuation_needs_a_missing_operand() {
    assert!(linked("width, width], width ", r"\sim U(1,3)"));
    assert!(!linked("width, width], ", r"y=2n+1"));
    assert!(!linked("width, width], height ", r"\sim U(1,3)"));
    assert!(!linked("width, width], width ", r"\sin t"));
}

pub(super) struct Branch {
    start: usize,
    candidates: Vec<(String, f32)>,
}

fn depth(s: &str) -> i32 {
    s.bytes()
        .map(|c| match c {
            b'[' | b'(' => 1,
            b']' | b')' => -1,
            _ => 0,
        })
        .sum()
}

pub(super) fn suspicious(s: &str) -> bool {
    let t = s.trim_end();
    !t.is_empty() && (depth(t) > 0 || (t.len() > 1 && t.ends_with(['=', '+', '-', '<', '>'])))
}

fn visual(s: &str) -> String {
    static FONT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let font = FONT.get_or_init(|| {
        regex::Regex::new(concat!(
            r"\\(?:text|mathrm|textrm|operatorname)\s*\{([A-Za-z0-9 ]+)\}",
            r"|\{\\rm\s+([A-Za-z0-9 ]+)\}"
        ))
        .unwrap()
    });
    static GROUP: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let group = GROUP.get_or_init(|| {
        regex::Regex::new(r"\{(\\(?:text|mathrm|textrm|operatorname)\s*\{[A-Za-z0-9 ]+\})\}")
            .unwrap()
    });
    let without_outer = group.replace_all(s, "$1");
    let mut t = font
        .replace_all(&without_outer, "$1$2")
        .replace('，', ",")
        .replace('；', ";");
    for extra in [
        r"\(", r"\)", r"\,", r"\;", r"\ ", r"\quad", r"\left", r"\right",
    ] {
        t = t.replace(extra, "");
    }
    t.retain(|c| !c.is_whitespace());
    t
}

impl Branch {
    pub(super) fn apply(self, text: &str) -> String {
        let rest = &text[self.start..];
        let Some((first, plain)) = rest[2..].split_once(r"\)") else {
            return text.to_owned();
        };
        let cut = rest.len() - plain.len();
        let mut ends = Vec::new();
        let mut long = None;
        for (i, c) in plain.char_indices().take(96) {
            if plain[i..].starts_with(r"\(") {
                if let Some((body, _)) = plain[i + 2..].split_once(r"\)")
                    && !body.contains(r"\(")
                    && !body.contains('\n')
                    && linked(&plain[..i], body)
                {
                    long = Some(cut + i + body.len() + 4);
                }
                break;
            }
            if !(c.is_ascii_alphanumeric() || " \t+-=.,;()[]，；".contains(c)) {
                break;
            }
            if matches!(c, ']' | ')') || (depth(first) == 0 && c.is_ascii_alphanumeric()) {
                ends.push(cut + i + c.len_utf8());
            }
        }
        if let Some(end) = long {
            ends.push(end);
        }
        let mut best = None;
        for (proposed, logp) in &self.candidates {
            let Some(body) = proposed
                .strip_prefix(r"\(")
                .and_then(|s| s.strip_suffix(r"\)"))
            else {
                continue;
            };
            if !balanced(body)
                || suspicious(body)
                || body.contains(r"\(")
                || body.contains(r"\)")
                || body.contains('\n')
                || body.ends_with([',', ';', '，'])
            {
                continue;
            }
            for &end in &ends {
                let old = &rest[..end];
                if visual(old) != visual(proposed) {
                    continue;
                }
                if let Some(gap) = old[cut..].split(r"\(").next()
                    && gap
                        .split_whitespace()
                        .zip(gap.split_whitespace().skip(1))
                        .any(|(a, b)| {
                            a.ends_with(char::is_alphabetic) && b.starts_with(char::is_alphabetic)
                        })
                {
                    continue;
                }
                if Some(end) == long && !old[cut..].contains([',', '，', ';', '；']) {
                    continue;
                }
                let score = (Some(end) == long, *logp);
                if best.as_ref().is_none_or(|&(s, _, _)| score > s) {
                    best = Some((score, end, proposed));
                }
            }
        }
        let Some((_, end, repl)) = best else {
            return text.to_owned();
        };
        if Some(end) != long {
            for (candidate, _) in &self.candidates {
                if let Some(suffix) = independent(repl, candidate, &rest[end..]) {
                    return format!("{}{}{}", &text[..self.start], repl, suffix);
                }
            }
        }
        format!("{}{}{}", &text[..self.start], repl, &rest[end..])
    }
}

impl UniRec {
    pub(super) fn explore(
        &mut self,
        fork: &mut Fork,
        first: (i64, f32),
        start: usize,
        left: &str,
    ) -> Result<Branch> {
        let mut branch = Branch {
            start,
            candidates: vec![],
        };
        let mut cur = first.0;
        let mut score = first.1.ln();
        let mut raw = left.to_string();
        let mut cache: Option<KvCache> = None;
        let pos = fork.pos;
        let mut extended = false;
        let mut after_sep = false;
        for j in 1..=64 {
            if cur == EOS || pos + j >= MAX_LEN - 1 {
                break;
            }
            let part = self.tokenizer.decode(&[cur]);
            if part.contains(['\n', 'Ċ'])
                || part.contains(r"\(")
                || part.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            {
                break;
            }
            raw.push_str(&part);
            let step = self.decode_step(
                cur,
                pos + j,
                fork.image,
                cache.as_ref().unwrap_or(fork.past),
                None,
            )?;
            cache = Some(step.past);
            fork.seconds += step.seconds;
            fork.calls += 1;
            cur = step.next;
            let p = step.probability;
            if let Some((other, prob)) = step.alternate {
                let end = clean_special_tokens(&raw);
                branch
                    .candidates
                    .push((format!(r"{end}\)"), score + p.ln()));
                if extended && !after_sep {
                    break;
                }
                let token = self.tokenizer.decode(&[other]);
                if !after_sep && !matches!(token.as_str(), "," | ";" | r"\," | r"\quad") {
                    break;
                }
                cur = other;
                score += prob.ln();
                extended = true;
                after_sep = !after_sep;
            } else {
                score += p.ln();
                after_sep = false;
            }
        }
        Ok(branch)
    }
}

// A longer path can reveal the subject of an independent next formula.
// Keep the separator and accept only a subject already visible outside math.
fn independent(short: &str, long: &str, suffix: &str) -> Option<String> {
    static NEXT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = NEXT.get_or_init(|| {
        regex::Regex::new(concat!(
            r"^([ \t]*[,，;；][ \t]*)([A-Za-z][A-Za-z0-9]*)[ \t]*",
            r"\\\(([^\\\n]*(?:\\[^()\n][^\\\n]*)*)\\\)"
        ))
        .unwrap()
    });
    let caps = re.captures(suffix)?;
    let body = &caps[3];
    if !starts_with_relation(body) || body.contains(r"\(") || body.contains(r"\)") {
        return None;
    }
    let tail = long
        .strip_prefix(short.strip_suffix(r"\)")?)?
        .strip_suffix(r"\)")?;
    let mut rhs = tail.strip_prefix([',', ';'])?.trim_start();
    for mark in [r"\quad", r"\,", r"\;", r"\ "] {
        rhs = rhs.strip_prefix(mark).unwrap_or(rhs).trim_start();
    }
    let name = rhs.strip_suffix(body)?.trim();
    if !name.contains('\\') || visual(name) != caps[2] || !balanced(rhs) {
        return None;
    }
    let consumed = caps.get(0)?.end();
    let new = format!(r"{}\({rhs}\){}", &caps[1], &suffix[consumed..]);
    (visual(suffix) == visual(&new)).then_some(new)
}

fn balanced(s: &str) -> bool {
    let mut braces = 0;
    let mut brackets = 0;
    for c in s.chars() {
        match c {
            '{' => braces += 1,
            '}' => braces -= 1,
            '(' | '[' => brackets += 1,
            ')' | ']' => brackets -= 1,
            _ => (),
        }
        if braces < 0 || brackets < 0 {
            return false;
        }
    }
    braces == 0 && brackets == 0
}

#[test]
fn keep_distinct_subject() {
    let a = r"\(v\in[-a,a]\)";
    let b = r"\(v\in[-a,a],\quad\text{rate}\approx 3\)";
    assert_eq!(
        independent(a, b, r"，rate \(\approx 3\)。").as_deref(),
        Some(r"，\(\text{rate}\approx 3\)。")
    );
    assert!(independent(a, b, r"，other \(\approx 3\)。").is_none());
    assert!(independent(a, b, r"，rate \(\approx 4\)。").is_none());
}
#[cfg(test)]
mod branch_tests {
    use super::*;
    fn apply(before: &str, choices: &[&str]) -> String {
        Branch {
            start: before.find(r"\(").unwrap(),
            candidates: choices.iter().map(|t| (t.to_string(), -1.)).collect(),
        }
        .apply(before)
    }
    #[test]
    fn preserve_numbers_and_prose() {
        let before = r"原始 \(x\in[-\)width,width]，width \(\sim U(4,6)\)，再继续。";
        assert_eq!(
            apply(
                before,
                &[r"\(x\in[-\text{width},\text{width}], \text{width}\sim U(4,9)\)"]
            ),
            before
        );
        assert_eq!(
            apply(
                before,
                &[r"\(x\in[-\text{width},\text{width}], \text{width}\sim U(4,6)\)"]
            ),
            r"原始 \(x\in[-\text{width},\text{width}], \text{width}\sim U(4,6)\)，再继续。"
        );
    }
    #[test]
    fn avoid_absorbing_prose() {
        let before = r"\(x\in[-\)radius,radius] and \(y=5\)";
        assert_eq!(
            apply(before, &[r"\(x\in[-\text{radius},\text{radius}],y=5\)"]),
            before
        );
    }
    #[test]
    fn half_open_and_choices() {
        assert!(!suspicious(r"x\in[0,1)"));
        assert!(!suspicious(r">"));
        assert!(suspicious(r"x\in[-"));
    }
}
