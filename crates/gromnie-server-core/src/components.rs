//! What it takes to cast spells: components, some of which are used up, and the focus of
//! the spell's school.
//!
//! With the focus, a spell only takes scarabs and Prismatic Tapers. How many tapers depends
//! on the first scarab: see `Scarab`. This is what the retail client looks for
//! (`InqScarabOnlyFormula`), and it finds the focus only among the character's packs
//! (`MagicPackIsOwned`). It doesn't ask for a spell without all of that.
//!
//! TODO: Casting without a focus. That takes herbs, powders, potions and talismans instead,
//! and other tapers for each account.

use std::iter;

use asheron_rs::enums::{Command, SkillId};

use crate::emotes::Pose;
use crate::items::NewItem;
use crate::items::moves::Inventory;
use crate::skills::Skills;
use crate::spells::SpellRecord;

/// A component that's used up now and then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Component {
    /// The class of the item.
    pub(crate) class: u32,
    /// How easily it breaks, compared to others: `CDM` in the client's table of components
    /// (0x0E00000F in client_portal.dat).
    fragility: f64,
}

const PRISMATIC_TAPER: Component = Component {
    class: 20631,
    fragility: 1.0,
};

/// The first component of a spell. It's what the level of a spell comes down to.
#[derive(Debug)]
pub(crate) struct Scarab {
    /// Its number in the client's table of components.
    number: u32,
    component: Component,
    /// How many Prismatic Tapers a spell takes with it, if the caster has the focus (ACE's
    /// `SpellFormula.cs`).
    tapers: usize,
    /// The gesture before the spell's own, from the same table, and how long that takes, in
    /// seconds.
    power_up: Option<(Command, f32)>,
    /// How strong a spell's effect looks.
    pub(crate) intensity: f32,
}

/// The scarabs of levels I to IV.
///
/// The gestures for copper and silver took 1.07 and 1.5 seconds in the captures. In the motion
/// table of characters (0x09000001 in client_portal.dat), they're 1.04 and 1.47 seconds long, and
/// the one for iron, which has no captures, 0.58.
///
/// TODO: Those of the higher levels, once a spell needs them:
///
/// - V: gold, number 5, class 687, 4 tapers, `Command::MagicPowerUp08`, intensity 0.8. The gesture
///   is 1.87 seconds long in the motion table.
/// - VI: pyreal, number 6, class 690, 4 tapers, `Command::MagicPowerUp10`, intensity 1. The gesture
///   is 2.25 seconds long there, but 32 captured spells went on after 1.82.
/// - VII and VIII have others, such as platinum (112) and mana (193), and another gesture.
///
/// Some spells also have more than one scarab.
static SCARABS: [Scarab; 4] = [
    scarab(1, 691, 1, None, 0.0),
    scarab(2, 689, 2, Some((Command::MagicPowerUp02, 0.58)), 0.2),
    scarab(3, 686, 3, Some((Command::MagicPowerUp04, 1.07)), 0.4),
    scarab(4, 688, 3, Some((Command::MagicPowerUp06, 1.5)), 0.6),
];

const fn scarab(
    number: u32,
    class: u32,
    tapers: usize,
    power_up: Option<(Command, f32)>,
    intensity: f32,
) -> Scarab {
    Scarab {
        number,
        // It's the same for all of these.
        component: Component {
            class,
            fragility: 0.1,
        },
        tapers,
        power_up,
        intensity,
    }
}

const LEAD_SCARAB: u32 = 691;
const TRAINING_WAND: u32 = 12748;

/// The class of each school's focus, as in ACE's `Player_Spells.cs`.
///
/// TODO: Void Magic, whose focus is the Foci of Shadow.
const FOCI: [(SkillId, u32); 4] = [
    (SkillId::CreatureEnchantment, 15268),
    (SkillId::ItemEnchantment, 15269),
    (SkillId::LifeMagic, 15270),
    (SkillId::WarMagic, 15271),
];

impl Scarab {
    pub(crate) fn find(number: u32) -> Option<&'static Self> {
        SCARABS.iter().find(|it| it.number == number)
    }

    pub(crate) fn power_up(&self) -> Option<(Pose, f32)> {
        let (command, time) = self.power_up.as_ref()?;
        Some((Pose::casting(command.clone() as u32)?, *time))
    }

    /// Everything that a spell with this scarab takes, one by one, in the order in which retail
    /// listed them.
    pub(crate) fn components(&self) -> impl Iterator<Item = Component> {
        iter::once(self.component).chain(iter::repeat_n(PRISMATIC_TAPER, self.tapers))
    }
}

