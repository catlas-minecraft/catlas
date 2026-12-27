use catlas_models::Chunk;

use crate::SectionReader;

pub struct ChunkReader {
    pub data_version: u32,
    pub sections: Vec<SectionReader>,

    pub x_pos: i32,
    pub z_pos: i32,
}

impl ChunkReader {
    pub fn new(chunk: Chunk) -> ChunkReader {
        ChunkReader {
            data_version: chunk.data_version,
            sections: chunk.sections.into_iter().map(Into::into).collect(),
            x_pos: chunk.x_pos,
            z_pos: chunk.z_pos,
        }
    }
}

impl From<Chunk> for ChunkReader {
    fn from(value: Chunk) -> Self {
        ChunkReader::new(value)
    }
}
