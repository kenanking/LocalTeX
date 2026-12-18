use gpui::{FontWeight, TextRun, WindowTextSystem, px};

use crate::prefs::ContentFontSize;
use crate::table::{self, Slot, Table};

use super::{InlineSeg, PlacedCell, PreviewLayout, segs_from_normalized};

const CELL_PAD_X: f32 = 8.0;
const COMPACT_PAD_X: f32 = 3.5;
// Include the right rule and a pixel for fractional positioning at non-integer display scales.
const INSET: f32 = 2. * CELL_PAD_X + 2.;
const PAD_Y: f32 = 8.;
const MIN_COL: f32 = 56.;
const MIN_ROW: f32 = 28.;
const PROSE_MIN: f32 = 160.;
const HEADER_MIN: f32 = 220.;

pub(crate) fn table_preview_layout(
    table: &Table,
    font: ContentFontSize,
    available: f32,
    partial: bool,
    text_system: &WindowTextSystem,
) -> PreviewLayout {
    let mut slots = table.slot_grid();
    let cols = slots.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return PreviewLayout::default();
    }
    let m = font.metrics();
    let size = px(m.caption);
    // Some OCR tables place a trailing summary label only on the second header row.
    if slots[0].len() + 1 == cols
        && slots[0]
            .iter()
            .any(|s| matches!(s, Slot::Origin { rowspan: 2, .. }))
        && matches!(slots[0].last(), Some(Slot::ColSpan))
        && let Some(row) = slots.get_mut(1)
        && row.len() == cols
        && let Some(Slot::Origin {
            text,
            rowspan: 1,
            colspan: 1,
        }) = row.last_mut()
        && !text.is_empty()
        && !looks_numeric(text)
    {
        let text = std::mem::take(text);
        row.pop();
        slots[0].push(Slot::Origin {
            text,
            rowspan: 2,
            colspan: 1,
        });
    }
    let header_rows = if slots[0]
        .iter()
        .any(|s| matches!(s, Slot::Origin { colspan, rowspan, .. } if *colspan > 1 || *rowspan > 1))
    {
        2
    } else {
        1
    };
    let mut cells = Vec::new();
    let mut widths = vec![MIN_COL; cols];
    let mut minimum = widths.clone();
    let mut numeric = vec![0_i32; cols];
    let mut heights = vec![MIN_ROW; slots.len()];
    for (r, row) in slots.into_iter().enumerate() {
        let header = r < header_rows;
        for (c, slot) in row.into_iter().enumerate() {
            let Slot::Origin {
                text,
                rowspan,
                colspan,
            } = slot
            else {
                continue;
            };
            let segs = segs_from_cell(&text, font);
            let measure = |s: &str| {
                let run = cell_run(s, header);
                f32::from(text_system.layout_line(s, size, &[run], None).width)
            };
            let mut width = 0_f32;
            let mut height = 0.;
            let mut line_height = m.table_line;
            let mut line_width = 0.;
            for seg in &segs {
                match seg {
                    InlineSeg::Text(t) => {
                        for (i, line) in t.split('\n').enumerate() {
                            if i != 0 {
                                width = width.max(line_width);
                                height += line_height;
                                line_height = m.table_line;
                                line_width = 0.;
                            }
                            line_width += measure(line);
                        }
                    }
                    InlineSeg::Math { math, .. } => {
                        line_width += math.width + 8.;
                        line_height = line_height.max(math.height);
                    }
                    InlineSeg::TextScript { nucleus, glyph } => {
                        line_width += measure(nucleus) + glyph.math.width;
                        line_height = line_height.max(glyph.math.height);
                    }
                    InlineSeg::Error { source, .. } => line_width += measure(source),
                }
            }
            width = width.max(line_width).ceil() + INSET;
            if colspan == 1 {
                widths[c] = widths[c].max(width);
                if !header && !matches!(text.trim(), "" | "-" | "–" | "—" | "−") {
                    numeric[c] += if matches!(&segs[..], [InlineSeg::Text(s)] if looks_numeric(s)) {
                        1
                    } else {
                        -1
                    };
                }
            }
            cells.push(PlacedCell {
                row: r,
                col: c,
                rowspan,
                colspan,
                segs,
                header,
                x: 0.,
                y: 0.,
                w: width,
                h: height + line_height + PAD_Y,
                centered: false,
                wrap: false,
            });
        }
    }

    if partial
        && cells
            .first()
            .is_some_and(|c| c.rowspan > 1 && c.colspan == 1)
    {
        widths[0] = widths[0].max(12. * m.caption + INSET);
    }
    // Resolve ordinary cells before distributing merged cells over their tracks.
    let min_width = |cell: &PlacedCell| {
        if matches!(&cell.segs[..], [InlineSeg::Text(_)]) {
            let limit = if cell.header { HEADER_MIN } else { PROSE_MIN };
            cell.w.min(limit * cell.colspan as f32)
        } else {
            cell.w
        }
    };
    for cell in cells.iter().filter(|c| c.colspan == 1) {
        minimum[cell.col] = minimum[cell.col].max(min_width(cell));
    }
    // Tighten the gutters on dense tables before resorting to horizontal scrolling.
    let mut pad_x = CELL_PAD_X;
    if minimum.iter().sum::<f32>() > available {
        pad_x = COMPACT_PAD_X;
        let reduction = 2. * (CELL_PAD_X - pad_x);
        for width in widths.iter_mut().chain(&mut minimum) {
            *width -= reduction;
        }
        for cell in &mut cells {
            cell.w -= reduction;
        }
    }
    for cell in cells.iter().filter(|c| c.colspan > 1) {
        let span = cell.col..cell.col + cell.colspan;
        fit_span(&mut minimum[span.clone()], min_width(cell));
        for i in span.clone() {
            widths[i] = widths[i].max(minimum[i]);
        }
        fit_span(&mut widths[span], cell.w);
    }

    // Only columns with wrappable prose give up space. Wider grids scroll locally.
    let natural = widths.iter().sum::<f32>();
    if natural > available {
        let min = minimum.iter().sum::<f32>();
        let scale = (available - min).max(0.) / (natural - min).max(1.);
        for (w, min) in widths.iter_mut().zip(minimum) {
            *w = min + ((*w - min) * scale).floor();
        }
    }

    for cell in &mut cells {
        let w = widths[cell.col..cell.col + cell.colspan]
            .iter()
            .sum::<f32>();
        cell.centered = cell.colspan > 1 || numeric[cell.col] > 0 || (cell.header && cell.row == 1);
        if cell.w > w
            && let [InlineSeg::Text(s)] = &cell.segs[..]
        {
            cell.wrap = true;
            let run = cell_run(s, cell.header);
            if let Ok(lines) = text_system.shape_text(
                s.clone().into(),
                size,
                &[run],
                Some(px(w - 2. * pad_x - 2.)),
                None,
            ) {
                cell.h = lines
                    .iter()
                    .map(|l| f32::from(l.size(px(m.table_line)).height))
                    .sum::<f32>()
                    + PAD_Y;
            }
        }
        cell.w = w;
        if cell.rowspan == 1 {
            heights[cell.row] = heights[cell.row].max(cell.h);
        }
    }
    for cell in cells.iter().filter(|c| c.rowspan > 1) {
        fit_span(&mut heights[cell.row..cell.row + cell.rowspan], cell.h);
    }
    let offsets = |sizes: &[f32]| {
        let mut offsets = vec![0.];
        for s in sizes {
            offsets.push(offsets.last().unwrap() + s);
        }
        offsets
    };
    let xs = offsets(&widths);
    let ys = offsets(&heights);
    for cell in &mut cells {
        cell.x = xs[cell.col];
        cell.y = ys[cell.row];
        cell.h = ys[cell.row + cell.rowspan] - cell.y;
    }
    PreviewLayout {
        width: xs[cols],
        height: ys[heights.len()],
        pad_x,
        cells,
    }
}

