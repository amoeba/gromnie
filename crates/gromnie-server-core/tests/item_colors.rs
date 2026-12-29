//! Integration tests for the colors, textures and models of items that are held, carried,
//! shot or on the ground. The numbers are those that retail servers sent.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::atomic::Ordering;

use asheron_rs::enums::{EquipMask, GameAction};
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::ObjDesc;
use common::items::*;
use common::*;
use gromnie_server_core::looks::clothing::{Clothing, Color, Dye};
use gromnie_server_core::looks::tables::{Changes, Tables};
use gromnie_server_core::store::MemoryStore;

/// Training Shortbow, and its clothing in the client's data file
const BOW: u32 = 12741;
const BOW_CLOTHING: u32 = 0x1000_0130;

/// The same for a Spine Glaive
const GLAIVE: u32 = 31779;
const GLAIVE_CLOTHING: u32 = 0x1000_0626;

/// Say that the client has loaded the world.
fn loaded() -> Vec<u8> {
    let kind = GameAction::CharacterLoginCompleteNotification as u32;
    game_action(kind, &[])
}

/// What that file has about the bow, but only its last two parts.
fn tables() -> Tables {
    let changes = Changes {
        textures: vec![(8, 0x0500_0294, 0x0500_0294)],
        parts: vec![(7, 0x0100_0863), (8, 0x0100_0864)],
    };
    let dye = |palette| Color {
        icon: 0,
        dyes: vec![Dye {
            palettes: vec![palette],
            ranges: vec![(0, 0)],
        }],
    };
    let bow = Clothing {
        fits: [(0x0200_0129, changes)].into(),
        colors: [(4, dye(0x0400_0BF6)), (20, dye(0x0400_0BF0))].into(),
    };
    Tables {
        clothing: [(BOW_CLOTHING, bow)].into(),
        ..Tables::default()
    }
}

/// The palettes, with the one that they change first, the textures and the models.
type Look = (Option<u32>, Vec<(u32, u8, u8)>, Vec<u32>, Vec<u32>);

fn look(desc: &ObjDesc) -> Look {
    let palettes = desc.subpalettes.iter();
    let palettes = palettes.map(|it| (it.palette.0, it.offset, it.num_colors));
    (
        desc.palette.as_ref().map(|it| it.0),
        palettes.collect(),
        desc.tm_changes.iter().map(|it| it.new_tex_id.0).collect(),
        desc.ap_changes.iter().map(|it| it.part_id.0).collect(),
    )
}

/// What the client was told about this item, if it was told what that looks like.
fn seen(received: &[Received], id: u32) -> Option<Look> {
    let objects = received.iter().filter(|(it, _)| *it == CREATE_OBJECT);
    let mut objects = objects.map(|(_, payload)| read::<ItemCreateObject>(payload));
    let object = objects.find(|it| it.object_id.0 == id)?;
    Some(look(&object.object_description))
}

fn olive() -> Option<Look> {
    let palettes = vec![(0xBF6, 0, 0)];
    Some((Some(0xBEF), palettes, vec![0x294], vec![0x863, 0x864]))
}

#[tokio::test]
async fn a_bow_has_its_colors_wherever_it_is() {
    let store = MemoryStore::new();
    store.set_look_tables(tables()).unwrap();
    let test = Test::with_store(store).await;
    let bow = test.give(BOW, 1).await;
    let mut alice = test.server.log_in("alice").await;
    let received = alice.enter(test.ari).await;
    assert_eq!(seen(&received, bow), olive(), "in her pack");
    alice.send(loaded()).await;

    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.send(loaded()).await;
    alice.pushed();
    bob.pushed();
    tell(&mut alice, wear(bow, EquipMask::MISSILE_WEAPON)).await;
    assert_eq!(seen(&bob.pushed(), bow), olive(), "in her hand");
    tell(&mut alice, put(bow, test.ari, 0)).await;
    bob.pushed();
    tell(&mut alice, drop_item(bow)).await;
    assert_eq!(seen(&bob.pushed(), bow), olive(), "on the ground");
}

#[tokio::test]
async fn items_are_plain_until_the_operator_imports_looks() {
    let test = Test::new().await;
    let bow = test.give(BOW, 1).await;
    let plain = Some((None, vec![], vec![], vec![]));
    let mut alice = test.server.log_in("alice").await;
    assert_eq!(seen(&alice.enter(test.ari).await, bow), plain);
    alice.log_off().await;
    test.server.wait(60);
    test.store.inner.set_look_tables(tables()).unwrap();
    // It doesn't need a restart then, as the world had none yet.
    let mut alice = test.server.log_in("alice").await;
    assert_eq!(seen(&alice.enter(test.ari).await, bow), olive());
}

#[tokio::test]
async fn a_store_that_fails_only_leaves_out_the_colors() {
    let store = MemoryStore::new();
    store.set_look_tables(tables()).unwrap();
    let test = Test::with_store(store).await;
    let bow = test.give(BOW, 1).await;
    test.store.failing_clothing.store(true, Ordering::Relaxed);
    let mut alice = test.server.log_in("alice").await;
    let received = alice.enter(test.ari).await;
    assert_eq!(seen(&received, bow), Some((None, vec![], vec![], vec![])));
    assert!(alice.log().contains("STORE_ERROR clothing"));
    test.store.failing_clothing.store(false, Ordering::Relaxed);
    let bo = test.server.add("bob", "Bo").await;
    let mut bob = test.server.enter("bob", bo).await;
    bob.send(loaded()).await;
    bob.pushed();
    tell(&mut alice, drop_item(bow)).await;
    assert_eq!(seen(&bob.pushed(), bow), olive());
}

#[tokio::test]
async fn a_spine_glaive_names_the_palette_that_its_colors_replace() {
    // Its feathers, shaft and wraps, for wood. Retail sent this 17 times on one server.
    let palettes = [(0x1E9C, 1, 100), (0x1EA1, 101, 100), (0x1E9F, 201, 55)];
    let dyes = palettes.map(|(palette, offset, length)| Dye {
        palettes: vec![0x0400_0000 | palette],
        ranges: vec![(offset, length)],
    });
    let changes = Changes {
        textures: vec![(0, 0x0500_2BF9, 0x0500_2BF9)],
        parts: vec![(0, 0x0100_3C26)],
    };
    let color = Color {
        icon: 0x0600_60E3,
        dyes: dyes.into(),
    };
    let glaive = Clothing {
        fits: [(0x0200_144A, changes)].into(),
        colors: [(4, color)].into(),
    };
    let store = MemoryStore::new();
    let clothing = [(GLAIVE_CLOTHING, glaive)].into();
    let tables = Tables {
        clothing,
        ..Tables::default()
    };
    store.set_look_tables(tables).unwrap();
    let test = Test::with_store(store).await;
    let glaive = test.give(GLAIVE, 1).await;
    let mut alice = test.server.log_in("alice").await;
    let received = alice.enter(test.ari).await;
    let expected = (Some(0x1E9C), palettes.into(), vec![0x2BF9], vec![0x3C26]);
    assert_eq!(seen(&received, glaive), Some(expected));
}
