//! Showing the hooks of houses to the client, and checking what can hang there. Opening
//! them and moving items is as for other containers.
//!
//! What isn't said to be ACE's is what retail servers sent in January 2017.

use asheron_rs::enums::{
    AmmoType, EquipMask, HookAppraisalFlags, HookType, ItemType, ObjectDescriptionFlag,
    PhysicsState, Placement, S2CMessage, Usable, WeenieError,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::{ItemSetState, ItemUpdateObject};
use asheron_rs::types::{DataId, HookAppraisalProfile, ObjectId, PhysicsDesc, PublicWeenieDesc};

use super::Connection;
use super::fixtures::describe;
use super::inscriptions::{self, ItemSheet};
use super::items::{ANIMATION_FRAME, BURDEN, HOOK_TYPE, VALUE};
use super::npcs::{EFFECT_TABLE, ITEMS_CAPACITY, SCALE, USE_RADIUS};
use crate::fixtures::Fixture;
use crate::hooks::{CAPACITY, Hook};
use crate::items::definitions::Definition;
use crate::items::moves::Inventory;
use crate::items::{Item, Stack};
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol;
use crate::world::Door;
use crate::world::containers::Reached;
use crate::world::homes::Tenancy;
use crate::world::hooks::Hung;

/// A PublicWeenieDesc says which kinds of items a hook takes: from ACProtocol's
/// protocol.xml.
const HOOK_ITEM_TYPES: u32 = 0x2000_0000;
/// ACE's IdentifyResponseFlags.HookProfile
const HOOK_PROFILE: u32 = 0x40;

const EFFECTS: u32 = 0x3400_002B;
const EMPTY_SCALE: f32 = 0.5;

fn state(hung: &Hung) -> PhysicsState {
    let is_empty = hung.item.is_none();
    let mut state = PhysicsState::IGNORE_COLLISION;
    state.set(PhysicsState::ETHEREAL, is_empty);
    state
}

/// Fill in what only hooks have. They look like what hangs there, and are called like it.
///
/// TODO: retail also showed the item's colors and textures.
pub(super) fn describe_hook(
    fixture: &Fixture,
    hook: Hook,
    hung: &Hung,
    body: &mut PhysicsDesc,
    desc: &mut PublicWeenieDesc,
) {
    body.state = state(hung);
    body.object_position_sequence = hung.changes;
    body.object_state_sequence = hung.changes;
    body.flags |= EFFECT_TABLE;
    let (mut effects, mut scale) = (Some(EFFECTS), Some(EMPTY_SCALE));
    let mut burden = fixture.burden;
    if let Some(stack) = hung.stack() {
        let item = &stack.definition;
        body.flags |= ANIMATION_FRAME;
        // Of our items, all have this one.
        body.animation_frame = Some(Placement::Hook as u32);
        body.setup_id = Some(DataId(item.setup_id));
        (effects, scale) = (item.effects.or(effects), item.scale);
        desc.name = item.name.clone();
        burden = burden.saturating_add(stack.burden());
    }
    body.physics_script_id = effects.map(DataId);
    if scale.is_some() {
        body.flags |= SCALE;
        body.scale = scale;
    }
    desc.header |= ITEMS_CAPACITY | VALUE | USE_RADIUS | BURDEN | HOOK_ITEM_TYPES | HOOK_TYPE;
    desc.type_ = ItemType::CONTAINER;
    desc.behavior |= ObjectDescriptionFlag::OPENABLE;
    desc.items_capacity = Some(CAPACITY.items);
    desc.useability = Some(Usable::SOURCE_VIEWED | Usable::SOURCE_REMOTE);
    desc.value = Some(fixture.value);
    desc.burden = Some(u16::try_from(burden).unwrap_or(u16::MAX));
    // All of them
    desc.hook_item_types = Some(ItemType::from_bits_retain(u32::MAX));
    desc.hook_type = Some(hook.kind);
}

/// Which hooks an item can hang on. The client refuses all others by itself.
pub(super) fn hook_type(definition: &Definition) -> Option<HookType> {
    let hooks = u16::try_from(definition.hooks?).ok()?;
    Some(HookType::from_bits_retain(hooks))
}

/// Whether an item can go into what the player looks into, if that's a hook.
///
/// ACE never checks its type, as clients already do. The one for all other hooks being in
/// use is retail's.
pub(super) fn check_hook(
    to: &Reached,
    contents: &Inventory,
    item: &Item,
) -> Result<(), WeenieError> {
    let Some((hook, left)) = to.hook else {
        return Ok(());
    };
    let item = &item.stack.definition;
    if item.is_attuned() {
        Err(WeenieError::AttunedItem)
    } else if !hook.takes(item) {
        Err(WeenieError::ItemIsWrongTypeForHook)
    } else if left == 0 && contents.items().is_empty() {
        Err(WeenieError::YouHaveUsedAllTheHooks)
    } else {
        Ok(())
    }
}

/// What a hook says before what's on it. Nothing without an owner, as in ACE.
pub(super) fn owned_by(tenancy: &Tenancy) -> String {
    let owner = tenancy.home.as_ref();
    let owner = owner.map(|home| format!("This hook is owned by {}. ", home.house.owner_name));
    owner.unwrap_or_default()
}

/// A hook with something on it: that's described, and the hook only says whose it is.
pub(super) fn describe_examined(
    fixture: &Fixture,
    tenancy: &Tenancy,
    stack: &Stack,
    sheet: ItemSheet,
) -> ItemSetAppraiseInfo {
    let definition = &stack.definition;
    let about = definition.description.as_ref().unwrap_or(&definition.name);
    let about = format!("{}It contains: \n{about}", owned_by(tenancy));
    let sheet = ItemSheet {
        description: Some(about),
        ..sheet
    };
    let mut info = inscriptions::describe(fixture.id, sheet);
    let behavior = ObjectDescriptionFlag::from_bits_retain(definition.behavior);
    let mut flags = HookAppraisalFlags::empty();
    let can_inscribe = behavior.contains(ObjectDescriptionFlag::INSCRIBABLE);
    flags.set(HookAppraisalFlags::INSCRIBABLE, can_inscribe);
    info.hook_profile = Some(HookAppraisalProfile {
        flags,
        valid_locations: EquipMask::from_bits_retain(definition.slots.unwrap_or_default()),
        ammo_type: AmmoType::empty(),
    });
    info.flags |= HOOK_PROFILE;
    info
}

impl Connection {
    /// Something else hangs on a hook now, or nothing.
    pub(super) fn build_hook(
        &mut self,
        fixture: &Fixture,
        tenancy: &Tenancy,
        hung: &Hung,
    ) -> Vec<Vec<u8>> {
        let state = protocol::encode_message(&ItemSetState {
            object_id: ObjectId(fixture.id),
            new_state: state(hung),
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_state_sequence: hung.changes,
        });
        let object = describe(fixture, Door::default(), tenancy, hung);
        let object = protocol::encode_message(&ItemUpdateObject {
            object_id: object.object_id,
            object_desc: object.object_description,
            physics_desc: object.physics_description,
            weenie_desc: object.weenie_description,
        });
        let mut outputs = self.build_object_message(S2CMessage::ItemSetState as u32, &state);
        let update = S2CMessage::ItemUpdateObject as u32;
        outputs.extend(self.build_object_message(update, &object));
        outputs
    }

    /// How many more items the house can have on its hooks, if the player looks at one.
    pub(super) fn hooks_left(&self) -> Option<usize> {
        self.presence.as_ref()?.hooks_left()
    }

    /// Tell the player if they reached the limit, or if they aren't there anymore. There
    /// were `before` left.
    ///
    /// TODO: retail also hid all empty hooks while it was reached.
    pub(super) fn build_hook_limit(&mut self, before: Option<usize>) -> Vec<Vec<u8>> {
        match (before, self.hooks_left()) {
            (Some(1..), Some(0)) => self.build_error(WeenieError::YouAreNowUsingMaxHooks),
            (Some(0), Some(1..)) => self.build_error(WeenieError::YouAreNoLongerUsingMaxHooks),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use asheron_rs::enums::WeenieErrorWithString;
    use asheron_rs::messages::s2c::ItemCreateObject;
    use asheron_rs::readers::ACDataType;

    use super::*;
    use crate::fixtures::temporary;
    use crate::items::definitions;

    /// Hooks of Evensong Settlement in the retail captures, without the opcode: on a wall,
    /// on the floor, on the ceiling and in the yard. Nothing was on them.
    const EMPTY: [&str; 4] = [
        "00302B7B1100000081900000140000000201B3B2CB210B42047619430000EF4296DCD0BE000000000000000026BB693F2B0000348E0A00020000003F00000000010000000000000000000000026800003A002030090057616C6C20486F6F6B00D625C0200002000015000000010A00000030000000000020410500FFFFFFFF0200000000",
        "B7302B7B1100000081900000140000000201B3B2DEC203423B7F1B433333E842B5DBB6BE0000000000000000D51D6FBF2B0000348D0A00020000003F00000000010000000000000000000000696600003A0020300A00466C6F6F7220486F6F6BB12DC0200002000015000000010A00000030000000000020410500FFFFFFFF0100000000",
        "B5302B7B1100000081900000140000000201B3B25DBE0242C12A1B433333F542CBDAB6BE2EFA0E3B37F7BA3BB91C6FBF2B0000348C0A00020000003F00000000010000000000000000000000696600003A0020300C004365696C696E6720486F6F6B0000B22DC0200002000015000000010A00000030000000000020410500FFFFFFFF0400000000",
        "E9302B7B1100000081900000140000001F00B3B23402B64221D017436626E84262836C3F000000000000000004EFC33E2B0000348D0A00020000003F00000000020000000000000000000000696600003A00203009005961726420486F6F6B008731C0200002000015000000010A00000030000000000020410500FFFFFFFF0800000000",
    ];

    /// A Buckler on a wall hook elsewhere, from the same. The owner's ID isn't the real one.
    const BUCKLER: &str = "F630CF7711010101EF0BF40B000000D90FD80F00500400008190020010000000670000002401F37C316805434861194366E68C42000000000000000000000000000080BF2B000034620100020000003F000000000100000000000000000000003B1E00003A00203207004275636B6C6572000000D625C0200002000015000000010A0000003000000000002041E20001000050FFFFFFFF0200000000";

    fn read(hex: &str) -> ItemCreateObject {
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        ItemCreateObject::read(&mut Cursor::new(&bytes)).unwrap()
    }

    fn hook(id: u32) -> Fixture {
        let mut fixtures = temporary().into_iter();
        let fixture = fixtures.find(|it| it.id == id).unwrap();
        fixture.fixture(&Default::default()).unwrap()
    }

    /// Each server counts how often it changed an object, so those numbers are made the
    /// same.
    fn compare(mut ours: ItemCreateObject, retail: ItemCreateObject) {
        let theirs = &retail.physics_description;
        let body = &mut ours.physics_description;
        body.object_position_sequence = theirs.object_position_sequence;
        body.object_state_sequence = theirs.object_state_sequence;
        body.object_instance_sequence = theirs.object_instance_sequence;
        assert_eq!(format!("{ours:#?}"), format!("{retail:#?}"));
    }

    #[test]
    fn empty_hooks_look_as_in_retail() {
        for hex in EMPTY {
            let mut retail = read(hex);
            let fixture = hook(retail.object_id.0);
            let none = (Tenancy::default(), Hung::default());
            let mut ours = describe(&fixture, Door::default(), &none.0, &none.1);
            // The one on the ceiling is tilted by less than a degree.
            let frame = |it: &mut ItemCreateObject| {
                let position = it.physics_description.position.as_mut().unwrap();
                let turn = &mut position.frame.orientation;
                assert!(turn.x.abs() < 0.01 && turn.y.abs() < 0.01);
                (turn.x, turn.y) = (0.0, 0.0);
                turn.w = (turn.w * 1e4).round();
                turn.z = (turn.z * 1e4).round();
            };
            frame(&mut retail);
            frame(&mut ours);
            compare(ours, retail);
        }
    }

    #[test]
    fn a_hook_looks_like_what_hangs_there() {
        let mut retail = read(BUCKLER);
        let mut fixture = hook(0x7B2B_3000);
        let mut buckler = definitions::temporary().into_iter();
        let mut buckler = buckler.find(|it| it.class == 44).unwrap();
        // This one was made of something lighter.
        buckler.burden = 221;
        let item = Item {
            id: 0x8000_0001,
            stack: Stack::new(buckler, 1).unwrap(),
            container: 0,
            place: 0,
        };
        let hung = Hung {
            item: Some(Arc::new(item)),
            changes: 1,
        };
        fixture.id = retail.object_id.0;
        let mut ours = describe(&fixture, Door::default(), &Tenancy::default(), &hung);
        ours.physics_description.position = retail.physics_description.position.clone();
        retail.object_description = ours.object_description.clone();
        let desc = &mut ours.weenie_description;
        desc.header |= super::super::fixtures::OWNER;
        desc.owner_id = Some(ObjectId(0x5000_0001));
        compare(ours, retail);
    }

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(WeenieError::YouHaveUsedAllTheHooks as u32, 0x469);
        assert_eq!(WeenieError::YouAreNowUsingMaxHooks as u32, 0x512);
        assert_eq!(WeenieError::YouAreNoLongerUsingMaxHooks as u32, 0x513);
        assert_eq!(WeenieError::HookItemNotUsableCannotOpen as u32, 0x54E);
        let others = WeenieErrorWithString::ItemUnusableOnHookCannotOpen;
        assert_eq!(others as u32, 0x4E8);
        assert_eq!(S2CMessage::ItemUpdateObject as u32, 0xF7DB);
        assert_eq!(S2CMessage::ItemSetState as u32, 0xF74B);
    }
}
