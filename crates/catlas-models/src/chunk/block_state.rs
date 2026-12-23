use fastnbt::LongArray;
use serde::{Deserialize, Serialize};

use crate::PalettedBlock;

#[derive(Serialize, Debug, Clone)]
#[serde(untagged)]
pub enum BlockStates {
    FullBlockStates(FullBlockStates),
    SingleBlockStates(SingleBlockStates),
}

impl<'de> Deserialize<'de> for BlockStates {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Container {
            palette: Vec<PalettedBlock>,
            data: Option<LongArray>,
        }

        let Container { mut palette, data } = Container::deserialize(deserializer)?;
        match palette.len() {
            0 => Err(serde::de::Error::custom("empty block state palette")),
            1 => Ok(Self::SingleBlockStates(SingleBlockStates {
                palette: [palette.remove(0)],
            })),
            _ => Ok(Self::FullBlockStates(FullBlockStates {
                palette,
                data: data.ok_or_else(|| serde::de::Error::missing_field("data"))?,
            })),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct FullBlockStates {
    pub palette: Vec<PalettedBlock>,
    pub data: LongArray,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SingleBlockStates {
    pub palette: [PalettedBlock; 1],
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{from_bytes, nbt, to_bytes, Value};

    fn decode(states: Value) -> fastnbt::error::Result<BlockStates> {
        from_bytes(&to_bytes(&states).unwrap())
    }

    #[test]
    fn compact_palette() {
        let states = decode(nbt!({"palette": ["minecraft:stone"]})).unwrap();
        let BlockStates::SingleBlockStates(single) = states else {
            panic!()
        };
        assert_eq!(single.palette[0].name, "minecraft:stone");
    }

    #[test]
    fn mixed_palette_and_legacy_compounds() {
        // In a mixed NBT list, strings get wrapped in a compound with an empty key.
        let states = decode(nbt!({
            "palette": [
                {"": "minecraft:air"},
                {"id": "minecraft:oak_log", "properties": {"axis": "x"}},
                {"Name": "minecraft:oak_log", "Properties": {"axis": "z"}},
                {"id": "minecraft:stone"}
            ],
            "data": (LongArray::new(vec![0; 256]))
        }))
        .unwrap();
        let BlockStates::FullBlockStates(full) = states else {
            panic!()
        };
        assert_eq!(full.palette[0].name, "minecraft:air");
        assert_eq!(full.palette[1].properties.as_ref().unwrap()["axis"], "x");
        assert_eq!(full.palette[2].properties.as_ref().unwrap()["axis"], "z");
        assert_eq!(full.palette[3].name, "minecraft:stone");
    }

    #[test]
    fn invalid_palettes_are_not_treated_as_air() {
        assert!(decode(nbt!({"palette": [{"unexpected": "minecraft:air"}]})).is_err());
        assert!(decode(nbt!({"palette": ["minecraft:dirt", "minecraft:stone"]})).is_err());
    }
}
