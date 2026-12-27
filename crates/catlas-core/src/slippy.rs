use std::{
    borrow::Cow,
    collections::HashSet,
    fs::{self, File},
    io::BufWriter,
    path::{Path, PathBuf},
};

use catlas_colors::{GIF_PALETTE_RGB, MapColor, PNG_PALETTE_RGB};
use image::{
    ImageError, ImageFormat, ImageResult, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
    error::{EncodingError, ImageFormatHint},
};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

pub const MAX_ZOOM: u8 = 17;
pub const SIZE: u32 = 512;
pub type Tile = (i32, i32);

pub fn parent((x, y): Tile) -> Tile {
    (x.div_euclid(2), y.div_euclid(2))
}

pub fn path(out: &Path, format: ImageFormat, zoom: u8, (x, y): Tile) -> PathBuf {
    out.join(zoom.to_string())
        .join(x.to_string())
        .join(format!("{y}.{}", format.extensions_str()[0]))
}

/// Fast lossless save directly from z17 `MapColor` pixels without building an `RgbaImage`
/// or running color quantization.
pub fn save_map_colors(
    out: &Path,
    format: ImageFormat,
    zoom: u8,
    tile: Tile,
    map: &[MapColor],
) -> ImageResult<bool> {
    let pixel_count = (SIZE * SIZE) as usize;
    debug_assert_eq!(map.len(), pixel_count);
    let mut indices = vec![0u8; pixel_count];
    let mut non_empty = false;
    for (dst, &color) in indices.iter_mut().zip(map.iter()) {
        let idx = color.palette_index();
        *dst = idx;
        if idx != 0 {
            non_empty = true;
        }
    }
    if !non_empty {
        return Ok(false);
    }

    let file_path = path(out, format, zoom, tile);
    fs::create_dir_all(file_path.parent().unwrap())?;
    let writer = BufWriter::new(File::create(&file_path)?);

    match format {
        ImageFormat::Gif => write_indexed_gif(writer, &GIF_PALETTE_RGB, &indices)?,
        ImageFormat::Png => write_indexed_png(writer, &PNG_PALETTE_RGB, &indices)?,
        _ => {
            let mut img = RgbaImage::new(SIZE, SIZE);
            for (dst, &color) in img.as_mut().chunks_exact_mut(4).zip(map.iter()) {
                dst.copy_from_slice(&color.rgba());
            }
            img.save(&file_path)?;
        }
    }
    Ok(true)
}

pub fn save(
    out: &Path,
    format: ImageFormat,
    zoom: u8,
    tile: Tile,
    img: &RgbaImage,
) -> ImageResult<bool> {
    if img.as_raw().chunks_exact(4).all(|p| p[3] == 0) {
        return Ok(false);
    }
    let file_path = path(out, format, zoom, tile);
    fs::create_dir_all(file_path.parent().unwrap())?;
    save_to_file(&file_path, format, img)?;
    Ok(true)
}

pub(crate) fn save_in_existing_dir(
    out: &Path,
    format: ImageFormat,
    zoom: u8,
    tile: Tile,
    img: &RgbaImage,
) -> ImageResult<bool> {
    if img.as_raw().chunks_exact(4).all(|p| p[3] == 0) {
        return Ok(false);
    }
    let file_path = path(out, format, zoom, tile);
    save_to_file(&file_path, format, img)?;
    Ok(true)
}

fn save_to_file(file_path: &Path, format: ImageFormat, img: &RgbaImage) -> ImageResult<()> {
    let writer = BufWriter::new(File::create(file_path)?);
    match format {
        ImageFormat::Gif => write_fast_rgba_gif(writer, img),
        ImageFormat::Png => {
            let encoder = PngEncoder::new_with_quality(
                writer,
                CompressionType::Fast,
                FilterType::Sub,
            );
            img.write_with_encoder(encoder)
        }
        _ => img.save(file_path),
    }
}

fn gif_err(e: gif::EncodingError) -> ImageError {
    ImageError::Encoding(EncodingError::new(
        ImageFormatHint::Exact(ImageFormat::Gif),
        e,
    ))
}

fn png_err(e: png::EncodingError) -> ImageError {
    ImageError::Encoding(EncodingError::new(
        ImageFormatHint::Exact(ImageFormat::Png),
        e,
    ))
}

fn write_indexed_gif<W: std::io::Write>(
    writer: W,
    palette: &[u8],
    indices: &[u8],
) -> ImageResult<()> {
    let mut encoder =
        gif::Encoder::new(writer, SIZE as u16, SIZE as u16, palette).map_err(gif_err)?;
    let frame = gif::Frame {
        width: SIZE as u16,
        height: SIZE as u16,
        transparent: Some(0),
        buffer: Cow::Borrowed(indices),
        ..gif::Frame::default()
    };
    encoder.write_frame(&frame).map_err(gif_err)
}

