//! Require two spelling hypotheses and matching argument structure before
//! replacing an apparent unary command with a multi-argument function.
use super::*;

pub(super) struct Proposal {
    pub(super) id: i64,
    pub(super) probability: f32,
}

pub(super) fn unary(cmd: &str) -> bool {
    matches!(
        cmd,
        r"\sin"
            | r"\cos"
            | r"\tan"
            | r"\cot"
            | r"\sec"
            | r"\csc"
            | r"\arcsin"
            | r"\arccos"
            | r"\arctan"
            | r"\sinh"
            | r"\cosh"
            | r"\tanh"
            | r"\coth"
            | r"\ln"
            | r"\lg"
            | r"\log"
            | r"\exp"
    )
}

fn competing_name(command: &str, name: &str) -> bool {
    let Some(word) = command.strip_prefix('\\') else {
        return false;
    };
    if !name.bytes().all(|b| b.is_ascii_alphabetic()) || name.len() < 3 || name == word {
        return false;
    }
    let a = word.as_bytes();
    let b = name.as_bytes();
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[common..], &b[common..]);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Equal => a[1..] == b[1..],
        std::cmp::Ordering::Less => a == &b[1..],
        std::cmp::Ordering::Greater => &a[1..] == b,
    }
}

// The first comma must separate arguments of this call, not a tuple,
// subscript, bracketed index, or nested call.
fn binary_prefix(s: &str) -> bool {
    let Some(body) = s.strip_prefix('(') else {
        return false;
    };
    let mut stack = vec![];
    let mut escaped = false;
    for (i, c) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            '{' => stack.push('}'),
            ')' | ']' | '}' if stack.pop() != Some(c) => return false,
            ',' if stack.is_empty() => return !body[..i].trim().is_empty() && i + 1 == body.len(),
            _ => (),
        }
    }
    false
}

pub(super) struct Prefix {
    pub(super) ids: Vec<i64>,
    pub(super) sum: f32,
    pub(super) cache: KvCache,
    tail: String,
}

impl Prefix {
    fn begin(head: &Proposal) -> Self {
        Self {
            ids: vec![head.id],
            sum: head.probability,
            cache: vec![],
            tail: String::new(),
        }
    }
}

impl UniRec {
    fn advance(&mut self, fork: &mut Fork, path: &mut Prefix) -> Result<f32> {
        let prev = if path.cache.is_empty() {
            fork.past
        } else {
            &path.cache
        };
        let step = self.decode_step(
            *path.ids.last().unwrap(),
            fork.pos + path.ids.len(),
            fork.image,
            prev,
            None,
        )?;
        fork.calls += 1;
        fork.seconds += step.seconds;
        path.ids.push(step.next);
        path.tail.push_str(&self.tokenizer.decode(&[step.next]));
        path.sum += step.probability;
        path.cache = step.past;
        Ok(step.probability)
    }

    fn open_call(&mut self, fork: &mut Fork, path: &mut Prefix) -> Result<bool> {
        path.tail.clear();
        self.advance(fork, path)?;
        if path.tail == "(" {
            return Ok(true);
        }
        let grouped = path.tail.ends_with('{');
        let cmd = path.tail.trim_end_matches('{');
        if !matches!(
            cmd,
            r"\left"
                | r"\big"
                | r"\bigl"
                | r"\Big"
                | r"\Bigl"
                | r"\bigg"
                | r"\biggl"
                | r"\Bigg"
                | r"\Biggl"
        ) {
            return Ok(false);
        }
        path.tail.clear();
        self.advance(fork, path)?;
        if grouped && path.tail == "(" {
            self.advance(fork, path)?;
        }
        Ok(path.tail == if grouped { "(}" } else { "(" })
    }

    pub(super) fn choose_call(
        &mut self,
        fork: &mut Fork,
        head: Proposal,
        choices: &[Proposal],
    ) -> Result<Option<Prefix>> {
        let word = self.tokenizer.decode(&[head.id]);
        let mut names: Vec<(String, Prefix, f32)> = Vec::new();
        let mut chosen = None;
        'try_name: for choice in choices.iter().take(3) {
            let mut path = Prefix::begin(choice);
            let mut score = choice.probability.ln();
            for _ in 0..5 {
                let p = self.advance(fork, &mut path)?;
                if p < 0.30 {
                    continue 'try_name;
                }
                score += p.ln();
                if path.tail.ends_with('}') {
                    break;
                }
                if !path.tail.bytes().all(|b| b.is_ascii_alphabetic()) {
                    continue 'try_name;
                }
            }
            let Some(name) = path.tail.strip_suffix('}').map(str::to_owned) else {
                continue 'try_name;
            };
            if !competing_name(&word, &name) || !self.open_call(fork, &mut path)? {
                continue 'try_name;
            }
            if let Some(i) = names.iter().position(|x| x.0 == name) {
                let old = names.swap_remove(i);
                chosen = Some(if old.2 >= score {
                    old
                } else {
                    (name, path, score)
                });
                break;
            }
            names.push((name, path, score));
        }
        let Some((_, mut alt, _)) = chosen else {
            return Ok(None);
        };
        alt.tail = "(".into();
        let mut primary = Prefix::begin(&head);
        if !self.open_call(fork, &mut primary)? {
            return Ok(None);
        }
        primary.tail = "(".into();
        for _ in 0..32.min(fork.limit - 1 - fork.pos - alt.ids.len().max(primary.ids.len())) {
            self.advance(fork, &mut primary)?;
            self.advance(fork, &mut alt)?;
            if primary.tail != alt.tail
                || alt.ids.last() == Some(&EOS)
                || alt.tail.contains(['Ċ', '\n'])
            {
                return Ok(None);
            }
            if binary_prefix(&primary.tail) {
                return Ok(Some(alt));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[test]
fn require_two_arguments() {
    assert!(binary_prefix("(g(x,y),"));
    assert!(!binary_prefix(r"(2\,"));
    assert!(binary_prefix(r"(2\,x,"));
    assert!(!binary_prefix("( ,"));
    for s in ["(g(x,", "(x_{i,", "(x[1,", "(x),", "(,", "(x],"] {
        assert!(!binary_prefix(s));
    }
    assert!(!competing_name(r"\log", "log"));
    assert!(!competing_name(r"\log", "cat"));
    assert!(competing_name(r"\log", "lag"));
    assert!(competing_name(r"\exp", "expt"));
    assert!(!competing_name(r"\exp", "exposed"));
    assert!(!competing_name(r"\exp", "exp"));
    assert!(!unary(r"\max"));
}
