use std::sync::Arc;

use gpui::{
    App, Bounds, Font, Hsla, PathBuilder, Pixels, Point, Rgba, SharedString, TextAlign, TextRun,
    Window, fill, point, px, size,
};
use mathglyph::{Color, DisplayItem, MathLayout, PathCommand};

#[derive(Clone, Debug)]
pub struct Formula {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
    items: Arc<[Item]>,
}

#[derive(Debug)]
enum Item {
    Glyph(Point<Pixels>, Pixels, SharedString, TextRun),
    Path(Point<Pixels>, Pixels, Arc<Vec<PathCommand>>, bool, Hsla),
    Line(Point<Pixels>, Pixels, Pixels, bool, Hsla),
    Rect(Bounds<Pixels>, Hsla),
}

fn ink(c: Color) -> Hsla {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

fn math_font(name: &str) -> Font {
    let (family, style) = name.split_once('-').unwrap_or((name, ""));
    let mut font = match family {
        "CJK" | "Emoji" => Font::default(),
        _ => gpui::font(format!("KaTeX_{family}")),
    };
    if style.contains("Bold") {
        font = font.bold();
    }
    if style.contains("Italic") {
        font = font.italic();
    }
    font
}

impl Formula {
    pub(super) fn new(layout: &MathLayout, font: f32) -> Self {
        let em = |v: f64| px(v as f32 * font);
        let at = |x, y| point(em(x), em(y));
        let items = layout
            .items()
            .iter()
            .map(|item| match *item {
                DisplayItem::GlyphPath {
                    x,
                    y,
                    scale,
                    ref font,
                    char_code,
                    color,
                } => {
                    // GPUI skips symbol faces without an 'm'. Resolve their outlines off-thread.
                    if !mathglyph::katex_has_m_glyph(font)
                        && let Some(path) = mathglyph::katex_glyph_outline(font, char_code)
                    {
                        return Item::Path(at(x, y), em(scale), path, true, ink(color));
                    }
                    let text: SharedString = char::from_u32(char_code)
                        .unwrap_or(char::REPLACEMENT_CHARACTER)
                        .to_string()
                        .into();
                    let run = TextRun {
                        len: text.len(),
                        font: math_font(font),
                        color: ink(color),
                        ..Default::default()
                    };
                    Item::Glyph(at(x, y), em(scale), text, run)
                }
                DisplayItem::Line {
                    x,
                    y,
                    width,
                    thickness,
                    dashed,
                    color,
                } => Item::Line(at(x, y), em(width), em(thickness), dashed, ink(color)),
                DisplayItem::Rect {
                    x,
                    y,
                    width,
                    height,
                    color,
                } => Item::Rect(
                    Bounds::new(at(x, y), size(em(width), em(height))),
                    ink(color),
                ),
                DisplayItem::Path {
                    x,
                    y,
                    ref commands,
                    fill,
                    color,
                } => Item::Path(
                    at(x, y),
                    px(font),
                    Arc::new(commands.clone()),
                    fill,
                    ink(color),
                ),
            })
            .collect();
        Self {
            width: layout.width * font,
            height: layout.total_height() * font,
            baseline: layout.height * font,
            items,
        }
    }

    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        for item in self.items.iter() {
            match item {
                Item::Glyph(pos, font, text, run) => {
                    let line = window.text_system().shape_line(
                        text.clone(),
                        *font,
                        std::slice::from_ref(run),
                        None,
                    );
                    let top = origin + *pos - point(px(0.), line.ascent);
                    let _ = line.paint(
                        top,
                        line.ascent + line.descent,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                Item::Path(pos, scale, commands, filled, color) => {
                    let at = |x: f64, y: f64| {
                        origin + *pos + point(*scale * x as f32, *scale * y as f32)
                    };
                    let mut path = if *filled {
                        PathBuilder::fill()
                    } else {
                        PathBuilder::stroke(px(0.7))
                    };
                    for cmd in commands.iter() {
                        match *cmd {
                            PathCommand::MoveTo { x, y } => path.move_to(at(x, y)),
                            PathCommand::LineTo { x, y } => path.line_to(at(x, y)),
                            PathCommand::QuadTo { x1, y1, x, y } => {
                                path.curve_to(at(x, y), at(x1, y1))
                            }
                            PathCommand::CubicTo {
                                x1,
                                y1,
                                x2,
                                y2,
                                x,
                                y,
                            } => path.cubic_bezier_to(at(x, y), at(x1, y1), at(x2, y2)),
                            PathCommand::Close => path.close(),
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, *color);
                    }
                }
                Item::Line(pos, width, thickness, dashed, color) => {
                    let h = (*thickness).max(px(1. / window.scale_factor()));
                    let top = origin + *pos - point(px(0.), h / 2.);
                    let dash = if *dashed { h * 3. } else { *width };
                    let mut x = px(0.);
                    while x < *width {
                        let bounds =
                            Bounds::new(top + point(x, px(0.)), size(dash.min(*width - x), h));
                        window.paint_quad(fill(bounds, *color));
                        x += dash * 2.;
                    }
                }
                Item::Rect(rect, color) => {
                    window.paint_quad(fill(Bounds::new(origin + rect.origin, rect.size), *color))
                }
            }
        }
    }
}
