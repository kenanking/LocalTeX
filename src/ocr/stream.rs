//! A replaceable view of the main decode. Speculative candidates stay hidden.
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::pipeline::{self, RecKind};
use super::text;
use super::unirec::Tokenizer;
use crate::doc::Block;

pub(crate) struct Draft {
    pub completed: Arc<Vec<Block>>,
    pub partial: Option<Block>,
    pub correction: Option<String>,
}

pub(crate) struct Progress {
    tx: async_channel::Sender<Draft>,
    completed: Arc<Vec<Block>>,
    base: &'static str,
    coord: [f32; 4],
    last: Option<Instant>,
    table_end: usize,
    correction: Option<(Instant, String)>,
}

impl Progress {
    pub fn channel() -> (Self, async_channel::Receiver<Draft>) {
        let (tx, rx) = async_channel::bounded(1);
        (
            Self {
                tx,
                completed: Arc::default(),
                base: "text",
                coord: [0.; 4],
                last: None,
                table_end: 0,
                correction: None,
            },
            rx,
        )
    }

    pub(super) fn begin(&mut self, base: &'static str, coord: [f32; 4]) {
        self.last = None;
        self.table_end = 0;
        self.base = base;
        self.coord = coord;
    }

    pub(super) fn prefix(&mut self, tokenizer: &Tokenizer, ids: &[i64]) {
        if self.tx.is_closed()
            || self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_millis(24))
        {
            return;
        }
        self.last = Some(Instant::now());
        let raw = text::clean_special_tokens(&tokenizer.decode(ids));
        self.preview_prefix(raw.trim());
    }

    fn preview_prefix(&mut self, raw: &str) {
        if raw.is_empty() || matches!(raw, r"\[" | r"\(") {
            self.last = None;
            return;
        }
        if raw.starts_with("<table") {
            // Close only the preview, leaving partial numbers, math and tags out.
            let Some(pos) = raw.rfind("</td>").max(raw.rfind("</th>")) else {
                // Small tables can finish within one refresh interval.
                self.last = None;
                return;
            };
            let end = pos + "</td>".len();
            if end != self.table_end {
                self.table_end = end;
                let html = text::handle_table(&format!("{}</tr></table>", &raw[..end]));
                if let Some(block) = pipeline::to_doc_block("table", self.coord, &html) {
                    self.publish(Some(block));
                }
            }
            return;
        }
        // A table crop may be a matrix that will be retried as a whole image.
        let kind = pipeline::rec_kind(self.base);
        if kind == RecKind::Table {
            return;
        }
        let Some(preview) = complete(raw, kind == RecKind::Formula) else {
            return;
        };
        if let Some(block) = pipeline::to_doc_block(self.base, self.coord, &preview) {
            self.publish(Some(block));
        }
    }

    pub(super) fn finish(&mut self, processed: &str) {
        if self.tx.is_closed() {
            return;
        }
        let text = if self.base == "display_formula" {
            text::remove_unverified_formula_tags(processed)
        } else {
            processed.to_owned()
        };
        if let Some(block) = pipeline::to_doc_block(self.base, self.coord, &text) {
            Arc::make_mut(&mut self.completed).push(block);
        }
        self.publish(None);
    }

    fn publish(&mut self, partial: Option<Block>) {
        let _ = self.tx.force_send(Draft {
            completed: self.completed.clone(),
            partial,
            correction: self.correction().map(str::to_owned),
        });
    }

    pub(crate) fn correction(&self) -> Option<&str> {
        self.correction
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_millis(500))
            .map(|(_, text)| text.as_str())
    }

    pub(super) fn correct_inline(&mut self) {
        self.correction = Some((Instant::now(), crate::i18n::t("detail.inline_repair")));
        self.last = None;
    }

    pub(super) fn correct(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        let label = if old.chars().count().max(new.chars().count()) <= 16 {
            format!("{old} → {new}")
        } else {
            crate::i18n::t("detail.repaired")
        };
        self.correction = Some((Instant::now(), label));
        self.last = None;
    }
}

// Close only the live suffix, before converting UniRec delimiters to Markdown.
fn complete(raw: &str, formula: bool) -> Option<String> {
    let mut s = raw.to_owned();
    let open = [(r"\[", r"\]"), (r"\(", r"\)")]
        .into_iter()
        .filter_map(|(l, r)| raw.rfind(l).map(|i| (i + l.len(), r)))
        .filter(|(i, r)| !raw[*i..].contains(r))
        .max_by_key(|(i, _)| *i);
    if let Some((i, close)) = open {
        if raw[i..].trim().is_empty() {
            return None;
        }
        s.push_str(&suffix(&raw[i..])?);
        s.push_str(close);
    } else if formula && !raw.contains(r"\]") && !raw.contains(r"\)") {
        s.push_str(&suffix(raw)?);
    }
    Some(if formula {
        text::handle_formula(&s)
    } else {
        text::normalize_math_delimiters(&text::handle_text(&s))
    })
}

