//! What using a healing kit does to both characters, and who sees it.

use asheron_rs::enums::WeenieError;

use super::fights::Fight;
use super::{Presence, Session, State};
use crate::enchantments::Enchantments;
use crate::experience::VITALS_COUNT;
use crate::killers::KillerStatus;
use crate::movement::{Position, Snapshot};

// Where they are in `Traits::vitals`.
pub(super) const HEALTH: usize = 0;
pub(super) const STAMINA: usize = 1;
pub(super) const MANA: usize = 2;

/// Someone who starts to heal.
#[derive(Debug)]
pub(crate) struct Start {
    /// What to tell their own client about the motion.
    pub(crate) state: Snapshot,
    pub(crate) from: Position,
}

/// Why someone can't heal someone. The names are those of whom they want to heal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Refusal {
    /// The client has a text for it.
    Because(WeenieError),
    /// One of them is a player killer, and the other isn't.
    OtherKind(String),
    IsHealthy(String),
}

/// Someone who's about to be healed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Patient {
    pub(crate) name: String,
    /// How much health they've lost.
    pub(crate) missing: u32,
    /// The spells on them, which can make healing weaker.
    enchantments: Enchantments,
}

impl Patient {
    /// What they get of this much health. As in ACE (`GetHealAmount` in `Healer.cs`), it costs the
    /// healer as much stamina as the whole.
    pub(crate) fn healed(&self, health: u32) -> u32 {
        self.enchantments.healed(health)
    }
}

/// Whoever heals them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Helper {
    pub(crate) vitals: [u32; VITALS_COUNT],
    /// Whether they're ready to fight.
    pub(crate) fights: bool,
    is_killer: bool,
    here: Position,
}

impl Helper {
    /// How much stamina they have.
    pub(crate) fn stamina(&self) -> u32 {
        self.vitals[STAMINA]
    }

    /// The vitals that they have after a heal that costs this much, and that gives them
    /// this much health.
    pub(crate) fn vitals_after(&self, cost: u32, health: u32) -> [u32; VITALS_COUNT] {
        let mut vitals = self.vitals;
        vitals[STAMINA] = vitals[STAMINA].saturating_sub(cost);
        vitals[HEALTH] = vitals[HEALTH].saturating_add(health);
        vitals
    }

    /// Whether they went too far away from where they started. As in ACE, only player
    /// killers have to stay there.
    pub(crate) fn has_left(&self, from: &Position) -> bool {
        self.is_killer && !self.here.is_still_at(from)
    }
}

impl Session {
    /// Whether lasting harmful spells can reach them: not in a portal, which is as in ACE
    /// (`CanDamage` in `Player_Combat.cs`, and `Player_Magic.cs`, 5929bee4), and not dying.
    ///
    /// They do reach those who log off. In the captures, a Corruption VII took hold 0.82 seconds
    /// after someone asked to log off, and players resisted 55 spells during the animation. While
    /// someone stands frozen before that, it's only from ACE, which has no check for either.
    pub(super) fn can_be_harmed(&self) -> bool {
        !self.body.state().hidden && !self.is_falling()
    }
}

