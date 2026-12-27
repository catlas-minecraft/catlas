//! Catlas wire format v2. Except for the raw Anvil header, integers are little endian. Blobs carry a u32
//! byte count. Empty PNG means a fully transparent tile. See Native.kt.
use catlas_core::slippy::{SIZE, add_child};
use catlas_renderer::{
    McaFile, RenderScratch, render_mca_bytes, render_mca_chunk_from_file,
};
use image::{
    ImageFormat, Rgba, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::{
    error::Error,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    slice, str,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (v, rest) = self.0.split_at_checked(n).ok_or("short buffer")?;
        self.0 = rest;
        Ok(v)
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn blob(&mut self) -> Result<&'a [u8]> {
        let n = u32::from_le_bytes(self.take(4)?.try_into()?);
        self.take(n as usize)
    }
    fn heights(&mut self) -> Result<[i32; 16]> {
        let mut edge = [0; 16];
        for y in &mut edge {
            *y = self.word()? as i16 as i32;
        }
        Ok(edge)
    }
    fn tile(&mut self) -> Result<RgbaImage> {
        let png = self.blob()?;
        if png.is_empty() {
            return Ok(RgbaImage::new(SIZE, SIZE));
        }
        let img = image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8();
        if img.dimensions() != (SIZE, SIZE) {
            return Err("invalid tile dimensions".into());
        }
        Ok(img)
    }
}

// Anvil stores 1024 big-endian sector locations followed by 1024 timestamps.
// Keep the original 8 KiB in SQLite so each scan needs one row per region.
const SECTOR: usize = 4096;
const HEADER: usize = 2 * SECTOR;

fn validate_location(
    file: &mut (impl Read + Seek),
    size: u64,
    slot: u16,
    entry: u32,
) -> Result<()> {
    if entry == 0 {
        return Ok(());
    }
    let sector = SECTOR as u64;
    let offset = u64::from(entry >> 8);
    let count = u64::from(entry & 255);
    if offset < 2 || count == 0 || offset + count > size.div_ceil(sector) {
        return Err(format!(
            "invalid MCA location at slot {slot}: offset={offset}, sectors={count}, file bytes={size}"
        ).into());
    }
    if (offset + count) * sector > size {
        // A live region may end immediately after the last compressed chunk.
        // Only that partial sector needs a read beyond the header. The length
        // includes the compression byte but not the length prefix itself.
        let start = offset * sector;
        let available = size - start;
        if available < 5 {
            return Err(format!("incomplete MCA chunk header at slot {slot}").into());
        }
        file.seek(SeekFrom::Start(start))?;
        let mut prefix = [0; 4];
        file.read_exact(&mut prefix)?;
        let length = u64::from(u32::from_be_bytes(prefix));
        if length == 0 || length + 4 > available {
            return Err(format!(
                "invalid MCA chunk length at slot {slot}: declared={length}, available={}",
                available - 4
            )
            .into());
        }
    }
    Ok(())
}

fn scan_header(mut input: Input<'_>) -> Result<Vec<u8>> {
    let mut file = File::open(str::from_utf8(input.blob()?)?)?;
    let old = input.blob()?;
    if !input.0.is_empty() || !(old.is_empty() || old.len() == HEADER) {
        return Err("invalid previous MCA header".into());
    }
    let size = file.metadata()?.len();
    let mut out = vec![0; HEADER];
    file.read_exact(&mut out)?;
    for i in 0..1024u16 {
        let start = 4 * usize::from(i);
        let loc = start..start + 4;
        let time = start + SECTOR..start + SECTOR + 4;
        let entry = u32::from_be_bytes(out[loc.clone()].try_into()?);
        validate_location(&mut file, size, i, entry)?;
        if !old.is_empty()
            && (old[loc.clone()] != out[loc] || (entry != 0 && old[time.clone()] != out[time]))
        {
            out.extend(i.to_le_bytes());
        }
    }
    Ok(out)
}

fn edge_bytes(edge: &[i32; 16]) -> impl Iterator<Item = u8> + '_ {
    edge.iter().flat_map(|&v| (v as i16).to_le_bytes())
}

