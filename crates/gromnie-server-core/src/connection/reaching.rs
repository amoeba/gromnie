//! Reaching for a hook, before something hangs there or is taken off.
//!
//! In the retail captures of January 2017, characters did that 653 of the 676 times that
//! players moved something to or from a hook. The other 23 times, it happened at once, and
//! it isn't known why. Items that can't hang there are refused right away, and so is
//! everything while the character is busy or the house has reached its limit of hooks. Both
//! are ACE's (`Player.HandleActionPutItemInContainer_Verify`). Whether there's room, and
//! whether something is too heavy, only turns out once the character has reached for it.

use std::time::Duration;

use asheron_rs::enums::WeenieError;

use super::Connection;
use super::hooks::check_hook;
use super::items::{Request, reason};
use super::waking::time_left;

// How long it takes until the item moves, in seconds: medians in the captures.
/// Up, of 296
const UP_TIME: f64 = 0.7;
/// Down to the floor, of 240
const DOWN_TIME: f64 = 0.77;

/// What the character reaches for a hook for.
#[derive(Debug)]
pub(super) struct Reaching {
    request: Request,
    ends_at: f64,
}

impl Reaching {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, DOWN_TIME)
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
        });
        outputs.extend(self.drain_mailbox());
        if self.is_reaching() {
            outputs.extend(self.build_own_motion(&state, &state.motion));
        }
        outputs
    }

    /// The character has its hand there now.
    pub(super) async fn finish_reaching(&mut self, reaching: Reaching, now: f64) -> Vec<Vec<u8>> {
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
        match self.reaching.take() {
            Some(it) => self.build_item_refusal(it.request.item(), WeenieError::ActionCancelled),
            None => Vec::new(),
        }
    }
}
