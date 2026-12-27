use std::borrow::Cow;

use catlas_colors::{BaseColor, Palette};

const TAG_END: u8 = 0;
const TAG_BYTE: u8 = 1;
const TAG_SHORT: u8 = 2;
const TAG_INT: u8 = 3;
const TAG_LONG: u8 = 4;
const TAG_FLOAT: u8 = 5;
const TAG_DOUBLE: u8 = 6;
const TAG_BYTE_ARRAY: u8 = 7;
const TAG_STRING: u8 = 8;
const TAG_LIST: u8 = 9;
const TAG_COMPOUND: u8 = 10;
const TAG_INT_ARRAY: u8 = 11;
const TAG_LONG_ARRAY: u8 = 12;

#[derive(Debug, Clone, Copy)]
pub(crate) struct RawPaletteSlice<'a> {
    pub elem_tag: u8,
    pub len: usize,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum RawBlockStates<'a> {
    Single(RawPaletteSlice<'a>),
    Full {
        palette: RawPaletteSlice<'a>,
        /// Raw big-endian i64 bytes (`len * 8` bytes).
        data_bytes: &'a [u8],
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RawSectionRef<'a> {
    pub y: i8,
    pub block_states: RawBlockStates<'a>,
}

pub(crate) enum ParsedChunk<'a> {
    Legacy,
    Modern {
        data_version: u32,
        sections: Vec<RawSectionRef<'a>>,
    },
}

type ParseResult<T> = std::result::Result<T, String>;

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    #[inline]
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[inline]
    fn take(&mut self, n: usize) -> ParseResult<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "NBT offset overflow".to_string())?;
        if end > self.buf.len() {
            return Err("unexpected EOF in NBT".into());
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    fn read_u8(&mut self) -> ParseResult<u8> {
        Ok(self.take(1)?[0])
    }

    #[inline]
    fn read_i8(&mut self) -> ParseResult<i8> {
        Ok(self.read_u8()? as i8)
    }

    #[inline]
    fn read_u16(&mut self) -> ParseResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    #[inline]
    fn read_i32(&mut self) -> ParseResult<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    #[inline]
    fn read_str_bytes(&mut self) -> ParseResult<&'a [u8]> {
        let len = usize::from(self.read_u16()?);
        self.take(len)
    }

    #[inline]
    fn skip_str(&mut self) -> ParseResult<()> {
        let len = usize::from(self.read_u16()?);
        let _ = self.take(len)?;
        Ok(())
    }

    fn skip_tag(&mut self, tag: u8) -> ParseResult<()> {
        match tag {
            TAG_END => Ok(()),
            TAG_BYTE => {
                self.take(1)?;
                Ok(())
            }
            TAG_SHORT => {
                self.take(2)?;
                Ok(())
            }
            TAG_INT | TAG_FLOAT => {
                self.take(4)?;
                Ok(())
            }
            TAG_LONG | TAG_DOUBLE => {
                self.take(8)?;
                Ok(())
            }
            TAG_BYTE_ARRAY => {
                let len = self.read_i32()?;
                if len > 0 {
                    self.take(len as usize)?;
                }
                Ok(())
            }
            TAG_STRING => self.skip_str(),
            TAG_LIST => {
                let elem_tag = self.read_u8()?;
                let len = self.read_i32()?;
                if len <= 0 {
                    return Ok(());
                }
                let count = len as usize;
                match elem_tag {
                    TAG_END => Ok(()),
                    TAG_BYTE => {
                        self.take(count)?;
                        Ok(())
                    }
                    TAG_SHORT => {
                        self.take(count.checked_mul(2).ok_or("list overflow")?)?;
                        Ok(())
                    }
                    TAG_INT | TAG_FLOAT => {
                        self.take(count.checked_mul(4).ok_or("list overflow")?)?;
                        Ok(())
                    }
                    TAG_LONG | TAG_DOUBLE => {
                        self.take(count.checked_mul(8).ok_or("list overflow")?)?;
                        Ok(())
                    }
                    _ => {
                        for _ in 0..count {
                            self.skip_tag(elem_tag)?;
                        }
                        Ok(())
                    }
                }
            }
            TAG_COMPOUND => {
                loop {
                    let child = self.read_u8()?;
                    if child == TAG_END {
                        return Ok(());
                    }
                    self.skip_str()?;
                    self.skip_tag(child)?;
                }
            }
            TAG_INT_ARRAY => {
                let len = self.read_i32()?;
                if len > 0 {
                    let bytes = (len as usize).checked_mul(4).ok_or("int array overflow")?;
                    self.take(bytes)?;
                }
                Ok(())
            }
            TAG_LONG_ARRAY => {
                let len = self.read_i32()?;
                if len > 0 {
                    let bytes = (len as usize).checked_mul(8).ok_or("long array overflow")?;
                    self.take(bytes)?;
                }
                Ok(())
            }
            other => Err(format!("unknown NBT tag id {other}")),
        }
    }

    fn read_list_raw(&mut self) -> ParseResult<RawPaletteSlice<'a>> {
        let elem_tag = self.read_u8()?;
        let raw_len = self.read_i32()?;
        let len = if raw_len > 0 { raw_len as usize } else { 0 };
        let start = self.pos;
        if len > 0 {
            match elem_tag {
                TAG_END => {}
                TAG_BYTE => {
                    self.take(len)?;
                }
                TAG_SHORT => {
                    self.take(len.checked_mul(2).ok_or("list overflow")?)?;
                }
                TAG_INT | TAG_FLOAT => {
                    self.take(len.checked_mul(4).ok_or("list overflow")?)?;
                }
                TAG_LONG | TAG_DOUBLE => {
                    self.take(len.checked_mul(8).ok_or("list overflow")?)?;
                }
                _ => {
                    for _ in 0..len {
                        self.skip_tag(elem_tag)?;
                    }
                }
            }
        }
        Ok(RawPaletteSlice {
            elem_tag,
            len,
            bytes: &self.buf[start..self.pos],
        })
    }

    fn read_long_array_bytes(&mut self) -> ParseResult<&'a [u8]> {
        let len = self.read_i32()?;
        if len < 0 {
            return Err("negative LongArray length".into());
        }
        let byte_len = (len as usize)
            .checked_mul(8)
            .ok_or_else(|| "LongArray length overflow".to_string())?;
        self.take(byte_len)
    }
}

