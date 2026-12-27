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
//! its set `QuestSuccess` for that quest, or else with `QuestFailure`.
//!
//! TODO: In retail, NPCs also turned to the player before they said something, and
//! moved while they did. Other emotes asked other things, or spoke to everyone near.
//! Others were set off by coming near, by killing a monster or by an answer to a
//! question. When Flinrala is used, she should say three more lines and give a gem.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use asheron_rs::enums::{ContractId, EmoteCategory, EmoteType};
use serde::Deserialize;

use crate::contracts::{Contract, Contracts};
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::items::deals::PYREAL;
use crate::items::{Definition, Stack};
use crate::npcs::{ANY, CLASS, Column, NpcRecord, is_readable, table, table_name};
use crate::stamps::{
    BARTENDER_QUEST, LIFESTONE_QUEST, PATHWARDEN_QUEST, Quest, temporary_limit, temporary_wait,
};

/// The longest pause before one, in seconds. This and the next two are only there so
/// that a mistake in the data can't keep an NPC or the server busy for long.
const MAX_DELAY: i32 = 60;
/// The most that an NPC does in a row.
const MAX_STEPS: usize = 20;
/// The most quests that it asks about, one after the other.
const MAX_TESTS: usize = 5;

/// The longest time that an NPC can take, in seconds.
pub(crate) const MAX_DURATION: f64 = MAX_DELAY as f64 * MAX_STEPS as f64;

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
    /// What the player reads, or the name of the quest that it asks about or stamps.
    pub text: String,
    /// The class of the item that it gives, or 0.
    pub gift: u32,
    /// How much experience it gives, how many of the item, or the number of the
    /// contract, or 0. ACE has that number here too.
    pub amount: u32,
    /// The wait of the quest in `text`. `None` if there's no such quest.
    pub min_delta: Option<u32>,
    /// How often someone can ever do that quest, or 0 if there's no limit.
    pub max_solves: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    /// The NPC says it.
    Tell(String),
    /// The server says it.
    Text(String),
    /// The same, in a window of its own.
    PopUp(String),
    /// Nobody else in the fellowship gets any of it.
    Experience(u32),
    Give(Stack),
    /// The player gets it, unless they have it already.
    Contract(Arc<Contract>),
    /// The player did this quest.
    Stamp(Quest),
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
    pub(crate) test: Option<Box<Test>>,
}

/// It depends on a quest how an NPC goes on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Test {
    pub(crate) quest: Quest,
    /// If the player did it, and can't do it again now.
    pub(crate) done: Reaction,
    /// If they can do it.
    pub(crate) open: Reaction,
}

/// An item that an NPC takes, and what it does then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wanted {
    /// The class of the item. The NPC takes one.
    pub(crate) item: u32,
    pub(crate) reaction: Reaction,
}

/// Everything that an NPC does.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Reactions {
    pub(crate) wants: Vec<Wanted>,
    /// When it's used.
    pub(crate) used: Option<Reaction>,
    /// The sets that are left out.
    pub(crate) unusable: Vec<Key>,
}

/// What a set of emotes is for: its category, item and quest.
pub(crate) type Key = (u32, u32, String);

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

impl EmoteRecord {
    /// The quest that it names, if there's one.
    fn quest(&self) -> Option<Quest> {
        Some(Quest {
            name: self.text.clone(),
            wait: self.min_delta?,
            max_solves: self.max_solves?,
        })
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
        let text = || {
            let fits = self.text.chars().count() <= MAX_MESSAGE_LENGTH;
            let is_text = fits && !self.text.trim().is_empty() && is_readable(&self.text);
            is_text.then(|| self.text.clone())
        };
        let action = match EmoteType::try_from(self.action).ok()? {
            EmoteType::TellEmoteType => Action::Tell(text()?),
            EmoteType::DirectBroadcastEmoteType => Action::Text(text()?),
            EmoteType::PopUpEmoteType => Action::PopUp(text()?),
            EmoteType::AwardNoShareXPEmoteType => Action::Experience(self.amount),
            EmoteType::GiveEmoteType => {
                let definition = (**definitions.get(&self.gift)?).clone();
                Action::Give(Stack::new(definition, self.amount)?)
            }
            EmoteType::AddContractEmoteType => {
                Action::Contract(contracts.get(&self.amount)?.clone())
            }
            EmoteType::StampQuestEmoteType => Action::Stamp(self.quest()?),
            _ => return None,
        };
        Some(Step { delay, action })
    }
}

