use std::path::{Path, PathBuf};

use catlas_colors::MapColor;
use image::{ImageFormat, RgbaImage};

pub const MAX_ZOOM: u8 = 17;
pub const SIZE: u32 = 512;
pub type Tile = (i32, i32);

#[inline]
pub fn parent((x, y): Tile) -> Tile {
    (x.div_euclid(2), y.div_euclid(2))
}

pub fn path(out: &Path, format: ImageFormat, zoom: u8, (x, y): Tile) -> PathBuf {
    out.join(zoom.to_string())
        .join(x.to_string())
        .join(format!("{y}.{}", format.extensions_str()[0]))
}

/// Downsamples a 512×512 `RgbaImage` into one 256×256 quadrant `(dx, dy)` of `dst`.
/// Colors are weighted by alpha coverage so transparent edges do not darken pixels.
pub fn add_child(dst: &mut RgbaImage, src: &RgbaImage, dx: u32, dy: u32) {
    let half = (SIZE / 2) as usize;
    let src_stride = (SIZE as usize) * 4;
    let dst_stride = (SIZE as usize) * 4;
    let src_raw = src.as_raw();
    let dst_raw = dst.as_mut();
    let dst_x_off = (dx as usize) * half * 4;
    let dst_y_off = (dy as usize) * half;

    for sy in 0..half {
        let row0 = &src_raw[(2 * sy) * src_stride..(2 * sy + 1) * src_stride];
        let row1 = &src_raw[(2 * sy + 1) * src_stride..(2 * sy + 2) * src_stride];
        let dst_row = &mut dst_raw[(dst_y_off + sy) * dst_stride + dst_x_off
            ..(dst_y_off + sy) * dst_stride + dst_x_off + half * 4];

        for sx in 0..half {
            let i0 = sx * 8;
            let p00 = &row0[i0..i0 + 4];
            let p10 = &row0[i0 + 4..i0 + 8];
            let p01 = &row1[i0..i0 + 4];
            let p11 = &row1[i0 + 4..i0 + 8];

            let a00 = u32::from(p00[3]);
            let a10 = u32::from(p10[3]);
            let a01 = u32::from(p01[3]);
            let a11 = u32::from(p11[3]);
            let alpha = a00 + a10 + a01 + a11;

            let out = &mut dst_row[sx * 4..sx * 4 + 4];
            if alpha < 2 {
                out.copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let r = u32::from(p00[0]) * a00
                + u32::from(p10[0]) * a10
                + u32::from(p01[0]) * a01
                + u32::from(p11[0]) * a11;
            let g = u32::from(p00[1]) * a00
                + u32::from(p10[1]) * a10
                + u32::from(p01[1]) * a01
                + u32::from(p11[1]) * a11;
            let b = u32::from(p00[2]) * a00
                + u32::from(p10[2]) * a10
                + u32::from(p01[2]) * a01
                + u32::from(p11[2]) * a11;

            let half_a = alpha / 2;
            out[0] = ((r + half_a) / alpha) as u8;
            out[1] = ((g + half_a) / alpha) as u8;
            out[2] = ((b + half_a) / alpha) as u8;
            out[3] = ((alpha + 2) / 4) as u8;
        }
    }
}

/// Downsamples a 512×512 z17 `&[MapColor]` slice directly into one 256×256 quadrant `(dx, dy)`
/// of a z16 `RgbaImage`, producing bit-identical results to `add_child` without allocating
/// an intermediate z17 `RgbaImage`.
pub fn add_map_child(dst: &mut RgbaImage, src: &[MapColor], dx: u32, dy: u32) {
    let size = SIZE as usize;
    let half = size / 2;
    let dst_stride = size * 4;
    let dst_raw = dst.as_mut();
    let dst_x_off = (dx as usize) * half * 4;
    let dst_y_off = (dy as usize) * half;

    for sy in 0..half {
        let row0 = &src[(2 * sy) * size..(2 * sy + 1) * size];
        let row1 = &src[(2 * sy + 1) * size..(2 * sy + 2) * size];
        let dst_row = &mut dst_raw[(dst_y_off + sy) * dst_stride + dst_x_off
            ..(dst_y_off + sy) * dst_stride + dst_x_off + half * 4];

        for sx in 0..half {
            let c00 = row0[2 * sx].rgba();
            let c10 = row0[2 * sx + 1].rgba();
            let c01 = row1[2 * sx].rgba();
            let c11 = row1[2 * sx + 1].rgba();

            let mut count = 0u32;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            for c in [c00, c10, c01, c11] {
                if c[3] != 0 {
                    count += 1;
                    r += u32::from(c[0]);
                    g += u32::from(c[1]);
                    b += u32::from(c[2]);
                }
            }

            let out = &mut dst_row[sx * 4..sx * 4 + 4];
            match count {
                0 => out.copy_from_slice(&[0, 0, 0, 0]),
                1 => {
                    out[0] = r as u8;
                    out[1] = g as u8;
                    out[2] = b as u8;
                    out[3] = 64;
                }
                2 => {
                    out[0] = ((r + 1) / 2) as u8;
                    out[1] = ((g + 1) / 2) as u8;
                    out[2] = ((b + 1) / 2) as u8;
                    out[3] = 128;
                }
                3 => {
                    out[0] = ((r + 1) / 3) as u8;
                    out[1] = ((g + 1) / 3) as u8;
                    out[2] = ((b + 1) / 3) as u8;
                    out[3] = 191;
                }
                _ => {
                    out[0] = ((r + 2) >> 2) as u8;
                    out[1] = ((g + 2) >> 2) as u8;
                    out[2] = ((b + 2) >> 2) as u8;
                    out[3] = 255;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn signed_coordinates() {
        assert_eq!(
            path(Path::new("out"), ImageFormat::Png, 17, (-1, -1)),
            Path::new("out/17/-1/-1.png")
        );
        assert_eq!(parent((-1, 0)), (-1, 0));
        assert_eq!(parent((-3, 3)), (-2, 1));
        assert_eq!(parent((0, -2)), (0, -1));
    }

    #[test]
    fn alpha_weighted_color() {
        let mut src = RgbaImage::new(SIZE, SIZE);
        src.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        src.put_pixel(1, 0, Rgba([0, 0, 255, 255]));
        let mut dst = RgbaImage::new(SIZE, SIZE);
        add_child(&mut dst, &src, 0, 0);
        assert_eq!(*dst.get_pixel(0, 0), Rgba([128, 0, 128, 128]));
    }
}
