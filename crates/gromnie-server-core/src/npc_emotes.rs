//! What NPCs do when something happens to them, such as saying a few lines and
//! giving a reward when a player uses them or hands them an item.
//!
//! These are Turbine's "emotes", in the shape that ACE's data has: a category says
//! what sets them off, and then they come one after the other, each after a pause.
//! The table `npc_emotes` in the world database has them, by the class of the NPC.
//! The numbers of all categories and actions are those of asheron-rs.
//!
//! `Use` and `Give` set them off. The last emote of a set can ask whether the player
//! did a quest (`InqQuest`). If they did, and can't do it again, the NPC goes on with
//! its set `QuestSuccess` for that quest, or else with `QuestFailure`. What it asks can
//! have an `@` and more text after the name of the quest, to go on with other sets than
//! if it asked elsewhere. It can also ask how often the player did it (`InqQuestSolves`),
//! which is how many monsters they killed if the quest counts those.
//!
//! `Refuse` sets them off too, when a player hands the NPC an item that it only looks at.
//! There, it can count how many of an item the player has (`InqOwnsItems`) and take that many
//! (`TakeItems`), out of all their stacks. It can also have the player answer yes or no
//! (`InqYesNo`). After both questions, it goes on with `TestSuccess` or `TestFailure`.
//!
//! It can also ask for a number of the player (`InqIntStat`): their level, or their mastery of
//! Summoning, which it can give them too (`SetIntStat`). This goes on in the same way.
//!
//! In what the NPC says in such a set, `%tqt` stands for how long the player has to wait
//! until they can do the quest again, `%tqc` for how often they did it, and `%tqm` for its
//! limit. These are Turbine's, and ACE has them too (`EmoteManager.Replace`).
//!
//! NPCs turn to the player first if they did in the captures, and go on once they look there.
//!
//! `Vendor` is different, as ACE World has it too: it's what a vendor does when a player uses it,
//! which is one of its gestures, each with a chance, or nothing. It also has the chance that the
//! vendor turns to the player and says its greeting.
//!
//! TODO: Other emotes asked other things, or spoke to everyone near.
//! Others were set off by coming near or by killing a monster. When Flinrala is used, she should
//! say three more lines and give a gem.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use asheron_rs::enums::{
    Command, ContractId, EmoteCategory, EmoteType, PropertyInt, SummoningMastery,
};
use serde::Deserialize;

use crate::contracts::{Contract, Contracts};
use crate::experience::{CharacterStats, experience_to_next_level};
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::items::deals::PYREAL;
use crate::items::{
    CRYPTIC_NOTE, Definition, GAMBLING_TOKEN, GLASS_SPHERULE, LETTER_TO_TENSHIN, MUDSLINGER_TOKEN,
    Own, PATHWARDEN_GAUNTLETS, PATHWARDEN_HELM, PATHWARDEN_KEY, PATHWARDEN_SOLLERETS,
    PATHWARDEN_TOKEN, Stack, TASTY_PUDDING, TRADE_NOTE, WOOD_HEART,
};
use crate::npcs::{ANY, CLASS, Column, NpcRecord, is_readable, table, table_name};
use crate::salvage::{FULL_GRANITE_BAG, FULL_STEEL_BAG, values_of_full_bag};
use crate::stamps::{
    BARTENDER_QUEST, FREE_MASTERY_QUEST, HOLTBURG_QUEST, LIFESTONE_QUEST, MASTERY_QUEST,
    MUKKIR_COUNTER, MUKKIR_QUEST, NOTE_QUEST, PATHWARDEN_QUEST, Quest, SLUDGE_LORD_COUNTER,
    SLUDGE_LORD_QUEST, SLUDGE_LORD_TOTAL, SPHERULE_QUEST, Stamp, TEMPLE_QUEST, TOKEN_QUEST,
    duration as wait_text, temporary_limit, temporary_wait, time_left,
};

/// The longest pause before one, in seconds. This and the next two are only there so
/// that a mistake in the data can't keep an NPC or the server busy for long.
const MAX_DELAY: i32 = 60;
/// The most that an NPC does in a row.
const MAX_STEPS: usize = 20;
/// The most quests that it asks about, one after the other.
const MAX_TESTS: usize = 8;
/// The most quests that it stamps or erases in a row, which is all that the store can
/// change at once.
const MAX_STAMPS: usize = 2;

/// The most that `EmoteRecord::percent` can be.
const MAX_PERCENT: i32 = 1000;

/// The gestures that NPCs made in the captures when they were used.
const GESTURES: [Command; 4] = [
    Command::Wave,
    Command::BowDeep,
    Command::Shrug,
    Command::Nod,
];

/// The longest time that an NPC can take, in seconds, without turning.
pub(crate) const MAX_DURATION: f64 = MAX_DELAY as f64 * MAX_STEPS as f64;

/// How long a player has to answer an NPC, in seconds. After that, it's a no. In the captures, 5
/// of 2,625 questions ended without an answer, each after 10.0 seconds, and no answer came after
/// 10.04. Two of the 5 NPCs had something to do after a no, and did it at once. ACE waits for 30
/// seconds.
pub(crate) const QUESTION_SECONDS: f64 = 10.0;

/// An emote as it's stored: a row of `npc_emotes`, without the NPC that has it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct EmoteRecord {
    /// `EmoteCategory`: what sets it off.
    pub category: u32,
    /// The class of the item that it's about, or 0.
    pub item: u32,
    /// The quest that it's about, or empty.
    pub quest: String,
    /// Its place among those with the same category, item and quest.
    pub step: u32,
    /// `EmoteType`
    pub action: u32,
    /// How many seconds it comes after the one before.
    pub delay: f32,
    /// What the player reads, or the name of the quest that it asks about or stamps. When
    /// it asks, that's also what the sets are for that it goes on with.
    pub text: String,
    /// The class of the item that it gives, takes or counts, or 0.
    pub gift: u32,
    /// The `PropertyInt` of the player that it asks for or sets, or 0.
    pub stat: u32,
    /// What it sets that to, how much experience it gives, how many of the item, how often the player did the
    /// quest now, or the number of the contract, title or gesture, or 0. A gesture's is that
    /// of `Command`. ACE has the first and the last ones but gestures here too.
    pub amount: u32,
    /// At least and at most this much: how often the player did the quest, or their number for
    /// `stat`, if it asks that,
    /// or the experience that it gives for their level. For experience, 0 is no limit.
    pub min: u32,
    pub max: u32,
    /// How much experience it gives, compared to what's between the player's level and the
    /// next one. 1 is all of that. For what a vendor does when it's used, it's the chance, up to 1.
    pub percent: f64,
    /// The wait of the quest in `text`. `None` if there's no such quest.
    pub min_delta: Option<u32>,
    /// How often someone can ever do that quest, or 0 if there's no limit.
    pub max_solves: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    /// The NPC turns to the player, and does the rest when it looks there.
    Turn,
    /// It makes this gesture.
    Gesture(Command),
    /// The NPC says it.
    Tell(String),
    /// The server says it.
    Text(String),
    /// The same, in a window of its own.
    PopUp(String),
    /// Nobody else in the fellowship gets any of it.
    Experience(u32),
    /// The same, but how much depends on the player's level. `for_level` turns it into
    /// `Experience`.
    LevelExperience {
        percent: f64,
        min: u32,
        max: u32,
    },
    /// The number of a title, which the player has from now on.
    Title(u32),
    /// The player has this mastery of Summoning from now on.
    Mastery(SummoningMastery),
    Give(Stack),
    /// This many of them, however many stacks that takes. The player gives them up at once,
    /// also if the NPC says something before.
    Take(Arc<Definition>, u32),
    /// The player gets it, unless they have it already.
    Contract(Arc<Contract>),
    /// The player did this quest.
    Stamp(Quest),
    /// They did it this many times now, whatever was before. With 0, a quest that counts
    /// kills begins.
    SetTimes(Quest, u32),
    /// It's as if they had never done it.
    Erase(Quest),
}

impl Action {
    /// The quest whose stamp it changes.
    pub(crate) fn stamps(&self) -> Option<&Quest> {
        match self {
            Self::Stamp(quest) | Self::SetTimes(quest, _) | Self::Erase(quest) => Some(quest),
            _ => None,
        }
    }

    /// What it is for a player of this level, as in ACE (`GrantLevelProportionalXp`).
    pub(crate) fn for_level(self, level: u32) -> Self {
        let Self::LevelExperience { percent, min, max } = self else {
            return self;
        };
        let amount = (experience_to_next_level(level) as f64 * percent).round() as u32;
        let most = if max > 0 { max } else { u32::MAX };
        Self::Experience(amount.min(most).max(min))
    }

    /// Put what's known about this quest into what the NPC says.
    fn about(self, quest: &Quest, stamp: Option<Stamp>, now: f64) -> Self {
        let fill = |text: String| {
            if !text.contains("%tq") {
                return text;
            }
            let left = stamp.and_then(|it| time_left(it.stamped_at, quest.wait, now));
            let times = stamp.map_or(0, |it| it.times);
            text.replace("%tqt", &wait_text(left.unwrap_or(0)))
                .replace("%tqc", &times.to_string())
                .replace("%tqm", &quest.max_solves.to_string())
        };
        match self {
            Self::Tell(text) => Self::Tell(fill(text)),
            Self::Text(text) => Self::Text(fill(text)),
            Self::PopUp(text) => Self::PopUp(fill(text)),
            other => other,
        }
    }
}

/// A number of the player that an NPC can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stat {
    Level,
    /// That of their `SummoningMastery`, or 0.
    Mastery,
}

impl Stat {
    /// `None` if the server doesn't know what players have there.
    fn from_number(number: u32) -> Option<Self> {
        match PropertyInt::try_from(number).ok()? {
            PropertyInt::Level => Some(Self::Level),
            PropertyInt::SummoningMastery => Some(Self::Mastery),
            _ => None,
        }
    }

    pub(crate) fn of(self, stats: &CharacterStats) -> u32 {
        match self {
            Self::Level => stats.level,
            Self::Mastery => stats.summoning_mastery,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Step {
    /// In seconds, after the step before.
    pub(crate) delay: f64,
    pub(crate) action: Action,
}

/// What an NPC does.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reaction {
    pub(crate) steps: Vec<Step>,
    /// What it asks then.
    pub(crate) test: Option<Arc<Test>>,
}

/// What an NPC asks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Question {
    /// Whether the player did this quest, and can't do it again now.
    IsDone(Quest),
    /// Whether they did it at least and at most this many times.
    Times(Quest, u32, u32),
    /// Whether they have this many of this class.
    Owns(u32, u32),
    /// Whether this number of theirs is at least and at most this.
    Is(Stat, u32, u32),
    /// Whether they want something, which only they can say.
    Wants(String),
}

impl Question {
    pub(crate) fn quest(&self) -> Option<&Quest> {
        match self {
            Self::IsDone(quest) | Self::Times(quest, ..) => Some(quest),
            Self::Owns(..) | Self::Is(..) | Self::Wants(_) => None,
        }
    }
}

/// It depends on this how an NPC goes on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Test {
    pub(crate) question: Question,
    /// If the answer is yes.
    pub(crate) yes: Reaction,
    /// If it's no.
    pub(crate) no: Reaction,
}

impl Test {
    pub(crate) fn after(&self, is_yes: bool) -> &Reaction {
        if is_yes { &self.yes } else { &self.no }
    }

