//! Casting spells: what players ask for, and what they and others see and hear.
//! `world::casting` decides what a spell does.
//!
//! The order of all this, the texts and the times are those of retail captures from
//! January 2017, where others cast the same spells about 1,400 times, apart from those about
//! lifestones and portals.

use std::time::Duration;

use asheron_rs::enums::{ChatFragmentType, EquipMask, PropertyInt, SkillId, Sound, WeenieError};
use asheron_rs::gameactions::{MagicCastTargetedSpell, MagicCastUntargetedSpell};
use asheron_rs::messages::s2c::CommunicationHearSpeech;
use asheron_rs::types::{LayeredSpellId, ObjectId};

use super::Connection;
use super::item_spells::check;
use super::items::parse;
use super::waking::time_left;
use crate::combat::USUAL_BLOW;
use crate::components;
use crate::emotes::Pose;
use crate::enchantments::{Enchantment, Standing, WeaponAura};
use crate::experience::CharacterStats;
use crate::items::enchanted::Enchanted;
use crate::items::moves::Inventory;
use crate::items::{Item, Stack, is_item_id};
use crate::mana_conversion;
use crate::movement::Position;
use crate::protocol::{self, OPCODE_COMMUNICATION_HEAR_SPEECH};
use crate::skills;
use crate::spells::SpellRecord;
use crate::world::Presence;
use crate::world::casting::{Cast, FIZZLE, HIDE, Landing, Refusal, Source, count};
use crate::world::examine::roll;
use crate::world::fights::Fight;

const MANA_CONVERSION: u32 = SkillId::ManaConversion as u32;
/// Longer than any part of a spell, in seconds.
const LONGEST: f64 = 10.0;
/// How long after a recall works the character is gone, in seconds. It's the median of the
/// captures, and ACE has the same.
const DEPARTURE_TIME: f64 = 2.0;

/// How long the gesture of a staff takes until the spell works, and how long after that until the
/// next one, in seconds. They're the lengths of `UseMagicStaff` in the motion table of characters
/// (0x09000001 in client_portal.dat). It took 1.82 and 2.34 seconds in the only captured cast.
const STAFF_TIME: [f32; 2] = [1.8, 2.27];

/// A spell that the character casts.
#[derive(Debug)]
pub(super) struct Casting {
    stage: Stage,
    ends_at: f64,
}

#[derive(Debug)]
enum Stage {
    /// The character turns to the target.
    Turning(Cast),
    /// It makes the gestures that come before that of a harder spell. The number says how many
    /// of them began.
    PoweringUp(Cast, usize),
    /// It makes the gesture, and the spell works at the end.
    Gesturing(Cast),
    /// The next spell has to wait.
    Recovering,
}

impl Casting {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, LONGEST)
    }
}

/// Someone whom a spell takes away in a moment, whatever they do until then. In the captures,
/// 105 were hit first, and others walked up to 17 m.
#[derive(Debug)]
pub(super) struct Departing {
    /// The name of the spell, for the log.
    spell: String,
    to: Position,
    ends_at: f64,
}

impl Departing {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, DEPARTURE_TIME)
    }
}