fn execute(op: i32, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut input = Input(bytes);
    if op == 4 {
        return scan_header(input);
    }
    let mut result = Vec::new();
    let mut tile = RgbaImage::new(SIZE, SIZE);
    match op {
        1 => {
            let path = str::from_utf8(input.blob()?)?;
            let mut north = [[0; 16]; 32];
            for n in &mut north {
                *n = input.heights()?;
            }
            let bytes = fs::read(path)?;
            result.resize(1024 * 32, 0);
            let pixels = render_mca_bytes(&bytes, &mut north, |x, z, edge| {
                let pos = (z * 32 + x) * 32;
                for (dst, b) in result[pos..pos + 32].iter_mut().zip(edge_bytes(edge)) {
                    *dst = b;
                }
            })?;
            for (dst, pixel) in tile.as_mut().chunks_exact_mut(4).zip(pixels) {
                dst.copy_from_slice(&pixel.rgba());
            }
        }
        2 => {
            let path = str::from_utf8(input.blob()?)?;
            let mut mca = McaFile::open(path)?;
            let mut scratch = RenderScratch::new();
            tile = input.tile()?;
            let count = input.word()?;
            if !(1..=1024).contains(&count) {
                return Err("invalid batch size".into());
            }
            // Process sorted chunks north to south. Adjacent changes in the same
            // batch must use the freshly computed edge, not the previous frame.
            let mut edges = [None; 32];
            let mut previous = None;
            for _ in 0..count {
                let index = input.word()? as usize;
                if index >= 1024 || previous.is_some_and(|i| i >= index) {
                    return Err("unordered chunk".into());
                }
                previous = Some(index);
                let (x, z) = (index % 32, index / 32);
                let mut north = input.heights()?;
                if let Some((row, edge)) = edges[x] {
                    if row == z {
                        north = edge;
                    }
                }
                let pixels = render_mca_chunk_from_file(&mut mca, x, z, &mut north, &mut scratch)?;
                edges[x] = Some((z + 1, north));
                result.extend(edge_bytes(&north));
                for (i, pixel) in pixels.iter().enumerate() {
                    tile.put_pixel(
                        (x * 16 + i % 16) as u32,
                        (z * 16 + i / 16) as u32,
                        Rgba(pixel.rgba()),
                    );
                }
            }
        }
        3 => {
            for i in 0..4 {
                add_child(&mut tile, &input.tile()?, i % 2, i / 2);
            }
        }
        _ => return Err("unknown operation".into()),
    }
    if !input.0.is_empty() {
        return Err("trailing bytes".into());
    }
    if tile.as_raw().chunks_exact(4).any(|p| p[3] != 0) {
        let encoder = PngEncoder::new_with_quality(
            &mut result,
            CompressionType::Fast,
            FilterType::Sub,
        );
        tile.write_with_encoder(encoder)?;
    }
    Ok(result)
}

#[unsafe(no_mangle)]
pub extern "C" fn catlas_abi_version() -> i32 {
    2
}