    /// How the NPC goes on for someone with this stamp for the quest that it asks about, and
    /// who has this many of the item, or this number. `None` if the player has to answer.
    pub(crate) fn answer(&self, stamp: Option<Stamp>, has: u32, now: f64) -> Option<&Reaction> {
        let is_yes = match &self.question {
            Question::IsDone(quest) => !quest.is_open(stamp, now),
            Question::Times(_, min, max) => {
                (min..=max).contains(&&stamp.map_or(0, |stamp| stamp.times))
            }
            Question::Owns(_, amount) => has >= *amount,
            Question::Is(_, min, max) => (min..=max).contains(&&has),
            Question::Wants(_) => return None,
        };
        Some(self.after(is_yes))
    }

    /// The steps of this answer, with what the NPC says about the quest.
    pub(crate) fn steps(
        &self,
        answer: &Reaction,
        stamp: Option<Stamp>,
        now: f64,
    ) -> impl Iterator<Item = Step> {
        let steps = answer.steps.iter().cloned();
        steps.map(move |step| Step {
            action: match self.question.quest() {
                Some(quest) => step.action.about(quest, stamp, now),
                None => step.action,
            },
            ..step
        })
    }
}

/// An item that an NPC takes or looks at, and what it does then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wanted {
    /// The class of the item. If the NPC takes it, it takes one.
    pub(crate) item: u32,
    pub(crate) reaction: Reaction,
}

/// Everything that an NPC does.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Reactions {
    pub(crate) wants: Vec<Wanted>,
    /// What it only looks at. The player keeps that.
    pub(crate) examines: Vec<Wanted>,
    /// When it's used.
    pub(crate) used: Option<Reaction>,
    pub(crate) unusable: Vec<Unusable>,
}

/// What a set of emotes is for: its category, item and quest.
pub(crate) type Key = (u32, u32, String);

/// A set that's left out.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unusable {
    pub(crate) set: Key,
    /// The first row that's wrong, there or in a set that this one leads to. `None` if the whole set
    /// has no use.
    pub(crate) row: Option<Row>,
}

/// Where a row is in `npc_emotes`, for the same NPC: its set and its step.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row(pub(crate) Key, pub(crate) u32);

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (category, item, quest) = &self.set;
        write!(f, "category {category}, item {item}, quest {quest:?}")?;
        if let Some(Row((category, item, quest), step)) = &self.row {
            write!(
                f,
                ": bad row: category {category}, item {item}, quest {quest:?}, step {step}"
            )?;
        }
        Ok(())
    }
}

/// How long all of these take.
pub(crate) fn duration(steps: &[Step]) -> f64 {
    steps.iter().map(|step| step.delay).sum()
}

/// How much experience these give.
pub(crate) fn experience(steps: &[Step]) -> u64 {
    let given = steps.iter().map(|step| match step.action {
        Action::Experience(amount) => u64::from(amount),
        _ => 0,
    });
    given.sum()
}

/// The name of the quest in what an NPC asks, as in ACE (`QuestManager.GetQuestName`).
fn quest_name(text: &str) -> &str {
    text.split_once('@').map_or(text, |(name, _)| name)
}

impl EmoteRecord {
    fn row(&self) -> Row {
        Row((self.category, self.item, self.quest.clone()), self.step)
    }

    /// The quest that it names, if there's one.
    fn quest(&self) -> Option<Quest> {
        Some(Quest {
            name: quest_name(&self.text).into(),
            wait: self.min_delta?,
            max_solves: self.max_solves?,
        })
    }

    /// The gesture that it is, if NPCs can make it.
    fn gesture(&self) -> Option<Command> {
        let is_motion = self.action == EmoteType::MotionEmoteType as u32;
        let mut gestures = GESTURES.into_iter().filter(|_| is_motion);
        gestures.find(|it| it.clone() as u32 == self.amount)
    }

    /// The sets with what it does after a yes and a no, if it asks something.
    fn answers(&self) -> Option<[EmoteCategory; 2]> {
        use EmoteCategory::*;
        match EmoteType::try_from(self.action).ok()? {
            EmoteType::InqQuestEmoteType | EmoteType::InqQuestSolvesEmoteType => {
                Some([QuestSuccessEmoteCategory, QuestFailureEmoteCategory])
            }
            EmoteType::InqOwnsItemsEmoteType
            | EmoteType::InqIntStatEmoteType
            | EmoteType::InqYesNoEmoteType => {
                Some([TestSuccessEmoteCategory, TestFailureEmoteCategory])
            }
            _ => None,
        }
    }

    /// What it asks. `None` if the server can't do that.
    fn question(&self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<Question> {
        match EmoteType::try_from(self.action).ok()? {
            EmoteType::InqQuestEmoteType => Some(Question::IsDone(self.quest()?)),
            EmoteType::InqQuestSolvesEmoteType => {
                Some(Question::Times(self.quest()?, self.min, self.max))
            }
            EmoteType::InqOwnsItemsEmoteType => {
                let is_known = definitions.contains_key(&self.gift) && self.amount > 0;
                is_known.then_some(Question::Owns(self.gift, self.amount))
            }
            EmoteType::InqIntStatEmoteType => {
                let stat = Stat::from_number(self.stat)?;
                Some(Question::Is(stat, self.min, self.max))
            }
            EmoteType::InqYesNoEmoteType => Some(Question::Wants(self.readable_text()?)),
            _ => None,
        }
    }

    /// Its text, if clients can show it.
    fn readable_text(&self) -> Option<String> {
        let fits = self.text.chars().count() <= MAX_MESSAGE_LENGTH;
        let is_text = fits && !self.text.trim().is_empty() && is_readable(&self.text);
        is_text.then(|| self.text.clone())
    }

    /// `None` if the server can't do it, or clients couldn't be told about it.
    fn step(
        &self,
        definitions: &HashMap<u32, Arc<Definition>>,
        contracts: &Contracts,
    ) -> Option<Step> {
        let delay = f64::from(self.delay);
        if !(0.0..=f64::from(MAX_DELAY)).contains(&delay) {
            return None;
        }
        let text = || self.readable_text();
        let action = match EmoteType::try_from(self.action).ok()? {
            EmoteType::TurnToTargetEmoteType => Action::Turn,
            EmoteType::MotionEmoteType => Action::Gesture(self.gesture()?),
            EmoteType::TellEmoteType => Action::Tell(text()?),
            EmoteType::DirectBroadcastEmoteType => Action::Text(text()?),
            EmoteType::PopUpEmoteType => Action::PopUp(text()?),
            EmoteType::AwardNoShareXPEmoteType => Action::Experience(self.amount),
            EmoteType::GiveEmoteType => {
                let definition = definitions.get(&self.gift)?;
                let gift = Stack::new((**definition).clone(), self.amount)?;
                Action::Give(match values_of_full_bag(self.gift) {
                    Some(values) => {
                        let own = Some(Own::new(values)?);
                        Stack::with_own(definition, self.amount, None, own)?
                    }
                    None => gift,
                })
            }
            EmoteType::TakeItemsEmoteType if self.amount > 0 => {
                Action::Take(definitions.get(&self.gift)?.clone(), self.amount)
            }
            EmoteType::AddContractEmoteType => {
                Action::Contract(contracts.get(&self.amount)?.clone())
            }
            EmoteType::StampQuestEmoteType => Action::Stamp(self.quest()?),
            EmoteType::SetQuestCompletionsEmoteType => Action::SetTimes(self.quest()?, self.amount),
            EmoteType::EraseQuestEmoteType => Action::Erase(self.quest()?),
            EmoteType::SetIntStatEmoteType => {
                Stat::from_number(self.stat).filter(|it| *it == Stat::Mastery)?;
                let mastery = SummoningMastery::try_from(self.amount as i32).ok()?;
                (mastery != SummoningMastery::Undef).then_some(Action::Mastery(mastery))?
            }
            EmoteType::AddCharacterTitleEmoteType if self.amount > 0 => Action::Title(self.amount),
            EmoteType::AwardLevelProportionalXPEmoteType
                if (0.0..=f64::from(MAX_PERCENT)).contains(&self.percent) =>
            {
                Action::LevelExperience {
                    percent: self.percent,
                    min: self.min,
                    max: self.max,
                }
            }
            _ => return None,
        };
        Some(Step { delay, action })
    }
}

/// What a vendor does when it's used, besides opening its shop.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Welcome {
    /// The chance that it turns to the player and says its greeting.
    greets: f64,
    /// The gestures that it can make, whether it greets them or not, and the chance of each.
    gestures: Vec<(f64, Command)>,
}

impl Default for Welcome {
    fn default() -> Self {
        Self {
            greets: 1.0,
            gestures: Vec::new(),
        }
    }
}

impl Welcome {
    /// What's in these emotes, or the first of them that's something else, or whose chance makes no
    /// sense.
    pub(crate) fn new(emotes: &[EmoteRecord]) -> Result<Self, Row> {
        let mut greets = None;
        let mut gestures = Vec::new();
        let mut sum = 0.0;
        for emote in emotes {
            let is_plain = emote.item == 0 && emote.quest.is_empty();
            if !is_plain || !(0.0..=1.0).contains(&emote.percent) {
                return Err(emote.row());
            }
            if emote.action != EmoteType::TurnToTargetEmoteType as u32 {
                let gesture = emote.gesture().ok_or_else(|| emote.row())?;
                gestures.push((emote.percent, gesture));
                sum += emote.percent;
                // The sum is rounded.
                if sum > 1.0 + 1e-9 {
                    return Err(emote.row());
                }
            } else if greets.replace(emote.percent).is_some() {
                return Err(emote.row());
            }
        }
        let greets = greets.unwrap_or(1.0);
        Ok(Self { greets, gestures })
    }

    /// Whether it turns to the player and says its greeting. `roll` is from 0 to 1, without 1.
    pub(crate) fn greets(&self, roll: f64) -> bool {
        roll < self.greets
    }

    /// One of its gestures, or none. `roll` is from 0 to 1, without 1.
    pub(crate) fn gesture(&self, mut roll: f64) -> Option<Command> {
        let picked = self.gestures.iter().find(|(chance, _)| {
            roll -= chance;
            roll < 0.0
        });
        picked.map(|(_, gesture)| gesture.clone())
    }
}

/// How much an NPC can still do in a row.
#[derive(Clone)]
struct Room {
    steps: usize,
    tests: usize,
    contracts: usize,
    /// The quests that it stamped or erased already.
    stamped: Vec<String>,
    /// The classes of what it took or gave since the player last did something.
    changed: BTreeSet<u32>,
    /// The numbers of the player that it changed since then.
    changed_stats: Vec<Stat>,
}

struct Sets<'a> {
    sets: BTreeMap<Key, Vec<EmoteRecord>>,
    definitions: &'a HashMap<u32, Arc<Definition>>,
    contracts: &'a Contracts,
    /// The sets that something led to.
    found: BTreeSet<Key>,
}

