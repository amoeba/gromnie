//! What clothes look like on whoever wears them.
//!
//! This doesn't depend on where the clothes come from. For now, everybody wears
//! what they chose at creation (`LookTable::outfit`).
//! TODO: once characters have items, `Worn` is what they wear instead. An item
//! has all of its fields: its clothing table, palette template and shade.

use std::collections::BTreeMap;

use asheron_rs::dat::{ClothingTable, PaletteSet};
use serde::{Deserialize, Serialize};

use super::Hue;
use super::tables::{Changes, Description};

/// Clothing by ID, which starts with 0x10.
pub type ClothingTables = BTreeMap<u32, Clothing>;

/// What a garment does to its wearer. All IDs are whole, with their type.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clothing {
    /// The parts of the body that it covers, by the setup of the wearer.
    pub fits: BTreeMap<u32, Changes>,
    /// By palette template.
    pub colors: BTreeMap<u32, Vec<Dye>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dye {
    /// One of which a hue picks.
    pub palettes: Vec<u32>,
    /// What it replaces in the palette of the wearer: offsets and lengths, in
    /// groups of 8 colors.
    pub ranges: Vec<(u8, u8)>,
}

/// A garment that someone wears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Worn {
    pub(crate) clothing_id: u32,
    pub(crate) palette_template: u32,
    pub(crate) hue: Hue,
}

impl Clothing {
    /// `palette_set` reads one by its ID.
    pub(super) fn from_data_file(
        table: &ClothingTable,
        palette_set: &mut impl FnMut(u32) -> Result<PaletteSet, String>,
    ) -> Result<Self, String> {
        let fits = table.base_effects.iter().map(|(setup_id, parts)| {
            let mut changes = Changes::default();
            for part in parts {
                changes.parts.push((part.part_index, part.model_id));
                let textures = part.texture_effects.iter();
                changes.textures.extend(
                    textures
                        .map(|change| (part.part_index, change.old_texture, change.new_texture)),
                );
            }
            (*setup_id, changes)
        });
        let mut colors = BTreeMap::new();
        for (template, color) in &table.sub_palette_effects {
            let mut dyes = Vec::new();
            for dye in &color.sub_palettes {
                let ranges = dye.ranges.iter();
                let ranges = ranges.map(|range| groups(range.offset, range.num_colors));
                dyes.push(Dye {
                    palettes: palette_set(dye.palette_set)?.palettes,
                    ranges: ranges.collect::<Result<_, _>>()?,
                });
            }
            colors.insert(*template, dyes);
        }
        Ok(Self {
            fits: fits.collect(),
            colors,
        })
    }

    /// Put it on: the client's `ClothingTable::BuildObjDesc`. `setups` are the
    /// setup of the wearer and what to use instead if this doesn't have it.
    /// What doesn't fit isn't shown.
    pub(super) fn put_on(&self, worn: &Worn, setups: [u32; 2], description: &mut Description) {
        let Some(changes) = setups.iter().find_map(|setup| self.fits.get(setup)) else {
            return;
        };
        description.change(changes);
        let dyes = self.colors.get(&worn.palette_template);
        for dye in dyes.into_iter().flatten() {
            let Some(palette) = worn.hue.palette(&dye.palettes) else {
                continue;
            };
            for range in &dye.ranges {
                description.dye(palette, *range);
            }
        }
    }
}

/// Data files count single colors, and descriptions groups of 8. There, a length
/// of 0 means all 256 groups, which no clothes from character creation dye.
fn groups(offset: u32, colors: u32) -> Result<(u8, u8), String> {
    let group = |colors: u32| {
        let groups = (colors % 8 == 0).then_some(colors / 8);
        groups.and_then(|groups| u8::try_from(groups).ok())
    };
    group(offset)
        .zip(group(colors).filter(|length| *length != 0))
        .ok_or_else(|| format!("it dyes {colors} colors from {offset}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::dat::{
        CloObjectEffect, CloSubPalEffect, CloSubPalette, CloSubPaletteRange, CloTextureEffect,
    };

    fn table(offset: u32, num_colors: u32) -> ClothingTable {
        let part = CloObjectEffect {
            part_index: 9,
            model_id: 0x0100_0001,
            texture_effects: vec![CloTextureEffect {
                old_texture: 0x0500_0001,
                new_texture: 0x0500_0002,
            }],
        };
        let color = CloSubPalEffect {
            icon_id: 0,
            sub_palettes: vec![CloSubPalette {
                palette_set: 0x0F00_0001,
                ranges: vec![CloSubPaletteRange { offset, num_colors }],
            }],
        };
        ClothingTable {
            base_effects: [(0x0200_0001, vec![part])].into(),
            sub_palette_effects: [(93, color)].into(),
        }
    }

    fn read(table: &ClothingTable) -> Result<Clothing, String> {
        Clothing::from_data_file(table, &mut |id| {
            assert_eq!(id, 0x0F00_0001);
            Ok(PaletteSet {
                palettes: vec![0x0400_0001, 0x0400_0002],
            })
        })
    }

    #[test]
    fn colors_are_counted_in_groups_of_8() {
        let expected = Clothing {
            fits: [(
                0x0200_0001,
                Changes {
                    textures: vec![(9, 0x0500_0001, 0x0500_0002)],
                    parts: vec![(9, 0x0100_0001)],
                },
            )]
            .into(),
            colors: [(
                93,
                vec![Dye {
                    palettes: vec![0x0400_0001, 0x0400_0002],
                    ranges: vec![(40, 24)],
                }],
            )]
            .into(),
        };
        assert_eq!(read(&table(320, 192)), Ok(expected));
    }

    #[test]
    fn ranges_that_descriptions_cant_have_are_refused() {
        for (offset, colors) in [(321, 192), (320, 191), (2048, 8), (0, 2048), (320, 0)] {
            assert!(read(&table(offset, colors)).is_err(), "{offset} {colors}");
        }
    }
}
