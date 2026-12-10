//! Design tokens: the Unicorns suite palette (night purple, lavender text, cyan
//! accent, the icon's violet-to-teal gradient), a small type scale and the
//! springs every animation uses. Same values as browsingUnicorns /
//! writingUnicorns.

use rune::{Color, Spring, TextStyle};

pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    rune::color::hex(&format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or(Color::BLACK)
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// Window background (`#1c1430`).
    pub bg: Color,
    /// Bars and cards: "night" (`#241a3d`).
    pub surface: Color,
    /// Hover / raised surfaces (`#2a1f47`).
    pub surface_hi: Color,
    /// Fields and the deepest wells (`#171126`).
    pub deep: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub line: Color,
    /// Cyan accent (`#5adcff`).
    pub accent: Color,
    /// The suite gradient, left to right: `#3a246e` → `#5b3fa6` → `#2d8fb3`.
    pub gradient: [Color; 3],
}

impl Palette {
    pub fn unicorn() -> Self {
        Self {
            bg: rgb(0x1c, 0x14, 0x30),
            surface: rgb(0x24, 0x1a, 0x3d),
            surface_hi: rgb(0x2a, 0x1f, 0x47),
            deep: rgb(0x17, 0x11, 0x26),
            text: rgb(0xec, 0xe7, 0xff),
            dim: rgb(0xb9, 0xb0, 0xd8),
            faint: rgb(0x7d, 0x73, 0xa3),
            line: rgb(0x2f, 0x23, 0x50),
            accent: accent(),
            gradient: [
                rgb(0x3a, 0x24, 0x6e),
                rgb(0x5b, 0x3f, 0xa6),
                rgb(0x2d, 0x8f, 0xb3),
            ],
        }
    }

    /// The gradient as `linear_gradient` stops.
    pub fn gradient_stops(&self) -> [(f32, Color); 3] {
        [
            (0.0, self.gradient[0]),
            (0.5, self.gradient[1]),
            (1.0, self.gradient[2]),
        ]
    }
}

/// The suite's cyan accent.
pub fn accent() -> Color {
    rgb(0x5a, 0xdc, 0xff)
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
