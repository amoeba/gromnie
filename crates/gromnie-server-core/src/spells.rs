//! Spells: which ones there are, the spellbook of a character, and its spell bars.
//!
//! The table `spells` in the world database has the spells. Clients have their
//! names, icons and texts themselves, and only get their numbers.
//!
//! Nobody can cast them yet. `connection::scrolls` has learning them.

use std::collections::BTreeSet;

use asheron_rs::enums::{SkillAdvancementClass, SkillId, SpellBookFilterOptions};
use serde::{Deserialize, Serialize};

use crate::npcs::{Column, table, table_name};
use crate::skills::Skills;

/// How many spell bars there are, as in the client.
pub const BARS: usize = 8;

/// A spell as it's stored: a row of `spells`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SpellRecord {
    /// Its number in the client's spell table.
    pub id: u16,
    /// For the operator. Clients have their own.
    pub name: String,
    /// The number of the skill that it belongs to.
    pub skill: u32,
    /// How far a new character has to have trained that skill to know the spell,
    /// as in `SkillAdvancementClass`: 2 is trained, 3 is specialized.
    pub training: u32,
    /// Where it is on a new character's first spell bar, compared to others. 0 is
    /// for spells that no new character knows.
    pub place: u32,
}

/// What a character knows, and how the player arranged it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spellbook {
    known: BTreeSet<u16>,
    /// Each has a spell at most once.
    bars: [Vec<u16>; BARS],
    /// The bits of `SpellBookFilterOptions`: what the client's list shows.
    filter: u32,
}

/// Knows nothing. The list would show everything, as for retail's new characters.
impl Default for Spellbook {
    fn default() -> Self {
        Self {
            known: BTreeSet::new(),
            bars: Default::default(),
            filter: SpellBookFilterOptions::all().bits(),
        }
    }
}

impl Spellbook {
    /// What a new character with these skills gets. Retail put the spells on the
    /// first bar too.
    pub(crate) fn starting(skills: &Skills, mut spells: Vec<SpellRecord>) -> Self {
        spells.retain(|spell| {
            let skill = skills.get(spell.skill);
            spell.place > 0 && skill.is_some_and(|skill| skill.class() >= spell.training)
        });
        spells.sort_by_key(|spell| (spell.place, spell.id));
        let spells: Vec<u16> = spells.iter().map(|spell| spell.id).collect();
        let mut book = Self {
            known: spells.iter().copied().collect(),
            ..Self::default()
        };
        book.bars[0] = spells;
        book
    }

    /// In the order of their numbers.
    pub fn known(&self) -> &BTreeSet<u16> {
        &self.known
    }

    /// Returns whether that's new. It isn't on any bar then.
    pub(crate) fn learn(&mut self, spell: u16) -> bool {
        self.known.insert(spell)
    }

    pub(crate) fn bars(&self) -> &[Vec<u16>; BARS] {
        &self.bars
    }

    pub(crate) fn filter(&self) -> SpellBookFilterOptions {
        SpellBookFilterOptions::from_bits_truncate(self.filter)
    }

    /// Take a spell off a bar if it's there, then put it before the one that's at
    /// `index`, or at the end. Does nothing without such a bar, or if the character
    /// doesn't know the spell.
    pub(crate) fn add_to_bar(&mut self, bar: usize, index: usize, spell: u16) {
        if !self.known.contains(&spell) {
            return;
        }
        self.remove_from_bar(bar, spell);
        if let Some(bar) = self.bars.get_mut(bar) {
            bar.insert(index.min(bar.len()), spell);
        }
    }

    pub(crate) fn remove_from_bar(&mut self, bar: usize, spell: u16) {
        if let Some(bar) = self.bars.get_mut(bar) {
            bar.retain(|other| *other != spell);
        }
    }

    /// Choose what the client's list shows.
    pub(crate) fn show(&mut self, filter: SpellBookFilterOptions) {
        self.filter = (filter & SpellBookFilterOptions::all()).bits();
    }
}

