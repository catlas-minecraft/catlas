use catlas_anvil::AnvilError;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, RenderError>;

#[derive(Error, Debug)]
pub enum RenderError {
    #[error(transparent)]
    Anvil(#[from] AnvilError),

    #[error("Failed to parse region-local chunk ({x}, {z}): {source}")]
    Chunk {
        x: usize,
        z: usize,
        #[source]
        source: AnvilError,
    },
}
