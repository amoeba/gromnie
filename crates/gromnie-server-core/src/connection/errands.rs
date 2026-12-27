//! What a player asked for, while the character still walks there.
//!
//! In the retail captures, the server walked players up to whatever they used, picked
//! up or gave something to, unless they were near enough. The client says nothing
//! special when it gets there, so this goes by where it says that its character is.

use std::time::Duration;

use asheron_rs::enums::WeenieError;

use super::Connection;
use super::items::Request;
use super::waking::time_left;
use crate::world::errands::Goal;

/// How long someone can take to get there, in seconds. It's ACE's
/// `defaultMoveToTimeout` (`Player_Move.cs`), which isn't from retail. In the
/// captures, nobody took more than about 11 seconds, for 51 m.
const LONGEST: f64 = 15.0;

/// What to do on arrival.
#[derive(Debug)]
pub(super) enum Task {
    Use(u32),
    Move(Request),
}

impl Task {
    fn goal(&self) -> Goal {
        match self {
            Self::Use(target) => Goal::Use(*target),
            Self::Move(request) => Goal::PickUp(request.item()),
        }
    }
}

#[derive(Debug)]
pub(super) struct Errand {
    task: Task,
    ends_at: f64,
}

impl Errand {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, LONGEST)
    }
}

impl Connection {
    /// Do this now, or once the character has walked there if it's too far away.
    /// Ends what it was on its way to. Returns what the client is told.
    pub(super) async fn go_and_do(&mut self, task: Task) -> Vec<Vec<u8>> {
        let mut outputs = self.end_errand();
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.set_out(now, task.goal())) {
            self.errand = Some(Errand {
                task,
                ends_at: now + LONGEST,
            });
            outputs.extend(self.drain_mailbox());
        } else {
            outputs.extend(self.do_task(now, task).await);
        }
        outputs
    }

    /// This checks again whether it's possible.
    async fn do_task(&mut self, now: f64, task: Task) -> Vec<Vec<u8>> {
        match task {
            Task::Use(target) => self.use_object(now, target).await,
            Task::Move(request) => self.do_item_move(request).await,
        }
    }

    /// Do what the character came for if it's there now. If it isn't and the player
    /// `moves` it, that's off.
    pub(super) async fn go_on_with_errand(&mut self, moves: bool) -> Vec<Vec<u8>> {
        let Some(goal) = self.errand.as_ref().map(|errand| errand.task.goal()) else {
            return Vec::new();
        };
        let now = (self.now_fn)();
        let is_near = self.presence.as_ref().and_then(|it| it.is_near(goal));
        if is_near == Some(false) && !moves {
            return Vec::new();
        }
        let Some(Errand { task, .. }) = self.errand.take() else {
            return Vec::new();
        };
        let mut outputs = Vec::new();
        if is_near == Some(false) {
            return self.build_undone(&task, WeenieError::CantGetThere);
        }
        if is_near.is_none() && !moves {
            outputs.extend(self.halt());
        }
        outputs.extend(self.do_task(now, task).await);
        outputs
    }

    /// Stop walking to something. The client waits for an answer about it.
    pub(super) fn end_errand(&mut self) -> Vec<Vec<u8>> {
        self.stop_errand(WeenieError::ActionCancelled)
    }

    /// The same, because the character should be there by now.
    pub(super) fn time_out_errand(&mut self) -> Vec<Vec<u8>> {
        self.stop_errand(WeenieError::CantGetThere)
    }

    fn stop_errand(&mut self, reason: WeenieError) -> Vec<Vec<u8>> {
        let Some(Errand { task, .. }) = self.errand.take() else {
            return Vec::new();
        };
        // Another connection may play the character now.
        if !self.is_in_world() {
            return Vec::new();
        }
        let mut outputs = self.halt();
        outputs.extend(self.build_undone(&task, reason));
        outputs
    }

    fn halt(&mut self) -> Vec<Vec<u8>> {
        if let Some(presence) = &self.presence {
            presence.halt((self.now_fn)());
        }
        self.drain_mailbox()
    }

    /// In the captures, uses that didn't happen ended without an error.
    fn build_undone(&mut self, task: &Task, reason: WeenieError) -> Vec<Vec<u8>> {
        match task {
            Task::Use(_) => self.build_use_done(WeenieError::None),
            Task::Move(request) => self.build_item_refusal(request.item(), reason),
        }
    }
}
