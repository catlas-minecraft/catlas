use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    iter::Peekable,
    path::{Path, PathBuf},
};

use catlas_colors::MapColor;
use catlas_renderer::{CHUNK_SIZE, REGION_SIZE, render_mca_bytes, render_mca_bytes_parallel};
use image::{ImageFormat, ImageResult, RgbaImage};
use rayon::prelude::*;
use regex::Regex;

use crate::slippy;

pub struct WorldRenderer {
    regions_iter: Peekable<std::vec::IntoIter<(i32, i32)>>,
    world_path: PathBuf,
    north_top_coords: [[i32; CHUNK_SIZE]; REGION_SIZE],
}

fn discover_regions(world_path: &Path) -> io::Result<Vec<(i32, i32)>> {
    let region_file_regex = Regex::new(r"^r\.(?<x>-?\d+)\.(?<z>-?\d+)\.mca$").unwrap();
    let mut regions: Vec<(i32, i32)> = fs::read_dir(world_path)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_file() {
                return None;
            }

            let file_name = entry.file_name();
            let file_name = file_name.to_str()?;
            let captured = region_file_regex.captures(file_name)?;

            let x: i32 = captured["x"].parse().ok()?;
            let z: i32 = captured["z"].parse().ok()?;

            Some((x, z))
        })
        .collect();

    regions.sort();
    Ok(regions)
}

impl WorldRenderer {
    pub fn new<P: AsRef<Path>>(world_path: P) -> io::Result<WorldRenderer> {
        let world_path = world_path.as_ref();
        let regions = discover_regions(world_path)?;

        let regions_iter = regions.into_iter().peekable();
        let north_top_coords = [[0; CHUNK_SIZE]; REGION_SIZE];

        Ok(WorldRenderer {
            regions_iter,
            world_path: world_path.into(),
            north_top_coords,
        })
    }
}

impl Iterator for WorldRenderer {
    type Item = WorldRenderResult;

    fn next(&mut self) -> Option<Self::Item> {
        let (region_x, region_z, bytes) = loop {
            let (region_x, region_z) = self.regions_iter.next()?;
            let path = self
                .world_path
                .join(format!("r.{region_x}.{region_z}.mca"));
            match fs::read(&path) {
                Ok(bytes) if bytes.len() >= 8192 => break (region_x, region_z, bytes),
                _ => {
                    println!(
                        "Failed to read region file r.{region_x}.{region_z}.mca, skipping..."
                    );
                    continue;
                }
            }
        };

        let Ok(map) = render_mca_bytes(&bytes, &mut self.north_top_coords, |_, _, _| {}) else {
            self.north_top_coords = [[0; CHUNK_SIZE]; REGION_SIZE];
            return Some(WorldRenderResult {
                map: vec![MapColor::none(); CHUNK_SIZE * CHUNK_SIZE],
                x: region_x,
                z: region_z,
            });
        };

        if let Some((next_region_x, next_region_z)) = self.regions_iter.peek() {
            if region_x != *next_region_x || region_z != (next_region_z - 1) {
                self.north_top_coords = [[0; CHUNK_SIZE]; REGION_SIZE];
            }
        }

        Some(WorldRenderResult {
            map,
            x: region_x,
            z: region_z,
        })
    }
}

pub struct WorldRenderResult {
    pub map: Vec<MapColor>,
    pub x: i32,
    pub z: i32,
}

/// Renders all regions in `world_path` to Slippy Map tiles (`min_zoom..=17`) in parallel.
///
/// Regions are grouped by their z16 parent X-column (`px = rx.div_euclid(2)`), so:
/// 1. Each z17 column `(rx = 2*px, 2*px+1)` is walked strictly north-to-south, preserving
///    exact cross-region north-edge shading.
/// 2. z16 parent tiles are accumulated directly in memory from z17 `MapColor` buffers and
///    saved as soon as each `py` block finishes (~2 MiB peak RAM per worker thread, zero
///    z17 disk re-reads or image decodes).
/// 3. Remaining zoom levels `15..=min_zoom` are generated in parallel per zoom level.
pub fn render_world_parallel(
    world_path: &Path,
    out: &Path,
    format: ImageFormat,
    min_zoom: u8,
    threads: Option<usize>,
) -> ImageResult<()> {
    let run = || render_world_parallel_inner(world_path, out, format, min_zoom);
    if let Some(n) = threads {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .map_err(|e| image::ImageError::IoError(io::Error::other(e.to_string())))?;
        pool.install(run)
    } else {
        run()
    }
}

