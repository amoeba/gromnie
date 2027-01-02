//! Experience, attributes and vitals for a character.
//!
//! This is the character's game state: how much experience it has earned and
//! can spend, how many ranks it has raised in each attribute (strength,
//! endurance, quickness, coordination, focus, self) and each vital
//! (health, stamina, mana), and the derived character level.
//!
//! What each level and each rank takes in total is in the client's
//! `client_portal.dat` (iteration 2072), in its experience table (0x0E000018).
//! Levels used to be cheaper than in retail, and nobody loses one that they
//! had: experience only ever raises the stored level.
//!
//! Training semantics: a client training action carries an *amount* of
//! experience to spend. As in retail, all of it is spent or none.
//!
//! This module is the game-domain brain of leveling and training: all level
//! derivation, rank costs, and spend logic lives here. It is deliberately
//! kept **protocol-free** — no wire/packet types, only plain data structures
//! — so the core's flow state machine and the hosts can use it without
//! dragging in protocol concerns. Its serialization format (the
//! `Serialize`/`Deserialize` representation of `CharacterStats`) is the one
//! contract the persistence layer relies on: the SQLite and D1 adapters
//! serialize and deserialize it as JSON, while `MemoryStore` holds typed
//! values in memory and never round-trips through JSON. All adapters
//! interpret only the JSON/contract shape — the store never applies game
//! rules.

use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use asheron_rs::enums::{CurVitalId, HeritageGroup};
use serde::{Deserialize, Serialize};

use crate::allegiance;
use crate::augmentations::{Augmentation, Augmentations};
use crate::enchantments::Enchantments;
use crate::examine::Disclosure;
use crate::looks::Looks;
use crate::options::ClientOptions;
use crate::shortcuts::Shortcuts;
use crate::skills::{RaiseError, Skills};
use crate::spells::Spellbook;
use crate::squelch::{Kinds, Squelches};
use crate::titles::Titles;
use crate::towns::StartingTown;
use crate::vitae::Deaths;

pub const ATTRIBUTES_COUNT: usize = 6;
pub const VITALS_COUNT: usize = 3;

/// Where the vital with this number of `CurVitalId` is in `Traits::vitals`, and its name.
pub(crate) fn find_vital(number: u32) -> Option<(usize, &'static str)> {
    Some(match CurVitalId::try_from(number).ok()? {
        CurVitalId::CurrentHealth => (0, "health"),
        CurVitalId::CurrentStamina => (1, "stamina"),
        CurVitalId::CurrentMana => (2, "mana"),
    })
}
pub const MAX_LEVEL: u32 = LEVEL_EXPERIENCE.len() as u32;

/// What `CharacterStats::new` starts from: every attribute at 10, every vital at 50. Those who
/// are created in the client have what `CharacterStats::starting` says instead.
pub const INNATE_ATTRIBUTE_POINTS: u32 = 10;
pub const INNATE_VITAL_POINTS: u32 = 50;

/// How many points new characters can spend on attributes, and how many an attribute can have
/// of them. ACE has the same (`ValidateAttributeCredits` in `PlayerFactory.cs`). In the
/// captures, nobody spent more, and almost everybody all of them.
const STARTING_POINTS: u32 = 330;
const STARTING_ATTRIBUTE: RangeInclusive<u32> = 10..=100;

/// The attributes and innate vitals of an Olthoi soldier and an Olthoi that spits acid, as in
/// the captures and in ACE World (weenies 43480 and 43481).
const OLTHOI_SOLDIER: Innate = ([350, 350, 300, 350, 200, 200], [325, 325, 0]);
const OLTHOI_SPITTER: Innate = ([200, 200, 300, 250, 400, 400], [400, 400, 400]);

/// The attributes, in the order of `CharacterStats::attributes`, and the vitals.
type Innate = ([u32; ATTRIBUTES_COUNT], [u32; VITALS_COUNT]);

/// Experience granted the first time a character enters the world. Apart from that,
/// NPCs give some (see `npc_emotes`), and so do monsters that die (see
/// `world::deaths`).
pub const WELCOME_EXPERIENCE: u64 = 1000;

