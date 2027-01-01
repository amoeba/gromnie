//! Characters with looks, and tables that say what those look like.

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::messages::s2c::{ItemCreateObject, ItemObjDescEvent};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::ObjDesc;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Eyes, HairStyle, LookTable, Tables};

use super::*;

pub const CHAR_GEN: u32 = 0xF656;
pub const CHAR_GEN_RESPONSE: u32 = 0xF643;
/// What the client is told about a character that the server can't add.
pub const CORRUPT: u32 = 5;

pub const OBJ_DESC_EVENT: u32 = 0xF625;

pub const HEAD: u8 = 16;
pub const UNDEAD: u32 = 11;
pub const MALE: u32 = 1;
pub const UNDEAD_SETUP: u32 = 0x0200_1A0E;
pub const SKELETON_SETUP: u32 = 0x0200_1A9C;

/// What a new character looks like, in the order of the client's message.
#[derive(Clone, Copy)]
pub struct Choice {
    pub heritage: u32,
    pub gender: u32,
    pub eyes: u32,
    pub nose: u32,
    pub mouth: u32,
    pub hair_color: u32,
    pub eye_color: u32,
    pub hair_style: u32,
    pub skin_hue: f64,
    pub hair_hue: f64,
    /// Styles and colors of the hat, shirt, trousers and shoes.
    pub clothes: [[u32; 2]; 4],
    pub clothing_hues: [f64; 4],
    /// Where it starts, by number.
    pub town: u32,
    /// The skills that it trains, and how far, as in `SkillAdvancementClass`.
    pub skills: &'static [(u32, u32)],
    /// Strength, endurance, coordination, quickness, focus and self, as in the message.
    pub attributes: [u32; 6],
}

pub const CHOICE: Choice = Choice {
    heritage: UNDEAD,
    gender: MALE,
    eyes: 1,
    nose: 0,
    mouth: 1,
    hair_color: 1,
    eye_color: 1,
    hair_style: 1,
    skin_hue: 0.5,
    hair_hue: 1.0,
    clothes: NAKED,
    clothing_hues: [0.0; 4],
    town: 0,
    skills: &[],
    attributes: [10; 6],
};

pub const NAKED: [[u32; 2]; 4] = [[u32::MAX, 0]; 4];
/// A hat, the second shirt, trousers and shoes.
pub const DRESSED: Choice = Choice {
    clothes: [[0, 2], [1, 93], [0, 2], [0, 93]],
    clothing_hues: [0.0, 1.0, 0.0, 0.0],
    ..CHOICE
};

impl Choice {
    pub fn message(self, account: &str, name: &str) -> Vec<u8> {
        let mut data = string_bytes(account);
        let mut add = |values: &[u32]| data.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        add(&[1, self.heritage, self.gender]);
        add(&[self.eyes, self.nose, self.mouth]);
        add(&[self.hair_color, self.eye_color, self.hair_style]);
        add(self.clothes.as_flattened());
        for hue in [self.skin_hue, self.hair_hue] {
            data.extend(hue.to_le_bytes());
        }
        for hue in self.clothing_hues {
            data.extend(hue.to_le_bytes());
        }
        data.extend([0; 4]); // Template
        data.extend(self.attributes.map(u32::to_le_bytes).concat());
        data.extend([0; 2 * 4]); // Slot and class
        data.extend(55u32.to_le_bytes());
        let mut skills = [0; 55];
        for (id, class) in self.skills {
            skills[*id as usize] = *class;
        }
        data.extend(skills.iter().flat_map(|class| class.to_le_bytes()));
        data.extend(string_bytes(name));
        data.extend(self.town.to_le_bytes());
        data.extend([0; 3 * 4]); // Admin, envoy and checksum
        message(CHAR_GEN, &data)
    }
}

pub fn texture(old: u32, new: u32) -> Changes {
    Changes {
        textures: vec![(HEAD, old, new)],
        parts: Vec::new(),
    }
}

pub fn hair(bald: bool, setup_id: Option<u32>, head: u32) -> HairStyle {
    HairStyle {
        bald,
        setup_id,
        changes: Changes {
            textures: vec![(HEAD, 0x0500_0010, head + 0x0400_0000)],
            parts: vec![(HEAD, head)],
        },
    }
}

