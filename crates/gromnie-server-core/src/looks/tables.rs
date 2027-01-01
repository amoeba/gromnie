//! What players can choose from for their looks, and what a choice looks like.
//!
//! The tables come from the operator's own `client_portal.dat`, whose contents
//! aren't part of this project. Without them, nobody's choices are shown.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use asheron_rs::dat::{self, CharGenLooks, ClothingTable, GearCG, PaletteSet, SexCG};
use asheron_rs::enums::{EquipMask, HeritageGroup};
use asheron_rs::types::{AnimPartChange, DataId, ObjDesc, Subpalette, TextureMapChange};
use serde::{Deserialize, Serialize};

use super::clothing::{Clothing, ClothingTables, Worn};
use super::{ChosenClothes, Hue, Looks};
use crate::appearance::CharacterSetup;
use crate::items::own::{Own, Values};
use crate::items::{Definition, NewItem};

/// All that's imported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    pub looks: LookTables,
    /// How items look, by the ID of the file that says so.
    pub clothing: ClothingTables,
}

/// The tables, by heritage and gender.
pub type LookTables = BTreeMap<(u32, u32), LookTable>;

/// The first byte of every object description.
const OBJECT_DESCRIPTION: u8 = 0x11;

// Which groups of 8 colors these have in the palette, as offset and length. The
// client's own creation screen uses these numbers, and so does ACE's
// `WorldObject.AddBaseModelData`.
const SKIN_COLORS: (u8, u8) = (0, 24);
const HAIR_COLORS: (u8, u8) = (24, 8);
const EYE_COLORS: (u8, u8) = (32, 8);

/// The parts of a body that a cloak covers, and the model without anything in it that they have
/// otherwise. In the client's file, all bodies have it there, except for those of Olthoi, which
/// don't have all of these parts.
const CLOAK_PARTS: RangeInclusive<u8> = 29..=33;
const EMPTY: u32 = 0x0100_01EC;

/// What one gender of a heritage can choose from. Choices are places in these
/// lists. All IDs are whole, with their type.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookTable {
    pub base_palette: u32,
    /// What's different about every body. Some are bare where their setup has
    /// clothes.
    pub body: Changes,
    /// Palettes, one of which a hue picks.
    pub skins: Vec<u32>,
    /// The same for each color.
    pub hair_colors: Vec<Vec<u32>>,
    pub eye_colors: Vec<u32>,
    pub hair_styles: Vec<HairStyle>,
    pub eyes: Vec<Eyes>,
    pub noses: Vec<Changes>,
    pub mouths: Vec<Changes>,
    /// What kinds of items the clothes are that a new character can have. Those who don't
    /// get any have none here.
    pub hat_classes: Vec<u32>,
    pub shirt_classes: Vec<u32>,
    pub trousers_classes: Vec<u32>,
    pub shoes_classes: Vec<u32>,
    /// Palette templates, which players choose themselves instead of a place in
    /// this list.
    pub clothing_colors: Vec<u32>,
}

/// A garment that a player chose for a new character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dyed {
    pub(crate) class: u32,
    pub(crate) palette_template: u32,
    pub(crate) hue: Hue,
}

impl Dyed {
    /// As a new item that's worn. `looks` has what such items look like. `None` if nobody
    /// can wear it.
    pub(crate) fn item(&self, definition: &Definition, looks: &ClothingTables) -> Option<NewItem> {
        let look = definition.clothing_id.and_then(|id| looks.get(&id));
        let color = look.and_then(|look| look.colors.get(&self.palette_template));
        // Icons of items go without their type.
        let icon = color.map(|color| color.icon & 0xFF_FFFF);
        Some(NewItem {
            own: Own::new(Values {
                palette: Some(self.palette_template),
                shade: Some(self.hue.get() as f32),
                icon: icon.filter(|icon| *icon != 0),
                ..Values::default()
            }),
            worn_in: Some(EquipMask::from_bits_retain(definition.slots?)),
            ..NewItem::new(self.class, 1)
        })
    }
}

/// Hair along with the head. Some heritages choose their whole body with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HairStyle {
    pub bald: bool,
    /// Replaces the setup of the heritage and gender.
    pub setup_id: Option<u32>,
    pub changes: Changes,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eyes {
    pub changes: Changes,
    pub changes_if_bald: Changes,
}

