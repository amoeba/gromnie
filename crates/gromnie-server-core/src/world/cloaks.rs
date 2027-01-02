//! The cloaks that players wear, which gain what these earn: see `crate::cloaks`.

use super::examine::roll;
use super::fights::Fight;
use super::player_deaths::Life;
use super::{Presence, Session, State, World};
use crate::cloaks::{self, Cloak, Effect, Harm};
use crate::items::{Item, Stack};
use crate::store::{FIRST_CHARACTER_ID, LAST_CHARACTER_ID};

/// The cloak that someone wears.
#[derive(Clone, Debug)]
pub(super) struct WornCloak {
    item: Item,
    /// The level that its player knows about.
    told: u32,
}

fn level(stack: &Stack) -> u32 {
    Cloak::of(stack).map_or(0, |cloak| cloak.level())
}

impl WornCloak {
    pub(super) fn id(&self) -> u32 {
        self.item.id
    }

    /// As it is once its wearer has earned this much.
    fn grown(&self, earned: u64) -> Stack {
        let stack = &self.item.stack;
        stack.grown(earned).unwrap_or_else(|| stack.clone())
    }
}

/// A cloak that has reached a level, which its player doesn't know yet.
#[derive(Clone, Debug)]
pub(crate) struct Risen {
    pub(crate) id: u32,
    pub(crate) stack: Stack,
    pub(crate) level: u32,
}

impl Session {
    /// The character has these items now. If it still wears the same cloak, that stays as it was when
    /// it was put on, as its player may not know yet about all that it gained since.
    pub(super) fn hold_cloak(&mut self, items: &[Item]) {
        let mut worn = items.iter().filter(|item| item.worn_in().is_some());
        let cloak = worn.find(|item| Cloak::of(&item.stack).is_some());
        let before = self.cloak.take();
        self.cloak = cloak.map(|item| {
            if let Some(same) = before.filter(|it| it.id() == item.id) {
                return same;
            }
            let item = item.clone();
            let mut cloak = WornCloak { item, told: 0 };
            cloak.told = level(&cloak.grown(self.details.stats.item_experience));
            cloak
        });
    }
}

impl Session {
    /// What the cloak does against this much damage, if the roll is good enough. Only the level
    /// counts that the player knows about.
    fn cloak_helps(&self, harm: Harm, damage: u32, roll: f64) -> Option<Effect> {
        let cloak = self.cloak.as_ref()?;
        let effect = Cloak::of(&cloak.item.stack)?.effect;
        let share = f64::from(damage) / f64::from(self.health().1.max(1));
        (roll < cloaks::chance(effect, cloak.told, harm, share)).then_some(effect)
    }
}

impl State {
    /// How much of this damage is left for a player whose cloak may take some away. Then they read
    /// that first. `target` doesn't have to be a player.
    pub(super) fn soften(&mut self, harm: Harm, by: u32, target: u32, damage: u32) -> u32 {
        self.soften_by(roll(), harm, by, target, (damage, damage))
    }

    /// The same for the curses on a player. `damage` is how much they would take with and without the
    /// player's resistance. The cloak takes from the latter, which is also what they read.
    pub(super) fn soften_curses(
        &mut self,
        roll: f64,
        by: u32,
        target: u32,
        damage: (u32, u32),
    ) -> u32 {
        self.soften_by(roll, Harm::Curse, by, target, damage)
    }

    /// With this roll, which has to be below the chance.
    pub(super) fn soften_by(
        &mut self,
        roll: f64,
        harm: Harm,
        by: u32,
        target: u32,
        (taken, damage): (u32, u32),
    ) -> u32 {
        let helps = self.sessions.get(&target);
        let helps = helps.and_then(|it| it.cloak_helps(harm, taken, roll));
        if helps != Some(Effect::LessDamage) {
            return damage;
        }
        let is_player = (FIRST_CHARACTER_ID..=LAST_CHARACTER_ID).contains(&by);
        let left = cloaks::reduced(damage, is_player);
        let text = format!("Your cloak reduced the damage from {damage} down to {left}!");
        self.tell_target(target, text);
        left
    }

    /// A player lived through this much damage, and their cloak may cast its spell. Their connection
    /// does the rest, as that has to be stored.
    pub(super) fn weave(&mut self, harm: Harm, target: u32, damage: u32) {
        self.weave_by(roll(), harm, target, damage);
    }

