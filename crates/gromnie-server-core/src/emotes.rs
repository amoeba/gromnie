//! The poses and gestures of chat emotes, such as `*sit*` and `*wave*`. The
//! client finds the one that belongs to the text, and says both.
//!
//! A pose lasts until the player does something else, so it's part of how a
//! character moves. A gesture happens once: whoever was told about it doesn't
//! need to hear of it again, and it's over for those who come later.

use asheron_rs::enums::Command;
use asheron_rs::types::PackedMotionCommand;

/// How many gestures to remember for others who haven't been told yet.
const REMEMBERED: usize = 4;

/// The poses in ACE's list of chat emotes (`SoulEmote.cs`).
const POSES: [Command; 36] = [
    Command::AFKState,
    Command::AkimboState,
    Command::AtEaseState,
    Command::ATOYOT,
    Command::BowDeepState,
    Command::ClapHandsState,
    Command::CrossArmsState,
    Command::CurtseyState,
    Command::DrudgeDanceState,
    Command::HaveASeatState,
    Command::KneelState,
    Command::LeanState,
    Command::MeditateState,
    Command::PleadState,
    Command::PointDownState,
    Command::PointLeftState,
    Command::PointRightState,
    Command::PointState,
    Command::PossumState,
    Command::PrayState,
    Command::ReadState,
    Command::SaluteState,
    Command::ScratchHeadState,
    Command::ShakeFistState,
    Command::SitBackState,
    Command::SitCrossleggedState,
    Command::SitState,
    Command::SlouchState,
    Command::SnowAngelState,
    Command::SurrenderState,
    Command::TalktotheHandState,
    Command::TapFootState,
    Command::ThinkerState,
    Command::WaveState,
    Command::WindedState,
    Command::WoahState,
];

/// The gestures in the same list.
const GESTURES: [Command; 38] = [
    Command::Beckon,
    Command::BeSeeingYou,
    Command::BlowKiss,
    Command::Cheer,
    Command::ClapHands,
    Command::Cringe,
    Command::Cry,
    Command::DrudgeDance,
    Command::HaveASeat,
    Command::HeartyLaugh,
    Command::Helper,
    Command::Knock,
    Command::Laugh,
    Command::MimeDrink,
    Command::MimeEat,
    Command::Mock,
    Command::Nod,
    Command::NudgeLeft,
    Command::NudgeRight,
    Command::PointDown,
    Command::PointLeft,
    Command::PointRight,
    Command::ScanHorizon,
    Command::ScratchHead,
    Command::ShakeFist,
    Command::ShakeHead,
    Command::Shiver,
    Command::Shoo,
    Command::Shrug,
    Command::SmackHead,
    Command::Spit,
    Command::Teapot,
    Command::WarmHands,
    Command::Wave,
    Command::WaveHigh,
    Command::WaveLow,
    Command::YawnStretch,
    Command::YMCA,
];

/// The poses that players take with keys or buttons, to rest.
const RESTING: [Command; 3] = [Command::Crouch, Command::Sitting, Command::Sleeping];

/// The upper half of a pose's full motion ID, from ACE's `MotionCommand`.
const POSE: u32 = 0x4300;
/// The same for those in `RESTING`. In captures from four servers, all 1,162 had it.
const RESTING_POSE: u32 = 0x4100;
/// The same for `ATOYOT` only.
const ATOYOT_POSE: u32 = 0x4200;

/// The gestures for spells.
const CASTING: [Command; 19] = [
    Command::MagicSelfHeart,
    Command::MagicHarm,
    Command::MagicTransfer,
    // For the caster's skills and attributes
    Command::MagicSelfHead,
    // For the caster's armor and resistances
    Command::MagicPray,
    // For what makes others weaker, and for the armor of another player
    Command::MagicClap,
    // For what lowers others' skills and attributes
    Command::MagicPenalty,
    // For another player's health
    Command::MagicHeal,
    // For another player's skills and attributes
    Command::MagicBonus,
    // For bolts of war magic
    Command::MagicRecoilMissile,
    // For several of them at once
    Command::MagicBlast,
    // For locks
    Command::MagicEnchantItem,
    // For ties to lifestones
    Command::MagicPortal,
    // Before the gesture of a harder spell, for scarabs of iron, copper, silver, gold and
    // pyreal, and the last for both platinum and mana
    Command::MagicPowerUp02,
    Command::MagicPowerUp04,
    Command::MagicPowerUp06,
    Command::MagicPowerUp08,
    Command::MagicPowerUp10,
    Command::MagicPowerUp08Purple,
];

