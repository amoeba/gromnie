//! The cloaks that players wear, which gain what these earn: see `crate::cloaks`.

use super::{Presence, Session, World};
use crate::cloaks::Cloak;
use crate::items::{Item, Stack};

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

    pub(crate) fn wears_cloak(&self, id: u32) -> bool {
        let state = self.world();
        let session = state
            .as_ref()
            .and_then(|it| it.sessions.get(&self.character));
        let cloak = session.and_then(|it| it.cloak.as_ref());
        cloak.is_some_and(|it| it.id() == id)
    }
}
