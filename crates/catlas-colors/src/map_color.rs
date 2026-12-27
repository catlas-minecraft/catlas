use num_derive::{FromPrimitive, ToPrimitive};

use super::base_color::BaseColor;

#[derive(Debug, FromPrimitive, ToPrimitive, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MapColorLevel {
    Dark,
    Normal,
    /// Default
    Light,
    Deep,
}

impl Default for MapColorLevel {
    fn default() -> Self {
        MapColorLevel::Light
    }
}

/// Number of entries in the fixed map color palette:
/// index `0` is transparent (`BaseColor::None`), and indices `1..=244` cover
/// all 61 opaque `BaseColor` variants across the 4 `MapColorLevel` shades.
pub const PALETTE_LEN: usize = 1 + (crate::generated::RGB.len() - 1) * 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapColor {
    pub base: BaseColor,
    pub level: MapColorLevel,
}

impl MapColor {
    pub const fn none() -> MapColor {
        MapColor {
            base: BaseColor::None,
            level: MapColorLevel::Light,
        }
    }

    pub const fn error() -> MapColor {
        MapColor::new(BaseColor::None, MapColorLevel::Deep)
    }

    pub const fn new(base_color: BaseColor, level: MapColorLevel) -> MapColor {
        MapColor {
            base: base_color,
            level,
        }
    }

    #[inline]
    pub const fn palette_index(self) -> u8 {
        match self.base {
            BaseColor::None => 0,
            base => 1 + (base as u8 - 1) * 4 + (self.level as u8),
        }
    }

    #[inline]
    pub const fn rgba(&self) -> [u8; 4] {
        if matches!(self.base, BaseColor::None) {
            return [0; 4];
        }
        let rgb = crate::generated::RGB[self.base as usize];
        let factor: u32 = [180, 220, 255, 135][self.level as usize];
        let r = (((rgb >> 16) & 255) * factor / 255) as u8;
        let g = (((rgb >> 8) & 255) * factor / 255) as u8;
        let b = ((rgb & 255) * factor / 255) as u8;
        [r, g, b, 255]
    }
}

const fn shade_rgb(rgb: u32, level: usize) -> [u8; 3] {
    let factor: u32 = [180, 220, 255, 135][level];
    let r = (((rgb >> 16) & 255) * factor / 255) as u8;
    let g = (((rgb >> 8) & 255) * factor / 255) as u8;
    let b = ((rgb & 255) * factor / 255) as u8;
    [r, g, b]
}

/// 256-entry RGB table (768 bytes) for lossless indexed GIF encoding.
/// Index 0 is transparent (`frame.transparent = Some(0)`).
pub const GIF_PALETTE_RGB: [u8; 256 * 3] = {
    let mut table = [0u8; 256 * 3];
    let mut base = 1usize;
    while base < crate::generated::RGB.len() {
        let rgb = crate::generated::RGB[base];
        let mut level = 0usize;
        while level < 4 {
            let idx = 1 + (base - 1) * 4 + level;
            let [r, g, b] = shade_rgb(rgb, level);
            table[idx * 3] = r;
            table[idx * 3 + 1] = g;
            table[idx * 3 + 2] = b;
            level += 1;
        }
        base += 1;
    }
    table
};

/// 245-entry RGB table for lossless 8-bit Indexed PNG encoding (`PLTE` + `tRNS = &[0]`).
pub const PNG_PALETTE_RGB: [u8; PALETTE_LEN * 3] = {
    let mut table = [0u8; PALETTE_LEN * 3];
    let mut i = 0usize;
    while i < PALETTE_LEN * 3 {
        table[i] = GIF_PALETTE_RGB[i];
        i += 1;
    }
    table
};

impl From<(BaseColor, MapColorLevel)> for MapColor {
    fn from((base, level): (BaseColor, MapColorLevel)) -> Self {
        MapColor::new(base, level)
    }
}

impl Default for MapColor {
    fn default() -> Self {
        Self::none()
    }
}

impl Into<[u8; 4]> for MapColor {
    fn into(self) -> [u8; 4] {
        self.rgba()
    }
}

impl Into<[u8; 4]> for &MapColor {
    fn into(self) -> [u8; 4] {
        self.rgba()
    }
}