/// The gestures for the spell that a wand has of its own, which no other spell has. In the captures,
/// only staves of the kind that the Staff of Frost is had this one.
///
/// TODO: `UseMagicWand`, which all others had.
const USING_WANDS: [Command; 1] = [Command::UseMagicStaff];

/// How high something is that characters reached far up for, in meters above their feet.
///
/// This is from the retail captures of January 2017, where players hung 102 things up and
/// took 574 off. Those who took something tall from the floor didn't always bend down all the
/// way: there are two more motions for that, which nothing here is tall enough for.
const FAR_UP: f64 = 1.7;
/// The same for reaching up a bit. The lowest was at 1.29 m.
const UP: f64 = 1.29;
/// Down to the floor, up, and far up.
static REACHING: [Command; 3] = [Command::Pickup, Command::Pickup15, Command::Pickup20];

/// A command that's in one of the lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose(&'static Command);

impl Pose {
    /// Eating and drinking. Only the server has someone do that: it isn't in the list.
    pub(crate) const EATING: Self = Self(&EAT);

    /// Find the pose with a full motion ID. Everything else that a client can
    /// ask for, such as lying dead, is `None`.
    pub(crate) fn from_motion_id(id: u32) -> Option<Self> {
        let command = Command::try_from(id as u16).ok()?;
        let kind = match command {
            Command::ATOYOT => ATOYOT_POSE,
            _ if RESTING.contains(&command) => RESTING_POSE,
            _ => POSE,
        };
        let mut poses = POSES.iter().chain(&RESTING);
        let pose = poses.find(|pose| **pose == command)?;
        (id >> 16 == kind).then_some(Self(pose))
    }

    /// Reading a scroll. That's the server's doing, so no client can ask for it.
    pub(crate) const READING: Self = Self(&Command::Reading);

    /// Reaching for something this many meters above one's feet. That's the server's doing
    /// too.
    pub(crate) fn reaching(height: f64) -> Self {
        let [down, up, far_up] = &REACHING;
        Self(match height {
            FAR_UP.. => far_up,
            UP.. => up,
            _ => down,
        })
    }

    /// The gesture for a spell. That's the server's doing too.
    pub(crate) fn casting(number: u32) -> Option<Self> {
        let command = CASTING.iter().find(|it| (*it).clone() as u32 == number);
        command.map(Self)
    }

    /// Whether the server has the character do this, for some time.
    pub(crate) fn is_servers(self) -> bool {
        self == Self::READING || self.is_casting() || self.is_reaching()
    }

    /// Whether someone reaches for something like this.
    pub(crate) fn is_reaching(self) -> bool {
        REACHING.contains(self.0)
    }

    /// Whether someone rests like this.
    pub(crate) fn is_resting(self) -> bool {
        RESTING.contains(self.0)
    }

    /// The gesture for the spell that a wand has of its own.
    pub(crate) fn using_wand(number: u32) -> Option<Self> {
        let mut commands = USING_WANDS.iter();
        let command = commands.find(|it| (*it).clone() as u32 == number);
        command.map(Self)
    }

    /// Whether it's the gesture of a spell.
    pub(crate) fn is_casting(self) -> bool {
        CASTING.contains(self.0) || USING_WANDS.contains(self.0)
    }

    pub(crate) fn command(self) -> Command {
        self.0.clone()
    }

    /// How fast it is. In the captures, all spells had twice the usual speed, apart from those that
    /// wands have of their own.
    pub(crate) fn speed(self) -> f32 {
        if CASTING.contains(self.0) { 2.0 } else { 1.0 }
    }
}

