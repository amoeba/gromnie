//! What NPCs look like: what's different from their setup, such as a face and clothes.
//!
//! It's in the world database, by the class of the NPC: `npc_palettes` has the colors,
//! `npc_textures` the textures, and `npc_parts` the parts of the body. NPCs without any
//! rows are bare. Those that aren't like a player's character have their body in
//! `npc_bodies`. The IDs are without the first byte, which says what they're for.

use asheron_rs::enums::{CreatureType, Gender, HeritageGroup};
use asheron_rs::types::{AnimPartChange, ObjDesc, Subpalette, TextureMapChange};
use serde::Deserialize;
use std::f64::consts::FRAC_1_SQRT_2;

use crate::appearance::body_for;
use crate::looks::tables::{plain_description, without_type};
use crate::npcs::{ANY, CLASS, Column, NpcRecord, table, table_name};

/// The palette that the others change, for NPCs without a body of their own. The scriveners
/// in the captures have it.
const BASE_PALETTE: u32 = 0x007E;
/// How many of each there can be. Clients are told the number in one byte.
const MAX_CHANGES: usize = 255;
/// The biggest that an NPC can be, compared to its setup.
const MAX_SCALE: i32 = 10;
/// The part of the body with the face, for characters.
const HEAD: u8 = 16;

/// Colors that replace others, as they're stored: a row of `npc_palettes`. Both numbers
/// count in steps of 8 colors.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PaletteRecord {
    /// The first color that's replaced.
    pub start: u8,
    pub colors: u8,
    pub palette: u32,
}

/// A texture that replaces another, as it's stored: a row of `npc_textures`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TextureRecord {
    /// The part of the body that it's on.
    pub part: u8,
    pub old: u32,
    pub new: u32,
}

/// A part of the body that's replaced, as it's stored: a row of `npc_parts`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PartRecord {
    pub part: u8,
    pub model: u32,
}

/// The body of an NPC that no player's character can have, as it's stored: a row of
/// `npc_bodies`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct BodyRecord {
    /// `CreatureType`, or 0 for a statue. Examining one shows no level and no health.
    pub kind: u32,
    pub icon: u32,
    /// These three do have their first byte.
    pub setup: u32,
    pub motions: u32,
    pub sounds: u32,
    /// How big it is, compared to its setup.
    pub scale: f32,
    /// The palette of the setup, which the others change.
    pub palette: u32,
    /// How much of what's behind it can be seen: 0 for nothing, and 1 if it's invisible.
    pub translucency: f32,
}

/// All of that for one class, each in the order of the first columns.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct LooksRecord {
    pub palettes: Vec<PaletteRecord>,
    pub textures: Vec<TextureRecord>,
    pub parts: Vec<PartRecord>,
    /// `None` for one that depends on its heritage and gender.
    pub body: Option<BodyRecord>,
}

impl LooksRecord {
    /// Whether clients can be told about it.
    pub(crate) fn fits(&self) -> bool {
        let counts = [self.palettes.len(), self.textures.len(), self.parts.len()];
        let is_body = |body: &BodyRecord| {
            (body.kind == 0 || CreatureType::try_from(body.kind).is_ok())
                && (0.0..=1.0).contains(&body.translucency)
                && body.scale > 0.0
                && body.scale <= MAX_SCALE as f32
        };
        counts.iter().all(|count| *count <= MAX_CHANGES) && self.body.as_ref().is_none_or(is_body)
    }

    pub(crate) fn description(&self) -> ObjDesc {
        let palettes = self.palettes.iter().map(|record| Subpalette {
            palette: without_type(record.palette),
            offset: record.start,
            num_colors: record.colors,
        });
        let textures = self.textures.iter().map(|record| TextureMapChange {
            part_index: record.part,
            old_tex_id: without_type(record.old),
            new_tex_id: without_type(record.new),
        });
        let parts = self.parts.iter().map(|record| AnimPartChange {
            part_index: record.part,
            part_id: without_type(record.model),
        });
        let base = self.body.as_ref().map_or(BASE_PALETTE, |body| body.palette);
        ObjDesc {
            // See `fits`.
            palette_count: palettes.len() as u8,
            texture_count: textures.len() as u8,
            model_count: parts.len() as u8,
            palette: (!self.palettes.is_empty()).then(|| without_type(base)),
            subpalettes: palettes.collect(),
            tm_changes: textures.collect(),
            ap_changes: parts.collect(),
            ..plain_description()
        }
    }
}

fn looks(
    palettes: &[(u8, u8, u32)],
    textures: &[(u8, u32, u32)],
    parts: &[(u8, u32)],
) -> LooksRecord {
    let palettes = palettes
        .iter()
        .map(|&(start, colors, palette)| PaletteRecord {
            start,
            colors,
            palette,
        });
    let textures = textures
        .iter()
        .map(|&(part, old, new)| TextureRecord { part, old, new });
    let parts = parts
        .iter()
        .map(|&(part, model)| PartRecord { part, model });
    LooksRecord {
        palettes: palettes.collect(),
        textures: textures.collect(),
        parts: parts.collect(),
        body: None,
    }
}

// TODO: These are temporary, like the NPCs that have them. They're the same all 1,400
// times that each of them appeared in the retail captures from January 2017.

/// Jeeves, who isn't in the captures. ACE World says that he wears a Faran War Master Robe in color
/// 14, and this is what the client's clothing file has for that. His face is that of the setup.
pub(crate) fn jeeves() -> LooksRecord {
    looks(
        &[
            (40, 40, 0x0F2B),
            (80, 12, 0x05F3),
            (96, 12, 0x068B),
            (116, 12, 0x05F3),
        ],
        &[
            (0, 0x1878, 0x1878),
            (0, 0x1879, 0x1879),
            (1, 0x1880, 0x1880),
            (2, 0x187F, 0x187F),
            (5, 0x1880, 0x1880),
            (6, 0x187F, 0x187F),
            (9, 0x03D4, 0x187D),
            (9, 0x03D5, 0x187C),
            (10, 0x187B, 0x187B),
            (11, 0x187A, 0x187A),
            (13, 0x187B, 0x187B),
            (14, 0x187A, 0x187A),
        ],
        &[
            (0, 0x1A16),
            (1, 0x1A0D),
            (2, 0x1A06),
            (3, 0x01EC),
            (4, 0x01EC),
            (5, 0x1A11),
            (6, 0x1A09),
            (7, 0x01EC),
            (8, 0x01EC),
            (9, 0x120D),
            (10, 0x19F7),
            (11, 0x19ED),
            (13, 0x19FF),
            (14, 0x19EF),
        ],
    )
}