impl Sets<'_> {
    /// What this set does, with those that it leads to. If the server can't do all of it,
    /// that's an error with the first row that's wrong: players could get only a part of a reward,
    /// or one without a stamp.
    fn reaction(&mut self, key: Key, mut room: Room) -> Result<Reaction, Row> {
        let Some(mut set) = self.sets.get(&key).cloned() else {
            // As in ACE, nothing happens then.
            return Ok(Reaction::default());
        };
        self.found.insert(key);
        set.sort_by_key(|emote| emote.step);
        let test = set.pop_if(|last| last.answers().is_some());
        let mut steps = Vec::new();
        for emote in &set {
            let step = emote.step(self.definitions, self.contracts);
            let step = step.ok_or_else(|| emote.row())?;
            room.steps = room.steps.checked_sub(1).ok_or_else(|| emote.row())?;
            if let Some(quest) = step.action.stamps() {
                if room.stamped.len() >= MAX_STAMPS || room.stamped.contains(&quest.name) {
                    return Err(emote.row());
                }
                room.stamped.push(quest.name.clone());
            }
            match &step.action {
                Action::Give(stack) => _ = room.changed.insert(stack.class()),
                Action::Take(definition, _) => _ = room.changed.insert(definition.class),
                Action::Mastery(_) => room.changed_stats.push(Stat::Mastery),
                Action::Experience(_) | Action::LevelExperience { .. } => {
                    room.changed_stats.push(Stat::Level);
                }
                // TODO: Only one for now, which is all that the store can change at once.
                Action::Contract(_) => {
                    let left = room.contracts.checked_sub(1);
                    room.contracts = left.ok_or_else(|| emote.row())?;
                }
                _ => {}
            }
            steps.push(step);
        }
        let Some(test) = test else {
            return Ok(Reaction { steps, test: None });
        };
        let bad = || test.row();
        room.tests = room.tests.checked_sub(1).ok_or_else(bad)?;
        let question = test.question(self.definitions);
        let question = question.filter(|_| test.delay == 0.0).ok_or_else(bad)?;
        match question {
            // All before a question is stored in one go with what comes after it, so the server
            // would count what the player had before.
            Question::Owns(class, _) if room.changed.contains(&class) => return Err(bad()),
            Question::Is(stat, ..) if room.changed_stats.contains(&stat) => return Err(bad()),
            // By the time that the player answers, it's stored.
            Question::Wants(_) => {
                room.changed.clear();
                room.changed_stats.clear();
            }
            _ => {}
        }
        let [yes, no] = test.answers().ok_or_else(bad)?;
        let mut follow = |category: EmoteCategory| {
            self.reaction((category as u32, 0, test.text.clone()), room.clone())
        };
        let (yes, no) = (follow(yes)?, follow(no)?);
        let test = Test { question, yes, no };
        Ok(Reaction {
            steps,
            test: Some(Arc::new(test)),
        })
    }
}

/// What an NPC with these emotes does. One that doesn't work leaves out everything
/// that could lead to it.
pub(crate) fn reactions(
    emotes: Vec<EmoteRecord>,
    definitions: &HashMap<u32, Arc<Definition>>,
    contracts: &Contracts,
) -> Reactions {
    let mut sets: BTreeMap<Key, Vec<EmoteRecord>> = BTreeMap::new();
    for emote in emotes {
        let key = (emote.category, emote.item, emote.quest.clone());
        sets.entry(key).or_default().push(emote);
    }
    let keys: Vec<Key> = sets.keys().cloned().collect();
    let mut sets = Sets {
        sets,
        definitions,
        contracts,
        found: BTreeSet::new(),
    };
    let room = Room {
        steps: MAX_STEPS,
        tests: MAX_TESTS,
        contracts: 1,
        stamped: Vec::new(),
        changed: BTreeSet::new(),
        changed_stats: Vec::new(),
    };
    let mut all = Reactions::default();
    let [given, examined, used] = [
        EmoteCategory::GiveEmoteCategory as u32,
        EmoteCategory::RefuseEmoteCategory as u32,
        EmoteCategory::UseEmoteCategory as u32,
    ];
    for key in &keys {
        let (category, item, quest) = key;
        let is_start = quest.is_empty()
            && (([given, examined].contains(category) && definitions.contains_key(item))
                || (*category == used && *item == 0));
        if !is_start {
            continue;
        }
        match sets.reaction(key.clone(), room.clone()) {
            Ok(reaction) if *category == used => all.used = Some(reaction),
            Ok(reaction) => {
                let items = match *category == given {
                    true => &mut all.wants,
                    false => &mut all.examines,
                };
                items.push(Wanted {
                    item: *item,
                    reaction,
                });
            }
            Err(row) => all.unusable.push(Unusable {
                set: key.clone(),
                row: Some(row),
            }),
        }
    }
    let lost = keys.into_iter().filter(|key| !sets.found.contains(key));
    let lost = lost.map(|set| Unusable { set, row: None });
    all.unusable.extend(lost);
    all
}

/// Which quest a set is about, or empty.
type Set = (EmoteCategory, u32, &'static str);

/// These emotes as a set. Each has the pause before it. If the NPC turns first, that's step 0, and
/// the others have the numbers from 1 on, as before NPCs turned. So rows that an operator changed
/// stay right.
fn set((category, item, quest): Set, emotes: Vec<(f32, EmoteRecord)>) -> Vec<EmoteRecord> {
    let turn = EmoteType::TurnToTargetEmoteType as u32;
    let turns = emotes
        .first()
        .is_some_and(|(_, emote)| emote.action == turn);
    let first = if turns { 0 } else { 1 };
    let emotes = (first..).zip(emotes);
    let emotes = emotes.map(|(step, (delay, emote))| EmoteRecord {
        category: category.clone() as u32,
        item,
        quest: quest.into(),
        step,
        delay,
        ..emote
    });
    emotes.collect()
}

/// Several sets, in the order that a store returns them in.
fn all_of<const N: usize>(sets: [Vec<EmoteRecord>; N]) -> Vec<EmoteRecord> {
    let mut emotes = sets.concat();
    emotes.sort_by(|a, b| {
        (a.category, a.item, &a.quest, a.step).cmp(&(b.category, b.item, &b.quest, b.step))
    });
    emotes
}

fn with_text(action: EmoteType, text: &str) -> EmoteRecord {
    EmoteRecord {
        action: action as u32,
        text: text.into(),
        ..Default::default()
    }
}

fn tell(text: &str) -> EmoteRecord {
    with_text(EmoteType::TellEmoteType, text)
}

/// Turn to the player.
fn turn() -> EmoteRecord {
    with_text(EmoteType::TurnToTargetEmoteType, "")
}

fn gesture(command: Command) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::MotionEmoteType as u32,
        amount: command as u32,
        ..Default::default()
    }
}

/// What nearly all vendors did when a player used them: they greeted them four times in five, and made
/// one of four gestures half of the time. The chances are those of ACE World. In the captures, 83 of
/// 417 neither turned nor spoke, about half made a gesture in either case, and the four were about as
/// common. Novedion and the Scrivener of Void Magic always greet, and have no gestures in ACE World.
/// In the captures, they did greet all 12 times, and one of them made a gesture once. Ianto greeted
/// players all 15 times, but has the usual 80% in ACE World, without gestures.
pub(crate) fn vendor() -> Vec<EmoteRecord> {
    welcome(&GESTURES)
}

/// What Jeeves does, from ACE World alone: he only bows.
pub(crate) fn jeeves() -> Vec<EmoteRecord> {
    welcome(&[Command::BowDeep])
}

fn welcome(gestures: &[Command]) -> Vec<EmoteRecord> {
    let with_chance = |percent, emote| (0.0, EmoteRecord { percent, ..emote });
    let mut emotes = vec![with_chance(0.8, turn())];
    let gestures = gestures.iter().cloned().map(gesture);
    emotes.extend(gestures.map(|it| with_chance(0.125, it)));
    set((EmoteCategory::VendorEmoteCategory, 0, ""), emotes)
}

fn server_text(text: &str) -> EmoteRecord {
    with_text(EmoteType::DirectBroadcastEmoteType, text)
}

fn pop_up(text: &str) -> EmoteRecord {
    with_text(EmoteType::PopUpEmoteType, text)
}

fn about_quest(action: EmoteType, text: &str) -> EmoteRecord {
    let quest = quest_name(text);
    EmoteRecord {
        min_delta: temporary_wait(quest),
        max_solves: temporary_limit(quest),
        ..with_text(action, text)
    }
}

fn ask(quest: &str) -> EmoteRecord {
    about_quest(EmoteType::InqQuestEmoteType, quest)
}

fn stamp(quest: &str) -> EmoteRecord {
    about_quest(EmoteType::StampQuestEmoteType, quest)
}

/// Ask whether the player did the quest this many times.
fn ask_times(quest: &str, min: u32, max: u32) -> EmoteRecord {
    EmoteRecord {
        min,
        max,
        ..about_quest(EmoteType::InqQuestSolvesEmoteType, quest)
    }
}

/// From now on, the player's kills count for this quest.
fn start_counting(quest: &str) -> EmoteRecord {
    about_quest(EmoteType::SetQuestCompletionsEmoteType, quest)
}

fn erase(quest: &str) -> EmoteRecord {
    about_quest(EmoteType::EraseQuestEmoteType, quest)
}

/// Have the player answer this with yes or no.
fn ask_player(text: &str) -> EmoteRecord {
    with_text(EmoteType::InqYesNoEmoteType, text)
}

/// Ask for a number of the player. What the NPC does then is in the sets for `text`.
fn ask_number(text: &str, stat: PropertyInt, min: u32, max: u32) -> EmoteRecord {
    EmoteRecord {
        stat: stat as u32,
        min,
        max,
        ..with_text(EmoteType::InqIntStatEmoteType, text)
    }
}

fn set_mastery(mastery: SummoningMastery) -> EmoteRecord {
    EmoteRecord {
        stat: PropertyInt::SummoningMastery as u32,
        amount: mastery as u32,
        ..with_text(EmoteType::SetIntStatEmoteType, "")
    }
}

fn give_title(title: u32) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::AddCharacterTitleEmoteType as u32,
        amount: title,
        ..Default::default()
    }
}

/// Experience for the player's level, but at most `max`.
fn level_reward(percent: f64, max: u32) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::AwardLevelProportionalXPEmoteType as u32,
        percent,
        max,
        ..Default::default()
    }
}

fn gift(class: u32, amount: u32) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::GiveEmoteType as u32,
        gift: class,
        amount,
        ..Default::default()
    }
}

/// Take this many of these.
fn take(class: u32, amount: u32) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::TakeItemsEmoteType as u32,
        ..gift(class, amount)
    }
}

/// Ask whether the player has this many of these. What it does then is in the sets for `text`.
fn ask_for(text: &str, class: u32, amount: u32) -> EmoteRecord {
    EmoteRecord {
        text: text.into(),
        action: EmoteType::InqOwnsItemsEmoteType as u32,
        ..gift(class, amount)
    }
}

fn give_contract(contract: ContractId) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::AddContractEmoteType as u32,
        amount: contract as u32,
        ..Default::default()
    }
}

fn reward(amount: u32) -> EmoteRecord {
    EmoteRecord {
        action: EmoteType::AwardNoShareXPEmoteType as u32,
        amount,
        ..Default::default()
    }
}

/// Those of Flinrala, for Brogord's Axe and Letter to Ryndya, and for whoever uses her. The texts,
/// the order, the experience, the pauses and the gesture are what players got in retail captures.
///
/// TODO: These are temporary, and so are the next ones, until there's data for all
/// NPCs.
pub(crate) fn flinrala() -> Vec<EmoteRecord> {
    let greeting = tell(
        "Greetings! Welcome to Holtburg! I am the local representative of the Explorer Society. My job is to help new arrivals in Dereth get settled in and learn their way around.",
    );
    // She bows for that long.
    let used = vec![
        (0.0, turn()),
        (0.0, gesture(Command::BowDeep)),
        (1.39, greeting),
    ];
    let axe = vec![
        (0.0, turn()),
        (
            0.0,
            tell(
                "You found one of my father's axes! Oh, thank you so much! You know, he was going to make me an axe of my own, as soon as I was big enough to hold one ...",
            ),
        ),
        (1.0, tell("I'm sorry ... I just miss him still ...")),
        (
            1.0,
            tell("No, no, I'm okay ... Allow me to reward you. It's the least I can do, really."),
        ),
        (0.0, reward(15_000)),
    ];
    let letter = vec![
        (0.0, turn()),
        (
            0.0,
            tell(
                "What's this? A letter from my father to my mother? ... oh! And he wrote it in the Redoubt, as he was waiting for the end to come. This is ... I cannot speak ... It is so kind of you, to return this to me.  To read his last words ...",
            ),
        ),
        (
            1.0,
            tell(
                "No, no, I'll be alright. It just overwhelms me sometimes, how much I miss him. I must reward you for this.",
            ),
        ),
        (0.0, reward(15_000)),
        (
            1.0,
            tell(
                "You have been so kind to bring me this remembrance of my father, perhaps you can help my friend Alfrin, just over there by Worcer.",
            ),
        ),
    ];
    let given = EmoteCategory::GiveEmoteCategory;
    all_of([
        set(USED, used),
        set((given.clone(), 5027, ""), axe),
        set((given, 30492, ""), letter),
    ])
}

