//! What takes a character some time: an NPC goes on talking after a pause, or when nobody answers
//! its question, a craft is
//! done after a clap or given up when nobody answers, food after it's eaten, a heal
//! after its motion, a lost packet of the client is asked for again, and someone who doesn't get to where
//! they walk stops. A host waits for that, as there are no timers here.

use std::time::Duration;

use super::Connection;
use crate::world::Presence;

impl Connection {
    /// How long until something that the character waits for is due. A host should
    /// call `wake` then. This changes with every datagram.
    pub fn wakes_in(&self) -> Option<Duration> {
        let now = (self.now_fn)();
        let craft = self.crafting.as_ref().map(|it| it.time_left(now));
        let altering = self.altering.as_ref().map(|it| it.time_left(now));
        let meal = self.meal.as_ref().map(|it| it.time_left(now));
        let healing = self.healing.as_ref().map(|it| it.time_left(now));
        let reaching = self.reaching.as_ref().map(|it| it.time_left(now));
        let talks = self.flow.talks.iter().map(|talk| talk.time_left(now));
        let dialogs = self.flow.dialogs.iter().map(|it| it.time_left(now));
        let turning = self.turning.as_ref().map(|it| it.time_left(now));
        let reading = self.reading.as_ref().map(|it| it.time_left(now));
        let casting = self.casting.as_ref().map(|it| it.time_left(now));
        let departing = self.departing.as_ref().map(|it| it.time_left(now));
        let attuning = self.attuning.as_ref().map(|it| it.time_left(now));
        let praying = self.praying.as_ref().map(|it| it.time_left(now));
        let recalling = self.recalling.as_ref().map(|it| it.time_left(now));
        let errand = self.errand.as_ref().map(|it| it.time_left(now));
        let bolt = self.presence.as_ref().and_then(|it| it.next_hit(now));
        let bolt = bolt.map(Duration::from_secs_f64);
        let service = self.presence.as_ref().and_then(|it| it.next_service(now));
        let service = service.map(Duration::from_secs_f64);
        let shot = self.presence.as_ref().and_then(|it| it.next_shot(now));
        let shot = shot.map(Duration::from_secs_f64);
        let view = self.presence.as_ref().and_then(|it| it.sees_more_in(now));
        let earned = self.earned_in(now);
        let enchantment = self.enchantment_ends_in(now);
        let on_item = self.item_enchantment_ends_in(now);
        let vitae = self.vitae_ends_in(now);
        let mana = self.mana_news_in(now);
        let mana = mana.into_iter().chain(self.repeats_mana_in(now));
        let loss = self.may_have_lost_house.then_some(Duration::ZERO);
        let actions = craft.into_iter().chain(loss).chain(meal).chain(healing);
        let actions = actions
            .chain(reaching)
            .chain(turning)
            .chain(reading)
            .chain(attuning)
            .chain(praying)
            .chain(recalling)
            .chain(casting)
            .chain(departing);
        let actions = actions.chain(altering);
        let actions = actions.chain(errand).chain(earned);
        let actions = actions.chain(self.raises_cloak_in(now));
        let weaves = self.presence.as_ref().is_some_and(Presence::weaves);
        let actions = actions.chain(weaves.then_some(Duration::ZERO));
        let actions = actions.chain(self.reads_spells_in(now));
        let actions = actions
            .chain(enchantment)
            .chain(on_item)
            .chain(vitae)
            .chain(mana)
            .chain(bolt)
            .chain(service)
            .chain(shot)
            .chain(view);
        let corpse = self.has_to_leave_corpse().then_some(Duration::ZERO);
        let lost = self.flow.received.time_left(now);
        let wanted = self.backlog.as_ref().filter(|it| it.is_wanted());
        let wanted = wanted.map(|_| Duration::ZERO);
        let packets = lost.into_iter().chain(wanted);
        let talks = talks.chain(dialogs);
        talks.chain(actions).chain(corpse).chain(packets).min()
    }

    /// Do one thing that's due now, if there is any. Returns the datagrams to send to
    /// the client. Unlike `next_push`, this must not be cancelled, or the client
    /// doesn't find out what happened.
    pub async fn wake(&mut self) -> Vec<Vec<u8>> {
        // The same as in `handle_datagram`
        let outputs = Box::pin(self.do_next()).await;
        self.tell_of_task();
        outputs
    }

    /// How long until the client should hear which of its packets arrived. A host should
    /// call `acknowledge` then.
    pub fn acknowledges_in(&self) -> Option<Duration> {
        if self.is_leaving() || self.flow.received.misses_any() {
            return None;
        }
        self.flow.acknowledgments.time_left((self.now_fn)())
    }

    /// Tell the client which of its packets arrived, if it's time for that. Returns the
    /// datagram to send. The client keeps its packets until then, so this waits while one is
    /// missing.
    ///
    /// Retail servers added this to another packet if they were just sending one. On its
    /// own, it was like here.
    pub fn acknowledge(&mut self) -> Vec<Vec<u8>> {
        if self.is_leaving() || self.flow.received.misses_any() {
            return Vec::new();
        }
        let now = (self.now_fn)();
        let newest = self.flow.acknowledgments.next(now);
        newest.map(|it| self.build_ack(it)).into_iter().collect()
    }