impl Connection {
    /// Cast a spell on something, or on nothing. The client waits until it's told that
    /// this is done, so there's always an answer.
    pub(super) async fn handle_cast(&mut self, targeted: bool, data: &[u8]) -> Vec<Vec<u8>> {
        let (own, _) = self.actor_identity();
        let request = if targeted {
            let request: Option<MagicCastTargetedSpell> = parse(data);
            request.map(|it| (it.object_id.0, it.spell_id))
        } else {
            let request: Option<MagicCastUntargetedSpell> = parse(data);
            request.map(|it| (own, it.spell_id))
        };
        let Some((target, spell)) = request else {
            self.log(&format!("UNPARSEABLE_CAST size={}", data.len()));
            return self.build_use_done(WeenieError::None);
        };
        // Clients ask for the next spell again and again.
        if self.is_busy() {
            return self.build_cast_error(WeenieError::YoureTooBusy);
        }
        let (spell, stats) = match self.find_spell(&spell).await {
            Ok(found) => found,
            Err(reason) => return self.build_use_done(reason),
        };
        // 0 if they didn't train the school.
        let skill = skill_level(&stats, spell.skill).unwrap_or_default();
        let Some((effect, pose)) = spell.effect() else {
            // ACE says this about spells that it doesn't have.
            let text = format!("{} spell not implemented, yet!", spell.name);
            let mut outputs = self.build_typed_textbox_string(&text, ChatFragmentType::System);
            outputs.extend(self.build_use_done(WeenieError::MagicInvalidSpellType));
            return outputs;
        };
        let Some(items) = self.load_payment(own).await else {
            return self.build_use_done(WeenieError::ActionCancelled);
        };
        if !components::has_all(&items, &spell) {
            return self.build_cast_error(WeenieError::YouDontHaveAllTheComponents);
        }
        let now = (self.now_fn)();
        let is_kept = |it: &Presence| it.cannot_escape(now);
        // In the captures, this came at once, 12 times. ACE only checks when the spell works.
        if effect.dispels() && self.presence.as_ref().is_some_and(is_kept) {
            return self.build_cast_error(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        let fizzles = roll() >= spell.chance(skill);
        // As in retail, what counts is how much it takes this time, not without the skill.
        let thrift = skill_level(&stats, MANA_CONVERSION);
        let wand = wand(&items);
        let aura = stats.enchantments.weapon_aura();
        let thrift = thrift.map(|skill| with_wand(skill, wand, &aura));
        let is_for_items = effect.is_for_items();
        let presence = self.presence.as_ref().filter(|_| is_for_items);
        // As in ACE (`CalculateManaUsage` in `Creature_Magic.cs`), this also counts what the spell
        // won't work on, if it's for another player. The captured costs fit for the caster.
        let pieces = presence.and_then(|it| it.pieces_worn_by(target));
        let more = spell.mana_per_piece.saturating_mul(pieces.unwrap_or(0));
        let mana = spell.mana.saturating_add(more);
        let cost = mana_conversion::cost((mana, spell.power), fizzles, thrift, roll);
        // The target can be an item too. One in someone's hands is as good as whoever holds it.
        let own_item = items.carried(target).ok().filter(|_| is_for_items);
        let held = presence.and_then(|it| it.holder_of(target));
        let held = held.filter(|_| own_item.is_none());
        let lying = presence.and_then(|it| it.lying_item(target));
        let lying = lying.map(|(item, _)| item.stack.definition);
        let unfit = match (own_item, &held) {
            (Some(item), _) if !spell.fits(&item.stack.definition) => {
                Some(item.stack.definition.name.clone())
            }
            (None, Some((_, item))) if !spell.fits(item) => Some(item.name.clone()),
            (None, None) => {
                let unfit = lying.filter(|item| !spell.fits(item));
                unfit.map(|item| item.name.clone())
            }
            _ => None,
        };
        let bolt = spell.bolt();
        let boost = wand
            .zip(bolt)
            .map(|(wand, bolt)| wand.spell_damage(bolt.kind, &aura));
        let blow = wand.map(|wand| wand.blow(&stats, spell.skill));
        let cast = Cast {
            source: None,
            boost: boost.unwrap_or(1.0),
            blow: blow.unwrap_or(USUAL_BLOW),
            fizzles,
            mana: cost.mana,
            mana_if_fizzled: cost.mana_if_fizzled,
            effect,
            pose,
            power_ups: spell.power_ups(),
            held: held.is_some().then_some(target),
            target: held.map_or(target, |(holder, _)| holder),
            is_on_own_item: own_item.is_some(),
            worn: own_item
                .filter(|item| item.worn_in().is_some())
                .map(|item| item.stack.definition.name.clone()),
            skill,
            spell,
        };
        if let Some(name) = unfit {
            return self.build_refused_cast(&cast, Refusal::WrongTarget(name));
        }
        self.start_casting(cast, cost.practiced).await
    }

    /// Cast the spell that a wand has of its own. `None` if it isn't a wand with one that the
    /// character has.
    ///
    /// The order and the errors are from the captures, which have 258 uses of such wands. For low
    /// mana and Arcane Lore, ACE has other errors.
    pub(super) async fn cast_from_wand(&mut self, id: u32, target: u32) -> Option<Vec<Vec<u8>>> {
        if !self.has_character() || !is_item_id(id) {
            return None;
        }
        let (own, _) = self.actor_identity();
        // Whoever uses something else finds out about a failure there.
        let inventory = self.load_items(own).await?;
        let item = inventory.carried(id).ok()?;
        let number = item.stack.definition.casts_on_others()?;
        if self.is_busy() {
            // Without the error that others who are busy get: 28 times.
            return Some(self.build_use_done(WeenieError::YoureTooBusy));
        }
        if self.is_traded(id) {
            return Some(self.build_use_done(WeenieError::TradeItemBeingTraded));
        }
        if item.worn_in().is_none() {
            // As in ACE (`HandleActionUseWithTarget` in `Player_Use.cs`)
            let name = &item.stack.definition.name;
            let mut outputs = self.build_status(&format!("You must wield the {name} to use it."));
            outputs.extend(self.build_use_done(WeenieError::None));
            return Some(outputs);
        }
        let begun = self.start_wand_spell(item, number, target).await;
        Some(begun.unwrap_or_else(|reason| self.build_use_done(reason)))
    }

    async fn start_wand_spell(
        &mut self,
        wand: &Item,
        number: u16,
        target: u32,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let (own, _) = self.actor_identity();
        let stats = self.load_stats(own).await?;
        if let Some(Err(trouble)) = check(&wand.stack, &stats) {
            let mut outputs = self.build_trouble(trouble);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(outputs);
        }
        let spell = self.world.spell(&*self.store, number).await;
        let spell = spell.map_err(|err| {
            self.log(&format!("STORE_ERROR spells: {err}"));
            WeenieError::ActionCancelled
        })?;
        let definition = &wand.stack.definition;
        let pose = definition.gesture.and_then(Pose::using_wand);
        let effect = spell.as_ref().and_then(|it| it.effect());
        // TODO: Spells for items, which can cost more and be for what someone holds.
        let effect = effect.filter(|(effect, _)| !effect.is_for_items());
        let Some((spell, (effect, _), pose)) = spell
            .zip(effect)
            .zip(pose)
            .map(|((spell, effect), pose)| (spell, effect, pose))
        else {
            let class = definition.class;
            self.log(&format!("UNUSABLE_SPELL {number} of item {class}"));
            return Err(WeenieError::ActionCancelled);
        };
        let aura = stats.enchantments.weapon_aura();
        let thrift = skill_level(&stats, MANA_CONVERSION);
        let thrift = thrift.map(|skill| with_wand(skill, Some(&wand.stack), &aura));
        let full = (wand_cost(spell.mana), spell.power);
        // These never fizzle, as in ACE. None of the captured ones did.
        let cost = mana_conversion::cost(full, false, thrift, roll);
        let boost = spell.bolt();
        let boost = boost.map(|bolt| wand.stack.spell_damage(bolt.kind, &aura));
        let [lands, recovers] = STAFF_TIME;
        let cast = Cast {
            held: None,
            is_on_own_item: false,
            worn: None,
            source: Some(Source {
                item: wand.id,
                mana: cost.mana,
                left: wand.stack.mana().map_or(0, |(left, _)| left),
            }),
            boost: boost.unwrap_or(1.0),
            // As in ACE, it goes by the caster's own skill, unlike how hard it is to resist.
            blow: wand.stack.blow(&stats, spell.skill),
            fizzles: false,
            mana: 0,
            mana_if_fizzled: cost.mana_if_fizzled,
            effect,
            pose,
            power_ups: Vec::new(),
            target,
            // As in ACE
            skill: definition.spellcraft.unwrap_or(0),
            spell: SpellRecord {
                lands,
                recovers,
                ..spell
            },
        };
        Ok(self.start_casting(cast, cost.practiced).await)
    }

    /// Begin a spell for which the character has everything, unless it can't reach the target.
    /// `practiced` is `mana_conversion::Cost::practiced`.
    async fn start_casting(&mut self, cast: Cast, practiced: Option<u32>) -> Vec<Vec<u8>> {
        let (own, name) = self.actor_identity();
        let target = cast.target;
        let Some(aimed) = self.presence.as_ref().map(|it| it.aim(&cast)) else {
            return self.build_use_done(WeenieError::ActionCancelled);
        };
        let turning = match aimed {
            Ok(turning) => turning,
            Err(refusal) => return self.build_refused_cast(&cast, refusal),
        };
        self.log(&format!(
            "{name} ({own}) casts {} on 0x{target:08X}",
            cast.spell.name
        ));
        let mut outputs = self.end_errand();
        if let Some(presence) = &self.presence {
            presence.start_cast();
            if turning > 0.0 {
                presence.turn_to(cast.target);
            }
        }
        outputs.extend(self.drain_mailbox());
        // In the captures, this came at once, long before the spell worked.
        if let Some(difficulty) = practiced
            && let Some(skill) = skills::info(MANA_CONVERSION)
            && let Some(_locks) = self.lock_items(None).await
        {
            outputs.extend(self.practice(skill, difficulty).await);
        }
        if turning == 0.0 {
            outputs.extend(self.begin_gesture(cast));
            return outputs;
        }
        self.casting = Some(Casting {
            ends_at: (self.now_fn)() + turning,
            stage: Stage::Turning(cast),
        });
        outputs
    }

    /// The spell, if the character knows it, and what the character can do.
    async fn find_spell(
        &self,
        id: &LayeredSpellId,
    ) -> Result<(SpellRecord, CharacterStats), WeenieError> {
        let (character_id, _) = self.actor_identity();
        let stats = self.load_stats(character_id).await?;
        if id.layer != 0 || !stats.spells.known().contains(&id.id.0) {
            return Err(WeenieError::MagicInvalidSpellType);
        }
        let spell = self
            .world
            .spell(&*self.store, id.id.0)
            .await
            .map_err(|err| {
                self.log(&format!("STORE_ERROR spells: {err}"));
                WeenieError::ActionCancelled
            })?;
        let spell = spell.ok_or(WeenieError::MagicInvalidSpellType)?;
        Ok((spell, stats))
    }

    /// In the captures, these came as an error, and the client was told that it's done
    /// without one.
    pub(super) fn build_cast_error(&mut self, reason: WeenieError) -> Vec<Vec<u8>> {
        let mut outputs = self.build_error(reason);
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }

    fn build_refused_cast(&mut self, cast: &Cast, refusal: Refusal) -> Vec<Vec<u8>> {
        match refusal {
            Refusal::WrongTarget(name) => {
                // As in ACE
                let text = format!("{} cannot be cast on {name}.", cast.spell.name);
                let mut outputs = self.build_status(&text);
                outputs.extend(self.build_use_done(WeenieError::None));
                outputs
            }
            // For the spells of wands, retail only said that they're done: 27 times.
            Refusal::Error(reason @ WeenieError::YouAreUnpreparedToCastASpell)
                if cast.source.is_some() =>
            {
                self.build_use_done(reason)
            }
            Refusal::Error(
                reason @ (WeenieError::YouDontHaveEnoughManaToCast
                | WeenieError::ItemDoesntHaveEnoughMana
                | WeenieError::YouAreUnpreparedToCastASpell),
            ) => self.build_cast_error(reason),
            Refusal::Error(reason) => self.build_use_done(reason),
        }
    }

    /// Something that the character waited for is over.
    pub(super) async fn go_on_casting(&mut self, casting: Casting) -> Vec<Vec<u8>> {
        match casting.stage {
            Stage::Turning(cast) => self.begin_gesture(cast),
            Stage::PoweringUp(cast, begun) => self.make_gesture(cast, begun),
            Stage::Gesturing(cast) => self.land_cast(&cast).await,
            Stage::Recovering => self.build_use_done(WeenieError::None),
        }
    }

    fn begin_gesture(&mut self, mut cast: Cast) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let begun = self.presence.as_ref().map(|it| it.begin_cast(now, &cast));
        let state = match begun {
            Some(Ok(state)) => state,
            Some(Err(refusal)) => return self.build_refused_cast(&cast, refusal),
            None => return self.build_use_done(WeenieError::ActionCancelled),
        };
        // The gesture ends a walk that began while the character turned.
        let mut outputs = self.forget_errand();
        let clash = self.presence.as_ref().and_then(|it| it.clash(now, &cast));
        if let Some(text) = clash {
            cast.fizzles = true;
            // As in ACE, this also goes for the spell of a wand, which then pays for it.
            match &mut cast.source {
                Some(source) => source.mana = cast.mana_if_fizzled,
                None => cast.mana = cast.mana_if_fizzled,
            }
            outputs.extend(self.build_typed_textbox_string(text, ChatFragmentType::Magic));
        }
        if cast.source.is_none() {
            let (id, name) = self.actor_identity();
            outputs.extend(self.build_spell_words(id, &name, &cast.spell.words));
        }
        outputs.extend(self.build_own_motion(&state, &state.motion));
        self.casting = Some(gesturing(cast, 0, now));
        outputs
    }

    /// A gesture before the spell's own is over, and so many of them began.
    fn make_gesture(&mut self, cast: Cast, begun: usize) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let state = presence.and_then(|it| it.go_on_with_cast(now, &cast, begun));
        self.casting = Some(gesturing(cast, begun, now));
        let motion = state.map(|state| self.build_own_motion(&state, &state.motion));
        motion.unwrap_or_default()
    }

