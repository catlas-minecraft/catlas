//! Catlas wire format v1. All integers are little endian. Blobs carry a u32
//! byte count. Empty PNG means a fully transparent tile. See Native.kt.
use catlas_core::slippy::{SIZE, add_child};
use catlas_models::{
    BlockStates, Chunk, FullBlockStates, PalettedBlock, Section, SingleBlockStates,
};
use catlas_reader::{ChunkReader, block_states_reader::FullBlockStatesReader};
use catlas_renderer::{Render, render_region};
use fastanvil::Region;
use image::{ImageFormat, Rgba, RgbaImage};
use std::{error::Error, fs::File, io::Cursor, slice, str};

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
        let reader = image::ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
        if reader.into_dimensions()? != (SIZE, SIZE) {
            return Err("invalid tile dimensions".into());
        }
        Ok(image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8())
    }

    // Snapshot sections use Paper block state strings and unpacked palette indices (YZX).
    fn snapshot(&mut self) -> Result<ChunkReader> {
        let mut sections = Vec::new();
        let count = self.word()?;
        if count > 256 {
            return Err("too many sections".into());
        }
        for _ in 0..count {
            let y = i8::try_from(self.word()? as i16)?;
            let len = self.word()? as usize;
            if !(1..=4096).contains(&len) {
                return Err("invalid palette".into());
            }
            let mut palette = Vec::with_capacity(len);
            for _ in 0..len {
                let state = str::from_utf8(self.blob()?)?;
                let (name, properties) = if let Some((name, props)) = state.split_once('[') {
                    let mut map = catlas_models::Properties::default();
                    for kv in props.strip_suffix(']').ok_or("bad state")?.split(',') {
                        let (k, v) = kv.split_once('=').ok_or("bad property")?;
                        map.insert(k.into(), v.into());
                    }
                    (name, Some(map))
                } else {
                    (state, None)
                };
                palette.push(PalettedBlock {
                    name: name.into(),
                    properties,
                });
            }
            let states = if len == 1 {
                BlockStates::SingleBlockStates(SingleBlockStates {
                    palette: [palette.remove(0)],
                })
            } else {
                let bits = FullBlockStatesReader::to_data_bits(len) as usize;
                let stride = 64 / bits;
                let mut data = vec![0i64; 4096usize.div_ceil(stride)];
                for i in 0..4096 {
                    let id = self.word()? as usize;
                    if id >= len {
                        return Err("invalid palette index".into());
                    }
                    data[i / stride] |= (id as i64) << (bits * (i % stride));
                }
                BlockStates::FullBlockStates(FullBlockStates {
                    palette,
                    data: fastnbt::LongArray::new(data),
                })
            };
            sections.push(Section {
                y,
                block_states: Some(states),
            });
        }
        Ok(ChunkReader::new(Chunk {
            sections,
            x_pos: 0,
            z_pos: 0,
            data_version: 0,
        }))
    }
}

fn edge_bytes(edge: &[i32; 16]) -> impl Iterator<Item = u8> + '_ {
    edge.iter().flat_map(|&v| (v as i16).to_le_bytes())
}

fn execute(op: i32, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut input = Input(bytes);
    let mut result = Vec::new();
    let mut tile = RgbaImage::new(SIZE, SIZE);
    match op {
        1 => {
            let path = str::from_utf8(input.blob()?)?;
            let mut north = [[0; 16]; 32];
            for n in &mut north {
                *n = input.heights()?;
            }
            let mut region = Region::from_stream(File::open(path)?)?;
            result.resize(1024 * 32, 0);
            let pixels = render_region(&mut region, &mut north, |x, z, edge| {
                let pos = (z * 32 + x) * 32;
                for (dst, b) in result[pos..pos + 32].iter_mut().zip(edge_bytes(edge)) {
                    *dst = b;
                }
            })?;
            for (dst, pixel) in tile.pixels_mut().zip(pixels) {
                *dst = Rgba(pixel.rgba());
            }
        }
        2 => {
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
                let pixels = input.snapshot()?.render(&mut north);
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
    if tile.pixels().any(|p| p[3] != 0) {
        let mut png = Cursor::new(Vec::new());
        tile.write_to(&mut png, ImageFormat::Png)?;
        result.extend(png.into_inner());
    }
    Ok(result)
}

#[unsafe(no_mangle)]
pub extern "C" fn catlas_abi_version() -> i32 {
    1
}

/// Returns bytes written, or a negative status. Neither buffer is retained.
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
            eprintln!("Catlas render failed: {e}");
            -3
        }
        Err(_) => -4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