/// The Apprentice Scrivener of Item and War Magic.
pub(crate) fn item_and_war() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B2),
            (24, 8, 0x2015),
            (32, 8, 0x02BF),
            (40, 24, 0x05C1),
            (64, 8, 0x05EC),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05BD),
            (216, 24, 0x05BE),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x0F5A),
            (9, 0x03D5, 0x0F59),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1154),
            (16, 0x025C, 0x11CD),
            (16, 0x02F5, 0x1163),
        ],
        &[
            (0, 0x120B),
            (1, 0x004F),
            (2, 0x122A),
            (3, 0x1211),
            (4, 0x120E),
            (5, 0x0053),
            (6, 0x1228),
            (7, 0x1210),
            (8, 0x120F),
            (9, 0x0054),
            (10, 0x0055),
            (11, 0x0056),
            (12, 0x0058),
            (13, 0x0057),
            (14, 0x0059),
            (15, 0x005B),
            (16, 0x47F8),
        ],
    )
}

/// The one of Life Magic.
pub(crate) fn life() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B0),
            (24, 8, 0x200D),
            (32, 8, 0x04AF),
            (40, 24, 0x05D4),
            (64, 8, 0x05DC),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05E7),
            (216, 24, 0x05D8),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x0F5A),
            (9, 0x03D5, 0x0F59),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1154),
            (16, 0x025C, 0x1190),
            (16, 0x02F5, 0x117B),
        ],
        &[
            (0, 0x120B),
            (1, 0x004F),
            (2, 0x122A),
            (3, 0x1211),
            (4, 0x120E),
            (5, 0x0053),
            (6, 0x1228),
            (7, 0x1210),
            (8, 0x120F),
            (9, 0x0054),
            (10, 0x0055),
            (11, 0x0056),
            (12, 0x0058),
            (13, 0x0057),
            (14, 0x0059),
            (15, 0x005B),
            (16, 0x4802),
        ],
    )
}

/// The one of Creature Magic.
pub(crate) fn creature() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B4),
            (24, 8, 0x1FC5),
            (32, 8, 0x02BF),
            (40, 24, 0x05D4),
            (64, 8, 0x05E4),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05E7),
            (216, 24, 0x05F4),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D6, 0x0F5A),
            (9, 0x03DE, 0x0F59),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1064),
            (16, 0x025C, 0x1096),
            (16, 0x02F5, 0x1076),
        ],
        &[
            (0, 0x1233),
            (1, 0x04BE),
            (2, 0x1254),
            (3, 0x1211),
            (4, 0x187D),
            (5, 0x04C6),
            (6, 0x1255),
            (7, 0x1210),
            (8, 0x187F),
            (9, 0x04B9),
            (10, 0x04BF),
            (11, 0x04BD),
            (12, 0x04B7),
            (13, 0x04C2),
            (14, 0x04B8),
            (15, 0x04C3),
            (16, 0x4807),
        ],
    )
}

/// The Journeyman Scrivener of Item Magic.
pub(crate) fn journeyman_of_item() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x049F),
            (24, 8, 0x1FC8),
            (32, 8, 0x04AE),
            (40, 24, 0x05D4),
            (64, 8, 0x05EC),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05E7),
            (216, 24, 0x05BE),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D6, 0x0F5A),
            (9, 0x03DE, 0x0F59),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1063),
            (16, 0x025C, 0x1094),
            (16, 0x02F5, 0x1087),
        ],
        &[
            (0, 0x1233),
            (1, 0x04BE),
            (2, 0x1254),
            (3, 0x1211),
            (4, 0x187D),
            (5, 0x04C6),
            (6, 0x1255),
            (7, 0x1210),
            (8, 0x187F),
            (9, 0x04B9),
            (10, 0x04BF),
            (11, 0x04BD),
            (12, 0x04B7),
            (13, 0x04C2),
            (14, 0x04B8),
            (15, 0x04C3),
            (16, 0x480E),
        ],
    )
}

/// The Scrivener of Item Magic.
pub(crate) fn scrivener_of_item() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x049D),
            (24, 8, 0x1FDA),
            (32, 8, 0x04AF),
            (40, 24, 0x05D4),
            (64, 8, 0x05EC),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05E7),
            (216, 24, 0x05BE),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x0F5A),
            (9, 0x03D5, 0x0F59),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x114E),
            (16, 0x025C, 0x1186),
            (16, 0x02F5, 0x1158),
        ],
        &[
            (0, 0x120B),
            (1, 0x004F),
            (2, 0x122A),
            (3, 0x1211),
            (4, 0x120E),
            (5, 0x0053),
            (6, 0x1228),
            (7, 0x1210),
            (8, 0x120F),
            (9, 0x0054),
            (10, 0x0055),
            (11, 0x0056),
            (12, 0x0058),
            (13, 0x0057),
            (14, 0x0059),
            (15, 0x005B),
            (16, 0x481B),
        ],
    )
}

const BYTE: Column = Column::Number(0, 0xFF);
const ID: Column = Column::Number(0, 0xFF_FFFF);

/// Someone with the clothes of `other`, but in other colors, and with another face and head. In
/// the captures, that's all that the scriveners differ in, apart from their gender.
fn dressed_like(
    mut other: LooksRecord,
    palettes: [u32; 9],
    face: [u32; 4],
    head: u32,
) -> LooksRecord {
    for (it, palette) in other.palettes.iter_mut().zip(palettes) {
        it.palette = palette;
    }
    let on_face = other.textures.iter_mut().filter(|it| it.part == HEAD);
    for (it, new) in on_face.zip(face) {
        it.new = new;
    }
    let heads = other.parts.iter_mut().filter(|it| it.part == HEAD);
    heads.for_each(|it| it.model = head);
    other
}

/// The second Apprentice Scrivener of Item and War Magic.
pub(crate) fn apprentice_of_item_and_war() -> LooksRecord {
    dressed_like(
        creature(),
        [
            0x02B8, 0x1FB5, 0x04B1, 0x05C1, 0x05EC, 0x068C, 0x044C, 0x05BD, 0x05BE,
        ],
        [0x11FD, 0x104F, 0x10AE, 0x108B],
        0x4807,
    )
}

