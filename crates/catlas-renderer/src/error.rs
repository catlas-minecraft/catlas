use std::io;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, CatlasRenderError>;

#[derive(Error, Debug)]
pub enum CatlasRenderError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),

    #[error("Invalid MCA data: {0}")]
    InvalidMca(String),

    #[error("Failed to parse region-local chunk ({x}, {z}): {message}")]
    ChunkParseError {
        x: usize,
        z: usize,
        message: String,
    },
}
