//! Pixels of an image that is already decoded. Reading files is the caller's work.

use std::fmt;

/// An image of 8-bit sRGB pixels with straight alpha, row 0 at the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Bitmap {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bitmap({} x {})", self.width, self.height)
    }
}

impl Bitmap {
    /// The image of `rgba`, four bytes per pixel; `None` when a side is zero or the length does not
    /// match the size.
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))?
            .checked_mul(4)?;
        (bytes > 0 && u64::try_from(rgba.len()) == Ok(bytes)).then_some(Self {
            width,
            height,
            rgba,
        })
    }

    /// The width in pixels, at least 1.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels, at least 1.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, row by row from the top.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The image at half the size, rounded down to at least one pixel a side: each pixel is the mean
    /// of the two by two it covers, weighted by alpha so transparent pixels do not tint the edge.
    /// `None` for an image of one pixel.
    #[must_use]
    pub fn half(&self) -> Option<Self> {
        if self.width == 1 && self.height == 1 {
            return None;
        }
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let stride = self.width as usize * 4;
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height as usize {
            let rows = [y * 2, (y * 2 + 1).min(self.height as usize - 1)];
            for x in 0..width as usize {
                let columns = [x * 2, (x * 2 + 1).min(self.width as usize - 1)];
                let (mut sum, mut alpha) = ([0_u32; 3], 0_u32);
                for row in rows {
                    for column in columns {
                        let at = row * stride + column * 4;
                        let Some([r, g, b, a]) = self.rgba.get(at..at + 4) else {
                            continue;
                        };
                        let a = u32::from(*a);
                        alpha += a;
                        for (s, c) in sum.iter_mut().zip([r, g, b]) {
                            *s += u32::from(*c) * a;
                        }
                    }
                }
                let mean = |v: u32| u8::try_from((v + alpha / 2) / alpha.max(1)).unwrap_or(255);
                rgba.extend(sum.map(mean));
                rgba.push(u8::try_from((alpha + 2) / 4).unwrap_or(255));
            }
        }
        Self::new(width, height, rgba)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_must_match_and_halving_ignores_the_color_of_transparent_pixels() {
        assert!(Bitmap::new(2, 1, vec![0; 7]).is_none());
        assert!(Bitmap::new(0, 1, Vec::new()).is_none());
        let image = Bitmap::new(3, 1, vec![200, 0, 0, 255, 0, 255, 0, 0, 9, 9, 9, 255]).unwrap();
        let half = image.half().unwrap();
        assert_eq!((half.width(), half.height()), (1, 1));
        assert_eq!(half.rgba(), [200, 0, 0, 128]);
        assert!(half.half().is_none());
    }
}
