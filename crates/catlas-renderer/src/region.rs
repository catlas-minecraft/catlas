use catlas_anvil::{DecompressScratch, McaBuffer, McaFile};
use catlas_colors::{BaseColor, MapColor};

use crate::{error::Result, render_chunk_nbt};

pub const CHUNK_SIZE: usize = 16;
pub const REGION_SIZE: usize = 32;
pub const Y_BOTTOM: i32 = -64;

/// Reusable per-thread / per-region scratch buffers for decompression and palette resolution.
pub struct RenderScratch {
    io: DecompressScratch,
    colors_buf: Vec<Option<BaseColor>>,
}

impl RenderScratch {
    pub fn new() -> Self {
        Self {
            io: DecompressScratch::new(),
            colors_buf: Vec::with_capacity(64),
        }
    }
}

impl Default for RenderScratch {
    fn default() -> Self {
        Self::new()
    }
}

/// Single-threaded full-region renderer operating on an in-memory `.mca` byte slice.
/// Reports each chunk's southern edge heights (including missing chunks) in local coordinates.
pub fn render_mca_bytes(
    data: &[u8],
    north_y_coords: &mut [[i32; CHUNK_SIZE]; REGION_SIZE],
    mut record: impl FnMut(usize, usize, &[i32; CHUNK_SIZE]),
) -> Result<Vec<MapColor>> {
    let mca = McaBuffer::new(data)?;
    let mut scratch = RenderScratch::new();
    let mut map = vec![MapColor::none(); CHUNK_SIZE * CHUNK_SIZE * REGION_SIZE * REGION_SIZE];

    for x in 0..REGION_SIZE {
        for z in 0..REGION_SIZE {
            let chunk_map =
                render_mca_chunk_from_buf(&mca, x, z, &mut north_y_coords[x], &mut scratch)?;
            record(x, z, &north_y_coords[x]);
            copy_chunk_into_region(&mut map, x, z, &chunk_map);
        }
    }

    Ok(map)
}

/// Multi-threaded full-region renderer that parallelizes across the 32 independent
/// chunk columns (`x = 0..32`) using Rayon work-stealing.
#[cfg(feature = "parallel")]
pub fn render_mca_bytes_parallel(
    data: &[u8],
    north_y_coords: &mut [[i32; CHUNK_SIZE]; REGION_SIZE],
) -> Result<Vec<MapColor>> {
    use rayon::prelude::*;

    let mca = McaBuffer::new(data)?;
    let cols: Result<Vec<Vec<[MapColor; 256]>>> = north_y_coords
        .par_iter_mut()
        .enumerate()
        .map_init(RenderScratch::new, |scratch, (x, north)| {
            let mut col = Vec::with_capacity(REGION_SIZE);
            for z in 0..REGION_SIZE {
                col.push(render_mca_chunk_from_buf(&mca, x, z, north, scratch)?);
            }
            Ok(col)
        })
        .collect();
    let cols = cols?;

    let mut map = vec![MapColor::none(); CHUNK_SIZE * CHUNK_SIZE * REGION_SIZE * REGION_SIZE];
    for (x, col) in cols.iter().enumerate() {
        for (z, chunk_map) in col.iter().enumerate() {
            copy_chunk_into_region(&mut map, x, z, chunk_map);
        }
    }
    Ok(map)
}

#[inline]
fn copy_chunk_into_region(map: &mut [MapColor], x: usize, z: usize, chunk_map: &[MapColor; 256]) {
    let start = x * CHUNK_SIZE + z * (CHUNK_SIZE * CHUNK_SIZE) * REGION_SIZE;
    for chunk_z in 0..CHUNK_SIZE {
        let dst = start + chunk_z * CHUNK_SIZE * REGION_SIZE;
        let src = chunk_z * CHUNK_SIZE;
        map[dst..dst + CHUNK_SIZE].copy_from_slice(&chunk_map[src..src + CHUNK_SIZE]);
    }
}

/// Renders one chunk from an in-memory `McaBuffer`, reusing `scratch`.
pub fn render_mca_chunk_from_buf(
    mca: &McaBuffer<'_>,
    x: usize,
    z: usize,
    north: &mut [i32; CHUNK_SIZE],
    scratch: &mut RenderScratch,
) -> Result<[MapColor; 256]> {
    if let Some(nbt) = mca.read_chunk_nbt(x, z, &mut scratch.io)? {
        return render_chunk_nbt(nbt, x, z, north, &mut scratch.colors_buf);
    }
    north.fill(Y_BOTTOM);
    Ok([MapColor::none(); 256])
}

/// Renders one chunk from an on-demand `McaFile`, reusing `scratch`.
pub fn render_mca_chunk_from_file(
    mca: &mut McaFile,
    x: usize,
    z: usize,
    north: &mut [i32; CHUNK_SIZE],
    scratch: &mut RenderScratch,
) -> Result<[MapColor; 256]> {
    if let Some(nbt) = mca.read_chunk_nbt(x, z, &mut scratch.io)? {
        return render_chunk_nbt(nbt, x, z, north, &mut scratch.colors_buf);
    }
    north.fill(Y_BOTTOM);
    Ok([MapColor::none(); 256])
}
