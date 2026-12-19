//! Read-only mouse selection for preview content.
//!
//! The preview is composed of many small layout elements: paragraphs, table
//! cells, wrapped word runs and inline math. None of them is a native text
//! input, so this module owns the selection state and resolves the pointer
//! against the painted geometry of every text run.
//!
//! Geometry is collected during paint into the shared [`PreviewSel`] for the
//! current frame. A single window-level mouse listener then turns pointer
//! positions into document carets. Every selectable unit (paragraph or table
//! cell) registers an invisible I-beam surface so drags can start in the
//! padding around its text too.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, EntityId, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Styled, StyledText, TextAlign,
    TextLayout, Window, canvas, fill, point, px, rgb,
};

use super::theme;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caret {
    pub key: String,
    pub offset: usize,
}

/// One independently selectable text unit, listed in document order.
///
/// Paragraphs, headings, captions and table cells all share this list. Table
/// cells used to have private keys that could never be reached by a drag
/// from another block (or even from another line of the same cell).
#[derive(Clone, Debug)]
pub struct SelectBlock {
    pub key: String,
    pub text: SharedString,
    /// Inserted before this block when it is not the first block of a copy.
    pub separator: &'static str,
}

impl SelectBlock {
    pub fn flow(key: impl Into<String>, text: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            text: text.into(),
            separator: "\n\n",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DragUnit {
    #[default]
    Char,
    Word,
    Block,
}

#[derive(Clone)]
struct AreaGeometry {
    key: String,
    hitbox: Hitbox,
}

impl AreaGeometry {
    /// The hitbox is clipped by ancestor scroll/overflow masks when tested;
    /// drags use the same visible rectangle.
    fn visible_bounds(&self) -> Bounds<Pixels> {
        self.hitbox
            .bounds
            .intersect(&self.hitbox.content_mask.bounds)
    }
}

#[derive(Clone)]
struct RunGeometry {
    key: String,
    /// Byte offset of this run in its [`SelectBlock`].
    start: usize,
    text: SharedString,
    layout: TextLayout,
    align: TextAlign,
    /// Width of every visual line in the layout, without alignment padding.
    line_widths: Vec<f32>,
}

impl RunGeometry {
    fn index_for_point(&self, position: Point<Pixels>) -> usize {
        let len = self.text.len();
        if len == 0 {
            return 0;
        }
        let bounds = self.layout.bounds();
        let line_height = f32::from(self.layout.line_height());
        if line_height <= 0.0 {
            return 0;
        }
        let top = f32::from(bounds.top());
        let bottom = f32::from(bounds.bottom());
        // A run can share its visual line with taller inline math. Map the
        // pointer by the line it belongs to, not by whether the glyph box
        // happens to contain its y coordinate.
        let y = f32::from(position.y).clamp(top, (bottom - 0.01).max(top));
        let line = (((y - top) / line_height).floor() as usize)
            .min(self.line_widths.len().saturating_sub(1));
        let offset = alignment_offset(
            self.align,
            f32::from(bounds.size.width),
            self.line_widths.get(line).copied().unwrap_or(0.0),
        );
        let mut x = f32::from(position.x);
        // GPUI's caret APIs ignore `text_align`: painting shifts aligned text
        // while `index_for_position`/`position_for_index` stay at the raw
        // bounds origin. Undo the painted shift here; `aligned_position`
        // applies it again when drawing the highlight.
        x -= offset;
        let adjusted = point(px(x), px(y));
        let raw = match self.layout.index_for_position(adjusted) {
            Ok(index) | Err(index) => index.min(len),
        };
        if raw >= len {
            return len;
        }
        let raw = floor_char_boundary(&self.text, raw);
        let next = next_char_boundary(&self.text, raw);
        if next <= raw {
            return raw;
        }
        // `index_for_position` names the glyph under the pointer. For a text
        // caret, snap to the nearer of its two boundaries so dragging onto
        // the last glyph still includes that glyph.
        let p0 = aligned_position(&self.layout, self.align, &self.line_widths, raw);
        let p1 = aligned_position(&self.layout, self.align, &self.line_widths, next);
        if let (Some(p0), Some(p1)) = (p0, p1) {
            let mid = (f32::from(p0.x) + f32::from(p1.x)) * 0.5;
            if f32::from(position.x) > mid {
                return next;
            }
        }
        raw
    }
}

#[derive(Clone, Default)]
pub struct PreviewSel {
    pub anchor: Caret,
    pub head: Caret,
    pub dragging: bool,
    drag_unit: DragUnit,
    blocks: Vec<SelectBlock>,
    runs: Vec<RunGeometry>,
    areas: Vec<AreaGeometry>,
}

impl PreviewSel {
    pub fn clear(&mut self) {
        self.anchor = Caret::default();
        self.head = Caret::default();
        self.dragging = false;
        self.drag_unit = DragUnit::Char;
    }

    /// Geometry belongs to one painted frame. Called once before the preview
    /// blocks are rebuilt.
    pub fn begin_frame(&mut self) {
        self.runs.clear();
        self.areas.clear();
    }

    pub fn set_blocks(&mut self, blocks: Vec<SelectBlock>) {
        self.blocks = blocks;
        self.sanitize();
    }

    fn sanitize(&mut self) {
        if self.anchor.key.is_empty() && self.head.key.is_empty() {
            return;
        }
        if self.anchor.key.is_empty() || self.head.key.is_empty() {
            self.clear();
            return;
        }
        let Some(anchor) = self.offset_limit(&self.anchor.key, self.anchor.offset) else {
            self.clear();
            return;
        };
        let Some(head) = self.offset_limit(&self.head.key, self.head.offset) else {
            self.clear();
            return;
        };
        self.anchor.offset = anchor;
        self.head.offset = head;
    }

    fn offset_limit(&self, key: &str, offset: usize) -> Option<usize> {
        let block = self.block(key)?;
        Some(floor_char_boundary(
            &block.text,
            offset.min(block.text.len()),
        ))
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.ordered()?;
        if start == end {
            return None;
        }
        let ia = self.block_index(&start.key)?;
        let ib = self.block_index(&end.key)?;
        if ia == ib {
            let text = &self.blocks[ia].text;
            return text.get(start.offset..end.offset).map(str::to_string);
        }
        let mut out = String::new();
        for (i, block) in self.blocks.iter().enumerate().take(ib + 1).skip(ia) {
            if i > ia {
                out.push_str(block.separator);
            }
            let slice = if i == ia {
                block.text.get(start.offset..).unwrap_or("")
            } else if i == ib {
                block.text.get(..end.offset).unwrap_or("")
            } else {
                block.text.as_ref()
            };
            out.push_str(slice);
        }
        Some(out)
    }

    /// Byte range inside `key`'s text, if that block is part of the selection.
    pub fn span_in(&self, key: &str) -> Option<Range<usize>> {
        let (start, end) = self.ordered()?;
        let ia = self.block_index(&start.key)?;
        let ib = self.block_index(&end.key)?;
        let i = self.block_index(key)?;
        if i < ia || i > ib {
            return None;
        }
        if ia == ib {
            if start.offset == end.offset {
                return None;
            }
            return Some(start.offset..end.offset);
        }
        let block = &self.blocks[i];
        let range = if i == ia {
            start.offset..block.text.len()
        } else if i == ib {
            0..end.offset
        } else {
            0..block.text.len()
        };
        (range.start < range.end).then_some(range)
    }

    fn ordered(&self) -> Option<(Caret, Caret)> {
        if self.anchor.key.is_empty() || self.head.key.is_empty() {
            return None;
        }
        if self.anchor.key == self.head.key {
            return Some(if self.anchor.offset <= self.head.offset {
                (self.anchor.clone(), self.head.clone())
            } else {
                (self.head.clone(), self.anchor.clone())
            });
        }
        let ia = self.block_index(&self.anchor.key)?;
        let ib = self.block_index(&self.head.key)?;
        Some(if (ia, self.anchor.offset) <= (ib, self.head.offset) {
            (self.anchor.clone(), self.head.clone())
        } else {
            (self.head.clone(), self.anchor.clone())
        })
    }

    fn block_index(&self, key: &str) -> Option<usize> {
        self.blocks.iter().position(|b| b.key == key)
    }

    fn block(&self, key: &str) -> Option<&SelectBlock> {
        self.blocks.iter().find(|b| b.key == key)
    }

    fn add_run(&mut self, run: RunGeometry) {
        self.runs.push(run);
    }

    fn add_area(&mut self, key: String, hitbox: Hitbox) {
        self.areas.push(AreaGeometry { key, hitbox });
    }

    /// The most specific visible area under a position. Error cards live
    /// inside a paragraph's block box, so the smaller detail area must win
    /// over its containing paragraph.
    fn area_under(
        &self,
        position: Point<Pixels>,
        window: Option<&Window>,
    ) -> Option<&AreaGeometry> {
        let mut best: Option<(&AreaGeometry, f32)> = None;
        for area in &self.areas {
            let bounds = area.visible_bounds();
            if bounds.size.width <= px(0.)
                || bounds.size.height <= px(0.)
                || !bounds.contains(&position)
            {
                continue;
            }
            if window.is_some_and(|window| !area.hitbox.is_hovered(window)) {
                continue;
            }
            let area_sq = f32::from(bounds.size.width) * f32::from(bounds.size.height);
            if best.is_none_or(|(_, smallest)| area_sq < smallest) {
                best = Some((area, area_sq));
            }
        }
        best.map(|(area, _)| area)
    }

    /// Start a selection gesture. Returns true when the selection changed.
    pub fn press(
        &mut self,
        position: Point<Pixels>,
        click_count: usize,
        shift: bool,
        window: &Window,
    ) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        // Only the topmost interactive surface may begin a selection. The
        // hitbox check also respects overlays (scrollbar lanes, etc.).
        let Some(area) = self.area_under(position, Some(window)) else {
            return false;
        };
        let key = area.key.clone();
        let caret = self.caret_in_block(&key, position);

        if shift && !self.anchor.key.is_empty() {
            // Shift-click extends the existing anchor, even though the
            // preview's click-away listener deliberately skips modified
            // presses.
            self.head = caret;
            self.dragging = false;
            self.drag_unit = DragUnit::Char;
            return true;
        }

        match click_count {
            2 => {
                let text = self.block(&key).map(|b| b.text.clone()).unwrap_or_default();
                let range = word_range(&text, caret.offset);
                self.anchor = Caret {
                    key: key.clone(),
                    offset: range.start,
                };
                self.head = Caret {
                    key,
                    offset: range.end,
                };
                self.dragging = true;
                self.drag_unit = DragUnit::Word;
            }
            count if count >= 3 => {
                let len = self.block(&key).map_or(0, |b| b.text.len());
                self.anchor = Caret {
                    key: key.clone(),
                    offset: 0,
                };
                self.head = Caret { key, offset: len };
                self.dragging = true;
                self.drag_unit = DragUnit::Block;
            }
            _ => {
                self.anchor = caret.clone();
                self.head = caret;
                self.dragging = true;
                self.drag_unit = DragUnit::Char;
            }
        }
        true
    }

    /// Continue a drag. `left_down` comes from the mouse move event, so a
    /// missed mouse-up cannot leave the selection permanently dragging.
    pub fn drag(&mut self, position: Point<Pixels>, left_down: bool) -> bool {
        if !self.dragging {
            return false;
        }
        if !left_down {
            self.dragging = false;
            return true;
        }
        let Some(pointer) = self.caret_for_drag(position) else {
            return false;
        };
        let Some(head) = self.snapped_head(&pointer) else {
            return false;
        };
        if self.head == head {
            return false;
        }
        self.head = head;
        true
    }

    /// Finish a drag at the release position (the last mouse-move can lag
    /// behind the button-up position).
    pub fn release(&mut self, position: Point<Pixels>) -> bool {
        if !self.dragging {
            return false;
        }
        let changed = self.drag(position, true);
        self.dragging = false;
        changed
    }

    fn snapped_head(&self, pointer: &Caret) -> Option<Caret> {
        let pi = self.block_index(&pointer.key)?;
        let ai = self.block_index(&self.anchor.key)?;
        let text = &self.blocks[pi].text;
        let offset = match self.drag_unit {
            DragUnit::Char => floor_char_boundary(text, pointer.offset.min(text.len())),
            DragUnit::Word => {
                let range = word_range(text, pointer.offset);
                if (pi, pointer.offset) < (ai, self.anchor.offset) {
                    range.start
                } else {
                    range.end
                }
            }
            DragUnit::Block => {
                if pi < ai {
                    0
                } else if pi > ai {
                    text.len()
                } else if pointer.offset < self.anchor.offset {
                    0
                } else {
                    text.len()
                }
            }
        };
        Some(Caret {
            key: pointer.key.clone(),
            offset,
        })
    }

    /// Resolve a drag position even when the pointer has left all text (or
    /// the preview): clamp to the first/last unit or the nearest unit box.
    fn caret_for_drag(&self, position: Point<Pixels>) -> Option<Caret> {
        if self.areas.is_empty() || self.blocks.is_empty() {
            return None;
        }
        let x = f32::from(position.x);
        let y = f32::from(position.y);

        if let Some(area) = self.area_under(position, None) {
            return Some(self.caret_in_block(&area.key, position));
        }

        let mut top = f32::INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        let mut first: Option<&AreaGeometry> = None;
        let mut last: Option<&AreaGeometry> = None;
        for area in &self.areas {
            let bounds = area.visible_bounds();
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                continue;
            }
            let area_top = f32::from(bounds.top());
            let area_bottom = f32::from(bounds.bottom());
            if area_top < top {
                top = area_top;
                first = Some(area);
            }
            if area_bottom >= bottom {
                bottom = area_bottom;
                last = Some(area);
            }
        }
        let first = first?;
        if y < top {
            return Some(Caret {
                key: first.key.clone(),
                offset: 0,
            });
        }
        if y >= bottom {
            let last = last?;
            return Some(Caret {
                key: last.key.clone(),
                offset: self.block(&last.key).map_or(0, |b| b.text.len()),
            });
        }

        // Match lines by vertical distance first. A pointer far to the right
        // of a table row must stay on that row and clamp to its last cell;
        // comparing dx + dy instead would jump up to a wider paragraph above
        // the table because its box reaches further right.
        let mut nearest_dy = f32::INFINITY;
        for area in &self.areas {
            let bounds = area.visible_bounds();
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                continue;
            }
            let dy = if y < f32::from(bounds.top()) {
                f32::from(bounds.top()) - y
            } else if y > f32::from(bounds.bottom()) {
                y - f32::from(bounds.bottom())
            } else {
                0.0
            };
            nearest_dy = nearest_dy.min(dy);
        }
        let mut nearest: Option<(&AreaGeometry, f32)> = None;
        for area in &self.areas {
            let bounds = area.visible_bounds();
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                continue;
            }
            let dy = if y < f32::from(bounds.top()) {
                f32::from(bounds.top()) - y
            } else if y > f32::from(bounds.bottom()) {
                y - f32::from(bounds.bottom())
            } else {
                0.0
            };
            if dy > nearest_dy + 0.5 {
                continue;
            }
            let dx = if x < f32::from(bounds.left()) {
                f32::from(bounds.left()) - x
            } else if x > f32::from(bounds.right()) {
                x - f32::from(bounds.right())
            } else {
                0.0
            };
            if nearest.is_none_or(|(_, best)| dx < best - 0.01) {
                nearest = Some((area, dx));
            }
        }
        let (area, _) = nearest?;
        Some(self.caret_in_block(&area.key, position))
    }

    fn caret_in_block(&self, key: &str, position: Point<Pixels>) -> Caret {
        let caret_at = |offset: usize| Caret {
            key: key.to_string(),
            offset,
        };
        let Some(block) = self.block(key) else {
            return caret_at(0);
        };
        let len = block.text.len();
        let runs: Vec<&RunGeometry> = self.runs.iter().filter(|r| r.key == key).collect();
        if runs.is_empty() {
            return caret_at(0);
        }
        let top = runs
            .iter()
            .map(|r| f32::from(r.layout.bounds().top()))
            .fold(f32::INFINITY, f32::min);
        let bottom = runs
            .iter()
            .map(|r| f32::from(r.layout.bounds().bottom()))
            .fold(f32::NEG_INFINITY, f32::max);
        let x = f32::from(position.x);
        let y = f32::from(position.y);
        if y < top {
            return caret_at(0);
        }
        if y >= bottom {
            return caret_at(len);
        }

        // Pick the visual line by vertical proximity first, then the glyph
        // run on that line by horizontal proximity. This keeps clicks in the
        // blank tail of a wrapped line on that line instead of jumping to a
        // run below that happens to extend under the pointer.
        let mut best_dy = f32::INFINITY;
        for run in &runs {
            let bounds = run.layout.bounds();
            let dy = if y < f32::from(bounds.top()) {
                f32::from(bounds.top()) - y
            } else if y >= f32::from(bounds.bottom()) {
                y - f32::from(bounds.bottom())
            } else {
                0.0
            };
            best_dy = best_dy.min(dy);
        }
        let mut best: Option<(&RunGeometry, f32)> = None;
        for run in &runs {
            let bounds = run.layout.bounds();
            let dy = if y < f32::from(bounds.top()) {
                f32::from(bounds.top()) - y
            } else if y >= f32::from(bounds.bottom()) {
                y - f32::from(bounds.bottom())
            } else {
                0.0
            };
            if dy > best_dy + 0.5 {
                continue;
            }
            let dx = if x < f32::from(bounds.left()) {
                f32::from(bounds.left()) - x
            } else if x > f32::from(bounds.right()) {
                x - f32::from(bounds.right())
            } else {
                0.0
            };
            if best.is_none_or(|(_, best)| dx < best - 0.01) {
                best = Some((run, dx));
            }
        }
        let Some((run, _)) = best else {
            return caret_at(0);
        };
        let local = run.index_for_point(position).min(run.text.len());
        let offset = (run.start + local).min(len);
        caret_at(floor_char_boundary(&block.text, offset))
    }
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3000}'..='\u{303F}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WordClass {
    None,
    Word,
    Cjk,
}