/// The second Apprentice Scrivener of Life Magic.
pub(crate) fn apprentice_of_life() -> LooksRecord {
    dressed_like(
        creature(),
        [
            0x049D, 0x1FDF, 0x02BD, 0x05D4, 0x05DC, 0x068C, 0x044C, 0x05E7, 0x05D8,
        ],
        [0x11FD, 0x1058, 0x1090, 0x1074],
        0x481B,
    )
}

/// The second Apprentice Scrivener of Creature Magic.
pub(crate) fn apprentice_of_creature() -> LooksRecord {
    dressed_like(
        life(),
        [
            0x04A0, 0x1FDF, 0x04AE, 0x05D4, 0x05E4, 0x068C, 0x044C, 0x05E7, 0x05F4,
        ],
        [0x11FD, 0x111A, 0x118C, 0x1162],
        0x4802,
    )
}

/// The Journeyman Scrivener of War Magic.
pub(crate) fn journeyman_of_war() -> LooksRecord {
    dressed_like(
        life(),
        [
            0x02B3, 0x1FC3, 0x02BF, 0x05D4, 0x05C5, 0x068C, 0x044C, 0x05E7, 0x05C1,
        ],
        [0x11FD, 0x112B, 0x11BA, 0x1155],
        0x4806,
    )
}

/// The Journeyman Scrivener of Life Magic.
pub(crate) fn journeyman_of_life() -> LooksRecord {
    dressed_like(
        creature(),
        [
            0x02B3, 0x1FDF, 0x04AE, 0x05D4, 0x05DC, 0x068C, 0x044C, 0x05E7, 0x05D8,
        ],
        [0x11FD, 0x106C, 0x10AF, 0x1087],
        0x47F8,
    )
}

/// The Journeyman Scrivener of Creature Magic.
pub(crate) fn journeyman_of_creature() -> LooksRecord {
    dressed_like(
        creature(),
        [
            0x02AF, 0x1FC6, 0x04AE, 0x05D4, 0x05E4, 0x068C, 0x044C, 0x05E7, 0x05F4,
        ],
        [0x11FD, 0x1067, 0x10A8, 0x1074],
        0x47FF,
    )
}

/// The Scrivener of War Magic.
pub(crate) fn scrivener_of_war() -> LooksRecord {
    dressed_like(
        creature(),
        [
            0x02B6, 0x2011, 0x02BC, 0x05D4, 0x05C5, 0x068C, 0x044C, 0x05E7, 0x05C1,
        ],
        [0x11FD, 0x1054, 0x10B2, 0x1083],
        0x47F9,
    )
}

/// The Scrivener of Life Magic.
pub(crate) fn scrivener_of_life() -> LooksRecord {
    dressed_like(
        life(),
        [
            0x02B7, 0x1FE4, 0x02BE, 0x05D4, 0x05DC, 0x068C, 0x044C, 0x05E7, 0x05D8,
        ],
        [0x10B7, 0x1121, 0x11B6, 0x1182],
        0x47F6,
    )
}

/// The Scrivener of Creature Magic.
pub(crate) fn scrivener_of_creature() -> LooksRecord {
    dressed_like(
        creature(),
        [
            0x02B0, 0x1FE3, 0x02BF, 0x05D4, 0x05E4, 0x068C, 0x044C, 0x05E7, 0x05F4,
        ],
        [0x11FD, 0x1063, 0x10AC, 0x1072],
        0x480E,
    )
}

/// The tables with their columns, apart from `temporary`, and how many of these are the key.
const PALETTES: (&str, &[(&str, Column)], usize) = (
    "npc_palettes",
    &[
        ("class", CLASS),
        ("start", BYTE),
        ("colors", BYTE),
        ("palette", ID),
    ],
    2,
);
const TEXTURES: (&str, &[(&str, Column)], usize) = (
    "npc_textures",
    &[("class", CLASS), ("part", BYTE), ("old", ID), ("new", ID)],
    3,
);
const PARTS: (&str, &[(&str, Column)], usize) = (
    "npc_parts",
    &[("class", CLASS), ("part", BYTE), ("model", ID)],
    2,
);

const BODIES: (&str, &[(&str, Column)], usize) = (
    "npc_bodies",
    &[
        ("class", CLASS),
        ("kind", ID),
        ("icon", ID),
        ("setup", ANY),
        ("motions", ANY),
        ("sounds", ANY),
        ("scale", Column::Real(0, MAX_SCALE)),
        ("palette", ID),
        ("translucency", Column::Real(0, 1)),
    ],
    1,
);

/// The tables, with the looks of these NPCs as temporary rows.
pub(crate) fn schema(prefix: Option<&str>, npcs: &[NpcRecord]) -> String {
    let all = |rows: fn(&NpcRecord) -> Vec<String>| npcs.iter().flat_map(rows).collect::<Vec<_>>();
    let palettes = all(|npc| {
        let row = |it: &PaletteRecord| {
            let PaletteRecord {
                start,
                colors,
                palette,
            } = it;
            format!("{}, {start}, {colors}, {palette}", npc.class)
        };
        npc.looks.palettes.iter().map(row).collect()
    });
    let textures = all(|npc| {
        let row = |it: &TextureRecord| {
            let TextureRecord { part, old, new } = it;
            format!("{}, {part}, {old}, {new}", npc.class)
        };
        npc.looks.textures.iter().map(row).collect()
    });
    let parts = all(|npc| {
        let row = |it: &PartRecord| format!("{}, {}, {}", npc.class, it.part, it.model);
        npc.looks.parts.iter().map(row).collect()
    });
    let bodies = all(|npc| {
        let row = |it: &BodyRecord| {
            let BodyRecord {
                kind,
                icon,
                setup,
                motions,
                sounds,
                scale,
                palette,
                translucency,
            } = it;
            format!(
                "{}, {kind}, {icon}, {setup}, {motions}, {sounds}, {scale:?}, {palette}, {translucency:?}",
                npc.class
            )
        };
        npc.looks.body.iter().map(row).collect()
    });
    let tables = [
        (PALETTES, palettes),
        (TEXTURES, textures),
        (PARTS, parts),
        (BODIES, bodies),
    ];
    let tables = tables.map(|((name, columns, keys), rows)| {
        table(&table_name(prefix, name), columns, keys, &rows)
    });
    tables.join(" ")
}