/// TODO: These are temporary, until there's data for all spells.
///
/// They're what new characters on retail servers knew who had trained one of these
/// schools, in this order on their first spell bar: 38 logins in captures from
/// January 2017. ACE has the same spells for each (`starterGear.json`, 5929bee4).
/// Item Enchantment and Void Magic had some too.
/// The names are from the retail client's `client_portal.dat` (iteration 2072,
/// file 0x0E00000E).
pub fn temporary() -> [SpellRecord; 19] {
    use SkillAdvancementClass::{Specialized, Trained};
    use SkillId::{CreatureEnchantment as Creature, LifeMagic as Life, WarMagic as War};
    let mut place = 0;
    [
        (27, "Flame Bolt I", War, Trained),
        (86, "Force Bolt I", War, Trained),
        (28, "Frost Bolt I", War, Trained),
        (64, "Shock Wave I", War, Trained),
        (75, "Lightning Bolt I", War, Specialized),
        (92, "Whirling Blade I", War, Specialized),
        (58, "Acid Stream I", War, Specialized),
        (5, "Heal Other I", Life, Trained),
        (24, "Armor Self I", Life, Trained),
        (6, "Heal Self I", Life, Trained),
        (23, "Armor Other I", Life, Trained),
        (25, "Imperil Other I", Life, Trained),
        (1237, "Drain Health Other I", Life, Specialized),
        (7, "Harm Other I", Life, Specialized),
        (1421, "Focus Self I", Creature, Trained),
        (18, "Invulnerability Self I", Creature, Trained),
        (17, "Invulnerability Other I", Creature, Trained),
        (1445, "Willpower Self I", Creature, Specialized),
        (653, "Mana Conversion Mastery Self I", Creature, Specialized),
    ]
    .map(|(id, name, skill, training)| {
        place += 1;
        SpellRecord {
            id,
            name: name.into(),
            skill: skill as u32,
            training: training as u32,
            place,
        }
    })
}

/// The columns, apart from `temporary`. The first is the key.
const COLUMNS: [(&str, Column); 5] = [
    ("id", Column::Number(1, u16::MAX as u32)),
    ("name", Column::Name),
    ("skill", Column::Number(0, u32::MAX)),
    (
        "training",
        Column::Number(
            SkillAdvancementClass::Trained as u32,
            SkillAdvancementClass::Specialized as u32,
        ),
    ),
    ("place", Column::Number(0, u32::MAX)),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let rows = temporary().map(|spell| {
        let SpellRecord {
            id,
            name,
            skill,
            training,
            place,
        } = spell;
        let name = name.replace('\'', "''");
        format!("{id}, '{name}', {skill}, {training}, {place}")
    });
    table(&table_name(prefix, "spells"), &COLUMNS, 1, &rows)
}

/// Selects `spell`: a `SpellRecord` as JSON.
pub fn list(prefix: Option<&str>) -> String {
    let spells = table_name(prefix, "spells");
    let fields = COLUMNS.map(|(name, _)| format!("'{name}', {name}"));
    let fields = fields.join(", ");
    format!("SELECT json_object({fields}) AS spell FROM {spells} ORDER BY id")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Knows these, and has nothing on its bars.
    fn book(known: impl IntoIterator<Item = u16>) -> Spellbook {
        Spellbook {
            known: known.into_iter().collect(),
            ..Spellbook::default()
        }
    }

    #[test]
    fn a_bar_has_a_spell_once() {
        let mut book = book(1..=4);
        for (index, spell) in [(9, 1), (0, 2), (1, 3), (usize::MAX, 4), (0, 1)] {
            book.add_to_bar(BARS - 1, index, spell);
        }
        assert_eq!(book.bars()[BARS - 1], [1, 2, 3, 4]);
        book.remove_from_bar(BARS - 1, 3);
        book.remove_from_bar(0, 1);
        assert_eq!(book.bars()[BARS - 1], [1, 2, 4]);
        assert!(book.bars()[..BARS - 1].iter().all(Vec::is_empty));
    }

    #[test]
    fn only_known_spells_go_on_bars_that_exist() {
        let mut book = book([1]);
        let before = book.clone();
        book.add_to_bar(0, 0, 2);
        book.add_to_bar(BARS, 0, 1);
        book.remove_from_bar(BARS, 1);
        assert_eq!(book, before);
    }

    #[test]
    fn new_characters_do_not_get_every_spell() {
        let mut classes = [0; crate::skills::CREATION_SKILLS];
        classes[SkillId::WarMagic as usize] = SkillAdvancementClass::Trained as u32;
        let skills = Skills::choose(&classes, 1).unwrap();
        let [first, second, third, ..] = temporary();
        let spells = vec![
            SpellRecord {
                place: 0,
                ..first.clone()
            },
            SpellRecord {
                training: SkillAdvancementClass::Specialized as u32,
                ..first
            },
            SpellRecord { place: 9, ..second },
            SpellRecord { place: 8, ..third },
        ];
        let book = Spellbook::starting(&skills, spells);
        assert_eq!(book.bars()[0], [28, 86]);
        assert!(book.known().iter().eq(&[28, 86]));
    }

    #[test]
    fn it_can_be_stored() {
        let mut book = book([1, 2]);
        book.add_to_bar(3, 0, 2);
        book.show(SpellBookFilterOptions::WAR);
        let json = serde_json::to_string(&book).unwrap();
        assert_eq!(
            json,
            r#"{"known":[1,2],"bars":[[],[],[],[2],[],[],[],[]],"filter":8}"#
        );
        assert_eq!(serde_json::from_str::<Spellbook>(&json).unwrap(), book);
    }
}