fn render_world_parallel_inner(
    world_path: &Path,
    out: &Path,
    format: ImageFormat,
    min_zoom: u8,
) -> ImageResult<()> {
    let regions = discover_regions(world_path)?;
    if regions.is_empty() {
        return Ok(());
    }

    // Group regions by z16 parent column `px = rx.div_euclid(2)`, then by `py = rz.div_euclid(2)`.
    let mut px_groups: BTreeMap<i32, BTreeMap<i32, [Option<(i32, i32)>; 4]>> = BTreeMap::new();
    for (rx, rz) in regions {
        let px = rx.div_euclid(2);
        let py = rz.div_euclid(2);
        let dx = rx.rem_euclid(2) as usize;
        let dy = rz.rem_euclid(2) as usize;
        // Order slots column-major by dx then dy so each rx column runs north-to-south:
        // slot 0: (dx=0, dy=0), slot 1: (dx=0, dy=1), slot 2: (dx=1, dy=0), slot 3: (dx=1, dy=1)
        px_groups
            .entry(px)
            .or_default()
            .entry(py)
            .or_insert([None; 4])[dx * 2 + dy] = Some((rx, rz));
    }

    let groups: Vec<(i32, Vec<(i32, [Option<(i32, i32)>; 4])>)> = px_groups
        .into_iter()
        .map(|(px, pys)| (px, pys.into_iter().collect()))
        .collect();

    // When there are fewer px-groups than available threads, also parallelize across the 32
    // chunk columns inside each region using Rayon work-stealing.
    let intra_region_parallel = groups.len() < rayon::current_num_threads();
    let generate_z16 = min_zoom < slippy::MAX_ZOOM;

    let z16_tiles_per_group: ImageResult<Vec<Vec<slippy::Tile>>> = groups
        .par_iter()
        .map(|&(px, ref py_rows)| {
            let mut north_cols = [[[0i32; 16]; REGION_SIZE]; 2];
            let mut last_rz = [None::<i32>; 2];
            let mut z16_img = if generate_z16 {
                Some(RgbaImage::new(slippy::SIZE, slippy::SIZE))
            } else {
                None
            };
            let mut written_z16 = Vec::new();

            if generate_z16 {
                fs::create_dir_all(out.join("16").join(px.to_string()))?;
            }

            for &(py, slots) in py_rows {
                if let Some(img) = z16_img.as_mut() {
                    img.as_mut().fill(0);
                }
                let mut z16_has_pixels = false;

                for dx in 0..2usize {
                    for dy in 0..2usize {
                        let Some((rx, rz)) = slots[dx * 2 + dy] else {
                            continue;
                        };
                        if last_rz[dx] != Some(rz - 1) {
                            north_cols[dx] = [[0; 16]; REGION_SIZE];
                        }

                        let file_path = world_path.join(format!("r.{rx}.{rz}.mca"));
                        let bytes = match fs::read(&file_path) {
                            Ok(b) if b.len() >= 8192 => b,
                            _ => {
                                println!(
                                    "Failed to read region file r.{rx}.{rz}.mca, skipping..."
                                );
                                // Matches existing WorldRenderer: skipped unreadable files do not
                                // break last_rz continuity unless a gap exists, wait — existing
                                // WorldRenderer keeps north_top_coords until a valid region renders
                                // or a gap is detected. Resetting on unreadable avoids stale edge.
                                north_cols[dx] = [[0; 16]; REGION_SIZE];
                                last_rz[dx] = None;
                                continue;
                            }
                        };

                        let rendered = if intra_region_parallel {
                            render_mca_bytes_parallel(&bytes, &mut north_cols[dx])
                        } else {
                            render_mca_bytes(&bytes, &mut north_cols[dx], |_, _, _| {})
                        };

                        let Ok(map) = rendered else {
                            north_cols[dx] = [[0; 16]; REGION_SIZE];
                            last_rz[dx] = Some(rz);
                            continue;
                        };
                        last_rz[dx] = Some(rz);

                        if slippy::save_map_colors(out, format, slippy::MAX_ZOOM, (rx, rz), &map)?
                        {
                            if let Some(img) = z16_img.as_mut() {
                                slippy::add_map_child(img, &map, dx as u32, dy as u32);
                                z16_has_pixels = true;
                            }
                        }
                    }
                }

                if z16_has_pixels {
                    if let Some(img) = z16_img.as_ref() {
                        if slippy::save_in_existing_dir(out, format, 16, (px, py), img)? {
                            written_z16.push((px, py));
                        }
                    }
                }
            }

            Ok(written_z16)
        })
        .collect();

    let z16_tiles: HashSet<slippy::Tile> = z16_tiles_per_group?.into_iter().flatten().collect();

    if min_zoom < slippy::MAX_ZOOM - 1 && !z16_tiles.is_empty() {
        slippy::generate_parents_from(out, format, z16_tiles, slippy::MAX_ZOOM - 1, min_zoom)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    fn write_synthetic_region(path: &Path, block: &str, y_sec: i8) {
        let nbt = fastnbt::to_bytes(&fastnbt::nbt!({
            "DataVersion": 5023i32,
            "sections": [{
                "Y": y_sec,
                "block_states": { "palette": [block] }
            }]
        }))
        .unwrap();
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&nbt).unwrap();
        let payload = enc.finish().unwrap();

        let mut buf = vec![0u8; 8192];
        let mut next_sector = 2usize;
        for z in [0usize, 1, 31] {
            for x in [0usize, 15, 31] {
                let len = (payload.len() + 1) as u32;
                let total = 5 + payload.len();
                let sectors = total.div_ceil(4096);
                let slot = z * 32 + x;
                let entry = ((next_sector as u32) << 8) | (sectors as u32);
                buf[slot * 4..slot * 4 + 4].copy_from_slice(&entry.to_be_bytes());
                buf.extend_from_slice(&len.to_be_bytes());
                buf.push(2);
                buf.extend_from_slice(&payload);
                buf.resize(buf.len() + sectors * 4096 - total, 0);
                next_sector += sectors;
            }
        }
        fs::write(path, buf).unwrap();
    }

    #[test]
    fn parallel_png_pyramid_matches_sequential_world_renderer() {
        let base = std::env::temp_dir().join(format!("catlas-world-eq-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let synth_world = base.join("world");
        fs::create_dir_all(&synth_world).unwrap();
        write_synthetic_region(&synth_world.join("r.0.0.mca"), "minecraft:grass_block", 4);
        write_synthetic_region(&synth_world.join("r.0.1.mca"), "minecraft:stone", 5);
        write_synthetic_region(&synth_world.join("r.1.0.mca"), "minecraft:sand", 3);
        write_synthetic_region(&synth_world.join("r.-1.-1.mca"), "minecraft:oak_planks", 6);

        let mut worlds = vec![("synth", synth_world)];
        let assets_world = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/region");
        if assets_world.exists() {
            worlds.push(("assets", assets_world));
        }

        for (label, world) in worlds {
            let seq_dir = base.join(format!("seq-{label}"));
            let par_dir = base.join(format!("par-{label}"));

            // Sequential reference path
            let mut seq_tiles = HashSet::new();
            for res in WorldRenderer::new(&world).unwrap() {
                let mut img = RgbaImage::new(slippy::SIZE, slippy::SIZE);
                for (dst, c) in img.as_mut().chunks_exact_mut(4).zip(res.map.iter()) {
                    dst.copy_from_slice(&c.rgba());
                }
                if slippy::save(
                    &seq_dir,
                    ImageFormat::Png,
                    slippy::MAX_ZOOM,
                    (res.x, res.z),
                    &img,
                )
                .unwrap()
                {
                    seq_tiles.insert((res.x, res.z));
                }
            }
            slippy::generate_parents(&seq_dir, ImageFormat::Png, seq_tiles, 12).unwrap();

            // Parallel streaming path
            render_world_parallel(&world, &par_dir, ImageFormat::Png, 12, Some(4)).unwrap();

            // Compare every generated PNG file pixel-for-pixel across all zoom levels.
            let mut checked = 0usize;
            for zoom in 12..=17u8 {
                let seq_z = seq_dir.join(zoom.to_string());
                let par_z = par_dir.join(zoom.to_string());
                assert_eq!(
                    seq_z.exists(),
                    par_z.exists(),
                    "[{label}] zoom {zoom} existence mismatch"
                );
                if !seq_z.exists() {
                    continue;
                }
                for x_entry in fs::read_dir(&seq_z).unwrap() {
                    let x_entry = x_entry.unwrap();
                    let x_name = x_entry.file_name();
                    for y_entry in fs::read_dir(x_entry.path()).unwrap() {
                        let y_entry = y_entry.unwrap();
                        let y_name = y_entry.file_name();
                        let p_seq = y_entry.path();
                        let p_par = par_z.join(&x_name).join(&y_name);
                        assert!(p_par.exists(), "[{label}] missing parallel tile {:?}", p_par);
                        let img_seq = image::open(&p_seq).unwrap().into_rgba8();
                        let img_par = image::open(&p_par).unwrap().into_rgba8();
                        assert_eq!(
                            img_seq.as_raw(),
                            img_par.as_raw(),
                            "[{label}] pixel mismatch at zoom {zoom} {:?}/{:?}",
                            x_name,
                            y_name
                        );
                        checked += 1;
                    }
                }
            }
            assert!(checked >= 10, "[{label}] expected tiles across zoom 12..=17");
        }
        let _ = fs::remove_dir_all(&base);
    }
}