/// How much an NPC can still do in a row.
#[derive(Clone, Copy)]
struct Room {
    steps: usize,
    tests: usize,
    stamps: usize,
    contracts: usize,
}

struct Sets<'a> {
    sets: BTreeMap<Key, Vec<EmoteRecord>>,
    definitions: &'a HashMap<u32, Arc<Definition>>,
    contracts: &'a Contracts,
    /// The sets that something led to.
    found: BTreeSet<Key>,
}

impl Sets<'_> {
    /// What this set does, with those that it leads to. `None` if the server can't do
    /// all of it: players could get only a part of a reward, or one without a stamp.
    fn reaction(&mut self, key: Key, mut room: Room) -> Option<Reaction> {
        let Some(mut set) = self.sets.get(&key).cloned() else {
            // As in ACE, nothing happens then.
            return Some(Reaction::default());
        };
        self.found.insert(key);
        set.sort_by_key(|emote| emote.step);
        let asks = EmoteType::InqQuestEmoteType as u32;
        let test = set.pop_if(|last| last.action == asks);
        let steps = set
            .iter()
            .map(|emote| emote.step(self.definitions, self.contracts));
        let steps = steps.collect::<Option<Vec<_>>>()?;
        let count = |is_one: fn(&Action) -> bool| {
            let steps = steps.iter();
            steps.filter(|step| is_one(&step.action)).count()
        };
        let stamps = count(|action| matches!(action, Action::Stamp(_)));
        let contracts = count(|action| matches!(action, Action::Contract(_)));
        room.steps = room.steps.checked_sub(steps.len())?;
        // TODO: Only one of each for now, which is all that the store can change at once.
        room.stamps = room.stamps.checked_sub(stamps)?;
        room.contracts = room.contracts.checked_sub(contracts)?;
        let Some(test) = test else {
            return Some(Reaction { steps, test: None });
        };
        room.tests = room.tests.checked_sub(1)?;
        let quest = test.quest().filter(|_| test.delay == 0.0)?;
        let mut follow =
            |category: EmoteCategory| self.reaction((category as u32, 0, quest.name.clone()), room);
        let done = follow(EmoteCategory::QuestSuccessEmoteCategory)?;
        let open = follow(EmoteCategory::QuestFailureEmoteCategory)?;
        let test = Test { quest, done, open };
        Some(Reaction {
            steps,
            test: Some(Box::new(test)),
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
        stamps: 1,
        contracts: 1,
    };
    let mut all = Reactions::default();
    let [given, used] = [
        EmoteCategory::GiveEmoteCategory as u32,
        EmoteCategory::UseEmoteCategory as u32,
    ];
    for key in &keys {
        let (category, item, quest) = key;
        let is_start = quest.is_empty()
            && ((*category == given && definitions.contains_key(item))
                || (*category == used && *item == 0));
        if !is_start {
            continue;
        }
        match sets.reaction(key.clone(), room) {
            Some(reaction) if *category == used => all.used = Some(reaction),
            Some(reaction) => all.wants.push(Wanted {
                item: *item,
                reaction,
            }),
            None => all.unusable.push(key.clone()),
        }
    }
    let lost = keys.into_iter().filter(|key| !sets.found.contains(key));
    all.unusable.extend(lost);
    all
}

/// Which quest a set is about, or empty.
type Set = (EmoteCategory, u32, &'static str);

/// These emotes as a set. Each has the pause before it.
fn set((category, item, quest): Set, emotes: Vec<(f32, EmoteRecord)>) -> Vec<EmoteRecord> {
    let emotes = (1..).zip(emotes);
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

fn server_text(text: &str) -> EmoteRecord {
    with_text(EmoteType::DirectBroadcastEmoteType, text)
}

fn pop_up(text: &str) -> EmoteRecord {
    with_text(EmoteType::PopUpEmoteType, text)
}

fn about_quest(action: EmoteType, quest: &str) -> EmoteRecord {
    EmoteRecord {
        min_delta: temporary_wait(quest),
        max_solves: temporary_limit(quest),
        ..with_text(action, quest)
    }
}

fn ask(quest: &str) -> EmoteRecord {
    about_quest(EmoteType::InqQuestEmoteType, quest)
}

fn stamp(quest: &str) -> EmoteRecord {
    about_quest(EmoteType::StampQuestEmoteType, quest)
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

/// Those of Flinrala, for Brogord's Axe and Letter to Ryndya. The texts, the order,
/// the experience and the pauses are what players got in retail captures.
///
/// TODO: These are temporary, and so are the next ones, until there's data for all
/// NPCs.
pub(crate) fn flinrala() -> Vec<EmoteRecord> {
    let axe = vec![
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
/// said what else is from the captures and from ACE's data.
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
    // TODO: In retail, he only said this after Thorolf had got the player's token, but
    // there are no tokens yet.
    let farewell =
        tell("I wish you the best of luck in the world of Dereth. May the light shine on you.");
    all_of([
        set(USED, vec![(0.0, ask(LIFESTONE_QUEST))]),
        set(open(LIFESTONE_QUEST), welcome),
        set(done(LIFESTONE_QUEST), vec![(0.0, ask(BARTENDER_QUEST))]),
        set(open(BARTENDER_QUEST), see_buckminster),
        set(done(BARTENDER_QUEST), vec![(0.0, ask(PATHWARDEN_QUEST))]),
        set(open(PATHWARDEN_QUEST), vec![(0.0, see_thorolf)]),
        set(done(PATHWARDEN_QUEST), vec![(0.0, farewell)]),
    ])
}

/// Those of Buckminster, whom 17 players heard in the captures.
///
/// TODO: In ACE's data, he also sends those to Alcott who haven't seen him, and says
/// something else once Thorolf has got the player's token.
pub(crate) fn buckminster() -> Vec<EmoteRecord> {
    let coins = EmoteRecord {
        action: EmoteType::GiveEmoteType as u32,
        gift: PYREAL,
        amount: 500,
        ..Default::default()
    };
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
        (0.0, coins),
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
    all_of([
        set(USED, vec![(0.0, ask(BARTENDER_QUEST))]),
        set(open(BARTENDER_QUEST), welcome),
        set(done(BARTENDER_QUEST), again),
    ])
}

/// Those of Pathwarden Thorolf, whom 13 players sent by Buckminster heard in the
/// captures, and 13 others.
///
/// TODO: He also asked for a Pathwarden Token, which players don't have yet, and gave
/// a key to a chest with armor for it. To those who had met him, he only spoke about
/// that. Until there are tokens, he repeats his first line instead.
pub(crate) fn thorolf() -> Vec<EmoteRecord> {
    let sent = || tell("So Buckminster sent you huh?");
    let welcome = vec![
        (0.0, sent()),
        (1.0, reward(12_500)),
        (0.0, stamp(PATHWARDEN_QUEST)),
        (
            0.0,
            pop_up(
                "Don't forget to talk with your fellow adventurers. Simply type /cg before your message in chat to talk with the whole server.",
            ),
        ),
    ];
    let see_buckminster = tell(
        "You may want to visit Buckminster in the tavern at 42.2N 33.7E, he will help you find your way in Dereth.",
    );
    all_of([
        set(USED, vec![(0.0, ask(PATHWARDEN_QUEST))]),
        set(done(PATHWARDEN_QUEST), vec![(0.0, sent())]),
        set(open(PATHWARDEN_QUEST), vec![(0.0, ask(BARTENDER_QUEST))]),
        set(done(BARTENDER_QUEST), welcome),
        set(open(BARTENDER_QUEST), vec![(0.0, see_buckminster)]),
    ])
}

/// The columns of `npc_emotes`, apart from `temporary`. The first five are its key.
const EMOTES: [(&str, Column); 10] = [
    ("npc", CLASS),
    ("category", ANY),
    ("item", ANY),
    ("quest", Column::Text),
    ("step", ANY),
    ("action", ANY),
    ("delay", Column::Real(0, MAX_DELAY)),
    ("text", Column::Text),
    ("gift", ANY),
    ("amount", ANY),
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
            amount,
            ..
        } = emote;
        let [quest, text] = [&emote.quest, &emote.text].map(|text| text.replace('\'', "''"));
        format!("{npc}, {category}, {item}, '{quest}', {step}, {action}, {delay:?}, '{text}', {gift}, {amount}")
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
        EmoteType::InqQuestEmoteType as u32,
        EmoteType::StampQuestEmoteType as u32,
    ];
    let [asks, stamps] = about_quests;
    format!(
        "json((SELECT json_group_array(json(emote)) FROM (SELECT json_object({fields}, 'min_delta', q.min_delta, 'max_solves', q.max_solves) AS emote FROM {emotes} e LEFT JOIN {quests} q ON e.action IN ({asks}, {stamps}) AND q.name = e.text WHERE e.npc = {class} ORDER BY e.category, e.item, e.quest, e.step)))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::known;
    use crate::items::definitions::{by_class, temporary as definitions};

    fn all(emotes: Vec<EmoteRecord>) -> Reactions {
        reactions(emotes, &by_class(definitions().into()), &known())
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
    fn flinrala_wants_two_items_and_takes_two_seconds_for_each() {
        let Reactions {
            wants,
            used,
            unusable,
        } = all(flinrala());
        assert_eq!((used, unusable), (None, vec![]));
        let about = wants
            .iter()
            .map(|wanted| (wanted.item, wanted.reaction.steps.len()));
        assert_eq!(about.collect::<Vec<_>>(), [(5027, 4), (30492, 4)]);
        for Wanted { reaction, .. } in wants {
            let steps = &reaction.steps;
            assert_eq!((duration(steps), experience(steps)), (2.0, 15_000));
        }
    }

    #[test]
    fn all_of_what_newcomers_hear_can_be_used() {
        for emotes in [alcott(), buckminster(), thorolf()] {
            let all = all(emotes);
            assert_eq!((all.wants, all.unusable), (vec![], vec![]));
            assert!(all.used.unwrap().test.is_some());
        }
    }

    #[test]
    fn steps_come_in_the_order_of_their_numbers() {
        assert_eq!(axe(|emotes| emotes.reverse()), axe(|_| {}));
        assert_eq!(used(|emotes| emotes.reverse()), used(|_| {}));
    }

    #[test]
    fn one_emote_that_does_not_work_leaves_out_all_for_the_item() {
        let changes: [fn(&mut Vec<EmoteRecord>); 10] = [
            |emotes| emotes[1].action = EmoteType::TurnToTargetEmoteType as u32,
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
        let lost = (heard, 5027, String::new());
        assert_eq!((all.wants.len(), all.unusable), (1, vec![lost]));
    }

    fn first(emotes: &mut [EmoteRecord], action: EmoteType) -> &mut EmoteRecord {
        let action = action as u32;
        let mut emotes = emotes.iter_mut();
        emotes.find(|emote| emote.action == action).unwrap()
    }

    /// Someone could get a reward again and again, or only a part of it.
    #[test]
    fn one_emote_that_does_not_work_leaves_out_all_that_lead_to_it() {
        // The first emote is what he asks.
        let changes: [fn(&mut Vec<EmoteRecord>); 13] = [
            |emotes| emotes[0].max_solves = None, // No such quest
            |emotes| emotes[0].delay = 1.0,
            |emotes| emotes[0].item = 258,
            |emotes| emotes[0].quest = "Quest".into(),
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
            // It would never end.
            |emotes| {
                let asks = emotes[0].clone();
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
            assert!(!all.unusable.is_empty(), "change {i}");
        }
    }

    #[test]
    fn a_question_without_an_answer_ends_the_talk() {
        let done = EmoteCategory::QuestSuccessEmoteCategory as u32;
        let all = used(|emotes| emotes.retain(|emote| emote.category != done));
        assert_eq!(all.unusable, []);
        assert_eq!(all.used.unwrap().test.unwrap().done, Reaction::default());
    }
}