/// What's different from the setup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    /// The part, the old texture and the new one.
    pub textures: Vec<(u8, u32, u32)>,
    /// The part and its model.
    pub parts: Vec<(u8, u32)>,
}

/// What a character looks like, as clients are told.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    /// If it isn't the one of the heritage and gender.
    pub(crate) setup_id: Option<u32>,
    /// The same.
    pub(crate) motion_table_id: Option<u32>,
    pub(crate) description: ObjDesc,
}

impl LookTable {
    /// The looks of `sex`, with the palettes of the sets that it refers to.
    fn from_data_file(
        sex: &SexCG,
        palette_set: &mut impl FnMut(u32) -> Result<PaletteSet, String>,
    ) -> Result<Self, String> {
        let mut palettes = |id| palette_set(id).map(|set| set.palettes);
        Ok(Self {
            base_palette: sex.base_palette,
            body: Changes::from(&sex.base_obj_desc),
            skins: palettes(sex.skin_palette_set)?,
            hair_colors: sex
                .hair_colors
                .iter()
                .map(|id| palettes(*id))
                .collect::<Result<_, _>>()?,
            eye_colors: sex.eye_colors.clone(),
            hair_styles: sex
                .hair_styles
                .iter()
                .map(|style| HairStyle {
                    bald: style.bald,
                    setup_id: style.alternate_setup,
                    changes: Changes::from(&style.obj_desc),
                })
                .collect(),
            eyes: sex
                .eye_strips
                .iter()
                .map(|eyes| Eyes {
                    changes: Changes::from(&eyes.obj_desc),
                    changes_if_bald: Changes::from(&eyes.obj_desc_bald),
                })
                .collect(),
            noses: sex
                .nose_strips
                .iter()
                .map(|n| (&n.obj_desc).into())
                .collect(),
            mouths: sex
                .mouth_strips
                .iter()
                .map(|m| (&m.obj_desc).into())
                .collect(),
            hat_classes: classes(&sex.headgear),
            shirt_classes: classes(&sex.shirts),
            trousers_classes: classes(&sex.pants),
            shoes_classes: classes(&sex.footwear),
            clothing_colors: sex.clothing_colors.clone(),
        })
    }

    /// The garments among `chosen` that exist, as items: their classes and colors.
    pub(crate) fn clothes(&self, chosen: &ChosenClothes) -> Vec<Dyed> {
        let choices = [
            (&self.hat_classes, &chosen.hat),
            (&self.shirt_classes, &chosen.shirt),
            (&self.trousers_classes, &chosen.trousers),
            (&self.shoes_classes, &chosen.shoes),
        ];
        let dyed = choices.into_iter().filter_map(|(classes, garment)| {
            let color = garment.palette_template;
            Some(Dyed {
                class: *pick(classes, garment.style)?,
                palette_template: self.clothing_colors.contains(&color).then_some(color)?,
                hue: garment.hue?,
            })
        });
        dyed.collect()
    }

    /// What `looks` looks like in the clothes `worn`, or `None` if nobody can
    /// choose that. `setup` has the body of the heritage and gender.
    ///
    /// This does what the client does on its creation screen
    /// (`ACCharGenData::GenerateBaseAppearanceData`, and
    /// `ClothingTable::BuildObjDesc` between the hair and the face).
    pub(crate) fn look(
        &self,
        looks: &Looks,
        setup: CharacterSetup,
        worn: &[(Worn, &Clothing)],
    ) -> Option<Look> {
        let hair = pick(&self.hair_styles, looks.hair_style)?;
        let eyes = pick(&self.eyes, looks.eyes)?.on(hair);
        let nose = pick(&self.noses, looks.nose)?;
        let mouth = pick(&self.mouths, looks.mouth)?;
        let hair_colors = pick(&self.hair_colors, looks.hair_color)?;

        let mut description = Description::default();
        if !is_olthoi(setup.heritage_group) {
            // Clients keep the model of a part until they hear of another one, so a cloak that
            // comes off would stay. Retail also named these parts in every look.
            description.change(&Changes {
                parts: CLOAK_PARTS.map(|part| (part, EMPTY)).collect(),
                ..Changes::default()
            });
        }
        description.change(&self.body);
        description.change(&hair.changes);
        // Clothes don't know all the bodies that come with hair.
        let setups = [hair.setup_id.unwrap_or(setup.setup_id), setup.setup_id];
        for (worn, clothing) in worn {
            clothing.put_on(worn, setups, &mut description);
        }
        for changes in [eyes, nose, mouth] {
            description.change(changes);
        }
        description.dye(looks.skin_hue?.palette(&self.skins)?, SKIN_COLORS);
        description.dye(looks.hair_hue?.palette(hair_colors)?, HAIR_COLORS);
        description.dye(*pick(&self.eye_colors, looks.eye_color)?, EYE_COLORS);
        let (setup_id, motion_table_id) = looks.body(hair, setup);
        Some(Look {
            setup_id,
            motion_table_id,
            description: description.with_palette(self.base_palette)?,
        })
    }
}