    async fn do_next(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = self.finish_started_page().await;
        outputs.extend(self.ask_for_lost_packets());
        outputs.extend(self.handle_held().await);
        outputs.extend(self.collect_experience().await);
        outputs.extend(self.raise_cloak_late().await);
        outputs.extend(self.begin_unread_spells().await);
        outputs.extend(self.hear_of_death());
        outputs.extend(self.end_late_questions().await);
        outputs.extend(self.end_enchantments().await);
        outputs.extend(self.tell_of_ended_on_items().await);
        outputs.extend(self.end_vitae());
        outputs.extend(self.tell_of_mana());
        outputs.extend(self.repeat_mana());
        outputs.extend(self.shoot().await);
        outputs.extend(self.go_on_with_bolts().await);
        outputs.extend(self.weave().await);
        outputs.extend(self.receive_services().await);
        outputs.extend(self.leave_corpse().await);
        let now = (self.now_fn)();
        let view = self.presence.as_ref().and_then(|it| it.sees_more_in(now));
        if view.is_some_and(|left| left.is_zero()) {
            outputs.extend(self.build_sightings());
        }
        if self.may_have_lost_house {
            outputs.extend(self.finish_loss().await);
            return outputs;
        }
        let reading = self.reading.take_if(|it| it.time_left(now).is_zero());
        if let Some(reading) = reading {
            if self.is_in_world() {
                outputs.extend(self.finish_reading(&reading).await);
            }
            return outputs;
        }
        if let Some(casting) = self.casting.take_if(|it| it.time_left(now).is_zero()) {
            if self.is_in_world() {
                outputs.extend(self.go_on_casting(casting).await);
            }
            return outputs;
        }
        let departing = self.departing.take_if(|it| it.time_left(now).is_zero());
        if let Some(departing) = departing {
            if self.is_in_world() {
                outputs.extend(self.depart(departing).await);
            }
            return outputs;
        }
        let attuning = self.attuning.take_if(|it| it.time_left(now).is_zero());
        if let Some(attuning) = attuning {
            outputs.extend(self.finish_attuning(&attuning).await);
            return outputs;
        }
        if let Some(praying) = self.praying.take_if(|it| it.time_left(now).is_zero()) {
            outputs.extend(self.finish_praying(&praying).await);
            return outputs;
        }
        let recalling = self.recalling.take_if(|it| it.time_left(now).is_zero());
        if let Some(recalling) = recalling {
            outputs.extend(self.finish_recall(recalling).await);
            return outputs;
        }
        let errand = self.errand.as_ref().map(|it| it.time_left(now));
        if errand.is_some_and(|left| left.is_zero()) {
            outputs.extend(self.settle_errand().await);
            return outputs;
        }
        if let Some(meal) = self.meal.take_if(|it| it.time_left(now).is_zero()) {
            // Another connection may play the character now.
            if self.is_in_world() {
                outputs.extend(self.go_on_eating(meal, now).await);
            }
            return outputs;
        }
        if let Some(healing) = self.healing.take_if(|it| it.time_left(now).is_zero()) {
            // Another connection may play the character now.
            if self.is_in_world() {
                outputs.extend(self.finish_healing(healing, now).await);
            }
            return outputs;
        }
        if let Some(reaching) = self.reaching.take_if(|it| it.time_left(now).is_zero()) {
            // Another connection may play the character now.
            if self.is_in_world() {
                outputs.extend(self.finish_reaching(reaching, now).await);
            }
            return outputs;
        }
        if let Some(altering) = self.altering.take_if(|it| it.time_left(now).is_zero()) {
            // Another connection may play the character now.
            if self.is_in_world() {
                outputs.extend(self.close_alteration(&altering));
            }
            return outputs;
        }
        let craft = self.crafting.take_if(|it| it.time_left(now).is_zero());
        outputs.extend(match craft {
            // Another connection may play the character now.
            Some(craft) if self.is_in_world() => self.go_on_crafting(craft).await,
            Some(_) => Vec::new(),
            None => match self.turning.take_if(|it| it.time_left(now).is_zero()) {
                Some(turning) => self.finish_turning(&turning),
                None => self.go_on_talking().await,
            },
        });
        outputs
    }
}

/// How long until `time`, for something that takes `longest` seconds at most.
pub(super) fn time_left(time: f64, now: f64, longest: f64) -> Duration {
    // The clock's numbers are so large that this is rounded, by less than a microsecond.
    const ROUNDING: f64 = 0.001;
    // If it's more, someone set the clock back, and there's no use in waiting.
    let left = Some(time - now).filter(|left| (0.0..=longest + ROUNDING).contains(left));
    Duration::from_secs_f64(left.unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Large numbers are rounded, so a time that was just set can look too far ahead.
    #[test]
    fn waits_do_not_end_early_because_of_rounding() {
        for longest in [1.8, 5.7] {
            for step in 0..1000 {
                let now = 1_798_000_000.0 + f64::from(step) * 0.0137;
                let left = time_left(now + longest, now, longest).as_secs_f64();
                assert!((left - longest).abs() < 1e-3, "{left} at {now}");
            }
        }
    }

    #[test]
    fn nobody_waits_longer_than_they_should() {
        assert_eq!(time_left(100.0, 50.0, 1.8), Duration::ZERO);
        assert_eq!(time_left(100.0, 100.5, 1.8), Duration::ZERO);
    }
}
