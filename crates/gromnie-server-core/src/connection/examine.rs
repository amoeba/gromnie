//! Examining: what the client is told about whom it asked about, and the
//! options for it.

use std::collections::HashMap;
use std::hash::Hash;

use asheron_rs::enums::{
    CharacterOptions1, CharacterOptions2, ChatFragmentType, CreatureType, GameEvent, HeritageGroup,
    PropertyBool, PropertyDataId, PropertyFloat, PropertyInt, PropertyInt64, PropertyString,
};
use asheron_rs::gameevents::ItemSetAppraiseInfo;
use asheron_rs::types::{CreatureAppraisalProfile, DataId, ObjectId, PackableHashTable};

use super::Connection;
use super::corpses;
use super::fixtures::describe_examined;
use super::hooks;
use super::inscriptions;
use crate::chests::Chest;
use crate::examine::{Disclosure, Place, Sheet};
use crate::fixtures::{Fixture, Kind};
use crate::items::moves::Inventory;
use crate::lockpicks;
use crate::monsters::Monster;
use crate::npcs::Npc;
use crate::portals::Portal;
use crate::protocol::{self, parse_character_option};
use crate::world::Examined;
use crate::world::homes::Tenancy;

// Which parts a response has. asheron-rs has no names for these; they're the
// masks for Item_SetAppraiseInfo in its protocol.xml, and ACE's
// IdentifyResponseFlags.
const INT_PROPERTIES: u32 = 0x0001;
const BOOL_PROPERTIES: u32 = 0x0002;
const FLOAT_PROPERTIES: u32 = 0x0004;
const STRING_PROPERTIES: u32 = 0x0008;
const DATA_ID_PROPERTIES: u32 = 0x1000;
const INT64_PROPERTIES: u32 = 0x2000;
pub(super) const SPELL_BOOK: u32 = 0x0010;
pub(super) const WEAPON_PROFILE: u32 = 0x0020;
pub(super) const ARMOR_PROFILE: u32 = 0x0080;
const CREATURE_PROFILE: u32 = 0x0100;
/// Which numbers of armor spells change, of a wand and of a weapon.
pub(super) const ARMOR_HIGHLIGHT: u32 = 0x0200;
pub(super) const RESIST_HIGHLIGHT: u32 = 0x0400;
pub(super) const WEAPON_HIGHLIGHT: u32 = 0x0800;
/// The creature's profile has more than its health: the mask for that in
/// protocol.xml, and ACE's CreatureProfileFlags.ShowAttributes.
const SHOW_ATTRIBUTES: u32 = 0x8;

/// Someone whom players can't attack: ACE's PlayerKillerStatus.RubberGlue, which
/// is what retail sent about NPCs.
const CANNOT_BE_ATTACKED: i32 = 0x10;

// How many buckets the client's hash tables have, as in retail captures.
const INT_BUCKETS: u16 = 16;
const INT64_BUCKETS: u16 = 8;
const BOOL_BUCKETS: u16 = 8;
const FLOAT_BUCKETS: u16 = 8;
const STRING_BUCKETS: u16 = 8;
const DATA_ID_BUCKETS: u16 = 8;

// The numbers of the options, from ACE's CharacterOption.
const DECEIVE: u32 = 0x09;
const SHOW_BIRTH: u32 = 0x1C;
const SHOW_AGE: u32 = 0x1D;
const SHOW_DEATHS: u32 = 0x20;
const SHOW_TITLES: u32 = 0x28;

/// Change one option by its number. Returns whether it's about being examined.
fn set_option(disclosure: &mut Disclosure, option: u32, on: bool) -> bool {
    let choice = match option {
        DECEIVE => &mut disclosure.deceives,
        SHOW_BIRTH => &mut disclosure.shows_birth,
        SHOW_AGE => &mut disclosure.shows_age,
        SHOW_TITLES => &mut disclosure.shows_titles,
        SHOW_DEATHS => &mut disclosure.shows_deaths,
        _ => return false,
    };
    *choice = on;
    true
}