/// An expression: the `LooksRecord` of the class that `class` is, as JSON.
pub(crate) fn select(prefix: Option<&str>, class: &str) -> String {
    let fields = |columns: &[(&str, Column)]| {
        let fields = columns[1..].iter();
        let fields = fields.map(|(name, _)| format!("'{name}', {name}"));
        fields.collect::<Vec<_>>().join(", ")
    };
    let [palettes, textures, parts] = [PALETTES, TEXTURES, PARTS].map(|(name, columns, keys)| {
        let fields = fields(columns);
        let order: Vec<&str> = columns[1..keys].iter().map(|(name, _)| *name).collect();
        let order = order.join(", ");
        let table = table_name(prefix, name);
        format!(
            "json((SELECT json_group_array(json_object({fields})) FROM (SELECT * FROM {table} WHERE class = {class} ORDER BY {order})))"
        )
    });
    let (name, columns, _) = BODIES;
    let body = format!(
        "json((SELECT json_object({}) FROM {} WHERE class = {class}))",
        fields(columns),
        table_name(prefix, name)
    );
    format!(
        "json_object('palettes', {palettes}, 'textures', {textures}, 'parts', {parts}, 'body', {body})"
    )
}

/// The setup of Aun Akuarea.
const AUN: u32 = 0x0200_0A7D;

/// How far a body with this setup reaches from its center, in meters, before it's scaled: the
/// radius of the setup in `client_portal.dat`. `None` for those that aren't here yet.
///
/// TODO: a vendor needs this, or its shop doesn't open for some: see `world::errands`.
pub(crate) fn setup_width(setup: u32) -> Option<f64> {
    match setup {
        AUN => Some(0.650_538),
        EMPYREAN => Some(0.589_727),
        NATURALIST => Some(FRAC_1_SQRT_2),
        NECROMANCER => Some(0.678_823),
        PRIMALIST => Some(0.449_72),
        UMBRAEN => Some(body_for(HeritageGroup::Shadowbound as u32, Gender::Male as u32).width()),
        _ => None,
    }
}

/// Asenala's setup.
const EMPYREAN: u32 = 0x0200_1A10;

/// The setups of the three statues in Arwic.
const NATURALIST: u32 = 0x0200_1121;
const NECROMANCER: u32 = 0x0200_1A96;
const PRIMALIST: u32 = 0x0200_04AB;

/// The setup of a male Umbraen.
const UMBRAEN: u32 = 0x0200_196F;

/// The Scrivener of Void Magic, with the body of a male Umbraen, but other motions than players.
pub(crate) fn scrivener_of_void() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: CreatureType::Shadow as u32,
            icon: 0x1036,
            setup: UMBRAEN,
            motions: 0x0900_0001,
            sounds: 0x2000_0001,
            scale: 1.0,
            palette: BASE_PALETTE,
            translucency: 0.0,
        }),
        ..scrivener_of_voids_clothes()
    }
}

fn scrivener_of_voids_clothes() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x1F30),
            (24, 8, 0x1FE3),
            (32, 8, 0x1F3A),
            (40, 24, 0x05BE),
            (64, 8, 0x05C4),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05E7),
            (216, 24, 0x1124),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (9, 0x03D4, 0x0F5A),
            (9, 0x03D5, 0x0F59),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1152),
            (16, 0x025C, 0x11D6),
            (16, 0x02F5, 0x1175),
        ],
        &[
            (0, 0x120B),
            (1, 0x01EC),
            (2, 0x01EC),
            (3, 0x01EC),
            (4, 0x01EC),
            (5, 0x01EC),
            (6, 0x01EC),
            (7, 0x01EC),
            (8, 0x01EC),
            (9, 0x0054),
            (10, 0x0055),
            (11, 0x0056),
            (12, 0x0058),
            (13, 0x0057),
            (14, 0x0059),
            (15, 0x005B),
            (16, 0x4802),
        ],
    )
}

/// Aun Akuarea, a Tumerok: 17 times in the captures.
pub(crate) fn aun_akuarea() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: CreatureType::AunTumerok as u32,
            icon: 0x210C,
            setup: AUN,
            motions: 0x0900_0001,
            sounds: 0x2000_0013,
            scale: 0.9,
            palette: 0x1140,
            translucency: 0.0,
        }),
        ..looks(&[(0, 0, 0x1196)], &[], &[])
    }
}

/// Holtburg's Archmage Cindrue: the same all 1,349 times in the captures.
pub(crate) fn cindrue() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B8),
            (24, 8, 0x1FDF),
            (32, 8, 0x04AE),
            (40, 24, 0x094D),
            (64, 8, 0x05D4),
            (72, 8, 0x0473),
            (92, 4, 0x0451),
            (160, 8, 0x05D4),
            (216, 24, 0x05D4),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CF),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CF),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D6, 0x0F5A),
            (9, 0x03DE, 0x0F59),
            (10, 0x03DD, 0x02BE),
            (13, 0x03DD, 0x02BE),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1057),
            (16, 0x025C, 0x10A9),
            (16, 0x02F5, 0x1080),
        ],
        &[
            (0, 0x1233),
            (1, 0x04BE),
            (2, 0x04C4),
            (3, 0x0479),
            (4, 0x04BA),
            (5, 0x04C6),
            (6, 0x04C5),
            (7, 0x0478),
            (8, 0x04BC),
            (9, 0x04B9),
            (10, 0x04BF),
            (11, 0x04BD),
            (12, 0x04B7),
            (13, 0x04C2),
            (14, 0x04B8),
            (15, 0x04C3),
            (16, 0x480E),
        ],
    )
}

/// Holtburg's Shopkeeper Renald the Elder: the same all 1,346 times in the captures.
pub(crate) fn renald() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B8),
            (24, 8, 0x1FC3),
            (32, 8, 0x04B0),
            (40, 24, 0x05D8),
            (64, 8, 0x05D5),
            (72, 8, 0x068B),
            (92, 4, 0x0694),
            (160, 8, 0x05E7),
            (216, 24, 0x05B0),
        ],
        &[
            (0, 0x0BB0, 0x0F5C),
            (0, 0x0CBE, 0x0F5B),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x0F5A),
            (9, 0x03D5, 0x0F59),
            (10, 0x03DD, 0x02BE),
            (11, 0x03DB, 0x140D),
            (13, 0x03DD, 0x02BE),
            (14, 0x03DB, 0x140D),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x110D),
            (16, 0x025C, 0x11C8),
            (16, 0x02F5, 0x1180),
        ],
        &[
            (0, 0x120B),
            (1, 0x004F),
            (2, 0x122A),
            (3, 0x1211),
            (4, 0x120E),
            (5, 0x0053),
            (6, 0x1228),
            (7, 0x1210),
            (8, 0x120F),
            (9, 0x0054),
            (10, 0x0055),
            (11, 0x0056),
            (12, 0x0058),
            (13, 0x0057),
            (14, 0x0059),
            (15, 0x005B),
            (16, 0x4811),
        ],
    )
}

