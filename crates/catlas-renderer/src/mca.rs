use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use catlas_colors::BaseColor;
use flate2::{Decompress, FlushDecompress, Status, read::GzDecoder};

use crate::error::{CatlasRenderError, Result};

const SECTOR_SIZE: usize = 4096;
const HEADER_SIZE: usize = 2 * SECTOR_SIZE;

/// Reusable per-thread / per-region scratch buffers to eliminate per-chunk allocations.
pub struct RenderScratch {
    pub(crate) io: DecompressScratch,
    pub(crate) colors_buf: Vec<Option<BaseColor>>,
}

pub(crate) struct DecompressScratch {
    zlib: Decompress,
    compressed_buf: Vec<u8>,
    nbt_buf: Vec<u8>,
}

impl RenderScratch {
    pub fn new() -> Self {
        Self {
            io: DecompressScratch {
                zlib: Decompress::new(true),
                compressed_buf: Vec::with_capacity(16 * 1024),
                nbt_buf: Vec::with_capacity(64 * 1024),
            },
            colors_buf: Vec::with_capacity(64),
        }
    }
}

impl DecompressScratch {
    fn decompress_zlib(&mut self, mut input: &[u8]) -> Result<()> {
        self.zlib.reset(true);
        self.nbt_buf.clear();
        let initial_cap = input.len().saturating_mul(4).max(4096);
        if self.nbt_buf.capacity() < initial_cap {
            self.nbt_buf.reserve(initial_cap);
        }

        loop {
            if self.nbt_buf.len() == self.nbt_buf.capacity() {
                let extra = self.nbt_buf.capacity().max(4096);
                self.nbt_buf.reserve(extra);
            }
            let before_in = self.zlib.total_in();
            let before_out = self.zlib.total_out();
            let status = self
                .zlib
                .decompress_vec(input, &mut self.nbt_buf, FlushDecompress::Finish)
                .map_err(|e| CatlasRenderError::InvalidMca(format!("zlib inflate error: {e}")))?;
            let consumed = (self.zlib.total_in() - before_in) as usize;
            let produced = (self.zlib.total_out() - before_out) as usize;
            input = &input[consumed..];

            match status {
                Status::StreamEnd => return Ok(()),
                Status::Ok => {
                    if consumed == 0 && produced == 0 {
                        let extra = self.nbt_buf.capacity().max(4096);
                        self.nbt_buf.reserve(extra);
                    }
                }
                Status::BufError => {
                    if produced == 0 && consumed == 0 && self.nbt_buf.len() < self.nbt_buf.capacity()
                    {
                        return Err(CatlasRenderError::InvalidMca(
                            "truncated or corrupt zlib chunk stream".into(),
                        ));
                    }
                    let extra = self.nbt_buf.capacity().max(4096);
                    self.nbt_buf.reserve(extra);
                }
            }
        }
    }

    fn decompress_gzip(&mut self, input: &[u8]) -> Result<()> {
        self.nbt_buf.clear();
        let mut decoder = GzDecoder::new(input);
        decoder
            .read_to_end(&mut self.nbt_buf)
            .map_err(|e| CatlasRenderError::InvalidMca(format!("gzip inflate error: {e}")))?;
        Ok(())
    }
}

impl Default for RenderScratch {
    fn default() -> Self {
        Self::new()
    }
}

/// Zero-copy view over an in-memory `.mca` region file.
/// Supports concurrent chunk decompression across multiple worker threads.
pub struct McaBuffer<'a> {
    data: &'a [u8],
}

