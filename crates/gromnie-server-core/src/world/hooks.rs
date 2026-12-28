//! What hangs on the hooks of houses, for everyone to see.
//!
//! The store has it, like what's in chests. The world reads it once, and then again
//! whenever someone opens a hook or changes what's there.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::containers::Container;
use super::homes::Homes;
use super::{Presence, State, World};
use crate::emotes::Pose;
use crate::fixtures::{Fixture, Kind};
use crate::hooks::{Hook, LIMIT};
use crate::items::definitions::by_class;
use crate::items::moves::Inventory;
use crate::items::{Item, Stack};
use crate::looks::clothing::Clothing;
use crate::movement::Snapshot;
use crate::store::{Store, StoreError};

/// What hangs on a hook now, if anything.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Hung {
    pub(crate) item: Option<Arc<Item>>,
    /// What that looks like, if it's clothing. `None` if the operator didn't import it.
    pub(crate) clothing: Option<Arc<Clothing>>,
    /// How often that changed. Clients only follow what has a higher number than the
    /// last.
    pub(crate) changes: u16,
    /// Whether nobody sees it. That's only possible for empty ones.
    pub(crate) is_hidden: bool,
    /// How often it was hidden or shown while it was empty.
    pub(crate) turns: u16,
}

impl Hung {
    pub(crate) fn stack(&self) -> Option<&Stack> {
        self.item.as_deref().map(|item| &item.stack)
    }
}

struct Placed {
    fixture: Arc<Fixture>,
    hook: Hook,
    hung: Hung,
}

#[derive(Default)]
pub(super) struct Hooks {
    /// All of them, by ID.
    placed: BTreeMap<u32, Placed>,
    /// Of what hung there since the start.
    clothing: BTreeMap<u32, Arc<Clothing>>,
}

/// Which clothing an item is, if it can hang on a hook.
fn clothing_of(item: &Item) -> Option<u32> {
    let definition = &item.stack.definition;
    definition.hooks.and(definition.clothing_id)
}

async fn load_clothing(
    store: &dyn Store,
    ids: Vec<u32>,
) -> Result<BTreeMap<u32, Arc<Clothing>>, StoreError> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let found = store.clothing(ids).await?.into_iter();
    Ok(found.map(|(id, it)| (id, Arc::new(it))).collect())
}

/// The IDs of the hooks at houses that somebody owns. What's on others is lost: the next
/// purchase removes it.
fn in_use(fixtures: &BTreeMap<u32, Arc<Fixture>>, homes: &Homes) -> Vec<u32> {
    let is_owned = |hook: &Hook| homes.get(hook.house).home.is_some();
    let hooks = fixtures.values().filter(|it| match &it.kind {
        Kind::Hook(hook) => is_owned(hook),
        _ => false,
    });
    hooks.map(|it| it.id).collect()
}

impl Hooks {
    /// Those among `fixtures`, with what the store has on them.
    pub(super) async fn load(
        store: &dyn Store,
        fixtures: &BTreeMap<u32, Arc<Fixture>>,
        homes: &Homes,
    ) -> Result<Self, StoreError> {
        let ids = in_use(fixtures, homes);
        let mut records = match ids.is_empty() {
            true => Vec::new(),
            false => store.list_items_of(&ids).await?,
        };
        let mut classes: Vec<u32> = records.iter().map(|(_, item)| item.class).collect();
        classes.sort_unstable();
        classes.dedup();
        let definitions = match classes.is_empty() {
            true => Vec::new(),
            false => store.item_definitions(&classes).await?,
        };
        let definitions = by_class(definitions);
        let mut placed = BTreeMap::new();
        for fixture in fixtures.values() {
            let Kind::Hook(hook) = fixture.kind else {
                continue;
            };
            let here = records.extract_if(.., |(owner, _)| *owner == fixture.id);
            let here = here.map(|(_, item)| item).collect();
            // Whoever opens the hook logs what's wrong with it.
            let (inventory, _) = Inventory::new(here, &definitions);
            let item = inventory.contents(0).next().cloned().map(Arc::new);
            let hung = Hung {
                item,
                ..Hung::default()
            };
            let hook = Placed {
                fixture: fixture.clone(),
                hook,
                hung,
            };
            placed.insert(fixture.id, hook);
        }
        let items = placed.values().filter_map(|it| it.hung.item.as_deref());
        let clothes: BTreeSet<u32> = items.filter_map(clothing_of).collect();
        let clothing = load_clothing(store, clothes.into_iter().collect()).await?;
        let mut hooks = Self { placed, clothing };
        for hook in hooks.placed.values_mut() {
            let id = hook.hung.item.as_deref().and_then(clothing_of);
            hook.hung.clothing = id.and_then(|id| hooks.clothing.get(&id).cloned());
        }
        Ok(hooks)
    }

    /// This doesn't know what's hidden: see `State::hung`.
    pub(super) fn get(&self, id: u32) -> Hung {
        let placed = self.placed.get(&id);
        placed.map(|it| it.hung.clone()).unwrap_or_default()
    }

