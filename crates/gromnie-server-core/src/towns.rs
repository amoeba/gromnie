//! The towns where new characters start.
//!
//! Retail had everyone but the Olthoi go through a dungeon first, the Training
//! Academy. These are the places where players came out of it.
//!
//! TODO: undecided. Retail brought players back to where they logged off. Here,
//! they always enter the world in the town where they started.

use serde::{Deserialize, Serialize};

use crate::movement::Position;

/// Where a character starts, in the order of the client's list
/// (`client_portal.dat`, 0x0E000002).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartingTown {
    #[default]
    Holtburg,
    Shoushi,
    Yaraq,
    Sanamar,
    /// Not a town, but where the client has all Olthoi start.
    OlthoiLair,
}

impl StartingTown {
    /// The one with this number in the client's list.
    pub(crate) fn from_number(number: u32) -> Option<Self> {
        Some(match number {
            0 => Self::Holtburg,
            1 => Self::Shoushi,
            2 => Self::Yaraq,
            3 => Self::Sanamar,
            4 => Self::OlthoiLair,
            _ => return None,
        })
    }

    /// Where characters arrive. All of these are from retail captures of January
    /// 2017. ACE has the same, except for Sanamar: its data has two other places
    /// for that.
    pub(crate) const fn position(self) -> Position {
        let (cell, origin, heading) = match self {
            Self::Holtburg => (
                0xA9B4_0019,
                [84.0, 7.1, 94.005],
                [0.996_917_3, -0.078_459_09],
            ),
            Self::Shoushi => (0xDA55_001D, [84.8, 99.0, 20.005], [1.0, 0.0]),
            Self::Yaraq => (
                0x7D64_000D,
                [31.9, 104.6, 11.946_667],
                [0.577_145_16, -0.816_641_57],
            ),
            Self::Sanamar => (0x33D9_0008, [7.8, 185.733, 52.005], [0.0, -1.0]),
            Self::OlthoiLair => (
                0xE6D3_001E,
                [90.357_06, 130.164_84, 227.178_53],
                [-0.735_414, -0.677_618_1],
            ),
        };
        Position {
            cell,
            origin,
            heading,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_town_is_a_place_that_can_exist() {
        let towns: Vec<_> = (0..5).filter_map(StartingTown::from_number).collect();
        assert_eq!(towns.len(), 5);
        for town in towns {
            let position = town.position();
            let [w, z] = position.heading;
            let checked = Position::new(position.cell, position.origin, [w, 0.0, 0.0, z]).unwrap();
            assert_eq!(checked.cell, position.cell, "{town:?}");
            assert!((w.hypot(z) - 1.0).abs() < 1e-6, "{town:?}");
        }
    }

    #[test]
    fn there_are_no_other_towns() {
        for number in [5, 0x8000_0000, u32::MAX] {
            assert_eq!(StartingTown::from_number(number), None);
        }
    }
}
