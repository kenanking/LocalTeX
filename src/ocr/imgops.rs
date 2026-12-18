//! Image helpers: RGB in-memory images, luma/invert, SIMD resize, crops,
//! and formula margin cropping.

use anyhow::{Result, anyhow};
use fast_image_resize::images::{Image as FirImage, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

#[derive(Clone, Debug)]
pub struct RgbImg {
    pub w: u32,
    pub h: u32,
    /// Interleaved RGB8, row-major.
    pub data: Vec<u8>,
}

impl RgbImg {
    pub fn new(w: u32, h: u32, data: Vec<u8>) -> Result<Self> {
        if data.len() != (w as usize) * (h as usize) * 3 {
            return Err(anyhow!("bad buffer size for {}x{}", w, h));
        }
        Ok(Self { w, h, data })
    }

    pub fn blank(w: u32, h: u32, fill: u8) -> Self {
        Self {
            w,
            h,
            data: vec![fill; (w as usize) * (h as usize) * 3],
        }
    }

    pub fn has_strokes(&self, columns: std::ops::Range<u32>) -> bool {
        let pixels = self.data.as_chunks::<3>().0;
        let (w, h) = (self.w as usize, self.h as usize);
        // Ignore narrow frames. Count edges that continue into a neighboring
        // row or column, so scattered pixels don't look like strokes.
        let inset = 2.min(w.min(h) / 8);
        let start = columns.start as usize + inset;
        let end = (columns.end as usize).saturating_sub(inset + 1);
        let edge = |i: usize, j: usize| (0..3).any(|c| pixels[i][c].abs_diff(pixels[j][c]) >= 12);
        let mut horizontal = 0;
        let mut vertical = 0;
        for y in inset..h.saturating_sub(inset + 1) {
            for x in start..end {
                let i = y * w + x;
                horizontal += usize::from(edge(i, i + 1) && edge(i + w, i + w + 1));
                vertical += usize::from(edge(i, i + w) && edge(i + 1, i + w + 1));
                if horizontal >= 4 && vertical >= 4 {
                    return true;
                }
            }
        }
        false
    }
}

/// cv2 COLOR_BGR2GRAY equivalent per pixel.
#[inline]
pub fn luma_of(r: u8, g: u8, b: u8) -> u8 {
    ((77u32 * r as u32 + 150u32 * g as u32 + 29u32 * b as u32 + 128) >> 8) as u8
}

/// Arithmetic mean of per-pixel luma.
pub fn mean_luma(img: &RgbImg) -> f64 {
    let mut acc: u64 = 0;
    for px in img.data.as_chunks::<3>().0 {
        acc += luma_of(px[0], px[1], px[2]) as u64;
    }
    acc as f64 / (img.w as f64 * img.h as f64)
}

/// Invert in place if mean luma < 128. Returns (inverted, luma).
pub fn invert_if_dark(img: &mut RgbImg) -> (bool, f64) {
    let luma = mean_luma(img);
    if luma < 128.0 {
        for v in img.data.iter_mut() {
            *v = 255 - *v;
        }
        (true, luma)
    } else {
        (false, luma)
    }
}

/// SIMD resize via fast_image_resize convolution filters.
pub fn resize(img: &RgbImg, w: u32, h: u32, filter: FilterType) -> Result<RgbImg> {
    if img.w == w && img.h == h {
        return Ok(img.clone());
    }
    let src = ImageRef::new(img.w, img.h, &img.data, PixelType::U8x3)
        .map_err(|e| anyhow!("fir src: {}", e))?;
    let mut dst = FirImage::new(w, h, PixelType::U8x3);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
    resizer
        .resize(&src, &mut dst, &opts)
        .map_err(|e| anyhow!("fir resize: {}", e))?;
    RgbImg::new(w, h, dst.into_vec())
}

/// Crop [x1,y1,x2,y2) with int() truncation semantics; None if empty.
pub fn crop(img: &RgbImg, x1: f32, y1: f32, x2: f32, y2: f32) -> Option<RgbImg> {
    let ix1 = x1 as i64;
    let iy1 = y1 as i64;
    let ix2 = x2 as i64;
    let iy2 = y2 as i64;
    if ix2 <= ix1 || iy2 <= iy1 {
        return None;
    }
    // Python numpy slicing clamps to bounds; coords are pre-clipped anyway.
    let ix1 = ix1.max(0) as u32;
    let iy1 = iy1.max(0) as u32;
    let ix2 = (ix2.max(0) as u32).min(img.w);
    let iy2 = (iy2.max(0) as u32).min(img.h);
    if ix2 <= ix1 || iy2 <= iy1 {
        return None;
    }
    let (w, h) = (ix2 - ix1, iy2 - iy1);
    let mut out = vec![0u8; (w * h * 3) as usize];
    for row in 0..h {
        let src_o = (((iy1 + row) * img.w + ix1) * 3) as usize;
        let dst_o = (row * w * 3) as usize;
        out[dst_o..dst_o + (w * 3) as usize]
            .copy_from_slice(&img.data[src_o..src_o + (w * 3) as usize]);
    }
    Some(RgbImg { w, h, data: out })
}

pub(super) fn centered(src: &RgbImg, w: u32, h: u32) -> RgbImg {
    let mut dst = RgbImg::blank(w, h, 255);
    let (x, y) = ((w - src.w) / 2, (h - src.h) / 2);
    for row in 0..src.h {
        let so = (row * src.w * 3) as usize;
        let doff = (((y + row) * dst.w + x) * 3) as usize;
        dst.data[doff..doff + (src.w * 3) as usize]
            .copy_from_slice(&src.data[so..so + (src.w * 3) as usize]);
    }
    dst
}

pub fn pad_to_unirec_height_128(img: &RgbImg) -> RgbImg {
    const UNIREC_MAX_W: u32 = 960;
    const UNIREC_H128: u32 = 128;
    let target_h = img.w.saturating_mul(UNIREC_H128).div_ceil(UNIREC_MAX_W);
    if target_h <= img.h {
        return img.clone();
    }
    centered(img, img.w, target_h)
}

/// utils.py crop_margin: crop to bounding box of dark-ish pixels after
/// min-max normalization of the grayscale image.
pub fn crop_margin(img: &RgbImg) -> RgbImg {
    let n = (img.w * img.h) as usize;
    let mut gray = vec![0u8; n];
    for (i, px) in img.data.as_chunks::<3>().0.iter().enumerate() {
        gray[i] = luma_of(px[0], px[1], px[2]);
    }
    let max_val = *gray.iter().max().unwrap_or(&0);
    let min_val = *gray.iter().min().unwrap_or(&0);
    if max_val == min_val {
        return img.clone();
    }
    let range = (max_val - min_val) as f64;
    // data = (gray - min) / (max - min) * 255, truncated to u8
    // binary (THRESH_BINARY_INV @ 200): nonzero where data <= 200
    let mut x_min = img.w;
    let mut y_min = img.h;
    let mut x_max = 0u32;
    let mut y_max = 0u32;
    let mut found = false;
    for y in 0..img.h {
        for x in 0..img.w {
            let g = gray[(y * img.w + x) as usize] as f64;
            let d = ((g - min_val as f64) / range * 255.0) as u8;
            if d <= 200 {
                found = true;
                x_min = x_min.min(x);
                y_min = y_min.min(y);
                x_max = x_max.max(x);
                y_max = y_max.max(y);
            }
        }
    }
    if !found {
        return img.clone();
    }
    // cv2.boundingRect: x, y, w, h with w = x_max - x_min + 1
    crop(
        img,
        x_min as f32,
        y_min as f32,
        (x_max + 1) as f32,
        (y_max + 1) as f32,
    )
    .unwrap_or_else(|| img.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centering_puts_odd_padding_on_the_right_and_bottom() {
        let ink = RgbImg::blank(2, 1, 0);
        let view = centered(&ink, 5, 4);
        let mut expected = vec![255; 5 * 4 * 3];
        expected[18..24].fill(0);
        assert_eq!(view.data, expected);
    }

    #[test]
    fn blank_background_ignores_gradients_frames_and_isolated_noise() {
        let mut img = RgbImg::blank(100, 60, 255);
        for (i, pixel) in img.data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (x, y) = (i % 100, i / 100);
            pixel.fill(
                if !(2..98).contains(&x) || !(2..58).contains(&y) || (x + 11 * y) % 197 == 0 {
                    0
                } else {
                    255 - (y / 3) as u8
                },
            );
        }
        assert!(!img.has_strokes(0..img.w));
    }

    #[test]
    fn tiny_plus_on_light_and_dark_backgrounds_is_not_blank() {
        for background in [0, 255] {
            let mut img = RgbImg::blank(1000, 160, background);
            for i in 0..5 {
                for pos in [80 * 1000 + 498 + i, (78 + i) * 1000 + 500] {
                    img.data[pos * 3..pos * 3 + 3].fill(255 - background);
                }
            }
            assert!(img.has_strokes(0..img.w));
            assert!(!img.has_strokes(0..498));
            assert!(!img.has_strokes(503..img.w));
        }
    }
}