impl Presence {
    /// This character or another player whom the client was told about. `None` if they
    /// can't be healed, or if this one just died.
    pub(super) fn find_patient<'a>(&self, state: &'a State, id: u32) -> Option<&'a Session> {
        let patient = self.find_victim(state, id)?;
        (id == self.character || patient.leaves_at.is_none()).then_some(patient)
    }

    /// The same for someone who gets a lasting harmful spell, who can be logging off.
    pub(super) fn find_victim<'a>(&self, state: &'a State, id: u32) -> Option<&'a Session> {
        let caster = state.sessions.get(&self.character);
        let caster = caster.filter(|it| !it.is_falling())?;
        if id == self.character {
            return Some(caster);
        }
        let victim = self.player_in_sight(state, caster.body.position(), id)?;
        victim.can_be_harmed().then_some(victim)
    }

    /// Whether the character can heal this one now, once they're near enough. The order
    /// is ACE's.
    fn check_patient(&self, state: &State, id: u32) -> Result<(), Refusal> {
        let healer = state.sessions.get(&self.character);
        let healer = healer.ok_or(Refusal::Because(WeenieError::YoureTooBusy))?;
        let body = healer.body.state();
        if body.hidden || healer.leaves_at.is_some() {
            return Err(Refusal::Because(WeenieError::YoureTooBusy));
        }
        let patient = self.find_patient(state, id);
        let patient = patient.ok_or(Refusal::Because(WeenieError::YouCantHealThat))?;
        if body.jump.is_some() {
            return Err(Refusal::Because(WeenieError::YouCantDoThatWhileInTheAir));
        }
        let name = || patient.avatar.name.clone();
        let status = patient.avatar.killer_status;
        if status != healer.avatar.killer_status && status != KillerStatus::Harmless {
            return Err(Refusal::OtherKind(name()));
        }
        let (health, max) = patient.health();
        if health >= max {
            return Err(Refusal::IsHealthy(name()));
        }
        Ok(())
    }

    /// Why the character can't heal this one, wherever they are, if that's so.
    pub(crate) fn refuses_to_heal(&self, patient: u32) -> Option<Refusal> {
        self.check_patient(&*self.world()?, patient).err()
    }

    /// Start to use a healing kit on a player, who can be this one. Everyone near sees
    /// it. An attack is over then, but the hands stay up. Returns why not if that's
    /// impossible, or `None` if another connection plays the character now.
    pub(crate) fn start_healing(&self, now: f64, patient: u32) -> Option<Result<Start, Refusal>> {
        let mut state = self.world()?;
        if let Err(refusal) = self.check_patient(&state, patient) {
            return Some(Err(refusal));
        }
        let place = |id| Some(*state.sessions.get(&id)?.body.position());
        if !place(self.character)?.can_reach(&place(patient)?) {
            return Some(Err(Refusal::Because(WeenieError::CantGetThere)));
        }
        let session = state.sessions.get_mut(&self.character)?;
        session.drop_attack();
        let start = Start {
            state: session.body.heal(now, patient == self.character),
            from: *session.body.position(),
        };
        state.announce(self.character, now);
        Some(Ok(start))
    }

    /// Look at both of them once the motion is over. `None` if one of them is gone.
    pub(crate) fn treatment(&self, patient: u32) -> Option<(Helper, Patient)> {
        let state = self.world()?;
        let healer = state.sessions.get(&self.character)?;
        let patient = self.find_patient(&state, patient)?;
        let (health, max) = patient.health();
        let helper = Helper {
            vitals: healer.details.traits.vitals,
            fights: healer.body.state().motion.stance.fights(),
            is_killer: healer.avatar.killer_status != KillerStatus::Harmless,
            here: *healer.body.position(),
        };
        let patient = Patient {
            name: patient.avatar.name.clone(),
            missing: max.saturating_sub(health),
            enchantments: patient.details.stats.enchantments.clone(),
        };
        Some((helper, patient))
    }

    /// Give the patient this much health back for this much of the character's stamina.
    /// Both clients are told what they have then, and another player also why.
    ///
    /// Returns how much it really is: the patient can have got something else in the
    /// meantime. It's nothing if they're gone.
    pub(crate) fn heal(&self, now: f64, patient: u32, health: u32, cost: u32) -> u32 {
        let Some(mut state) = self.world() else {
            return 0;
        };
        state.spend(now, self.character, STAMINA, cost);
        let is_there = self.find_patient(&state, patient).is_some();
        let gained = is_there.then(|| state.restore(now, patient, HEALTH, health));
        let gained = gained.flatten().unwrap_or(0);
        if is_there {
            state.tell_patient(self.character, patient, Some(gained));
        }
        gained
    }

    /// Tell another player that healing them didn't work.
    pub(crate) fn heal_in_vain(&self, patient: u32) {
        if let Some(mut state) = self.world()
            && self.find_patient(&state, patient).is_some()
        {
            state.tell_patient(self.character, patient, None);
        }
    }
}

impl State {
    /// Take this much of a vital from a character.
    pub(super) fn spend(&mut self, now: f64, character: u32, vital: usize, cost: u32) {
        let Some(session) = self.sessions.get_mut(&character).filter(|_| cost > 0) else {
            return;
        };
        let vitals = &mut session.details.traits.vitals;
        vitals[vital] = vitals[vital].saturating_sub(cost);
        let vitals = *vitals;
        session.tell_own(Fight::OwnVital(vital, vitals[vital]));
        let outbox = self.fellowships.set_vitals(now, character, vitals);
        self.deliver(outbox);
    }

    /// Tell a player who healed them, and by how much, unless they did it themselves.
    fn tell_patient(&mut self, healer: u32, patient: u32, amount: Option<u32>) {
        let name = self.sessions.get(&healer).map(|it| it.avatar.name.clone());
        let patient = self
            .sessions
            .get_mut(&patient)
            .filter(|_| healer != patient);
        if let (Some(healer), Some(patient)) = (name, patient) {
            patient.tell_own(Fight::Healed { healer, amount });
        }
    }
}