/// A Lugian of the Tukal, with a body of its own.
pub(crate) fn novedion() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: CreatureType::Lugian as u32,
            icon: 0x1037,
            setup: 0x0200_0A0B,
            motions: 0x0900_0006,
            sounds: 0x2000_000A,
            scale: 1.0,
            palette: 0x10C6,
            translucency: 0.0,
        }),
        ..looks(
            &[(0, 0, 0x10CA)],
            &[
                (0, 0x1BE8, 0x1BE9),
                (0, 0x1BEF, 0x1BF0),
                (2, 0x1BE2, 0x1BE4),
                (5, 0x1BE2, 0x1BE4),
                (7, 0x1BDE, 0x1BDF),
                (7, 0x1BEB, 0x1BEC),
                (9, 0x1BE2, 0x1BE4),
                (12, 0x1BE2, 0x1BE4),
            ],
            &[
                (0, 0x2123),
                (2, 0x20FE),
                (5, 0x20FE),
                (7, 0x20FB),
                (9, 0x2125),
                (12, 0x2125),
                (19, 0x01EC),
                (20, 0x01EC),
            ],
        )
    }
}

/// Ianto's clothes, skin and hair, which were the same all 1,169 times in the captures.
pub(crate) fn ianto() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B8),
            (24, 8, 0x2014),
            (32, 8, 0x02BC),
            (174, 66, 0x16B8),
        ],
        &[
            (0, 0x0BB0, 0x224A),
            (0, 0x0CBE, 0x224F),
            (1, 0x03D8, 0x2249),
            (2, 0x03DA, 0x2249),
            (3, 0x0CC0, 0x2249),
            (4, 0x03DC, 0x2249),
            (5, 0x03D8, 0x2249),
            (6, 0x03DA, 0x2249),
            (7, 0x0CC0, 0x2249),
            (8, 0x03DC, 0x2249),
            (9, 0x03D4, 0x224C),
            (9, 0x03D5, 0x224B),
            (10, 0x02CC, 0x224D),
            (11, 0x02C4, 0x224E),
            (13, 0x02CC, 0x224D),
            (14, 0x02C4, 0x224E),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x114F),
            (16, 0x025C, 0x11CD),
            (16, 0x02F5, 0x1182),
        ],
        &[
            (0, 0x004E),
            (1, 0x1218),
            (2, 0x11FF),
            (3, 0x004C),
            (4, 0x004B),
            (5, 0x1217),
            (6, 0x1200),
            (7, 0x0050),
            (8, 0x0052),
            (9, 0x0054),
            (10, 0x122B),
            (11, 0x11FE),
            (12, 0x0058),
            (13, 0x122C),
            (14, 0x11FD),
            (15, 0x005B),
            (16, 0x47F8),
        ],
    )
}

/// Sir Rylanan's clothes were the same in all captures. The skin, hair, eyes and face were random
/// each time he appeared, and these are the ones that came most often. It's the same for the next one.
pub(crate) fn rylanan() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B8),
            (24, 8, 0x1FBB),
            (32, 8, 0x02BD),
            (40, 40, 0x12FE),
            (80, 12, 0x12D7),
            (96, 12, 0x0692),
            (116, 12, 0x12D7),
            (250, 6, 0x0987),
        ],
        &[
            (0, 0x1878, 0x1E4C),
            (0, 0x1879, 0x1E4C),
            (1, 0x1880, 0x1E52),
            (2, 0x187F, 0x1E51),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x1880, 0x1E52),
            (6, 0x187F, 0x1E51),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x1E4F),
            (9, 0x03D5, 0x1E50),
            (10, 0x187B, 0x1E4E),
            (11, 0x187A, 0x1E4D),
            (13, 0x187B, 0x1E4E),
            (14, 0x187A, 0x1E4D),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1130),
            (16, 0x025C, 0x119B),
            (16, 0x02F5, 0x117C),
            (16, 0x0CA3, 0x0EC9),
        ],
        &[
            (0, 0x1A16),
            (1, 0x1A28),
            (2, 0x1A2E),
            (3, 0x004C),
            (4, 0x004B),
            (5, 0x1A2C),
            (6, 0x1A30),
            (7, 0x0050),
            (8, 0x0052),
            (9, 0x120D),
            (10, 0x19F7),
            (11, 0x19ED),
            (12, 0x0058),
            (13, 0x19FF),
            (14, 0x19EF),
            (15, 0x005B),
            (16, 0x096E),
        ],
    )
}

pub(crate) fn reformed_bandit() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02B6),
            (24, 8, 0x2018),
            (32, 8, 0x04AE),
            (40, 24, 0x05D4),
            (64, 8, 0x05E4),
            (72, 8, 0x068C),
            (92, 4, 0x044C),
            (160, 8, 0x05E7),
        ],
        &[
            (0, 0x0BB0, 0x0BB0),
            (0, 0x0CBE, 0x0CBE),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x025E),
            (9, 0x03D5, 0x025F),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x114A),
            (16, 0x025C, 0x11CF),
            (16, 0x02F5, 0x1175),
        ],
        &[
            (0, 0x004E),
            (1, 0x004F),
            (2, 0x122A),
            (3, 0x1211),
            (4, 0x120E),
            (5, 0x0053),
            (6, 0x1228),
            (7, 0x1210),
            (8, 0x120F),
            (9, 0x0054),
            (10, 0x0055),
            (11, 0x0056),
            (12, 0x0058),
            (13, 0x0057),
            (14, 0x0059),
            (15, 0x005B),
            (16, 0x480E),
        ],
    )
}