    fn weave_by(&mut self, roll: f64, harm: Harm, target: u32, damage: u32) {
        if let Some(session) = self.sessions.get_mut(&target)
            && let Some(Effect::Spell(spell)) = session.cloak_helps(harm, damage, roll)
        {
            session.woven = Some(spell);
        }
    }
}

impl World {
    /// How much this character has earned that counts for its cloak, also if that isn't stored yet:
    /// then it's sure to be later, and the cloak can be elsewhere by then. `stored` is what its stats
    /// have, and `None` stands for those of a character in the world.
    pub(crate) fn earned_by(&self, character: u32, stored: Option<u64>) -> Option<u64> {
        let state = self.lock();
        let session = state.sessions.get(&character);
        let known = session.map(|it| it.details.stats.item_experience);
        let new = state.earned.get(&character);
        let new = new.map_or(0, |it| it.for_cloak());
        Some(stored.or(known)?.saturating_add(new))
    }
}

impl Presence {
    /// The character's cloak, if it has reached a level since the player last heard of that. They
    /// don't know yet about the last `untold` experience that they earned.
    pub(crate) fn risen_cloak(&self, untold: u64) -> Option<Risen> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let cloak = session.cloak.as_ref()?;
        let earned = session.details.stats.item_experience;
        let stack = cloak.grown(earned.saturating_sub(untold));
        let level = level(&stack);
        (level > cloak.told).then(|| Risen {
            id: cloak.id(),
            stack,
            level,
        })
    }

    /// The player hears of it now. The spell that the cloak had before doesn't work anymore, and
    /// `end_worn_spells` ends it. Returns `false` if the character doesn't wear the cloak anymore.
    pub(crate) fn tell_of_cloak(&self, risen: &Risen) -> bool {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        let Some(session) = sessions.and_then(|it| it.get_mut(&self.character)) else {
            return false;
        };
        let cloak = session.cloak.as_mut();
        let Some(cloak) = cloak.filter(|it| it.id() == risen.id) else {
            return false;
        };
        cloak.told = risen.level;
        session.item_spells.remove(&risen.id);
        true
    }

    /// Whether the character's cloak casts a spell that `take_woven` hasn't returned yet.
    pub(crate) fn weaves(&self) -> bool {
        let state = self.world();
        let session = state
            .as_ref()
            .and_then(|it| it.sessions.get(&self.character));
        session.is_some_and(|it| it.woven.is_some())
    }

    /// The spell that the character's cloak casts now.
    pub(crate) fn take_woven(&self) -> Option<u16> {
        let mut state = self.world()?;
        state.sessions.get_mut(&self.character)?.woven.take()
    }

    /// That spell couldn't be stored, so it's for later, unless the character died meanwhile or the
    /// cloak cast another one.
    pub(crate) fn weave_later(&self, spell: u16) {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        let session = sessions.and_then(|it| it.get_mut(&self.character));
        // Nothing hurts those who aren't mortal, so they've just died.
        if let Some(session) = session.filter(|it| it.life == Life::Mortal) {
            session.woven.get_or_insert(spell);
        }
    }

    /// Show everyone else near that the character's cloak cast a spell, which looks like this. Its
    /// own client is told by its connection.
    pub(crate) fn show_weaving(&self, (script, speed): (i32, f32), text: String) {
        let Some(mut state) = self.world() else {
            return;
        };
        let by = self.character;
        let Some(here) = state.place_of(by) else {
            return;
        };
        let effect = Fight::Effect {
            on: by,
            script,
            speed,
        };
        for fight in [effect, Fight::Weaves { by, text }] {
            state.show_fight(&here, Some(by), &fight);
        }
    }

    pub(crate) fn wears_cloak(&self, id: u32) -> bool {
        let state = self.world();
        let session = state
            .as_ref()
            .and_then(|it| it.sessions.get(&self.character));
        let cloak = session.and_then(|it| it.cloak.as_ref());
        cloak.is_some_and(|it| it.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::DamageType;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::WORN;
    use crate::items::definitions::{self, CHEVRON_CLOAK, PLAIN_CLOAK};
    use crate::store::Played;
    use crate::world::player_deaths::Blow;

    const ARI: u32 = FIRST_CHARACTER_ID;
    const BO: u32 = ARI + 1;
    const MONSTER: u32 = 0x8000_0001;

    /// Ari can have 1,000 health and wears such a cloak.
    fn cloaked(class: u32, level: u32) -> (Arc<World>, Presence) {
        let world = Arc::new(World::new());
        let stats = CharacterStats::new();
        let fellow = Fellow::new(ARI, "Ari", &stats);
        let setup = CharacterSetup::default();
        let ari = world.enter(0.0, fellow, setup, "a".into(), stats, Played::default());
        ari.wear_cloak(class, level);
        let mut state = world.lock();
        let session = state.sessions.get_mut(&ARI).unwrap();
        session.details.traits.max_vitals[0] = 1000;
        drop(state);
        (world, ari)
    }

    impl Presence {
        /// Put a cloak on that has this level, without storing it.
        pub(in crate::world) fn wear_cloak(&self, class: u32, level: u32) {
            let known = definitions::by_class(definitions::temporary());
            let stack = Stack::new((*known[&class]).clone(), 1).unwrap();
            let mut state = self.world().unwrap();
            let session = state.sessions.get_mut(&self.character).unwrap();
            session.cloak = Some(WornCloak {
                item: Item {
                    id: 1,
                    stack,
                    container: WORN,
                    place: cloaks::SLOT.bits(),
                },
                told: level,
            });
        }
    }

    fn texts(world: &World) -> Vec<String> {
        let mut state = world.lock();
        let fights = std::mem::take(&mut state.sessions.get_mut(&ARI).unwrap().fights);
        let texts = fights.into_iter().filter_map(|it| match it {
            Fight::Magic(text) => Some(text),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn a_cloak_takes_less_from_players_than_from_monsters() {
        let (world, _ari) = cloaked(PLAIN_CLOAK, 5);
        // 162 of 1,000 at level 5 is 4.05%.
        let soften = |roll, by| {
            let mut state = world.lock();
            state.soften_by(roll, Harm::Hit, by, ARI, (162, 162))
        };
        assert_eq!(soften(0.0406, BO), 162);
        assert_eq!(texts(&world), [""; 0]);
        assert_eq!(soften(0.0404, BO), 62);
        assert_eq!(
            texts(&world),
            ["Your cloak reduced the damage from 162 down to 62!"]
        );
        assert_eq!(soften(0.0404, MONSTER), 0);
        assert!(world.lock().sessions[&ARI].woven.is_none());
    }

    #[test]
    fn a_cloak_casts_its_spell_but_not_at_spells() {
        let (world, ari) = cloaked(CHEVRON_CLOAK, 5);
        let weave = |roll, harm| {
            world.lock().weave_by(roll, harm, ARI, 400);
            ari.take_woven()
        };
        assert_eq!(weave(0.101, Harm::Hit), None);
        assert_eq!(weave(0.099, Harm::Hit), Some(5753));
        assert_eq!(weave(0.099, Harm::Curse), Some(5753));
        assert_eq!(weave(0.0, Harm::Spell), None);
        let whole = (400, 400);
        let left = world.lock().soften_by(0.0, Harm::Hit, MONSTER, ARI, whole);
        assert_eq!(left, 400);
    }

    #[test]
    fn a_spell_that_waits_is_gone_once_the_character_dies() {
        let (world, ari) = cloaked(CHEVRON_CLOAK, 5);
        ari.weave_later(5753);
        assert!(ari.weaves());
        let blow = Blow {
            by: MONSTER,
            name: "Drudge",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        assert!(world.lock().hurt_player(0.0, ARI, 10_000, &blow).is_fatal);
        assert!(!ari.weaves());
        // The store only failed after that.
        ari.weave_later(5753);
        assert!(!ari.weaves());
        world.lock().sessions.get_mut(&ARI).unwrap().life = Life::Mortal;
        ari.weave_later(5753);
        assert_eq!(ari.take_woven(), Some(5753));
    }

    #[test]
    fn a_cloak_without_a_level_does_nothing() {
        for class in [PLAIN_CLOAK, CHEVRON_CLOAK] {
            let (world, ari) = cloaked(class, 0);
            let mut state = world.lock();
            let damage = (900, 900);
            assert_eq!(state.soften_by(0.0, Harm::Hit, MONSTER, ARI, damage), 900);
            state.weave_by(0.0, Harm::Hit, ARI, 900);
            drop(state);
            assert!(!ari.weaves());
        }
    }
}