/// Both sets of the player's options, with only those about being examined.
pub(super) fn to_client_options(disclosure: Disclosure) -> (CharacterOptions1, CharacterOptions2) {
    let mut first = CharacterOptions1::empty();
    first.set(CharacterOptions1::USE_DECEPTION, disclosure.deceives);
    let mut second = CharacterOptions2::empty();
    for (option, on) in [
        (
            CharacterOptions2::DISPLAY_DATE_OF_BIRTH,
            disclosure.shows_birth,
        ),
        (CharacterOptions2::DISPLAY_AGE, disclosure.shows_age),
        (
            CharacterOptions2::DISPLAY_NUMBER_CHARACTER_TITLES,
            disclosure.shows_titles,
        ),
        (
            CharacterOptions2::DISPLAY_NUMBER_DEATHS,
            disclosure.shows_deaths,
        ),
    ] {
        second.set(option, on);
    }
    (first, second)
}

fn from_client_options(first: CharacterOptions1, second: CharacterOptions2) -> Disclosure {
    Disclosure {
        deceives: first.contains(CharacterOptions1::USE_DECEPTION),
        shows_birth: second.contains(CharacterOptions2::DISPLAY_DATE_OF_BIRTH),
        shows_age: second.contains(CharacterOptions2::DISPLAY_AGE),
        shows_titles: second.contains(CharacterOptions2::DISPLAY_NUMBER_CHARACTER_TITLES),
        shows_deaths: second.contains(CharacterOptions2::DISPLAY_NUMBER_DEATHS),
    }
}

fn table<K: Eq + Hash, V>(
    buckets: u16,
    entries: impl IntoIterator<Item = (K, V)>,
) -> PackableHashTable<K, V> {
    let table: HashMap<K, V> = entries.into_iter().collect();
    PackableHashTable {
        count: table.len() as u16, // There are only a few
        max_size: buckets,
        table,
    }
}