fn word_class(c: char) -> WordClass {
    if is_cjk(c) {
        WordClass::Cjk
    } else if c.is_alphanumeric() || c == '_' || c == '\'' {
        WordClass::Word
    } else {
        WordClass::None
    }
}

/// Double-click word range. Latin/digit words stay together (including a
/// decimal point between digits); CJK runs extend across adjacent ideographs;
/// everything else selects the single character under the pointer.
fn word_range(text: &str, offset: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let offset = floor_char_boundary(text, offset.min(text.len()));
    let before = text[..offset]
        .chars()
        .next_back()
        .map(|c| (offset - c.len_utf8(), c));
    let at = text[offset..].chars().next().map(|c| (offset, c));
    let seed = match (before, at) {
        (_, Some((s, c))) if word_class(c) != WordClass::None => Some((s, c)),
        (Some((s, c)), _) if word_class(c) != WordClass::None => Some((s, c)),
        (Some((s, c)), _) => Some((s, c)),
        (None, Some((s, c))) => Some((s, c)),
        _ => None,
    };
    let Some((seed_start, seed_char)) = seed else {
        return offset..offset;
    };
    let class = word_class(seed_char);
    let mut start = seed_start;
    let mut end = seed_start + seed_char.len_utf8();
    if class == WordClass::None {
        return start..end;
    }
    while let Some(prev_char) = text[..start].chars().next_back() {
        if word_class(prev_char) == class {
            start -= prev_char.len_utf8();
            continue;
        }
        // "20.5": include a connector only when it is between two digits.
        if class == WordClass::Word
            && matches!(prev_char, '.' | ',')
            && text[..start - prev_char.len_utf8()]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_digit())
            && text[start..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        {
            start -= prev_char.len_utf8();
            continue;
        }
        break;
    }
    while let Some(next_char) = text[end..].chars().next() {
        if word_class(next_char) == class {
            end += next_char.len_utf8();
            continue;
        }
        if class == WordClass::Word
            && matches!(next_char, '.' | ',')
            && text[end..]
                .chars()
                .nth(1)
                .is_some_and(|c| c.is_ascii_digit())
            && text[..end]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_digit())
        {
            end += next_char.len_utf8();
            continue;
        }
        break;
    }
    start..end
}

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, i: usize) -> usize {
    let i = floor_char_boundary(s, i);
    match s[i..].chars().next() {
        Some(ch) => i + ch.len_utf8(),
        None => i,
    }
}