/// Everything as for Sir Rylanan, see `rylanan`.
pub(crate) fn monty() -> LooksRecord {
    looks(
        &[
            (0, 24, 0x02BA),
            (24, 8, 0x2018),
            (32, 8, 0x04B1),
            (40, 24, 0x05CD),
            (64, 8, 0x05EB),
            (72, 8, 0x0477),
            (92, 4, 0x0697),
            (160, 8, 0x05E8),
            (250, 6, 0x05D8),
        ],
        &[
            (0, 0x0BB0, 0x025D),
            (0, 0x0CBE, 0x0CEA),
            (1, 0x03D8, 0x00A1),
            (2, 0x03DA, 0x03CB),
            (3, 0x0CC0, 0x03CE),
            (4, 0x03DC, 0x03CE),
            (5, 0x03D8, 0x00A1),
            (6, 0x03DA, 0x03CB),
            (7, 0x0CC0, 0x03CE),
            (8, 0x03DC, 0x03CE),
            (9, 0x03D4, 0x025E),
            (9, 0x03D5, 0x025F),
            (10, 0x02CC, 0x02BE),
            (11, 0x02C4, 0x140D),
            (13, 0x02CC, 0x02BE),
            (14, 0x02C4, 0x140D),
            (16, 0x0098, 0x11FD),
            (16, 0x024C, 0x1154),
            (16, 0x025C, 0x11E3),
            (16, 0x02F5, 0x1182),
        ],
        &[
            (0, 0x120B),
            (1, 0x004F),
            (2, 0x122A),
            (3, 0x1211),
            (4, 0x120E),
            (5, 0x0053),
            (6, 0x1228),
            (7, 0x1210),
            (8, 0x120F),
            (9, 0x0054),
            (10, 0x122E),
            (11, 0x11F4),
            (12, 0x0058),
            (13, 0x122D),
            (14, 0x11F5),
            (15, 0x005B),
            (16, 0x2174),
        ],
    )
}

/// Asenala, an Empyrean: the same all 1,349 times in the captures.
pub(crate) fn asenala() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: CreatureType::Empyrean as u32,
            icon: 0x6E2E,
            setup: EMPYREAN,
            motions: 0x0900_0207,
            sounds: 0x2000_0002,
            scale: 1.15,
            palette: 0x007E,
            translucency: 0.0,
        }),
        ..looks(
            &[
                (0, 24, 0x1F9B),
                (24, 8, 0x1F9B),
                (32, 8, 0x1F9B),
                (40, 40, 0x1F9D),
                (80, 12, 0x1F9D),
                (96, 12, 0x1F9D),
            ],
            &[
                (0, 0x1878, 0x1FC3),
                (0, 0x1879, 0x1FC3),
                (1, 0x1AF0, 0x1FC0),
                (2, 0x1AEF, 0x1FC9),
                (2, 0x1AF1, 0x1FC7),
                (5, 0x1AF0, 0x1FC0),
                (6, 0x1AEF, 0x1FC9),
                (6, 0x1AF1, 0x1FC7),
                (9, 0x1700, 0x1FC6),
                (9, 0x1706, 0x1FC8),
                (10, 0x1AE7, 0x1FC2),
                (10, 0x1AEF, 0x1FC9),
                (11, 0x1AE4, 0x1FC1),
                (11, 0x1AE5, 0x1FC5),
                (11, 0x1AE6, 0x1FC4),
                (12, 0x03D3, 0x03D3),
                (13, 0x1AE7, 0x1FC2),
                (13, 0x1AEF, 0x1FC9),
                (14, 0x1AE4, 0x1FC1),
                (14, 0x1AE5, 0x1FC5),
                (14, 0x1AE6, 0x1FC4),
                (15, 0x03D3, 0x03D3),
                (16, 0x024C, 0x1042),
                (16, 0x025C, 0x1091),
                (16, 0x02F5, 0x1072),
                (16, 0x1AEC, 0x2D3E),
                (16, 0x1AED, 0x2D3D),
                (16, 0x1AEE, 0x2D3C),
                (16, 0x1AEF, 0x1FC9),
            ],
            &[
                (0, 0x1A19),
                (1, 0x2AF9),
                (2, 0x2AF3),
                (3, 0x01EC),
                (4, 0x01EC),
                (5, 0x2AFC),
                (6, 0x2AF6),
                (7, 0x01EC),
                (8, 0x01EC),
                (9, 0x1962),
                (10, 0x2AED),
                (11, 0x2AE7),
                (12, 0x2F54),
                (13, 0x2AF0),
                (14, 0x2AEA),
                (15, 0x2F55),
                (16, 0x3F77),
            ],
        )
    }
}

/// The statues in Arwic, from the captures, where each looked the same in all of about 1,460 messages.
///
/// TODO: The Necromancer also had a Flaming Hatchet in the right hand.
pub(crate) fn naturalist() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: 0,
            icon: 0x103A,
            setup: NATURALIST,
            motions: 0x0900_0167,
            sounds: 0x2000_000E,
            scale: 0.9,
            palette: 0x18FE,
            translucency: 0.0,
        }),
        ..looks(&[(0, 0, 0x1900)], &[], &[])
    }
}

pub(crate) fn necromancer() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: 0,
            icon: 0x1226,
            setup: NECROMANCER,
            motions: 0x0900_0001,
            sounds: 0x2000_0016,
            scale: 0.9,
            palette: BASE_PALETTE,
            translucency: 0.0,
        }),
        ..looks(
            &[
                (40, 24, 0x05CD),
                (72, 8, 0x044E),
                (80, 12, 0x0479),
                (92, 4, 0x044E),
                (96, 12, 0x047B),
                (116, 12, 0x047A),
                (128, 8, 0x044D),
                (136, 16, 0x047A),
                (152, 8, 0x069A),
                (160, 8, 0x069A),
                (168, 6, 0x047A),
                (174, 12, 0x0451),
                (186, 12, 0x0451),
                (216, 24, 0x0479),
            ],
            &[
                (0, 0x0BB0, 0x025D),
                (0, 0x0CBE, 0x0CEA),
                (2, 0x2F2E, 0x2F70),
                (6, 0x2F2E, 0x2F70),
                (9, 0x03D4, 0x025E),
                (9, 0x03D5, 0x025F),
            ],
            &[
                (0, 0x4425),
                (1, 0x4433),
                (2, 0x4432),
                (3, 0x442D),
                (4, 0x4436),
                (5, 0x4435),
                (6, 0x4434),
                (7, 0x442E),
                (8, 0x4437),
                (9, 0x442B),
                (10, 0x4428),
                (11, 0x4427),
                (12, 0x442F),
                (13, 0x442A),
                (14, 0x4429),
                (15, 0x4430),
            ],
        )
    }
}

