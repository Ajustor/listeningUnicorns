//! Design tokens: a calm dark palette, one accent (derived from the current
//! artwork), a small type scale and the springs every animation uses.

use rune::{Color, Spring, TextStyle};

pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    rune::color::hex(&format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or(Color::BLACK)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub surface: Color,
    pub surface_hi: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub line: Color,
    pub accent: Color,
}

impl Palette {
    pub fn new(accent: Color) -> Self {
        Self {
            bg: rgb(11, 11, 15),
            surface: rgb(22, 22, 28),
            surface_hi: rgb(34, 34, 42),
            text: rgb(244, 244, 245),
            dim: rgb(161, 161, 170),
            faint: rgb(100, 100, 112),
            line: Color::WHITE.alpha(0.07),
            accent,
        }
    }
}

pub fn default_accent() -> Color {
    rgb(167, 139, 250)
}

pub mod font {
    use super::TextStyle;
    pub const HERO: TextStyle = TextStyle::new(26.0, 700.0).tracking(-0.4);
    pub const H1: TextStyle = TextStyle::new(22.0, 700.0).tracking(-0.3);
    pub const H2: TextStyle = TextStyle::new(17.0, 650.0);
    pub const BODY: TextStyle = TextStyle::new(14.5, 500.0);
    pub const SMALL: TextStyle = TextStyle::new(12.5, 450.0);
    pub const TINY: TextStyle = TextStyle::new(11.0, 500.0);
    pub const NAV: TextStyle = TextStyle::new(10.5, 600.0);
}

/// Springs: `SNAPPY` for small controls, `SMOOTH` for panels and layout.
pub const SNAPPY: Spring = Spring::new(0.22, 0.12);
pub const SMOOTH: Spring = Spring::new(0.42, 0.08);
pub const BOUNCY: Spring = Spring::new(0.5, 0.3);

/// Window width above which the desktop layout (sidebar + bottom bar) is used.
pub const WIDE: f32 = 820.0;
