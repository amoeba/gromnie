//! Integration tests for what characters look like.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{AnimPartChange, DataId, ObjDesc, Subpalette, TextureMapChange};
use common::*;
use gromnie_server_core::looks::clothing::{Clothing, Dye};
use gromnie_server_core::looks::tables::{Changes, Eyes, HairStyle, LookTable, Tables};

const CHAR_GEN: u32 = 0xF656;
const CHAR_GEN_RESPONSE: u32 = 0xF643;
/// What the client is told about a character that the server can't add.
const CORRUPT: u32 = 5;

const HEAD: u8 = 16;
const UNDEAD: u32 = 11;
const MALE: u32 = 1;
const UNDEAD_SETUP: u32 = 0x0200_1A0E;
const SKELETON_SETUP: u32 = 0x0200_1A9C;

/// What a new character looks like, in the order of the client's message.
#[derive(Clone, Copy)]
struct Choice {
    heritage: u32,
    gender: u32,
    eyes: u32,
    nose: u32,
    mouth: u32,
    hair_color: u32,
    eye_color: u32,
    hair_style: u32,
    skin_hue: f64,
    hair_hue: f64,
    /// Styles and colors of the hat, shirt, trousers and shoes.
    clothes: [[u32; 2]; 4],
    clothing_hues: [f64; 4],
}

const CHOICE: Choice = Choice {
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
};

const NAKED: [[u32; 2]; 4] = [[u32::MAX, 0]; 4];
/// A hat, the second shirt, trousers and shoes.
const DRESSED: Choice = Choice {
    clothes: [[0, 2], [1, 93], [0, 2], [0, 93]],
    clothing_hues: [0.0, 1.0, 0.0, 0.0],
    ..CHOICE
};

impl Choice {
    fn message(self, account: &str, name: &str) -> Vec<u8> {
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
        data.extend([0; 9 * 4]); // Template, attributes and so on
        data.extend(55u32.to_le_bytes());
        data.extend([0; 55 * 4]); // Skills
        data.extend(string_bytes(name));
        data.extend([0; 4 * 4]);
        message(CHAR_GEN, &data)
    }
}

fn texture(old: u32, new: u32) -> Changes {
    Changes {
        textures: vec![(HEAD, old, new)],
        parts: Vec::new(),
    }
}

fn hair(bald: bool, setup_id: Option<u32>, head: u32) -> HairStyle {
    HairStyle {
        bald,
        setup_id,
        changes: Changes {
            textures: vec![(HEAD, 0x0500_0010, head + 0x0400_0000)],
            parts: vec![(HEAD, head)],
        },
    }
}

fn eyes(new: u32, new_if_bald: u32) -> Eyes {
    Eyes {
        changes: texture(0x0500_0020, new),
        changes_if_bald: texture(0x0500_0020, new_if_bald),
    }
}

fn table() -> LookTable {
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
        hats: vec![HAT],
        shirts: vec![0x1000_0001, SHIRT],
        trousers: vec![TROUSERS],
        shoes: vec![SHOES],
        clothing_colors: vec![2, 93],
    }
}

const CHEST: u8 = 9;
const LEG: u8 = 1;
const HAT: u32 = 0x1000_0002;
const SHIRT: u32 = 0x1000_0003;
const TROUSERS: u32 = 0x1000_0004;
const SHOES: u32 = 0x1000_0005;

/// Replaces a part, and a texture on it. It has two shades of each color.
fn garment(setup_id: u32, part: u8, model: u32, range: (u8, u8)) -> Clothing {
    let dye = |first| {
        vec![Dye {
            palettes: vec![first, first + 1],
            ranges: vec![range],
        }]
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
        ]
        .into(),
    }
}

fn tables() -> Tables {
    Tables {
        looks: [((UNDEAD, MALE), table())].into(),
        clothing: [
            (HAT, garment(SKELETON_SETUP, HEAD, 0x0100_0801, (72, 8))),
            // These fit the skeleton too, but don't say so.
            (SHIRT, garment(UNDEAD_SETUP, CHEST, 0x0100_0802, (40, 24))),
            (TROUSERS, garment(UNDEAD_SETUP, LEG, 0x0100_0803, (64, 8))),
            (SHOES, garment(UNDEAD_SETUP, LEG, 0x0100_0804, (80, 12))),
        ]
        .into(),
    }
}