/// Horizontal offset GPUI's paint code applies for `TextAlign` (see
/// `aligned_origin_x` in gpui's text line painter).
fn alignment_offset(align: TextAlign, bounds_width: f32, line_width: f32) -> f32 {
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Center => (bounds_width - line_width) * 0.5,
        TextAlign::Right => bounds_width - line_width,
    }
}

fn visual_line_widths(layout: &TextLayout) -> Vec<f32> {
    let mut widths = Vec::new();
    for line in layout.line_layouts() {
        let inner = &line.unwrapped_layout;
        let mut start = 0.0_f32;
        for boundary in &line.wrap_boundaries {
            let x = f32::from(
                inner.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
                    .position
                    .x,
            );
            widths.push((x - start).max(0.0));
            start = x;
        }
        widths.push((f32::from(inner.width) - start).max(0.0));
    }
    if widths.is_empty() {
        widths.push(0.0);
    }
    widths
}

fn aligned_position(
    layout: &TextLayout,
    align: TextAlign,
    line_widths: &[f32],
    index: usize,
) -> Option<Point<Pixels>> {
    let pos = layout.position_for_index(index)?;
    let bounds = layout.bounds();
    let line_height = f32::from(layout.line_height());
    if line_height <= 0.0 || line_widths.is_empty() {
        return Some(pos);
    }
    let line = (((f32::from(pos.y) - f32::from(bounds.top())) / line_height).round() as isize)
        .clamp(0, line_widths.len() as isize - 1) as usize;
    let offset = alignment_offset(
        align,
        f32::from(bounds.size.width),
        line_widths.get(line).copied().unwrap_or(0.0),
    );
    Some(point(px(f32::from(pos.x) + offset), pos.y))
}

