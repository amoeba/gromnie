//! Characters that the server runs: who they are, and where they stand.
//!
//! They're in the world database, as two tables: `npc_definitions` says what an
//! NPC is like, and `npc_placements` where there is one. The server reads them
//! once, so changes need a restart. `npc_looks` has more about how they look.
//!
//! TODO: They only stand in one place, turn to players, make gestures, say a few lines, give rewards
//! and take items that they want (see `npc_emotes`), and show what they sell (see `vendors`). What an NPC does
//! besides that can become more columns, or tables with its `class`.

use std::f32::consts::FRAC_1_SQRT_2;

use asheron_rs::enums::SummoningMastery;
use serde::Deserialize;

use crate::appearance::{CharacterSetup, body_for};
use crate::fellowship::MAX_MESSAGE_LENGTH;
use crate::movement::Position;
use crate::npc_emotes::{self, EmoteRecord, Reaction, Wanted, Welcome};
use crate::npc_looks::{self, LooksRecord};
use crate::protocol;
use crate::vendors::{self, Shop, ShopRecord};

/// The IDs that NPCs can have: ACE's range for what's part of the world
/// (`ObjectGuid.cs`, `StaticObjectMin` and `StaticObjectMax`). Players and items
/// have others. Retail did the same, with the landblock in the middle: 0x7AABB000
/// is the first in landblock AABB. The IDs from 0x7F000000 aren't for NPCs, but
/// for what vendors sell, which needs IDs that no item has.
pub const FIRST_NPC_ID: u32 = 0x7000_0000;
pub const LAST_NPC_ID: u32 = 0x7EFF_FFFF;

/// The client can't get a higher class than this.
pub(crate) const MAX_CLASS: u32 = 0x7FFF_FFFF;
/// The longest name and template in bytes. It's twice as long as names of
/// characters can be.
pub(crate) const MAX_NAME_LENGTH: usize = 64;

/// An NPC as it's stored: a row of `npc_placements` with its definition.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NpcRecord {
    /// The object's ID, which clients name it by.
    pub id: u32,
    /// Which definition it has. Those of retail, the weenie class IDs, are below
    /// a million.
    pub class: u32,
    pub name: String,
    /// What it is, such as "Tailor". The client shows it when a player examines
    /// the NPC.
    pub template: String,
    /// `HeritageGroup`. The body depends on this and the gender.
    pub heritage: u32,
    /// `Gender`
    pub gender: u32,
    pub level: u32,
    pub health: u32,
    /// What it says to a player who uses it, unless `emotes` has more for that.
    pub greeting: String,
    /// The landblock in the upper half, and the cell in the lower one.
    pub cell: u32,
    /// In meters from the landblock's southwest corner.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Which way it faces, as the W and Z of a quaternion. The others are 0.
    pub qw: f32,
    pub qz: f32,
    /// What's different from the body of its heritage and gender.
    pub looks: LooksRecord,
    /// If it's a vendor.
    pub shop: Option<ShopRecord>,
    /// What it does when someone uses it or gives it something. Vendors can only have
    /// gestures and the chance of their greeting: using one shows what it sells, and the client sells what a player drops
    /// on one.
    pub emotes: Vec<EmoteRecord>,
}

/// An NPC that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Npc {
    pub(crate) id: u32,
    pub(crate) class: u32,
    pub(crate) name: String,
    pub(crate) template: String,
    pub(crate) setup: CharacterSetup,
    /// Whether `setup` has its heritage and gender from the record, which has none for some.
    pub(crate) has_heritage: bool,
    pub(crate) level: u32,
    pub(crate) health: u32,
    pub(crate) greeting: String,
    pub(crate) position: Position,
    pub(crate) looks: LooksRecord,
    pub(crate) shop: Option<Shop>,
    pub(crate) wants: Vec<Wanted>,
    /// What it only looks at when a player gives it.
    pub(crate) examines: Vec<Wanted>,
    /// What it does when it's used, instead of saying its greeting.
    pub(crate) used: Option<Reaction>,
    /// If it's a vendor, what else it does when it's used.
    pub(crate) welcome: Welcome,
}

impl Npc {
    /// How far it reaches from its center, in meters, or `None` if that isn't known.
    pub(crate) fn width(&self) -> Option<f64> {
        match &self.looks.body {
            None => Some(body_for(self.setup.heritage_group, self.setup.gender).width()),
            Some(body) => npc_looks::setup_width(body.setup).map(|it| it * f64::from(body.scale)),
        }
    }
}