impl Eyes {
    pub(super) fn on(&self, hair: &HairStyle) -> &Changes {
        match hair.bald {
            true => &self.changes_if_bald,
            false => &self.changes,
        }
    }
}

fn classes(garments: &[GearCG]) -> Vec<u32> {
    garments.iter().map(|g| g.weenie_default).collect()
}

/// What's different from the setup, in the order that it's drawn. Changes
/// replace earlier ones of the same thing, as in the client's `ObjDesc`.
#[derive(Default)]
pub(super) struct Description {
    /// The palette, and its offset and length.
    palettes: Vec<(u32, (u8, u8))>,
    changes: Changes,
}

impl Description {
    pub(super) fn change(&mut self, new: &Changes) {
        let Changes { textures, parts } = &mut self.changes;
        for change in &new.parts {
            parts.retain(|(part, _)| *part != change.0);
            parts.push(*change);
        }
        for change in &new.textures {
            textures.retain(|(part, old, _)| (*part, *old) != (change.0, change.1));
            textures.push(*change);
        }
    }

    pub(super) fn dye(&mut self, palette: u32, range: (u8, u8)) {
        self.palettes.retain(|(_, earlier)| *earlier != range);
        self.palettes.push((palette, range));
    }

    /// `None` if there are more changes than fit in a message.
    pub(super) fn with_palette(self, base_palette: u32) -> Option<ObjDesc> {
        let palettes = self.palettes.into_iter();
        let subpalettes = palettes.map(|(id, (offset, num_colors))| Subpalette {
            palette: without_type(id),
            offset,
            num_colors,
        });
        let textures = self.changes.textures.into_iter();
        let textures = textures.map(|(part_index, old, new)| TextureMapChange {
            part_index,
            old_tex_id: without_type(old),
            new_tex_id: without_type(new),
        });
        let parts = self.changes.parts.into_iter();
        let parts = parts.map(|(part_index, model)| AnimPartChange {
            part_index,
            part_id: without_type(model),
        });
        Some(ObjDesc {
            version: OBJECT_DESCRIPTION,
            palette_count: subpalettes.len().try_into().ok()?,
            texture_count: textures.len().try_into().ok()?,
            model_count: parts.len().try_into().ok()?,
            palette: Some(without_type(base_palette)),
            subpalettes: subpalettes.collect(),
            tm_changes: textures.collect(),
            ap_changes: parts.collect(),
        })
    }
}

pub(super) fn pick<T>(choices: &[T], place: u32) -> Option<&T> {
    choices.get(usize::try_from(place).ok()?)
}

/// Descriptions leave out the first byte of IDs, which says what they're for.
/// ACE does this in `WritePackedDwordOfKnownType`.
pub(crate) fn without_type(id: u32) -> DataId {
    DataId(id & 0x00FF_FFFF)
}

/// The description of someone who looks just like their setup.
pub(crate) fn plain_description() -> ObjDesc {
    ObjDesc {
        version: OBJECT_DESCRIPTION,
        palette_count: 0,
        texture_count: 0,
        model_count: 0,
        palette: None,
        subpalettes: Vec::new(),
        tm_changes: Vec::new(),
        ap_changes: Vec::new(),
    }
}

impl From<&dat::ObjDesc> for Changes {
    /// The palettes are left out: in retail's file, there are none.
    fn from(description: &dat::ObjDesc) -> Self {
        let textures = description.texture_changes.iter();
        let parts = description.anim_part_changes.iter();
        Self {
            textures: textures
                .map(|change| (change.part_index, change.old_texture, change.new_texture))
                .collect(),
            parts: parts.map(|part| (part.part_index, part.part_id)).collect(),
        }
    }
}

