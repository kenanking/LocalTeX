use gpui::{SharedString, WindowTextSystem};

use crate::doc::{Block, BlockKind, BlockRole, MathRun, SnipKind, snip_kind, split_math};
use crate::export::CopyKind;
use crate::math::ScriptKind;
use crate::prefs::{BlockDelim, ContentFontSize, InlineDelim, Prefs, ReadingWidth};
use crate::table;
use std::sync::Arc;
use uuid::Uuid;

mod formula;
mod table_layout;

pub use formula::Formula;
pub(crate) use formula::math_fonts;

#[derive(Clone, Debug)]
pub struct ScriptGlyph {
    pub math: Formula,
    pub tex: String,
    pub kind: ScriptKind,
}

#[derive(Clone, Debug)]
pub enum InlineSeg {
    Text(String),
    Error { source: String, error: String },
    TextScript { nucleus: String, glyph: ScriptGlyph },
    Math { math: Formula, tex: String },
}

fn seg_is_visible(seg: &InlineSeg) -> bool {
    match seg {
        InlineSeg::Text(t) => !t.trim().is_empty(),
        InlineSeg::Error { .. } => true,
        InlineSeg::TextScript { .. } | InlineSeg::Math { .. } => true,
    }
}

#[derive(Clone, Debug)]
pub struct Eqno {
    pub raw: String,
    pub math: Option<Formula>,
}

impl Eqno {
    fn new(raw: String, font: ContentFontSize) -> Self {
        let math = latex_to_math(
            &crate::math::format_eqno(&raw),
            true,
            font.metrics().display_math,
        )
        .ok();
        Self { raw, math }
    }

    pub fn width(&self) -> f32 {
        self.math.as_ref().map(|m| m.width).unwrap_or_else(|| {
            crate::math::format_eqno(&self.raw).chars().count() as f32 * 10.0 + 4.0
        })
    }

    pub fn height(&self) -> f32 {
        self.math.as_ref().map(|m| m.height).unwrap_or(18.0)
    }
}

#[derive(Clone, Debug)]
pub enum PreviewBlock {
    Paragraph(Vec<InlineSeg>),
    Heading {
        role: crate::doc::BlockRole,
        segs: Vec<InlineSeg>,
    },
    Caption(Vec<InlineSeg>),
    Display {
        math: Formula,
        eqno: Option<Eqno>,
    },
    Table(PreviewLayout),
    Fallback(String),
    Error {
        source: String,
        error: String,
    },
}

