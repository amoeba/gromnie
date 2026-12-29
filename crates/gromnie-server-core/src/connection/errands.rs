//! What a player asked for, while the character still walks there.
//!
//! In the retail captures, the server walked players up to whatever they used, picked
//! up or gave something to, unless they were near enough. The client says nothing
//! special when it gets there, so this goes by where it says that its character is.

use std::time::Duration;

use asheron_rs::enums::WeenieError;
use asheron_rs::gameactions::InventoryGiveObjectRequest;

use super::Connection;
use super::items::Request;
use super::waking::time_left;
use crate::movement::Position;
use crate::world::errands::{Goal, Progress};

/// How long someone can take to get there, in seconds. It's ACE's
/// `defaultMoveToTimeout` (`Player_Move.cs`), which isn't from retail. In the
/// captures, nobody took more than about 11 seconds, for 51 m.
const LONGEST: f64 = 15.0;
/// After this many seconds in the same place, someone doesn't get any nearer. In the captures,
/// retail told 395 players that they can't get there, half of them within 1.4 seconds of
/// setting out. This has to be longer than a second, as the client says once a second where
/// its character is if that changed (`time_between_position_events` in `CmdInterp.c` of the
/// client from September 2013, in Mag-nus/acclient-AI-RE at 6d74cf5).
const STANDING: f64 = 2.0;

/// What to do on arrival.
#[derive(Debug)]
pub(super) enum Task {
    Use(u32),
    Move(Request),
    Give(InventoryGiveObjectRequest),
    Trade(u32),
    /// Use this healing kit on this player.
    Heal {
        kit: u32,
        patient: u32,
    },
    /// Use this key on that.
    Unlock {
        key: u32,
        on: u32,
    },
    /// Use this lockpick on that.
    Pick {
        lockpick: u32,
        on: u32,
    },
}

impl Task {
    fn goal(&self) -> Goal {
        match self {
            Self::Use(target) => Goal::Use(*target),
            Self::Move(request) => Goal::PickUp(request.item()),
            Self::Give(request) => Goal::Give(request.target_id.0),
            Self::Trade(with) => Goal::Trade(*with),
            Self::Heal { patient, .. } => Goal::Heal(*patient),
            Self::Unlock { on, .. } | Self::Pick { on, .. } => Goal::Use(*on),
        }
    }
}

#[derive(Debug)]
pub(super) struct Errand {
    task: Task,
    ends_at: f64,
    /// Where the character and what it goes to were last, and since when.
    last: Option<([Position; 2], f64)>,
}

impl Errand {
    /// How long until the character isn't expected to get any nearer.
    pub(super) fn time_left(&self, now: f64) -> Duration {
        let end = time_left(self.ends_at, now, LONGEST);
        match self.last {
            Some((_, since)) => end.min(time_left(since + STANDING, now, STANDING)),
            None => end,
        }
    }

    fn note(&mut self, now: f64, progress: Option<Progress>) {
        let places = progress.map(|it| [it.here, it.there]);
        if places != self.last.map(|(places, _)| places) {
            self.last = places.map(|places| (places, now));
        }
    }
}

impl Connection {
    /// Do this now, or once the character has walked there if it's too far away.
    /// Ends what it was on its way to. Returns what the client is told.
    pub(super) async fn go_and_do(&mut self, task: Task) -> Vec<Vec<u8>> {
        if self.is_falling() {
            return self.build_undone(&task, WeenieError::YoureTooBusy);
        }
        let mut outputs = self.end_errand();
        if self.progress_to(task.goal()).is_some_and(|it| !it.is_near) {
            // What happened before this walk doesn't end it.
            outputs.extend(self.drain_mailbox());
        }
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        // Clients close a container with this once the player walked away. In the captures,
        // 3,583 of 3,596 such uses from 5 m or more closed it within half a second.
        let closes = matches!(task, Task::Use(id) if presence.is_some_and(|it| it.looks_into(id)));
        if !closes && presence.is_some_and(|presence| presence.set_out(now, task.goal())) {
            let mut errand = Errand {
                ends_at: now + LONGEST,
                last: None,
                task,
            };
            errand.note(now, self.progress_to(errand.task.goal()));
            self.errand = Some(errand);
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
            Task::Give(request) => self.do_gift(request).await,
            Task::Trade(with) => self.do_open_trade(now, with),
            Task::Heal { kit, patient } => self.do_start_healing(kit, patient).await,
            Task::Unlock { key, on } => self.do_unlock(key, on).await,
            Task::Pick { lockpick, on } => self.do_pick(lockpick, on).await,
        }
    }

