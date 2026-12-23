use std::io::{Read, Seek, Write};

use catlas_colors::{MapColor, BASE_COLOR_MAP};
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
        let filterd_sections: Vec<_> = self
            .sections
            .iter()
            .filter(|section| {
                let Some(BlockStatesReader::Single(block_state_reader)) =
                    &section.block_states_reader
                else {
                    return true;
                };

                let Some(block_color) = BASE_COLOR_MAP.get(&block_state_reader.get_block().name)
                else {
                    return true;
                };

                !block_color.kind.is_none()
            })
            .collect();

        for z in 0..Section::SIZE {
            for x in 0..Section::SIZE {
                let north_y = north_y_coords[x as usize];

                let pre_rendered = filterd_sections
                    .iter()
                    .map(|section| *section)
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
            let Some(chunk) = region
                .read_chunk(x, z)
                .map_err(CatlasRenderError::ReadChunkError)?
            else {
                north_y_coords[x] = [Chunk::Y_BOTTOM; Section::SIZE as usize];
                record(x, z, &north_y_coords[x]);
                continue;
            };

            let chunk = fastnbt::from_bytes::<Chunk>(&chunk)
                .map_err(|source| CatlasRenderError::ChunkDerError { x, z, source })?;

            if chunk.data_version < 2529 {
                println!("Skipping chunk");
                north_y_coords[x] = [Chunk::Y_BOTTOM; Section::SIZE as usize];
                record(x, z, &north_y_coords[x]);
                continue;
            }

            let mut chunk: ChunkReader = chunk.into();
            let chunk_map = chunk.render(&mut north_y_coords[x]);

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