pub fn selectable_text(
    element_id: impl Into<SharedString>,
    key: impl Into<String>,
    seg_start: usize,
    text: impl Into<SharedString>,
    sel: Rc<RefCell<PreviewSel>>,
) -> SelectableText {
    let element_id: SharedString = element_id.into();
    let run_text = text.into();
    SelectableText {
        key: key.into(),
        element_id: element_id.into(),
        styled: StyledText::new(run_text.clone()),
        run_text,
        seg_start,
        sel,
    }
}

pub struct SelectableText {
    key: String,
    element_id: ElementId,
    styled: StyledText,
    run_text: SharedString,
    seg_start: usize,
    sel: Rc<RefCell<PreviewSel>>,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.element_id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.styled.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.styled
            .prepaint(None, inspector_id, bounds, state, window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.styled.layout().clone();
        let align = window.text_style().text_align;
        let line_widths = visual_line_widths(&layout);
        let key = self.key.clone();
        let start = self.seg_start;
        let run_len = self.run_text.len();
        let run_text = self.run_text.clone();
        let sel = self.sel.clone();

        let highlight = {
            let mut state = sel.borrow_mut();
            state.add_run(RunGeometry {
                key: key.clone(),
                start,
                text: run_text,
                layout: layout.clone(),
                align,
                line_widths: line_widths.clone(),
            });
            state
                .span_in(&key)
                .and_then(|span| overlap(span, start..start + run_len))
                .map(|span| (span.start - start)..(span.end - start))
        };
        if let Some(range) = highlight {
            paint_selection(&layout, align, &line_widths, range, window);
        }

        self.styled
            .paint(None, inspector_id, bounds, &mut (), &mut (), window, cx);
    }
}