pub(crate) fn primalist() -> LooksRecord {
    LooksRecord {
        body: Some(BodyRecord {
            kind: 0,
            icon: 0x141B,
            setup: PRIMALIST,
            motions: 0x0900_0032,
            sounds: 0x2000_0048,
            scale: 1.0,
            // It has no colors to change.
            palette: 0,
            translucency: 0.4,
        }),
        ..LooksRecord::default()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use asheron_rs::readers::ACDataType;

    use super::*;

    /// This description, in the order that ours have. The order doesn't matter: each changes
    /// something else.
    fn read(captured: &str) -> ObjDesc {
        let bytes = captured.as_bytes().chunks(2);
        let bytes = bytes.map(|hex| u8::from_str_radix(str::from_utf8(hex).unwrap(), 16));
        let bytes = bytes.collect::<Result<Vec<_>, _>>().unwrap();
        let mut expected = ObjDesc::read(&mut Cursor::new(&bytes)).unwrap();
        expected.subpalettes.sort_by_key(|it| it.offset);
        expected
            .tm_changes
            .sort_by_key(|it| (it.part_index, it.old_tex_id.0));
        expected.ap_changes.sort_by_key(|it| it.part_index);
        expected
    }

    /// What retail sent.
    #[test]
    fn vendors_look_as_in_retail() {
        let captured = [
            (
                item_and_war(),
                "110910117E00B202001815201808BF022008C10528184C045C04EC0540088C064808BE05D818BD05A008109800FD11104C02541110F5026311105C02CD1105D803A10001D803A10009D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B00100080F847055300014F00095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                life(),
                "110910117E00B00200180D201808AF042008D40528184C045C04DC0540088C064808D805D818E705A008109800FD11104C02541110F5027B11105C02901105D803A10001D803A10009D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B001000800248055300014F00095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                creature(),
                "110910117E00B4020018C51F1808BF022008D40528184C045C04E40540088C064808F405D818E705A008109800FD11104C02641010F5027610105C02961005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC304100080074805C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                journeyman_of_item(),
                "110910117E009F040018C81F1808AE042008D40528184C045C04EC0540088C064808BE05D818E705A008109800FD11104C02631010F5028710105C02941005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC3041000800E4805C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                scrivener_of_item(),
                "110910117E009D040018DA1F1808AF042008D40528184C045C04EC0540088C064808BE05D818E705A008109800FD11104C024E1110F5025811105C02861105D803A10001D803A10009D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B001000801B48055300014F00095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                apprentice_of_item_and_war(),
                "110910117E00B8020018B51F1808B1042008C10528184C045C04EC0540088C064808BE05D818BD05A008109800FD11104C024F1010F5028B10105C02AE1005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC304100080074805C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                apprentice_of_life(),
                "110910117E009D040018DF1F1808BD022008D40528184C045C04DC0540088C064808D805D818E705A008109800FD11104C02581010F5027410105C02901005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC3041000801B4805C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                apprentice_of_creature(),
                "110910117E00A0040018DF1F1808AE042008D40528184C045C04E40540088C064808F405D818E705A008109800FD11104C021A1110F5026211105C028C1105D803A10001D803A10009D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B001000800248055300014F00095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                journeyman_of_war(),
                "110910117E00B3020018C31F1808BF022008D40528184C045C04C50540088C064808C105D818E705A008109800FD11104C022B1110F5025511105C02BA1105D803A10001D803A10009D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B001000800648055300014F00095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                journeyman_of_life(),
                "110910117E00B3020018DF1F1808AE042008D40528184C045C04DC0540088C064808D805D818E705A008109800FD11104C026C1010F5028710105C02AF1005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC304100080F84705C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                journeyman_of_creature(),
                "110910117E00AF020018C61F1808AE042008D40528184C045C04E40540088C064808F405D818E705A008109800FD11104C02671010F5027410105C02A81005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC304100080FF4705C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                scrivener_of_war(),
                "110910117E00B602001811201808BC022008D40528184C045C04C50540088C064808C105D818E705A008109800FD11104C02541010F5028310105C02B21005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC304100080F94705C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                scrivener_of_life(),
                "110910117E00B7020018E41F1808BE022008D40528184C045C04DC0540088C064808D805D818E705A008109800B710104C02211110F5028211105C02B61105D803A10001D803A10009D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B00100080F647055300014F00095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                scrivener_of_creature(),
                "110910117E00B0020018E31F1808BF022008D40528184C045C04E40540088C064808F405D818E705A008109800FD11104C02631010F5027210105C02AC1005D803A10001D803A10009DE03590F09D6035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030ABF040BBD040CB7040DC2040EB8040FC3041000800E4805C60401BE0409B904003312025412065512031112071012047D18087F1800",
            ),
            (
                cindrue(),
                "110912117E00B8020018DF1F1808AE042008D4054008730448084D09281851045C04D405D818D405A008109800FD11104C02571010F5028010105C02A91005D803A10001D803A10006DA03CF0302DA03CF030ADD03BE020DDD03BE0209DE03590F09D6035A0F00B00B5C0F00BE0C5B0F03C00CCE0307C00CCE0304DC03CE0308DC03CE030BBD040CB7040EB8040FC3041000800E4805C60401BE0406C50402C4040ABF040DC20409B90400331203790407780404BA0408BC04000000",
            ),
            (
                renald(),
                "110914117E00B8020018C31F1808B0042008D50540088B064808D805281894065C04B005D818E705A008109800FD11104C020D1110F5028011105C02C81105D803A10001D803A1000ADD03BE020DDD03BE020BDB030D140EDB030D1409D503590F09D4035A0F00B00B5C0F00BE0C5B0F02DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030C58000F5B001000801148055300014F000A55000D57000B56000E5900095400000B12022A12062812031112071012040E12080F1200",
            ),
            (
                scrivener_of_void(),
                "110908117E00301F0018E31F18083A1F2008BE0528184C045C04C40540088C0648082411D818E705A008109800FD11104C02521110F5027511105C02D61109D503590F09D4035A0F00B00B5C0F00BE0C5B0F01EC0102EC0105EC0106EC010A55000B56000C58000D57000E59000F5B0003EC0107EC0104EC0108EC011000800248095400000B1200",
            ),
            (
                novedion(),
                "11010808C610CA10000000E81BE91B00EF1BF01B02E21BE41B05E21BE41B07EB1BEC1B07DE1BDF1B09E21BE41B0CE21BE41B00232102FE2005FE2007FB200925210C252113EC0114EC010000",
            ),
            (
                ianto(),
                "110414117E00B802001814201808BC022008B816AE42109800FD11104C024F1110F5028211105C02CD1100B00B4A2200BE0C4F2202DA03492206DA03492203C00C492207C00C492204DC03492208DC03492205D803492201D803492209D5034B2209D4034C220ACC024D220BC4024E220DCC024D220EC4024E220C58000F5B00100080F847004E0002FF11060012034C00075000044B000852000517120118120954000A2B120BFE110D2C120EFD110000",
            ),
            (naturalist(), "11010000FE1800190000"),
            (
                necromancer(),
                "110E06107E00CD0528189A0698087A0488107904D8185104BA0C5104AE0C7904500C4E0448084E045C047A04740C4D0480087B04600C7A04A8069A06A00809D5035F0209D4035E0200B00B5D0200BE0CEA0C022E2F702F062E2F702F050080354401008033440900802B4400008025440D00802A440A008028440E008029440B008027440F008030440C00802F44020080324406008034440300802D440700802E4404008036440800803744",
            ),
            (primalist(), "11000000"),
            (
                asenala(),
                "11061D117E009D1F28289D1F500C9D1F600C9B1F00189B1F18089B1F2008007918C31F007818C31F01F01AC01F02F11AC71F02EF1AC91F05F01AC01F06F11AC71F06EF1AC91F090617C81F090017C61F0AEF1AC91F0AE71AC21F0BE61AC41F0BE51AC51F0BE41AC11F0CD303D3030DEF1AC91F0DE71AC21F0EE61AC41F0EE51AC51F0EE41AC11F0FD303D30310EF1AC91F10EE1A3C2D10ED1A3D2D10EC1A3E2D105C02911010F5027210104C02421000191A01F92A02F32A03EC0104EC0105FC2A06F62A07EC0108EC010962190AED2A0BE72A0C542F0DF02A0EEA2A0F552F10773F",
            ),
        ];
        for (looks, captured) in captured {
            assert_eq!(looks.description(), read(captured));
        }
    }

    /// One of the times that they appeared in the captures. Then, their skin, hair, eyes and face
    /// were others than ours, but not their clothes.
    #[test]
    fn guards_and_monty_wear_the_clothes_of_retail() {
        let captured = [
            (
                rylanan(),
                "110815117E00B8020018BB1F1808BD022008FE122828D712500CD712740C9206600C8709FA06109800FD11104C02301110F5027C11105C029B110079184C1E0078184C1E018018521E027F18511E03C00CCE0304DC03CE03058018521E067F18511E07C00CCE0308DC03CE0309D503501E09D4034F1E0A7B184E1E0B7A184D1E0D7B184E1E0E7A184D1E10A30CC90E0C58000F5B0000161A01281A022E1A034C00044B00052C1A06301A075000085200090D120AF7190BED190DFF190EEF19106E090000",
            ),
            (
                reformed_bandit(),
                "110810117E00B602001818201808AE042008D40528184C045C04E40540088C064808E705A008109800FD11104C024A1110F5027511105C02CF1109D5035F0209D4035E0200B00BB00B00BE0CBE0C05D803A10001D803A10002DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030A55000B56000C58000D57000E59000F5B001000800E48095400004E00055300014F00022A12062812031112071012040E12080F1200",
            ),
            (
                monty(),
                "110914117E00B9020018BE1F1808B1042008EB05400877044808CD05281897065C04E805A008D805FA06109800FD11104C02321110F5027F11105C02D11105D803A10001D803A10009D5035F0209D4035E0200B00B5D0200BE0CEA0C0ACC02BE020DCC02BE020BC4020D140EC4020D1402DA03CB0306DA03CB0303C00CCE0307C00CCE0304DC03CE0308DC03CE030C58000F5B00055300014F00095400000B120A2E120D2D120BF4110EF511022A12062812031112071012040E12080F12107421",
            ),
        ];
        for (looks, captured) in captured {
            let expected = read(captured);
            let ours = looks.description();
            let counts = |it: &ObjDesc| (it.palette_count, it.texture_count, it.model_count);
            assert_eq!(counts(&ours), counts(&expected));
            let clothes = |mut it: ObjDesc| {
                it.subpalettes.retain(|it| it.offset >= 40);
                it.tm_changes.retain(|it| it.part_index != HEAD);
                it.ap_changes.retain(|it| it.part_index != HEAD);
                it
            };
            assert_eq!(clothes(ours), clothes(expected));
        }
    }

    #[test]
    fn a_body_of_its_own_comes_with_its_palette() {
        let mut aun = aun_akuarea();
        assert!(aun.fits());
        let description = aun.description();
        assert_eq!(description.palette, Some(without_type(0x1140)));
        assert_eq!(
            description.subpalettes,
            [Subpalette {
                palette: without_type(0x1196),
                offset: 0,
                num_colors: 0
            }]
        );
        for scale in [0.0, 10.5, f32::NAN] {
            aun.body.as_mut().unwrap().scale = scale;
            assert!(!aun.fits(), "{scale}");
        }
    }

    /// From the client's data. Without it, her shop wouldn't open for those who walk there.
    #[test]
    fn asenala_is_as_wide_as_for_the_client() {
        let body = asenala().body.unwrap();
        let width = setup_width(body.setup).unwrap() * f64::from(body.scale);
        assert!((width - 0.678).abs() < 0.001, "{width}");
    }

    /// The database can have others.
    #[test]
    fn a_body_can_not_be_more_than_invisible() {
        let mut statue = primalist();
        assert!(statue.fits());
        for (translucency, fits) in [(1.0, true), (1.1, false), (-0.1, false), (f32::NAN, false)] {
            statue.body.as_mut().unwrap().translucency = translucency;
            assert_eq!(statue.fits(), fits, "{translucency}");
        }
    }

    #[test]
    fn without_rows_an_npc_looks_like_its_setup() {
        assert_eq!(LooksRecord::default().description(), plain_description());
    }
}
