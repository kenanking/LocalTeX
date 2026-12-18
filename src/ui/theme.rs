use gpui::{BoxShadow, Pixels, Rgba, StyleRefinement, Styled, px, rgb, rgba};

pub const RADIUS_TAG: Pixels = px(4.);
pub const RADIUS_CONTROL: Pixels = px(8.);
pub const RADIUS_GROUP: Pixels = px(12.);
pub const RADIUS_PANEL: Pixels = px(16.);
pub const RADIUS_CARD: Pixels = px(16.);
pub const RADIUS_BOARD: Pixels = px(24.);

// Folio Light ("Archival Press"): warm cotton chrome, crisp paper, Prussian ink.
pub const BG: u32 = 0xf3f2ee;
pub const BG_RAISED: u32 = 0xffffff;
pub const BG_SUNKEN: u32 = 0xeae8e2;
pub const BG_EDITOR: u32 = 0xf6f5f1;
pub const TEXT: u32 = 0x141413;
/// Preview document ink (body, formulas). Chrome stays `TEXT`/`MUTED`.
pub const INK: u32 = 0x111110;
pub const MUTED: u32 = 0x626059;
pub const ACCENT: u32 = 0x1b4399;
pub const DANGER: u32 = 0xb42318;
pub const OK: u32 = 0x266b4c;
pub const WARN: u32 = 0x9a5b13;
pub const BORDER: u32 = 0xe4e2da;
pub const BORDER_SOFT: u32 = 0xeceae3;
pub const PAPER: u32 = 0xfbfaf7;
pub const PAPER_DOT: u32 = 0xc8c4bc;
pub const PAPER_RULE: u32 = 0xc9d3e4;
/// Booktabs top/bottom table rule ink.
pub const TABLE_RULE: u32 = 0x22211e;
pub const ACCENT_SOFT_FILL: u32 = 0xe4e8f0;
pub const ACCENT_BORDER: u32 = 0xbfc9e0;
pub const ON_ACCENT: u32 = 0xffffff;
/// Off-state track for toggle switches.
pub const TRACK_OFF: u32 = 0xd4d1c7;
/// Neutral ink used for subtle splitter grabbers.
pub const SPLITTER_INK: u32 = 0x141413;
/// Neutral segment in composition bars (the part that is not ours).
pub const SEG_NEUTRAL: u32 = 0x94a3b8;

pub fn accent_soft() -> Rgba {
    rgba(0x1b439916)
}

pub fn focus_ring(style: StyleRefinement) -> StyleRefinement {
    style.shadow(vec![
        BoxShadow::new(px(0.), px(0.), rgb(ACCENT).into()).spread_radius(px(2.)),
        BoxShadow::new(px(0.), px(0.), rgb(BG_RAISED).into()).spread_radius(px(1.)),
    ])
}

/// Subtle elevation for floating white pills, buttons, and selected rows.
pub fn pill_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(1.), rgba(0x14141312).into()).blur_radius(px(2.)),
        BoxShadow::new(px(0.), px(0.), rgba(0x1414130a).into()).spread_radius(px(1.)),
    ]
}

/// Soft sheet shadow for the original scan image resting on the proofing mat.
pub fn sheet_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(4.), rgba(0x14141314).into()).blur_radius(px(14.)),
        BoxShadow::new(px(0.), px(0.), rgba(0x1414130f).into()).spread_radius(px(1.)),
    ]
}

/// Subtle micro-dot ink for the original-image proofing mat.
pub fn loupe_dot() -> Rgba {
    rgba(0x14141316)
}

pub fn danger_soft() -> Rgba {
    rgb(0xfef2f2)
}

pub fn row_hover() -> Rgba {
    rgba(0x1414130c)
}

/// Translucent gallery scrim (~0.54).
pub fn overlay_scrim() -> Rgba {
    rgba(0x1111108a)
}

/// Light frost veil for file intake.
pub fn intake_scrim() -> Rgba {
    rgba(0xf3f2eec9)
}

pub fn hud_pill() -> Rgba {
    rgba(0x1212169e)
}

pub fn hud_pill_hover() -> Rgba {
    rgba(0x121216d1)
}

pub fn nav_disc() -> Rgba {
    rgba(0xffffffe6)
}

pub fn film_selected_ring() -> Rgba {
    rgba(0xffffffe6)
}

pub fn status_color(kind: StatusKind) -> Rgba {
    match kind {
        StatusKind::Idle => rgb(0x9ca3af),
        StatusKind::Ready => rgb(OK),
        StatusKind::Busy => rgb(WARN),
        StatusKind::Error => rgb(DANGER),
    }
}

#[derive(Clone, Copy)]
pub enum StatusKind {
    Idle,
    Ready,
    Busy,
    Error,
}

#[cfg(target_os = "windows")]
pub const SOURCE_FONT: &str = "Consolas";
#[cfg(not(target_os = "windows"))]
pub const SOURCE_FONT: &str = "monospace";

#[cfg(target_os = "windows")]
pub const SERIF_FONT: &str = "Cambria";
#[cfg(not(target_os = "windows"))]
pub const SERIF_FONT: &str = "serif";