/// Returns bytes written, or a negative status. On -3, dst contains a
/// NUL-terminated UTF-8 diagnostic if it fits. Neither buffer is retained.
///
/// # Safety
/// Caller supplies disjoint readable/writable buffers valid for the specified lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn catlas_render(
    op: i32,
    src: *const u8,
    len: i32,
    dst: *mut u8,
    capacity: i32,
) -> i32 {
    if src.is_null() || dst.is_null() || len <= 0 || capacity <= 0 {
        return -1;
    }
    let input = unsafe { slice::from_raw_parts(src, len as usize) };
    match std::panic::catch_unwind(|| execute(op, input)) {
        Ok(Ok(out)) if out.len() <= capacity as usize => {
            unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), dst, out.len()) };
            out.len() as i32
        }
        Ok(Ok(_)) => -2,
        Ok(Err(e)) => {
            let message = e.to_string();
            let output = unsafe { slice::from_raw_parts_mut(dst, capacity as usize) };
            output[0] = 0;
            if message.len() < output.len() {
                output[..message.len()].copy_from_slice(message.as_bytes());
                output[message.len()] = 0;
            }
            -3
        }
        Err(_) => -4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn unpadded_last_chunk_requires_complete_payload() {
        let mut bytes = vec![0; HEADER + SECTOR + 13];
        let length = (SECTOR + 9) as u32;
        bytes[HEADER..HEADER + 4].copy_from_slice(&length.to_be_bytes());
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
        validate_location(&mut file, (3 * SECTOR) as u64, 31, 513).unwrap();
        assert_eq!(file.position(), 0);
    }

    #[test]
    fn invalid_inputs() {
        for op in 0..=4 {
            assert!(execute(op, &[0; 7]).is_err());
        }
        assert!(execute(3, &[0; 16]).unwrap().is_empty());
        assert_eq!(
            unsafe { catlas_render(1, std::ptr::null(), 0, std::ptr::null_mut(), 0) },
            -1
        );
    }

    #[test]
    fn ffi_ops_roundtrip_on_region() {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;

        let path = std::env::temp_dir().join(format!("catlas-ffi-test-{}.mca", std::process::id()));
        let make_chunk = |block: &str, y_sec: i8| {
            let nbt = fastnbt::to_bytes(&fastnbt::nbt!({
                "DataVersion": 5023i32,
                "sections": [{
                    "Y": y_sec,
                    "block_states": { "palette": [block] }
                }]
            }))
            .unwrap();
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(&nbt).unwrap();
            enc.finish().unwrap()
        };
        let mut mca = vec![0u8; HEADER];
        let mut next_sector = 2usize;
        for (slot, payload) in [
            (0usize, make_chunk("minecraft:grass_block", 4)),
            (32usize, make_chunk("minecraft:stone", 5)),
        ] {
            let len = (payload.len() + 1) as u32;
            let total = 5 + payload.len();
            let sectors = total.div_ceil(SECTOR);
            let entry = ((next_sector as u32) << 8) | (sectors as u32);
            mca[slot * 4..slot * 4 + 4].copy_from_slice(&entry.to_be_bytes());
            mca.extend_from_slice(&len.to_be_bytes());
            mca.push(2);
            mca.extend_from_slice(&payload);
            mca.resize(mca.len() + sectors * SECTOR - total, 0);
            next_sector += sectors;
        }
        fs::write(&path, &mca).unwrap();

        let path_bytes = path.to_str().unwrap().as_bytes();
        let write_blob = |buf: &mut Vec<u8>, data: &[u8]| {
            buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
            buf.extend_from_slice(data);
        };

        // op = 4: scan header
        let mut req4 = Vec::new();
        write_blob(&mut req4, path_bytes);
        write_blob(&mut req4, &[]);
        let res4 = execute(4, &req4).unwrap();
        assert_eq!(res4.len(), HEADER);

        // op = 1: full region render
        let mut req1 = Vec::new();
        write_blob(&mut req1, path_bytes);
        req1.extend_from_slice(&[0u8; 1024]);
        let res1 = execute(1, &req1).unwrap();
        assert!(res1.len() > 1024 * 32);
        let edges1 = &res1[..1024 * 32];
        let png1 = &res1[1024 * 32..];
        let img1 = image::load_from_memory_with_format(png1, ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(img1.dimensions(), (SIZE, SIZE));

        // op = 2: patch chunk (0, 0) and (0, 1) onto empty tile and verify exact edge & pixel match
        let mut req2 = Vec::new();
        write_blob(&mut req2, path_bytes);
        write_blob(&mut req2, &[]);
        req2.extend_from_slice(&2u16.to_le_bytes());
        // chunk index 0 -> (0, 0)
        req2.extend_from_slice(&0u16.to_le_bytes());
        req2.extend_from_slice(&[0u8; 32]);
        // chunk index 32 -> (0, 1) (Rust carries edge forward from (0, 0))
        req2.extend_from_slice(&32u16.to_le_bytes());
        req2.extend_from_slice(&[0u8; 32]);
        let res2 = execute(2, &req2).unwrap();
        assert_eq!(&res2[..32], &edges1[..32]);
        assert_eq!(&res2[32..64], &edges1[32 * 32..33 * 32]);
        let img2 = image::load_from_memory_with_format(&res2[64..], ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        for y in 0..32u32 {
            for x in 0..16u32 {
                assert_eq!(img2.get_pixel(x, y), img1.get_pixel(x, y));
            }
        }

        // op = 3: parent tile from 4 children (1 populated + 3 empty)
        let mut req3 = Vec::new();
        write_blob(&mut req3, png1);
        write_blob(&mut req3, &[]);
        write_blob(&mut req3, &[]);
        write_blob(&mut req3, &[]);
        let res3 = execute(3, &req3).unwrap();
        let img3 = image::load_from_memory_with_format(&res3, ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(img3.dimensions(), (SIZE, SIZE));

        let _ = fs::remove_file(&path);
    }
}