fn overlap(a: Range<usize>, b: Range<usize>) -> Option<Range<usize>> {
    let start = a.start.max(b.start);
    let end = a.end.min(b.end);
    (start < end).then_some(start..end)
}

fn paint_selection(
    layout: &TextLayout,
    align: TextAlign,
    line_widths: &[f32],
    range: Range<usize>,
    window: &mut Window,
) {
    if range.start >= range.end {
        return;
    }
    let (Some(p0), Some(p1)) = (
        aligned_position(layout, align, line_widths, range.start),
        aligned_position(layout, align, line_widths, range.end),
    ) else {
        return;
    };
    let bounds = layout.bounds();
    let line_height = f32::from(layout.line_height());
    if line_height <= 0.0 || line_widths.is_empty() {
        return;
    }
    let top = f32::from(bounds.top());
    let left = f32::from(bounds.left());
    let width = f32::from(bounds.size.width);
    let line_of = |y: Pixels| -> usize {
        (((f32::from(y) - top) / line_height).round() as isize)
            .clamp(0, line_widths.len() as isize - 1) as usize
    };
    let extent = |line: usize| -> (f32, f32) {
        let line_width = line_widths.get(line).copied().unwrap_or(0.0);
        let offset = alignment_offset(align, width, line_width);
        (left + offset, left + offset + line_width)
    };
    let mut color = rgb(theme::ACCENT);
    color.a = 0.22;
    let mut paint = |x0: f32, y0: f32, x1: f32, y1: f32| {
        if x1 > x0 + 0.01 && y1 > y0 + 0.01 {
            window.paint_quad(fill(
                Bounds::from_corners(point(px(x0), px(y0)), point(px(x1), px(y1))),
                color,
            ));
        }
    };

    let first_line = line_of(p0.y);
    let last_line = line_of(p1.y);
    if first_line == last_line {
        let (line_left, line_right) = extent(first_line);
        let x0 = f32::from(p0.x).clamp(line_left, line_right);
        let x1 = f32::from(p1.x).clamp(line_left, line_right);
        paint(
            x0,
            top + first_line as f32 * line_height,
            x1,
            top + (first_line + 1) as f32 * line_height,
        );
        return;
    }
    let (line_left, line_right) = extent(first_line);
    paint(
        f32::from(p0.x).clamp(line_left, line_right),
        top + first_line as f32 * line_height,
        line_right,
        top + (first_line + 1) as f32 * line_height,
    );
    for line in first_line + 1..last_line {
        let (line_left, line_right) = extent(line);
        paint(
            line_left,
            top + line as f32 * line_height,
            line_right,
            top + (line + 1) as f32 * line_height,
        );
    }
    let (line_left, line_right) = extent(last_line);
    paint(
        line_left,
        top + last_line as f32 * line_height,
        f32::from(p1.x).clamp(line_left, line_right),
        top + (last_line + 1) as f32 * line_height,
    );
}

