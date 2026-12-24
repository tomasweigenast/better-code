//! Block elements (U+2580-U+259F) as rectangles. Fonts leave gaps between
//! them at most line heights, so UIs paint them instead of using glyphs.

/// Rectangles in cell fractions (x, y, width, height) and their opacity.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub rects: Vec<(f32, f32, f32, f32)>,
    pub alpha: f32,
}

pub fn block(c: char) -> Option<Block> {
    let solid = |rects: &[(f32, f32, f32, f32)]| Some(Block { rects: rects.to_vec(), alpha: 1. });
    let shade = |alpha| Some(Block { rects: vec![(0., 0., 1., 1.)], alpha });
    let code = c as u32;
    match code {
        0x2580 => solid(&[(0., 0., 1., 0.5)]),
        // Lower one eighth to full block.
        0x2581..=0x2588 => {
            let h = (code - 0x2580) as f32 / 8.;
            solid(&[(0., 1. - h, 1., h)])
        }
        // Left seven eighths to left one eighth.
        0x2589..=0x258f => solid(&[(0., 0., (0x2590 - code) as f32 / 8., 1.)]),
        0x2590 => solid(&[(0.5, 0., 0.5, 1.)]),
        0x2591 => shade(0.25),
        0x2592 => shade(0.5),
        0x2593 => shade(0.75),
        0x2594 => solid(&[(0., 0., 1., 0.125)]),
        0x2595 => solid(&[(0.875, 0., 0.125, 1.)]),
        // Quadrants: bits are upper left, upper right, lower left, lower right.
        0x2596..=0x259f => {
            const QUADRANTS: [u8; 10] =
                [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111];
            let bits = QUADRANTS[(code - 0x2596) as usize];
            let mut rects = Vec::with_capacity(3);
            for (bit, x, y) in [(8, 0., 0.), (4, 0.5, 0.), (2, 0., 0.5), (1, 0.5, 0.5)] {
                if bits & bit != 0 {
                    rects.push((x, y, 0.5, 0.5));
                }
            }
            Some(Block { rects, alpha: 1. })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        assert_eq!(block('█').unwrap().rects, [(0., 0., 1., 1.)]);
        assert_eq!(block('▌').unwrap().rects, [(0., 0., 0.5, 1.)]);
        assert_eq!(block('▄').unwrap().rects, [(0., 0.5, 1., 0.5)]);
        assert_eq!(block('▛').unwrap().rects, [(0., 0., 0.5, 0.5), (0.5, 0., 0.5, 0.5), (0., 0.5, 0.5, 0.5)]);
        assert_eq!(block('▝').unwrap().rects, [(0.5, 0., 0.5, 0.5)]);
        assert_eq!(block('a'), None);
    }
}
