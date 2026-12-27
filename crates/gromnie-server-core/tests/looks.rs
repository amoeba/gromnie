//! Integration tests for what characters look like.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use asheron_rs::enums::CharacterErrorType;
use asheron_rs::types::{AnimPartChange, DataId, ObjDesc, Subpalette, TextureMapChange};
use common::looks::*;
use common::*;
use gromnie_server_core::looks::tables::{Changes, LookTable, Tables};
use gromnie_server_core::npcs::{NpcRecord, temporary};
use gromnie_server_core::store::MemoryStore;

const ENTER_GAME_GENERIC: [u8; 4] = (CharacterErrorType::EnterGameGeneric as u32).to_le_bytes();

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

/// NPCs have no looks of their own yet, so the tables mustn't change them.
#[tokio::test]
async fn npcs_look_the_same_with_and_without_a_table() {
    let [npc, ..] = temporary();
    let npc = NpcRecord {
        heritage: UNDEAD,
        gender: MALE,
        ..npc
    };
    let mut seen = Vec::new();
    for tables in [Tables::default(), tables()] {
        let store = MemoryStore::new().with_npcs(vec![npc.clone()]);
        store.set_look_tables(tables).unwrap();
        let server = Server::with_store(Arc::new(store));
        let id = create(&server, "ari", DRESSED).await;
        let received = server.log_in("ari").await.enter(id).await;
        assert!(is_plain(&look(&received, npc.id)));
        seen.push((
            is_plain(&look(&received, id)),
            object(&received, npc.id).map(|npc| format!("{npc:?}")),
        ));
    }
    assert!(seen[0].0 && !seen[1].0, "only the player has a look");
    assert_eq!(seen[0].1, seen[1].1);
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

    // Hair, trousers, shirt, hat, shoes and face. What's put on later replaces
    // the same part and the same texture: the hat covers the hair, and the shoes
    // the legs.
    let expected = (
        vec![(CHEST, 0x802), (HEAD, 0x801), (LEG, 0x804)],
        vec![
            (0x8030, 64, 8),
            (0x8029, 40, 24),
            (0x8010, 72, 8),
            (0x8048, 80, 12),
            (0x101, 0, 24),
            (0x211, 24, 8),
            (0x301, 32, 8),
        ],
        vec![
            (CHEST, 0x10, 0x802),
            (HEAD, 0x10, 0x801),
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

/// As if the store couldn't load the character itself.
#[tokio::test]
async fn nobody_enters_with_a_look_that_fails_to_load() {
    let (server, store) = server();
    let id = create(&server, "Bones", DRESSED).await;
    for (failing, line) in [
        (&store.failing_clothing, "STORE_ERROR clothing"),
        (&store.failing_looks, "STORE_ERROR look_table"),
    ] {
        failing.store(true, Ordering::Relaxed);
        let mut player = server.log_in("Bones").await;
        let received = player.enter(id).await;
        assert!(!entered(&received));
        assert_eq!(only(&received, CHARACTER_ERROR), ENTER_GAME_GENERIC);
        assert!(player.log().contains(line));
        failing.store(false, Ordering::Relaxed);
        // The same client can try again.
        let (look, _) = look(&player.enter(id).await, id);
        assert_eq!(shown(&look).0.len(), 3);
        player.log_off().await;
        server.wait(60);
    }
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
    assert_eq!(palettes[0], (0x8010, 72, 8), "the color of the later one");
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