    /// The character is gone from where it cast a recall.
    pub(super) async fn depart(&mut self, departing: Departing) -> Vec<Vec<u8>> {
        let go = |it: &Presence, now| it.go_to(now, departing.to);
        self.teleport_with(&departing.spell, go).await
    }

    async fn land_cast(&mut self, cast: &Cast) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        let mut unpaid = None;
        if let Some(source) = &cast.source {
            match self.drain_wand(source).await {
                Some(drained) => outputs = drained,
                None => {
                    unpaid = Some(Cast {
                        fizzles: true,
                        ..cast.clone()
                    });
                }
            }
        }
        let cast = unpaid.as_ref().unwrap_or(cast);
        let now = (self.now_fn)();
        let landing = self
            .presence
            .as_ref()
            .and_then(|it| it.land_cast(now, cast));
        let Some(mut landing) = landing else {
            outputs.extend(self.build_use_done(WeenieError::ActionCancelled));
            return outputs;
        };
        // Before the mailbox is read, as news of their death in it ends the recall.
        if let Landing::Recalls(to) = landing {
            self.departing = Some(Departing {
                spell: cast.spell.name.clone(),
                to,
                ends_at: now + DEPARTURE_TIME,
            });
        }
        // Clients read packets in the order in which they're built. Those who change their
        // own health, stamina or mana stand first, and see the effect before they read
        // about it. That's how most of 900 captured casts were.
        // So were 7,664 casts with the gesture of Heal Other I.
        // Dispels were as harmful spells there.
        let helps = cast.effect.helps_others()
            && !cast.effect.dispels()
            && cast.target != self.actor_identity().0;
        // So were those that protect what the caster wears.
        let on_vitals = matches!(landing, Landing::Restored(..) | Landing::Moved(_))
            || landing == Landing::Protects
            || helps && !matches!(landing, Landing::Fizzled(_));
        if on_vitals {
            outputs.extend(self.build_end_of_gesture(now));
        }
        // Mana comes first, then health.
        outputs.extend(self.drain_mailbox());
        if cast.source.is_none() {
            outputs.extend(self.burn_components(cast).await);
        }
        let mut suffix = String::new();
        if landing == Landing::Enchanted {
            match self.enchant(&cast.spell).await {
                Some((enchantment, standing)) => {
                    outputs.extend(enchantment);
                    suffix = self.describe_standing(&cast.spell, standing).await;
                }
                None => landing = Landing::Failed(WeenieError::ActionCancelled),
            }
        }
        if landing == Landing::Dispels {
            match self.dispel(&cast.spell).await {
                Some((ended, text)) => {
                    outputs.extend(ended);
                    suffix = text;
                }
                None => landing = Landing::Failed(WeenieError::ActionCancelled),
            }
        }
        if let Landing::DispelsOther(_) = &landing {
            match self.dispel_other(cast).await {
                Some(text) => suffix = text,
                None => landing = Landing::Failed(WeenieError::ActionCancelled),
            }
        }
        if let Landing::EnchantedOther(_) = &landing {
            match self.enchant_other(&cast.spell, cast.target).await {
                Some(standing) => suffix = self.describe_standing(&cast.spell, standing).await,
                None => landing = Landing::Failed(WeenieError::ActionCancelled),
            }
        }
        let mut protected = Vec::new();
        let harmed = match landing {
            Landing::HarmsItem(item) => Some(item),
            _ => None,
        };
        if landing == Landing::Protects || harmed.is_some() {
            let is_lying = |it: &Presence| it.lying_item(cast.target).is_some();
            let changed = match self.presence.as_ref().is_some_and(is_lying) {
                true => self.enchant_on_ground(cast).await,
                false => self.enchant_items(cast, harmed).await,
            };
            match changed {
                Some(items) => protected = items,
                None => landing = Landing::Failed(WeenieError::ActionCancelled),
            }
        }
        if let Landing::Weakened(_, standing)
        | Landing::EnchantedLock(_, standing)
        | Landing::WeakenedItem(_, _, standing) = &landing
        {
            suffix = self.describe_standing(&cast.spell, *standing).await;
        }
        if let Some(presence) = &self.presence
            && matches!(landing, Landing::Enchanted | Landing::Dispels)
        {
            presence.show_enchanted(cast);
        }
        outputs.extend(self.drain_mailbox());
        let spell = &cast.spell.name;
        let text = match &landing {
            Landing::Fizzled(_) => {
                outputs.extend(self.build_error(WeenieError::YourSpellFizzled));
                None
            }
            Landing::Failed(reason) | Landing::Tied(reason) | Landing::Useless(reason) => {
                outputs.extend(self.build_error(reason.clone()));
                None
            }
            Landing::Resisted(name) | Landing::ItemResisted(_, name) => {
                Some(format!("{name} resists your spell"))
            }
            Landing::Restored(points, vital) => Some(format!(
                "You cast {spell} and restore {} of your {vital}.",
                count(*points)
            )),
            Landing::Moved([(lost, from), (gained, to)]) => {
                // Also the two spaces are from the captures. They have no spell that gave
                // nothing.
                let lost = match lost {
                    0 => format!("fail to affect your  {from}"),
                    _ => format!("lose {} of {from}", count(*lost)),
                };
                Some(format!(
                    "You cast {spell} on yourself and {lost} and also gain {} of {to}",
                    count(*gained)
                ))
            }
            Landing::Enchanted | Landing::Dispels => {
                Some(format!("You cast {spell} on yourself{suffix}"))
            }
            Landing::Helped(name, points, vital) => Some(format!(
                "With {spell} you restore {} of {vital} to {name}.",
                count(*points)
            )),
            Landing::Weakened(name, _)
            | Landing::EnchantedOther(name)
            | Landing::DispelsOther(name)
            | Landing::EnchantedLock(name, _)
            | Landing::WeakenedItem(_, name, _) => {
                Some(format!("You cast {spell} on {name}{suffix}"))
            }
            Landing::Harmed(name, points, _) => Some(format!(
                "With {spell} you drain {} of health from {name}.",
                count(*points)
            )),
            // About a sixth of the captured players' spells had the effect but no text.
            // That fits those who had all of their health.
            Landing::Drained(_, 0, _) | Landing::Launched(_) => None,
            Landing::Refused | Landing::Shielded => None,
            // Each item has its own.
            Landing::Protects | Landing::HarmsItem(_) => None,
            Landing::Recalls(_) | Landing::Summons(_) => None,
            Landing::Drained(name, points, _) => Some(format!(
                "You gain {} of health due to casting {spell} on {name}",
                count(*points)
            )),
        };
        // In the captures, the effect on a lock or another item also came before the text.
        let is_on_item = matches!(
            landing,
            Landing::EnchantedLock(..) | Landing::WeakenedItem(..)
        );
        if on_vitals || is_on_item {
            outputs.extend(self.build_effect(cast, &landing));
        }
        // In the captures, the effects on all items came first, and then the texts.
        for (id, _) in &protected {
            let (script, speed) = (cast.spell.script as i32, cast.spell.intensity());
            outputs.extend(self.build_script(*id, script, speed));
        }
        for (_, item) in &protected {
            let text = format!("You cast {spell} on {item}");
            outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
        }
        if let Some(text) = text {
            outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
        }
        if let Landing::Harmed(.., Some(kill)) | Landing::Drained(.., Some(kill)) = &landing {
            outputs.extend(self.build_fight(Fight::Killed(kill.clone())));
        }
        // Those who strengthen themselves or recall see the effect first, also if they can't
        // recall. Those who tie themselves to something see it last, also if they can't.
        let sees_first = match landing {
            Landing::Enchanted | Landing::Dispels => true,
            Landing::Recalls(_) | Landing::Summons(_) => true,
            Landing::Useless(_) => !cast.effect.is_tie(),
            _ => false,
        };
        if sees_first {
            outputs.extend(self.build_effect(cast, &landing));
            outputs.extend(self.build_end_of_gesture(now));
        } else if !on_vitals {
            outputs.extend(self.build_end_of_gesture(now));
            if !is_on_item {
                outputs.extend(self.build_effect(cast, &landing));
            }
        }
        // In the captures, the gateway came last, 235 of 235 times.
        if let Landing::Summons(portal) = &landing
            && let Some(presence) = &self.presence
        {
            presence.summon(now, portal, f64::from(cast.spell.lasts));
            outputs.extend(self.drain_mailbox());
        }
        if let Landing::Tied(_) = landing {
            let (id, _) = self.actor_identity();
            // If this fails, it's stored later.
            self.save_played(id, self.take_played()).await;
        }
        self.casting = Some(Casting {
            stage: Stage::Recovering,
            ends_at: now + f64::from(cast.spell.recovers),
        });
        outputs
    }

    /// Put a spell on the items that it's for, or on this one that it harms, store that, and show
    /// it to everyone but the caster. Returns the items' IDs, and their names with how the
    /// spell gets along with others. `None` if that fails.
    async fn enchant_items(
        &mut self,
        cast: &Cast,
        harmed: Option<u32>,
    ) -> Option<Vec<(u32, String)>> {
        let (me, name) = self.actor_identity();
        let owner = if cast.is_on_own_item { me } else { cast.target };
        let is_own = owner == me;
        let _locks = self.lock_items((!is_own).then_some(owner)).await?;
        let mut inventory = self.load_items(owner).await?;
        // A lot can have happened while this waited for the lock.
        let now = (self.now_fn)();
        let presence = self.presence.as_ref()?;
        let age = match is_own {
            true => presence.age(now),
            false => {
                let age = presence.age_of_target(now, &cast.spell, cast.target);
                age.map(|age| age as u32)
            }
        }?;
        let items = match harmed {
            // They can have put it away since.
            Some(id) => vec![
                inventory
                    .carried(id)
                    .ok()
                    .filter(|it| it.worn_in().is_some())?
                    .id,
            ],
            None if cast.is_on_own_item => vec![inventory.carried(cast.target).ok()?.id],
            None => inventory.vestments(!is_own),
        };
        // As in ACE, casters who wear nothing like that see and read nothing.
        if items.is_empty() && !is_own {
            return None;
        }
        let mut standings = Vec::new();
        for id in &items {
            let stack = &inventory.carried(*id).ok()?.stack;
            let new = Enchantment::cast(&cast.spell, me, age);
            let own = presence.own_spells_on(owner, *id);
            let (spells, standing) = Enchanted::add(stack.enchanted(), new, own, age, true);
            let item = stack.definition.name.clone();
            let stack = stack.with_enchanted(Some(spells))?;
            inventory.replace(*id, stack);
            standings.push((*id, item, standing));
        }
        let planned = inventory.change(&items);
        self.store_move(owner, &planned).await.ok()?;
        let changed = inventory.items().iter();
        let changed: Vec<_> = changed.filter(|it| items.contains(&it.id)).collect();
        let changed: Vec<_> = changed.into_iter().cloned().collect();
        let mut protected = Vec::new();
        for (id, item, standing) in standings {
            let suffix = self.describe_standing(&cast.spell, standing).await;
            protected.push((id, format!("{item}{suffix}")));
        }
        let spell = &cast.spell.name;
        let texts = protected.iter().map(|(id, item)| {
            let text = format!("{name} cast {spell} on your {item}");
            (*id, text)
        });
        let texts: Vec<_> = texts.collect();
        let presence = self.presence.as_ref()?;
        presence.enchant_items(owner, &changed);
        presence.show_protected(now, cast, owner, &texts);
        Some(protected)
    }

    /// The same for an item on the ground, whose spells end by the clock.
    async fn enchant_on_ground(&mut self, cast: &Cast) -> Option<Vec<(u32, String)>> {
        let (me, _) = self.actor_identity();
        let _locks = self.lock_items(None).await?;
        let mut inventory = self.load_items(me).await?;
        let world = self.world.clone();
        let mut turn = self.ground(&world, (self.now_fn)()).await.ok()?;
        // Someone can have taken it while this waited.
        let (mut item, spot) = self.presence.as_ref()?.lying_item(cast.target)?;
        let now = (self.now_fn)() as u32;
        inventory.reach_for(item.clone(), spot);
        let new = Enchantment::cast(&cast.spell, me, now);
        let old = item.stack.enchanted();
        let (spells, standing) = Enchanted::add(old, new, Vec::new(), now, false);
        item.stack = item.stack.with_enchanted(Some(spells))?;
        inventory.replace(item.id, item.stack.clone());
        let planned = inventory.change(&[item.id]);
        turn.start();
        self.store_move(me, &planned).await.ok()?;
        let (id, name) = (item.id, item.stack.definition.name.clone());
        turn.finish_spell(item);
        self.presence.as_ref()?.show_on_ground(cast, &spot.position);
        let suffix = self.describe_standing(&cast.spell, standing).await;
        Some(vec![(id, format!("{name}{suffix}"))])
    }

    /// How the text about a spell that lasts goes on, because of others of its category.
    pub(super) async fn describe_standing(
        &mut self,
        spell: &SpellRecord,
        standing: Standing,
    ) -> String {
        let (words, other) = match standing {
            Standing::Alone => return String::new(),
            Standing::Refreshes => return refreshing(&spell.name),
            Standing::Surpasses(other) => ("surpassing", other),
            Standing::SurpassedBy(other) => ("but it is surpassed by", other),
        };
        match self.world.spell(&*self.store, other).await {
            Ok(Some(other)) => format!(", {words} {}", other.name),
            // The operator can have removed it since.
            Ok(None) => String::new(),
            Err(err) => {
                self.log(&format!("STORE_ERROR spells: {err}"));
                String::new()
            }
        }
    }

    fn build_end_of_gesture(&mut self, now: f64) -> Vec<Vec<u8>> {
        let stands = self.presence.as_ref().and_then(|it| it.end_pose(now));
        let motion = stands.map(|state| self.build_own_motion(&state, &state.motion));
        motion.unwrap_or_default()
    }

    /// What the caster sees or hears of how the spell went.
    fn build_effect(&mut self, cast: &Cast, landing: &Landing) -> Vec<Vec<u8>> {
        match landing {
            Landing::Fizzled(speed) => {
                let (id, _) = self.actor_identity();
                self.build_script(id, FIZZLE, *speed)
            }
            Landing::Failed(_) | Landing::Refused | Landing::Shielded => Vec::new(),
            // `land_cast` has these.
            Landing::Protects | Landing::HarmsItem(_) => Vec::new(),
            Landing::Launched(all) => {
                let launches = all.iter().flat_map(|it| self.build_launch(it));
                launches.collect()
            }
            Landing::Resisted(_) | Landing::ItemResisted(..) => {
                let item = landing.seen_on(cast.target);
                self.build_sound_of(item, Sound::ResistSpell, 1.0)
            }
            Landing::Tied(_) | Landing::Useless(_) | Landing::Recalls(_) | Landing::Summons(_) => {
                let (id, _) = self.actor_identity();
                let (script, speed) = (cast.spell.script as i32, cast.spell.intensity());
                let mut outputs = self.build_script(id, script, speed);
                if let Landing::Recalls(_) = landing {
                    outputs.extend(self.build_script(id, HIDE, 1.0));
                }
                outputs
            }
            _ => {
                let (script, speed) = (cast.spell.script as i32, cast.spell.intensity());
                self.build_script(landing.seen_on(cast.target), script, speed)
            }
        }
    }

    /// Use up some components, also for a spell that fizzles. Those that the character
    /// doesn't have anymore don't matter, as in ACE.
    async fn burn_components(&mut self, cast: &Cast) -> Vec<Vec<u8>> {
        let burned = components::needed(&cast.spell).into_iter().flatten();
        let burned = burned.filter(|it| it.burns(&cast.spell, cast.skill, roll()));
        let burned: Vec<u32> = burned.map(|it| it.class).collect();
        if burned.is_empty() {
            return Vec::new();
        }
        let Some(_locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        let (own, _) = self.actor_identity();
        let Some(inventory) = self.load_payment(own).await else {
            return Vec::new();
        };
        let Some((mut exchange, burned)) = inventory.use_up(&burned) else {
            return Vec::new();
        };
        let moved = match self.store.make_deal(own, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({own}): {err}"),
                    Ok(_) => format!("OUTDATED_COMPONENTS of {own}"),
                });
                return Vec::new();
            }
        };
        let settled = self.settle_exchange("Spell", own, &inventory, &mut exchange, moved);
        let (mut outputs, old) = settled;
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        outputs.extend(self.build_used_up(&exchange.taken));
        // In the captures, each taper was in the list.
        let names = burned.iter().filter_map(|class| {
            let mut taken = exchange.taken.iter();
            let item = taken.find(|it| it.stack.class() == *class)?;
            Some(&*item.stack.definition.name)
        });
        let names = names.collect::<Vec<_>>().join(", ");
        let text = format!("The spell consumed the following components: {names}");
        outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
        outputs
    }

    /// Take the mana for its spell from a wand, also if the character put it away, as in ACE. `None`
    /// if that fails, or if it doesn't have enough anymore.
    async fn drain_wand(&mut self, source: &Source) -> Option<Vec<Vec<u8>>> {
        let _locks = self.lock_items(None).await?;
        if self.is_traded(source.item) {
            return None;
        }
        let (own, _) = self.actor_identity();
        let inventory = self.load_items(own).await?;
        let mut wand = inventory.carried(source.item).ok()?.clone();
        wand.stack = wand.stack.drained(source.mana)?;
        let mut exchange = inventory.update(wand.clone()).ok()?;
        let moved = match self.store.make_deal(own, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({own}): {err}"),
                    Ok(_) => format!("OUTDATED_WAND of {own}"),
                });
                return None;
            }
        };
        if let Some(presence) = &self.presence
            && let Some(mana) = wand.stack.mana_in_use()
        {
            presence.refill_item((self.now_fn)(), wand.id, mana);
        }
        let settled = self.settle_exchange("Wand", wand.id, &inventory, &mut exchange, moved);
        let (mut outputs, _) = settled;
        outputs.extend(self.build_watched_mana(&[wand]));
        Some(outputs)
    }

    /// The words that someone says for a spell.
    pub(super) fn build_spell_words(&mut self, id: u32, name: &str, text: &str) -> Vec<Vec<u8>> {
        let payload = protocol::encode_message(&CommunicationHearSpeech {
            message: text.into(),
            sender_name: name.into(),
            sender_id: ObjectId(id),
            type_: ChatFragmentType::Spellcasting,
        });
        self.build_ui_message(OPCODE_COMMUNICATION_HEAR_SPEECH, &payload)
    }
}