/// How much experience each level takes in total, from level 1.
#[rustfmt::skip]
const LEVEL_EXPERIENCE: [u64; 275] = [
    0, 1000, 2777, 5697, 10248, 17031, 26784, 40391, 58895, 83511, 115645, 156898, 209088,
    274259, 354692, 452925, 571762, 714286, 883872, 1084206, 1319289, 1593459, 1911400, 2278153,
    2699136, 3180153, 3727407, 4347513, 5047517, 5834900, 6717600, 7704021, 8803044, 10024047,
    11376914, 12872048, 14520384, 16333408, 18323161, 20502261, 22883912, 25481915, 28310688,
    31385275, 34721359, 38335275, 42244029, 46465302, 51017472, 55919623, 61191556, 66853809,
    72927666, 79435170, 86399136, 93843170, 101791673, 110269863, 119303784, 128920317,
    139147200, 150013037, 161547311, 173780397, 186743581, 200469064, 214989984, 230340425,
    246555428, 263671011, 281724178, 300752932, 320796288, 341894292, 364088025, 387419625,
    411932296, 437670319, 464679072, 493005039, 522695823, 553800159, 586367933, 620450186,
    656099136, 693368187, 732311940, 772986213, 815448050, 859755734, 905968800, 954148054,
    1004355577, 1056654747, 1111110248, 1167788081, 1226755584, 1288081441, 1351835695,
    1418089761, 1486916445, 1558389948, 1632585888, 1709581309, 1789454692, 1872285975,
    1958156562, 2047149336, 2139348672, 2234840456, 2333712089, 2436052509, 2541952200,
    2651503203, 2764799136, 2881935203, 3003008207, 3128116563, 3257360317, 3390841150,
    3528662400, 3670929071, 3817747844, 3969227097, 4125476914, 4286609098, 4452737184,
    4623976457, 4800443961, 4982258511, 5169540711, 5362412965, 5560999488, 5765426325,
    5975821358, 6192314325, 6415036828, 6644122352, 6879706272, 7121925872, 7370920356,
    7626830859, 7889800466, 8159974219, 8437499136, 8722524219, 9015200473, 9315680913,
    9624120583, 9940676567, 10265508000, 10598776087, 10940644110, 11291277447, 11650843580,
    12019512114, 12397454784, 12784845474, 13181860228, 13588677261, 14005476978, 14432441981,
    14869757088, 15317609341, 15776188025, 16245684675, 16726293095, 17218209369, 17721631872,
    18236761289, 18763800622, 19302955209, 19854432732, 20418443236, 20995199136, 21584915236,
    22187808740, 22804099263, 23434008850, 24077761983, 24735585600, 25407709103, 26094364377,
    26795785797, 27512210247, 28243877131, 28991028384, 29753908491, 30532764494, 31327846011,
    32139405244, 32967696998, 33812978688, 34675510358, 35555554692, 36453377025, 37369245362,
    38303430385, 39256205472, 40227846705, 41218632889, 42228845559, 43258768999, 44308690253,
    45378899136, 46469688253, 47581353006, 48714191613, 49868505116, 51044597400, 52242775200,
    53463348120, 54706628644, 55972932147, 57262576914, 58575884147, 59913177984, 61274785507,
    62661036761, 64072264761, 65508805511, 66970998015, 68459184288, 69973709375, 71514921358,
    73083171375, 74678813628, 76302205402, 77953707072, 79633682122, 81342497156, 83080521909,
    84848129266, 86645695269, 88473599136, 90332223269, 92221953273, 94143177963, 96096289383,
    98081682817, 100099756800, 102150913137, 104235556910, 106354096497, 108506943580,
    110694513164, 112917223584, 115175496524, 117469757028, 119800433511, 122167957778,
    124572765031, 127015293888, 129495986391, 132015288025, 134573647725, 137171517895,
    139809354419, 142487616672, 145206767539, 147967273422, 150769604259, 153614233532,
    156501638286, 159432299136, 162406700286, 165425329540, 168488678313, 171597241650,
    174751518233, 177952010400, 181199224153, 184493669177, 187835858847, 191226310247,
];

/// Nobody gets more experience than the highest level takes.
const MAX_EXPERIENCE: u64 = LEVEL_EXPERIENCE[LEVEL_EXPERIENCE.len() - 1];

