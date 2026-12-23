use std::{collections::HashMap, fmt::Display, hash::BuildHasherDefault};

use rustc_hash::FxHasher;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(from = "PaletteEntry")]
pub struct PalettedBlock {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Properties")]
    pub properties: Option<Properties>,
}

// Since 26.3, default states can be bare IDs. In a mixed NBT list they
// are wrapped in {"": id} so all list elements have the same tag type.
#[derive(Deserialize)]
#[serde(untagged)]
enum PaletteEntry {
    Id(String),
    State {
        #[serde(alias = "Name", alias = "")]
        id: String,
        #[serde(alias = "Properties")]
        properties: Option<Properties>,
    },
}

impl From<PaletteEntry> for PalettedBlock {
    fn from(entry: PaletteEntry) -> Self {
        match entry {
            PaletteEntry::Id(name) => Self {
                name,
                properties: None,
            },
            PaletteEntry::State { id, properties } => Self {
                name: id,
                properties,
            },
        }
    }
}

type Hasher = BuildHasherDefault<FxHasher>;
pub type Properties = HashMap<String, String, Hasher>;

impl Display for PalettedBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(properties) = &self.properties {
            if properties.len() == 0 {
                return write!(f, "{}", self.name.clone());
            };
            let mut properties: Vec<_> = properties.iter().collect();

            properties.sort_by(|(key_a, _), (key_b, _)| key_a.cmp(key_b));

            let properties = properties
                .iter()
                .map(|(key, value)| format!("{}={}", key, value))
                .collect::<Vec<_>>()
                .join(",");

            write!(f, "{}[{}]", self.name, properties)
        } else {
            write!(f, "{}", self.name.clone())
        }
    }
}