pub fn eyes(new: u32, new_if_bald: u32) -> Eyes {
    Eyes {
        changes: texture(0x0500_0020, new),
        changes_if_bald: texture(0x0500_0020, new_if_bald),
    }
}

pub fn table() -> LookTable {
    LookTable {
        base_palette: 0x0400_007E,
        body: Changes::default(),
        skins: vec![0x0400_0100, 0x0400_0101, 0x0400_0102],
        hair_colors: vec![vec![0x0400_0200], vec![0x0400_0210, 0x0400_0211]],
        eye_colors: vec![0x0400_0300, 0x0400_0301],
        hair_styles: vec![
            hair(true, None, 0x0100_0400),
            hair(false, Some(SKELETON_SETUP), 0x0100_0401),
        ],
        eyes: vec![
            eyes(0x0500_0500, 0x0500_0510),
            eyes(0x0500_0501, 0x0500_0511),
        ],
        noses: vec![texture(0x0500_0030, 0x0500_0600)],
        mouths: vec![
            texture(0x0500_0040, 0x0500_0700),
            texture(0x0500_0040, 0x0500_0701),
        ],
        hat_classes: vec![COWL],
        shirt_classes: vec![FLARED_SHIRT, LOOSE_SHIRT],
        trousers_classes: vec![BAGGY_PANTS],
        shoes_classes: vec![SHOES],
        clothing_colors: vec![2, 93],
    }
}

pub const CHEST: u8 = 9;
pub const LEG: u8 = 1;

/// The classes of what new characters can choose to wear, and the files that say what
/// those look like. The one of the Flared Shirt isn't imported.
pub const COWL: u32 = 119;
pub const FLARED_SHIRT: u32 = 2588;
pub const LOOSE_SHIRT: u32 = 2587;
pub const BAGGY_PANTS: u32 = 2598;
pub const SHOES: u32 = 132;
pub const COWL_LOOK: u32 = 0x1000_000A;
pub const LOOSE_SHIRT_LOOK: u32 = 0x1000_00FA;
pub const BAGGY_PANTS_LOOK: u32 = 0x1000_00F3;
pub const SHOES_LOOK: u32 = 0x1000_001F;

/// The models of what the temporary items look like when they're worn.
pub const CAP_MODEL: u32 = 0x901;
pub const SHIRT_MODEL: u32 = 0x902;

/// The part of the body that starts the cloak, and the model that it has in these tables.
pub const BACK: u8 = 29;
pub const CLOAK_MODEL: u32 = 0x903;
/// The model without anything in it, which the cloak's parts have on those who don't show one.
pub const EMPTY: u32 = 0x1EC;

/// Replaces a part, and a texture on it. It has two shades of each color. The icon has the
/// number of the first, but starts with 0x06.
pub fn garment(setup_id: u32, part: u8, model: u32, range: (u8, u8)) -> Clothing {
    let dye = |first| Color {
        icon: first + 0x0200_0000,
        dyes: vec![Dye {
            palettes: vec![first, first + 1],
            ranges: vec![range],
        }],
    };
    let changes = Changes {
        textures: vec![(part, 0x0500_0010, model + 0x0400_0000)],
        parts: vec![(part, model)],
    };
    Clothing {
        fits: [(setup_id, changes)].into(),
        colors: [
            (2, dye(0x0400_0000 | (model & 0xFFFF) << 4)),
            (93, dye(0x0400_0008 | (model & 0xFFFF) << 4)),
            // The temporary shirt and cap
            (8, dye(0x0400_0002 | (model & 0xFFFF) << 4)),
            (18, dye(0x0400_0004 | (model & 0xFFFF) << 4)),
        ]
        .into(),
    }
}