/// The tables for every heritage and gender, from the file for character
/// creation, and how the `items` look that players can wear: all those with these IDs.
/// `palette_set` and `clothing` read one by its ID.
pub fn from_data_file(
    looks: &CharGenLooks,
    items: &BTreeSet<u32>,
    mut palette_set: impl FnMut(u32) -> Result<PaletteSet, String>,
    mut clothing: impl FnMut(u32) -> Result<ClothingTable, String>,
) -> Result<Tables, String> {
    let mut tables = Tables::default();
    for (heritage, group) in &looks.heritage_groups {
        for (gender, sex) in &group.genders {
            let gender = u32::try_from(*gender)
                .map_err(|_| format!("{} has a gender {gender}", group.name))?;
            let mut table = LookTable::from_data_file(sex, &mut palette_set)
                .map_err(|err| format!("{} {}: {err}", group.name, sex.name))?;
            if !has_clothes(*heritage) {
                for clothes in [
                    &mut table.hat_classes,
                    &mut table.shirt_classes,
                    &mut table.trousers_classes,
                    &mut table.shoes_classes,
                ] {
                    clothes.clear();
                }
            }
            tables.looks.insert((*heritage, gender), table);
        }
    }
    // Something else than retail's file, if any of these is missing
    let expected: BTreeSet<_> = (1..=13).flat_map(|h| [(h, 1), (h, 2)]).collect();
    if tables.looks.keys().copied().collect::<BTreeSet<_>>() != expected {
        return Err("it doesn't have the heritages that it should".into());
    }
    for id in items.iter().copied() {
        let clothes = Clothing::from_data_file(&clothing(id)?, &mut palette_set)
            .map_err(|err| format!("the clothing 0x{id:08X}: {err}"))?;
        tables.clothing.insert(id, clothes);
    }
    Ok(tables)
}

/// These get no clothes, though the file has some for them. For Gear Knights,
/// ACE's `PlayerFactory.Create` refers to packet captures.
fn has_clothes(heritage: u32) -> bool {
    heritage != HeritageGroup::Gearknight as u32 && !is_olthoi(heritage)
}

