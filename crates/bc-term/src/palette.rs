use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb as VteRgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// How light it looks, from 0 to 1 (WCAG).
    fn luminance(self) -> f32 {
        let linear = |c: u8| {
            let c = f32::from(c) / 255.;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(self.0) + 0.7152 * linear(self.1) + 0.0722 * linear(self.2)
    }

    /// How well one is seen on the other, from 1 to 21 (WCAG).
    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance() + 0.05, other.luminance() + 0.05);
        a.max(b) / a.min(b)
    }

    /// A third of the way to `background`, so that it is fainter on any.
    fn dim(self, background: Self) -> Self {
        let f = |c: u8, b: u8| ((u16::from(c) * 2 + u16::from(b)) / 3) as u8;
        Rgb(f(self.0, background.0), f(self.1, background.1), f(self.2, background.2))
    }
}

impl From<VteRgb> for Rgb {
    fn from(c: VteRgb) -> Self {
        Rgb(c.r, c.g, c.b)
    }
}

impl From<Rgb> for VteRgb {
    fn from(c: Rgb) -> Self {
        VteRgb { r: c.0, g: c.1, b: c.2 }
    }
}

/// The theme colors of a terminal. Programs can override them (OSC 4/10/11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub ansi: [Rgb; 16],
}

impl Palette {
    pub const DARK: Palette = Palette {
        foreground: Rgb::hex(0xd8dbe2),
        background: Rgb::hex(0x16181d),
        cursor: Rgb::hex(0xd8dbe2),
        ansi: [
            Rgb::hex(0x23262e),
            Rgb::hex(0xe5686d),
            Rgb::hex(0x86c27c),
            Rgb::hex(0xdfb566),
            Rgb::hex(0x6ea6ec),
            Rgb::hex(0xbd8ae0),
            Rgb::hex(0x5fc0c4),
            Rgb::hex(0xc4c8d1),
            Rgb::hex(0x6b7280),
            Rgb::hex(0xf28b8f),
            Rgb::hex(0xa5d99c),
            Rgb::hex(0xf0ce8b),
            Rgb::hex(0x94c0f7),
            Rgb::hex(0xd3abf0),
            Rgb::hex(0x86d8db),
            Rgb::hex(0xf3f4f7),
        ],
    };

    pub const LIGHT: Palette = Palette {
        foreground: Rgb::hex(0x24272e),
        background: Rgb::hex(0xfcfcfd),
        cursor: Rgb::hex(0x24272e),
        ansi: [
            Rgb::hex(0x24272e),
            Rgb::hex(0xc0343b),
            Rgb::hex(0x2f7d32),
            Rgb::hex(0x8f6200),
            Rgb::hex(0x2563c4),
            Rgb::hex(0x8a3fb8),
            Rgb::hex(0x0f7a80),
            // Programs write text in both whites, so they are grays here.
            Rgb::hex(0x5d6470),
            Rgb::hex(0x6e7582),
            Rgb::hex(0xd1373f),
            Rgb::hex(0x35803a),
            Rgb::hex(0x9c6b00),
            Rgb::hex(0x3271d6),
            Rgb::hex(0x9b4fca),
            Rgb::hex(0x147d84),
            Rgb::hex(0x3a3f4a),
        ],
    };

    pub fn is_dark(&self) -> bool {
        self.background.luminance() < 0.5
    }

    /// The color of a palette index as OSC queries number them: 0-255, then
    /// the named colors (256 foreground, 257 background, 258 cursor...).
    pub(crate) fn index(&self, i: usize) -> Rgb {
        match i {
            0..=15 => self.ansi[i],
            16..=231 => {
                let i = i - 16;
                let level = |n: usize| if n == 0 { 0 } else { (n * 40 + 55) as u8 };
                Rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            232..=255 => {
                let v = ((i - 232) * 10 + 8) as u8;
                Rgb(v, v, v)
            }
            _ if i == NamedColor::Background as usize => self.background,
            _ if i == NamedColor::Cursor as usize => self.cursor,
            _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                self.ansi[i - NamedColor::DimBlack as usize].dim(self.background)
            }
            _ if i == NamedColor::DimForeground as usize => self.foreground.dim(self.background),
            _ => self.foreground,
        }
    }

    pub(crate) fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        let i = match color {
            Color::Spec(rgb) => return rgb.into(),
            Color::Indexed(i) => i as usize,
            Color::Named(n) => n as usize,
        };
        overrides[i].map_or_else(|| self.index(i), Rgb::from)
    }

    /// A color as the DIM attribute shows it.
    pub(crate) fn dimmed(&self, color: Color, overrides: &Colors) -> Rgb {
        self.resolve(color, overrides).dim(self.background)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_can_be_read_in_every_color() {
        assert!(Palette::DARK.is_dark() && !Palette::LIGHT.is_dark());
        for palette in [Palette::DARK, Palette::LIGHT] {
            let contrast = |color: Rgb| color.contrast(palette.background);
            assert!(contrast(palette.foreground) > 10.);
            let dim = contrast(palette.index(NamedColor::DimForeground as usize));
            assert!((4.5..9.).contains(&dim), "dim: {dim}");
            // Black on the dark one is for backgrounds.
            let first = if palette.is_dark() { 1 } else { 0 };
            for (i, color) in palette.ansi.iter().enumerate().skip(first) {
                let least = if i == 8 { 3. } else { 4.5 };
                assert!(contrast(*color) >= least, "{i}: {}", contrast(*color));
            }
        }
    }

    #[test]
    fn color_cube_and_grays() {
        let p = Palette::DARK;
        assert_eq!(p.index(16), Rgb(0, 0, 0));
        assert_eq!(p.index(196), Rgb(255, 0, 0));
        assert_eq!(p.index(231), Rgb(255, 255, 255));
        assert_eq!(p.index(232), Rgb(8, 8, 8));
        assert_eq!(p.index(255), Rgb(238, 238, 238));
        assert_eq!(p.index(257), p.background);
    }
}
