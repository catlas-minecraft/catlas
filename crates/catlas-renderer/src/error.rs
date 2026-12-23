use thiserror::Error;

pub type Result<T> = std::result::Result<T, CatlasRenderError>;

#[derive(Error, Debug)]
pub enum CatlasRenderError {
    #[error("Failed read chunk:")]
    ReadChunkError(#[source] fastanvil::Error),

    #[error("Failed to deserialize region-local chunk ({x}, {z}): {source}")]
    ChunkDerError {
        x: usize,
        z: usize,
        #[source]
        source: fastnbt::error::Error,
    },
}