const USED: Set = (EmoteCategory::UseEmoteCategory, 0, "");
const REMEMBER: &str =
    "Remember, if you ever get lost in this world simply type /lifestone to return to town.";
const SEE_PATHWARDEN: &str = "Make sure you stop by the Pathwarden over at 42.2N 33.7E before you go off to make a name for yourself. Speak with him to learn how you can gain access to a suit of armor that isn't to be sneezed at.";

fn done(quest: &'static str) -> Set {
    (EmoteCategory::QuestSuccessEmoteCategory, 0, quest)
}

fn open(quest: &'static str) -> Set {
    (EmoteCategory::QuestFailureEmoteCategory, 0, quest)
}

/// Those of Alcott, who sends newcomers in Holtburg to Buckminster. Like the next two,
/// they're what players got in retail captures, where 27 heard all of this. When he
/// said what else is from the captures and from ACE's data. He only turned to those who came back:
/// ACE World has him turn to newcomers too.
pub(crate) fn alcott() -> Vec<EmoteRecord> {
    let welcome = vec![
        (
            0.0,
            tell("Ahh welcome newcomer. Let me be the first to guide you through these lands."),
        ),
        (
            1.0,
            tell(
                "This blue crystal next to me is a lifestone. When you use the crystal you attune your spirit to this location.",
            ),
        ),
        (0.5, server_text("Double click the lifestone to use it.")),
        (
            1.0,
            tell(
                "Attuning your spirit will allow you to return to this location anytime you wish, or if the creatures of this land get the best of you.",
            ),
        ),
        (
            0.5,
            server_text("Type /lifestone anytime you wish to return to this location."),
        ),
        (
            2.0,
            tell(
                "The next step in your journey should be to seek out Buckminster inside the tavern located at 42.2N 33.7E.",
            ),
        ),
        (0.0, give_contract(ContractId::Contract185FindTheBarkeeper)),
        (
            1.0,
            tell("I have given you a contract that includes his information."),
        ),
        (0.0, stamp(LIFESTONE_QUEST)),
        (0.5, reward(7_000)),
        (
            0.0,
            pop_up("Click on the quill icon in the lower right corner to open your contract tab."),
        ),
    ];
    let see_buckminster = vec![
        (0.0, turn()),
        (
            0.0,
            tell(
                "Don't forget to visit the bartender. You can find his location in the contract I gave you.",
            ),
        ),
        (
            1.0,
            server_text(
                "Click on the quill icon in the lower right corner to open your contract panel.",
            ),
        ),
        (1.0, server_text(REMEMBER)),
    ];
    // Nobody in the captures heard this one. It's from ACE's data.
    let see_thorolf = tell(
        "Make sure you stop by Pathwarden Thorolf over at 42.2N, 33.6E before you go off to make a name for yourself.",
    );
    let farewell =
        tell("I wish you the best of luck in the world of Dereth. May the light shine on you.");
    all_of([
        set(USED, vec![(0.0, ask(LIFESTONE_QUEST))]),
        set(open(LIFESTONE_QUEST), welcome),
        set(done(LIFESTONE_QUEST), vec![(0.0, ask(BARTENDER_QUEST))]),
        set(open(BARTENDER_QUEST), see_buckminster),
        set(done(BARTENDER_QUEST), vec![(0.0, ask(TOKEN_QUEST))]),
        set(open(TOKEN_QUEST), vec![(0.0, turn()), (0.0, see_thorolf)]),
        set(done(TOKEN_QUEST), vec![(0.0, turn()), (0.0, farewell)]),
    ])
}

/// Those of Buckminster, whom 17 players heard in the captures.
///
/// TODO: In ACE's data, he also sends those to Alcott who haven't seen him.
pub(crate) fn buckminster() -> Vec<EmoteRecord> {
    let welcome = vec![
        (
            0.0,
            tell("Hey there pal. Always a pleasure to see a new face in town."),
        ),
        (
            1.0,
            tell(
                "The bartender next to me sells a few contracts. Contracts are a great way to find work around here. Sometimes people will even reward you with a pretty penny for your efforts.",
            ),
        ),
        (
            1.0,
            tell(
                "The contracts are sealed with different colored wax to denote their difficulty. A greenhorn like you should stick to the blue contracts for now.",
            ),
        ),
        (1.0, tell(SEE_PATHWARDEN)),
        (
            1.0,
            tell(
                "Oh yeah, one last thing. If you're ever finished with a contract simply abandon it.",
            ),
        ),
        (0.0, give_contract(ContractId::Contract189FindThePathwarden)),
        (0.0, stamp(BARTENDER_QUEST)),
        (0.5, reward(9_300)),
        (0.0, gift(PYREAL, 500)),
        (
            0.0,
            pop_up(
                "To view the different categories of items for sale at a vendor, click the green arrow in the trade window. Contracts are located in the gems tab.",
            ),
        ),
        (1.0, server_text(REMEMBER)),
    ];
    // In ACE's data, he repeats this line. The text is that of the captures.
    let again = vec![(0.0, tell(SEE_PATHWARDEN))];
    // 16 players heard this one.
    let armor = vec![(
        0.0,
        tell(
            "That Pathwarden Armor is pretty tough stuff, I hope it keeps you safe out there. Best of luck friend.",
        ),
    )];
    all_of([
        set(USED, vec![(0.0, turn()), (0.0, ask(BARTENDER_QUEST))]),
        set(open(BARTENDER_QUEST), welcome),
        set(done(BARTENDER_QUEST), vec![(0.0, ask(TOKEN_QUEST))]),
        set(open(TOKEN_QUEST), again),
        set(done(TOKEN_QUEST), armor),
    ])
}

/// What Thorolf asks when he gets the token. The rest of the name is ACE's.
const MET_WITH_TOKEN: &str = "PathwardenFound1111@TokenTurnIn";
const SENT_WITH_TOKEN: &str = "BartenderFound1111@TokenTurnIn";

/// Those of Pathwarden Thorolf. In the captures, 13 players sent by Buckminster used him,
/// and 13 others, and 24 gave him their token. He gave a full bag of granite 6 times and one of
/// steel 10 times. Which armor each is for, and what he says about the sollerets, is from ACE
/// World. The captures agree for the helm and the gauntlets. He turned to whoever gave him
/// something, but not to whoever used him, though ACE World has that.
///
/// TODO: He also took back the other armor and the robe, for the key to another chest.
pub(crate) fn thorolf() -> Vec<EmoteRecord> {
    let chat = || {
        pop_up(
            "Don't forget to talk with your fellow adventurers. Simply type /cg before your message in chat to talk with the whole server.",
        )
    };
    let sent = vec![
        (0.0, tell("So Buckminster sent you huh?")),
        (
            1.0,
            tell(
                "I'll tell you what. You give me that Pathwarden Token you've got in your main pack and I'll give you a key to this pretty chest. Won't get a better deal than that.",
            ),
        ),
        (0.0, stamp(PATHWARDEN_QUEST)),
        (0.0, reward(12_500)),
        (0.0, chat()),
    ];
    let not_sent = vec![
        (
            0.0,
            tell(
                "You may want to visit Buckminster in the tavern at 42.2N 33.7E, he will help you find your way in Dereth.",
            ),
        ),
        (
            1.0,
            tell(
                "However, if you just want to jump right in, hand me the Pathwarden Token from your backpack and I'll give you a key to this nice chest over here.",
            ),
        ),
    ];
    let hand_me = tell("Simply hand me that token and I'll give you a key to the chest beside me.");
    let hope = tell("I hope that armor treats you well, Dereth can be a dangerous place.");
    let welcome = || {
        [
            (
                0.0,
                tell(
                    "Welcome to Dereth!  I can see by this token that you are newly arrived from our home on Ispar.  We, the Pathwardens, are dedicated to helping all new arrivals with their starting equipment. Take this key. It can be used to open this chest you see behind me. The chest contains a full suit of armor that should help you until you can outfit yourself with quest equipment or treasure. Be warned, however, the chest will only open for you once, and it will re-lock upon closing, so make sure you take everything you want from the chest at once.  You should have at least seven empty spaces in your inventory when you use the key.",
                ),
            ),
            (0.0, gift(PATHWARDEN_KEY, 1)),
        ]
    };
    let outgrown = || {
        tell(
            "Once you have outgrown a piece of Pathwarden armor, you can bring it back to me to receive some other useful items.",
        )
    };
    let mut met = welcome().to_vec();
    met.extend([(0.0, outgrown()), (0.0, stamp(TOKEN_QUEST))]);
    let mut new = welcome().to_vec();
    new.extend([
        (0.0, stamp(PATHWARDEN_QUEST)),
        (0.0, outgrown()),
        (0.0, stamp(TOKEN_QUEST)),
        (0.0, reward(12_500)),
        (0.0, chat()),
        (0.0, ask(SENT_WITH_TOKEN)),
    ]);
    let see_buckminster = tell("Don't forget to visit Buckminster in the tavern at 42.2N 33.7E.");
    let given = (EmoteCategory::GiveEmoteCategory, PATHWARDEN_TOKEN, "");
    let swap = |armor, found: &str, bag, material: &str, what: &str| {
        let line = format!(
            "{found} already, have you?  Well done.  I'll take that back from you.  In exchange, I'll give you a bag of high quality {material}, which ought to be useful to you when you start tinkering your {what}.",
        );
        set(
            (EmoteCategory::GiveEmoteCategory, armor, ""),
            vec![(0.0, turn()), (0.0, tell(&line)), (0.0, gift(bag, 1))],
        )
    };
    let for_steel = |armor, found| swap(armor, found, FULL_STEEL_BAG, "Steel", "armor");
    all_of([
        for_steel(PATHWARDEN_SOLLERETS, "Found better footwear"),
        for_steel(PATHWARDEN_GAUNTLETS, "Found better gloves"),
        swap(
            PATHWARDEN_HELM,
            "Found a better helmet",
            FULL_GRANITE_BAG,
            "Granite",
            "weapons",
        ),
        set(USED, vec![(0.0, ask(TOKEN_QUEST))]),
        set(done(TOKEN_QUEST), vec![(0.0, hope)]),
        set(open(TOKEN_QUEST), vec![(0.0, ask(PATHWARDEN_QUEST))]),
        set(done(PATHWARDEN_QUEST), vec![(0.0, hand_me)]),
        set(open(PATHWARDEN_QUEST), vec![(0.0, ask(BARTENDER_QUEST))]),
        set(done(BARTENDER_QUEST), sent),
        set(open(BARTENDER_QUEST), not_sent),
        set(given, vec![(0.0, turn()), (0.0, ask(MET_WITH_TOKEN))]),
        set(done(MET_WITH_TOKEN), met),
        set(open(MET_WITH_TOKEN), new),
        set(open(SENT_WITH_TOKEN), vec![(0.0, see_buckminster)]),
    ])
}