impl NpcRecord {
    /// `None` if clients couldn't be told about it. This leaves out its shop and
    /// emotes, which need more to be read.
    pub(crate) fn npc(self) -> Option<Npc> {
        let origin = [self.x, self.y, self.z];
        let position = Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?;
        let fits = (FIRST_NPC_ID..=LAST_NPC_ID).contains(&self.id)
            && self.class <= MAX_CLASS
            && (1..=MAX_NAME_LENGTH).contains(&self.name.len())
            && self.template.len() <= MAX_NAME_LENGTH
            && self.greeting.chars().count() <= MAX_MESSAGE_LENGTH
            && self.looks.fits()
            && [&self.name, &self.template, &self.greeting]
                .into_iter()
                .all(|text| is_readable(text));
        fits.then(|| Npc {
            id: self.id,
            class: self.class,
            name: self.name,
            template: self.template,
            setup: CharacterSetup::from_raw(self.heritage, self.gender),
            has_heritage: self.heritage != 0,
            level: self.level,
            health: self.health,
            greeting: self.greeting,
            position,
            looks: self.looks,
            shop: None,
            wants: Vec::new(),
            examines: Vec::new(),
            used: None,
            welcome: Welcome::default(),
        })
    }
}

/// Whether clients can show this in one line.
pub(crate) fn is_readable(text: &str) -> bool {
    protocol::is_encodable(text) && !text.contains(char::is_control)
}