/// How much experience each rank of an attribute takes in total.
const ATTRIBUTE_EXPERIENCE: [u32; 191] = [
    0, 110, 277, 501, 784, 1125, 1527, 1988, 2511, 3097, 3746, 4459, 5238, 6084, 6998, 7982, 9038,
    10167, 11372, 12654, 14015, 15459, 16988, 18604, 20311, 22113, 24012, 26014, 28122, 30341,
    32676, 35132, 37716, 40434, 43293, 46301, 49465, 52795, 56300, 59991, 63878, 67975, 72295,
    76851, 81659, 86737, 92102, 97775, 103775, 110128, 116858, 123991, 131559, 139591, 148124,
    157194, 166843, 177113, 188053, 199715, 212153, 225429, 239609, 254762, 270967, 288306, 306870,
    326756, 348070, 370928, 395453, 421779, 450054, 480434, 513091, 548210, 585992, 626654, 670432,
    717582, 768378, 823122, 882136, 945773, 1014414, 1088469, 1168386, 1254649, 1347781, 1448351,
    1556972, 1674311, 1801089, 1938088, 2086155, 2246205, 2419233, 2606314, 2808613, 3027394,
    3264023, 3519983, 3796877, 4096444, 4420567, 4771285, 5150808, 5561528, 6006039, 6487148,
    7007896, 7571580, 8181768, 8842327, 9557443, 10331656, 11169877, 12077431, 13060084, 14124082,
    15276190, 16523738, 17874666, 19337572, 20921773, 22637359, 24495261, 26507320, 28686361,
    31046278, 33602120, 36370190, 39368147, 42615120, 46131828, 49940719, 54066105, 58534323,
    63373901, 68615745, 74293328, 80442912, 87103777, 94318471, 102133083, 110597540, 119765922,
    129696811, 140453665, 152105222, 164725942, 178396483, 193204214, 209243776, 226617688,
    245437001, 265822007, 287903011, 311821164, 337729361, 365793227, 396192167, 429120520,
    464788799, 503425038, 545276249, 590610001, 639716134, 692908610, 750527522, 812941268,
    880548904, 953782704, 1033110914, 1119040753, 1212121655, 1312948783, 1422166831, 1540474151,
    1668627219, 1807445467, 1957816530, 2120701915, 2297143157, 2488268472, 2695299977, 2919561502,
    3162487055, 3425629996, 3710672964, 4019438644,
];

/// The same for health, stamina and mana.
const VITAL_EXPERIENCE: [u32; 197] = [
    0, 73, 183, 331, 517, 743, 1008, 1312, 1658, 2044, 2472, 2943, 3457, 4015, 4619, 5268, 5965,
    6711, 7505, 8352, 9250, 10203, 11212, 12279, 13406, 14595, 15848, 17169, 18561, 20025, 21566,
    23187, 24893, 26687, 28574, 30559, 32647, 34845, 37158, 39594, 42160, 44864, 47715, 50722,
    53895, 57247, 60788, 64531, 68492, 72685, 77126, 81834, 86829, 92130, 97762, 103748, 110116,
    116895, 124115, 131812, 140021, 148784, 158142, 168143, 178838, 190282, 202534, 215659, 229726,
    244812, 260999, 278375, 297036, 317087, 338640, 361819, 386755, 413592, 442486, 473604, 507130,
    543260, 582210, 624211, 669513, 718390, 771135, 828069, 889536, 955912, 1027602, 1105046,
    1188719, 1279139, 1376862, 1482495, 1596694, 1720167, 1853685, 1998080, 2154256, 2323189,
    2505939, 2703654, 2917575, 3149049, 3399533, 3670609, 3963986, 4281518, 4625212, 4997243,
    5399967, 5835936, 6307913, 6818893, 7372119, 7971105, 8619656, 9321894, 10082286, 10905668,
    11797280, 12762798, 13808370, 14940657, 16166873, 17494831, 18932998, 20490543, 22177399,
    24004326, 25982977, 28125979, 30447007, 32960875, 35683629, 38632653, 41826775, 45286392,
    49033597, 53092322, 57488493, 62250191, 67407835, 72994377, 79045509, 85599896, 92699419,
    100389447, 108719122, 117741679, 127514781, 138100892, 149567674, 161988421, 175442525,
    190015988, 205801968, 222901379, 241423530, 261486830, 283219543, 306760608, 332260525,
    359882324, 389802601, 422212649, 457319683, 495348165, 536541237, 581162277, 629496585,
    681853203, 738566897, 800000293, 866546197, 938630108, 1016712940, 1101293965, 1192914009,
    1292158910, 1399663264, 1516114484, 1642257192, 1778897985, 1926910591, 2087241457, 2260915797,
    2449044157, 2652829505, 2873574933, 3112691986, 3371709687, 3652284316, 3956210003, 4285430197,
];