impl PreviewBlock {
    pub fn has_error(&self) -> bool {
        match self {
            Self::Error { .. } | Self::Fallback(_) => true,
            Self::Paragraph(segs) | Self::Heading { segs, .. } | Self::Caption(segs) => {
                segs.iter().any(|s| matches!(s, InlineSeg::Error { .. }))
            }
            Self::Table(layout) => layout.cells.iter().any(|cell| {
                cell.segs
                    .iter()
                    .any(|s| matches!(s, InlineSeg::Error { .. }))
            }),
            Self::Display { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PreviewLayout {
    pub width: f32,
    pub height: f32,
    pub pad_x: f32,
    pub cells: Vec<PlacedCell>,
}

#[derive(Debug, Clone)]
pub struct PlacedCell {
    pub row: usize,
    pub col: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub segs: Vec<InlineSeg>,
    pub header: bool,
    pub centered: bool,
    pub wrap: bool,
    pub colspan: usize,
    pub rowspan: usize,
}

pub struct DocDerived {
    pub id: Uuid,
    pub revision: u64,
    pub inline_delim: InlineDelim,
    pub block_delim: BlockDelim,
    pub content_font: ContentFontSize,
    pub reading_width: ReadingWidth,
    pub preview: Arc<[PreviewBlock]>,
    pub copy_rows: Vec<DerivedCopyRow>,
}

#[derive(Clone)]
pub struct DerivedCopyRow {
    pub kind: CopyKind,
    pub payload: Arc<str>,
    pub hint: SharedString,
}

pub fn derived_copy_rows(blocks: &[Block], prefs: &Prefs) -> Vec<DerivedCopyRow> {
    crate::export::copy_rows(blocks, prefs)
        .into_iter()
        .map(|row| {
            let hint = if row.kind == CopyKind::MsWord {
                SharedString::from("Paste as Word equation")
            } else {
                SharedString::from(row.text.split_whitespace().collect::<Vec<_>>().join(" "))
            };
            DerivedCopyRow {
                kind: row.kind,
                payload: Arc::from(row.text),
                hint,
            }
        })
        .collect()
}

impl DocDerived {
    pub fn matches(&self, id: Uuid, revision: u64, prefs: &Prefs) -> bool {
        self.id == id
            && self.revision == revision
            && self.inline_delim == prefs.inline_delim
            && self.block_delim == prefs.block_delim
            && self.content_font == prefs.content_font
            && self.reading_width == prefs.reading_width
    }
}

pub(crate) fn should_spawn_derived(ready: bool, cache_hit: bool, busy: bool) -> bool {
    ready && !cache_hit && !busy
}

fn latex_to_math(latex: &str, display: bool, font: f32) -> Result<Formula, String> {
    let layout = layout_math(latex, display)?;
    Ok(Formula::new(&layout, font))
}

pub(crate) fn layout_math(
    latex: &str,
    display: bool,
) -> Result<Arc<mathglyph::MathLayout>, String> {
    let source = compact_tex(latex.trim());
    if source.is_empty() {
        return Err("empty latex".into());
    }
    mathglyph::layout(&source, display)
        .or_else(|error| {
            let inner = strip_env(&source, "aligned").ok_or(error)?;
            mathglyph::layout(&inner, display)
        })
        .map_err(|error| format!("ratex parse: {error}"))
}

/// UniRec (and some LaTeX dumps) insert spaces around tokens (`\mathbf { z }`).
fn compact_tex(s: &str) -> String {
    let mut out = s.split_whitespace().collect::<Vec<_>>().join(" ");
    for (a, b) in [
        (" {", "{"),
        ("{ ", "{"),
        (" }", "}"),
        ("} ", "}"),
        (" _", "_"),
        ("_ ", "_"),
        (" ^", "^"),
        ("^ ", "^"),
    ] {
        while out.contains(a) {
            out = out.replace(a, b);
        }
    }
    out
}

fn strip_env(s: &str, name: &str) -> Option<String> {
    let open = format!("\\begin{{{name}}}");
    let close = format!("\\end{{{name}}}");
    let rest = s.trim().strip_prefix(&open)?.trim();
    let rest = rest.strip_suffix(&close)?.trim();
    let rest = rest.strip_suffix(r"\\").unwrap_or(rest).trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

fn last_attach_char(segs: &[InlineSeg]) -> Option<char> {
    match segs.last()? {
        InlineSeg::Text(t) => t.chars().last(),
        InlineSeg::TextScript { nucleus, .. } => nucleus.chars().last(),
        InlineSeg::Math { .. } | InlineSeg::Error { .. } => None,
    }
}

fn is_orphan_script_body(tex: &str) -> bool {
    let t = tex.trim();
    if t.is_empty() || t.chars().count() > 24 {
        return false;
    }
    if t.contains('+') || t.contains('=') || t.contains('^') || t.contains('_') || t.contains('-') {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    !lower.contains(r"\frac")
        && !lower.contains(r"\sum")
        && !lower.contains(r"\int")
        && !lower.contains(r"\prod")
        && !lower.contains(r"\sqrt")
}

fn script_glyph_for(prev: Option<char>, tex: &str) -> Option<(ScriptKind, String)> {
    if let Some(kind) = crate::math::script_kind(tex) {
        return Some((kind, crate::math::unwrap_script_body(tex).to_string()));
    }
    if prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == ')') && is_orphan_script_body(tex) {
        Some((ScriptKind::Sub, tex.trim().to_string()))
    } else {
        None
    }
}

fn attach_script(segs: &mut Vec<InlineSeg>, glyph: ScriptGlyph) -> bool {
    let Some(InlineSeg::Text(_)) = segs.last() else {
        return false;
    };
    let InlineSeg::Text(nucleus) = segs.pop().expect("last is Text") else {
        return false;
    };
    segs.push(InlineSeg::TextScript { nucleus, glyph });
    true
}

fn push_inline(segs: &mut Vec<InlineSeg>, tex: &str, font: ContentFontSize) {
    if let Some((kind, body)) = script_glyph_for(last_attach_char(segs), tex)
        && let Ok(math) = latex_to_math(&body, false, font.metrics().script)
    {
        let glyph = ScriptGlyph {
            math,
            tex: tex.to_string(),
            kind,
        };
        if attach_script(segs, glyph) {
            return;
        }
    }
    segs.push(
        match latex_to_math(tex, false, font.metrics().inline_math) {
            Ok(math) => InlineSeg::Math {
                math,
                tex: tex.to_string(),
            },
            Err(error) => InlineSeg::Error {
                source: format!("${tex}$"),
                error,
            },
        },
    );
}

fn segs_from_text(text: &str, font: ContentFontSize) -> Vec<InlineSeg> {
    segs_from_normalized(&text.split_whitespace().collect::<Vec<_>>().join(" "), font)
}

fn segs_from_normalized(normalized: &str, font: ContentFontSize) -> Vec<InlineSeg> {
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut segs = Vec::new();
    for run in split_math(normalized) {
        match run {
            MathRun::Text(t) if !t.is_empty() => segs.push(InlineSeg::Text(t)),
            MathRun::Inline(tex) | MathRun::Display(tex) => {
                push_inline(&mut segs, &tex, font);
            }
            MathRun::Text(_) => {}
        }
    }
    segs
}

pub(crate) fn segs_lines(segs: &[InlineSeg]) -> Vec<Vec<InlineSeg>> {
    let mut lines = vec![Vec::new()];
    for seg in segs {
        match seg {
            InlineSeg::Text(t) => {
                let mut parts = t.split('\n');
                if let Some(first) = parts.next()
                    && !first.is_empty()
                {
                    lines
                        .last_mut()
                        .unwrap()
                        .push(InlineSeg::Text(first.to_string()));
                }
                for part in parts {
                    lines.push(Vec::new());
                    if !part.is_empty() {
                        lines
                            .last_mut()
                            .unwrap()
                            .push(InlineSeg::Text(part.to_string()));
                    }
                }
            }
            other => lines.last_mut().unwrap().push(other.clone()),
        }
    }
    if lines.len() == 1 && lines[0].is_empty() {
        lines.clear();
    }
    lines
}

#[cfg(test)]
pub fn inline_preview(text: &str) -> Vec<InlineSeg> {
    segs_from_text(text, ContentFontSize::Medium)
}

fn table_block(
    html: &str,
    font: ContentFontSize,
    reading_width: ReadingWidth,
    partial: bool,
    text: &WindowTextSystem,
) -> PreviewBlock {
    let Some(table) = table::parse_html(html) else {
        return PreviewBlock::Fallback(html.to_string());
    };
    PreviewBlock::Table(table_layout::table_preview_layout(
        &table,
        font,
        reading_width.cap_px(),
        partial,
        text,
    ))
}

fn push_display(tex: &str, fallback: &str, font: ContentFontSize, out: &mut Vec<PreviewBlock>) {
    let canon = crate::math::canonicalize_tex(tex);
    let (body, tags) = crate::math::split_display_tag(&canon);
    let typeset = if body.is_empty() {
        canon.as_str()
    } else {
        body.as_str()
    };
    match latex_to_math(typeset, true, font.metrics().display_math) {
        Ok(math) => {
            let eqno = tags
                .last()
                .filter(|s| !s.is_empty())
                .cloned()
                .map(|raw| Eqno::new(raw, font));
            out.push(PreviewBlock::Display { math, eqno });
        }
        Err(error) => out.push(PreviewBlock::Error {
            source: fallback.to_string(),
            error,
        }),
    }
}

#[cfg(test)]
pub(crate) fn test_text_system() -> WindowTextSystem {
    WindowTextSystem::new(Arc::new(gpui::TextSystem::new(Arc::new(
        gpui::NoopTextSystem,
    ))))
}

#[cfg(test)]
pub fn document_preview(blocks: &[Block]) -> Vec<PreviewBlock> {
    document_preview_with_font(
        blocks,
        ContentFontSize::Medium,
        ReadingWidth::default(),
        &test_text_system(),
    )
}

pub fn document_preview_with_font(
    blocks: &[Block],
    font: ContentFontSize,
    reading_width: ReadingWidth,
    text: &WindowTextSystem,
) -> Vec<PreviewBlock> {
    let formula_only = matches!(snip_kind(blocks), SnipKind::Formula);
    let mut out = Vec::new();
    let mut para: Vec<InlineSeg> = Vec::new();
    let mut prev_body_text = false;
    let flush_para = |para: &mut Vec<InlineSeg>, blocks: &mut Vec<PreviewBlock>| {
        if para.iter().any(seg_is_visible) {
            blocks.push(PreviewBlock::Paragraph(std::mem::take(para)));
        } else {
            para.clear();
        }
    };

    for block in blocks {
        if block.text.trim().is_empty() {
            continue;
        }
        match block.kind {
            BlockKind::Table => {
                flush_para(&mut para, &mut out);
                prev_body_text = false;
                out.push(table_block(&block.text, font, reading_width, false, text));
            }
            BlockKind::Formula => {
                let (body, unwrapped_display) = crate::math::unwrap_formula(&block.text);
                if formula_only || block.display || unwrapped_display {
                    flush_para(&mut para, &mut out);
                    prev_body_text = false;
                    push_display(&body, &body, font, &mut out);
                } else {
                    push_inline(&mut para, &body, font);
                    prev_body_text = false;
                }
            }
            BlockKind::Text => {
                if block.role.interrupts_prose() {
                    flush_para(&mut para, &mut out);
                    prev_body_text = false;
                    let segs = segs_from_text(&block.text, font);
                    if segs.iter().any(seg_is_visible) {
                        match block.role {
                            BlockRole::DocTitle | BlockRole::SectionTitle => {
                                out.push(PreviewBlock::Heading {
                                    role: block.role,
                                    segs,
                                })
                            }
                            BlockRole::Caption => out.push(PreviewBlock::Caption(segs)),
                            BlockRole::Body => {}
                        }
                    }
                    continue;
                }
                if prev_body_text {
                    flush_para(&mut para, &mut out);
                }
                prev_body_text = true;
                for run in split_math(&block.text) {
                    match run {
                        MathRun::Text(t) => {
                            if t.contains('\n') {
                                let parts: Vec<&str> = t.split('\n').collect();
                                for (i, part) in parts.iter().enumerate() {
                                    if !part.is_empty() {
                                        para.push(InlineSeg::Text((*part).to_string()));
                                    }
                                    if i + 1 < parts.len() {
                                        flush_para(&mut para, &mut out);
                                    }
                                }
                            } else if !t.is_empty() {
                                para.push(InlineSeg::Text(t));
                            }
                        }
                        MathRun::Inline(tex) => {
                            push_inline(&mut para, &tex, font);
                        }
                        MathRun::Display(tex) => {
                            flush_para(&mut para, &mut out);
                            push_display(&tex, &format!("$${tex}$$"), font, &mut out);
                        }
                    }
                }
            }
        }
    }
    flush_para(&mut para, &mut out);
    out
}

pub(crate) struct LivePreview {
    text: WindowTextSystem,
    reading_width: ReadingWidth,
    regions: usize,
    stable: Vec<PreviewBlock>,
}

impl LivePreview {
    pub fn new(text: WindowTextSystem, reading_width: ReadingWidth) -> Self {
        Self {
            text,
            reading_width,
            regions: 0,
            stable: Vec::new(),
        }
    }

    pub fn update(
        &mut self,
        draft: &crate::ocr::Draft,
        font: ContentFontSize,
    ) -> Option<Arc<[PreviewBlock]>> {
        let render = |block: &Block, partial| {
            if block.kind != BlockKind::Table {
                return document_preview_with_font(
                    std::slice::from_ref(block),
                    font,
                    self.reading_width,
                    &self.text,
                );
            }
            let PreviewBlock::Table(mut layout) =
                table_block(&block.text, font, self.reading_width, partial, &self.text)
            else {
                return Vec::new();
            };
            // One unreadable formula should not hide the rest of a live table.
            for seg in layout.cells.iter_mut().flat_map(|cell| &mut cell.segs) {
                if let InlineSeg::Error { source, .. } = seg {
                    *seg = InlineSeg::Text(std::mem::take(source));
                }
            }
            vec![PreviewBlock::Table(layout)]
        };
        for block in &draft.completed[self.regions..] {
            let preview = render(block, false);
            if !preview.iter().any(PreviewBlock::has_error) {
                self.stable.extend(preview);
            } else {
                self.stable
                    .push(PreviewBlock::Paragraph(vec![InlineSeg::Text(
                        block.text.clone(),
                    )]));
            }
            self.regions += 1;
        }
        let mut blocks = self.stable.clone();
        if let Some(block) = &draft.partial {
            let active = render(block, true);
            if active.is_empty() || active.iter().any(PreviewBlock::has_error) {
                return None;
            }
            blocks.extend(active);
        }
        (!blocks.is_empty()).then(|| blocks.into())
    }
}

#[cfg(test)]
mod tests;
