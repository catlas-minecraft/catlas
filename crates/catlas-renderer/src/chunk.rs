use std::cmp::Ordering;

use catlas_anvil::{
    ParsedChunk, RawBlockStates, RawPaletteSlice, parse_chunk_sections, visit_palette_entries,
};
use catlas_colors::{BaseColor, MapColor, MapColorLevel, Palette};

use crate::{
    Y_BOTTOM,
    error::{RenderError, Result},
};

#[derive(Clone, Copy)]
enum ColState {
    Searching,
    Water { top_y: i32, depth: u8 },
    DoneNormal { y: i32, base: BaseColor },
    DoneWater { top_y: i32, depth: u8 },
}

struct ChunkScanState {
    states: [ColState; 256],
    /// Bit `x` of `active[z]` is 1 while column `(x, z)` is not yet `Done*`.
    active: [u16; 16],
    remaining: u16,
    water_active: u16,
}

impl ChunkScanState {
    #[inline]
    fn new() -> Self {
        Self {
            states: [ColState::Searching; 256],
            active: [0xFFFF; 16],
            remaining: 256,
            water_active: 0,
        }
    }

    #[inline(always)]
    fn step_full_block(&mut self, x: usize, z: usize, real_y: i32, color: Option<BaseColor>) {
        let idx = z * 16 + x;
        match self.states[idx] {
            ColState::Searching => match color {
                Some(BaseColor::Water) => {
                    self.states[idx] = ColState::Water {
                        top_y: real_y,
                        depth: 1,
                    };
                    self.water_active += 1;
                }
                Some(base) if base != BaseColor::None => {
                    self.states[idx] = ColState::DoneNormal { y: real_y, base };
                    self.active[z] &= !(1u16 << x);
                    self.remaining -= 1;
                }
                _ => {}
            },
            ColState::Water { top_y, depth } => {
                if color == Some(BaseColor::Water) {
                    let next = depth + 1;
                    if next >= 10 {
                        self.states[idx] = ColState::DoneWater { top_y, depth: 10 };
                        self.active[z] &= !(1u16 << x);
                        self.remaining -= 1;
                        self.water_active -= 1;
                    } else {
                        self.states[idx] = ColState::Water { top_y, depth: next };
                    }
                } else {
                    self.states[idx] = ColState::DoneWater { top_y, depth };
                    self.active[z] &= !(1u16 << x);
                    self.remaining -= 1;
                    self.water_active -= 1;
                }
            }
            ColState::DoneNormal { .. } | ColState::DoneWater { .. } => {}
        }
    }

    fn finish_all_water(&mut self) {
        if self.water_active == 0 {
            return;
        }
        for z in 0..16usize {
            let mut mask = self.active[z];
            while mask != 0 {
                let x = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let idx = z * 16 + x;
                if let ColState::Water { top_y, depth } = self.states[idx] {
                    self.states[idx] = ColState::DoneWater { top_y, depth };
                    self.active[z] &= !(1u16 << x);
                    self.remaining -= 1;
                    self.water_active -= 1;
                }
            }
        }
    }

