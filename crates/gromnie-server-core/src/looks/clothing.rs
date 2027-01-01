//! What clothes look like on whoever wears them. They're items, also those that the
//! player chose at creation.

use std::collections::BTreeMap;

use asheron_rs::dat::{ClothingTable, PaletteSet};
use asheron_rs::enums::CoverageMask;
use asheron_rs::types::ObjDesc;
use serde::{Deserialize, Serialize};

use super::Hue;
use super::tables::{Changes, Description};
use crate::cloaks;
use crate::items::Item;
use crate::items::definitions::Definition;

/// Clothing by ID, which starts with 0x10.
pub type ClothingTables = BTreeMap<u32, Clothing>;

/// What a garment does to its wearer. All IDs are whole, with their type.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clothing {
    /// The parts of the body that it covers, by the setup of the wearer.
    pub fits: BTreeMap<u32, Changes>,
    /// By palette template.
    pub colors: BTreeMap<u32, Color>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color {
    /// The icon of such an item, or 0 if it has none of its own.
    pub icon: u32,
    pub dyes: Vec<Dye>,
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
    /// What it covers. This is also its layer: what has the higher number is over
    /// what has the lower one. It's `ClothingPriority` in ACE, which sorts by it
    /// (`Creature.CalculateObjDesc`).
    /// ACE sorts armor in another way, but the armor that we have looks the same with both.
    /// Boots go over leggings: that's how the captures show Leather Boots.
    pub(crate) coverage: CoverageMask,
    pub(crate) clothing_id: u32,
    pub(crate) palette_template: u32,
    pub(crate) hue: Hue,
}

impl Worn {
    /// `None` if it isn't clothing.
    fn of(definition: &Definition) -> Option<Self> {
        definition.coverage?;
        Self::by_itself(definition)
    }

    /// The same for items that aren't clothing, but have such a file too. They cover nothing.
    fn by_itself(definition: &Definition) -> Option<Self> {
        let shade = f64::from(definition.shade.unwrap_or(0.0));
        Some(Self {
            coverage: CoverageMask::from_bits_retain(definition.coverage.unwrap_or(0)),
            clothing_id: definition.clothing_id?,
            palette_template: definition.palette_template.unwrap_or(0),
            hue: Hue::from_bits(shade.to_bits())?,
        })
    }

    /// Whether it goes on the head and nowhere else. Hoods that belong to something bigger
    /// don't count, as in ACE (`Creature.CalculateObjDesc`).
    pub(crate) fn is_helm(&self) -> bool {
        self.coverage == CoverageMask::HEAD
    }

    pub(crate) fn is_cloak(&self) -> bool {
        self.coverage == cloaks::COVERAGE
    }
}

/// The clothes among a character's items that it wears, whatever order the items are in.
/// The lowest layer comes first.
pub(crate) fn worn_clothes(items: &[Item]) -> Vec<Worn> {
    let worn = items.iter().filter(|item| item.worn_in().is_some());
    let clothes = worn.filter_map(|item| Worn::of(&item.stack.definition));
    let mut clothes: Vec<_> = clothes.collect();
    clothes.sort_by_key(|worn| (worn.coverage.bits(), worn.clothing_id));
    clothes
}

/// The palette of clothes that nobody wears. Every Cloth Cap had this one in the retail
/// captures, and every Pathwarden Helm.
pub(crate) const CLOTHES_PALETTE: u32 = 0x0400_007E;

/// The one of most other items there, such as bows, sacks and potions. Those with another one have
/// it in `Definition::base_palette`: it's often that of the item's texture, but not always.
const ITEM_PALETTE: u32 = 0x0400_0BEF;

impl Clothing {
    /// What an item with this file looks like by itself. The file has something for
    /// its own setup then, as it has for those of players. `None` if it doesn't.
    pub(crate) fn describe(&self, item: &Definition) -> Option<ObjDesc> {
        let worn = Worn::by_itself(item)?;
        self.fits.get(&item.setup_id)?;
        let mut description = Description::default();
        self.put_on(&worn, [item.setup_id; 2], &mut description);
        let usual = match item.coverage {
            Some(_) => CLOTHES_PALETTE,
            None => ITEM_PALETTE,
        };
        description.with_palette(item.base_palette.unwrap_or(usual))
    }

