//! Basic character sheets, for sites that show them.
//!
//! These are for everyone to see, so they only have what `Sheet` says. Where a character is,
//! what it carries, its allegiance and the name of its account are nobody else's business.

use std::sync::Arc;

use asheron_rs::enums::{Gender, HeritageGroup};
use serde::{Deserialize, Serialize};

use crate::experience::CharacterStats;
use crate::skills::{self, Advancement};
use crate::store::{CharacterRecord, Store, StoreError};
use crate::titles;

/// What someone without enchantments, items and wounds would see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sheet {
    /// The character's ID on its server.
    pub character_id: u32,
    pub name: String,
    pub level: u32,
    pub heritage: String,
    pub gender: String,
    /// The title that it shows, if this server knows what it's called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub attributes: Vec<Value>,
    /// The most that they can be.
    pub vitals: Vec<Value>,
    /// Those that it has trained.
    pub skills: Vec<Skill>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    pub name: String,
    pub value: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub value: u32,
    pub advancement: Advancement,
}

/// A sheet, and whose character that is.
#[derive(Clone, Debug, PartialEq)]
pub struct Owned {
    /// Who the account is linked to.
    pub did: String,
    pub sheet: Sheet,
}

/// How long someone who stays in the world plays between two sheets, in seconds.
const INTERVAL: f64 = 15.0 * 60.0;
/// When the same sheet goes out again, in seconds. Nobody knows here whether the last one
/// arrived, or whether the player allowed it only since then.
const REPEAT: f64 = 4.0 * 60.0 * 60.0;

/// Gets the sheet of each linked character when it leaves the world, and now and then before
/// that. It mustn't block.
pub type Sheets = Arc<dyn Fn(Owned) + Send + Sync>;

/// When a character that stays in the world hands out its next sheet.
#[derive(Default)]
pub(crate) struct Schedule {
    due: Option<f64>,
    last: Option<(f64, Sheet)>,
}

impl Schedule {
    /// Whether it's time. The first call begins to count.
    pub(crate) fn is_due(&mut self, now: f64) -> bool {
        let is_due = self.due.is_some_and(|due| now >= due);
        if is_due || self.due.is_none() {
            self.due = Some(now + INTERVAL);
        }
        is_due
    }

    /// Whether to hand out this sheet: if it isn't the same as the last one, or that was long ago.
    pub(crate) fn is_wanted(&mut self, now: f64, sheet: &Sheet) -> bool {
        let is_wanted =
            !matches!(&self.last, Some((then, last)) if last == sheet && now < then + REPEAT);
        if is_wanted {
            self.last = Some((now, sheet.clone()));
        }
        is_wanted
    }
}

/// In the order of `CharacterStats`.
const ATTRIBUTES: [&str; 6] = [
    "Strength",
    "Endurance",
    "Quickness",
    "Coordination",
    "Focus",
    "Self",
];
const VITALS: [&str; 3] = ["Health", "Stamina", "Mana"];

/// What players call them (ACE's `HeritageGroupExtensions.ToSentence`).
fn heritage(id: u32) -> &'static str {
    match u8::try_from(id).ok().and_then(|id| id.try_into().ok()) {
        Some(HeritageGroup::Aluvian) => "Aluvian",
        Some(HeritageGroup::Gharundim) => "Gharu'ndim",
        Some(HeritageGroup::Sho) => "Sho",
        Some(HeritageGroup::Viamontian) => "Viamontian",
        Some(HeritageGroup::Shadowbound) => "Umbraen",
        Some(HeritageGroup::Gearknight) => "Gearknight",
        Some(HeritageGroup::Tumerok) => "Tumerok",
        Some(HeritageGroup::Lugian) => "Lugian",
        Some(HeritageGroup::Empyrean) => "Empyrean",
        Some(HeritageGroup::Penumbraen) => "Penumbraen",
        Some(HeritageGroup::Undead) => "Undead",
        Some(HeritageGroup::Olthoi | HeritageGroup::OlthoiAcid) => "Olthoi",
        Some(HeritageGroup::Invalid) | None => "Unknown",
    }
}

fn gender(id: u32) -> &'static str {
    match id {
        id if id == Gender::Male as u32 => "Male",
        id if id == Gender::Female as u32 => "Female",
        _ => "Unknown",
    }
}

impl Sheet {
    fn new(character: CharacterRecord, stats: &CharacterStats) -> Self {
        let named = |names: &[&str], value: &dyn Fn(usize) -> u32| {
            let names = names.iter().enumerate();
            let values = names.map(|(index, name)| Value {
                name: (*name).into(),
                value: value(index),
            });
            values.collect()
        };
        let attributes = stats.base_attributes();
        let skills = skills::SKILLS.iter().filter_map(|skill| {
            Some(Skill {
                name: skill.name.into(),
                value: stats.base_skill_level(skill)?,
                advancement: stats.skills.get(skill.id)?.advancement,
            })
        });
        Self {
            character_id: character.id,
            name: character.name,
            level: stats.level,
            heritage: heritage(character.heritage_group).into(),
            gender: gender(character.gender).into(),
            title: titles::name(stats.titles.shown()).map(Into::into),
            attributes: named(&ATTRIBUTES, &|index| attributes[index]),
            vitals: named(&VITALS, &|index| stats.base_max_vital(index)),
            skills: skills.collect(),
        }
    }
}

/// The sheet of a character of `account`. `None` if the account isn't linked, or has no such
/// character.
pub(crate) async fn load(
    store: &dyn Store,
    account: &str,
    id: u32,
) -> Result<Option<Owned>, StoreError> {
    let Some(did) = store.get_did(account).await? else {
        return Ok(None);
    };
    let characters = store.list_characters(account).await?;
    let Some(character) = characters.into_iter().find(|it| it.id == id) else {
        return Ok(None);
    };
    let Some(stats) = store.get_stats(id).await? else {
        return Ok(None);
    };
    let sheet = Sheet::new(character, &stats);
    Ok(Some(Owned { did, sheet }))
}