/// The rank that this much experience reaches. `table` has what each takes.
pub(crate) fn rank_for(table: &[u32], experience: u32) -> u32 {
    let reached = table.partition_point(|needed| *needed <= experience);
    reached.saturating_sub(1) as u32
}

/// Move `amount` from the `available` experience to what's `spent` on
/// something, all of it or none. `table` has what each of its ranks takes.
pub(crate) fn spend(
    table: &[u32],
    spent: &mut u32,
    available: &mut u64,
    amount: u32,
) -> Result<(), RaiseError> {
    if amount == 0 {
        return Err(RaiseError::Nothing);
    }
    let most = table.last().copied().unwrap_or_default();
    let total = spent.checked_add(amount).filter(|total| *total <= most);
    let total = total.ok_or(RaiseError::TooMuch)?;
    let left = available.checked_sub(amount.into());
    *available = left.ok_or(RaiseError::NotEnoughExperience)?;
    *spent = total;
    Ok(())
}

/// `spend` for something that has its rank stored. Returns how many ranks that
/// gained.
fn raise(
    table: &[u32],
    ranks: &mut u32,
    spent: &mut u32,
    available: &mut u64,
    amount: u32,
) -> Result<u32, RaiseError> {
    if is_highest(table, *ranks) {
        return Err(RaiseError::TooMuch);
    }
    spend(table, spent, available, amount)?;
    let before = *ranks;
    // Older characters can have a rank that was cheaper.
    *ranks = before.max(rank_for(table, *spent));
    Ok(*ranks - before)
}

fn is_highest(table: &[u32], ranks: u32) -> bool {
    ranks as usize + 1 >= table.len()
}

/// The level that this much total experience reaches.
pub fn level_for(total_experience: u64) -> u32 {
    LEVEL_EXPERIENCE.partition_point(|needed| *needed <= total_experience) as u32
}

/// How much experience it takes from this level to the next one. For the highest level, it's
/// what that one took.
pub(crate) fn experience_to_next_level(level: u32) -> u64 {
    let next = level.clamp(1, MAX_LEVEL - 1) as usize;
    LEVEL_EXPERIENCE[next] - LEVEL_EXPERIENCE[next - 1]
}

/// State of one of the six attributes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributeStat {
    pub innate: u32,
    pub ranks: u32,
    pub experience_spent: u32,
}

/// State of one of the three vitals.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VitalStat {
    pub innate: u32,
    pub ranks: u32,
    /// What's stored here is only what a new character has. See
    /// `store::Played::vitals` for what it is after that.
    pub current: u32,
    pub experience_spent: u32,
}

impl AttributeStat {
    /// How high it is without enchantments.
    pub fn base(&self) -> u32 {
        self.innate.saturating_add(self.ranks)
    }

    pub fn is_at_maximum(&self) -> bool {
        is_highest(&ATTRIBUTE_EXPERIENCE, self.ranks)
    }
}

impl VitalStat {
    pub fn is_at_maximum(&self) -> bool {
        is_highest(&VITAL_EXPERIENCE, self.ranks)
    }
}