fn is_olthoi(heritage: u32) -> bool {
    [HeritageGroup::Olthoi, HeritageGroup::OlthoiAcid]
        .map(|group| group as u32)
        .contains(&heritage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::dat::{EyeStripCG, FaceStripCG, HairStyleCG, HeritageGroupLooks};

    fn description(texture: u32, part: Option<u32>) -> dat::ObjDesc {
        dat::ObjDesc {
            texture_changes: vec![dat::TextureMapChange {
                part_index: 16,
                old_texture: 0x0500_0001,
                new_texture: texture,
            }],
            anim_part_changes: part
                .map(|part_id| dat::AnimationPartChange {
                    part_index: 16,
                    part_id,
                })
                .into_iter()
                .collect(),
            ..Default::default()
        }
    }

    fn sex() -> SexCG {
        let mut sex = SexCG::default();
        sex.base_palette = 0x0400_007E;
        sex.base_obj_desc = description(0x0500_0008, Some(0x0100_0009));
        sex.skin_palette_set = 0x0F00_0001;
        sex.hair_colors = vec![0x0F00_0002, 0x0F00_0003];
        sex.eye_colors = vec![0x0400_0009];
        sex.hair_styles = vec![HairStyleCG {
            bald: true,
            alternate_setup: Some(0x0200_0005),
            obj_desc: description(0x0500_0002, Some(0x0100_0003)),
            ..Default::default()
        }];
        sex.eye_strips = vec![EyeStripCG {
            obj_desc: description(0x0500_0004, None),
            obj_desc_bald: description(0x0500_0005, None),
            ..Default::default()
        }];
        sex.nose_strips = vec![FaceStripCG {
            obj_desc: description(0x0500_0006, None),
            ..Default::default()
        }];
        sex.mouth_strips = vec![FaceStripCG {
            obj_desc: description(0x0500_0007, None),
            ..Default::default()
        }];
        let gear = |weenie_default| GearCG {
            weenie_default,
            ..Default::default()
        };
        sex.headgear = vec![gear(1)];
        sex.shirts = vec![gear(2), gear(3)];
        sex.pants = vec![gear(4)];
        sex.footwear = vec![gear(5)];
        sex.clothing_colors = vec![2, 93];
        sex
    }

    fn everyone() -> CharGenLooks {
        let mut looks = CharGenLooks::default();
        for heritage in 1..=13 {
            let mut group = HeritageGroupLooks::default();
            group.genders = [(1, sex()), (2, sex())].into();
            looks.heritage_groups.insert(heritage, group);
        }
        looks
    }

    /// Two palettes that differ by set.
    fn palette_set(id: u32) -> Result<PaletteSet, String> {
        let first = 0x0400_0000 | ((id & 0xFF) << 8);
        Ok(PaletteSet {
            palettes: vec![first, first + 1],
        })
    }

    fn items() -> BTreeSet<u32> {
        [0x1000_0001, 0x1000_0006].into()
    }

    fn clothing(_: u32) -> Result<ClothingTable, String> {
        Ok(ClothingTable::default())
    }

    #[test]
    fn tables_have_what_the_data_file_does() {
        let Tables { looks, clothing } =
            from_data_file(&everyone(), &items(), palette_set, clothing).unwrap();
        assert_eq!(looks.len(), 26);
        assert!(clothing.into_keys().eq(items()));
        let texture = |new| Changes {
            textures: vec![(16, 0x0500_0001, new)],
            parts: Vec::new(),
        };
        let expected = LookTable {
            base_palette: 0x0400_007E,
            body: Changes {
                parts: vec![(16, 0x0100_0009)],
                ..texture(0x0500_0008)
            },
            skins: vec![0x0400_0100, 0x0400_0101],
            hair_colors: vec![
                vec![0x0400_0200, 0x0400_0201],
                vec![0x0400_0300, 0x0400_0301],
            ],
            eye_colors: vec![0x0400_0009],
            hair_styles: vec![HairStyle {
                bald: true,
                setup_id: Some(0x0200_0005),
                changes: Changes {
                    parts: vec![(16, 0x0100_0003)],
                    ..texture(0x0500_0002)
                },
            }],
            eyes: vec![Eyes {
                changes: texture(0x0500_0004),
                changes_if_bald: texture(0x0500_0005),
            }],
            noses: vec![texture(0x0500_0006)],
            mouths: vec![texture(0x0500_0007)],
            hat_classes: vec![1],
            shirt_classes: vec![2, 3],
            trousers_classes: vec![4],
            shoes_classes: vec![5],
            clothing_colors: vec![2, 93],
        };
        assert_eq!(looks[&(11, 2)], expected);
        for heritage in [6, 12, 13] {
            let table = &looks[&(heritage, 1)];
            let clothes = [
                &table.hat_classes,
                &table.shirt_classes,
                &table.trousers_classes,
                &table.shoes_classes,
            ];
            assert!(
                clothes.iter().all(|clothes| clothes.is_empty()),
                "{heritage}"
            );
        }
    }

    #[test]
    fn a_file_that_lacks_something_is_refused() {
        let mut looks = everyone();
        looks.heritage_groups.remove(&4);
        assert!(from_data_file(&looks, &items(), palette_set, clothing).is_err());
        let missing = |id| match id {
            0x0F00_0003 => Err("there's no palette set".to_string()),
            _ => palette_set(id),
        };
        assert!(from_data_file(&everyone(), &items(), missing, clothing).is_err());
        let missing = |_| Err("there's no clothing".to_string());
        assert!(from_data_file(&everyone(), &items(), palette_set, missing).is_err());
    }

    #[test]
    fn later_changes_replace_earlier_ones_of_the_same_thing() {
        let mut description = Description::default();
        description.change(&Changes {
            textures: vec![(1, 10, 11), (1, 20, 21), (2, 10, 12)],
            parts: vec![(1, 100), (2, 200)],
        });
        description.change(&Changes {
            textures: vec![(1, 10, 13)],
            parts: vec![(1, 101)],
        });
        let expected = Changes {
            textures: vec![(1, 20, 21), (2, 10, 12), (1, 10, 13)],
            parts: vec![(2, 200), (1, 101)],
        };
        assert_eq!(description.changes, expected);

        description.dye(1, (0, 8));
        description.dye(2, (0, 9));
        description.dye(3, (0, 8));
        assert_eq!(description.palettes, [(2, (0, 9)), (3, (0, 8))]);
    }

    #[test]
    fn a_look_with_too_many_changes_isnt_shown() {
        let describe = |textures: std::ops::Range<u32>| {
            let mut description = Description::default();
            description.change(&Changes {
                textures: textures.map(|old| (0, old, 0)).collect(),
                parts: Vec::new(),
            });
            description.with_palette(0)
        };
        assert!(describe(0..255).is_some());
        assert_eq!(describe(0..256), None);
    }
}