pub fn tables() -> Tables {
    Tables {
        looks: [((UNDEAD, MALE), table())].into(),
        clothing: [
            (
                COWL_LOOK,
                garment(SKELETON_SETUP, HEAD, 0x0100_0801, (72, 8)),
            ),
            // These fit the skeleton too, but don't say so.
            (
                LOOSE_SHIRT_LOOK,
                garment(UNDEAD_SETUP, CHEST, 0x0100_0802, (40, 24)),
            ),
            (
                BAGGY_PANTS_LOOK,
                garment(UNDEAD_SETUP, LEG, 0x0100_0803, (64, 8)),
            ),
            (
                SHOES_LOOK,
                garment(UNDEAD_SETUP, LEG, 0x0100_0804, (80, 12)),
            ),
            // The tables of the temporary items
            (
                0x1000_0009,
                garment(UNDEAD_SETUP, HEAD, 0x0100_0901, (72, 8)),
            ),
            (
                0x1000_0001,
                garment(UNDEAD_SETUP, CHEST, 0x0100_0902, (40, 24)),
            ),
            (
                0x1000_07E7,
                garment(UNDEAD_SETUP, BACK, 0x0100_0903, (96, 8)),
            ),
        ]
        .into(),
    }
}

/// A server that has the table for one heritage and gender.
pub fn server() -> (Server, Arc<FlakyStore>) {
    let store = Arc::new(FlakyStore::default());
    store.inner.set_look_tables(tables()).unwrap();
    (Server::with_store(store.clone()), store)
}

/// Create a character, whose account has the same name. Returns its ID.
pub async fn create(server: &Server, name: &str, choice: Choice) -> u32 {
    let mut player = server.log_in(name).await;
    let received = player.send(choice.message(name, name)).await;
    let list = roster(&received);
    list.characters.list[0].character_id.0
}

/// The character with this ID, if the client was told about it.
pub fn object(received: &[Received], id: u32) -> Option<ItemCreateObject> {
    let objects = received
        .iter()
        .filter(|(opcode, _)| *opcode == CREATE_OBJECT);
    let mut objects = objects.map(|(_, payload)| {
        let mut reader = Cursor::new(&payload[..]);
        let object = ItemCreateObject::read(&mut reader).unwrap();
        assert_eq!(reader.position(), payload.len() as u64);
        object
    });
    objects.find(|object| object.object_id.0 == id)
}

/// Its look and setup.
pub fn look(received: &[Received], id: u32) -> (ObjDesc, u32) {
    let object = object(received, id).expect("no such character");
    let setup = object.physics_description.setup_id.unwrap();
    (object.object_description, setup.0)
}

/// What a character looks like to itself when it enters.
pub async fn own_look(server: &Server, name: &str, choice: Choice) -> (ObjDesc, u32) {
    let id = create(server, name, choice).await;
    let received = server.log_in(name).await.enter(id).await;
    look(&received, id)
}

pub fn is_plain((look, setup): &(ObjDesc, u32)) -> bool {
    let changes = look.palette_count + look.texture_count + look.model_count;
    changes == 0 && look.palette.is_none() && *setup == UNDEAD_SETUP
}

/// The parts of a look with their models, its palettes with where they go, and
/// its textures, all as sent, but without the parts that have nothing in them.
pub type Shown = (Vec<(u8, u32)>, Vec<(u32, u8, u8)>, Vec<(u8, u32, u32)>);

pub fn shown(look: &ObjDesc) -> Shown {
    let parts = all_parts(look).into_iter();
    let palettes = look.subpalettes.iter();
    let textures = look.tm_changes.iter();
    (
        parts.filter(|(_, model)| *model != EMPTY).collect(),
        palettes
            .map(|p| (p.palette.0, p.offset, p.num_colors))
            .collect(),
        textures
            .map(|t| (t.part_index, t.old_tex_id.0, t.new_tex_id.0))
            .collect(),
    )
}

/// The parts of a look with their models, as sent.
pub fn all_parts(look: &ObjDesc) -> Vec<(u8, u32)> {
    let parts = look.ap_changes.iter();
    parts.map(|p| (p.part_index, p.part_id.0)).collect()
}

/// Whose look changed and how, and the number of the change.
pub fn changed(received: &[Received]) -> (u32, ObjDesc, u16) {
    let payload = only(received, OBJ_DESC_EVENT);
    let mut reader = Cursor::new(payload);
    let event = ItemObjDescEvent::read(&mut reader).unwrap();
    assert!(payload.len() as u64 - reader.position() < 4, "only padding");
    assert_eq!(event.instance_sequence, 1, "the instance of the character");
    let number = event.visual_desc_sequence;
    (event.object_id.0, event.object_description, number)
}