/// Full per-character experience/attribute/vital state. Persisted by each
/// store adapter and loaded by the core at world entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CharacterStats {
    /// Lifetime experience granted to this character.
    pub total_experience: u64,
    /// Experience the character can still spend on attributes and vitals.
    pub available_experience: u64,
    /// What `total_experience` reaches, or higher for characters from when
    /// levels were cheaper.
    pub level: u32,
    /// All experience from kills and quests that this character ever got, also at the highest
    /// level. The cloak that it wears gains that too: see `cloaks`. Older characters start from 0.
    #[serde(default)]
    pub item_experience: u64,
    /// Index 0..6: strength, endurance, quickness, coordination, focus, self.
    pub attributes: [AttributeStat; ATTRIBUTES_COUNT],
    /// Index 0..3: health, stamina, mana.
    pub vitals: [VitalStat; VITALS_COUNT],
    /// The skills it has trained. Older characters don't have them.
    #[serde(default)]
    pub skills: Skills,
    /// Whom the player doesn't want to hear. Older characters don't have it.
    #[serde(default)]
    pub squelches: Squelches,
    /// What the player doesn't want to hear from anyone.
    #[serde(default)]
    pub filter: Kinds,
    /// What others are told while the player is away, if they chose something.
    #[serde(default)]
    pub afk_message: Option<String>,
    /// The chat channels that the player doesn't listen to, by number.
    #[serde(default)]
    pub muted_channels: BTreeSet<u32>,
    /// The channels for staff that the player left, by number.
    #[serde(default)]
    pub left_staff_channels: BTreeSet<u32>,
    /// Older characters have none until they enter the world.
    #[serde(default)]
    pub titles: Titles,
    /// Whether friends are told that the player isn't in the world.
    #[serde(default)]
    pub appear_offline: bool,
    /// What the player chose about allegiances.
    #[serde(default)]
    pub allegiance: allegiance::Options,
    /// What the player chose about being examined.
    #[serde(default)]
    pub disclosure: Disclosure,
    /// Whether the player doesn't want others to give them items.
    #[serde(default)]
    pub refuses_gifts: bool,
    /// Whether others can invite the player to a fellowship. They can't invite new
    /// characters, as in retail.
    #[serde(default)]
    pub accepts_invitations: bool,
    /// Whether nobody can ask the player to trade.
    #[serde(default)]
    pub ignores_trades: bool,
    /// Whether others can let the player loot their corpses.
    #[serde(default)]
    pub accepts_permits: bool,
    /// Whether the player's client leaves out who defeated which Player Killer.
    #[serde(default)]
    pub ignores_defeats: bool,
    /// Whether the character only swings once each time that the player attacks.
    #[serde(default)]
    pub attacks_once: bool,
    /// Whether the player sees the chance before crafting something that can fail, and
    /// can still say no. Like retail's new characters, they don't at first.
    #[serde(default)]
    pub shows_chance: bool,
    /// What only matters to the client.
    #[serde(default)]
    pub client_options: ClientOptions,
    /// The shortcut bar.
    #[serde(default)]
    pub shortcuts: Shortcuts,
    /// The spells that it knows, and the spell bars. Older characters have none.
    #[serde(default)]
    pub spells: Spellbook,
    /// Spells that last, and what the character lost by dying.
    #[serde(default)]
    pub enchantments: Enchantments,
    /// Older characters have none.
    #[serde(default)]
    pub deaths: Deaths,
    /// Whether the character is a Player Killer. A Lite one is only that until it leaves
    /// the world.
    #[serde(default)]
    pub is_player_killer: bool,
    /// While a Player Killer recovers from being killed by another one: how many seconds
    /// the character has been played when that's over. It can be in the past.
    #[serde(default)]
    pub respite_until: Option<u32>,
    /// When the character last killed another Player Killer, in seconds.
    #[serde(default)]
    pub killed_at: Option<u64>,
    /// The number of its `SummoningMastery`, which a statue in Arwic gave it, or 0. Older
    /// characters don't have it.
    #[serde(default)]
    pub summoning_mastery: u32,
    /// What it bought with its experience. Older characters have none.
    #[serde(default, skip_serializing_if = "Augmentations::is_none")]
    pub augmentations: Augmentations,
    /// What the player chose at creation. Older characters don't have it.
    #[serde(default)]
    pub looks: Option<Looks>,
    /// Where the character enters the world. Older ones do in Holtburg.
    #[serde(default)]
    pub starting_town: StartingTown,
}

impl CharacterStats {
    /// A fresh character: level 1, no experience, innate attribute/vital values.
    pub fn new() -> Self {
        let mut stats = Self {
            level: 1,
            ..Default::default()
        };
        for attribute in stats.attributes.iter_mut() {
            attribute.innate = INNATE_ATTRIBUTE_POINTS;
        }
        for vital in stats.vitals.iter_mut() {
            vital.innate = INNATE_VITAL_POINTS;
            vital.current = INNATE_VITAL_POINTS;
        }
        stats
    }