    fn progress_to(&self, goal: Goal) -> Option<Progress> {
        self.presence.as_ref()?.progress_to(goal)
    }

    /// Do what the character came for if it's there now. If it isn't and the player
    /// `moves` it, that's off.
    pub(super) async fn go_on_with_errand(&mut self, moves: bool) -> Vec<Vec<u8>> {
        let Some(goal) = self.errand.as_ref().map(|errand| errand.task.goal()) else {
            return Vec::new();
        };
        let now = (self.now_fn)();
        let progress = self.progress_to(goal);
        let is_near = progress.map(|it| it.is_near);
        if is_near == Some(false) && !moves {
            if let Some(errand) = &mut self.errand {
                errand.note(now, progress);
            }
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
        if is_near.is_none() && matches!(task, Task::Trade(_)) {
            // Nobody is told anything about a trade with someone who isn't there.
            outputs.extend(self.build_undone(&task, WeenieError::CantGetThere));
            return outputs;
        }
        outputs.extend(self.do_task(now, task).await);
        outputs
    }

    /// Whether the character wanted to go through this portal, which it's in now. The
    /// walk is over then.
    pub(super) fn arrives_in(&mut self, portal: u32) -> bool {
        let is_goal = |errand: &mut Errand| errand.task.goal() == Goal::Use(portal);
        self.errand.take_if(is_goal).is_some()
    }

    /// Stop walking to something. The client waits for an answer about it.
    pub(super) fn end_errand(&mut self) -> Vec<Vec<u8>> {
        self.stop_errand(WeenieError::ActionCancelled)
    }

    /// The character doesn't get any nearer, or should be there by now. If it can do
    /// what it came for from where it is, it does. That goes for those who stop a bit too
    /// early, and for clients that can't walk.
    pub(super) async fn settle_errand(&mut self) -> Vec<Vec<u8>> {
        let goal = self.errand.as_ref().map(|errand| errand.task.goal());
        let progress = goal.and_then(|goal| self.progress_to(goal));
        if !progress.is_some_and(|it| it.is_enough) {
            let now = (self.now_fn)();
            if let Some(errand) = &mut self.errand {
                errand.note(now, progress);
                // Whoever they go to walked on.
                if progress.is_some() && !errand.time_left(now).is_zero() {
                    return Vec::new();
                }
            }
            return self.stop_errand(WeenieError::CantGetThere);
        }
        let Some(Errand { task, .. }) = self.errand.take() else {
            return Vec::new();
        };
        let mut outputs = self.halt();
        outputs.extend(self.do_task((self.now_fn)(), task).await);
        outputs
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

    /// The client was just told something that makes it stop walking.
    pub(super) fn forget_errand(&mut self) -> Vec<Vec<u8>> {
        match self.errand.take() {
            Some(Errand { task, .. }) => self.build_undone(&task, WeenieError::ActionCancelled),
            None => Vec::new(),
        }
    }

    /// Have the character stop where it is.
    pub(super) fn halt(&mut self) -> Vec<Vec<u8>> {
        if let Some(presence) = &self.presence {
            presence.halt((self.now_fn)());
        }
        self.drain_mailbox()
    }

    /// In the captures, whatever didn't happen also ended with these reasons.
    fn build_undone(&mut self, task: &Task, reason: WeenieError) -> Vec<Vec<u8>> {
        match task {
            Task::Use(_) | Task::Heal { .. } | Task::Unlock { .. } | Task::Pick { .. } => {
                let mut outputs = self.build_error(reason);
                outputs.extend(self.build_use_done(WeenieError::None));
                outputs
            }
            Task::Move(request) => self.build_item_refusal(request.item(), reason),
            Task::Give(request) => self.build_item_refusal(request.object_id.0, reason),
            Task::Trade(_) => self.build_error(reason),
        }
    }
}