/// A gesture that a client says its character makes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Gesture {
    command: &'static Command,
    /// The client counts its gestures. It repeats one until it's over.
    number: u16,
}

impl Gesture {
    /// `None` for anything that isn't a gesture at its usual speed. ACE
    /// refuses those too.
    pub(crate) fn new(motion: &PackedMotionCommand) -> Option<Self> {
        let command = GESTURES.iter().find(|it| **it == motion.command_id)?;
        (motion.speed == 1.0).then_some(Self {
            command,
            number: motion.packed_sequence & 0x7FFF,
        })
    }

    /// Whether it's not a repetition, given the number of the last one. The
    /// numbers have 15 bits. In retail captures, each was 1 higher than the
    /// one before.
    pub(crate) fn is_after(&self, last: u16) -> bool {
        (1..0x4000).contains(&(self.number.wrapping_sub(last) & 0x7FFF))
    }

    pub(crate) fn number(&self) -> u16 {
        self.number
    }
}

/// The bit in a gesture's number that says that it's the player's doing.
pub(crate) const BY_PLAYER: u16 = 0x8000;

static LOG_OUT: Command = Command::LogOut;
static CLAP: Command = Command::ClapHands;
static EAT: Command = Command::Eat;
static ENTER_PK_LITE: Command = Command::EnterPKLite;
static ATTUNE: Command = Command::Sanctuary;
static LIFESTONE_RECALL: Command = Command::LifestoneRecall;
static HOUSE_RECALL: Command = Command::HouseRecall;
static HEAL_SELF: Command = Command::SkillHealSelf;
static HEAL_OTHER: Command = Command::SkillHealOther;

/// What a character only does because the server says so. Others are told that too.
static SERVERS_DOING: [&Command; 7] = [
    &LOG_OUT,
    &ENTER_PK_LITE,
    &ATTUNE,
    &LIFESTONE_RECALL,
    &HOUSE_RECALL,
    &HEAL_SELF,
    &HEAL_OTHER,
];

/// Something that takes a character a while, and that everyone in earshot reads about.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deed {
    command: &'static Command,
    /// What they read, after the character's name.
    pub(crate) does: &'static str,
}

impl Deed {
    pub(crate) const ENTER_PK_LITE: Self = Self {
        command: &ENTER_PK_LITE,
        does: "is looking for a fight!",
    };
    pub(crate) const RECALL_TO_LIFESTONE: Self = Self {
        command: &LIFESTONE_RECALL,
        does: "is recalling to the lifestone.",
    };
    pub(crate) const RECALL_TO_HOUSE: Self = Self {
        command: &HOUSE_RECALL,
        does: "is recalling home.",
    };

    /// The motion for it, for the character's own client.
    pub(crate) fn command(self, number: u16) -> PackedMotionCommand {
        by_server(self.command, number)
    }
}

/// What the server has a character do.
fn by_server(command: &Command, number: u16) -> PackedMotionCommand {
    PackedMotionCommand {
        command_id: command.clone(),
        packed_sequence: number & !BY_PLAYER,
        speed: 1.0,
    }
}

/// The animation for logging off. In the retail captures, it's never the
/// player's doing.
pub(crate) fn log_out_command(number: u16) -> PackedMotionCommand {
    by_server(&LOG_OUT, number)
}

/// The clap of someone who crafts, for their own client. The server starts it.
pub(crate) fn clap_command(number: u16) -> PackedMotionCommand {
    by_server(&CLAP, number)
}

/// The motion of someone who uses a lifestone, for their own client.
pub(crate) fn attune_command(number: u16) -> PackedMotionCommand {
    by_server(&ATTUNE, number)
}

/// The motion of someone who uses a healing kit on themselves, for their own client.
pub(crate) fn heal_self_command(number: u16) -> PackedMotionCommand {
    by_server(&HEAL_SELF, number)
}

/// The same for someone who uses it on another player.
pub(crate) fn heal_other_command(number: u16) -> PackedMotionCommand {
    by_server(&HEAL_OTHER, number)
}

