//! Reaching for a hook, before something hangs there or is taken off.
//!
//! In the retail captures of January 2017, characters did that 653 of the 676 times that
//! players moved something to or from a hook. The other 23 times, it happened at once, and
//! it isn't known why. Items that can't hang there are refused right away, and so is
//! everything while the character is busy or the house has reached its limit of hooks. Both
//! are ACE's (`Player.HandleActionPutItemInContainer_Verify`). Whether there's room, and
//! whether something is too heavy, only turns out once the character has reached for it.
//!
//! In the same way, someone in a fighting stance who changes what they hold gets into the
//! stance for that first.

use std::time::Duration;

use asheron_rs::enums::{EquipMask, WeenieError};

use super::Connection;
use super::hooks::check_hook;
use super::items::{Request, reason};
use super::waking::time_left;
use crate::items::{Item, hand};

// How long it takes until the item moves, in seconds: medians in the captures.
/// Up, of 296
const UP_TIME: f64 = 0.7;
/// Down to the floor, of 240
const DOWN_TIME: f64 = 0.77;

/// The longest that anyone needs for another stance, and the first arrow of a slow crossbow
const LONGEST_CHANGE: f64 = 4.0;

/// How the character moves before an item does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// It reaches for a hook.
    Hook,
    /// It gets into the stance for what it holds then.
    Stance,
}

/// What the character does that for.
#[derive(Debug)]
pub(super) struct Reaching {
    request: Request,
    ends_at: f64,
    way: Way,
}

impl Reaching {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        let longest = match self.way {
            Way::Hook => DOWN_TIME,
            Way::Stance => LONGEST_CHANGE,
        };
        time_left(self.ends_at, now, longest)
    }
}

impl Connection {
    pub(super) fn is_reaching(&self) -> bool {
        self.reaching.is_some()
    }

    /// The hook that this puts something on, or takes it off, or why that can't work.
    /// `None` if it's about something else.
    pub(super) async fn hook_for(&self, request: &Request) -> Result<Option<u32>, WeenieError> {
        let is_hook = |id: u32| {
            let reached = self.presence.as_ref().and_then(|it| it.reach_into(id));
            reached.is_some_and(|it| it.is_ok_and(|it| it.hook.is_some()))
        };
        if request.drops() {
            return Ok(None);
        }
        let item = request.item();
        let target = request.target().filter(|id| is_hook(*id));
        let Some(id) = Some(item).filter(|id| is_hook(*id)).or(target) else {
            return Ok(None);
        };
        if self.is_traded(item) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        if self.is_busy() {
            return Err(WeenieError::YoureTooBusy);
        }
        let Some((hook, contents)) = self.reach_into(id).await? else {
            return Ok(None);
        };
        if contents.carried(item).is_err() {
            let (character_id, _) = self.actor_identity();
            let inventory = self.load_items(character_id).await;
            let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
            check_hook(&hook, &contents, inventory.carried(item).map_err(reason)?)?;
        }
        Ok(Some(hook.container))
    }

    /// Start to reach for a hook. Returns what the client is told.
    pub(super) async fn reach_for(&mut self, hook: u32, request: Request) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let Some((state, is_up)) = presence.and_then(|it| it.reach_for_hook(now, hook)) else {
            return self.finish_item_move(request).await;
        };
        // The client stops walking for the motion.
        let mut outputs = self.forget_errand();
        // Before the mailbox is read, as news of their death in it ends this.
        self.reaching = Some(Reaching {
            request,
            ends_at: now + if is_up { UP_TIME } else { DOWN_TIME },
            way: Way::Hook,
        });
        outputs.extend(self.drain_mailbox());
        if self.is_reaching() {
            outputs.extend(self.build_own_motion(&state, &state.motion));
        }
        outputs
    }

    /// What the character has after this, if that changes what's in its hands while it's ready
    /// to fight. `None` too if it can't work, which `finish_item_move` finds out again.
    ///
    /// Only for what the captures show: putting something on, or into a pack.
    async fn with_other_hands(&self, request: &Request) -> Option<Vec<Item>> {
        let presence = self.presence.as_ref();
        let presence = presence.filter(|it| it.is_ready_to_fight())?;
        let id = request.item();
        let is_about_hands = match request {
            Request::Wear(wear) => hand(wear.slot).is_some() || wear.slot == EquipMask::AMMUNITION,
            Request::Put(_) => presence.holds(id),
            _ => false,
        };
        if !is_about_hands || self.is_traded(id) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await?;
        let planned = match request {
            Request::Wear(wear) => {
                // Nobody changes their stance for what they can't wield.
                if !self.can_wield(character_id, &inventory, id).await.ok()? {
                    return None;
                }
                inventory.wear(id, wear.slot).ok()?.0
            }
            Request::Put(put) => {
                let to = match put.container_id.0 {
                    to if to == character_id => 0,
                    to if inventory.has(to) => to,
                    _ => return None,
                };
                inventory.put(id, to, put.slot_index).ok()?.0
            }
            _ => return None,
        };
        Some(inventory.after(&planned, &[]))
    }

    /// Do it, but someone in a fighting stance may need another one first. Returns what the
    /// client is told.
    pub(super) async fn move_with_stance(&mut self, request: Request) -> Vec<Vec<u8>> {
        let after = self.with_other_hands(&request).await;
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let time = after.and_then(|after| presence?.change_hands(now, &after));
        let Some(time) = time else {
            return self.finish_item_move(request).await;
        };
        // As above, before the mailbox is read
        self.reaching = Some(Reaching {
            request,
            ends_at: now + time,
            way: Way::Stance,
        });
        self.drain_mailbox()
    }

    /// The character has its hand there now, or is in its new stance.
    pub(super) async fn finish_reaching(&mut self, reaching: Reaching, now: f64) -> Vec<Vec<u8>> {
        if reaching.way == Way::Stance {
            let mut outputs = self.finish_item_move(reaching.request).await;
            // If that didn't work, another stance follows.
            self.keep_hands();
            outputs.extend(self.drain_mailbox());
            return outputs;
        }
        let stands = self.presence.as_ref().and_then(|it| it.end_reach(now));
        let mut outputs = match stands {
            Some(state) => self.build_own_motion(&state, &state.motion),
            None => Vec::new(),
        };
        outputs.extend(self.finish_item_move(reaching.request).await);
        outputs
    }

    /// Nothing comes of it. The client waits for an answer about the item.
    pub(super) fn stop_reaching(&mut self) -> Vec<Vec<u8>> {
        self.keep_hands();
        match self.reaching.take() {
            Some(it) => self.build_item_refusal(it.request.item(), WeenieError::ActionCancelled),
            None => Vec::new(),
        }
    }

    /// The character goes on holding what it does, if it was about to change that.
    pub(super) fn keep_hands(&self) {
        if let Some(presence) = &self.presence {
            presence.keep_hands();
        }
    }
}
