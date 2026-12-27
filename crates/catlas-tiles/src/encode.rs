use std::{
    borrow::Cow,
    fs::{self, File},
    io::BufWriter,
    path::Path,
};

use catlas_colors::{GIF_PALETTE_RGB, MapColor, PNG_PALETTE_RGB};
use image::{
    ImageError, ImageFormat, ImageResult, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
    error::{EncodingError, ImageFormatHint},
};
use rustc_hash::FxHashMap;

use crate::slippy::{SIZE, Tile, path};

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
            let encoder =
                PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Sub);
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
/// 2. Otherwise falls back to `gif::Frame::from_rgba_speed(..., 10)`.
fn write_fast_rgba_gif<W: std::io::Write>(writer: W, img: &RgbaImage) -> ImageResult<()> {
    let raw = img.as_raw();
    let mut color_to_idx: FxHashMap<[u8; 3], u8> = FxHashMap::default();
    let mut palette_rgb: Vec<u8> = vec![0, 0, 0];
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slippy::{add_child, add_map_child};
    use catlas_colors::{BaseColor, MapColorLevel};
    use num_traits::FromPrimitive;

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
}