impl<'a> McaBuffer<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(CatlasRenderError::InvalidMca(format!(
                "region file too small: {} bytes",
                data.len()
            )));
        }
        Ok(Self { data })
    }

    /// Returns the raw compressed payload and compression scheme for chunk `(x, z)`,
    /// or `None` if the chunk is absent.
    #[inline]
    pub fn chunk_payload(&self, x: usize, z: usize) -> Result<Option<(u8, &'a [u8])>> {
        let slot = z * 32 + x;
        let loc_off = slot * 4;
        let entry = u32::from_be_bytes([
            self.data[loc_off],
            self.data[loc_off + 1],
            self.data[loc_off + 2],
            self.data[loc_off + 3],
        ]);
        if entry == 0 {
            return Ok(None);
        }
        let sector_offset = (entry >> 8) as usize;
        let sector_count = (entry & 0xFF) as usize;
        if sector_offset < 2 || sector_count == 0 {
            return Err(CatlasRenderError::InvalidMca(format!(
                "invalid location at ({x}, {z}): offset={sector_offset}, count={sector_count}"
            )));
        }
        let start = sector_offset * SECTOR_SIZE;
        if start + 5 > self.data.len() {
            return Err(CatlasRenderError::InvalidMca(format!(
                "chunk ({x}, {z}) header exceeds region size"
            )));
        }
        let length = u32::from_be_bytes([
            self.data[start],
            self.data[start + 1],
            self.data[start + 2],
            self.data[start + 3],
        ]) as usize;
        let scheme = self.data[start + 4];
        if length == 0 || start + 4 + length > self.data.len() {
            return Err(CatlasRenderError::InvalidMca(format!(
                "chunk ({x}, {z}) length {length} exceeds region size"
            )));
        }
        Ok(Some((scheme, &self.data[start + 5..start + 4 + length])))
    }

    /// Decompresses chunk `(x, z)` into `scratch.nbt_buf` (or returns a zero-copy slice for
    /// uncompressed chunks).
    pub(crate) fn read_chunk_nbt<'s>(
        &self,
        x: usize,
        z: usize,
        scratch: &'s mut DecompressScratch,
    ) -> Result<Option<&'s [u8]>>
    where
        'a: 's,
    {
        let Some((scheme, payload)) = self.chunk_payload(x, z)? else {
            return Ok(None);
        };
        match scheme {
            1 => {
                scratch.decompress_gzip(payload)?;
                Ok(Some(&scratch.nbt_buf))
            }
            2 => {
                scratch.decompress_zlib(payload)?;
                Ok(Some(&scratch.nbt_buf))
            }
            3 => Ok(Some(payload)),
            other => Err(CatlasRenderError::InvalidMca(format!(
                "unsupported chunk compression scheme {other} at ({x}, {z})"
            ))),
        }
    }
}

/// On-demand `.mca` reader for partial chunk patching (avoids reading the entire region file
/// when only a handful of chunks changed).
pub struct McaFile {
    file: File,
    file_len: u64,
    locations: [u32; 1024],
}

impl McaFile {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_SIZE as u64 {
            return Err(CatlasRenderError::InvalidMca(format!(
                "region file too small: {file_len} bytes"
            )));
        }
        let mut raw_locs = [0u8; SECTOR_SIZE];
        file.read_exact(&mut raw_locs)?;
        let mut locations = [0u32; 1024];
        for (i, chunk) in raw_locs.chunks_exact(4).enumerate() {
            locations[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        Ok(Self {
            file,
            file_len,
            locations,
        })
    }

    pub(crate) fn read_chunk_nbt<'s>(
        &mut self,
        x: usize,
        z: usize,
        scratch: &'s mut DecompressScratch,
    ) -> Result<Option<&'s [u8]>> {
        let entry = self.locations[z * 32 + x];
        if entry == 0 {
            return Ok(None);
        }
        let sector_offset = u64::from(entry >> 8);
        let sector_count = u64::from(entry & 0xFF);
        if sector_offset < 2 || sector_count == 0 {
            return Err(CatlasRenderError::InvalidMca(format!(
                "invalid location at ({x}, {z}): offset={sector_offset}, count={sector_count}"
            )));
        }
        let start = sector_offset * SECTOR_SIZE as u64;
        if start + 5 > self.file_len {
            return Err(CatlasRenderError::InvalidMca(format!(
                "chunk ({x}, {z}) header exceeds region size"
            )));
        }
        self.file.seek(SeekFrom::Start(start))?;
        let mut prefix = [0u8; 5];
        self.file.read_exact(&mut prefix)?;
        let length = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
        let scheme = prefix[4];
        if length == 0 || start + 4 + length as u64 > self.file_len {
            return Err(CatlasRenderError::InvalidMca(format!(
                "chunk ({x}, {z}) length {length} exceeds region size"
            )));
        }
        let payload_len = length - 1;
        scratch.compressed_buf.resize(payload_len, 0);
        self.file.read_exact(&mut scratch.compressed_buf)?;

        match scheme {
            1 => {
                scratch.nbt_buf.clear();
                let mut decoder = GzDecoder::new(scratch.compressed_buf.as_slice());
                decoder.read_to_end(&mut scratch.nbt_buf).map_err(|e| {
                    CatlasRenderError::InvalidMca(format!("gzip inflate error: {e}"))
                })?;
                Ok(Some(&scratch.nbt_buf))
            }
            2 => {
                // Temporarily swap out compressed_buf to avoid overlapping borrows.
                let compressed = std::mem::take(&mut scratch.compressed_buf);
                let res = scratch.decompress_zlib(&compressed);
                scratch.compressed_buf = compressed;
                res?;
                Ok(Some(&scratch.nbt_buf))
            }
            3 => {
                scratch.nbt_buf.clear();
                scratch.nbt_buf.extend_from_slice(&scratch.compressed_buf);
                Ok(Some(&scratch.nbt_buf))
            }
            other => Err(CatlasRenderError::InvalidMca(format!(
                "unsupported chunk compression scheme {other} at ({x}, {z})"
            ))),
        }
    }
}
