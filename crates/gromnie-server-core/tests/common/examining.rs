//! Examining items.

use std::collections::BTreeMap;

use asheron_rs::enums::{
    GameAction, GameEvent, PropertyFloat, PropertyInt, PropertyString, WeaponType,
};
use asheron_rs::gameactions::ItemAppraise;
use asheron_rs::gameevents::{ItemQueryItemManaResponse, ItemSetAppraiseInfo};
use asheron_rs::types::ObjectId;
use gromnie_server_core::protocol::encode_message;

use super::allegiance::events;
use super::items::{action, read};
use super::*;

// Which parts a response has, from the masks in asheron-rs's protocol.xml.
const INTS: u32 = 0x1;
const FLOATS: u32 = 0x4;
const STRINGS: u32 = 0x8;
const WEAPON: u32 = 0x20;

/// The payload of the only event, which has to be this one.
pub fn event(received: &[Received], expected: GameEvent) -> &[u8] {
    let [(GAME_EVENT, payload)] = received else {
        panic!("{received:?}");
    };
    assert_eq!(payload[8..12], (expected as u32).to_le_bytes());
    &payload[12..]
}

/// What a player sees of an item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub success: bool,
    pub flags: u32,
    pub ints: BTreeMap<u32, i32>,
    pub floats: BTreeMap<u32, f64>,
    pub strings: BTreeMap<u32, String>,
    pub spells: Vec<u16>,
}

impl Seen {
    pub fn new(ints: &[(PropertyInt, i32)], strings: &[(PropertyString, &str)]) -> Self {
        let string_flag = if strings.is_empty() { 0 } else { STRINGS };
        let strings = strings.iter().map(|(k, v)| (k.clone() as u32, (*v).into()));
        Self {
            success: true,
            flags: INTS | string_flag,
            ints: ints.iter().map(|(k, v)| (k.clone() as u32, *v)).collect(),
            strings: strings.collect(),
            ..Self::default()
        }
    }

    /// The same for a weapon of this kind, with the `AttackType`s that it has.
    pub fn weapon(mut self, kind: WeaponType, attacks: i32) -> Self {
        self.flags |= FLOATS | WEAPON;
        self.ints
            .insert(PropertyInt::WeaponType as u32, kind as i32);
        self.ints.insert(PropertyInt::AttackType as u32, attacks);
        self.floats.insert(PropertyFloat::WeaponDefense as u32, 1.0);
        self
    }
}

/// Everything that a player is told about an item.
pub async fn appraise(player: &mut Player, item: u32) -> ItemSetAppraiseInfo {
    let appraise = ItemAppraise {
        object_id: ObjectId(item),
    };
    let ask = game_action(GameAction::ItemAppraise as u32, &encode_message(&appraise));
    let received = player.send(ask).await;
    let info: ItemSetAppraiseInfo = read(event(&received, GameEvent::ItemSetAppraiseInfo));
    assert_eq!(info.object_id, ObjectId(item));
    info
}

pub async fn examine(player: &mut Player, item: u32) -> Seen {
    let info = appraise(player, item).await;
    let ints = info.int_properties.into_iter().flat_map(|t| {
        assert_eq!(t.max_size, 16, "as in retail");
        t.table
    });
    let strings = info.string_properties.into_iter().flat_map(|t| {
        assert_eq!(t.max_size, 8, "as in retail");
        t.table
    });
    let floats = info.float_properties.into_iter().flat_map(|t| {
        assert_eq!(t.max_size, 8, "as in retail");
        t.table
    });
    let spells = info.spell_book.into_iter().flat_map(|book| book.list);
    Seen {
        success: info.success,
        flags: info.flags,
        ints: ints.map(|(k, v)| (k as u32, v)).collect(),
        floats: floats.map(|(k, v)| (k as u32, v)).collect(),
        strings: strings.map(|(k, v)| (k as u32, v)).collect(),
        spells: spells.map(|spell| spell.id.0).collect(),
    }
}

pub const VALUE: PropertyInt = PropertyInt::Value;
pub const BURDEN: PropertyInt = PropertyInt::EncumbranceVal;

/// How much mana the player sees that an item has left.
pub async fn mana_of(player: &mut Player, item: u32) -> i32 {
    let seen = examine(player, item).await;
    seen.ints[&(PropertyInt::ItemCurMana as u32)]
}

/// Ask how much mana an item has left, as clients do about what the player selected.
pub fn query(item: u32) -> Vec<u8> {
    action(GameAction::ItemQueryItemMana, &[item])
}

/// The items that the client was told about, and which part of their mana they have.
pub fn share(received: &[Received]) -> Vec<(u32, f32)> {
    let answers = events(received, GameEvent::ItemQueryItemManaResponse as u32);
    let answers = answers.iter().map(|it| read(it));
    let answers = answers.map(|it: ItemQueryItemManaResponse| (it.object_id.0, it.mana));
    answers.collect()
}