/// Decodes NBT Modified UTF-8 string bytes. Zero-copy fast path for valid UTF-8 (all ASCII IDs).
#[inline]
fn decode_nbt_str(bytes: &[u8]) -> ParseResult<Cow<'_, str>> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok(Cow::Borrowed(s));
    }
    // Fallback for Java Modified UTF-8 (e.g. 0xC0 0x80 NUL or CESU-8 surrogates).
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i];
        if b0 < 0x80 {
            out.push(b0 as char);
            i += 1;
        } else if b0 & 0xE0 == 0xC0 && i + 1 < bytes.len() {
            let b1 = bytes[i + 1];
            let cp = ((u32::from(b0 & 0x1F)) << 6) | u32::from(b1 & 0x3F);
            out.push(char::from_u32(cp).ok_or("invalid mutf8 2-byte char")?);
            i += 2;
        } else if b0 & 0xF0 == 0xE0 && i + 2 < bytes.len() {
            let b1 = bytes[i + 1];
            let b2 = bytes[i + 2];
            let cp = ((u32::from(b0 & 0x0F)) << 12)
                | ((u32::from(b1 & 0x3F)) << 6)
                | u32::from(b2 & 0x3F);
            if (0xD800..=0xDBFF).contains(&cp) && i + 5 < bytes.len() && bytes[i + 3] & 0xF0 == 0xE0
            {
                let b4 = bytes[i + 4];
                let b5 = bytes[i + 5];
                let low = ((u32::from(bytes[i + 3] & 0x0F)) << 12)
                    | ((u32::from(b4 & 0x3F)) << 6)
                    | u32::from(b5 & 0x3F);
                if (0xDC00..=0xDFFF).contains(&low) {
                    let full = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                    out.push(char::from_u32(full).ok_or("invalid mutf8 surrogate")?);
                    i += 6;
                    continue;
                }
            }
            out.push(char::from_u32(cp).ok_or("invalid mutf8 3-byte char")?);
            i += 3;
        } else {
            return Err("invalid Modified UTF-8 sequence".into());
        }
    }
    Ok(Cow::Owned(out))
}