/// The last gestures that a character made.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Gestures {
    /// The newest is the last one.
    recent: [Option<&'static Command>; REMEMBERED],
    /// How many there were in total. Clients play a gesture if its number is
    /// higher than that of the last one they played, so these count up. The
    /// client starts at 0 for someone who comes into sight, and takes numbers
    /// over 0x3FFF for older ones. So after that many, new arrivals see none
    /// until the count starts over.
    count: u16,
}

impl Gestures {
    pub(crate) fn count(&self) -> u16 {
        self.count
    }

    pub(crate) fn add(&mut self, gesture: &Gesture) {
        self.recent.rotate_left(1);
        self.recent[REMEMBERED - 1] = Some(gesture.command);
        self.count = self.count.wrapping_add(1);
    }

    /// Count something that whoever sees it is told in another way.
    pub(crate) fn skip(&mut self) {
        self.recent.rotate_left(1);
        self.recent[REMEMBERED - 1] = None;
        self.count = self.count.wrapping_add(1);
    }

    /// Clap while crafting. To others, it looks like any other gesture.
    pub(crate) fn clap(&mut self) {
        self.add(&Gesture {
            command: &CLAP,
            number: 0,
        });
    }

    /// Use a lifestone. That's the server's doing, too.
    pub(crate) fn attune(&mut self) {
        self.add(&Gesture {
            command: &ATTUNE,
            number: 0,
        });
    }

    /// Start this. That's the server's doing, so no client can make it look like that.
    pub(crate) fn start(&mut self, deed: Deed) {
        self.add(&Gesture {
            command: deed.command,
            number: 0,
        });
    }

    /// Use a healing kit on oneself. That's the server's doing too.
    pub(crate) fn heal_self(&mut self) {
        self.add(&Gesture {
            command: &HEAL_SELF,
            number: 0,
        });
    }

    /// Use it on another player.
    pub(crate) fn heal_other(&mut self) {
        self.add(&Gesture {
            command: &HEAL_OTHER,
            number: 0,
        });
    }

    /// Log off. That's the server's doing, so no client can ask for it.
    /// Nobody needs to see earlier gestures anymore.
    pub(crate) fn log_out(&mut self) {
        self.recent = [None; REMEMBERED];
        self.recent[REMEMBERED - 1] = Some(&LOG_OUT);
        self.count = self.count.wrapping_add(1);
    }

    /// The same as `since`, but those up to the number `split` are apart from
    /// those after it.
    pub(crate) fn since_split_at(&self, told: u16, split: u16) -> [Vec<PackedMotionCommand>; 2] {
        let [new, later] = [told, split].map(|number| self.count.wrapping_sub(number));
        let after = self.since(self.count.wrapping_sub(later.min(new)));
        let mut before = self.since(told);
        before.truncate(before.len().saturating_sub(after.len()));
        [before, after]
    }

