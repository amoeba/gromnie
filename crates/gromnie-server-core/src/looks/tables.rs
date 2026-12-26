//! What players can choose from for their looks, and what a choice looks like.
//!
//! The tables come from the operator's own `client_portal.dat`, whose contents
//! aren't part of this project. Without them, nobody's choices are shown.

use std::collections::{BTreeMap, BTreeSet};

use asheron_rs::dat::{self, CharGenLooks, PaletteSet, SexCG};
use asheron_rs::types::{AnimPartChange, DataId, ObjDesc, Subpalette, TextureMapChange};
use serde::{Deserialize, Serialize};

use super::Looks;

/// The tables, by heritage and gender.
pub type LookTables = BTreeMap<(u32, u32), LookTable>;

/// The first byte of every object description.
pub(crate) const OBJECT_DESCRIPTION: u8 = 0x11;

// Which groups of 8 colors these have in the palette, as offset and length. The
// client's own creation screen uses these numbers, and so does ACE's
// `WorldObject.AddBaseModelData`.
const SKIN_COLORS: (u8, u8) = (0, 24);
const HAIR_COLORS: (u8, u8) = (24, 8);
const EYE_COLORS: (u8, u8) = (32, 8);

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
        })
    }

    /// What `looks` looks like, or `None` if nobody can choose that.
    ///
    /// This does what the client does on its creation screen
    /// (`ACCharGenData::GenerateBaseAppearanceData`).
    pub(crate) fn look(&self, looks: &Looks) -> Option<Look> {
        let hair = pick(&self.hair_styles, looks.hair_style)?;
        let eyes = pick(&self.eyes, looks.eyes)?;
        let eyes = match hair.bald {
            true => &eyes.changes_if_bald,
            false => &eyes.changes,
        };
        let nose = pick(&self.noses, looks.nose)?;
        let mouth = pick(&self.mouths, looks.mouth)?;
        let hue = |palettes: &Vec<u32>, hue: Option<super::Hue>| {
            let palettes = palettes.clone();
            PaletteSet { palettes }.palette_for_hue(hue?.get())
        };
        let palettes = [
            (hue(&self.skins, looks.skin_hue)?, SKIN_COLORS),
            (
                hue(pick(&self.hair_colors, looks.hair_color)?, looks.hair_hue)?,
                HAIR_COLORS,
            ),
            (*pick(&self.eye_colors, looks.eye_color)?, EYE_COLORS),
        ];
        Some(Look {
            setup_id: hair.setup_id,
            description: describe(
                self.base_palette,
                &palettes,
                merge(&[&self.body, &hair.changes, eyes, nose, mouth]),
            )?,
        })
    }
}

fn pick<T>(choices: &[T], place: u32) -> Option<&T> {
    choices.get(usize::try_from(place).ok()?)
}

/// Later changes replace earlier ones of the same thing, as in the client's
/// `ObjDesc`.
fn merge(changes: &[&Changes]) -> Changes {
    let mut merged = Changes::default();
    for changes in changes {
        for change in &changes.parts {
            merged.parts.retain(|(part, _)| *part != change.0);
            merged.parts.push(*change);
        }
        for change in &changes.textures {
            let is_same = |(part, old, _): &_| (*part, *old) == (change.0, change.1);
            merged.textures.retain(|other| !is_same(other));
            merged.textures.push(*change);
        }
    }
    merged
}

/// `None` if there are more changes than fit in a message.
fn describe(base_palette: u32, palettes: &[(u32, (u8, u8))], changes: Changes) -> Option<ObjDesc> {
    let subpalettes = palettes.iter().map(|(id, (offset, length))| Subpalette {
        palette: without_type(*id),
        offset: *offset,
        num_colors: *length,
    });
    let subpalettes: Vec<_> = subpalettes.collect();
    let textures = changes.textures.iter();
    let textures = textures.map(|(part, old, new)| TextureMapChange {
        part_index: *part,
        old_tex_id: without_type(*old),
        new_tex_id: without_type(*new),
    });
    let textures: Vec<_> = textures.collect();
    let parts = changes.parts.iter();
    let parts = parts.map(|(part, model)| AnimPartChange {
        part_index: *part,
        part_id: without_type(*model),
    });
    let parts: Vec<_> = parts.collect();
    Some(ObjDesc {
        version: OBJECT_DESCRIPTION,
        palette_count: subpalettes.len().try_into().ok()?,
        texture_count: textures.len().try_into().ok()?,
        model_count: parts.len().try_into().ok()?,
        palette: Some(without_type(base_palette)),
        subpalettes,
        tm_changes: textures,
        ap_changes: parts,
    })
}

/// Descriptions leave out the first byte of IDs, which says what they're for.
/// ACE does this in `WritePackedDwordOfKnownType`.
fn without_type(id: u32) -> DataId {
    DataId(id & 0x00FF_FFFF)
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
/// creation. `palette_set` reads one by its ID.
pub fn from_data_file(
    looks: &CharGenLooks,
    mut palette_set: impl FnMut(u32) -> Result<PaletteSet, String>,
) -> Result<LookTables, String> {
    let mut tables = LookTables::new();
    for (heritage, group) in &looks.heritage_groups {
        for (gender, sex) in &group.genders {
            let gender = u32::try_from(*gender)
                .map_err(|_| format!("{} has a gender {gender}", group.name))?;
            let table = LookTable::from_data_file(sex, &mut palette_set)
                .map_err(|err| format!("{} {}: {err}", group.name, sex.name))?;
            tables.insert((*heritage, gender), table);
        }
    }
    // Something else than retail's file, if any of these is missing
    let expected: BTreeSet<_> = (1..=13).flat_map(|h| [(h, 1), (h, 2)]).collect();
    if tables.keys().copied().collect::<BTreeSet<_>>() != expected {
        return Err("it doesn't have the heritages that it should".into());
    }
    Ok(tables)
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
        sex
    }

    #[test]
    fn later_changes_replace_earlier_ones_of_the_same_thing() {
        let changes = |parts: &[_], textures: &[_]| Changes {
            parts: parts.to_vec(),
            textures: textures.to_vec(),
        };
        let first = changes(
            &[(16, 1), (9, 2)],
            &[(16, 10, 11), (16, 20, 21), (9, 10, 12)],
        );
        let second = changes(&[(16, 3)], &[(16, 10, 13)]);
        let merged = merge(&[&first, &second]);
        assert_eq!(merged.parts, [(9, 2), (16, 3)]);
        let textures = [(16, 20, 21), (9, 10, 12), (16, 10, 13)];
        assert_eq!(merged.textures, textures);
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

    #[test]
    fn tables_have_what_the_data_file_does() {
        let tables = from_data_file(&everyone(), palette_set).unwrap();
        assert_eq!(tables.len(), 26);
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
        };
        assert_eq!(tables[&(13, 2)], expected);
    }

    #[test]
    fn a_file_without_all_heritages_or_palettes_is_refused() {
        let mut looks = everyone();
        looks.heritage_groups.remove(&4);
        assert!(from_data_file(&looks, palette_set).is_err());
        let missing = |id| match id {
            0x0F00_0003 => Err("there's no palette set".to_string()),
            _ => palette_set(id),
        };
        assert!(from_data_file(&everyone(), missing).is_err());
    }

    #[test]
    fn a_look_with_too_many_changes_isnt_shown() {
        let changes = |count| Changes {
            textures: (0..count).map(|old| (0, old, 0)).collect(),
            parts: Vec::new(),
        };
        assert!(describe(0, &[], changes(255)).is_some());
        assert_eq!(describe(0, &[], changes(256)), None);
    }
}