/// An invisible, full-size I-beam surface belonging to one selectable block.
/// It gives clicks in cell padding a caret instead of clearing the selection,
/// and it supplies the bounds used when a drag leaves every text run.
pub fn selection_area(key: impl Into<String>, sel: Rc<RefCell<PreviewSel>>) -> impl IntoElement {
    let key: String = key.into();
    canvas(
        move |bounds, window, _| {
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            sel.borrow_mut().add_area(key, hitbox.clone());
            hitbox
        },
        |_, hitbox, window, _| {
            window.set_cursor_style(CursorStyle::IBeam, &hitbox);
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .size_full()
}

/// Registers the single document-wide mouse listener for one preview frame.
/// It is painted as part of the preview column and receives every window
/// mouse event, so an active drag keeps updating outside the text boxes.
pub fn selection_controller(sel: Rc<RefCell<PreviewSel>>, view: EntityId) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, _cx| {
            let down = sel.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                let changed = down.borrow_mut().press(
                    event.position,
                    event.click_count,
                    event.modifiers.shift,
                    window,
                );
                if changed {
                    cx.notify(view);
                }
            });
            let moving = sel.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let changed = moving.borrow_mut().drag(event.position, event.dragging());
                if changed {
                    cx.notify(view);
                }
            });
            let up = sel;
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                let changed = up.borrow_mut().release(event.position);
                if changed {
                    cx.notify(view);
                }
            });
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .w(px(0.))
    .h(px(0.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(items: &[(&str, &str, &'static str)]) -> Vec<SelectBlock> {
        items
            .iter()
            .map(|(key, text, separator)| SelectBlock {
                key: (*key).into(),
                text: (*text).into(),
                separator,
            })
            .collect()
    }

    fn sel() -> PreviewSel {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[("p-0", "abcdef", "\n\n")]));
        sel
    }

    #[test]
    fn selected_text_single_block() {
        let mut sel = sel();
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 1,
        };
        sel.head = Caret {
            key: "p-0".into(),
            offset: 4,
        };
        assert_eq!(sel.selected_text().as_deref(), Some("bcd"));
    }

    #[test]
    fn selected_text_joins_paragraphs() {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[("p-0", "aaa", "\n\n"), ("p-1", "bbb", "\n\n")]));
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 1,
        };
        sel.head = Caret {
            key: "p-1".into(),
            offset: 2,
        };
        assert_eq!(sel.selected_text().as_deref(), Some("aa\n\nbb"));
    }

    #[test]
    fn selected_text_reverse_drag() {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[
            ("p-0", "before", "\n\n"),
            ("p-1", "aaa", "\n\n"),
            ("p-2", "middle", "\n\n"),
            ("p-3", "bbb", "\n\n"),
            ("p-4", "after", "\n\n"),
        ]));
        sel.anchor = Caret {
            key: "p-3".into(),
            offset: 2,
        };
        sel.head = Caret {
            key: "p-1".into(),
            offset: 1,
        };
        assert_eq!(sel.selected_text().as_deref(), Some("aa\n\nmiddle\n\nbb"));
    }

    #[test]
    fn span_in_middle_paragraph_is_full() {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[
            ("p-0", "aa", "\n\n"),
            ("p-1", "bb", "\n\n"),
            ("p-2", "cc", "\n\n"),
        ]));
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 1,
        };
        sel.head = Caret {
            key: "p-2".into(),
            offset: 1,
        };
        assert_eq!(sel.span_in("p-0"), Some(1..2));
        assert_eq!(sel.span_in("p-1"), Some(0..2));
        assert_eq!(sel.span_in("p-2"), Some(0..1));
        assert_eq!(sel.span_in("p-9"), None);
    }

    #[test]
    fn display_gap_is_not_in_copy() {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[
            ("p-0", "before", "\n\n"),
            ("p-2", "after", "\n\n"),
        ]));
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 0,
        };
        sel.head = Caret {
            key: "p-2".into(),
            offset: 5,
        };
        assert_eq!(sel.selected_text().as_deref(), Some("before\n\nafter"));
    }

    #[test]
    fn table_cells_join_with_tabs_and_newlines() {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[
            ("p-0", "Title", "\n\n"),
            ("c-1-0-0", "A", "\n\n"),
            ("c-1-0-1", "B", "\t"),
            ("c-1-1-0", "C", "\n"),
            ("c-1-1-1", "D", "\t"),
            ("p-2", "Tail", "\n\n"),
        ]));
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 0,
        };
        sel.head = Caret {
            key: "c-1-1-1".into(),
            offset: 1,
        };
        assert_eq!(sel.selected_text().as_deref(), Some("Title\n\nA\tB\nC\tD"));

        sel.anchor = Caret {
            key: "c-1-0-1".into(),
            offset: 0,
        };
        sel.head = Caret {
            key: "p-2".into(),
            offset: 2,
        };
        assert_eq!(sel.selected_text().as_deref(), Some("B\nC\tD\n\nTa"));
        assert_eq!(sel.span_in("c-1-1-0"), Some(0..1));
    }

    #[test]
    fn missing_block_clears_and_offsets_are_clamped() {
        let mut sel = sel();
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 2,
        };
        sel.head = Caret {
            key: "p-0".into(),
            offset: 99,
        };
        sel.set_blocks(blocks(&[("p-0", "abcdef", "\n\n")]));
        assert_eq!(sel.head.offset, 6);
        sel.set_blocks(blocks(&[("p-1", "other", "\n\n")]));
        assert!(sel.anchor.key.is_empty());
    }

    #[test]
    fn stale_offset_snaps_to_a_character_boundary() {
        let mut sel = PreviewSel::default();
        sel.set_blocks(blocks(&[("p-0", "你好", "\n\n")]));
        sel.anchor = Caret {
            key: "p-0".into(),
            offset: 0,
        };
        sel.head = Caret {
            key: "p-0".into(),
            offset: 4,
        };
        sel.set_blocks(blocks(&[("p-0", "你好", "\n\n")]));
        // 4 is in the middle of the second 3-byte character.
        assert_eq!(sel.head.offset, 3);
    }

    #[test]
    fn alignment_offset_matches_the_paint_code() {
        assert_eq!(alignment_offset(TextAlign::Left, 70., 46.), 0.);
        assert_eq!(alignment_offset(TextAlign::Center, 70., 46.), 12.);
        assert_eq!(alignment_offset(TextAlign::Right, 70., 46.), 24.);
    }

    #[test]
    fn word_range_covers_words_numbers_and_cjk() {
        assert_eq!(word_range("hello world", 2), 0..5);
        assert_eq!(word_range("hello world", 7), 6..11);
        assert_eq!(word_range("value is 20.5%.", 11), 9..13);
        assert_eq!(word_range("亮核宽度为三像素", 1), 0..24);
        assert_eq!(word_range("使用，公式", 2), 0..6);
        assert_eq!(word_range("a, b", 1), 0..1);
    }
}