fn write_indexed_png<W: std::io::Write>(
    writer: W,
    palette: &[u8],
    indices: &[u8],
) -> ImageResult<()> {
    let mut encoder = png::Encoder::new(writer, SIZE, SIZE);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_palette(palette);
    encoder.set_trns(&[0u8][..]);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_filter(png::FilterType::NoFilter);
    let mut png_writer = encoder.write_header().map_err(png_err)?;
    png_writer.write_image_data(indices).map_err(png_err)
}

/// Fast parent-tile GIF encoder:
/// 1. If the tile has <= 255 unique opaque colors, builds an exact palette (zero quantization).
/// 2. Otherwise falls back to `gif::Frame::from_rgba_speed(..., 10)` (~8-10x faster than speed 1).
fn write_fast_rgba_gif<W: std::io::Write>(writer: W, img: &RgbaImage) -> ImageResult<()> {
    let raw = img.as_raw();
    let mut color_to_idx: FxHashMap<[u8; 3], u8> = FxHashMap::default();
    let mut palette_rgb: Vec<u8> = vec![0, 0, 0]; // index 0 = transparent
    let mut fits_exact = true;

    for p in raw.chunks_exact(4) {
        if p[3] == 0 {
            continue;
        }
        let rgb = [p[0], p[1], p[2]];
        if !color_to_idx.contains_key(&rgb) {
            if color_to_idx.len() >= 255 {
                fits_exact = false;
                break;
            }
            let idx = (color_to_idx.len() + 1) as u8;
            color_to_idx.insert(rgb, idx);
            palette_rgb.extend_from_slice(&rgb);
        }
    }

    if fits_exact {
        let entries = (palette_rgb.len() / 3).next_power_of_two().max(2);
        palette_rgb.resize(entries * 3, 0);
        let mut indices = vec![0u8; (SIZE * SIZE) as usize];
        for (dst, p) in indices.iter_mut().zip(raw.chunks_exact(4)) {
            if p[3] != 0 {
                *dst = color_to_idx[&[p[0], p[1], p[2]]];
            }
        }
        return write_indexed_gif(writer, &palette_rgb, &indices);
    }

    let mut rgba = raw.clone();
    let frame = gif::Frame::from_rgba_speed(SIZE as u16, SIZE as u16, &mut rgba, 10);
    let mut encoder = gif::Encoder::new(writer, SIZE as u16, SIZE as u16, &[]).map_err(gif_err)?;
    encoder.write_frame(&frame).map_err(gif_err)
}

pub fn generate_parents(
    out: &Path,
    format: ImageFormat,
    children: HashSet<Tile>,
    min_zoom: u8,
) -> ImageResult<()> {
    generate_parents_from(out, format, children, MAX_ZOOM, min_zoom)
}

/// Generates parent zoom levels from `child_zoom - 1` down to `min_zoom` in parallel per zoom.
pub fn generate_parents_from(
    out: &Path,
    format: ImageFormat,
    mut children: HashSet<Tile>,
    child_zoom: u8,
    min_zoom: u8,
) -> ImageResult<()> {
    for zoom in (min_zoom..child_zoom).rev() {
        let parents: Vec<Tile> = children
            .iter()
            .copied()
            .map(parent)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();

        // Pre-create unique parent x-directories once per zoom level.
        let xs: HashSet<i32> = parents.iter().map(|&(x, _)| x).collect();
        let zoom_dir = out.join(zoom.to_string());
        for x in xs {
            fs::create_dir_all(zoom_dir.join(x.to_string()))?;
        }

        let written: ImageResult<Vec<Option<Tile>>> = parents
            .par_iter()
            .map(|&(x, y)| {
                let mut img = RgbaImage::new(SIZE, SIZE);
                for dy in 0..2 {
                    for dx in 0..2 {
                        let child = (2 * x + dx, 2 * y + dy);
                        if children.contains(&child) {
                            let src = image::open(path(out, format, zoom + 1, child))?.into_rgba8();
                            add_child(&mut img, &src, dx as u32, dy as u32);
                        }
                    }
                }
                if save_in_existing_dir(out, format, zoom, (x, y), &img)? {
                    Ok(Some((x, y)))
                } else {
                    Ok(None)
                }
            })
            .collect();

        children = written?.into_iter().flatten().collect();
    }
    Ok(())
}

/// Downsamples a 512×512 `RgbaImage` into one 256×256 quadrant `(dx, dy)` of `dst`.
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

// Weight colors by coverage so missing pixels don't darken tile edges.
#[cfg(test)]
fn average(src: &RgbaImage, x: u32, y: u32) -> image::Rgba<u8> {
    use image::Rgba;
    let mut rgb = [0u32; 3];
    let mut alpha = 0;
    for dy in 0..2 {
        for dx in 0..2 {
            let p = src.get_pixel(x + dx, y + dy);
            let a = u32::from(p[3]);
            alpha += a;
            for i in 0..3 {
                rgb[i] += u32::from(p[i]) * a;
            }
        }
    }
    if alpha < 2 {
        return Rgba([0; 4]);
    }
    let [r, g, b] = rgb.map(|v| ((v + alpha / 2) / alpha) as u8);
    Rgba([r, g, b, ((alpha + 2) / 4) as u8])
}