    /// A fresh character of this heritage with the attributes that it chose, in the order of
    /// `attributes`. Its vitals are full. As in the captures, they only come from attributes,
    /// except for Olthoi, who can't choose anything. `None` if the client doesn't offer these
    /// attributes.
    pub(crate) fn starting(heritage: u32, chosen: [u32; ATTRIBUTES_COUNT]) -> Option<Self> {
        let is = |group: HeritageGroup| heritage == group as u32;
        let (attributes, vitals) = if is(HeritageGroup::Olthoi) {
            OLTHOI_SOLDIER
        } else if is(HeritageGroup::OlthoiAcid) {
            OLTHOI_SPITTER
        } else {
            let are_fine = chosen.iter().all(|it| STARTING_ATTRIBUTE.contains(it))
                && chosen.iter().sum::<u32>() <= STARTING_POINTS;
            if !are_fine {
                return None;
            }
            (chosen, [0; VITALS_COUNT])
        };
        let mut stats = Self::new();
        for (attribute, innate) in stats.attributes.iter_mut().zip(attributes) {
            attribute.innate = innate;
        }
        for (vital, innate) in stats.vitals.iter_mut().zip(vitals) {
            vital.innate = innate;
        }
        stats.set_vitals([u32::MAX; VITALS_COUNT]);
        Some(stats)
    }

    /// Grant the experience for entering the world, once per character: having
    /// earned any means that it was granted. Returns `true` when the character
    /// levelled up.
    pub fn welcome(&mut self) -> bool {
        self.total_experience == 0 && self.gain_experience(WELCOME_EXPERIENCE)
    }

    /// Grant `amount` of experience, as far as the highest level goes, and the
    /// levels that it reaches. All of it reduces the vitae. Returns `true` when the
    /// character levelled up.
    pub fn gain_experience(&mut self, amount: u64) -> bool {
        self.recover(amount);
        self.receive_experience(amount)
    }

    /// The same for a kill or a quest. A cloak gains it too, also if the character can't.
    pub(crate) fn earn_experience(&mut self, amount: u64) -> bool {
        self.item_experience = self.item_experience.saturating_add(amount);
        self.gain_experience(amount)
    }

    /// `gain_experience` for what an operator gives, which is all of it or nothing: the error is how much
    /// more there is until the highest level. It counts for the vitae too, but nobody shares it:
    /// both are as for `grantxp` in ACE (`DeveloperCommands.cs`).
    pub fn give_experience(&mut self, amount: u64) -> Result<(), u64> {
        if amount == 0 {
            return Ok(());
        }
        let mut stats = self.clone();
        // Those who have some don't get it anymore when they enter the world.
        stats.welcome();
        let left = stats.experience_left();
        if amount > left {
            return Err(left);
        }
        stats.gain_experience(amount);
        *self = stats;
        Ok(())
    }

    /// Take all augmentations away, for an operator. The experience for them is gone. Returns what the
    /// character had.
    pub fn reset_augmentations(&mut self) -> Vec<(Augmentation, u32)> {
        let had = std::mem::take(&mut self.augmentations);
        had.all().collect()
    }

    /// `gain_experience` for experience from vassals, which doesn't reduce the vitae: see
    /// `Player.GrantXP` in ACE.
    pub(crate) fn receive_experience(&mut self, amount: u64) -> bool {
        let gained = amount.min(self.experience_left());
        self.total_experience += gained;
        self.available_experience = self.available_experience.saturating_add(gained);
        let reached = level_for(self.total_experience);
        let leveled = reached > self.level;
        self.level = self.level.max(reached);
        leveled
    }

    /// How much more experience the character can get.
    pub(crate) fn experience_left(&self) -> u64 {
        MAX_EXPERIENCE.saturating_sub(self.total_experience)
    }

    /// The level, if it's higher than the experience gives, such as one from an
    /// operator. Otherwise 0.
    pub(crate) fn granted_level(&self) -> u32 {
        match self.level > level_for(self.total_experience) {
            true => self.level,
            false => 0,
        }
    }

