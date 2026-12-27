use std::{collections::HashSet, fs, path::Path};

use image::{ImageFormat, ImageResult, RgbaImage};
use rayon::prelude::*;

use crate::{
    encode::save_in_existing_dir,
    slippy::{MAX_ZOOM, SIZE, Tile, add_child, parent, path},
};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::save;
    use image::Rgba;

    #[test]
    fn sparse_pyramid() -> ImageResult<()> {
        let dir = std::env::temp_dir().join(format!("catlas-pyramid-test-{}", std::process::id()));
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