fn suffix(tex: &str) -> Option<String> {
    use std::sync::OnceLock;
    static TOKENS: OnceLock<regex::Regex> = OnceLock::new();
    let re = TOKENS.get_or_init(|| {
        regex::Regex::new(r"\\(?:begin|end)\{[a-zA-Z*]+\}|\\(?:[a-zA-Z]+|.)|[{}]").unwrap()
    });
    let mut stack = Vec::new();
    let mut num = false;
    for m in re.find_iter(tex) {
        let token = m.as_str();
        match token {
            "{" => stack.push(
                if [r"\frac", r"\dfrac", r"\tfrac"]
                    .iter()
                    .any(|cmd| tex[..m.start()].trim_end().ends_with(cmd))
                {
                    "frac"
                } else {
                    "}"
                },
            ),
            "}" => match stack.pop()? {
                "frac" => num = m.end() == tex.len(),
                "}" => (),
                _ => return None,
            },
            r"\left" => stack.push(r"\right."),
            r"\right" => {
                if stack.pop()? != r"\right." {
                    return None;
                }
            }
            _ if token.starts_with(r"\begin{") => stack.push(&token[6..]),
            _ if token.starts_with(r"\end{") => match stack.pop()? {
                begin if begin == &token[4..] => (),
                _ => return None,
            },
            _ => (),
        }
        if stack.len() > 64 {
            return None;
        }
    }
    let mut out = String::new();
    if tex.ends_with('\\') || tex.ends_with(r"\left") || tex.ends_with(r"\right") {
        return None;
    }
    if tex.ends_with(['^', '_']) || num {
        out.push_str(r"{\square}");
    }
    if tex.ends_with('{') {
        out.push_str(r"\square");
    }
    for end in stack.into_iter().rev() {
        match end {
            "frac" => out.push_str(r"}{\square}"),
            env if env.starts_with('{') => {
                out.push_str(r"\end");
                out.push_str(env);
            }
            _ => out.push_str(end),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{BlockKind, Rect};
    use crate::prefs::ContentFontSize;
    use crate::preview::{
        InlineSeg, LivePreview, PreviewBlock, document_preview, test_text_system,
    };

    #[test]
    fn unfinished_tex_is_balanced_only_for_preview() {
        for raw in [
            r"\[\frac{",
            r"\[\frac{x}",
            r"\[\left(\frac{x^{",
            r"\[\left[\frac{1}{\sqrt{2",
            r"\[\begin{bmatrix}a&b\\c",
            r"\[\sum_{i=1}^",
            r"\[\left\{x",
            r"\[\frac{\frac{a}{b}}{",
            r"\[\left|\begin{array}{cc}1&2\\3",
        ] {
            let text = complete(raw, true).unwrap();
            let b = pipeline::to_doc_block("display_formula", [0., 0., 200., 30.], &text).unwrap();
            let blocks = document_preview(&[b]);
            assert!(
                matches!(&blocks[..], [PreviewBlock::Display { .. }]),
                "{raw}: {text}, {blocks:?}"
            );
        }
        for tex in [
            r"\frac{a}{b}",
            r"\left(x\right)",
            r"\begin{matrix}x\end{matrix}",
        ] {
            assert_eq!(suffix(tex), Some(String::new()));
        }
        for raw in [
            r"\[x}",
            r"\[x\right)",
            r"\[x\left",
            r"\[\begin{array}x\end{aligned}",
            r"\[x\",
        ] {
            assert_eq!(complete(raw, true), None);
        }
    }

    #[test]
    fn mixed_text_stays_inline_and_keeps_completed_delimiters() {
        let text = complete(r"取 \(i\) 和 \(y_{i", false).unwrap();
        let b = pipeline::to_doc_block("text", [0., 0., 200., 30.], &text).unwrap();
        let blocks = document_preview(&[b]);
        let [PreviewBlock::Paragraph(segs)] = &blocks[..] else {
            panic!("{blocks:?}")
        };
        assert_eq!(
            segs.iter()
                .filter(|s| matches!(s, InlineSeg::Math { .. }))
                .count(),
            2
        );
        assert!(!blocks[0].has_error());
    }

    #[test]
    fn live_tables_only_show_complete_cells_and_retain_spans() {
        let (mut stream, rx) = Progress::channel();
        stream.begin("text", [0.; 4]);
        stream.finish("Intro");
        stream.begin("table", [0.; 4]);
        rx.try_recv().unwrap();
        stream.preview_prefix(r"\[\begin{array}{cc}");
        stream.preview_prefix("<table><tr><th>Head");
        assert!(rx.is_empty());

        let head = r#"<table><tr><th rowspan="2">A</th><th colspan="2">B</th>"#;
        stream.preview_prefix(head);
        let mut cache = LivePreview::new(test_text_system(), Default::default());
        let draft = rx.try_recv().unwrap();
        let frame = cache.update(&draft, ContentFontSize::Medium).unwrap();
        let [PreviewBlock::Paragraph(_), PreviewBlock::Table(first)] = &frame[..] else {
            panic!("expected intro and header");
        };
        assert_eq!(first.cells.len(), 2);
        assert_eq!(first.cells[1].colspan, 2);
        let header_x = first.cells[1].x;

        let row = format!(r"{head}</tr><tr><td>\(x^2\)</td><td>12.");
        stream.preview_prefix(&row);
        let draft = rx.try_recv().unwrap();
        assert!(!draft.partial.as_ref().unwrap().text.contains("12."));
        let frame = cache.update(&draft, ContentFontSize::Medium).unwrap();
        let PreviewBlock::Table(table) = &frame[1] else {
            panic!()
        };
        assert_eq!(table.cells.len(), 3);
        assert_eq!(table.cells[1].x, header_x);
        assert_eq!((table.cells[2].row, table.cells[2].col), (1, 1));
        assert!(matches!(
            table.cells[2].segs.as_slice(),
            [InlineSeg::Math { .. }]
        ));
        stream.preview_prefix(&format!("{row}45</td"));
        assert!(rx.is_empty());

        let body = format!("{row}45</td></tr><tr><td>Supervised</td>");
        stream.preview_prefix(&body);
        let draft = rx.try_recv().unwrap();
        let frame = cache.update(&draft, ContentFontSize::Medium).unwrap();
        let PreviewBlock::Table(table) = &frame[1] else {
            panic!()
        };
        assert_eq!(table.cells[1].x, header_x);
        let html = text::handle_table(&format!("{body}</tr></table>"));
        stream.finish(&html);
        let draft = rx.try_recv().unwrap();
        assert!(draft.partial.is_none());
        assert_eq!(draft.completed[1].text, html.trim());
        stream.begin("text", [0.; 4]);
        stream.preview_prefix(&row);
        assert_eq!(
            rx.try_recv().unwrap().partial.unwrap().kind,
            BlockKind::Table
        );
    }

    #[test]
    fn table_preview_keeps_other_cells_when_one_formula_fails() {
        let (mut stream, rx) = Progress::channel();
        stream.begin("table", [0.; 4]);
        stream.preview_prefix(r"<table><tr><td>$\frac{$</td><td>42</td>");
        let frame = LivePreview::new(test_text_system(), Default::default())
            .update(&rx.try_recv().unwrap(), ContentFontSize::Medium)
            .unwrap();
        let [PreviewBlock::Table(table)] = &frame[..] else {
            panic!()
        };
        assert_eq!(table.cells.len(), 2);
        assert!(matches!(&table.cells[0].segs[..], [InlineSeg::Text(_)]));
        assert!(!frame[0].has_error());
    }

    #[test]
    fn coalescing_retains_completed_regions_and_replaces_a_revised_prefix() {
        let (mut stream, rx) = Progress::channel();
        stream.begin("text", [0., 0., 100., 20.]);
        stream.finish("first");
        stream.begin("display_formula", [0., 20., 100., 40.]);
        let block = |s: &str| Block::new(BlockKind::Formula, Rect::from_points(0, 20, 100, 40), s);
        stream.publish(Some(block(r"\sin")));
        stream.correct("sin", "sim");
        stream.publish(Some(block(r"\operatorname{sim}")));
        let mut cache = LivePreview::new(test_text_system(), Default::default());
        let frame = rx.try_recv().unwrap();
        assert!(rx.is_empty());
        assert_eq!(frame.correction.as_deref(), Some("sin → sim"));
        assert_eq!(frame.completed[0].text, "first");
        assert_eq!(frame.partial.as_ref().unwrap().text, r"\operatorname{sim}");
        let blocks = cache.update(&frame, ContentFontSize::Medium).unwrap();
        assert!(matches!(
            &blocks[..],
            [PreviewBlock::Paragraph(_), PreviewBlock::Display { .. }]
        ));
        stream.publish(Some(block(r"\frac{")));
        assert!(
            cache
                .update(&rx.try_recv().unwrap(), ContentFontSize::Medium)
                .is_none()
        );
        stream.finish(r"$$\frac{a}{b}$$");
        let final_frame = rx.try_recv().unwrap();
        assert_eq!(final_frame.completed.len(), 2);
        assert_eq!(final_frame.completed[1].text, r"\frac{a}{b}");
        assert_eq!(
            cache
                .update(&final_frame, ContentFontSize::Medium)
                .unwrap()
                .len(),
            2
        );
    }
}
