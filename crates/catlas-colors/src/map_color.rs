use num_derive::{FromPrimitive, ToPrimitive};

use super::base_color::BaseColor;

#[derive(Debug, FromPrimitive, ToPrimitive, Clone, Copy)]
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

#[derive(Debug, Clone)]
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

    pub fn rgba(&self) -> [u8; 4] {
        if matches!(self.base, BaseColor::None) {
            return [0; 4];
        }
        let rgb = crate::generated::RGB[self.base as usize];
        let factor: u32 = [180, 220, 255, 135][self.level as usize];
        let channel = |shift: u32| (((rgb >> shift) & 255) * factor / 255) as u8;
        [channel(16), channel(8), channel(0), 255]
    }
}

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