/// What the Royal Guard asks. The rest of the names is ACE's.
const MUKKIRS_DONE: &str = "KillTaskSmallFledglingMukkirCompleted0806@4";
const MUKKIRS_BEGUN: &str = "KillTaskSmallFledglingMukkir0806@KillTaskInProgress";
const MUKKIRS_KILLED: &str = "KillTaskSmallFledglingMukkir0806@KillTaskCompleted";
/// Small Mukkir Squasher. The number is from ACE World, and is `SmallMukkirSquasher` in ACE's
/// `CharacterTitle`. asheron-rs has no names for titles.
const MUKKIR_SQUASHER: u32 = 425;

/// Those of the Royal Guard near Holtburg, who wants 15 Small Fledgling Mukkirs dead. His
/// request is from the captures: eight players heard it, four of them there. Nobody in the
/// captures used him later, so everything else is from ACE World 0.9.296.
///
/// The parts of that are in the captures for other quests: another NPC gave a reward for ten
/// monsters that depended on the level, with a title that the player didn't show yet, and a
/// third one had enough "for now".
pub(crate) fn royal_guard() -> Vec<EmoteRecord> {
    let request = tell(
        "I have been sent by Queen Elysa to seek the aid of those willing to give it.  There is a small nest of those vile Mukkir just northeast of here.  If you will go thin out their number, say, kill 15 of the Small Mukkir Fledglings, I will reward you for your efforts.",
    );
    let progress = [
        server_text("You've killed %tqc out of %tqm Small Fledgling Mukkir."),
        tell(
            "Return to me after you have killed %tqm Small Mukkir Fledglings and I will reward you.",
        ),
    ];
    let reward = [
        tell(
            "Excellent! The Queen will be most pleased. With their numbers thinned, we should be able to keep the local infestation of Mukkir in check for a time. Here, you've earned this reward.",
        ),
        level_reward(1.33, 150_000),
        give_title(MUKKIR_SQUASHER),
        server_text("The Royal Guard grants you the \"Small Mukkir Squasher\" Title."),
        stamp(MUKKIR_QUEST),
        erase(MUKKIR_COUNTER),
    ];
    let enough = [
        tell("You have killed enough Small Mukkir Fledglings for now."),
        server_text("You may complete this quest again in %tqt."),
    ];
    let at_once = |emotes: &[EmoteRecord]| {
        let emotes = emotes.iter().cloned();
        emotes.map(|emote| (0.0, emote)).collect()
    };
    all_of([
        set(USED, at_once(&[turn(), ask(MUKKIRS_DONE)])),
        set(done(MUKKIRS_DONE), at_once(&enough)),
        set(
            open(MUKKIRS_DONE),
            at_once(&[ask_times(MUKKIRS_BEGUN, 1, 9999)]),
        ),
        set(done(MUKKIRS_BEGUN), at_once(&[ask(MUKKIRS_KILLED)])),
        set(
            open(MUKKIRS_BEGUN),
            at_once(&[request, start_counting(MUKKIR_COUNTER)]),
        ),
        set(done(MUKKIRS_KILLED), at_once(&reward)),
        set(open(MUKKIRS_KILLED), at_once(&progress)),
    ])
}

/// Mudslinger. The number is from ACE World, and is `Mudslinger` in ACE's `CharacterTitle`.
const MUDSLINGER: u32 = 97;

/// Those of Aun Akuarea, who wants five Mud Golem Sludge Lords dead, and has more for
/// whoever killed ten of them at all. His request is from the captures, where nobody came
/// back to him. All that he says after that and what he gives is from ACE World 0.9.296, and
/// so is that he wants ten, which the client's list of contracts says too.
///
/// TODO: In ACE World, he goes on with the task for five after he gave the reward for ten.
/// Here, he only does when he's used again, as that would be three quests at once.
pub(crate) fn aun_akuarea() -> Vec<EmoteRecord> {
    const ANSWERS: [&str; 6] = [
        "GolemMudSludgeLordSlayerQuest@1",
        "GolemMudSludgeLordSlayerQuest@2",
        "GolemMudSludgeLordSlayerQuest@3",
        "GolemMudSludgeLordSlayerQuest@4",
        "GolemMudSludgeLordSlayerQuest@5",
        "GolemMudSludgeLordSlayerQuest@6",
    ];
    let [five, four, three, two, one, none] = ANSWERS;
    let good_luck = tell(
        "Good luck to you, hunter! Return to me to see your progress in your efforts against the Mud Golem Sludge Lords. The spirits will speak and tell me of your victories!",
    );
    let progress = |kills: &str| {
        let text = format!(
            "The spirits tell me you have defeated {kills} of the Sludge Lords! Good! You are well on your way as a warrior!"
        );
        vec![(0.0, tell(&text))]
    };
    let ask_for = |quest, kills| vec![(0.0, ask_times(quest, kills, kills))];
    all_of([
        set(
            USED,
            vec![(0.0, turn()), (0.0, ask_times(SLUDGE_LORD_TOTAL, 10, 9999))],
        ),
        set(
            done(SLUDGE_LORD_TOTAL),
            vec![
                (
                    0.0,
                    tell(
                        "Excellent! Your keh burns brightly with victory! Here is something to recognize your efforts in hunting the Mud Golem Sludge Lords!",
                    ),
                ),
                (1.0, gift(MUDSLINGER_TOKEN, 1)),
                (1.0, reward(100_000)),
                (
                    1.0,
                    tell(
                        "Return the token to me and I will bestow an appropriate title upon you, buhdi!",
                    ),
                ),
                (0.0, erase(SLUDGE_LORD_TOTAL)),
            ],
        ),
        set(open(SLUDGE_LORD_TOTAL), vec![(0.0, ask(SLUDGE_LORD_QUEST))]),
        set(
            open(SLUDGE_LORD_QUEST),
            vec![
                (
                    0.0,
                    tell(
                        "Greetings. I am Aun Akuarea. I am the youngest of the seven who have left Palenqual to hunt! As I am the youngest, I have chosen the Mud Golem Sludge Lord as my prey. They are slow, but powerful for one such as I.",
                    ),
                ),
                (
                    1.0,
                    tell(
                        "Would you like to hunt them as well? Very well, scour this region and others like it and I am sure you will find the golem. Kill five of these golems, return to me and I will see that your battles are rewarded!",
                    ),
                ),
                (0.0, start_counting(SLUDGE_LORD_COUNTER)),
                (0.0, stamp(SLUDGE_LORD_QUEST)),
            ],
        ),
        set(
            done(SLUDGE_LORD_QUEST),
            vec![(0.0, ask_times(five, 5, 9999))],
        ),
        set(
            done(five),
            vec![
                (
                    0.0,
                    tell(
                        "Excellent! Your keh burns brightly with victory! As I promised, a reward for you! It isn't much, simply some fixings I brought with me from Timaru! Here, feast with me as we celebrate your achievement!",
                    ),
                ),
                (0.0, erase(SLUDGE_LORD_COUNTER)),
                (0.0, erase(SLUDGE_LORD_QUEST)),
                (1.0, gift(TASTY_PUDDING, 6)),
            ],
        ),
        set(open(five), ask_for(four, 4)),
        set(done(four), progress("four")),
        set(open(four), ask_for(three, 3)),
        set(done(three), progress("three")),
        set(open(three), ask_for(two, 2)),
        set(done(two), progress("two")),
        set(open(two), ask_for(one, 1)),
        set(done(one), progress("one")),
        set(open(one), ask_for(none, 0)),
        set(done(none), vec![(0.0, good_luck.clone())]),
        set(open(none), vec![(0.0, good_luck)]),
        set(
            (EmoteCategory::GiveEmoteCategory, MUDSLINGER_TOKEN, ""),
            vec![
                (0.0, turn()),
                (
                    0.0,
                    tell("Welcome back, Buhdi! Have you come to get your title? Excellent!"),
                ),
                (1.0, give_title(MUDSLINGER)),
            ],
        ),
    ])
}

/// Those of a statue in Arwic that gives this mastery of Summoning. The question, both answers and
/// their order are from the captures, where players used one 5 times. The answers for those who
/// have a mastery already are only from ACE World. It asks for level 50 before the first one, but
/// in the captures, somebody got theirs at level 16.
///
/// TODO: In ACE World, someone of level 200 who walks the Path of Light can change it after 27
/// days for trade notes and luminance, or at once for a Mastery Reset Certificate.
pub(crate) fn statue(mastery: SummoningMastery) -> Vec<EmoteRecord> {
    let name = mastery.to_string();
    let number = mastery.clone() as u32;
    let question = format!("Would you like to become a {name}? Future changes will be costly.");
    // The names of these sets are those of ACE World.
    let is_same = format!("SummoningMastery_{number}-{number}");
    let is_high_enough = "Level_200-9999";
    let yes = EmoteCategory::TestSuccessEmoteCategory as u32;
    let no = EmoteCategory::TestFailureEmoteCategory as u32;
    let after = |category: u32, text: &str, emotes: Vec<EmoteRecord>| {
        let emotes = (1..).zip(emotes);
        let emotes = emotes.map(|(step, emote)| EmoteRecord {
            category,
            quest: text.into(),
            step,
            ..emote
        });
        emotes.collect::<Vec<_>>()
    };
    let says = |text: &str| vec![server_text(text)];
    let stat = PropertyInt::SummoningMastery;
    all_of([
        set(
            USED,
            vec![(0.0, ask_number(&is_same, stat, number, number))],
        ),
        after(yes, &is_same, says(&format!("You are already a {name}."))),
        after(no, &is_same, vec![ask(FREE_MASTERY_QUEST)]),
        set(open(FREE_MASTERY_QUEST), vec![(0.0, ask_player(&question))]),
        after(
            yes,
            &question,
            vec![
                stamp(FREE_MASTERY_QUEST),
                stamp(MASTERY_QUEST),
                set_mastery(mastery),
                server_text(&format!("You are now a {name}.")),
            ],
        ),
        after(
            no,
            &question,
            says(&format!("Use the statue again if wish to become a {name}")),
        ),
        set(done(FREE_MASTERY_QUEST), vec![(0.0, ask(MASTERY_QUEST))]),
        set(
            done(MASTERY_QUEST),
            vec![(
                0.0,
                server_text("You have changed your summoning mastery too recently"),
            )],
        ),
        set(
            open(MASTERY_QUEST),
            vec![(
                0.0,
                ask_number(is_high_enough, PropertyInt::Level, 200, 9999),
            )],
        ),
        after(
            no,
            is_high_enough,
            says("You must be at least level 200 to change your mastery again."),
        ),
        after(
            yes,
            is_high_enough,
            says("You must walk the Path of Light to change your mastery again."),
        ),
    ])
}

/// The columns of `npc_emotes`, apart from `temporary`. The first five are its key.
const EMOTES: [(&str, Column); 14] = [
    ("npc", CLASS),
    ("category", ANY),
    ("item", ANY),
    ("quest", Column::Text),
    ("step", ANY),
    ("action", ANY),
    ("delay", Column::Real(0, MAX_DELAY)),
    ("text", Column::Text),
    ("gift", ANY),
    ("stat", ANY),
    ("amount", ANY),
    ("min", ANY),
    ("max", ANY),
    ("percent", Column::Real(0, MAX_PERCENT)),
];

