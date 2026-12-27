//! What it takes to cast spells: components, some of which are used up, and the focus of
//! the spell's school.
//!
//! With the focus, a spell only takes scarabs and Prismatic Tapers. How many tapers depends
//! on the scarabs: one for a Lead Scarab. This is what the retail client looks for
//! (`InqScarabOnlyFormula`), and it finds the focus only among the character's packs
//! (`MagicPackIsOwned`). It doesn't ask for a spell without all of that.
//!
//! TODO: Casting without a focus. That takes herbs, powders, potions and talismans instead,
//! and other tapers for each account.

use asheron_rs::enums::SkillId;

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

const LEAD_SCARAB: Component = Component {
    class: 691,
    fragility: 0.1,
};
const PRISMATIC_TAPER: Component = Component {
    class: 20631,
    fragility: 1.0,
};

/// What every spell of level I takes, in the order in which retail listed them.
///
/// TODO: Other scarabs, and more tapers. They're for harder spells, which nobody can cast
/// yet.
pub(crate) const COMPONENTS: [Component; 2] = [LEAD_SCARAB, PRISMATIC_TAPER];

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

impl Component {
    /// Whether casting this spell with this much skill uses it up (ACE's
    /// `TryBurnComponents` in `Spell.cs`). `roll` is from 0 to 1.
    pub(crate) fn burns(&self, spell: &SpellRecord, skill: u32, roll: f64) -> bool {
        let difficulty = (f64::from(spell.power) / f64::from(skill.max(1))).min(1.0);
        roll < f64::from(spell.loss) * self.fragility * difficulty
    }
}

/// Whether a character with these items can cast spells of this school.
pub(crate) fn has_all(inventory: &Inventory, school: u32) -> bool {
    let carries = |class| {
        let mut items = inventory.items().iter();
        items.any(|item| item.stack.class() == class && item.is_carried())
    };
    let focus = FOCI
        .iter()
        .find(|(skill, _)| skill.clone() as u32 == school);
    focus.is_some_and(|(_, class)| carries(*class)) && COMPONENTS.iter().all(|it| carries(it.class))
}

/// What a new character with these skills has for casting spells. This is from ACE's
/// `starterGear.json`. In retail captures from January 2017, new characters had 5 scarabs
/// and 25 tapers too.
pub(crate) fn starting(skills: &Skills) -> Vec<NewItem> {
    let foci = FOCI
        .iter()
        .filter(|(skill, _)| skills.get(skill.clone() as u32).is_some());
    let foci: Vec<u32> = foci.map(|(_, class)| *class).collect();
    let Some((first, others)) = foci.split_first() else {
        return Vec::new();
    };
    let schools = foci.len() as u16; // There are only a few.
    let one = |class| NewItem { class, amount: 1 };
    let mut items = vec![
        one(TRAINING_WAND),
        one(*first),
        NewItem {
            class: LEAD_SCARAB.class,
            amount: 5 * schools,
        },
        NewItem {
            class: PRISMATIC_TAPER.class,
            amount: 25 * schools,
        },
    ];
    items.extend(others.iter().copied().map(one));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Stack;
    use crate::items::definitions::temporary;

    #[test]
    fn easy_spells_use_up_less() {
        let spell = SpellRecord {
            power: 50,
            loss: 0.1,
            ..SpellRecord::default()
        };
        // The chances of a taper and a scarab
        for (skill, taper, scarab) in [(0, 0.1, 0.01), (50, 0.1, 0.01), (200, 0.025, 0.0025)] {
            for (component, chance) in [(PRISMATIC_TAPER, taper), (LEAD_SCARAB, scarab)] {
                assert!(component.burns(&spell, skill, chance * 0.99), "{skill}");
                assert!(!component.burns(&spell, skill, chance * 1.01), "{skill}");
            }
        }
        let free = SpellRecord { loss: 0.0, ..spell };
        assert!(!PRISMATIC_TAPER.burns(&free, 0, 0.0));
    }

    #[test]
    fn everything_has_a_definition() {
        let find = |class| temporary().into_iter().find(|it| it.class == class);
        for (_, class) in FOCI {
            assert!(find(class).unwrap().takes_pack_slot());
        }
        // The most that a new character can have
        for (component, amount) in COMPONENTS.iter().zip([20, 100]) {
            assert!(Stack::new(find(component.class).unwrap(), amount).is_some());
        }
        assert!(find(TRAINING_WAND).is_some());
    }
}
