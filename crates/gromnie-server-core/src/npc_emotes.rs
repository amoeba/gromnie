//! What NPCs do when something happens to them, such as saying a few lines and
//! giving a reward when a player hands them an item.
//!
//! These are Turbine's "emotes", in the shape that ACE's data has: a category says
//! what sets them off, and then they come one after the other, each after a pause.
//! The table `npc_emotes` in the world database has them, by the class of the NPC.
//!
//! So far, only `Give` sets any off, and NPCs can only do two things: `Tell`, which
//! says a line to the player, and `AwardNoShareXP`, which gives experience to that
//! player alone. The numbers of both are those of asheron-rs.
//!
//! TODO: In retail, NPCs also turned to the player before they said something, and
//! moved while they did. Other emotes gave items, checked or set quest stamps, or
//! spoke to everyone near. Others were set off by using the NPC, by coming near, by
//! killing a monster or by an answer to a question. Flinrala needs none of
//! those, except for turning, and three more lines and a gem when she's used.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use asheron_rs::enums::{EmoteCategory, EmoteType};
use serde::Deserialize;

use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::items::Definition;
use crate::npcs::{ANY, CLASS, Column, NpcRecord, is_readable, table, table_name};

/// The longest pause before one, in seconds. This and the next one are only there so
/// that a mistake in the data can't keep an NPC busy for long.
const MAX_DELAY: i32 = 60;
/// The most that an NPC does in a row.
const MAX_STEPS: usize = 20;

/// The longest time that an NPC can take, in seconds.
pub(crate) const MAX_DURATION: f64 = MAX_DELAY as f64 * MAX_STEPS as f64;

/// An emote as it's stored: a row of `npc_emotes`, without the NPC that has it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct EmoteRecord {
    /// `EmoteCategory`: what sets it off.
    pub category: u32,
    /// The class of the item that it's about.
    pub item: u32,
    /// Its place among those with the same category and item.
    pub step: u32,
    /// `EmoteType`
    pub action: u32,
    /// How many seconds it comes after the one before.
    pub delay: f32,
    /// What the NPC says, or empty.
    pub text: String,
    /// How much experience it gives, or 0.
    pub amount: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Tell(String),
    /// Nobody else in the fellowship gets any of it.
    Experience(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Step {
    /// In seconds, after the step before.
    pub(crate) delay: f64,
    pub(crate) action: Action,
}

/// An item that an NPC takes, and what it does then.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wanted {
    /// The class of the item. The NPC takes one.
    pub(crate) item: u32,
    pub(crate) steps: Vec<Step>,
}

impl Wanted {
    /// How long the NPC takes for all of it.
    pub(crate) fn duration(&self) -> f64 {
        self.steps.iter().map(|step| step.delay).sum()
    }

    pub(crate) fn experience(&self) -> u64 {
        experience(&self.steps)
    }
}

/// How much experience these give.
pub(crate) fn experience<'a>(steps: impl IntoIterator<Item = &'a Step>) -> u64 {
    let given = steps.into_iter().map(|step| match step.action {
        Action::Experience(amount) => u64::from(amount),
        Action::Tell(_) => 0,
    });
    given.sum()
}

impl EmoteRecord {
    /// `None` if the server can't do it, or clients couldn't be told about it.
    fn step(self) -> Option<Step> {
        let delay = f64::from(self.delay);
        if !(0.0..=f64::from(MAX_DELAY)).contains(&delay) {
            return None;
        }
        let action = match EmoteType::try_from(self.action).ok()? {
            EmoteType::TellEmoteType => {
                let fits = self.text.chars().count() <= MAX_MESSAGE_LENGTH;
                let is_text = fits && !self.text.trim().is_empty() && is_readable(&self.text);
                Action::Tell(is_text.then_some(self.text)?)
            }
            EmoteType::AwardNoShareXPEmoteType => Action::Experience(self.amount),
            _ => return None,
        };
        Some(Step { delay, action })
    }
}

/// What an NPC with these emotes wants, and the category and item of those that are
/// left out. One emote that doesn't work leaves out all with the same category
/// and item, or players could give something and get only a part of the reward.
pub(crate) fn wanted(
    emotes: Vec<EmoteRecord>,
    definitions: &HashMap<u32, Arc<Definition>>,
) -> (Vec<Wanted>, Vec<(u32, u32)>) {
    let mut sets: BTreeMap<(u32, u32), Vec<EmoteRecord>> = BTreeMap::new();
    for emote in emotes {
        let set = sets.entry((emote.category, emote.item)).or_default();
        set.push(emote);
    }
    let (mut wanted, mut unusable) = (Vec::new(), Vec::new());
    for ((category, item), mut set) in sets {
        set.sort_by_key(|emote| emote.step);
        let is_possible = category == EmoteCategory::GiveEmoteCategory as u32
            && definitions.contains_key(&item)
            && set.len() <= MAX_STEPS;
        let steps = set.into_iter().map(EmoteRecord::step);
        match steps.collect::<Option<Vec<_>>>() {
            Some(steps) if is_possible => wanted.push(Wanted { item, steps }),
            _ => unusable.push((category, item)),
        }
    }
    (wanted, unusable)
}