/// Pass 1 + Pass 2: Extract `DataVersion` and index section byte slices without
/// decoding any block palettes or copying `LongArray` data.
pub(crate) fn parse_chunk_sections<'a>(nbt: &'a [u8]) -> ParseResult<ParsedChunk<'a>> {
    let mut cur = Cursor::new(nbt);
    let root_tag = cur.read_u8()?;
    if root_tag != TAG_COMPOUND {
        return Err(format!("expected root compound tag, got {root_tag}"));
    }
    cur.skip_str()?;

    let mut data_version: Option<u32> = None;
    let mut modern_sections: Option<RawPaletteSlice<'a>> = None;
    let mut legacy_level_slice: Option<&'a [u8]> = None;

    loop {
        let tag = cur.read_u8()?;
        if tag == TAG_END {
            break;
        }
        let name = cur.read_str_bytes()?;
        match (name, tag) {
            (b"DataVersion", TAG_INT) => {
                let v = cur.read_i32()?;
                if v < 0 {
                    return Err(format!("negative DataVersion {v}"));
                }
                data_version = Some(v as u32);
            }
            (b"sections", TAG_LIST) => {
                modern_sections = Some(cur.read_list_raw()?);
            }
            (b"Level", TAG_COMPOUND) => {
                let start = cur.pos;
                cur.skip_tag(TAG_COMPOUND)?;
                legacy_level_slice = Some(&cur.buf[start..cur.pos]);
            }
            _ => cur.skip_tag(tag)?,
        }
    }

    let data_version = data_version.ok_or_else(|| "missing field DataVersion".to_string())?;
    if data_version < 2529 {
        return Ok(ParsedChunk::Legacy);
    }

    let sections_list = if data_version >= 2844 {
        modern_sections.ok_or_else(|| "missing field sections".to_string())?
    } else {
        let level_bytes = legacy_level_slice.ok_or_else(|| "missing field Level".to_string())?;
        find_legacy_sections(level_bytes)?
    };

    if sections_list.len == 0 {
        return Ok(ParsedChunk::Modern {
            data_version,
            sections: Vec::new(),
        });
    }
    if sections_list.elem_tag != TAG_COMPOUND {
        return Err(format!(
            "expected compound elements in sections list, got tag {}",
            sections_list.elem_tag
        ));
    }

    let mut sections = Vec::with_capacity(sections_list.len);
    let mut scur = Cursor::new(sections_list.bytes);
    for _ in 0..sections_list.len {
        if let Some(sec) = parse_section_ref(&mut scur, data_version)? {
            sections.push(sec);
        }
    }

    Ok(ParsedChunk::Modern {
        data_version,
        sections,
    })
}

fn find_legacy_sections<'a>(level_bytes: &'a [u8]) -> ParseResult<RawPaletteSlice<'a>> {
    let mut cur = Cursor::new(level_bytes);
    let mut sections = None;
    loop {
        let tag = cur.read_u8()?;
        if tag == TAG_END {
            break;
        }
        let name = cur.read_str_bytes()?;
        if name == b"Sections" && tag == TAG_LIST {
            sections = Some(cur.read_list_raw()?);
        } else {
            cur.skip_tag(tag)?;
        }
    }
    sections.ok_or_else(|| "missing field Sections".to_string())
}

fn parse_section_ref<'a>(
    cur: &mut Cursor<'a>,
    data_version: u32,
) -> ParseResult<Option<RawSectionRef<'a>>> {
    let mut y: Option<i8> = None;
    let mut modern_block_states: Option<RawBlockStates<'a>> = None;
    let mut legacy_palette: Option<RawPaletteSlice<'a>> = None;
    let mut legacy_data: Option<&'a [u8]> = None;

    loop {
        let tag = cur.read_u8()?;
        if tag == TAG_END {
            break;
        }
        let name = cur.read_str_bytes()?;
        match (name, tag) {
            (b"Y", TAG_BYTE) => {
                y = Some(cur.read_i8()?);
            }
            (b"block_states", TAG_COMPOUND) if data_version >= 2836 => {
                modern_block_states = Some(parse_modern_block_states(cur)?);
            }
            (b"Palette", TAG_LIST) if data_version < 2836 => {
                legacy_palette = Some(cur.read_list_raw()?);
            }
            (b"BlockStates", TAG_LONG_ARRAY) if data_version < 2836 => {
                legacy_data = Some(cur.read_long_array_bytes()?);
            }
            _ => cur.skip_tag(tag)?,
        }
    }

    let y = y.ok_or_else(|| "missing field Y in section".to_string())?;
    let block_states = if data_version >= 2836 {
        match modern_block_states {
            Some(bs) => bs,
            None => return Ok(None),
        }
    } else {
        match (legacy_data, legacy_palette) {
            (Some(data_bytes), Some(palette)) => match palette.len {
                0 => return Err("empty block state palette".into()),
                1 => RawBlockStates::Single(palette),
                _ => RawBlockStates::Full {
                    palette,
                    data_bytes,
                },
            },
            _ => return Ok(None),
        }
    };

    Ok(Some(RawSectionRef { y, block_states }))
}

