use std::cmp::Ordering;

use catlas_colors::{BaseColor, MapColor, MapColorLevel};
use catlas_reader::YPosItem;

use crate::{RenderedPreTile, WaterDepsLevel};

pub fn render_tile<'a>(north_y: i32, rendered_pre_tile: Option<RenderedPreTile<'a>>) -> MapColor {
    let Some(rendered_pre_tile) = &rendered_pre_tile else {
        return MapColor::none();
    };
    match rendered_pre_tile {
        RenderedPreTile::Normal {
            y_pos_item,
            block_color,
        } => render_normal_tile(block_color, y_pos_item, north_y),
        RenderedPreTile::Water { deps, x, z, .. } => render_water_tile(deps, *x, *z),
    }
}

fn render_normal_tile(block_color: &BaseColor, y_pos_item: &YPosItem, north_y: i32) -> MapColor {
    let level = match y_pos_item.y_pos.real_y().cmp(&north_y) {
        Ordering::Equal => MapColorLevel::Normal,
        Ordering::Greater => MapColorLevel::Light,
        Ordering::Less => MapColorLevel::Dark,
    };
    MapColor::new(*block_color, level)
}

fn render_water_tile(deps: &WaterDepsLevel, x: u8, z: u8) -> MapColor {
    match deps {
        WaterDepsLevel::Level1 => MapColor::new(BaseColor::Water, MapColorLevel::Light),
        WaterDepsLevel::Level2 => {
            if to_checker_pattern_cell(x, z) {
                MapColor::new(BaseColor::Water, MapColorLevel::Light)
            } else {
                MapColor::new(BaseColor::Water, MapColorLevel::Normal)
            }
        }
        WaterDepsLevel::Level3 => MapColor::new(BaseColor::Water, MapColorLevel::Normal),
        WaterDepsLevel::Level4 => {
            if to_checker_pattern_cell(x, z) {
                MapColor::new(BaseColor::Water, MapColorLevel::Normal)
            } else {
                MapColor::new(BaseColor::Water, MapColorLevel::Dark)
            }
        }
        WaterDepsLevel::Level5 => MapColor::new(BaseColor::Water, MapColorLevel::Dark),
    }
}

///
/// Check the pettern  
/// ```text
/// \ x 0 1 2 3  
/// z            
/// 0   0 1 0 1  
/// 1   1 0 1 0  
/// 2   0 1 0 1  
/// 3   1 0 1 0  
/// ```
fn to_checker_pattern_cell(x: u8, z: u8) -> bool {
    x & 1 ^ z & 1 == 0
}