    /// The same for something with this setup that isn't an item, such as a chest. It has none of
    /// the colors.
    pub(crate) fn describe_setup(&self, setup: u32) -> Option<ObjDesc> {
        let changes = self.fits.get(&setup)?;
        let mut description = Description::default();
        description.change(changes);
        // Without other colors, retail named no palette.
        Some(ObjDesc {
            palette: None,
            ..description.with_palette(ITEM_PALETTE)?
        })
    }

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
            let icon = color.icon_id;
            colors.insert(*template, Color { icon, dyes });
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
        let color = self.colors.get(&worn.palette_template);
        for dye in color.iter().flat_map(|color| &color.dyes) {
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
/// of 0 means all 256 groups, as retail sent it for most items that aren't clothes.
fn groups(offset: u32, colors: u32) -> Result<(u8, u8), String> {
    let group = |colors: u32| {
        let groups = (colors % 8 == 0).then_some(colors / 8);
        groups.and_then(|groups| u8::try_from(groups).ok())
    };
    let length = match (offset, colors) {
        (0, 2048) => Some(0),
        _ => group(colors).filter(|length| *length != 0),
    };
    group(offset)
        .zip(length)
        .ok_or_else(|| format!("it dyes {colors} colors from {offset}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::temporary;
    use asheron_rs::dat::{
        CloObjectEffect, CloSubPalEffect, CloSubPalette, CloSubPaletteRange, CloTextureEffect,
    };

    fn worn(coverage: CoverageMask, clothing_id: u32) -> Worn {
        Worn {
            coverage,
            clothing_id,
            palette_template: 0,
            hue: Hue::of_place(0, 1),
        }
    }

    #[test]
    fn robes_with_hoods_are_no_helmets() {
        let is_helm = |coverage| worn(coverage, 1).is_helm();
        assert!(is_helm(CoverageMask::HEAD));
        assert!(!is_helm(CoverageMask::HEAD | CoverageMask::CHEST));
        assert!(!is_helm(CoverageMask::CHEST));
    }

    /// The base palette that's sent for an item of this kind that has some color.
    fn base_palette(item: &Definition) -> u32 {
        let dyes = vec![Dye {
            palettes: vec![0x0400_0001],
            ranges: vec![(0, 0)],
        }];
        let template = item.palette_template.unwrap_or(0);
        let look = Clothing {
            fits: [(item.setup_id, Changes::default())].into(),
            colors: [(template, Color { icon: 0, dyes })].into(),
        };
        look.describe(item).unwrap().palette.unwrap().0
    }

    #[test]
    fn items_have_the_base_palettes_that_retail_sent() {
        let items = temporary().into_iter();
        let items = items.filter(|it| it.clothing_id.is_some() && it.coverage.is_none());
        let (usual, others): (Vec<_>, Vec<_>) = items
            .map(|it| (it.class, base_palette(&it)))
            .partition(|(_, palette)| *palette == 0xBEF);
        let expected = [
            (12743, 0x1E9C), // Training Stick
            (27881, 0x195D), // Searing Orb, from ACE World
            (31779, 0x1E9C), // Spine Glaive
            (41512, 0x1A25), // Training Spadone
            (45549, 0x1D8C), // Training Bastone
            (45557, 0x1A24), // Training Handwraps
            (45558, 0x1A24), // Training Knuckles
        ];
        assert_eq!(
            others.into_iter().collect::<BTreeMap<_, _>>(),
            expected.into()
        );
        let usual: BTreeMap<_, _> = usual.into_iter().collect();
        // Light Crossbow, War Axe, Training Shortbow, Foci of Shadow
        for class in [312, 31769, 12741, 43173] {
            assert!(usual.contains_key(&class), "{class}");
        }
    }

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
            icon_id: 0x0600_0FF0,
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
                Color {
                    icon: 0x0600_0FF0,
                    dyes: vec![Dye {
                        palettes: vec![0x0400_0001, 0x0400_0002],
                        ranges: vec![(40, 24)],
                    }],
                },
            )]
            .into(),
        };
        assert_eq!(read(&table(320, 192)), Ok(expected));
    }

    #[test]
    fn a_length_of_0_is_the_whole_palette() {
        let clothing = read(&table(0, 2048)).unwrap();
        assert_eq!(clothing.colors[&93].dyes[0].ranges, [(0, 0)]);
    }

    #[test]
    fn ranges_that_descriptions_cant_have_are_refused() {
        for (offset, colors) in [(321, 192), (320, 191), (2048, 8), (8, 2048), (320, 0)] {
            assert!(read(&table(offset, colors)).is_err(), "{offset} {colors}");
        }
    }
}
