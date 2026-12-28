//! Showing corpses to the client.

use asheron_rs::enums::{
    Command, ItemType, ObjectDescriptionFlag, PhysicsState, PropertyInt, PropertyString,
    RadarBehavior, Usable,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::PublicWeenieDesc;

use super::Connection;
use super::examine::{int, properties};
use super::fixtures::encode_pose;
use super::items::BURDEN;
use super::monsters::looks;
use super::npcs::{
    CONTAINERS_CAPACITY, Creature, ITEMS_CAPACITY, USABLE, USE_RADIUS, describe_creature,
};
use super::portals::MOVEMENT;
use crate::appearance::body_for;
use crate::protocol;
use crate::world::corpses::{Body, Corpse, USE_RADIUS as RADIUS};

/// Retail's number for all corpses, and what it said about each: it's the same in the
/// captures and in ACE World. ACE itself keeps the effects of the monster.
const CLASS: u32 = 21;
const ICON: u32 = 0x1070;
const SOUNDS: u32 = 0x2000_00C2;
const EFFECTS: u32 = 0x3400_006E;
const ITEMS: u8 = 120;
const PACKS: u8 = 10;
/// Without what's in it.
const WEIGHT: u16 = 6000;

fn describe(corpse: &Corpse) -> ItemCreateObject {
    let (looks, setup, motions, scale) = match &corpse.of {
        Body::Monster(monster) => (
            looks(monster),
            monster.setup,
            monster.motions,
            Some(monster.scale).filter(|scale| *scale != 1.0),
        ),
        Body::Player(_, appearance) => {
            let setup = appearance.setup;
            let body = body_for(setup.heritage_group, setup.gender);
            let look = appearance.look.as_deref();
            (
                appearance.description(),
                look.and_then(|look| look.setup_id)
                    .unwrap_or(setup.setup_id),
                look.and_then(|look| look.motion_table_id)
                    .unwrap_or(body.motion_table_id),
                body.scale(),
            )
        }
    };
    let mut object = describe_creature(Creature {
        id: corpse.id,
        class: CLASS,
        name: &corpse.name(),
        icon: ICON,
        looks,
        setup,
        motions,
        sounds: SOUNDS,
        effects: Some(EFFECTS),
        scale,
        position: &corpse.position,
        motions_before: 0,
        positions_before: 0,
        state: PhysicsState::ETHEREAL | PhysicsState::IGNORE_COLLISION | PhysicsState::GRAVITY,
        behavior: ObjectDescriptionFlag::OPENABLE
            | ObjectDescriptionFlag::STUCK
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::CORPSE,
        useability: Usable::SOURCE_VIEWED | Usable::SOURCE_REMOTE,
        use_radius: Some(RADIUS),
        radar: RadarBehavior::Undefined,
        radar_color: None,
    });
    let body = &mut object.physics_description;
    body.flags |= MOVEMENT;
    body.movement_buffer = Some(encode_pose(Command::Dead));
    body.autonomous = Some(false);
    // It fell before clients see it.
    body.object_movement_sequence = 1;
    body.object_server_control_sequence = 1;
    object.weenie_description = PublicWeenieDesc {
        header: ITEMS_CAPACITY | CONTAINERS_CAPACITY | USABLE | USE_RADIUS | BURDEN,
        type_: ItemType::CONTAINER,
        items_capacity: Some(ITEMS),
        container_capacity: Some(PACKS),
        radar_enum: None,
        // TODO: Retail added what's in it here too.
        burden: Some(WEIGHT),
        ..object.weenie_description
    };
    object
}

/// What retail said when someone examined one. In the captures from Solclaim, what was still
/// in it counted: `contents` is how much that weighs.
pub(super) fn describe_examined(corpse: &Corpse, contents: u32) -> ItemSetAppraiseInfo {
    let burden = u32::from(WEIGHT).saturating_add(contents);
    let ints = vec![
        (PropertyInt::Value, 0),
        (PropertyInt::EncumbranceVal, int(burden)),
    ];
    let killer = corpse.killer.iter();
    let killer = killer.map(|name| (PropertyString::LongDesc, format!("Killed by {name}.")));
    properties(corpse.id, ints, killer.collect())
}

impl Connection {
    pub(super) fn build_corpse(&mut self, corpse: &Corpse) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&describe(corpse));
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use asheron_rs::enums::{Gender, HeritageGroup};
    use asheron_rs::readers::ACDataType;
    use asheron_rs::types::DataId;

    use super::*;
    use crate::appearance::{Appearance, CharacterSetup};
    use crate::looks::tables::{Look, plain_description};
    use crate::monsters::temporary;
    use crate::movement::Position;

    /// The corpse of a Drudge Skulker in the retail captures, without the opcode.
    const CAPTURED: &str = "449E82C6110100006C0F710F0000000083980100140400000C00000000003D000200000011000000000000002900B1A9C9320A439609844026CB9D42674591BE0000000000000080B27A75BF08000009C20000206E000034DD0700023333733F0000010000000000000001000000000000000000360020001800436F72707365206F662044727564676520536B756C6B65720000150070100002000015200000780A3000000000000040FC17";

    /// In the captures, those of players differ only in how they look.
    #[test]
    fn corpses_of_players_look_like_them() {
        let setup = CharacterSetup::from_raw(HeritageGroup::Lugian as u32, Gender::Male as u32);
        let mut corpse = Corpse {
            id: 0x6100_0000,
            position: Position::HOLTBURG,
            of: Body::Player("Ari".into(), setup.into()),
            killer: Some("Tan Rat".into()),
        };
        let plain = describe(&corpse);
        assert_eq!(plain.weenie_description.name, "Corpse of Ari");
        let body = &plain.physics_description;
        assert_eq!(body.scale, Some(1.3));
        assert_eq!(body.setup_id, Some(DataId(setup.setup_id)));
        assert_eq!(body.motion_id, Some(DataId(0x0900_0216)));
        let look = Look {
            setup_id: Some(0x0200_1234),
            motion_table_id: Some(0x0900_1234),
            description: plain_description(),
        };
        let look = Some(Arc::new(look));
        corpse.of = Body::Player("Ari".into(), Appearance { setup, look });
        let body = describe(&corpse).physics_description;
        assert_eq!(body.setup_id, Some(DataId(0x0200_1234)));
        assert_eq!(body.motion_id, Some(DataId(0x0900_1234)));
    }

    #[test]
    fn corpses_look_as_in_retail() {
        let bytes: Vec<u8> = (0..CAPTURED.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&CAPTURED[at..at + 2], 16).unwrap())
            .collect();
        let retail = ItemCreateObject::read(&mut Cursor::new(&bytes)).unwrap();
        let [mut drudge, ..] = temporary();
        drudge.idles.clear();
        let monster = drudge.monster().unwrap();
        let corpse = Corpse {
            id: retail.object_id.0,
            position: monster.position,
            of: Body::Monster(Arc::new(monster)),
            killer: None,
        };
        let mut ours = describe(&corpse);
        // It was somewhere else, and had something in it. Each server counts how often
        // it created an object, too.
        let (body, theirs) = (&mut ours.physics_description, &retail.physics_description);
        body.position = theirs.position.clone();
        body.object_instance_sequence = theirs.object_instance_sequence;
        ours.weenie_description.burden = retail.weenie_description.burden;
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
    }
}