/// TODO: These are temporary, until there's data for all NPCs. The first is made up,
/// and stands a few steps from where new characters arrive in Holtburg, facing
/// that. The ground there is flat, 94 m high. The others are retail's: what they are
/// like and where they stand is from retail captures. Flinrala and Buckminster are in
/// the inn. Retail's also wore clothes. The three after her turned to every player there, so
/// where they look before that is from ACE's data. The Royal Guard stands east of the town. His
/// level and health are ACE's.
///
/// The next three are in a building south of Holtburg. All about them is from the captures,
/// where each appeared 1,400 times. The two after them stand outside, next to that building. All
/// about them is from the captures too, where each appeared 107 times. Which way they looked
/// differed between servers, so this is how they stood on some of them. Retail's said one of
/// several lines, and these always say the same one.
///
/// So are the nine after those, who sell spells of levels II, III and IV: three on the ground floor
/// or outside, and six upstairs. All about them is from the captures, where they appeared 107 to
/// 1,401 times and were examined 264 times, apart from their classes, which are those of ACE World
/// at the same places. Three didn't always look the same way, and have the most common one.
///
/// The Scrivener of Void Magic stands on the ground floor, and has levels I to IV in retail. All
/// about them is from the captures, where they appeared 1,401 times and were examined 31 times,
/// apart from their class, which is that of ACE World. They looked this way 877 times, and two
/// others the rest.
///
/// Aun Akuarea is far away, at 2.6S, 19.9E, where he was in the captures from five servers. His
/// level, his health and what he's called are ACE's. He's neither of a heritage nor of a gender
/// there.
///
/// Jeeves is in Hotel Swank, and everything about him is from ACE World, as no capture shows him. The
/// client's data has another number for his room, see `fixtures`.
///
/// Ianto is in a building in Holtburg. All about him is from the captures, where he appeared 1,169 times,
/// apart from his class, which is that of ACE World. He stood facing this way 488 times, and three others
/// the rest.
///
/// Asenala is in Archmage Cindrue's building. All about her is from the captures, where she appeared
/// 1,349 times, apart from her class, which is that of ACE World, and what `looks` has instead of a
/// heritage and a gender. She stood facing this way 831 times, and had turned to a player the others.
///
/// The last three are the statues in Arwic, about 6 km southeast of Holtburg. All about them is from
/// the captures, where about 1,460 messages described each, always the same way. Only their classes
/// and IDs are ACE World's.
pub fn temporary() -> [NpcRecord; 34] {
    let greeter = NpcRecord {
        id: 0x7EDE_E000,
        class: 1_000_001,
        name: "Orla the Greeter".into(),
        template: "Greeter".into(),
        heritage: 1, // Aluvian
        gender: 2,
        level: 10,
        health: 100,
        greeting: "Welcome, traveler! There isn't much here yet, but you're in good company."
            .into(),
        cell: 0xA9B4_0019,
        x: 86.5,
        y: 10.6,
        z: 94.005,
        qw: 0.305167,
        qz: 0.952299,
        looks: LooksRecord::default(),
        shop: Some(vendors::temporary()),
        emotes: vec![],
    };
    let flinrala = NpcRecord {
        id: 0x7EDE_E001,
        class: 5033,
        name: "Flinrala Ryndmad".into(),
        template: "Society Agent".into(),
        heritage: 1, // Aluvian
        gender: 2,
        level: 5,
        health: 110,
        greeting: String::new(),
        cell: 0xA9B4_0169,
        x: 103.072,
        y: 45.6977,
        z: 94.005,
        qw: 0.196955,
        qz: -0.980413,
        looks: LooksRecord::default(),
        shop: None,
        emotes: npc_emotes::flinrala(),
    };
    let alcott = NpcRecord {
        id: 0x7EDE_E002,
        class: 44895,
        name: "Alcott".into(),
        template: "Lifestone Greeter".into(),
        heritage: 1, // Aluvian
        gender: 1,
        level: 5,
        health: 45,
        greeting: String::new(),
        cell: 0xA9B4_0019,
        x: 83.3001,
        y: 14.0365,
        z: 94.005,
        qw: 0.861654,
        qz: -0.507496,
        looks: LooksRecord::default(),
        shop: None,
        emotes: npc_emotes::alcott(),
    };
    let buckminster = NpcRecord {
        id: 0x7EDE_E003,
        class: 44891,
        name: "Buckminster".into(),
        template: "Bartender Greeter".into(),
        cell: 0xA9B4_0163,
        x: 104.414,
        y: 35.1944,
        qw: 0.999624,
        qz: -0.027431,
        emotes: npc_emotes::buckminster(),
        ..alcott.clone()
    };
    let thorolf = NpcRecord {
        id: 0x7EDE_E004,
        class: 33596,
        name: "Pathwarden Thorolf".into(),
        template: "Pathwarden Greeter".into(),
        cell: 0xA9B4_0022,
        x: 97.0,
        y: 27.0,
        qw: 0.168471,
        qz: -0.985707,
        emotes: npc_emotes::thorolf(),
        ..alcott.clone()
    };
    let royal_guard = NpcRecord {
        id: 0x7EDE_E005,
        class: 33805,
        name: "Royal Guard".into(),
        template: "Guard".into(),
        level: 15,
        health: 20,
        cell: 0xAAB3_000C,
        x: 25.9395,
        y: 93.6577,
        z: 116.005,
        qw: 0.924758,
        qz: 0.380555,
        emotes: npc_emotes::royal_guard(),
        ..alcott.clone()
    };
    let aun_akuarea = NpcRecord {
        id: 0x7EDE_E006,
        class: 27266,
        name: "Aun Akuarea".into(),
        template: "Mud Golem Hunter".into(),
        heritage: 0,
        gender: 0,
        level: 11,
        health: 70,
        greeting: String::new(),
        cell: 0x987C_0012,
        x: 63.8769,
        y: 28.2551,
        z: 0.0045,
        qw: 0.764511,
        qz: 0.64461,
        looks: npc_looks::aun_akuarea(),
        shop: None,
        emotes: npc_emotes::aun_akuarea(),
    };
    // Where the next two stand, their levels and their looks are from the captures. Their health is
    // ACE World's.
    let rylanan = NpcRecord {
        id: 0x7EDE_E007,
        class: 14413,
        name: "Sir Rylanan".into(),
        template: "Senior Guard".into(),
        level: 45,
        health: 195,
        cell: 0xAAB3_0100,
        x: 34.9576,
        y: 87.9917,
        z: 116.005,
        qw: -0.499852,
        qz: -0.866111,
        looks: npc_looks::rylanan(),
        emotes: npc_emotes::rylanan(),
        ..alcott.clone()
    };
    let bandit = NpcRecord {
        id: 0x7EDE_E008,
        class: 14410,
        name: "Reformed Bandit".into(),
        template: "Guard".into(),
        cell: 0xA4B4_0018,
        x: 70.7892,
        y: 188.356,
        z: 96.005,
        qw: 0.9897,
        qz: 0.1433,
        looks: npc_looks::reformed_bandit(),
        emotes: npc_emotes::reformed_bandit(),
        ..rylanan.clone()
    };
    // His ID, what players see when they examine him, where he stands and what he looks
    // like are from the captures, and his health is ACE World's.
    let monty = NpcRecord {
        id: 0x7A9B_2012,
        class: 9492,
        name: "Monty the Munificent".into(),
        template: "Gambler Boss".into(),
        level: 20,
        health: 55,
        cell: 0xA9B2_0113,
        x: 86.2,
        y: 93.4444,
        z: 94.005,
        qw: -0.721,
        qz: -0.693,
        looks: npc_looks::monty(),
        emotes: npc_emotes::monty(),
        ..bandit.clone()
    };
    let item_and_war = NpcRecord {
        id: 0x7A9B_3008,
        class: 20215,
        name: "Apprentice Scrivener of Item and War Magic".into(),
        template: "Master Archmage".into(),
        heritage: 2, // Gharu'ndim
        gender: 1,
        level: 14,
        health: 150,
        greeting: "Isn't it wonderful what Asheron and the Arcanum were able to accomplish for us?"
            .into(),
        cell: 0xA9B3_0101,
        x: 183.749,
        y: 79.9449,
        z: 116.005,
        qw: 0.930324,
        qz: 0.36674,
        looks: npc_looks::item_and_war(),
        shop: Some(vendors::scrivener(&vendors::ITEM_AND_WAR)),
        emotes: npc_emotes::vendor(),
    };
    let life = NpcRecord {
        id: 0x7A9B_3009,
        class: 20217,
        name: "Apprentice Scrivener of Life Magic".into(),
        cell: 0xA9B3_0102,
        x: 184.705,
        y: 85.6623,
        qw: 0.640611,
        qz: 0.767865,
        looks: npc_looks::life(),
        shop: Some(vendors::scrivener(&vendors::LIFE)),
        ..item_and_war.clone()
    };
    let creature = NpcRecord {
        id: 0x7A9B_300A,
        class: 20205,
        name: "Apprentice Scrivener of Creature Magic".into(),
        gender: 2,
        cell: 0xA9B3_0103,
        x: 178.117,
        y: 85.9785,
        qw: 0.34272,
        qz: -0.939438,
        looks: npc_looks::creature(),
        shop: Some(vendors::scrivener(&vendors::CREATURE)),
        ..item_and_war.clone()
    };
    let journeyman_of_item = NpcRecord {
        id: 0x7A9B_301A,
        class: 20213,
        name: "Journeyman Scrivener of Item Magic".into(),
        heritage: 3, // Sho
        gender: 2,
        cell: 0xA9B3_003C,
        x: 183.232,
        y: 76.6786,
        qw: 0.646702,
        qz: -0.762742,
        looks: npc_looks::journeyman_of_item(),
        shop: Some(vendors::scrivener(&vendors::ITEM)),
        ..item_and_war.clone()
    };
    let scrivener_of_item = NpcRecord {
        id: 0x7A9B_301B,
        class: 20214,
        name: "Scrivener of Item Magic".into(),
        gender: 1,
        x: 187.288,
        y: 86.7918,
        qw: 0.67627,
        qz: -0.736654,
        looks: npc_looks::scrivener_of_item(),
        shop: Some(vendors::scrivener(&vendors::ITEM_IV)),
        ..journeyman_of_item.clone()
    };
    let apprentice_of_item_and_war = NpcRecord {
        id: 0x7A9B_300D,
        class: 20216,
        name: "Apprentice Scrivener of Item and War Magic".into(),
        heritage: 1, // Aluvian
        gender: 2,
        cell: 0xA9B3_003C,
        x: 184.004,
        y: 79.7872,
        z: 119.005,
        qw: -0.861887,
        qz: -0.507101,
        looks: npc_looks::apprentice_of_item_and_war(),
        shop: Some(vendors::scrivener(&[
            15269, // Foci of Artifice
            15271, // Foci of Strife
            2782,  // Aura of Blood Drinker Self II
            5998,  // Scroll of Flame Bolt II
        ])),
        ..item_and_war.clone()
    };
    let apprentice_of_life = NpcRecord {
        id: 0x7A9B_300C,
        class: 20218,
        name: "Apprentice Scrivener of Life Magic".into(),
        heritage: 3, // Sho
        gender: 2,
        cell: 0xA9B3_0107,
        x: 176.794,
        y: 82.1942,
        z: 119.005,
        qw: 0.514346,
        qz: -0.857583,
        looks: npc_looks::apprentice_of_life(),
        shop: Some(vendors::scrivener(&[
            15270, // Foci of Verdancy
            2702,  // Scroll of Imperil Other II
        ])),
        ..item_and_war.clone()
    };
    let apprentice_of_creature = NpcRecord {
        id: 0x7A9B_300B,
        class: 20206,
        name: "Apprentice Scrivener of Creature Magic".into(),
        heritage: 3, // Sho
        gender: 1,
        cell: 0xA9B3_0108,
        x: 184.705,
        y: 85.1611,
        z: 119.005,
        qw: -0.844368,
        qz: -0.535764,
        looks: npc_looks::apprentice_of_creature(),
        shop: Some(vendors::scrivener(&[
            15268, // Foci of Enchantment
            1782,  // Scroll of Focus Self II
        ])),
        ..item_and_war.clone()
    };
    let journeyman_of_war = NpcRecord {
        id: 0x7A9B_3019,
        class: 20225,
        name: "Journeyman Scrivener of War Magic".into(),
        heritage: 2, // Gharu'ndim
        gender: 1,
        cell: 0xA9B3_0103,
        x: 175.884,
        y: 81.6084,
        z: 116.005,
        qw: 0.681133,
        qz: -0.732159,
        looks: npc_looks::journeyman_of_war(),
        shop: Some(vendors::scrivener(&[
            15271, // Foci of Strife
            5492,  // Scroll of Flame Blast III
            5999,  // Scroll of Flame Bolt III
            2135,  // Scroll of Flame Volley III
        ])),
        ..item_and_war.clone()
    };
    let journeyman_of_life = NpcRecord {
        id: 0x7A9B_3014,
        class: 20221,
        name: "Journeyman Scrivener of Life Magic".into(),
        heritage: 2, // Gharu'ndim
        gender: 2,
        cell: 0xA9B3_0107,
        x: 177.083,
        y: 80.4695,
        z: 119.005,
        qw: 0.910962,
        qz: -0.412491,
        looks: npc_looks::journeyman_of_life(),
        shop: Some(vendors::scrivener(&[
            15270, // Foci of Verdancy
            2703,  // Scroll of Imperil Other III
        ])),
        ..item_and_war.clone()
    };
    let journeyman_of_creature = NpcRecord {
        id: 0x7A9B_3016,
        class: 20209,
        name: "Journeyman Scrivener of Creature Magic".into(),
        heritage: 2, // Gharu'ndim
        gender: 2,
        cell: 0xA9B3_0108,
        x: 184.464,
        y: 86.8825,
        z: 119.005,
        qw: -0.561384,
        qz: -0.827556,
        looks: npc_looks::journeyman_of_creature(),
        shop: Some(vendors::scrivener(&[
            15268, // Foci of Enchantment
            1783,  // Scroll of Focus Self III
        ])),
        ..item_and_war.clone()
    };
    let scrivener_of_war = NpcRecord {
        id: 0x7A9B_3018,
        class: 20226,
        name: "Scrivener of War Magic".into(),
        heritage: 1, // Aluvian
        gender: 2,
        cell: 0xA9B3_0100,
        x: 182.336,
        y: 87.0061,
        z: 116.005,
        qw: -0.001401,
        qz: -0.999999,
        looks: npc_looks::scrivener_of_war(),
        shop: Some(vendors::scrivener(&[
            15271, // Foci of Strife
            6000,  // Scroll of Flame Bolt IV
        ])),
        ..item_and_war.clone()
    };
    let scrivener_of_life = NpcRecord {
        id: 0x7A9B_3015,
        class: 20222,
        name: "Scrivener of Life Magic".into(),
        heritage: 1, // Aluvian
        gender: 1,
        cell: 0xA9B3_0107,
        x: 178.599,
        y: 79.0302,
        z: 119.005,
        qw: 0.988955,
        qz: -0.148218,
        looks: npc_looks::scrivener_of_life(),
        shop: Some(vendors::scrivener(&[
            15270, // Foci of Verdancy
            2704,  // Scroll of Imperil Other IV
        ])),
        ..item_and_war.clone()
    };
    let scrivener_of_creature = NpcRecord {
        id: 0x7A9B_3017,
        class: 20210,
        name: "Scrivener of Creature Magic".into(),
        heritage: 2, // Gharu'ndim
        gender: 2,
        cell: 0xA9B3_0108,
        x: 182.096,
        y: 88.1446,
        z: 119.005,
        qw: -0.287065,
        qz: -0.957911,
        looks: npc_looks::scrivener_of_creature(),
        shop: Some(vendors::scrivener(&[
            15268, // Foci of Enchantment
            2679,  // Scroll of Focus Self IV
        ])),
        ..item_and_war.clone()
    };
    let scrivener_of_void = NpcRecord {
        id: 0x7A9B_3013,
        class: 43354,
        name: "Scrivener of Void Magic".into(),
        heritage: 5, // Umbraen
        gender: 1,
        cell: 0xA9B3_0103,
        x: 177.444,
        y: 79.747,
        z: 116.005,
        qw: 0.9974,
        qz: -0.0722,
        looks: npc_looks::scrivener_of_void(),
        shop: Some(vendors::scrivener(&vendors::VOID)),
        emotes: vec![],
        ..item_and_war.clone()
    };
    let novedion = NpcRecord {
        id: 0x7A9B_404E,
        class: 9423,
        name: "Novedion the Gem Seller".into(),
        template: "Gem Seller".into(),
        heritage: 0,
        gender: 0,
        level: 42,
        health: 195,
        greeting: "Greetings.  I and my two brothers have been sent to some of the Isparian Arrival points to offer our fine wares.  While many Isparians have only dealt with our less refined cousins, the Tukal smiths are masters of many arts.  These particular gems have been crafted by some of our finest master gem crafters and imbued with helpful magics which I am sure will be useful to the Isparian adventurer.   I also am selling Benevolent Calm, a necessary ingredient to fashion the Staff of Clarity.".into(),
        cell: 0xA9B4_002A,
        x: 124.794,
        y: 31.5153,
        z: 94.01,
        qw: -0.090662,
        qz: -0.995882,
        looks: npc_looks::novedion(),
        shop: Some(vendors::gem_seller()),
        emotes: vec![],
    };
    // All about her is from the captures, where she was examined 55 times. Which way she looked
    // differed between servers. This is how she stood on Thistledown.
    let cindrue = NpcRecord {
        id: 0x7A9B_4033,
        class: 2304,
        name: "Archmage Cindrue".into(),
        template: "Archmage".into(),
        heritage: 1, // Aluvian
        gender: 2,
        level: 7,
        health: 80,
        greeting: "Welcome! What's your pleasure today?".into(),
        cell: 0xA9B4_011B,
        x: 152.347,
        y: 132.546,
        z: 69.005,
        qw: 0.772344,
        qz: -0.635204,
        looks: npc_looks::cindrue(),
        shop: Some(vendors::archmage()),
        emotes: npc_emotes::vendor(),
    };
    // The same goes for him, who was examined 432 times.
    let renald = NpcRecord {
        id: 0x7A9B_4021,
        class: 718,
        name: "Shopkeeper Renald the Elder".into(),
        template: "Shopkeeper".into(),
        heritage: 1, // Aluvian
        gender: 1,
        level: 5,
        health: 75,
        greeting: "Welcome! What's your pleasure today?".into(),
        cell: 0xA9B4_0141,
        x: 139.234,
        y: 18.3293,
        z: 94.005,
        qw: 0.999789,
        qz: -0.020518,
        looks: npc_looks::renald(),
        shop: Some(vendors::shopkeeper()),
        emotes: npc_emotes::vendor(),
    };
    let jeeves = NpcRecord {
        id: 0x7018_A0B5,
        class: 6826,
        name: "Jeeves".into(),
        template: "Humble Servant".into(),
        heritage: 1, // Aluvian
        gender: 1,
        level: 51,
        health: 220,
        greeting: "What can I help you with today, sir?".into(),
        cell: 0x018A_0249,
        x: 96.2573,
        y: -80.5483,
        z: 0.005,
        qw: FRAC_1_SQRT_2,
        qz: -FRAC_1_SQRT_2,
        looks: npc_looks::jeeves(),
        shop: Some(vendors::jeeves()),
        emotes: npc_emotes::jeeves(),
    };
    let ianto = NpcRecord {
        id: 0x7A9B_407D,
        class: 42428,
        name: "Ianto".into(),
        template: "Master Tailor".into(),
        heritage: 1, // Aluvian
        gender: 1,
        level: 270,
        health: 495,
        greeting: "Welcome. We master tailors have arrived to cure all your fashion ills.".into(),
        cell: 0xA9B4_012A,
        x: 60.0283,
        y: 137.915,
        z: 66.005,
        qw: -0.528909,
        qz: -0.848678,
        looks: npc_looks::ianto(),
        shop: Some(vendors::ianto()),
        emotes: vec![],
    };
    let asenala = NpcRecord {
        id: 0x7A9B_4086,
        class: 49518,
        name: "Asenala".into(),
        template: "Geomancer".into(),
        // Neither was in the captures, see `looks` for her body.
        heritage: 0,
        gender: 0,
        level: 7,
        health: 80,
        greeting: "Wish to learn the ways of the geomancer do you?".into(),
        cell: 0xA9B4_011B,
        x: 155.743,
        y: 129.897,
        z: 69.00575,
        qw: -0.99664,
        qz: -0.08186,
        looks: npc_looks::asenala(),
        shop: Some(vendors::asenala()),
        emotes: npc_emotes::vendor(),
    };
    let naturalist = NpcRecord {
        id: 0x7C6A_9057,
        class: 49514,
        name: "Naturalist".into(),
        template: String::new(),
        heritage: 0,
        gender: 0,
        level: 0,
        health: 0,
        greeting: String::new(),
        cell: 0xC6A9_0019,
        x: 77.1954,
        y: 22.9199,
        z: 43.0315,
        qw: 1.0,
        qz: 0.0,
        looks: npc_looks::naturalist(),
        shop: None,
        emotes: npc_emotes::statue(SummoningMastery::Naturalist),
    };
    let necromancer = NpcRecord {
        id: 0x7C6A_9056,
        class: 49515,
        name: "Necromancer".into(),
        x: 82.3692,
        y: 22.9877,
        z: 43.027,
        qw: 0.999984,
        qz: -0.0057,
        looks: npc_looks::necromancer(),
        emotes: npc_emotes::statue(SummoningMastery::Necromancer),
        ..naturalist.clone()
    };
    let primalist = NpcRecord {
        id: 0x7C6A_9052,
        class: 49516,
        name: "Primalist".into(),
        x: 79.7583,
        y: 22.9318,
        z: 43.0405,
        qw: -FRAC_1_SQRT_2,
        qz: -FRAC_1_SQRT_2,
        looks: npc_looks::primalist(),
        emotes: npc_emotes::statue(SummoningMastery::Primalist),
        ..naturalist.clone()
    };
    [
        greeter,
        flinrala,
        alcott,
        buckminster,
        thorolf,
        royal_guard,
        aun_akuarea,
        item_and_war,
        life,
        creature,
        journeyman_of_item,
        scrivener_of_item,
        apprentice_of_item_and_war,
        apprentice_of_life,
        apprentice_of_creature,
        journeyman_of_war,
        journeyman_of_life,
        journeyman_of_creature,
        scrivener_of_war,
        scrivener_of_life,
        scrivener_of_creature,
        scrivener_of_void,
        novedion,
        cindrue,
        renald,
        jeeves,
        rylanan,
        bandit,
        monty,
        ianto,
        asenala,
        naturalist,
        necromancer,
        primalist,
    ]
}