/// Those of Flinrala, for Brogord's Axe and Letter to Ryndya. The texts, the order,
/// the experience and the pauses are what players got in retail captures.
///
/// TODO: These are temporary, until there's data for all NPCs.
pub(crate) fn temporary() -> Vec<EmoteRecord> {
    let tell = |delay, text: &str| (delay, EmoteType::TellEmoteType, text.to_string(), 0);
    let reward = || {
        let kind = EmoteType::AwardNoShareXPEmoteType;
        (0.0, kind, String::new(), 15_000)
    };
    let axe = [
        tell(
            0.0,
            "You found one of my father's axes! Oh, thank you so much! You know, he was going to make me an axe of my own, as soon as I was big enough to hold one ...",
        ),
        tell(1.0, "I'm sorry ... I just miss him still ..."),
        tell(
            1.0,
            "No, no, I'm okay ... Allow me to reward you. It's the least I can do, really.",
        ),
        reward(),
    ];
    let letter = [
        tell(
            0.0,
            "What's this? A letter from my father to my mother? ... oh! And he wrote it in the Redoubt, as he was waiting for the end to come. This is ... I cannot speak ... It is so kind of you, to return this to me.  To read his last words ...",
        ),
        tell(
            1.0,
            "No, no, I'll be alright. It just overwhelms me sometimes, how much I miss him. I must reward you for this.",
        ),
        reward(),
        tell(
            1.0,
            "You have been so kind to bring me this remembrance of my father, perhaps you can help my friend Alfrin, just over there by Worcer.",
        ),
    ];
    let mut emotes = Vec::new();
    for (item, steps) in [(5027, axe), (30492, letter)] {
        for (step, (delay, action, text, amount)) in (1..).zip(steps) {
            emotes.push(EmoteRecord {
                category: EmoteCategory::GiveEmoteCategory as u32,
                item,
                step,
                action: action as u32,
                delay,
                text,
                amount,
            });
        }
    }
    emotes
}

/// The columns of `npc_emotes`, apart from `temporary`. The first four are its key.
const EMOTES: [(&str, Column); 8] = [
    ("npc", CLASS),
    ("category", ANY),
    ("item", ANY),
    ("step", ANY),
    ("action", ANY),
    ("delay", Column::Real(0, MAX_DELAY)),
    ("text", Column::Text),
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
            text,
            amount,
        } = emote;
        let text = text.replace('\'', "''");
        format!("{npc}, {category}, {item}, {step}, {action}, {delay:?}, '{text}', {amount}")
    });
    let rows: Vec<String> = rows.collect();
    table(&table_name(prefix, "npc_emotes"), &EMOTES, 4, &rows)
}

/// An expression: a JSON array with the `EmoteRecord`s of the class that `class`
/// is, in the order of their keys.
pub(crate) fn select(prefix: Option<&str>, class: &str) -> String {
    let emotes = table_name(prefix, "npc_emotes");
    let fields = EMOTES[1..]
        .iter()
        .map(|(name, _)| format!("'{name}', {name}"));
    let fields = fields.collect::<Vec<_>>().join(", ");
    format!(
        "json((SELECT json_group_array(json(emote)) FROM (SELECT json_object({fields}) AS emote FROM {emotes} WHERE npc = {class} ORDER BY category, item, step)))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{by_class, temporary as definitions};

    /// What's wanted with Flinrala's emotes for the axe, changed like this.
    fn axe(change: impl FnOnce(&mut Vec<EmoteRecord>)) -> (Vec<Wanted>, Vec<(u32, u32)>) {
        let mut emotes = temporary();
        emotes.retain(|emote| emote.item == 5027);
        change(&mut emotes);
        wanted(emotes, &by_class(definitions().into()))
    }

    #[test]
    fn flinrala_wants_two_items_and_takes_two_seconds_for_each() {
        let (wanted, unusable) = wanted(temporary(), &by_class(definitions().into()));
        assert_eq!(unusable, []);
        let about = wanted
            .iter()
            .map(|wanted| (wanted.item, wanted.steps.len()));
        assert_eq!(about.collect::<Vec<_>>(), [(5027, 4), (30492, 4)]);
        for wanted in wanted {
            assert_eq!((wanted.duration(), wanted.experience()), (2.0, 15_000));
        }
    }

    #[test]
    fn steps_come_in_the_order_of_their_numbers() {
        assert_eq!(axe(|emotes| emotes.reverse()), axe(|_| {}));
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
            let (wanted, unusable) = axe(change);
            assert_eq!((wanted.len(), unusable.len()), (0, 1), "change {i}");
        }
        let used = EmoteCategory::UseEmoteCategory as u32;
        let (wanted, unusable) = axe(|emotes| emotes[1].category = used);
        assert_eq!((wanted.len(), unusable), (1, vec![(used, 5027)]));
    }
}
