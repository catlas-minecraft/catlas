use catlas_colors::BaseColor;
use catlas_reader::{SectionReader, YPos, YPosItem, YPosItemKind};

#[derive(Debug)]
pub enum RenderedPreTile<'a> {
    Normal {
        y_pos_item: YPosItem<'a>,
        block_color: BaseColor,
    },
    Water {
        y_pos: YPos,
        deps: WaterDepsLevel,
        x: u8,
        z: u8,
    },
}

impl<'a> RenderedPreTile<'a> {
    pub fn get_y_pos(&self) -> YPos {
        match self {
            RenderedPreTile::Normal { y_pos_item, .. } => y_pos_item.y_pos,
            RenderedPreTile::Water { y_pos, .. } => *y_pos,
        }
    }
}

#[derive(Debug)]
pub enum WaterDepsLevel {
    Level1,
    Level2,
    Level3,
    Level4,
    Level5,
}

impl From<u8> for WaterDepsLevel {
    fn from(deps: u8) -> Self {
        if deps <= 2 {
            WaterDepsLevel::Level1
        } else if deps <= 4 {
            WaterDepsLevel::Level2
        } else if deps <= 6 {
            WaterDepsLevel::Level3
        } else if deps <= 9 {
            WaterDepsLevel::Level4
        } else {
            WaterDepsLevel::Level5
        }
    }
}

pub trait PreTileRenderer<'a> {
    fn render_pre_tile(self, x: u8, z: u8) -> Option<RenderedPreTile<'a>>;
}

impl<'a, I> PreTileRenderer<'a> for I
where
    I: Iterator<Item = (&'a SectionReader, &'a [Option<BaseColor>])> + Sized + DoubleEndedIterator,
{
    fn render_pre_tile(self, x: u8, z: u8) -> Option<RenderedPreTile<'a>> {
        let mut iter = self
            .rev()
            .filter_map(|(el, colors)| {
                Some(
                    el.y_direction_iter(x, z)?
                        .map(move |item| (colors[item.palette_index], item)),
                )
            })
            .flatten();

        let (block_color, y_pos_item) = loop {
            let (color, item) = iter.next()?;
            if let Some(color) = color {
                if !matches!(color, BaseColor::None) {
                    break (color, item);
                }
            }
        };

        if matches!(block_color, BaseColor::Water) {
            let mut deps = 1;

            for _ in 0..=8 {
                if let Some((Some(BaseColor::Water), y_pos_item)) = iter.next() {
                    match y_pos_item.kind {
                        YPosItemKind::Single => {
                            deps += 10;
                            break;
                        }
                        YPosItemKind::Full => deps += 1,
                    }
                } else {
                    break;
                }
            }

            let deps_level = WaterDepsLevel::from(deps);

            Some(RenderedPreTile::Water {
                y_pos: y_pos_item.y_pos,
                deps: deps_level,
                x,
                z,
            })
        } else {
            Some(RenderedPreTile::Normal {
                y_pos_item,
                block_color,
            })
        }
    }
}
