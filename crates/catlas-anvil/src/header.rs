use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use crate::error::{AnvilError, Result};

pub const SECTOR_SIZE: usize = 4096;
pub const HEADER_SIZE: usize = 2 * SECTOR_SIZE;

/// Result of scanning an `.mca` file header and diffing against a previous 8 KiB header.
pub struct HeaderScan {
    pub header: [u8; HEADER_SIZE],
    pub changed: Vec<u16>,
}

/// Validates one Anvil sector location table entry against the file length.
pub fn validate_location(
    file: &mut (impl Read + Seek),
    size: u64,
    slot: u16,
    entry: u32,
) -> Result<()> {
    if entry == 0 {
        return Ok(());
    }
    let sector = SECTOR_SIZE as u64;
    let offset = u64::from(entry >> 8);
    let count = u64::from(entry & 255);
    if offset < 2 || count == 0 || offset + count > size.div_ceil(sector) {
        return Err(AnvilError::InvalidMca(format!(
            "invalid MCA location at slot {slot}: offset={offset}, sectors={count}, file bytes={size}"
        )));
    }
    if (offset + count) * sector > size {
        // A live region may end immediately after the last compressed chunk.
        // Only that partial sector needs a read beyond the header. The length
        // includes the compression byte but not the length prefix itself.
        let start = offset * sector;
        let available = size - start;
        if available < 5 {
            return Err(AnvilError::InvalidMca(format!(
                "incomplete MCA chunk header at slot {slot}"
            )));
        }
        file.seek(SeekFrom::Start(start))?;
        let mut prefix = [0; 4];
        file.read_exact(&mut prefix)?;
        let length = u64::from(u32::from_be_bytes(prefix));
        if length == 0 || length + 4 > available {
            return Err(AnvilError::InvalidMca(format!(
                "invalid MCA chunk length at slot {slot}: declared={length}, available={}",
                available - 4
            )));
        }
    }
    Ok(())
}

/// Reads and validates the 8 KiB Anvil header of `path`, returning chunk slots whose
/// location or timestamp changed relative to `previous` (empty slice for initial scan).
pub fn scan_header(path: impl AsRef<Path>, previous: &[u8]) -> Result<HeaderScan> {
    if !(previous.is_empty() || previous.len() == HEADER_SIZE) {
        return Err(AnvilError::InvalidMca("invalid previous MCA header".into()));
    }
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut header = [0u8; HEADER_SIZE];
    file.read_exact(&mut header)?;
    let mut changed = Vec::new();
    for i in 0..1024u16 {
        let start = 4 * usize::from(i);
        let loc = start..start + 4;
        let time = start + SECTOR_SIZE..start + SECTOR_SIZE + 4;
        let entry = u32::from_be_bytes(header[loc.clone()].try_into().unwrap());
        validate_location(&mut file, size, i, entry)?;
        if !previous.is_empty()
            && (previous[loc.clone()] != header[loc]
                || (entry != 0 && previous[time.clone()] != header[time]))
        {
            changed.push(i);
        }
    }
    Ok(HeaderScan { header, changed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn unpadded_last_chunk_requires_complete_payload() {
        let mut bytes = vec![0; HEADER_SIZE + SECTOR_SIZE + 13];
        let length = (SECTOR_SIZE + 9) as u32;
        bytes[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&length.to_be_bytes());
        let size = bytes.len() as u64;
        let mut file = Cursor::new(bytes);
        let location = (2 << 8) | 2;
        validate_location(&mut file, size, 1023, location).unwrap();
        assert!(validate_location(&mut file, size - 1, 1023, location).is_err());
        assert!(validate_location(&mut file, size, 31, location + 1).is_err());
        assert!(validate_location(&mut file, size, 31, 2 << 8).is_err());
        assert!(validate_location(&mut file, size, 31, 257).is_err());
        assert!(validate_location(&mut file, size, 31, 1025).is_err());
    }

    #[test]
    fn padded_chunks_do_not_require_extra_reads() {
        let mut file = Cursor::new(Vec::<u8>::new());
        validate_location(&mut file, (3 * SECTOR_SIZE) as u64, 31, 513).unwrap();
        assert_eq!(file.position(), 0);
    }
}
