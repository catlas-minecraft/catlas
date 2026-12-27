use std::io::{Read, Seek, Write};

use catlas_colors::{BaseColor, MapColor, Palette};
use catlas_models::{Chunk, Section};
use catlas_reader::{BlockStatesReader, ChunkReader};
use fastanvil::Region;

use crate::{
    error::{CatlasRenderError, Result},
    render_tile, PreTileRenderer,
};

pub const REGION_SIZE: usize = 32;

pub trait Render {
    type Map;
    type NorthYCoords;

    fn render(&mut self, north_y_coords: &mut Self::NorthYCoords) -> Self::Map;
}

impl Render for ChunkReader {
    type Map = [MapColor; Section::SIZE as usize * Section::SIZE as usize];
    type NorthYCoords = [i32; Section::SIZE as usize];

    fn render(&mut self, north_y_coords: &mut Self::NorthYCoords) -> Self::Map {
        const NONE: MapColor = MapColor::none();
        let mut map: Self::Map = [NONE; Section::SIZE as usize * Section::SIZE as usize];
        let palette = Palette::for_data_version(self.data_version);
        let sections: Vec<_> = self
            .sections
            .iter()
            .filter_map(|section| {
                let blocks = match section.block_states_reader.as_ref()? {
                    BlockStatesReader::Single(single) => std::slice::from_ref(single.get_block()),
                    BlockStatesReader::Full(full) => full.inner.palette.as_slice(),
                };
                let colors: Vec<_> = blocks.iter().map(|b| palette.resolve(b)).collect();
                if matches!(colors.as_slice(), [Some(BaseColor::None)]) {
                    return None;
                }
                Some((section, colors))
            })
            .collect();

        for z in 0..Section::SIZE {
            for x in 0..Section::SIZE {
                let north_y = north_y_coords[x as usize];

                let pre_rendered = sections
                    .iter()
                    .map(|(section, colors)| (*section, colors.as_slice()))
                    .render_pre_tile(x, z);

                north_y_coords[x as usize] = match &pre_rendered {
                    Some(pre_rendered) => pre_rendered.get_y_pos().real_y(),
                    None => Chunk::Y_BOTTOM,
                };

                let map_color = render_tile(north_y, pre_rendered);

                map[z as usize * Section::SIZE as usize + x as usize] = map_color;
            }
        }

        map
    }
}

impl<S> Render for Region<S>
where
    S: Read + Write + Seek,
{
    type Map = Result<Vec<MapColor>>;
    type NorthYCoords = [[i32; Section::SIZE as usize]; REGION_SIZE];

    fn render(&mut self, north_y_coords: &mut Self::NorthYCoords) -> Self::Map {
        render_region(self, north_y_coords, |_, _, _| {})
    }
}

/// Report each chunk's southern edge, including missing chunks, in local coordinates.
pub fn render_region<S: Read + Write + Seek>(
    region: &mut Region<S>,
    north_y_coords: &mut [[i32; 16]; REGION_SIZE],
    mut record: impl FnMut(usize, usize, &[i32; 16]),
) -> Result<Vec<MapColor>> {
    const MAPCOLOR_NONE: MapColor = MapColor::none();
    let mut map = vec![
        MAPCOLOR_NONE;
        Section::SIZE as usize * Section::SIZE as usize * REGION_SIZE * REGION_SIZE
    ];

    for x in 0..REGION_SIZE {
        for z in 0..REGION_SIZE {
            let chunk_map = render_region_chunk(region, x, z, &mut north_y_coords[x])?;
            record(x, z, &north_y_coords[x]);
            let start =
                x * Section::SIZE as usize + z * (Section::SIZE as usize).pow(2) * REGION_SIZE;

            for chunk_z in 0..Section::SIZE as usize {
                let start = start + chunk_z * Section::SIZE as usize * REGION_SIZE;
                let chunk_start = chunk_z * Section::SIZE as usize;

                map[start..start + Section::SIZE as usize].clone_from_slice(
                    &chunk_map[chunk_start..chunk_start + Section::SIZE as usize],
                );
            }
        }
    }

    Ok(map)
}

/// Draw one saved chunk with the same missing/legacy handling as a full region.
pub fn render_region_chunk<S: Read + Write + Seek>(
    region: &mut Region<S>,
    x: usize,
    z: usize,
    north: &mut [i32; 16],
) -> Result<[MapColor; 256]> {
    if let Some(bytes) = region
        .read_chunk(x, z)
        .map_err(CatlasRenderError::ReadChunkError)?
    {
        let chunk = fastnbt::from_bytes::<Chunk>(&bytes)
            .map_err(|source| CatlasRenderError::ChunkDerError { x, z, source })?;
        if chunk.data_version >= 2529 {
            return Ok(ChunkReader::from(chunk).render(north));
        }
    }
    north.fill(Chunk::Y_BOTTOM);
    Ok([const { MapColor::none() }; 256])
}