#[cfg(test)]
mod tests {
    use super::*;
    use catlas_colors::{BaseColor, MapColorLevel};
    use image::Rgba;
    use num_traits::FromPrimitive;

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
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([0, 0, 255, 255]));
        assert_eq!(average(&img, 0, 0), Rgba([128, 0, 128, 128]));
    }

    #[test]
    fn indexed_gif_and_png_roundtrip_all_map_colors() -> ImageResult<()> {
        let dir = std::env::temp_dir().join(format!("catlas-palette-rt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;

        let mut map = vec![MapColor::none(); (SIZE * SIZE) as usize];
        let mut idx = 1usize;
        for b in 1u8..=61 {
            let base = BaseColor::from_u8(b).unwrap();
            for level in [
                MapColorLevel::Dark,
                MapColorLevel::Normal,
                MapColorLevel::Light,
                MapColorLevel::Deep,
            ] {
                map[idx] = MapColor::new(base, level);
                idx += 1;
            }
        }

        for format in [ImageFormat::Gif, ImageFormat::Png] {
            assert!(save_map_colors(&dir, format, 17, (0, 0), &map)?);
            let decoded = image::open(path(&dir, format, 17, (0, 0)))?.into_rgba8();
            for (i, &expected) in map.iter().enumerate() {
                let x = (i % SIZE as usize) as u32;
                let y = (i / SIZE as usize) as u32;
                assert_eq!(
                    decoded.get_pixel(x, y).0,
                    expected.rgba(),
                    "mismatch for {format:?} at pixel {i}"
                );
            }
        }

        // Verify add_map_child matches add_child pixel-for-pixel.
        let mut rgba = RgbaImage::new(SIZE, SIZE);
        for (dst, &c) in rgba.as_mut().chunks_exact_mut(4).zip(map.iter()) {
            dst.copy_from_slice(&c.rgba());
        }
        let mut dst_rgba = RgbaImage::new(SIZE, SIZE);
        let mut dst_map = RgbaImage::new(SIZE, SIZE);
        add_child(&mut dst_rgba, &rgba, 1, 1);
        add_map_child(&mut dst_map, &map, 1, 1);
        assert_eq!(dst_rgba.as_raw(), dst_map.as_raw());

        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn sparse_pyramid() -> ImageResult<()> {
        let dir = std::env::temp_dir().join(format!("catlas-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir)?;
        let out = dir.as_path();
        let format = ImageFormat::Png;
        let mut tiles = HashSet::new();
        assert!(!save(out, format, 17, (0, 0), &RgbaImage::new(SIZE, SIZE))?);
        for i in 0..4 {
            let tile = (i % 2, i / 2);
            let img = RgbaImage::from_pixel(SIZE, SIZE, Rgba([i as u8, 0, 0, 255]));
            assert!(save(out, format, 17, tile, &img)?);
            tiles.insert(tile);
        }
        generate_parents(out, format, tiles.clone(), 17)?;
        assert!(!out.join("16").exists());
        assert!(save(
            out,
            format,
            17,
            (-1, -1),
            &RgbaImage::from_pixel(SIZE, SIZE, Rgba([255; 4]))
        )?);
        tiles.insert((-1, -1));
        generate_parents(out, format, tiles, 8)?;
        let negative = image::open(out.join("8/-1/-1.png"))?.into_rgba8();
        assert_eq!(negative.get_pixel(511, 511)[3], 255);
        assert_eq!(negative.get_pixel(510, 511)[3], 0);
        for z in 8..=17 {
            let img = image::open(path(out, format, z, (0, 0)))?.into_rgba8();
            assert_eq!(img.dimensions(), (512, 512));
            if z == 16 {
                for i in 0..4 {
                    assert_eq!(img.get_pixel(i % 2 * 256, i / 2 * 256)[0], i as u8);
                }
            }
            if z == 8 {
                assert_eq!(img.get_pixel(1, 1)[3], 255);
                assert_eq!(img.get_pixel(2, 1)[3], 0);
            }
        }
        assert!(!out.join("7").exists());
        let gif = ImageFormat::Gif;
        let solid = RgbaImage::from_pixel(SIZE, SIZE, Rgba([255; 4]));
        assert!(save(out, gif, 17, (-1, -1), &solid)?);
        generate_parents(out, gif, HashSet::from([(-1, -1)]), 16)?;
        let parent = image::open(out.join("16/-1/-1.gif"))?.into_rgba8();
        assert_eq!(parent.get_pixel(0, 0)[3], 0);
        assert_eq!(parent.get_pixel(511, 511)[3], 255);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