/// The table, with the emotes of these NPCs as temporary rows.
pub(crate) fn schema(prefix: Option<&str>, npcs: &[NpcRecord]) -> String {
    let emotes = npcs
        .iter()
        .flat_map(|npc| npc.emotes.iter().map(|emote| (npc.class, emote)));
    let rows = emotes.map(|(npc, emote)| {
        let EmoteRecord {
            category,
            item,
            step,
            action,
            delay,
            gift,
            stat,
            amount,
            min,
            max,
            percent,
            ..
        } = emote;
        let [quest, text] = [&emote.quest, &emote.text].map(|text| text.replace('\'', "''"));
        format!("{npc}, {category}, {item}, '{quest}', {step}, {action}, {delay:?}, '{text}', {gift}, {stat}, {amount}, {min}, {max}, {percent:?}")
    });
    let rows: Vec<String> = rows.collect();
    table(&table_name(prefix, "npc_emotes"), &EMOTES, 5, &rows)
}

/// An expression: a JSON array with the `EmoteRecord`s of the class that `class`
/// is, in the order of their keys.
pub(crate) fn select(prefix: Option<&str>, class: &str) -> String {
    let [emotes, quests] = ["npc_emotes", "quest_definitions"].map(|name| table_name(prefix, name));
    let fields = EMOTES[1..]
        .iter()
        .map(|(name, _)| format!("'{name}', e.{name}"));
    let fields = fields.collect::<Vec<_>>().join(", ");
    let about_quests = [
        EmoteType::InqQuestEmoteType,
        EmoteType::InqQuestSolvesEmoteType,
        EmoteType::StampQuestEmoteType,
        EmoteType::SetQuestCompletionsEmoteType,
        EmoteType::EraseQuestEmoteType,
    ];
    let about_quests = about_quests.map(|action| (action as u32).to_string());
    let about_quests = about_quests.join(", ");
    // As `quest_name`
    let quest = "substr(e.text, 1, instr(e.text || '@', '@') - 1)";
    format!(
        "json((SELECT json_group_array(json(emote)) FROM (SELECT json_object({fields}, 'min_delta', q.min_delta, 'max_solves', q.max_solves) AS emote FROM {emotes} e LEFT JOIN {quests} q ON e.action IN ({about_quests}) AND q.name = {quest} WHERE e.npc = {class} ORDER BY e.category, e.item, e.quest, e.step)))"
    )
}

/// What Sir Rylanan asks when he gets the note. The rest of the name is ACE's.
const NOTE_GIVEN: &str = "HoltburgComplete@02";

/// Those of Sir Rylanan, for the Holtburg part of the quest Regicide:
///
/// 1. A Hollow Minion in the house of the Reformed Bandit leaves A Cryptic Note.
/// 2. For that, he opens the portal to the Asuger Temple: see `portals`.
/// 3. Another Hollow Minion there leaves the key to the Storage Chest, which has the Glass
///    Spherule in it.
/// 4. He takes that, and closes the portal again.
///
/// Five captures show all of it, with the same words as ACE World. The pauses are those of the
/// captures, and so is the experience, where ACE World has a tenth. He turned to whoever used him or
/// gave him something, and each of the four things that he says when he's used was captured too. When
/// he says which of them, what he says to those who come again too early, and when he stamps and
/// erases is from ACE World.
///
/// TODO: The other towns' parts. He also asks about those, and stamps `RegicideSpherule` for the
/// ones who take them on.
pub(crate) fn rylanan() -> Vec<EmoteRecord> {
    let given = |item| (EmoteCategory::GiveEmoteCategory, item, "");
    let too_early = vec![
        (
            0.0,
            tell(
                "Thank you, but my hands are full with administrative affairs at the moment. I shall have to ask you to return at another time--perhaps two weeks from now.",
            ),
        ),
        (1.0, gift(CRYPTIC_NOTE, 1)),
    ];
    let sent_to_the_temple = vec![
        (
            0.0,
            tell(
                "You say you found this note in that bandit's house? Surrounded by a pack of Hollow Minions? I knew that fellow was up to no good! Look here...it refers to Asuger Temple, up to the north. Last I heard, the temple was just a Banderling hideout...harmless really. I wonder what sort of trouble might be brewing up there? Find out what is going on, and I'm sure I could find something in the Guard's coffers to reward you with.",
            ),
        ),
        (0.0, stamp(TEMPLE_QUEST)),
    ];
    let spherule = vec![
        (0.0, turn()),
        (
            0.0,
            tell("What a strange object! Perfectly round, and perfectly smooth!"),
        ),
        (
            2.0,
            server_text(
                "Sir Rylanan holds the spherule up to the light and stares into the milky glass.",
            ),
        ),
        (
            2.0,
            tell(
                "What substance could possibly be swirling around in there? Looks like portal space energy, doesn't it?",
            ),
        ),
        (
            2.0,
            server_text(
                "Sir Rylanan starts to shake the spherule but suddenly thinks better of it.",
            ),
        ),
        (
            2.0,
            tell(
                "I am out of my depth here...the mages of the Arcanum might be able to fathom this object's purpose. I will send it to the Arcanum for analysis.",
            ),
        ),
        (
            2.0,
            tell(
                "I believe Sir Tenshin would be very interested to hear about your discoveries. He is heading up the garrision down in Shoushi. This letter will serve as your introduction to him--I have chronicled your discoveries, as well as the contents of the note you found earlier.",
            ),
        ),
        (1.0, gift(LETTER_TO_TENSHIN, 1)),
        (0.0, stamp(HOLTBURG_QUEST)),
        (0.0, erase(TEMPLE_QUEST)),
        (
            1.0,
            tell("I should now reward you for your aid in investigating this matter."),
        ),
        (1.0, reward(50_000)),
        (1.0, gift(WOOD_HEART, 1)),
        (1.0, gift(WOOD_HEART, 1)),
        (1.0, gift(WOOD_HEART, 1)),
    ];
    let see_tenshin = "You have helped me a great deal my friend--have you taken the letter  I gave you to Sir Tenshin in Shoushi? He should be updated on what has transpired here.";
    let has_spherule = "I see you've returned from Asuger Temple in one piece. Did you find anything out of the ordinary while you were there?";
    let has_note = "You're back! How did your interview with that ex-bandit go? Did you find anything of note in his house?";
    let request = "I've recently been assigned to Holtburg to build a garrision and be on the lookout for suspicious happenings. There is one fellow on the outskirts of town that I've been keeping my eye on. He's just moved here from Marae Lassel and sometimes comes into town for provisions. He says he's been \"reformed\", but I can spot a bandit when I see one! Townsfolk say they've spotted shady-looking guests coming and going from his house at odd hours. Could you go check on him? His house lies to the northwest of town, past the Holtburg West Training Academy.";
    let only = |text| vec![(0.0, tell(text))];
    all_of([
        set(
            given(CRYPTIC_NOTE),
            vec![(0.0, turn()), (0.0, ask(NOTE_GIVEN))],
        ),
        set(done(NOTE_GIVEN), too_early),
        set(open(NOTE_GIVEN), sent_to_the_temple),
        set(given(GLASS_SPHERULE), spherule),
        set(USED, vec![(0.0, turn()), (0.0, ask(HOLTBURG_QUEST))]),
        set(done(HOLTBURG_QUEST), only(see_tenshin)),
        set(open(HOLTBURG_QUEST), vec![(0.0, ask(SPHERULE_QUEST))]),
        set(done(SPHERULE_QUEST), only(has_spherule)),
        set(open(SPHERULE_QUEST), vec![(0.0, ask(NOTE_QUEST))]),
        set(done(NOTE_QUEST), only(has_note)),
        set(open(NOTE_QUEST), only(request)),
    ])
}

/// Those of the Reformed Bandit. That he turns, his words and the pause are from the captures, and
/// that they depend on the note is from ACE World.
///
/// TODO: After that, he casts a spell and is gone for a minute. If a player gives him the note,
/// he gives it back and does the same.
pub(crate) fn reformed_bandit() -> Vec<EmoteRecord> {
    let caught = vec![
        (
            0.0,
            server_text(
                "The \"reformed\" bandit has an extremely guilty look on his face. He even looks as if he might run for the hills.",
            ),
        ),
        (2.0, tell("Look! Behind you! Is that the white bunny?!")),
    ];
    let greeting = "Greetings, stranger. I've done many things to be ashamed of in the past, but I've come here to make a new start near the fair town of Holtburg. I enjoy the peace and quiet of these parts. Would you mind if I asked you to be on your way? I am entertaining some important guests, and I don't want them to be disturbed.";
    all_of([
        set(USED, vec![(0.0, turn()), (0.0, ask(NOTE_QUEST))]),
        set(done(NOTE_QUEST), caught),
        set(open(NOTE_QUEST), vec![(0.0, tell(greeting))]),
    ])
}

/// What Monty asks before he sells ten tokens.
const TEN_TOKENS: &str = "Would you like to buy 10 High Stakes tokens?";