    /// The gestures since there were `told`, oldest first. If there were too
    /// many, the oldest are missing.
    pub(crate) fn since(&self, told: u16) -> Vec<PackedMotionCommand> {
        let new = usize::from(self.count.wrapping_sub(told)).min(REMEMBERED);
        let gestures = self.recent.iter().zip((0..REMEMBERED as u16).rev());
        gestures
            .skip(REMEMBERED - new)
            .filter_map(|(command, later)| {
                let number = self.count.wrapping_sub(later);
                let command = (*command)?;
                Some(match SERVERS_DOING.contains(&command) {
                    true => by_server(command, number),
                    false => PackedMotionCommand {
                        command_id: command.clone(),
                        packed_sequence: number | BY_PLAYER,
                        speed: 1.0,
                    },
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gesture(command_id: Command, number: u16) -> Option<Gesture> {
        Gesture::new(&PackedMotionCommand {
            command_id,
            packed_sequence: number | 0x8000,
            speed: 1.0,
        })
    }

    #[test]
    fn poses_have_the_ids_that_retail_clients_sent() {
        // From captures of January 2017
        for (id, command) in [
            (0x4100_0012, Command::Crouch),
            (0x4100_0013, Command::Sitting),
            (0x4100_0014, Command::Sleeping),
            (0x4200_00F9, Command::ATOYOT),
            (0x4300_00F7, Command::KneelState),
            (0x4300_0118, Command::SnowAngelState),
            (0x4300_011B, Command::AFKState),
            (0x4300_013D, Command::SitState),
            (0x4300_0144, Command::DrudgeDanceState),
        ] {
            let pose = Pose::from_motion_id(id).map(Pose::command);
            assert_eq!(pose, Some(command), "{id:#x}");
        }
        for id in [
            0,
            0x13D,
            0x4300_00F9,
            0x4200_013D,
            0x4300_FFFF,
            0x4000_0011,
            0x4300_0012,
        ] {
            assert_eq!(Pose::from_motion_id(id), None, "{id:#x}");
        }
    }

    /// Heights of hooks above the feet of those who used them, from the same captures, and
    /// the numbers of the motions.
    #[test]
    fn characters_reach_as_high_as_they_have_to() {
        for (height, number) in [
            (0.04, 0x18),
            (0.15, 0x18),
            (1.29, 0x138),
            (1.67, 0x138),
            (1.72, 0x139),
            (2.44, 0x139),
            (4.5, 0x139),
        ] {
            let command = Pose::reaching(height).command();
            assert_eq!(command as u32, number, "{height}");
        }
    }

    #[test]
    fn numbers_of_gestures_start_over() {
        let wave = |number| gesture(Command::Wave, number).unwrap();
        assert!(wave(1).is_after(0) && wave(0).is_after(0x7FFF));
        assert!(!wave(1).is_after(1) && !wave(1).is_after(2) && !wave(0x7FFF).is_after(0));
        assert_eq!(gesture(Command::SitState, 1), None);
        assert_eq!(gesture(Command::LogOut, 1), None);
    }

    #[test]
    fn logging_off_is_not_the_players_doing_and_replaces_other_gestures() {
        // From the captures. The client takes the number for the command.
        assert_eq!(log_out_command(1).command_id as u16, 0x11E);
        let mut gestures = Gestures::default();
        gestures.add(&gesture(Command::Wave, 1).unwrap());
        gestures.log_out();
        assert_eq!(gestures.since(0), [log_out_command(2)]);
        assert_eq!(gestures.since(0)[0].packed_sequence, 2);
        assert!(gestures.since(2).is_empty());
    }

    #[test]
    fn only_the_last_gestures_are_remembered() {
        let mut gestures = Gestures::default();
        assert!(gestures.since(0).is_empty());
        for _ in 0..5 {
            gestures.add(&gesture(Command::Wave, 1).unwrap());
        }
        gestures.add(&gesture(Command::Cheer, 1).unwrap());
        let numbers = |told| {
            let new = gestures.since(told).into_iter();
            new.map(|gesture| gesture.packed_sequence & 0x7FFF)
                .collect::<Vec<u16>>()
        };
        assert_eq!(numbers(0), [3, 4, 5, 6]);
        assert_eq!(numbers(5), [6]);
        assert!(numbers(6).is_empty());
        assert_eq!(gestures.since(5)[0].command_id, Command::Cheer);
    }

    #[test]
    fn skipped_gestures_only_count() {
        let mut gestures = Gestures::default();
        gestures.add(&gesture(Command::Wave, 1).unwrap());
        gestures.skip();
        gestures.add(&gesture(Command::Cheer, 1).unwrap());
        let numbers = |new: &[PackedMotionCommand]| -> Vec<u16> {
            new.iter().map(|it| it.packed_sequence & 0x7FFF).collect()
        };
        assert_eq!(numbers(&gestures.since(0)), [1, 3]);
        let split = |told, at| gestures.since_split_at(told, at).map(|new| numbers(&new));
        assert_eq!(split(0, 1), [vec![1], vec![3]]);
        assert_eq!(split(0, 0), [vec![], vec![1, 3]]);
        assert_eq!(split(0, 3), [vec![1, 3], vec![]]);
        assert_eq!(split(2, 1), [vec![], vec![3]]);
    }
}