fn parse_modern_block_states<'a>(cur: &mut Cursor<'a>) -> ParseResult<RawBlockStates<'a>> {
    let mut palette: Option<RawPaletteSlice<'a>> = None;
    let mut data_bytes: Option<&'a [u8]> = None;

    loop {
        let tag = cur.read_u8()?;
        if tag == TAG_END {
            break;
        }
        let name = cur.read_str_bytes()?;
        match (name, tag) {
            (b"palette", TAG_LIST) => {
                palette = Some(cur.read_list_raw()?);
            }
            (b"data", TAG_LONG_ARRAY) => {
                data_bytes = Some(cur.read_long_array_bytes()?);
            }
            _ => cur.skip_tag(tag)?,
        }
    }

    let palette = palette.ok_or_else(|| "missing field palette in block_states".to_string())?;
    match palette.len {
        0 => Err("empty block state palette".into()),
        1 => Ok(RawBlockStates::Single(palette)),
        _ => Ok(RawBlockStates::Full {
            palette,
            data_bytes: data_bytes.ok_or_else(|| "missing field data in block_states".to_string())?,
        }),
    }
}

/// Pass 3 (on-demand): Resolve a section's block palette directly into `out_colors`
/// without allocating any `String` or `HashMap` in the common UTF-8 case.
pub(crate) fn resolve_section_palette(
    raw: RawPaletteSlice<'_>,
    palette: &Palette,
    out_colors: &mut Vec<Option<BaseColor>>,
) -> ParseResult<()> {
    out_colors.clear();
    out_colors.reserve(raw.len);
    let mut cur = Cursor::new(raw.bytes);

    match raw.elem_tag {
        TAG_STRING => {
            for _ in 0..raw.len {
                let name = decode_nbt_str(cur.read_str_bytes()?)?;
                out_colors.push(palette.resolve_pairs(&name, &[]));
            }
            Ok(())
        }
        TAG_COMPOUND => {
            let mut props_buf: Vec<(Cow<'_, str>, Cow<'_, str>)> = Vec::with_capacity(8);
            for _ in 0..raw.len {
                props_buf.clear();
                let mut block_name: Option<Cow<'_, str>> = None;
                loop {
                    let tag = cur.read_u8()?;
                    if tag == TAG_END {
                        break;
                    }
                    let field = cur.read_str_bytes()?;
                    match (field, tag) {
                        (b"Name" | b"id" | b"", TAG_STRING) => {
                            if block_name.is_some() {
                                return Err("duplicate block id in palette entry".into());
                            }
                            block_name = Some(decode_nbt_str(cur.read_str_bytes()?)?);
                        }
                        (b"Properties" | b"properties", TAG_COMPOUND) => loop {
                            let ptag = cur.read_u8()?;
                            if ptag == TAG_END {
                                break;
                            }
                            let pk = decode_nbt_str(cur.read_str_bytes()?)?;
                            if ptag == TAG_STRING {
                                let pv = decode_nbt_str(cur.read_str_bytes()?)?;
                                props_buf.push((pk, pv));
                            } else {
                                cur.skip_tag(ptag)?;
                            }
                        },
                        _ => cur.skip_tag(tag)?,
                    }
                }
                let name = block_name
                    .ok_or_else(|| "missing block id in palette compound entry".to_string())?;
                let color = if props_buf.is_empty() {
                    palette.resolve_pairs(&name, &[])
                } else {
                    palette.resolve_borrowed(&name, |key| {
                        props_buf
                            .iter()
                            .find_map(|(k, v)| (k.as_ref() == key).then_some(v.as_ref()))
                    })
                };
                out_colors.push(color);
            }
            Ok(())
        }
        other => Err(format!("unsupported palette list element tag {other}")),
    }
}
