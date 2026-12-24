use image::{ImageFormat, ImageResult, Rgba, RgbaImage};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

pub const MAX_ZOOM: u8 = 17;
pub const SIZE: u32 = 512;
type Tile = (i32, i32);

pub fn parent((x, y): Tile) -> Tile {
    (x.div_euclid(2), y.div_euclid(2))
}

fn path(out: &Path, format: ImageFormat, zoom: u8, (x, y): Tile) -> PathBuf {
    out.join(zoom.to_string())
        .join(x.to_string())
        .join(format!("{y}.{}", format.extensions_str()[0]))
}

pub fn save(
    out: &Path,
    format: ImageFormat,
    zoom: u8,
    tile: Tile,
    img: &RgbaImage,
) -> ImageResult<bool> {
    if img.pixels().all(|p| p[3] == 0) {
        return Ok(false);
    }
    let file = path(out, format, zoom, tile);
    fs::create_dir_all(file.parent().unwrap())?;
    img.save(file)?;
    Ok(true)
}

pub fn generate_parents(
    out: &Path,
    format: ImageFormat,
    mut children: HashSet<Tile>,
    min_zoom: u8,
) -> ImageResult<()> {
    for zoom in (min_zoom..MAX_ZOOM).rev() {
        let parents: HashSet<_> = children.iter().copied().map(parent).collect();
        let mut written = HashSet::new();
        for (x, y) in parents {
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
            if save(out, format, zoom, (x, y), &img)? {
                written.insert((x, y));
            }
        }
        children = written;
    }
    Ok(())
}

pub fn add_child(dst: &mut RgbaImage, src: &RgbaImage, dx: u32, dy: u32) {
    for sy in 0..SIZE / 2 {
        for sx in 0..SIZE / 2 {
            dst.put_pixel(
                dx * SIZE / 2 + sx,
                dy * SIZE / 2 + sy,
                average(src, 2 * sx, 2 * sy),
            );
        }
    }
}

// Weight colors by coverage so missing pixels don't darken tile edges.
fn average(src: &RgbaImage, x: u32, y: u32) -> Rgba<u8> {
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
    fn sparse_pyramid() -> ImageResult<()> {
        let dir = std::env::temp_dir().join(format!("catlas-test-{}", std::process::id()));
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