/// Those of Monty the Munificent, who takes Trade Notes (250,000) for gambling tokens: 20 for
/// ten, and two for one. Players show him one of the notes.
///
/// Seven captures show him selling ten of these tokens, 40 times. He only turned to the player once
/// he had the notes, and gave the tokens when he looked there. The captures also show that he sells
/// one of the others for one smaller note without asking, 7 times. That he does so for two of these,
/// also after a no, and what he says to those who have less than two is only from ACE World.
///
/// When he's used, he said two lines at once in all 5 captured cases. In ACE World, there's a second
/// between them, and he wishes luck after another.
///
/// In ACE World, the sets after a question have names of their own, and `Goto` leads to the one
/// with two notes. Here, the name of a set is the question.
///
/// TODO: The other two notes with their tokens, and Trade Jester cards.
pub(crate) fn monty() -> Vec<EmoteRecord> {
    let luck = || tell("Best of luck to you.");
    let yes = |name| (EmoteCategory::TestSuccessEmoteCategory, 0, name);
    let no = |name| (EmoteCategory::TestFailureEmoteCategory, 0, name);
    let (has_twenty, still_has_twenty, has_two) = ("Has20MMDs", "StillHas20MMDs", "Has2MMDs");
    let sell_one = || vec![(0.0, ask_for(has_two, TRADE_NOTE, 2))];
    let trade = |notes, tokens| {
        vec![
            (0.0, take(TRADE_NOTE, notes)),
            (0.0, turn()),
            (0.0, gift(GAMBLING_TOKEN, tokens)),
            (0.0, luck()),
        ]
    };
    let shown = (EmoteCategory::RefuseEmoteCategory, TRADE_NOTE, "");
    all_of([
        set(shown, vec![(0.0, ask_for(has_twenty, TRADE_NOTE, 20))]),
        set(yes(has_twenty), vec![(0.0, ask_player(TEN_TOKENS))]),
        set(no(has_twenty), sell_one()),
        set(
            yes(TEN_TOKENS),
            vec![(0.0, ask_for(still_has_twenty, TRADE_NOTE, 20))],
        ),
        set(no(TEN_TOKENS), sell_one()),
        set(yes(still_has_twenty), trade(20, 10)),
        set(yes(has_two), trade(2, 1)),
        set(
            no(has_two),
            vec![
                (0.0, turn()),
                (
                    0.0,
                    tell("You do not have the required number of MMD notes"),
                ),
            ],
        ),
        set(
            USED,
            vec![
                (0.0, turn()),
                (
                    1.0,
                    tell(
                        "Hello, and welcome to my new house! Isn't this nicer than that terrible outdoor location? Boddry there sells a little pamphlet that will tell you our rules and sell you gambling tokens. Look it over, and if you think you have the favor of Dame Fortune, gamble with my Gamesmasters.",
                    ),
                ),
                (
                    0.0,
                    tell(
                        "A Low Stakes token will cost you an M note. Medium stakes an MM note. High stakes 2 MMD notes. Simply hand me the trade note for the level of token you desire.",
                    ),
                ),
            ],
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::known;
    use crate::items::definitions::{by_class, temporary as definitions};

    fn all(emotes: Vec<EmoteRecord>) -> Reactions {
        reactions(emotes, &by_class(definitions()), &known())
    }

    /// What's wanted with Flinrala's emotes for the axe, changed like this.
    fn axe(change: impl FnOnce(&mut Vec<EmoteRecord>)) -> Reactions {
        let mut emotes = flinrala();
        emotes.retain(|emote| emote.item == 5027);
        change(&mut emotes);
        all(emotes)
    }

    /// The same for what Buckminster does when he's used.
    fn used(change: impl FnOnce(&mut Vec<EmoteRecord>)) -> Reactions {
        let mut emotes = buckminster();
        change(&mut emotes);
        all(emotes)
    }

    #[test]
    fn npcs_turn_first_to_whoever_gives_them_something() {
        for (emotes, items) in [
            (flinrala(), 2),
            (thorolf(), 4),
            (aun_akuarea(), 1),
            (rylanan(), 2),
        ] {
            let Reactions {
                wants, unusable, ..
            } = all(emotes);
            assert_eq!((wants.len(), unusable), (items, vec![]));
            for Wanted { item, reaction } in wants {
                assert_eq!(reaction.steps[0].action, Action::Turn, "{item}");
            }
        }
    }

    #[test]
    fn flinrala_wants_two_items_and_takes_two_seconds_for_each() {
        let Reactions {
            wants,
            examines,
            used,
            unusable,
        } = all(flinrala());
        assert_eq!((examines, unusable), (vec![], vec![]));
        let bows_for = duration(&used.unwrap().steps);
        assert!((bows_for - 1.39).abs() < 1e-6);
        let about = wants
            .iter()
            .map(|wanted| (wanted.item, wanted.reaction.steps.len()));
        assert_eq!(about.collect::<Vec<_>>(), [(5027, 5), (30492, 5)]);
        for Wanted { reaction, .. } in wants {
            let steps = &reaction.steps;
            assert_eq!((duration(steps), experience(steps)), (2.0, 15_000));
        }
    }

    #[test]
    fn all_of_what_newcomers_hear_can_be_used() {
        for (emotes, wants) in [
            (alcott(), &[][..]),
            (buckminster(), &[]),
            (
                thorolf(),
                &[
                    PATHWARDEN_SOLLERETS,
                    PATHWARDEN_GAUNTLETS,
                    PATHWARDEN_HELM,
                    PATHWARDEN_TOKEN,
                ],
            ),
            (royal_guard(), &[]),
            (aun_akuarea(), &[MUDSLINGER_TOKEN]),
            (rylanan(), &[GLASS_SPHERULE, CRYPTIC_NOTE]),
            (reformed_bandit(), &[]),
        ] {
            let all = all(emotes);
            let items: Vec<_> = all.wants.iter().map(|wanted| wanted.item).collect();
            assert_eq!((&items[..], all.unusable), (wants, vec![]));
            assert!(all.used.unwrap().test.is_some());
        }
    }

    #[test]
    fn vendors_make_a_gesture_half_of_the_time() {
        let welcome = Welcome::new(&vendor()).unwrap();
        for (roll, expected) in [
            (0.0, Some(Command::Wave)),
            (0.124, Some(Command::Wave)),
            (0.126, Some(Command::BowDeep)),
            (0.3, Some(Command::Shrug)),
            (0.499, Some(Command::Nod)),
            (0.501, None),
            (0.999, None),
        ] {
            assert_eq!(welcome.gesture(roll), expected, "{roll}");
        }
        assert_eq!(Welcome::new(&[]), Ok(Welcome::default()));
        assert_eq!(Welcome::default().gesture(0.0), None);
    }

    /// Added up, these are a tiny bit more than 1.
    #[test]
    fn chances_that_are_rounded_can_still_be_1_together() {
        let with = |chances: [f64; 4]| {
            let mut emotes = vendor();
            for (emote, chance) in emotes[1..].iter_mut().zip(chances) {
                emote.percent = chance;
            }
            Welcome::new(&emotes)
        };
        let chances = [0.05, 0.55, 0.3, 0.1];
        assert!(chances.iter().sum::<f64>() > 1.0);
        assert_eq!(with(chances).unwrap().gesture(0.999), Some(Command::Nod));
        let last = vendor().pop().unwrap();
        assert_eq!(with([0.05, 0.55, 0.3, 0.1001]), Err(last.row()));
    }

    #[test]
    fn vendors_greet_four_times_in_five() {
        let greets = |emotes: &[EmoteRecord], roll| Welcome::new(emotes).unwrap().greets(roll);
        for emotes in [vendor(), jeeves()] {
            for (roll, expected) in [(0.0, true), (0.799, true), (0.801, false), (0.999, false)] {
                assert_eq!(greets(&emotes, roll), expected, "{roll}");
            }
        }
        assert!(greets(&[], 0.999));
        let mut never = vendor();
        never[0].percent = 0.0;
        assert!(!greets(&never, 0.0));
    }

    #[test]
    fn vendors_only_have_a_greeting_and_gestures() {
        let changes: [fn(&mut EmoteRecord); 8] = [
            |emote| *emote = vendor()[0].clone(), // Two chances to greet
            |emote| emote.percent = 0.7,          // More than 1 with the others
            |emote| emote.percent = -0.1,
            |emote| emote.percent = f64::NAN,
            |emote| emote.amount = 0,
            |emote| emote.action = EmoteType::TellEmoteType as u32,
            |emote| emote.item = 258,
            |emote| emote.quest = "Quest".into(),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut emotes = vendor();
            change(&mut emotes[1]);
            // With too much for the others, it's the first of these that goes over 1.
            let bad = if i == 1 { 4 } else { 1 };
            let bad = Err(emotes[bad].row());
            assert_eq!(Welcome::new(&emotes), bad, "change {i}");
        }
        for percent in [1.1, -0.1, f64::NAN] {
            let mut emotes = vendor();
            emotes[0].percent = percent;
            assert_eq!(Welcome::new(&emotes), Err(emotes[0].row()), "{percent}");
        }
    }

    #[test]
    fn steps_come_in_the_order_of_their_numbers() {
        assert_eq!(axe(|emotes| emotes.reverse()), axe(|_| {}));
        assert_eq!(used(|emotes| emotes.reverse()), used(|_| {}));
    }

    #[test]
    fn one_emote_that_does_not_work_leaves_out_all_for_the_item() {
        let changes: [fn(&mut Vec<EmoteRecord>); 11] = [
            |emotes| emotes[1].action = EmoteType::TurnEmoteType as u32,
            |emotes| {
                let item = emotes[0].item;
                emotes[0] = like(&emotes[0], gesture(Command::Twitch2));
                emotes[0].item = item;
            },
            |emotes| emotes[1].action = u32::MAX,
            |emotes| emotes[1].delay = -1.0,
            |emotes| emotes[1].delay = 60.5,
            |emotes| emotes[1].delay = f32::NAN,
            |emotes| emotes[1].text = " ".into(),
            |emotes| emotes[1].text = "日本".into(), // Clients can't show it
            |emotes| emotes[1].text = "a".repeat(MAX_MESSAGE_LENGTH + 1),
            |emotes| emotes.extend(vec![emotes[1].clone(); MAX_STEPS]),
            |emotes| emotes.iter_mut().for_each(|emote| emote.item = 1), // Unknown
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let all = axe(change);
            assert_eq!((all.wants.len(), all.unusable.len()), (0, 1), "change {i}");
        }
        let heard = EmoteCategory::HearChatEmoteCategory as u32;
        let all = axe(|emotes| emotes[1].category = heard);
        let set = (heard, 5027, String::new());
        let lost = Unusable { set, row: None };
        assert_eq!((all.wants.len(), all.unusable), (1, vec![lost]));
    }

    fn first(emotes: &mut [EmoteRecord], action: EmoteType) -> &mut EmoteRecord {
        let action = action as u32;
        let mut emotes = emotes.iter_mut();
        emotes.find(|emote| emote.action == action).unwrap()
    }

    /// The second emote, at the place of the first.
    fn like(place: &EmoteRecord, emote: EmoteRecord) -> EmoteRecord {
        EmoteRecord {
            category: place.category,
            quest: place.quest.clone(),
            step: place.step,
            ..emote
        }
    }

    fn replace_after_stamp(emotes: &mut [EmoteRecord], emote: EmoteRecord) {
        let stamp = EmoteType::StampQuestEmoteType as u32;
        let next = emotes.iter().position(|it| it.action == stamp).unwrap() + 1;
        emotes[next] = like(&emotes[next], emote);
    }

    /// Someone could get a reward again and again, or only a part of it.
    #[test]
    fn one_emote_that_does_not_work_leaves_out_all_that_lead_to_it() {
        // The first emote is that he turns, and the second is what he asks.
        let changes: [fn(&mut Vec<EmoteRecord>); 18] = [
            |emotes| emotes[1].max_solves = None, // No such quest
            |emotes| emotes[1].delay = 1.0,
            |emotes| emotes[..2].iter_mut().for_each(|emote| emote.item = 258),
            |emotes| {
                let used = emotes[..2].iter_mut();
                used.for_each(|emote| emote.quest = "Quest".into());
            },
            |emotes| first(emotes, EmoteType::StampQuestEmoteType).min_delta = None,
            |emotes| {
                let second = first(emotes, EmoteType::StampQuestEmoteType).clone();
                emotes.push(second);
            },
            |emotes| first(emotes, EmoteType::AddContractEmoteType).amount = 0, // Unknown
            |emotes| {
                let second = first(emotes, EmoteType::AddContractEmoteType).clone();
                emotes.push(second);
            },
            |emotes| first(emotes, EmoteType::GiveEmoteType).gift = 1, // Unknown
            |emotes| first(emotes, EmoteType::GiveEmoteType).amount = 0,
            |emotes| first(emotes, EmoteType::GiveEmoteType).amount = 25_001, // More than a stack
            |emotes| first(emotes, EmoteType::PopUpEmoteType).text = String::new(),
            // There's no title 0.
            |emotes| emotes[2] = like(&emotes[2], give_title(0)),
            |emotes| emotes[2] = like(&emotes[2], level_reward(-1.0, 0)),
            |emotes| emotes[2] = like(&emotes[2], level_reward(f64::NAN, 0)),
            // Stamping and erasing the same quest
            |emotes| replace_after_stamp(emotes, erase(BARTENDER_QUEST)),
            |emotes| replace_after_stamp(emotes, start_counting(BARTENDER_QUEST)),
            // It would never end.
            |emotes| {
                let asks = emotes[1].clone();
                let done = EmoteCategory::QuestSuccessEmoteCategory as u32;
                let again = emotes.iter_mut().find(|emote| emote.category == done);
                let again = again.unwrap();
                *again = EmoteRecord {
                    category: done,
                    quest: again.quest.clone(),
                    ..asks
                };
            },
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let all = used(change);
            assert_eq!(all.used, None, "change {i}");
            // Those that aren't for using him have no use at all.
            let has_row = !matches!(i, 2 | 3);
            let is_named = all.unusable.iter().any(|it| it.row.is_some());
            assert_eq!(is_named, has_row, "change {i}: {:?}", all.unusable);
        }
    }

    /// Operators read this in the log.
    #[test]
    fn the_row_that_is_wrong_is_named() {
        let given = EmoteCategory::GiveEmoteCategory as u32;
        let set = (given, 5027, String::new());
        let row = |step| Some(Row(set.clone(), step));
        let of = |change: fn(&mut Vec<EmoteRecord>)| axe(change).unusable.remove(0);
        let wrong = of(|emotes| emotes[2].delay = -1.0);
        assert_eq!((&wrong.set, &wrong.row), (&set, &row(2)));
        assert_eq!(
            wrong.to_string(),
            "category 6, item 5027, quest \"\": bad row: category 6, item 5027, quest \"\", step 2"
        );
        // Of 5 and 20 more, the first that's too much
        let long = of(|emotes| {
            for step in 5..25 {
                let last = emotes[1].clone();
                emotes.push(EmoteRecord { step, ..last });
            }
        });
        assert_eq!(long.row, row(20));
        let lost = Unusable { set, row: None };
        assert_eq!(lost.to_string(), "category 6, item 5027, quest \"\"");
    }

    #[test]
    fn what_an_npc_says_about_a_quest_depends_on_the_stamp() {
        let quest = Quest {
            name: MUKKIR_QUEST.into(),
            wait: 3600,
            max_solves: 15,
        };
        let action = |text: &str| Action::Text(text.into());
        let stamp = Stamp {
            times: 3,
            stamped_at: 1000.0,
        };
        for (stamp, expected) in [(Some(stamp), "59m 0s, 3 of 15"), (None, "0s, 0 of 15")] {
            let said = action("%tqt, %tqc of %tqm").about(&quest, stamp, 1060.0);
            assert_eq!(said, action(expected));
        }
    }

    /// Someone without a stamp did it 0 times.
    #[test]
    fn an_npc_can_ask_how_often_a_player_did_a_quest() {
        let reaction = |text: &str| Reaction {
            steps: vec![Step {
                delay: 0.0,
                action: Action::Text(text.into()),
            }],
            test: None,
        };
        let [done, open] = ["done", "open"].map(reaction);
        let test = |min, max| Test {
            question: Question::Times(
                about_quest(EmoteType::InqQuestSolvesEmoteType, MUKKIR_COUNTER)
                    .quest()
                    .unwrap(),
                min,
                max,
            ),
            yes: done.clone(),
            no: open.clone(),
        };
        let stamp = |times| Stamp {
            times,
            stamped_at: 0.0,
        };
        for (min, max, times, is_done) in [
            (1, 9999, None, false),
            (1, 9999, Some(0), false),
            (1, 9999, Some(1), true),
            (2, 3, Some(1), false),
            (2, 3, Some(3), true),
            (2, 3, Some(4), false),
            (0, 0, None, true),
        ] {
            let expected = if is_done { &done } else { &open };
            let test = test(min, max);
            let answer = test.answer(times.map(stamp), 0, 1.0);
            assert_eq!(answer, Some(expected), "{min} {max} {times:?}");
        }
    }

    /// The first is what a player of level 16 got in the captures, for 1.33 of a level and at
    /// most 120,000. The others follow from ACE's formula.
    #[test]
    fn experience_for_a_level_has_limits() {
        for (level, min, max, expected) in [
            (16, 0, 120_000, 120_000),
            (12, 0, 120_000, 69_413),
            (1, 0, 0, 1330),
            (1, 2000, 0, 2000),
            (275, 0, 150_000, 150_000),
            (275, 0, 0, u32::MAX),
        ] {
            let percent = 1.33;
            let reward = Action::LevelExperience { percent, min, max };
            let expected = Action::Experience(expected);
            assert_eq!(reward.for_level(level), expected, "{level} {min} {max}");
        }
    }

    #[test]
    fn a_statue_asks_only_those_without_a_mastery() {
        let all = all(statue(SummoningMastery::Necromancer));
        assert_eq!((all.wants, all.examines), (vec![], vec![]));
        assert_eq!(all.unusable, []);
        let first = all.used.unwrap().test.unwrap();
        assert_eq!(first.question, Question::Is(Stat::Mastery, 2, 2));
        let says = |reaction: &Reaction| {
            let [step] = &reaction.steps[..] else {
                panic!("{reaction:?}");
            };
            step.action.clone()
        };
        let already = Action::Text("You are already a Necromancer.".into());
        assert_eq!(says(first.answer(None, 2, 0.0).unwrap()), already);
        for other in [0, 1, 3] {
            let next = first.answer(None, other, 0.0).unwrap().test.as_ref();
            let quest = next.unwrap().question.quest().unwrap();
            assert_eq!(quest.name, FREE_MASTERY_QUEST);
        }
    }

    #[test]
    fn the_server_only_knows_some_numbers_of_players() {
        let mut stats = CharacterStats::new();
        (stats.level, stats.summoning_mastery) = (7, 3);
        let of = |stat: PropertyInt| Stat::from_number(stat as u32).map(|it| it.of(&stats));
        assert_eq!(of(PropertyInt::Level), Some(7));
        assert_eq!(of(PropertyInt::SummoningMastery), Some(3));
        assert_eq!(of(PropertyInt::Gender), None);
        assert_eq!(Stat::from_number(u32::MAX), None);
    }

    /// Nor can they ask for or set anything else.
    #[test]
    fn statues_only_give_masteries_that_there_are() {
        let (set, ask) = (
            EmoteType::SetIntStatEmoteType,
            EmoteType::InqIntStatEmoteType,
        );
        let mastery = PropertyInt::SummoningMastery as u32;
        for (action, stat, amount) in [
            (&set, mastery, 0),
            (&set, mastery, 4),
            (&set, PropertyInt::Level as u32, 1),
            (&set, 0, 1),
            (&ask, 0, 0),
        ] {
            let mut emotes = statue(SummoningMastery::Naturalist);
            let changed = first(&mut emotes, action.clone());
            (changed.stat, changed.amount) = (stat, amount);
            assert_eq!(all(emotes).used, None, "{action:?} {stat} {amount}");
        }
    }

    /// It would still be the old one. After the player answered, it's the new one.
    #[test]
    fn a_number_that_just_changed_can_not_be_asked_for() {
        let experience = |action| EmoteRecord {
            amount: 5,
            percent: 0.5,
            ..with_text(action, "")
        };
        let mastery = || set_mastery(SummoningMastery::Primalist);
        let (level, number) = (PropertyInt::Level, PropertyInt::SummoningMastery);
        for (before, stat, is_usable) in [
            (vec![mastery()], number.clone(), false),
            (vec![mastery()], level.clone(), true),
            (
                vec![experience(EmoteType::AwardNoShareXPEmoteType)],
                level.clone(),
                false,
            ),
            (
                vec![experience(EmoteType::AwardNoShareXPEmoteType)],
                number.clone(),
                true,
            ),
            (
                vec![experience(EmoteType::AwardLevelProportionalXPEmoteType)],
                level.clone(),
                false,
            ),
            (vec![mastery(), ask_player("Sure?")], number, true),
        ] {
            let what = format!("{before:?} {stat:?}");
            let mut emotes = before;
            emotes.push(ask_number("Which?", stat, 1, 1));
            // What comes after a question is in the set for its answer.
            let asks = emotes.iter().position(|it| it.text == "Sure?");
            let after = asks.map(|asked| emotes.split_off(asked + 1));
            let mut all_sets = set(USED, emotes.into_iter().map(|it| (0.0, it)).collect());
            all_sets.extend(after.into_iter().flatten().map(|it| EmoteRecord {
                category: EmoteCategory::TestSuccessEmoteCategory as u32,
                quest: "Sure?".into(),
                step: 1,
                ..it
            }));
            assert_eq!(all(all_sets).used.is_some(), is_usable, "{what}");
        }
    }

    #[test]
    fn a_question_without_an_answer_ends_the_talk() {
        let done = EmoteCategory::QuestSuccessEmoteCategory as u32;
        // Without what only follows from those
        let all = used(|emotes| {
            emotes.retain(|emote| emote.category != done && emote.quest != TOKEN_QUEST);
        });
        assert_eq!(all.unusable, []);
        assert_eq!(all.used.unwrap().test.unwrap().yes, Reaction::default());
    }

    /// Only the one after a yes and a second count ends without a word if it's a no, as in ACE.
    #[test]
    fn monty_counts_before_and_after_he_asks() {
        let all = all(monty());
        assert_eq!((all.wants, all.unusable), (vec![], vec![]));
        let [shown] = &all.examines[..] else {
            panic!("{:?}", all.examines);
        };
        assert_eq!(shown.item, TRADE_NOTE);
        let first = shown.reaction.test.as_ref().unwrap();
        assert_eq!(first.question, Question::Owns(TRADE_NOTE, 20));
        let question = |has| first.answer(None, has, 0.0).unwrap().test.clone().unwrap();
        assert_eq!(question(19).question, Question::Owns(TRADE_NOTE, 2));
        let dialog = question(20);
        assert_eq!(dialog.question, Question::Wants(TEN_TOKENS.into()));
        assert_eq!(dialog.answer(None, 20, 0.0), None);
        assert_eq!(dialog.no.test, Some(question(19)));
        let again = dialog.yes.test.as_ref().unwrap();
        assert_eq!(again.question, Question::Owns(TRADE_NOTE, 20));
        assert_eq!(again.no, Reaction::default());
    }

    /// The server counts what the player had before, so it would count too many or too few.
    #[test]
    fn an_npc_can_not_count_what_it_just_took_or_gave() {
        let shown = (EmoteCategory::RefuseEmoteCategory, TRADE_NOTE, "");
        let after = |before: Vec<EmoteRecord>, ask| {
            let steps = before.into_iter().chain([ask]).map(|emote| (0.0, emote));
            all(set(shown.clone(), steps.collect()))
        };
        let key = (shown.0.clone() as u32, TRADE_NOTE, String::new());
        for change in [take(TRADE_NOTE, 2), gift(TRADE_NOTE, 2)] {
            let count = ask_for("Has3", TRADE_NOTE, 3);
            let same = after(vec![change.clone()], count.clone());
            // It's the question that comes too early.
            let unusable = Unusable {
                set: key.clone(),
                row: Some(Row(key.clone(), 2)),
            };
            assert_eq!((same.examines, same.unusable), (vec![], vec![unusable]));
            // Other items don't matter.
            let other = after(vec![change.clone()], ask_for("Has3", WOOD_HEART, 3));
            assert_eq!((other.examines.len(), other.unusable), (1, vec![]));

            // Another question in between changes nothing, unless the player answers it: all
            // before that is stored by then.
            let yes = |name| (EmoteCategory::TestSuccessEmoteCategory, 0, name);
            let between = |name, ask| {
                all(all_of([
                    set(shown.clone(), vec![(0.0, change.clone()), (0.0, ask)]),
                    set(yes(name), vec![(0.0, count.clone())]),
                ]))
            };
            assert_eq!(
                between("Hearts", ask_for("Hearts", WOOD_HEART, 1)).examines,
                []
            );
            assert_eq!(between("More?", ask_player("More?")).examines.len(), 1);
        }
    }

    #[test]
    fn an_npc_can_only_count_and_take_what_there_is() {
        let changes: [fn(&mut EmoteRecord); 2] = [|it| it.gift = 1, |it| it.amount = 0];
        for action in [
            EmoteType::InqOwnsItemsEmoteType,
            EmoteType::TakeItemsEmoteType,
        ] {
            for change in changes {
                let mut emotes = monty();
                change(first(&mut emotes, action.clone()));
                let all = all(emotes);
                assert_eq!(all.examines, [], "{action:?}");
                assert!(!all.unusable.is_empty());
                assert!(all.used.is_some());
            }
        }
    }
}