    /// What they were before the last `amount` of experience. `granted` was their
    /// `granted_level` then.
    pub(crate) fn without_experience(&self, amount: u64, granted: u32) -> Self {
        let mut before = self.clone();
        before.total_experience = self.total_experience.saturating_sub(amount);
        before.available_experience = self.available_experience.saturating_sub(amount);
        let granted = granted.max(self.granted_level());
        before.level = level_for(before.total_experience).max(granted);
        before
    }

    /// Put experience into the attribute at `index` (0..6), all of it or none.
    /// Returns how many ranks that gained.
    pub fn train_attribute(&mut self, index: usize, amount: u32) -> Result<u32, RaiseError> {
        let stat = &mut self.attributes[index];
        raise(
            &ATTRIBUTE_EXPERIENCE,
            &mut stat.ranks,
            &mut stat.experience_spent,
            &mut self.available_experience,
            amount,
        )
    }

    /// The same for the vital at `index` (0..3). As in retail, that only raises
    /// its maximum, not what it's at now.
    pub fn train_vital(&mut self, index: usize, amount: u32) -> Result<u32, RaiseError> {
        let stat = &mut self.vitals[index];
        raise(
            &VITAL_EXPERIENCE,
            &mut stat.ranks,
            &mut stat.experience_spent,
            &mut self.available_experience,
            amount,
        )
    }

    /// The most that the vital at `index` can be now.
    pub fn max_vital(&self, index: usize) -> u32 {
        let points = self.vital_points(index, |attribute| self.attribute(attribute));
        self.enchantments.max_vital(points)
    }

    /// The same without enchantments, which the client adds itself. Attributes add to
    /// it.
    pub(crate) fn base_max_vital(&self, index: usize) -> u32 {
        self.vital_points(index, |attribute| self.attributes[attribute].base())
    }

    /// How high the attribute at `index` (0..6) is now.
    pub(crate) fn attribute(&self, index: usize) -> u32 {
        self.enchantments
            .attribute(index, self.attributes[index].base())
    }

    /// All attributes without enchantments.
    pub(crate) fn base_attributes(&self) -> [u32; ATTRIBUTES_COUNT] {
        self.attributes.each_ref().map(|attribute| attribute.base())
    }

    /// The most that a vital can be with these attributes, without other enchantments.
    fn vital_points(&self, index: usize, attribute: impl Fn(usize) -> u32) -> u32 {
        const ENDURANCE: usize = 1;
        const SELF: usize = 5;
        let from_attributes = match index {
            0 => attribute(ENDURANCE).div_ceil(2),
            1 => attribute(ENDURANCE),
            _ => attribute(SELF),
        };
        let vital = &self.vitals[index];
        let points = vital.innate.saturating_add(vital.ranks);
        points.saturating_add(from_attributes)
    }

    pub fn current_vitals(&self) -> [u32; VITALS_COUNT] {
        self.vitals.each_ref().map(|vital| vital.current)
    }

    /// Set what the vitals are at now, as far as they can go. Health is always at
    /// least 1.
    pub fn set_vitals(&mut self, vitals: [u32; VITALS_COUNT]) {
        let max: [u32; VITALS_COUNT] = std::array::from_fn(|index| self.max_vital(index));
        for (index, vital) in self.vitals.iter_mut().enumerate() {
            let least = u32::from(index == 0);
            vital.current = vitals[index].min(max[index]).max(least);
        }
    }