#[derive(Clone, Copy)]
pub(crate) enum Column {
    /// From the first to the last.
    Number(u32, u32),
    Text,
    /// Text that can't be empty.
    Name,
    /// From the first to the last.
    Real(i32, i32),
}

impl Column {
    /// The checks keep out what `NpcRecord` couldn't have.
    fn check(self, name: &str) -> (&'static str, String) {
        match self {
            Self::Number(first, last) => (
                "INTEGER",
                format!("typeof({name}) = 'integer' AND {name} BETWEEN {first} AND {last}"),
            ),
            Self::Text => ("TEXT", format!("typeof({name}) = 'text'")),
            Self::Name => ("TEXT", format!("typeof({name}) = 'text' AND {name} <> ''")),
            Self::Real(first, last) => (
                "REAL",
                format!("typeof({name}) = 'real' AND {name} BETWEEN {first} AND {last}"),
            ),
        }
    }
}

pub(crate) const ANY: Column = Column::Number(0, u32::MAX);
pub(crate) const CLASS: Column = Column::Number(0, MAX_CLASS);
pub(crate) const LENGTH: Column = Column::Real(-10_000, 10_000);

/// The columns of both tables, apart from `temporary`. The first is the key.
/// Monsters are placed in the same way.
const DEFINITIONS: [(&str, Column); 8] = [
    ("class", CLASS),
    ("name", Column::Name),
    ("template", Column::Text),
    ("heritage", ANY),
    ("gender", ANY),
    ("level", ANY),
    ("health", ANY),
    ("greeting", Column::Text),
];
pub(crate) const PLACEMENTS: [(&str, Column); 8] = [
    ("id", Column::Number(FIRST_NPC_ID, LAST_NPC_ID)),
    ("class", CLASS),
    ("cell", ANY),
    ("x", LENGTH),
    ("y", LENGTH),
    ("z", LENGTH),
    ("qw", LENGTH),
    ("qz", LENGTH),
];