/// The gesture with this number begins now. The spell's own is the last.
fn gesturing(cast: Cast, number: usize, now: f64) -> Casting {
    match cast.power_ups.get(number) {
        Some((_, time)) => Casting {
            ends_at: now + f64::from(*time),
            stage: Stage::PoweringUp(cast, number + 1),
        },
        None => Casting {
            ends_at: now + f64::from(cast.spell.lands),
            stage: Stage::Gesturing(cast),
        },
    }
}

/// How good someone is at this skill, if they trained it.
fn skill_level(stats: &CharacterStats, id: u32) -> Option<u32> {
    skills::info(id).and_then(|skill| stats.skill_level(skill))
}

/// The wand in the hand.
fn wand(items: &Inventory) -> Option<&Stack> {
    let mut items = items.items().iter();
    let wand = items.find(|item| item.worn_in() == Some(EquipMask::WAND));
    wand.map(|wand| &wand.stack)
}

/// Mana Conversion with what the wand adds, and the caster's spells to that. It fits the captures
/// best that this makes the skill better by a percentage. Rounding is as in ACE.
fn with_wand(skill: u32, wand: Option<&Stack>, aura: &WeaponAura) -> u32 {
    let bonus = wand.map_or(1.0, |wand| wand.mana_conversion(aura));
    (f64::from(skill) * bonus).round() as u32
}

/// How much of a wand's mana its own spell takes, before Mana Conversion: two and a half times what
/// the spell takes from others, rounded down. That's what ACE gives to wands that monsters leave
/// (`MutateCaster_SpellDID`). Only three captured casts show it: a wand lost 25 with two of
/// Lightning Bolt I, one of which its other spells can have used, and 37 with one of Frost Bolt III.
fn wand_cost(mana: u32) -> u32 {
    mana.saturating_mul(5) / 2
}

/// How the text goes on if the target had the spell already.
fn refreshing(spell: &str) -> String {
    format!(", refreshing {spell}")
}
