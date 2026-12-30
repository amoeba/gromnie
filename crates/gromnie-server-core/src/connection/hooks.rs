//! Showing the hooks of houses to the client, and checking what can hang there. Opening
//! them and moving items is as for other containers.
//!
//! What isn't said to be ACE's is what retail servers sent in January 2017.

use asheron_rs::enums::{
    AmmoType, EquipMask, HookAppraisalFlags, HookType, ItemType, ObjectDescriptionFlag,
    PhysicsState, Placement, PropertyBool, S2CMessage, Usable, WeenieError,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::messages::s2c::{ItemSetState, ItemUpdateObject, QualitiesUpdateBool};
use asheron_rs::types::{DataId, HookAppraisalProfile, ObjectId, PhysicsDesc, PublicWeenieDesc};

use super::Connection;
use super::inscriptions::{self, ItemSheet};
use super::items::{ANIMATION_FRAME, BURDEN, HOOK_TYPE, VALUE};
use super::npcs::{EFFECT_TABLE, ITEMS_CAPACITY, SCALE, USE_RADIUS};
use crate::fixtures::Fixture;
use crate::hooks::{CAPACITY, Hook};
use crate::items::definitions::Definition;
use crate::items::moves::Inventory;
use crate::items::{Item, Stack};
use crate::movement::INSTANCE_SEQUENCE;
use crate::ownership::Access;
use crate::protocol;
use crate::world::Door;
use crate::world::containers::Reached;
use crate::world::homes::{Home, Tenancy};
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
    state.set(PhysicsState::NO_DRAW, hung.is_hidden);
    state
}

/// How often `state` can have changed.
fn state_changes(hung: &Hung) -> u16 {
    hung.changes.wrapping_add(hung.turns)
}