    fn apply_single_section(&mut self, section_y: i8, color: Option<BaseColor>) {
        if color == Some(BaseColor::None) {
            return;
        }
        let top_y = i32::from(section_y) * 16 + 15;
        match color {
            None => {
                // Unknown block: Searching columns continue past it, Water columns terminate.
                self.finish_all_water();
            }
            Some(BaseColor::Water) => {
                for z in 0..16usize {
                    let mut mask = self.active[z];
                    while mask != 0 {
                        let x = mask.trailing_zeros() as usize;
                        mask &= mask - 1;
                        let idx = z * 16 + x;
                        match self.states[idx] {
                            ColState::Searching => {
                                self.states[idx] = ColState::Water { top_y, depth: 1 };
                                self.water_active += 1;
                            }
                            ColState::Water {
                                top_y: wy,
                                depth,
                            } => {
                                self.states[idx] = ColState::DoneWater {
                                    top_y: wy,
                                    depth: depth.saturating_add(10),
                                };
                                self.active[z] &= !(1u16 << x);
                                self.remaining -= 1;
                                self.water_active -= 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
            Some(base) => {
                for z in 0..16usize {
                    let mut mask = self.active[z];
                    while mask != 0 {
                        let x = mask.trailing_zeros() as usize;
                        mask &= mask - 1;
                        let idx = z * 16 + x;
                        match self.states[idx] {
                            ColState::Searching => {
                                self.states[idx] = ColState::DoneNormal { y: top_y, base };
                            }
                            ColState::Water {
                                top_y: wy,
                                depth,
                            } => {
                                self.states[idx] = ColState::DoneWater {
                                    top_y: wy,
                                    depth,
                                };
                                self.water_active -= 1;
                            }
                            _ => {}
                        }
                    }
                    self.active[z] = 0;
                }
                self.remaining = 0;
            }
        }
    }
}

#[inline(always)]
fn read_be_u64(data: &[u8], long_idx: usize) -> u64 {
    let off = long_idx * 8;
    u64::from_be_bytes([
        data[off],
        data[off + 1],
        data[off + 2],
        data[off + 3],
        data[off + 4],
        data[off + 5],
        data[off + 6],
        data[off + 7],
    ])
}

/// Fast path for 4 bits/block: 16 blocks per u64 = one complete (x = 0..16) row per u64 load.
fn scan_full_section_bits4(
    scan: &mut ChunkScanState,
    section_y: i8,
    data: &[u8],
    colors: &[Option<BaseColor>],
) {
    let base_y = i32::from(section_y) * 16;
    let total_longs = data.len() / 8;
    for y in (0..16usize).rev() {
        let real_y = base_y + y as i32;
        let y_long_base = y * 16;
        for z in 0..16usize {
            let mut mask = scan.active[z];
            if mask == 0 {
                continue;
            }
            let long_idx = y_long_base + z;
            if long_idx >= total_longs {
                continue;
            }
            let word = read_be_u64(data, long_idx);
            while mask != 0 {
                let x = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let pal_idx = ((word >> (x * 4)) & 0xF) as usize;
                let color = colors.get(pal_idx).copied().flatten();
                scan.step_full_block(x, z, real_y, color);
            }
        }
        if scan.remaining == 0 {
            return;
        }
    }
}

/// Const-generic path for 5..=12 bits/block: `BLOCKS_PER_LONG` and `MASK` are compile-time
/// constants so LLVM eliminates all hardware integer division instructions.
fn scan_full_section_bits<const BITS: u32>(
    scan: &mut ChunkScanState,
    section_y: i8,
    data: &[u8],
    colors: &[Option<BaseColor>],
) {
    const { assert!(BITS >= 4 && BITS <= 16) };
    let blocks_per_long: usize = (64 / BITS) as usize;
    let bit_mask: u64 = (1u64 << BITS) - 1;
    let base_y = i32::from(section_y) * 16;
    let total_longs = data.len() / 8;

    for y in (0..16usize).rev() {
        let real_y = base_y + y as i32;
        let y_pos_base = y * 256;
        for z in 0..16usize {
            let mut mask = scan.active[z];
            if mask == 0 {
                continue;
            }
            let row_pos_base = y_pos_base + z * 16;
            let mut cached_long_idx = usize::MAX;
            let mut cached_word = 0u64;
            while mask != 0 {
                let x = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let block_pos = row_pos_base + x;
                let long_idx = block_pos / blocks_per_long;
                if long_idx >= total_longs {
                    continue;
                }
                if long_idx != cached_long_idx {
                    cached_long_idx = long_idx;
                    cached_word = read_be_u64(data, long_idx);
                }
                let elem = block_pos % blocks_per_long;
                let pal_idx = ((cached_word >> (elem as u32 * BITS)) & bit_mask) as usize;
                let color = colors.get(pal_idx).copied().flatten();
                scan.step_full_block(x, z, real_y, color);
            }
        }
        if scan.remaining == 0 {
            return;
        }
    }
}

#[inline(always)]
fn water_color(depth: u8, x: u8, z: u8) -> MapColor {
    let checker = (x & 1) ^ (z & 1) == 0;
    let level = if depth <= 2 {
        MapColorLevel::Light
    } else if depth <= 4 {
        if checker {
            MapColorLevel::Light
        } else {
            MapColorLevel::Normal
        }
    } else if depth <= 6 {
        MapColorLevel::Normal
    } else if depth <= 9 {
        if checker {
            MapColorLevel::Normal
        } else {
            MapColorLevel::Dark
        }
    } else {
        MapColorLevel::Dark
    };
    MapColor::new(BaseColor::Water, level)
}

fn resolve_section_palette(
    raw: RawPaletteSlice<'_>,
    palette: &Palette,
    colors_buf: &mut Vec<Option<BaseColor>>,
) -> catlas_anvil::Result<()> {
    colors_buf.clear();
    colors_buf.reserve(raw.len);
    visit_palette_entries(raw, |name, props| {
        let color = if props.is_empty() {
            palette.resolve_pairs(name, &[])
        } else {
            palette.resolve_borrowed(name, |key| {
                props
                    .iter()
                    .find_map(|(k, v)| (k.as_ref() == key).then_some(v.as_ref()))
            })
        };
        colors_buf.push(color);
    })
}

/// Renders one decompressed chunk NBT buffer directly to a 16×16 `MapColor` array,
/// updating `north_y_coords` in place with the chunk's southern edge heights.
pub fn render_chunk_nbt(
    nbt: &[u8],
    cx: usize,
    cz: usize,
    north_y_coords: &mut [i32; 16],
    colors_buf: &mut Vec<Option<BaseColor>>,
) -> Result<[MapColor; 256]> {
    let parsed = parse_chunk_sections(nbt).map_err(|source| RenderError::Chunk {
        x: cx,
        z: cz,
        source,
    })?;

    let ParsedChunk::Modern {
        data_version,
        sections,
    } = parsed
    else {
        north_y_coords.fill(Y_BOTTOM);
        return Ok([MapColor::none(); 256]);
    };

    let palette = Palette::for_data_version(data_version);
    let mut scan = ChunkScanState::new();

    for section in sections.iter().rev() {
        if scan.remaining == 0 {
            break;
        }
        match section.block_states {
            RawBlockStates::Single(raw_pal) => {
                resolve_section_palette(raw_pal, &palette, colors_buf).map_err(|source| {
                    RenderError::Chunk {
                        x: cx,
                        z: cz,
                        source,
                    }
                })?;
                let color = colors_buf.first().copied().flatten();
                scan.apply_single_section(section.y, color);
            }
            RawBlockStates::Full {
                palette: raw_pal,
                data_bytes,
            } => {
                resolve_section_palette(raw_pal, &palette, colors_buf).map_err(|source| {
                    RenderError::Chunk {
                        x: cx,
                        z: cz,
                        source,
                    }
                })?;
                let colors = colors_buf.as_slice();
                // Skip sections whose entire palette is air/transparent/unknown.
                if colors
                    .iter()
                    .all(|c| matches!(c, None | Some(BaseColor::None)))
                {
                    scan.finish_all_water();
                    continue;
                }
                let bits = (usize::BITS - (colors.len() - 1).leading_zeros()).max(4);
                match bits {
                    4 => scan_full_section_bits4(&mut scan, section.y, data_bytes, colors),
                    5 => scan_full_section_bits::<5>(&mut scan, section.y, data_bytes, colors),
                    6 => scan_full_section_bits::<6>(&mut scan, section.y, data_bytes, colors),
                    7 => scan_full_section_bits::<7>(&mut scan, section.y, data_bytes, colors),
                    8 => scan_full_section_bits::<8>(&mut scan, section.y, data_bytes, colors),
                    9 => scan_full_section_bits::<9>(&mut scan, section.y, data_bytes, colors),
                    10 => scan_full_section_bits::<10>(&mut scan, section.y, data_bytes, colors),
                    11 => scan_full_section_bits::<11>(&mut scan, section.y, data_bytes, colors),
                    12 => scan_full_section_bits::<12>(&mut scan, section.y, data_bytes, colors),
                    _ => scan_full_section_bits::<16>(&mut scan, section.y, data_bytes, colors),
                }
            }
        }
    }

    let mut map = [MapColor::none(); 256];
    for z in 0..16usize {
        let row_off = z * 16;
        for x in 0..16usize {
            let north_y = north_y_coords[x];
            let (cur_y, map_color) = match scan.states[row_off + x] {
                ColState::Searching => (Y_BOTTOM, MapColor::none()),
                ColState::DoneNormal { y, base } => {
                    let level = match y.cmp(&north_y) {
                        Ordering::Equal => MapColorLevel::Normal,
                        Ordering::Greater => MapColorLevel::Light,
                        Ordering::Less => MapColorLevel::Dark,
                    };
                    (y, MapColor::new(base, level))
                }
                ColState::Water { top_y, depth } | ColState::DoneWater { top_y, depth } => {
                    (top_y, water_color(depth, x as u8, z as u8))
                }
            };
            north_y_coords[x] = cur_y;
            map[row_off + x] = map_color;
        }
    }

    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        McaFile, REGION_SIZE, RenderScratch, render_mca_bytes, render_mca_chunk_from_file,
    };
    #[cfg(feature = "parallel")]
    use crate::render_mca_bytes_parallel;
    use fastnbt::{LongArray, nbt, to_bytes};
    use std::{fs, path::Path};

    fn build_synthetic_mca(chunks: &[(usize, usize, u8, Vec<u8>)]) -> Vec<u8> {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;

        let mut buf = vec![0u8; 8192];
        let mut next_sector = 2usize;
        for &(x, z, scheme, ref nbt) in chunks {
            let payload = match scheme {
                2 => {
                    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
                    enc.write_all(nbt).unwrap();
                    enc.finish().unwrap()
                }
                3 => nbt.clone(),
                _ => panic!("unsupported test scheme"),
            };
            let length = (payload.len() + 1) as u32;
            let total_bytes = 5 + payload.len();
            let sectors = total_bytes.div_ceil(4096);
            let slot = z * 32 + x;
            let entry = ((next_sector as u32) << 8) | (sectors as u32);
            buf[slot * 4..slot * 4 + 4].copy_from_slice(&entry.to_be_bytes());
            buf.extend_from_slice(&length.to_be_bytes());
            buf.push(scheme);
            buf.extend_from_slice(&payload);
            let pad = sectors * 4096 - total_bytes;
            buf.resize(buf.len() + pad, 0);
            next_sector += sectors;
        }
        buf
    }

    #[test]
    fn mca_region_matches_across_sequential_parallel_and_mca_file() {
        let make_chunk = |block: &str, y_sec: i8| {
            to_bytes(&nbt!({
                "DataVersion": 5023i32,
                "sections": [
                    {
                        "Y": y_sec,
                        "block_states": {
                            "palette": [block]
                        }
                    }
                ]
            }))
            .unwrap()
        };

        // Always test a self-contained synthetic .mca (works on CI without gitignored assets/).
        let synth_bytes = build_synthetic_mca(&[
            (0, 0, 2, make_chunk("minecraft:grass_block", 4)),
            (0, 1, 2, make_chunk("minecraft:stone", 5)),
            (0, 2, 3, make_chunk("minecraft:sand", 3)),
            (15, 10, 2, make_chunk("minecraft:water", 4)),
            (31, 31, 2, make_chunk("minecraft:oak_planks", 6)),
        ]);
        let synth_path =
            std::env::temp_dir().join(format!("catlas-synth-region-{}.mca", std::process::id()));
        fs::write(&synth_path, &synth_bytes).unwrap();

        let mut paths = vec![synth_path.clone()];
        for rel in [
            "../../assets/region/r.0.0.mca",
            "../../assets/region/r.-1.-1.mca",
            "../../assets/summerfestival/r.0.0.mca",
            "../../assets/summerfestival/r.-1.0.mca",
            "../../assets/artworld/r.1.1.mca",
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
            if path.exists() {
                paths.push(path);
            }
        }

        for path in &paths {
            let bytes = fs::read(path).unwrap();

            let mut north_seq = [[64i32; 16]; REGION_SIZE];
            let mut edges_seq = vec![[0i32; 16]; 1024];
            let map_seq = render_mca_bytes(&bytes, &mut north_seq, |x, z, edge| {
                edges_seq[z * 32 + x] = *edge;
            })
            .unwrap();
            assert!(
                map_seq.iter().any(|c| c.base != BaseColor::None),
                "expected non-empty pixels on {path:?}"
            );

            #[cfg(feature = "parallel")]
            {
                let mut north_par = [[64i32; 16]; REGION_SIZE];
                let map_par = render_mca_bytes_parallel(&bytes, &mut north_par).unwrap();
                assert_eq!(map_par, map_seq, "parallel pixel mismatch on {path:?}");
                assert_eq!(north_par, north_seq, "parallel north edge mismatch on {path:?}");
            }

            let mut mca_file = McaFile::open(path).unwrap();
            let mut scratch = RenderScratch::new();
            let mut col_north = [64i32; 16];
            for z in 0..4 {
                let chunk =
                    render_mca_chunk_from_file(&mut mca_file, 0, z, &mut col_north, &mut scratch)
                        .unwrap();
                assert_eq!(col_north, edges_seq[z * 32]);
                for cz in 0..16 {
                    let seq_row = &map_seq[(z * 16 + cz) * 512..(z * 16 + cz) * 512 + 16];
                    assert_eq!(&chunk[cz * 16..cz * 16 + 16], seq_row);
                }
            }
        }

        let _ = fs::remove_file(&synth_path);
    }

    #[test]
    fn compact_palettes_water_depth_and_legacy_versions() {
        let mut colors_buf = Vec::new();

        // 1. Compact 26.3 string palette, mixed compounds, stacked water over full transparent section
        let modern_nbt = to_bytes(&nbt!({
            "DataVersion": 5023i32,
            "sections": [
                {
                    "Y": 0i8,
                    "block_states": {
                        "palette": ["minecraft:stone"]
                    }
                },
                {
                    "Y": 1i8,
                    "block_states": {
                        "palette": [
                            {"": "minecraft:air"},
                            {"id": "minecraft:glass"}
                        ],
                        "data": (LongArray::new(vec![0i64; 256]))
                    }
                },
                {
                    "Y": 2i8,
                    "block_states": {
                        "palette": ["minecraft:water"]
                    }
                },
                {
                    "Y": 3i8,
                    "block_states": {
                        "palette": [
                            {"": "minecraft:air"},
                            {"id": "minecraft:oak_slab", "properties": {"waterlogged": "true", "type": "bottom"}},
                            {"Name": "minecraft:oak_log", "Properties": {"axis": "x"}}
                        ],
                        // Row z=0:
                        // - y=15, x=0 -> pal 2 (oak_log axis=x -> Podzol)
                        // - y=15, x=1 -> pal 0 (air -> falls through to single water at Y=2, depth=1 -> Light)
                        // - y=0,  x=2 -> pal 1 (waterlogged slab directly over single water at Y=2 -> depth=11 -> Dark)
                        "data": (LongArray::new({
                            let mut d = vec![0i64; 256];
                            d[15 * 16] = 2i64;
                            d[0] = (1u64 << 8) as i64;
                            d
                        }))
                    }
                },
                {
                    "Y": 4i8,
                    "block_states": {
                        "palette": ["minecraft:air"]
                    }
                }
            ]
        }))
        .unwrap();

        let mut north = [50i32; 16];
        let map = render_chunk_nbt(&modern_nbt, 0, 0, &mut north, &mut colors_buf).unwrap();
        // (x=0, z=0): Podzol at y=63 > north=50 => Light
        assert_eq!(map[0], MapColor::new(BaseColor::Podzol, MapColorLevel::Light));
        // (x=1, z=0): air at Y=3 -> single water at Y=2 (y=47), followed by all-transparent Full Y=1 => depth 1 => Light
        assert_eq!(map[1], MapColor::new(BaseColor::Water, MapColorLevel::Light));
        // (x=2, z=0): waterlogged slab at Y=3 (y=63) over single water at Y=2 => depth 11 => Dark
        assert_eq!(map[2], MapColor::new(BaseColor::Water, MapColorLevel::Dark));
        // South edge at z=15 fell through air at Y=3 to single water at Y=2 (y=47)
        assert_eq!(north, [47i32; 16]);

        // 2. 1.16-1.17 legacy Level.Sections format (DataVersion 2566..2836)
        let legacy_116 = to_bytes(&nbt!({
            "DataVersion": 2586i32,
            "Level": {
                "Sections": [
                    {
                        "Y": 4i8,
                        "Palette": [{"Name": "minecraft:grass_block"}],
                        "BlockStates": (LongArray::new(vec![0i64; 256]))
                    }
                ]
            }
        }))
        .unwrap();
        let mut north_116 = [79i32; 16];
        let map_116 = render_chunk_nbt(&legacy_116, 0, 0, &mut north_116, &mut colors_buf).unwrap();
        assert_eq!(map_116[0], MapColor::new(BaseColor::Grass, MapColorLevel::Normal));
        assert_eq!(north_116, [79i32; 16]);

        // 3. Pre-1.16 chunk (DataVersion < 2529) returns transparent + Y_BOTTOM
        let old_nbt = to_bytes(&nbt!({"DataVersion": 2500i32})).unwrap();
        let mut north_old = [100i32; 16];
        let old_map = render_chunk_nbt(&old_nbt, 0, 0, &mut north_old, &mut colors_buf).unwrap();
        assert_eq!(old_map, [MapColor::none(); 256]);
        assert_eq!(north_old, [Y_BOTTOM; 16]);

        // 4. Invalid palette entry and missing data are rejected
        let bad_nbt = to_bytes(&nbt!({
            "DataVersion": 5023i32,
            "sections": [
                {
                    "Y": 0i8,
                    "block_states": {
                        "palette": [{"unexpected": "minecraft:stone"}]
                    }
                }
            ]
        }))
        .unwrap();
        let mut north_bad = [0i32; 16];
        assert!(render_chunk_nbt(&bad_nbt, 0, 0, &mut north_bad, &mut colors_buf).is_err());

        let missing_data = to_bytes(&nbt!({
            "DataVersion": 5023i32,
            "sections": [
                {
                    "Y": 0i8,
                    "block_states": {
                        "palette": ["minecraft:dirt", "minecraft:stone"]
                    }
                }
            ]
        }))
        .unwrap();
        assert!(render_chunk_nbt(&missing_data, 0, 0, &mut north_bad, &mut colors_buf).is_err());
    }
}