impl Component {
    /// Whether casting this spell with this much skill uses it up (ACE's
    /// `TryBurnComponents` in `Spell.cs`). `roll` is from 0 to 1.
    pub(crate) fn burns(&self, spell: &SpellRecord, skill: u32, roll: f64) -> bool {
        let difficulty = (f64::from(spell.power) / f64::from(skill.max(1))).min(1.0);
        roll < f64::from(spell.loss) * self.fragility * difficulty
    }
}

/// Whether a character with these items can cast this spell. What they offer in a trade
/// doesn't count.
pub(crate) fn has_all(inventory: &Inventory, spell: &SpellRecord) -> bool {
    let focus = FOCI
        .iter()
        .find(|(skill, _)| skill.clone() as u32 == spell.skill);
    let has_focus = focus.is_some_and(|(_, class)| inventory.usable_amount(*class) > 0);
    let Some(scarab) = spell.scarab().filter(|_| has_focus) else {
        return false;
    };
    let needed: Vec<u32> = scarab.components().map(|it| it.class).collect();
    needed.iter().all(|class| {
        let count = needed.iter().filter(|it| *it == class).count();
        inventory.usable_amount(*class) as usize >= count
    })
}

/// The focuses that a new character with these skills has.
pub(crate) fn foci(skills: &Skills) -> impl Iterator<Item = u32> {
    let foci = FOCI.into_iter();
    let known = foci.filter(|(skill, _)| skills.get(skill.clone() as u32).is_some());
    known.map(|(_, class)| class)
}

/// What a new character with these skills has for casting spells. In the captures, those
/// with several schools had as many scarabs and tapers as those with one. ACE gives as many
/// again for each school.
pub(crate) fn starting(skills: &Skills) -> Vec<NewItem> {
    let mut items: Vec<_> = foci(skills).map(|class| NewItem::new(class, 1)).collect();
    if !items.is_empty() {
        items.extend([
            NewItem::new(TRAINING_WAND, 1),
            NewItem::new(LEAD_SCARAB, 5),
            NewItem::new(PRISMATIC_TAPER.class, 25),
        ]);
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Stack;
    use crate::items::definitions::temporary;
    use crate::spells;

    #[test]
    fn easy_spells_use_up_less() {
        let spell = SpellRecord {
            power: 50,
            loss: 0.1,
            ..SpellRecord::default()
        };
        // The chances of a taper and a scarab
        for (skill, taper, scarab) in [(0, 0.1, 0.01), (50, 0.1, 0.01), (200, 0.025, 0.0025)] {
            let lead = SCARABS[0].component;
            for (component, chance) in [(PRISMATIC_TAPER, taper), (lead, scarab)] {
                assert!(component.burns(&spell, skill, chance * 0.99), "{skill}");
                assert!(!component.burns(&spell, skill, chance * 1.01), "{skill}");
            }
        }
        let free = SpellRecord { loss: 0.0, ..spell };
        assert!(!PRISMATIC_TAPER.burns(&free, 0, 0.0));
    }

    /// The numbers and classes of the scarabs are the client's, and so are the gestures.
    #[test]
    fn harder_spells_take_better_scarabs_and_more_tapers() {
        for (number, class, tapers, gesture) in [
            (1, 691, 1, None),
            (2, 689, 2, Some(0x70)),
            (3, 686, 3, Some(0x72)),
            (4, 688, 3, Some(0x74)),
        ] {
            let scarab = Scarab::find(number).unwrap();
            let classes: Vec<_> = scarab.components().map(|it| it.class).collect();
            assert_eq!(classes[0], class);
            assert_eq!(classes[1..], vec![20631; tapers]);
            let command = scarab.power_up().map(|it| it.0.command() as u32);
            assert_eq!(command, gesture);
        }
        assert!(Scarab::find(0).is_none());
    }

    #[test]
    fn everything_has_a_definition() {
        let find = |class| temporary().into_iter().find(|it| it.class == class);
        for (_, class) in FOCI {
            assert!(find(class).unwrap().takes_pack_slot());
        }
        // What a new character has
        for (class, amount) in [(LEAD_SCARAB, 5), (PRISMATIC_TAPER.class, 25)] {
            assert!(Stack::new(find(class).unwrap(), amount).is_some());
        }
        // What the spells take that players can learn
        for spell in spells::temporary() {
            let is_taught = temporary().iter().any(|it| it.spell == Some(spell.id));
            if let Some(scarab) = spell.scarab().filter(|_| is_taught) {
                assert!(scarab.components().all(|it| find(it.class).is_some()));
            }
        }
        assert!(find(TRAINING_WAND).is_some());
    }
}
