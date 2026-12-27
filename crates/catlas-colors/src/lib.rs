pub mod base_color;
pub mod map_color;
#[rustfmt::skip]
mod generated;

pub use base_color::*;
pub use map_color::*;
use num_traits::FromPrimitive;

struct Switch(&'static str, &'static str, &'static [(&'static str, u16)]);

/// Immutable view over the shared history. Only store the selected release.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub data_version: u32,
}

impl Palette {
    pub fn for_data_version(version: u32) -> Self {
        let versions = generated::VERSIONS;
        let end = versions.partition_point(|&v| v <= version);
        Self {
            data_version: versions[end.saturating_sub(1)],
        }
    }

    /// Zero-allocation color resolution from a borrowed block ID and property lookup closure.
    /// Unknown IDs are distinct from transparent blocks.
    #[inline]
    pub fn resolve_borrowed<'a>(
        &self,
        name: &str,
        mut get_prop: impl FnMut(&str) -> Option<&'a str>,
    ) -> Option<BaseColor> {
        let i = generated::BLOCKS
            .binary_search_by_key(&name, |row| row.0)
            .ok()?;
        let (_, start, len) = generated::BLOCKS[i];
        let changes = &generated::CHANGES[start as usize..start as usize + len as usize];
        let mut rule = changes
            .iter()
            .rev()
            .find(|row| row.0 <= self.data_version)?
            .1;
        // 0..=61 are color IDs, 255 marks a removed block, higher values reference switches.
        while rule >= 256 {
            let Switch(key, default, cases) = generated::SWITCHES[usize::from(rule - 256)];
            let value = get_prop(key).unwrap_or(default);
            rule = cases.iter().find(|case| case.0 == value)?.1;
        }
        BaseColor::from_u16(rule)
    }

    /// Zero-allocation color resolution from a borrowed block ID and a small slice of `(key, value)` pairs.
    #[inline]
    pub fn resolve_pairs(&self, name: &str, props: &[(&str, &str)]) -> Option<BaseColor> {
        self.resolve_borrowed(name, |key| {
            props.iter().find_map(|&(k, v)| (k == key).then_some(v))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(version: u32, name: &str, props: &[(&str, &str)]) -> Option<BaseColor> {
        Palette::for_data_version(version).resolve_pairs(&format!("minecraft:{name}"), props)
    }

    #[test]
    fn release_boundaries_and_renamed_blocks() {
        assert_eq!(Palette::for_data_version(2529).data_version, 2566);
        assert_eq!(Palette::for_data_version(5022).data_version, 4903);
        assert_eq!(
            Palette::for_data_version(u32::MAX).data_version,
            *generated::VERSIONS.last().unwrap()
        );
        assert!(generated::VERSIONS.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(resolve(3578, "grass", &[]), Some(BaseColor::Plant));
        assert_eq!(resolve(3578, "short_grass", &[]), None);
        assert_eq!(resolve(3698, "short_grass", &[]), Some(BaseColor::Plant));
        assert_eq!(resolve(3698, "grass", &[]), None);
        assert_eq!(resolve(4440, "chain", &[]), Some(BaseColor::None));
        assert_eq!(resolve(4554, "chain", &[]), None);
        assert_eq!(resolve(4554, "iron_chain", &[]), Some(BaseColor::None));
    }

    #[test]
    fn same_id_changes_color() {
        assert_eq!(resolve(4554, "acacia_shelf", &[]), Some(BaseColor::Wood));
        assert_eq!(resolve(4670, "acacia_shelf", &[]), Some(BaseColor::Wood));
        assert_eq!(
            resolve(4671, "acacia_shelf", &[]),
            Some(BaseColor::ColorOrange)
        );
    }

    #[test]
    fn default_states_and_water_overlays() {
        let color = |name, props: &[(&str, &str)]| resolve(5023, name, props);
        use BaseColor::*;
        assert_eq!(color("glass", &[]), Some(BaseColor::None));
        assert_eq!(color("unknown", &[]), Option::None);
        assert_eq!(color("oak_log", &[]), Some(Wood));
        assert_eq!(color("oak_log", &[("axis", "x")]), Some(Podzol));
        assert_eq!(color("red_bed", &[]), Some(ColorRed));
        assert_eq!(color("red_bed", &[("part", "head")]), Some(Wool));
        let wet = ("waterlogged", "true");
        assert_eq!(color("oak_slab", &[wet]), Some(Water));
        assert_eq!(color("oak_slab", &[wet, ("type", "top")]), Some(Wood));
        assert_eq!(color("oak_trapdoor", &[wet, ("half", "top")]), Some(Wood));
        assert_eq!(
            color("oak_trapdoor", &[wet, ("half", "top"), ("open", "true")]),
            Some(Water)
        );
        assert_eq!(color("oak_stairs", &[wet, ("half", "top")]), Some(Water));
    }

    #[test]
    fn map_shading() {
        use MapColorLevel::*;
        let shades =
            [Dark, Normal, Light, Deep].map(|level| MapColor::new(BaseColor::Grass, level).rgba());
        assert_eq!(
            shades,
            [
                [89, 125, 39, 255],
                [109, 153, 48, 255],
                [127, 178, 56, 255],
                [67, 94, 29, 255]
            ]
        );
        assert_eq!(MapColor::none().rgba(), [0; 4]);
    }
}