/// Fill in what only hooks have. They look like what hangs there, and are called like it.
/// Its colors and textures come later: see `Connection::describe_fixture`.
pub(super) fn describe_hook(
    fixture: &Fixture,
    hook: Hook,
    hung: &Hung,
    body: &mut PhysicsDesc,
    desc: &mut PublicWeenieDesc,
) {
    body.state = state(hung);
    body.object_position_sequence = hung.changes;
    body.object_state_sequence = state_changes(hung);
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
    let is_hidden = ObjectDescriptionFlag::UI_HIDDEN;
    desc.behavior.set(is_hidden, hung.is_hidden);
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
    definition.hooks.map(HookType::from_bits_retain)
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
        let object = self.describe_fixture(fixture, Door::default(), tenancy, hung);
        let object = protocol::encode_message(&ItemUpdateObject {
            object_id: object.object_id,
            object_desc: object.object_description,
            physics_desc: object.physics_description,
            weenie_desc: object.weenie_description,
        });
        // Retail only sent the second when something was hung up.
        let mut outputs = match hung.item.is_some() || hung.is_hidden {
            true => self.build_hook_turned(fixture.id, hung),
            false => self.build_hook_state(fixture.id, hung),
        };
        let update = S2CMessage::ItemUpdateObject as u32;
        outputs.extend(self.build_object_message(update, &object));
        outputs
    }

    fn build_hook_state(&mut self, id: u32, hung: &Hung) -> Vec<Vec<u8>> {
        let state = protocol::encode_message(&ItemSetState {
            object_id: ObjectId(id),
            new_state: state(hung),
            object_instance_sequence: INSTANCE_SEQUENCE,
            object_state_sequence: state_changes(hung),
        });
        self.build_object_message(S2CMessage::ItemSetState as u32, &state)
    }

    /// Show the client that a hook is hidden, or isn't.
    pub(super) fn build_hook_turned(&mut self, id: u32, hung: &Hung) -> Vec<Vec<u8>> {
        let mut outputs = self.build_hook_state(id, hung);
        let flag = protocol::encode_message(&QualitiesUpdateBool {
            sequence: state_changes(hung) as u8,
            object_id: ObjectId(id),
            key: PropertyBool::UiHidden,
            value: hung.is_hidden,
        });
        outputs.extend(self.build_ui_message(S2CMessage::QualitiesUpdateBool as u32, &flag));
        outputs
    }

    /// Hide the empty hooks of a house, or show them. Retail didn't say anything about it.
    /// ACE does.
    pub(super) async fn hide_hooks(&mut self, home: &Home, hide: bool) -> Vec<Vec<u8>> {
        let access = &home.house.access;
        if access.hides_hooks == hide {
            return Vec::new();
        }
        let access = Access {
            hides_hooks: hide,
            ..access.clone()
        };
        self.change_access(home, access).await;
        self.drain_mailbox()
    }

    /// How many more items the house can have on its hooks, if the player looks at one.
    pub(super) fn hooks_left(&self) -> Option<usize> {
        self.presence.as_ref()?.hooks_left()
    }

    /// Tell the player if they reached the limit, or if they aren't there anymore. There
    /// were `before` left. The empty hooks are hidden then, or shown again. The owner can
    /// still show them at the limit, and had to in the captures to take something off.
    pub(super) async fn build_hook_limit(&mut self, before: Option<usize>) -> Vec<Vec<u8>> {
        let (error, hide) = match (before, self.hooks_left()) {
            (Some(1..), Some(0)) => (WeenieError::YouAreNowUsingMaxHooks, true),
            (Some(0), Some(1..)) => (WeenieError::YouAreNoLongerUsingMaxHooks, false),
            _ => return Vec::new(),
        };
        let mut outputs = self.build_error(error);
        let account = self.flow.account.clone().unwrap_or_default();
        if let Some(home) = self.world.home_of(&account) {
            outputs.extend(self.hide_hooks(&home, hide).await);
        }
        outputs
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use asheron_rs::enums::WeenieErrorWithString;
    use asheron_rs::messages::s2c::ItemCreateObject;
    use asheron_rs::readers::ACDataType;

    use super::super::fixtures::describe;
    use super::*;
    use crate::fixtures::temporary;
    use crate::items::definitions;
    use crate::looks::clothing::{Clothing, Color, Dye};
    use crate::looks::tables::Changes;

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

    /// An empty wall hook elsewhere that was hidden, and how the client was told about that,
    /// from the same. The owner's ID isn't the real one either.
    const HIDDEN: &str = "B9902B7B1100000081900000340000000601B9B2ACDCF242F628D842B85E0443F30435BF0000000000000000F30435BF2B0000348E0A00020000003F00000000010000000000000000000000A18000003A002032090057616C6C20486F6F6B00D625C0200002000095000000010A0000003000000000002041050001000050FFFFFFFF0200000000";
    const TURNED: &str = "04AB30DE781800000001000000";

    /// A Cloth Cap, too.
    const CAP: &str = "40B1047A110101017E00B905FA0600A30CC90E00810400000190020010000000670000000F004BA0029A3A42026B26439A19E5424CA8D0BE0000000000000000D2C669BF2B000034D300000200000000010000000000000000000000DE7900003A0020320900436C6F74682043617000D625C0200002000015000000010A0000003000000000002041110001000050FFFFFFFF0200000000";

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
        fixture
            .fixture(&Default::default(), &Default::default())
            .unwrap()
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

    fn definition(class: u32) -> Definition {
        let mut definitions = definitions::temporary().into_iter();
        definitions.find(|it| it.class == class).unwrap()
    }

    fn hung(definition: Definition) -> Hung {
        let item = Item {
            id: 0x8000_0001,
            stack: Stack::new(definition, 1).unwrap(),
            container: 0,
            place: 0,
        };
        Hung {
            item: Some(Arc::new(item)),
            changes: 1,
            ..Hung::default()
        }
    }

    /// The numbers are those of the client's data file.
    #[test]
    fn clothes_have_their_own_colors_and_textures() {
        let retail = read(CAP);
        let mut cap = definition(118);
        // This one was lighter than ours, and had another color.
        cap.burden = 12;
        (cap.palette_template, cap.shade) = (Some(16), Some(0.6));
        let dye = Dye {
            palettes: vec![0x0400_05BB, 0x0400_05BA, 0x0400_05B9, 0x0400_05B5],
            ranges: vec![(250, 6)],
        };
        let changes = Changes {
            textures: vec![(0, 0x0500_0CA3, 0x0500_0EC9)],
            parts: vec![(0, 0x0100_0481)],
        };
        let clothing = Clothing {
            fits: [(0x0200_00D3, changes)].into(),
            colors: [(
                16,
                Color {
                    icon: 0,
                    dyes: vec![dye],
                },
            )]
            .into(),
        };
        let look = clothing.describe(&cap);
        let hung = hung(cap);
        let mut fixture = hook(0x7B2B_3000);
        fixture.id = retail.object_id.0;
        let mut ours = describe(&fixture, Door::default(), &Tenancy::default(), &hung);
        ours.object_description = look.unwrap();
        ours.physics_description.position = retail.physics_description.position.clone();
        let desc = &mut ours.weenie_description;
        desc.header |= super::super::fixtures::OWNER;
        desc.owner_id = Some(ObjectId(0x5000_0001));
        compare(ours, retail);
    }

    #[test]
    fn a_hook_looks_like_what_hangs_there() {
        let retail = read(BUCKLER);
        let mut buckler = definition(44);
        // This one was made of something lighter.
        buckler.burden = 221;
        // The numbers are those of the client's data file.
        let dye = Dye {
            palettes: vec![0x0400_0BF4],
            ranges: vec![(0, 0)],
        };
        let changes = Changes {
            textures: vec![(0, 0x0500_0FD9, 0x0500_0FD8)],
            parts: vec![(0, 0x0100_0450)],
        };
        // Ours has another color.
        buckler.palette_template = Some(61);
        let clothing = Clothing {
            fits: [(0x0200_0162, changes)].into(),
            colors: [(
                61,
                Color {
                    icon: 0,
                    dyes: vec![dye],
                },
            )]
            .into(),
        };
        let look = clothing.describe(&buckler);
        let hung = hung(buckler);
        let mut fixture = hook(0x7B2B_3000);
        fixture.id = retail.object_id.0;
        let mut ours = describe(&fixture, Door::default(), &Tenancy::default(), &hung);
        ours.physics_description.position = retail.physics_description.position.clone();
        ours.object_description = look.unwrap();
        let desc = &mut ours.weenie_description;
        desc.header |= super::super::fixtures::OWNER;
        desc.owner_id = Some(ObjectId(0x5000_0001));
        compare(ours, retail);
    }

    #[test]
    fn hidden_hooks_look_as_in_retail() {
        let mut retail = read(HIDDEN);
        let mut fixture = hook(0x7B2B_3000);
        fixture.id = retail.object_id.0;
        let hung = Hung {
            is_hidden: true,
            ..Hung::default()
        };
        let mut ours = describe(&fixture, Door::default(), &Tenancy::default(), &hung);
        ours.physics_description.position = retail.physics_description.position.clone();
        retail.object_description = ours.object_description.clone();
        let desc = &mut ours.weenie_description;
        desc.header |= super::super::fixtures::OWNER;
        desc.owner_id = Some(ObjectId(0x5000_0001));
        compare(ours, retail);
        let flag = protocol::encode_message(&QualitiesUpdateBool {
            sequence: 4,
            object_id: ObjectId(0x78DE_30AB),
            key: PropertyBool::UiHidden,
            value: true,
        });
        let flag: String = flag.iter().map(|byte| format!("{byte:02X}")).collect();
        assert_eq!(flag, TURNED);
        assert_eq!(state(&hung).bits(), 0x34);
    }

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(WeenieError::YouHaveUsedAllTheHooks as u32, 0x469);
        assert_eq!(WeenieError::YouAreNowUsingMaxHooks as u32, 0x512);
        assert_eq!(WeenieError::YouAreNoLongerUsingMaxHooks as u32, 0x513);
        assert_eq!(WeenieError::HookItemNotUsableCannotOpen as u32, 0x54E);
        let others = WeenieErrorWithString::ItemUnusableOnHookCannotOpen;
        assert_eq!(others as u32, 0x4E8);
        let own = WeenieErrorWithString::ItemUnusableOnHookCanOpen;
        assert_eq!(own as u32, 0x4E9);
        assert_eq!(WeenieError::HookItemNotUsableCanOpen as u32, 0x54F);
        assert_eq!(protocol::GAME_ACTION_HOUSE_SET_HOOKS_VISIBILITY, 0x266);
        assert_eq!(S2CMessage::ItemUpdateObject as u32, 0xF7DB);
        assert_eq!(S2CMessage::ItemSetState as u32, 0xF74B);
    }
}