/// A number for the client, which can't have those above `i32::MAX`.
pub(super) fn int(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// An answer with only numbers and texts.
pub(super) fn properties(
    target: u32,
    ints: Vec<(PropertyInt, i32)>,
    strings: Vec<(PropertyString, String)>,
) -> ItemSetAppraiseInfo {
    let string_flag = if strings.is_empty() {
        0
    } else {
        STRING_PROPERTIES
    };
    ItemSetAppraiseInfo {
        flags: INT_PROPERTIES | string_flag,
        success: true,
        int_properties: Some(table(INT_BUCKETS, ints)),
        string_properties: (!strings.is_empty()).then(|| table(STRING_BUCKETS, strings)),
        ..nothing(target)
    }
}

/// An answer with only texts.
pub(super) fn texts(target: u32, strings: Vec<(PropertyString, String)>) -> ItemSetAppraiseInfo {
    ItemSetAppraiseInfo {
        flags: STRING_PROPERTIES,
        success: true,
        string_properties: Some(table(STRING_BUCKETS, strings)),
        ..nothing(target)
    }
}

/// The same with these numbers too, if there are any.
pub(super) fn with_floats(
    answer: ItemSetAppraiseInfo,
    floats: Vec<(PropertyFloat, f64)>,
) -> ItemSetAppraiseInfo {
    if floats.is_empty() {
        return answer;
    }
    ItemSetAppraiseInfo {
        flags: answer.flags | FLOAT_PROPERTIES,
        float_properties: Some(table(FLOAT_BUCKETS, floats)),
        ..answer
    }
}

/// The same with these numbers too, if there are any, and none of that size yet.
pub(super) fn with_int64s(
    answer: ItemSetAppraiseInfo,
    numbers: Vec<(PropertyInt64, i64)>,
) -> ItemSetAppraiseInfo {
    if numbers.is_empty() {
        return answer;
    }
    ItemSetAppraiseInfo {
        flags: answer.flags | INT64_PROPERTIES,
        int64_properties: Some(table(INT64_BUCKETS, numbers)),
        ..answer
    }
}

/// The same with the ID of something in the client's data files.
pub(super) fn with_data_id(
    answer: ItemSetAppraiseInfo,
    key: PropertyDataId,
    id: u32,
) -> ItemSetAppraiseInfo {
    ItemSetAppraiseInfo {
        flags: answer.flags | DATA_ID_PROPERTIES,
        data_id_properties: Some(table(DATA_ID_BUCKETS, [(key, DataId(id))])),
        ..answer
    }
}

/// The same with these bools too, if there are none yet.
pub(super) fn with_more_bools(
    answer: ItemSetAppraiseInfo,
    bools: Vec<(PropertyBool, bool)>,
) -> ItemSetAppraiseInfo {
    if bools.is_empty() {
        return answer;
    }
    ItemSetAppraiseInfo {
        flags: answer.flags | BOOL_PROPERTIES,
        bool_properties: Some(table(BOOL_BUCKETS, bools)),
        ..answer
    }
}

/// An answer with only bools and texts.
pub(super) fn with_bools<const N: usize>(
    target: u32,
    bools: [(PropertyBool, bool); N],
    strings: Vec<(PropertyString, String)>,
) -> ItemSetAppraiseInfo {
    ItemSetAppraiseInfo {
        flags: BOOL_PROPERTIES | STRING_PROPERTIES,
        success: true,
        bool_properties: Some(table(BOOL_BUCKETS, bools)),
        string_properties: Some(table(STRING_BUCKETS, strings)),
        ..nothing(target)
    }
}

/// The answer when there's nothing to see. This is ACE's. Retail didn't answer,
/// but then the client shows an hourglass until the player examines something
/// else.
fn nothing(target: u32) -> ItemSetAppraiseInfo {
    ItemSetAppraiseInfo {
        object_id: ObjectId(target),
        flags: 0,
        success: false,
        int_properties: None,
        int64_properties: None,
        bool_properties: None,
        float_properties: None,
        string_properties: None,
        data_id_properties: None,
        spell_book: None,
        armor_profile: None,
        creature_profile: None,
        weapon_profile: None,
        hook_profile: None,
        armor_highlight: None,
        armor_color: None,
        weapon_highlight: None,
        weapon_color: None,
        resist_highlight: None,
        resist_color: None,
        base_armor_head: None,
        base_armor_chest: None,
        base_armor_groin: None,
        base_armor_bicep: None,
        base_armor_wrist: None,
        base_armor_hand: None,
        base_armor_thigh: None,
        base_armor_shin: None,
        base_armor_foot: None,
    }
}

/// Whether someone of this heritage is an Olthoi.
pub(super) fn is_olthoi(heritage: u32) -> bool {
    const OLTHOI: [u32; 2] = [
        HeritageGroup::Olthoi as u32,
        HeritageGroup::OlthoiAcid as u32,
    ];
    OLTHOI.contains(&heritage)
}

fn creature_type(heritage: u32) -> CreatureType {
    if is_olthoi(heritage) {
        CreatureType::Olthoi
    } else {
        CreatureType::Human // Also for the other heritages that aren't
    }
}

/// What retail sent about a player without gear, enchantments or a society: it
/// left those parts out. This also leaves out the textures and palettes of the
/// face, which the server doesn't know and the client's panel doesn't use.
fn describe(target: u32, sheet: Sheet) -> ItemSetAppraiseInfo {
    let traits = &sheet.traits;
    let mut ints = vec![
        (
            PropertyInt::CreatureType,
            creature_type(sheet.heritage) as i32,
        ),
        // Retail only left this out if the player didn't see through a player
        // killer.
        (PropertyInt::Level, int(sheet.level)),
        (PropertyInt::Gender, int(sheet.gender)),
        (
            PropertyInt::PlayerKillerStatus,
            sheet.killer_status.number(),
        ),
        (PropertyInt::HeritageGroup, int(sheet.heritage)),
        (PropertyInt::CharacterTitleId, int(traits.title)),
        // Retail sent it even if it's 0.
        (PropertyInt::Enlightenment, 0),
    ];
    ints.extend(sheet.age.map(|age| (PropertyInt::Age, int(age))));
    let titles = sheet.titles.map(int);
    ints.extend(titles.map(|titles| (PropertyInt::NumCharacterTitles, titles)));
    // Retail sent it even if it's 0.
    let deaths = sheet.deaths.map(int);
    ints.extend(deaths.map(|deaths| (PropertyInt::NumDeaths, deaths)));
    let mut strings = Vec::new();
    strings.extend(
        sheet
            .fellowship
            .map(|name| (PropertyString::Fellowship, name)),
    );
    strings.extend(
        sheet
            .birth
            .map(|birth| (PropertyString::DateOfBirth, birth)),
    );
    if let Some(bond) = sheet.allegiance {
        ints.push((PropertyInt::AllegianceRank, int(bond.rank)));
        strings.push((PropertyString::AllegianceName, bond.name));
        match bond.place {
            Place::Monarch { followers } => {
                ints.push((PropertyInt::AllegianceFollowers, int(followers)));
            }
            Place::Vassal { monarch, patron } => {
                strings.push((PropertyString::MonarchsTitle, monarch));
                strings.push((PropertyString::PatronsTitle, patron));
            }
        }
    }

    let [strength, endurance, quickness, coordination, focus, self_] = traits
        .attributes
        .map(|value| sheet.success.then_some(value));
    let [health, stamina, mana] = traits.vitals;
    let [health_max, stamina_max, mana_max] = traits.max_vitals;
    let creature = CreatureAppraisalProfile {
        flags: if sheet.success { SHOW_ATTRIBUTES } else { 0 },
        health,
        health_max,
        strength,
        endurance,
        quickness,
        coordination,
        focus,
        self_,
        stamina: sheet.success.then_some(stamina),
        mana: sheet.success.then_some(mana),
        stamina_max: sheet.success.then_some(stamina_max),
        mana_max: sheet.success.then_some(mana_max),
        attr_highlight: None,
        attr_color: None,
    };
    let properties = properties(target, ints, strings);
    ItemSetAppraiseInfo {
        flags: properties.flags | CREATURE_PROFILE,
        success: sheet.success,
        creature_profile: Some(creature),
        ..properties
    }
}

/// What retail sent about an NPC to players who didn't know more from the skill
/// Assess Creature: 143 of 154 times in the captures from WintersEbb. It leaves
/// out its clothes.
///
/// TODO: With the skill, players also see the attributes.
fn describe_npc(npc: &Npc) -> ItemSetAppraiseInfo {
    let body = npc.looks.body.as_ref();
    if body.is_some_and(|body| body.kind == 0) {
        // Retail also sent that all of its ratings are 0, for the three in Arwic.
        return properties(npc.id, Vec::new(), Vec::new());
    }
    let heritage = npc.setup.heritage_group;
    let mut ints = vec![
        (PropertyInt::Level, int(npc.level)),
        (PropertyInt::PlayerKillerStatus, CANNOT_BE_ATTACKED),
    ];
    let kind = match &npc.looks.body {
        Some(body) => int(body.kind),
        None => creature_type(heritage) as i32,
    };
    ints.push((PropertyInt::CreatureType, kind));
    // ACE World has no heritage or gender for some with a body of their own.
    if npc.looks.body.is_none() || npc.has_heritage {
        ints.extend([
            (PropertyInt::Gender, int(npc.setup.gender)),
            (PropertyInt::HeritageGroup, int(heritage)),
        ]);
    }
    let strings = [(PropertyString::Template, npc.template.clone())];
    ItemSetAppraiseInfo {
        flags: INT_PROPERTIES | STRING_PROPERTIES | CREATURE_PROFILE,
        int_properties: Some(table(INT_BUCKETS, ints)),
        string_properties: Some(table(STRING_BUCKETS, strings)),
        creature_profile: Some(only_health(npc.health, npc.health)),
        ..nothing(npc.id)
    }
}

/// What players see of a creature that they don't know more about.
fn only_health(health: u32, health_max: u32) -> CreatureAppraisalProfile {
    CreatureAppraisalProfile {
        flags: 0,
        health,
        health_max,
        strength: None,
        endurance: None,
        quickness: None,
        coordination: None,
        focus: None,
        self_: None,
        stamina: None,
        mana: None,
        stamina_max: None,
        mana_max: None,
        attr_highlight: None,
        attr_color: None,
    }
}

/// What retail sent about a monster to players who didn't know more from the
/// skill Assess Creature: 10,387 of about 13,300 times in the captures from
/// WintersEbb.
///
/// TODO: With the skill, players also see the attributes.
fn describe_monster(monster: &Monster, health: u32) -> ItemSetAppraiseInfo {
    let ints = [
        (PropertyInt::CreatureType, int(monster.kind)),
        (PropertyInt::Level, int(monster.level)),
    ];
    ItemSetAppraiseInfo {
        flags: INT_PROPERTIES | CREATURE_PROFILE,
        int_properties: Some(table(INT_BUCKETS, ints)),
        creature_profile: Some(only_health(health, monster.max_health)),
        ..nothing(monster.id)
    }
}

const GATEWAY_USE: &str =
    "You must use this portal to activate it. Walking through the portal will not activate it.";

/// What retail sent about both of the first portals, and about 3,000 times about gateways.
fn describe_portal(portal: &Portal) -> ItemSetAppraiseInfo {
    let levels = [
        (PropertyInt::MinLevel, portal.min_level),
        (PropertyInt::MaxLevel, portal.max_level),
    ];
    let mut ints: Vec<_> = if portal.is_gateway() {
        // These have both, and -1 for no limit. They also say that everyone's account will do.
        let limit = |level| if level == 0 { -1 } else { int(level) };
        let levels = levels.into_iter().map(|(key, level)| (key, limit(level)));
        let account = (PropertyInt::AccountRequirements, 0);
        levels.chain([account]).collect()
    } else {
        let levels = levels.into_iter().filter(|(_, level)| *level != 0);
        levels.map(|(key, level)| (key, int(level))).collect()
    };
    ints.push((PropertyInt::PortalBitmask, int(portal.restrictions)));
    let using = if portal.is_gateway() { GATEWAY_USE } else { "" };
    let strings = [
        (PropertyString::Use, using),
        (PropertyString::LongDesc, &*portal.description),
        (
            PropertyString::AppraisalPortalDestination,
            &*portal.leads_to,
        ),
    ];
    let strings = strings.into_iter().filter(|(_, text)| !text.is_empty());
    let strings = strings.map(|(key, text)| (key, text.into())).collect();
    properties(portal.id, ints, strings)
}

impl Connection {
    /// Examine a player, an NPC, a monster, a corpse, a portal, a fixture or an item. Returns what the
    /// client is told.
    pub(super) async fn handle_examine(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(target) = protocol::parse_appraise(action_data) else {
            self.log(&format!("UNPARSEABLE_APPRAISE size={}", action_data.len()));
            return Vec::new();
        };
        // The client asks this when nothing is selected.
        if target == 0 {
            return Vec::new();
        }
        if self.world.is_crystal(target) {
            self.settle_rents().await;
        }
        let now = (self.now_fn)();
        let examined = self
            .presence
            .as_mut()
            .and_then(|presence| presence.examine(now, target));
        let info = match examined {
            None | Some(Examined::TooOften) => return Vec::new(),
            // Nobody is told whether an item exists that someone else has.
            Some(Examined::Nothing) => match self.examine_item(target).await {
                Some(sheet) => inscriptions::describe(target, sheet),
                None => nothing(target),
            },
            Some(Examined::Player(sheet)) => describe(target, *sheet),
            Some(Examined::Npc(npc)) => describe_npc(&npc),
            Some(Examined::Monster(monster, health)) => describe_monster(&monster, health),
            Some(Examined::Corpse(corpse)) => corpses::describe_examined(&corpse),
            Some(Examined::Portal(portal)) => describe_portal(&portal),
            Some(Examined::Fixture(fixture, door, tenancy, hung)) => match &hung.item {
                Some(item) => {
                    let sheet = self.examine_stack(item.id, &item.stack).await;
                    hooks::describe_examined(&fixture, &tenancy, &item.stack, sheet)
                }
                None => {
                    let contents = self.weigh_contents(&fixture, &tenancy).await;
                    let lock = self.examine_lock(&fixture).await;
                    describe_examined(&fixture, door, &tenancy, contents, lock)
                }
            },
        };
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&info);
        self.build_ordered_game_event(id, GameEvent::ItemSetAppraiseInfo as u32, &payload)
    }

    /// How hard it is to pick the lock of this, and how likely the player is to do it, in percent.
    /// That's 0 if it fails to load what they can. `None` if it has no lock.
    async fn examine_lock(&self, fixture: &Fixture) -> Option<[u32; 2]> {
        let presence = self.presence.as_ref()?;
        let resistance = presence.resistance_of((self.now_fn)(), fixture)?;
        let (character, _) = self.actor_identity();
        let stats = self.load_stats(character).await;
        let chance = stats.map_or(0, |stats| lockpicks::shown_chance(&stats, resistance));
        Some([resistance, chance])
    }

    /// How much what's in it weighs, if that's only in the store. What's left in the chest of
    /// a house that nobody owns is lost.
    async fn weigh_contents(&self, fixture: &Fixture, tenancy: &Tenancy) -> u32 {
        match fixture.kind {
            Kind::Chest(Chest::Refilling(_)) => {}
            Kind::Chest(Chest::Storage { .. }) if tenancy.home.is_some() => {}
            _ => return 0,
        }
        self.weigh_stored(fixture.id).await
    }

    /// How much everything weighs that the store has in this container. 0 if it fails.
    async fn weigh_stored(&self, container: u32) -> u32 {
        let contents = self.load_items(container).await;
        let contents = contents.as_ref().map_or(&[][..], Inventory::items);
        let burdens = contents.iter().map(|item| item.stack.burden());
        burdens.fold(0, u32::saturating_add)
    }

    /// Tell the player that someone called `name` didn't see through them.
    pub(super) fn build_assessed(&mut self, name: &str) -> Vec<Vec<u8>> {
        self.build_typed_textbox_string(
            &format!("{name} tried and failed to assess you!"),
            ChatFragmentType::Appraisal,
        )
    }

    /// Change an option about being examined. Returns whether this is about one.
    pub(super) async fn handle_disclosure_option(&self, data: &[u8]) -> bool {
        let Some((option, on)) = parse_character_option(data) else {
            return false;
        };
        if !set_option(&mut Disclosure::default(), option, on) {
            return false;
        }
        self.disclose(|disclosure| {
            set_option(disclosure, option, on);
        })
        .await;
        true
    }

    /// Set all options about being examined at once.
    pub(super) async fn set_disclosure_options(
        &self,
        first: CharacterOptions1,
        second: CharacterOptions2,
    ) {
        self.disclose(|disclosure| *disclosure = from_client_options(first, second))
            .await;
    }

    /// Change and store what the player chose.
    async fn disclose(&self, change: impl FnOnce(&mut Disclosure)) {
        let presence = self.presence.as_ref();
        if let Some(disclosure) = presence.and_then(|p| p.disclose(change)) {
            self.save(|stats| stats.disclosure = disclosure).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_survive_a_client() {
        for bits in 0..32 {
            let on = |bit: u32| bits & 1 << bit != 0;
            let disclosure = Disclosure {
                deceives: on(0),
                shows_birth: on(1),
                shows_age: on(2),
                shows_titles: on(3),
                shows_deaths: on(4),
            };
            let (first, second) = to_client_options(disclosure);
            assert_eq!(from_client_options(first, second), disclosure);
            let mut one_by_one = Disclosure::default();
            for (bit, option) in [DECEIVE, SHOW_BIRTH, SHOW_AGE, SHOW_TITLES, SHOW_DEATHS]
                .into_iter()
                .enumerate()
            {
                assert!(set_option(&mut one_by_one, option, on(bit as u32)));
            }
            assert_eq!(one_by_one, disclosure);
        }
        assert!(!set_option(&mut Disclosure::default(), 0x27, true));
    }

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(creature_type(1) as u32, 31);
        assert_eq!(creature_type(8) as u32, 31, "Lugians, too");
        assert_eq!(creature_type(12) as u32, 1);
        assert_eq!(creature_type(13) as u32, 1);
        assert_eq!(GameEvent::ItemSetAppraiseInfo as u32, 0xC9);
        assert_eq!(protocol::GAME_ACTION_APPRAISE, 0xC8);
        assert_eq!(ChatFragmentType::Appraisal as u32, 16);
    }
}