    pub(super) fn hook(&self, id: u32) -> Option<Hook> {
        Some(self.placed.get(&id)?.hook)
    }

    pub(super) fn container(&self, id: u32) -> Option<Container> {
        let placed = self.placed.get(&id)?;
        let name = match placed.hung.stack() {
            Some(stack) => stack.definition.name.clone(),
            None => placed.fixture.name.clone(),
        };
        Some(Container {
            name,
            position: placed.fixture.position,
            radius: placed.fixture.kind.use_radius()?,
            // A hook has no width, but looks like what's on it, and that can be anything.
            width: placed.hung.stack().is_none().then_some(0.0),
        })
    }

    /// How many more items the hooks of this one's house can have.
    pub(super) fn left(&self, id: u32) -> usize {
        let house = self.hook(id).and_then(|hook| hook.house);
        let hooks = self.placed.values().filter(|it| it.hook.house == house);
        let used = hooks.filter(|it| it.hung.item.is_some()).count();
        LIMIT.saturating_sub(used)
    }
}

impl State {
    pub(super) fn set_hooks(&mut self, hooks: Hooks) {
        self.hooks = hooks;
    }

    /// What hangs on a hook. Nothing if it isn't one.
    pub(super) fn hung(&self, id: u32) -> Hung {
        let hung = self.hooks.get(id);
        Hung {
            is_hidden: hung.item.is_none() && self.hides_hooks(id),
            ..hung
        }
    }

    /// Whether this is a hook at a house whose empty hooks are hidden.
    pub(super) fn hides_hooks(&self, id: u32) -> bool {
        let house = self.hooks.hook(id).and_then(|hook| hook.house);
        house.is_some_and(|house| self.homes.hides_hooks(house))
    }

    /// The empty hooks of this house are hidden now, or aren't anymore.
    pub(super) fn turn_hooks(&mut self, house: u32) {
        let hooks = self.hooks.placed.values_mut();
        let empty = hooks.filter(|it| it.hook.house == Some(house) && it.hung.item.is_none());
        let places = empty.map(|it| {
            it.hung.turns = it.hung.turns.wrapping_add(1);
            it.fixture.position
        });
        for place in places.collect::<Vec<_>>() {
            self.tell_near([place; 2], None);
        }
    }

    /// The store has this on a hook, if it's one. Tell those near it if that's new. If
    /// nobody owns the house anymore, it's lost.
    pub(super) fn hang(&mut self, id: u32, item: Option<&Item>) {
        let house = self.hooks.hook(id).and_then(|hook| hook.house);
        let item = item.filter(|_| self.homes.get(house).home.is_some());
        let Some(placed) = self.hooks.placed.get_mut(&id) else {
            return;
        };
        if placed.hung.item.as_deref() == item {
            return;
        }
        let clothing = item.and_then(clothing_of);
        placed.hung.clothing = clothing.and_then(|id| self.hooks.clothing.get(&id).cloned());
        placed.hung.item = item.cloned().map(Arc::new);
        placed.hung.changes = placed.hung.changes.wrapping_add(1);
        let place = placed.fixture.position;
        self.tell_near([place; 2], None);
    }

    /// Someone else owns this house now, or nobody does. What hung there is lost.
    pub(super) fn clear_hooks(&mut self, house: u32) {
        let hooks = self.hooks.placed.iter();
        let hooks = hooks.filter(|(_, it)| it.hook.house == Some(house));
        let hooks: Vec<u32> = hooks.map(|(id, _)| *id).collect();
        for id in hooks {
            self.hang(id, None);
        }
    }
}

impl World {
    /// Find out what this looks like on a hook, before it hangs there. It's an error if the
    /// store failed.
    pub(crate) async fn prepare_to_hang(
        &self,
        store: &dyn Store,
        item: &Item,
    ) -> Result<(), StoreError> {
        let Some(id) = clothing_of(item) else {
            return Ok(());
        };
        if self.lock().hooks.clothing.contains_key(&id) {
            return Ok(());
        }
        let found = load_clothing(store, vec![id]).await?;
        self.lock().hooks.clothing.extend(found);
        Ok(())
    }
}

impl Presence {
    /// Reach for a hook, which everyone near sees, until `end_pose`. Returns how the
    /// character moves, for its own client, and whether it reaches up. `None` if it can't
    /// now, as while it jumps.
    pub(crate) fn reach_for_hook(&self, now: f64, id: u32) -> Option<(Snapshot, bool)> {
        let mut state = self.world()?;
        let hook = state.hooks.placed.get(&id)?.fixture.position;
        let session = state.sessions.get_mut(&self.character)?;
        let body = session.body.state();
        let is_gone = body.hidden || session.leaves_at.is_some() || session.is_falling();
        if is_gone || body.jump.is_some() {
            return None;
        }
        session.give_up();
        let height = f64::from(hook.origin[2] - session.body.position().origin[2]);
        let pose = Pose::reaching(height);
        let body = session.body.pose(pose);
        state.announce(self.character, now);
        Some((body, pose != Pose::reaching(0.0)))
    }
}
