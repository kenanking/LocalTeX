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

// These KaTeX faces declare the same style as their upright counterparts.
// Keep them out of family matching and draw their exact outlines instead.
fn outline_only(face: &str) -> bool {
    matches!(face, "Main-Italic" | "Main-BoldItalic" | "SansSerif-Italic")
}

pub(crate) fn math_fonts() -> Vec<std::borrow::Cow<'static, [u8]>> {
    mathglyph::FONT_FILES
        .iter()
        .filter(|file| {
            let face = file.trim_start_matches("KaTeX_").trim_end_matches(".ttf");
            !outline_only(face)
        })
        .filter_map(|file| mathglyph::font_bytes(file))
        .collect()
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
                    // Font fallback can substitute unrelated glyphs for KaTeX private-use
                    // symbols (e.g. the negation slash). GPUI also skips faces without 'm'.
                    if (outline_only(font)
                        || (0xe000..=0xf8ff).contains(&char_code)
                        || !mathglyph::katex_has_m_glyph(font))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn katex_regular_and_italic_faces_do_not_compete() {
        let fonts = math_fonts();
        for face in [
            "Main-Regular",
            "Main-Bold",
            "SansSerif-Regular",
            "Math-Italic",
            "Math-BoldItalic",
        ] {
            let bytes = mathglyph::font_bytes(&format!("KaTeX_{face}.ttf")).unwrap();
            assert!(fonts.contains(&bytes), "{face}");
        }
        for face in ["Main-Italic", "Main-BoldItalic", "SansSerif-Italic"] {
            let bytes = mathglyph::font_bytes(&format!("KaTeX_{face}.ttf")).unwrap();
            assert!(!fonts.contains(&bytes), "{face}");
            assert!(mathglyph::katex_glyph_outline(face, 'w' as u32).is_some());
        }
    }

    #[test]
    fn text_and_equation_numbers_stay_upright_while_variables_are_italic() {
        let layout = mathglyph::layout(r"x\text{where}(3)-\textit{w}", true).unwrap();
        let formula = Formula::new(&layout, 18.);
        let mut regular = String::new();
        let mut variables = String::new();
        let mut outlines = 0;
        for item in formula.items.iter() {
            match item {
                Item::Glyph(_, _, text, run) if run.font == gpui::font("KaTeX_Main") => {
                    regular.push_str(text)
                }
                Item::Glyph(_, _, text, run) if run.font == gpui::font("KaTeX_Math").italic() => {
                    variables.push_str(text)
                }
                Item::Path(..) => outlines += 1,
                _ => panic!("unexpected math item: {item:?}"),
            }
        }
        assert_eq!(regular, "where(3)−");
        assert_eq!(variables, "x");
        assert_eq!(outlines, 1);
    }
}