pub(crate) fn table_name(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or(name.into(), |prefix| format!("{prefix}.{name}"))
}

/// Create a table and put its temporary rows in. The first `keys` columns are
/// its key. This also corrects those that
/// are there already, but leaves alone any with `temporary` = 0, which is what
/// new rows have. Running it again writes nothing.
pub(crate) fn table(
    name: &str,
    columns: &[(&str, Column)],
    keys: usize,
    rows: &[String],
) -> String {
    let join = |parts: Vec<String>| parts.join(", ");
    let list = |prefix: &str| {
        let names = columns.iter().map(|(name, _)| format!("{prefix}{name}"));
        join(names.collect())
    };
    let definitions = columns.iter().map(|(name, column)| {
        let (kind, check) = column.check(name);
        format!("{name} {kind} NOT NULL CHECK ({check})")
    });
    let definitions = join(definitions.collect());
    let changes = columns
        .iter()
        .map(|(name, _)| format!("{name} = excluded.{name}"));
    let changes = join(changes.collect());
    let rows = join(rows.iter().map(|row| format!("({row}, 1)")).collect());
    let (names, new) = (list(""), list("excluded."));
    let key = columns[..keys].iter().map(|(name, _)| name.to_string());
    let key = join(key.collect());
    format!(
        "CREATE TABLE IF NOT EXISTS {name} ({definitions}, temporary INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0, 1)), PRIMARY KEY ({key})); INSERT INTO {name} ({names}, temporary) VALUES {rows} ON CONFLICT ({key}) DO UPDATE SET {changes} WHERE temporary = 1 AND ({names}) IS NOT ({new});"
    )
}

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let npcs = temporary();
    let definitions = npcs.each_ref().map(|npc| {
        let [name, template, greeting] = [&npc.name, &npc.template, &npc.greeting].map(|t| text(t));
        format!(
            "{}, {name}, {template}, {}, {}, {}, {}, {greeting}",
            npc.class, npc.heritage, npc.gender, npc.level, npc.health
        )
    });
    let placements = npcs.each_ref().map(|npc| {
        let place = [npc.x, npc.y, npc.z, npc.qw, npc.qz].map(|number| format!("{number:?}"));
        format!(
            "{}, {}, {}, {}",
            npc.id,
            npc.class,
            npc.cell,
            place.join(", ")
        )
    });
    let [definitions, placements] = [
        table(
            &table_name(prefix, "npc_definitions"),
            &DEFINITIONS,
            1,
            &definitions,
        ),
        table(
            &table_name(prefix, "npc_placements"),
            &PLACEMENTS,
            1,
            &placements,
        ),
    ];
    let vendors = vendors::schema(prefix, &npcs);
    let emotes = npc_emotes::schema(prefix, &npcs);
    let looks = npc_looks::schema(prefix, &npcs);
    format!("{definitions} {placements} {vendors} {emotes} {looks}")
}