/// A server that has the table for one heritage and gender.
fn server() -> (Server, Arc<FlakyStore>) {
    let store = Arc::new(FlakyStore::default());
    store.inner.set_look_tables(tables()).unwrap();
    (Server::with_store(store.clone()), store)
}

/// Create a character, whose account has the same name. Returns its ID.
async fn create(server: &Server, name: &str, choice: Choice) -> u32 {
    let mut player = server.log_in(name).await;
    let received = player.send(choice.message(name, name)).await;
    let list = roster(&received);
    list.characters.list[0].character_id.0
}

/// The character with this ID, if the client was told about it.
fn object(received: &[Received], id: u32) -> Option<ItemCreateObject> {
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
fn look(received: &[Received], id: u32) -> (ObjDesc, u32) {
    let object = object(received, id).expect("no such character");
    let setup = object.physics_description.setup_id.unwrap();
    (object.object_description, setup.0)
}

/// What a character looks like to itself when it enters.
async fn own_look(server: &Server, name: &str, choice: Choice) -> (ObjDesc, u32) {
    let id = create(server, name, choice).await;
    let received = server.log_in(name).await.enter(id).await;
    look(&received, id)
}

fn is_plain((look, setup): &(ObjDesc, u32)) -> bool {
    let changes = look.palette_count + look.texture_count + look.model_count;
    changes == 0 && look.palette.is_none() && *setup == UNDEAD_SETUP
}

#[tokio::test]
async fn players_look_the_way_they_chose_to_themselves_and_others() {
    let (server, _) = server();
    let watcher_id = server.add("watcher", "Watcher").await;
    let mut watcher = server.enter("watcher", watcher_id).await;

    let id = create(&server, "Bones", CHOICE).await;
    let mut player = server.log_in("Bones").await;
    let received = player.enter(id).await;

    // The same as on the creation screen: hair, eyes, nose and mouth, with the
    // skin, hair and eye colors. The client adds the types to the IDs.
    let palette = |palette, offset, num_colors| Subpalette {
        palette: DataId(palette),
        offset,
        num_colors,
    };
    let texture = |old, new| TextureMapChange {
        part_index: HEAD,
        old_tex_id: DataId(old),
        new_tex_id: DataId(new),
    };
    let expected = ObjDesc {
        version: 0x11,
        palette_count: 3,
        texture_count: 4,
        model_count: 1,
        palette: Some(DataId(0x7E)),
        subpalettes: vec![
            palette(0x101, 0, 24),
            palette(0x211, 24, 8),
            palette(0x301, 32, 8),
        ],
        tm_changes: vec![
            texture(0x10, 0x401),
            texture(0x20, 0x501),
            texture(0x30, 0x600),
            texture(0x40, 0x701),
        ],
        ap_changes: vec![AnimPartChange {
            part_index: HEAD,
            part_id: DataId(0x401),
        }],
    };
    assert_eq!(look(&received, id), (expected.clone(), SKELETON_SETUP));
    assert_eq!(look(&watcher.pushed(), id), (expected, SKELETON_SETUP));
}

/// The parts of a look with their models, its palettes with where they go, and
/// its textures, all as sent.
type Shown = (Vec<(u8, u32)>, Vec<(u32, u8, u8)>, Vec<(u8, u32, u32)>);

fn shown(look: &ObjDesc) -> Shown {
    let parts = look.ap_changes.iter();
    let palettes = look.subpalettes.iter();
    let textures = look.tm_changes.iter();
    (
        parts.map(|p| (p.part_index, p.part_id.0)).collect(),
        palettes
            .map(|p| (p.palette.0, p.offset, p.num_colors))
            .collect(),
        textures
            .map(|t| (t.part_index, t.old_tex_id.0, t.new_tex_id.0))
            .collect(),
    )
}

#[tokio::test]
async fn players_wear_the_clothes_that_they_chose() {
    let (server, _) = server();
    let watcher_id = server.add("watcher", "Watcher").await;
    let mut watcher = server.enter("watcher", watcher_id).await;
    let id = create(&server, "Bones", DRESSED).await;
    let mut player = server.log_in("Bones").await;
    let (own, setup) = look(&player.enter(id).await, id);
    assert_eq!(setup, SKELETON_SETUP);

    // As on the creation screen: hair, hat, trousers, shirt, shoes and face.
    // What's put on later replaces the same part and the same texture: the hat
    // covers the hair, and the shoes the legs.
    let expected = (
        vec![(HEAD, 0x801), (CHEST, 0x802), (LEG, 0x804)],
        vec![
            (0x8010, 72, 8),
            (0x8030, 64, 8),
            (0x8029, 40, 24),
            (0x8048, 80, 12),
            (0x101, 0, 24),
            (0x211, 24, 8),
            (0x301, 32, 8),
        ],
        vec![
            (HEAD, 0x10, 0x801),
            (CHEST, 0x10, 0x802),
            (LEG, 0x10, 0x804),
            (HEAD, 0x20, 0x501),
            (HEAD, 0x30, 0x600),
            (HEAD, 0x40, 0x701),
        ],
    );
    assert_eq!(shown(&own), expected);
    assert_eq!(look(&watcher.pushed(), id).0, own);
}

#[tokio::test]
async fn clothes_that_nobody_can_choose_arent_shown() {
    let (server, _) = server();
    let shirt = |style, color, hue| Choice {
        clothes: [NAKED[0], [style, color], [0, 2], NAKED[3]],
        clothing_hues: [0.0, hue, 0.0, 0.0],
        ..CHOICE
    };
    // There's no such shirt or color, no hue, and a shirt that isn't imported.
    let wrong = [
        shirt(2, 2, 0.5),
        shirt(1, 3, 0.5),
        shirt(1, 2, f64::NAN),
        shirt(1, 2, -1.0),
        shirt(0, 2, 0.5),
    ];
    for (index, choice) in wrong.into_iter().enumerate() {
        let name = format!("Wrong{}", char::from(b'a' + index as u8));
        let (look, _) = own_look(&server, &name, choice).await;
        let (parts, ..) = shown(&look);
        assert_eq!(parts, [(HEAD, 0x401), (LEG, 0x803)], "{index}");
    }
}

#[tokio::test]
async fn characters_enter_without_clothes_that_cant_be_loaded() {
    let (server, store) = server();
    let id = create(&server, "Bones", DRESSED).await;
    store.failing_clothing.store(true, Ordering::Relaxed);
    let mut player = server.log_in("Bones").await;
    let (look, _) = look(&player.enter(id).await, id);
    assert_eq!(shown(&look).0, [(HEAD, 0x401)]);
    assert!(player.log().contains("STORE_ERROR clothing"));
}

#[tokio::test]
async fn the_same_clothes_can_be_worn_in_two_places() {
    let (server, store) = server();
    let mut tables = tables();
    for table in tables.looks.values_mut() {
        table.shirts = vec![HAT];
    }
    store.inner.set_look_tables(tables).unwrap();
    let choice = Choice {
        clothes: [[0, 2], [0, 93], NAKED[2], NAKED[3]],
        ..CHOICE
    };
    let (look, _) = own_look(&server, "Bones", choice).await;
    let (_, palettes, _) = shown(&look);
    assert_eq!(palettes[0], (0x8018, 72, 8), "the color of the later one");
}

#[tokio::test]
async fn clothes_that_dont_fit_arent_shown() {
    let (server, store) = server();
    let mut tables = tables();
    let hat = garment(0x0200_0001, HEAD, 0x0100_0801, (72, 8));
    tables.clothing.insert(HAT, hat);
    store.inner.set_look_tables(tables).unwrap();
    let (look, _) = own_look(&server, "Bones", DRESSED).await;
    let (parts, palettes, textures) = shown(&look);
    // The hair instead of the hat, and the other clothes
    assert_eq!(parts, [(HEAD, 0x401), (CHEST, 0x802), (LEG, 0x804)]);
    assert!(palettes.iter().all(|(_, offset, _)| *offset != 72));
    assert!(textures.iter().all(|(.., new)| *new != 0x801));
}

#[tokio::test]
async fn a_body_can_have_other_parts_than_its_setup() {
    let (server, store) = server();
    let body = Changes {
        textures: vec![(9, 0x0500_0050, 0x0500_0051)],
        parts: vec![(HEAD, 0x0100_0900), (9, 0x0100_0901)],
    };
    let table = LookTable { body, ..table() };
    let looks = [((UNDEAD, MALE), table)].into();
    let clothing = Default::default();
    let tables = Tables { looks, clothing };
    store.inner.set_look_tables(tables).unwrap();
    let (look, _) = own_look(&server, "Bones", CHOICE).await;
    // The hair comes with another head.
    let parts = look.ap_changes.iter();
    let parts: Vec<_> = parts.map(|p| (p.part_index, p.part_id.0)).collect();
    assert_eq!(parts, [(9, 0x901), (HEAD, 0x401)]);
    assert_eq!(look.tm_changes[0].new_tex_id, DataId(0x51));
}

#[tokio::test]
async fn a_bald_head_has_its_own_eyes() {
    let (server, _) = server();
    let bald = Choice {
        hair_style: 0,
        ..CHOICE
    };
    let (look, setup) = own_look(&server, "Bald", bald).await;
    assert_eq!(look.tm_changes[1].new_tex_id, DataId(0x511));
    assert_eq!(setup, UNDEAD_SETUP, "it has no other body");
}

#[tokio::test]
async fn a_look_that_nobody_can_choose_isnt_shown() {
    let (server, _) = server();
    #[rustfmt::skip]
    let wrong = [
        Choice { eyes: 2, ..CHOICE },
        Choice { nose: 1, ..CHOICE },
        Choice { mouth: 2, ..CHOICE },
        Choice { hair_color: 2, ..CHOICE },
        Choice { eye_color: 2, ..CHOICE },
        Choice { hair_style: u32::MAX, ..CHOICE },
        Choice { skin_hue: f64::NAN, ..CHOICE },
        Choice { hair_hue: 1.5, ..CHOICE },
    ];
    for (index, choice) in wrong.into_iter().enumerate() {
        let name = format!("Wrong{}", char::from(b'a' + index as u8));
        let look = own_look(&server, &name, choice).await;
        assert!(is_plain(&look), "{index}: {look:?}");
    }
}

#[tokio::test]
async fn characters_without_looks_or_a_table_enter_as_before() {
    let (server, store) = server();
    let old = server.add("old", "Old").await;
    let received = server.log_in("old").await.enter(old).await;
    assert_eq!(look(&received, old).0.version, 0x11);
    assert_eq!(look(&received, old).0.model_count, 0);

    let id = create(&server, "Bones", CHOICE).await;
    store.failing_looks.store(true, Ordering::Relaxed);
    let mut player = server.log_in("Bones").await;
    assert!(is_plain(&look(&player.enter(id).await, id)));
    assert!(player.log().contains("STORE_ERROR look_table"));

    store.failing_looks.store(false, Ordering::Relaxed);
    store.inner.set_look_tables(Tables::default()).unwrap();
    let received = server.log_in("Bones").await.enter(id).await;
    assert!(is_plain(&look(&received, id)));
}

#[tokio::test]
async fn nobody_can_have_an_unknown_heritage_or_gender() {
    let (server, _) = server();
    for (heritage, gender) in [(0, 1), (14, 1), (1, 0), (1, 3), (u32::MAX, 1)] {
        let choice = Choice {
            heritage,
            gender,
            ..CHOICE
        };
        let mut player = server.log_in("odd").await;
        let received = player.send(choice.message("odd", "Odd")).await;
        assert_eq!(opcodes(&received), [CHAR_GEN_RESPONSE]);
        let response = only(&received, CHAR_GEN_RESPONSE);
        assert_eq!(response, CORRUPT.to_le_bytes(), "{heritage} {gender}");
    }
    let characters = server.store.list_characters("odd").await.unwrap();
    assert_eq!(characters, []);
}