    /// Give a character from before ranks cost as much as in retail those that
    /// its experience is enough for. It keeps the ones that were cheaper, and
    /// everything that it spent.
    pub fn settle_ranks(&mut self) {
        for stat in &mut self.attributes {
            let reached = rank_for(&ATTRIBUTE_EXPERIENCE, stat.experience_spent);
            stat.ranks = stat.ranks.max(reached);
        }
        for stat in &mut self.vitals {
            let reached = rank_for(&VITAL_EXPERIENCE, stat.experience_spent);
            stat.ranks = stat.ranks.max(reached);
        }
        // Each rank of a vital used to add 10 to it.
        for index in 0..VITALS_COUNT {
            let max = self.max_vital(index);
            let current = &mut self.vitals[index].current;
            *current = max.min(*current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_in_order() {
        for table in [&ATTRIBUTE_EXPERIENCE[..], &VITAL_EXPERIENCE] {
            assert_eq!(table[0], 0);
            assert!(table.is_sorted_by(|a, b| a < b));
        }
        assert_eq!(LEVEL_EXPERIENCE[0], 0);
        assert!(LEVEL_EXPERIENCE.is_sorted_by(|a, b| a < b));
    }
    #[test]
    fn experience_can_be_left_out_again() {
        let mut stats = CharacterStats {
            level: level_for(1000),
            total_experience: 1000,
            available_experience: 300,
            ..Default::default()
        };
        let before = stats.clone();
        assert!(stats.gain_experience(5000));
        assert_eq!(stats.without_experience(0, 0), stats);
        assert_eq!(stats.without_experience(5000, 0), before);
        // It can be spent already.
        stats.available_experience = 100;
        assert_eq!(stats.without_experience(5000, 0).available_experience, 0);
        assert_eq!(
            stats.without_experience(5000, stats.level).level,
            stats.level
        );
        assert_eq!(stats.granted_level(), 0);
        stats.level = 100;
        assert_eq!(stats.granted_level(), 100);
        assert_eq!(stats.without_experience(5000, 0).level, 100);
    }

    #[test]
    fn only_kills_and_quests_count_for_a_cloak() {
        let mut stats = CharacterStats::new();
        stats.welcome();
        stats.give_experience(5000).unwrap();
        stats.receive_experience(5000);
        stats.gain_experience(5000);
        assert_eq!(stats.item_experience, 0);
        stats.earn_experience(5000);
        assert_eq!(stats.total_experience, 21_000);
        assert_eq!(stats.item_experience, 5000);
        // That goes on at the highest level.
        stats.earn_experience(MAX_EXPERIENCE);
        assert_eq!(stats.total_experience, MAX_EXPERIENCE);
        assert_eq!(stats.item_experience, MAX_EXPERIENCE + 5000);
    }

    #[test]
    fn an_operator_gives_experience_as_if_it_was_earned() {
        let mut stats = CharacterStats::new();
        stats.welcome();
        stats.weaken();
        let mut earned = stats.clone();
        earned.gain_experience(1_000_000_000);
        assert_eq!(stats.give_experience(1_000_000_000), Ok(()));
        assert_eq!(stats, earned);
        assert_eq!((stats.level, stats.enchantments.vitae()), (92, 0));
        assert_eq!(stats.available_experience, 1_000_001_000);

        // Up to the highest level, and never only a part of it
        let left = MAX_EXPERIENCE - 1_000_001_000;
        for amount in [left + 1, u64::MAX] {
            assert_eq!(stats.give_experience(amount), Err(left));
            assert_eq!(stats, earned);
        }
        assert_eq!(stats.give_experience(left), Ok(()));
        assert_eq!((stats.level, stats.total_experience), (275, MAX_EXPERIENCE));
        assert_eq!(stats.available_experience, MAX_EXPERIENCE);
        assert_eq!(stats.give_experience(1), Err(0));
    }

    #[test]
    fn what_was_spent_stays_spent_when_an_operator_gives_more() {
        let mut stats = CharacterStats::new();
        stats.welcome();
        stats.available_experience = 300;
        assert_eq!(stats.give_experience(5000), Ok(()));
        assert_eq!(stats.total_experience, 6000);
        assert_eq!(stats.available_experience, 5300);
    }

    /// Otherwise they'd miss what everyone gets the first time they enter the world.
    #[test]
    fn someone_who_never_entered_the_world_is_welcomed_first() {
        let mut stats = CharacterStats::new();
        let most = MAX_EXPERIENCE - 1000;
        for amount in [most + 1, MAX_EXPERIENCE] {
            assert_eq!(stats.give_experience(amount), Err(most));
            assert_eq!(stats, CharacterStats::new());
        }
        let mut highest = stats.clone();
        assert_eq!(highest.give_experience(most), Ok(()));
        assert_eq!(highest.total_experience, MAX_EXPERIENCE);
        assert_eq!(stats.give_experience(0), Ok(()));
        assert_eq!(stats, CharacterStats::new());
        assert_eq!(stats.give_experience(5000), Ok(()));
        assert_eq!(stats.total_experience, 6000);
        assert!(!stats.welcome());
        assert_eq!(stats.total_experience, 6000);
    }
}