/// Selects `npc`: an `NpcRecord` as JSON. Leaves out placements of a class that
/// has no definition.
pub fn list(prefix: Option<&str>) -> String {
    let [definitions, placements] =
        ["npc_definitions", "npc_placements"].map(|name| table_name(prefix, name));
    let of_placement = PLACEMENTS.iter().map(|(name, _)| ("p", *name));
    let of_definition = DEFINITIONS[1..].iter().map(|(name, _)| ("d", *name));
    let fields = of_placement.chain(of_definition);
    let fields: Vec<String> = fields
        .map(|(table, name)| format!("'{name}', {table}.{name}"))
        .collect();
    let fields = fields.join(", ");
    let shop = vendors::select(prefix, "p.class");
    let emotes = npc_emotes::select(prefix, "p.class");
    let looks = npc_looks::select(prefix, "p.class");
    format!(
        "SELECT json_object({fields}, 'looks', {looks}, 'shop', {shop}, 'emotes', {emotes}) AS npc FROM {placements} p JOIN {definitions} d ON d.class = p.class ORDER BY p.id"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::npc_looks::PartRecord;

    #[test]
    fn the_temporary_npcs_can_be_shown_from_where_players_start() {
        let [greeter, others @ ..] = temporary().map(|record| record.npc().unwrap());
        let here = Position::HOLTBURG;
        // Aun Akuarea, the Reformed Bandit and Monty live far away from there, Jeeves in Hotel
        // Swank, and the statues are in Arwic.
        for other in others
            .iter()
            .filter(|it| ![27266, 14410, 6826, 9492, 49514, 49515, 49516].contains(&it.class))
        {
            assert!(here.can_see(&other.position, false), "{}", other.name);
        }

        assert!(here.can_reach(&greeter.position));
        assert_eq!(greeter.position.cell, here.cell);
        // She turns left from north by twice the angle in the quaternion.
        let [w, z] = greeter.position.heading;
        let angle = 2.0 * z.atan2(w);
        let [x, y, _] = greeter.position.origin;
        let [to_x, to_y] = [here.origin[0] - x, here.origin[1] - y];
        let ahead = (to_y * angle.cos() - to_x * angle.sin()) / to_x.hypot(to_y);
        assert!(ahead > 0.99, "she looks away: {ahead}");
    }

    #[test]
    fn clients_are_not_told_about_npcs_that_would_confuse_them() {
        let [good, ..] = temporary();
        assert!(good.clone().npc().is_some());
        let changes: [fn(&mut NpcRecord); 14] = [
            |npc| npc.id = 0x5000_0001, // A player's
            |npc| npc.id = 0x7F00_0000, // For what vendors sell
            |npc| npc.id = 0x8000_0000, // An item's
            |npc| npc.class = MAX_CLASS + 1,
            |npc| npc.name = String::new(),
            |npc| npc.name = "a".repeat(MAX_NAME_LENGTH + 1),
            |npc| npc.template = "a".repeat(MAX_NAME_LENGTH + 1),
            |npc| npc.greeting = "a".repeat(MAX_MESSAGE_LENGTH + 1),
            |npc| npc.name = "日本".into(), // Clients can't show it
            |npc| npc.template = "Tail\nor".into(),
            |npc| npc.greeting = "日本".into(),
            |npc| npc.x = 193.0, // Outside of the landblock
            |npc| npc.qw = f32::NAN,
            |npc| {
                let part = PartRecord { part: 0, model: 1 };
                npc.looks.parts = vec![part; 256];
            },
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut npc = good.clone();
            change(&mut npc);
            assert_eq!(npc.npc(), None, "change {i}");
        }
    }
}
