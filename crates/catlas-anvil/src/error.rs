use std::io;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, AnvilError>;

#[derive(Error, Debug)]
pub enum AnvilError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),

    #[error("Invalid MCA data: {0}")]
    InvalidMca(String),

    #[error("Invalid NBT data: {0}")]
    InvalidNbt(String),
}