fn fit_span(sizes: &mut [f32], required: f32) {
    let extra = required - sizes.iter().sum::<f32>();
    if extra > 0. {
        let share = (extra / sizes.len() as f32).ceil();
        for size in sizes {
            *size += share;
        }
    }
}

fn cell_run(text: &str, header: bool) -> TextRun {
    let mut run = TextRun {
        len: text.len(),
        ..Default::default()
    };
    if header {
        run.font.weight = FontWeight::MEDIUM;
    }
    run
}

fn segs_from_cell(text: &str, font: ContentFontSize) -> Vec<InlineSeg> {
    let s = table::cell_display_text(text);
    // Keep a measurement in one text run at the table's font size.
    for (op, glyph) in [
        (r"$\pm$", '±'),
        (r"$\uparrow$", '↑'),
        (r"$\downarrow$", '↓'),
    ] {
        if let Some((left, right)) = s.split_once(op)
            && looks_numeric(left)
            && looks_numeric(right)
        {
            return vec![InlineSeg::Text(format!(
                "{}\u{202f}{glyph}\u{202f}{}",
                left.trim(),
                right.trim()
            ))];
        }
    }
    segs_from_normalized(&s, font)
}

fn looks_numeric(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    let mut digit = false;
    for ch in t.chars() {
        if ch.is_ascii_digit() {
            digit = true;
        } else if !ch.is_whitespace()
            && !matches!(ch, '.' | '+' | '-' | '−' | '%' | '±' | '↑' | '↓')
        {
            return false;
        }
    }
    digit
}
