//! Hooks in and at houses: their owners hang items up there, for everyone to see.
//!
//! They're fixtures, and containers that hold one item: what hangs there is in the store
//! with the ID of the hook as its owner. See `world::hooks` for what the world knows of
//! that. Which items fit, and how they hang, is in `Definition::hooks`.

#[rustfmt::skip] // One row for each
mod evensong;

use asheron_rs::enums::HookType;

use crate::chests::Capacity;
use crate::fixtures::FixtureRecord;
use crate::items::definitions::Definition;

/// How many hooks of a cottage can have something on them. In the retail captures, houses
/// with 50 hooks had 25 empty ones when the limit was reached. ACE has the same as its
/// default (`House.cs`).
pub(crate) const LIMIT: usize = 25;

pub(crate) const CAPACITY: Capacity = Capacity { items: 1, packs: 0 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hook {
    pub(crate) kind: HookType,
    /// Where it is. Nobody can use it if it isn't at a house.
    pub(crate) house: Option<u32>,
}

impl Hook {
    /// Whether this can hang there.
    pub(crate) fn takes(&self, item: &Definition) -> bool {
        let fits = item.hooks.map(|hooks| hooks & self.kind.bits());
        fits.is_some_and(|fits| fits != 0)
    }
}

/// What tells one kind of hook from another.
struct Look {
    kind: u32,
    class: u32,
    name: &'static str,
    setup: u32,
    places: &'static [evensong::Place],
}

/// The hooks of Evensong Settlement. `plain` has what they have in common. The kinds are
/// those of `FixtureRecord`.
pub(crate) fn temporary(plain: &FixtureRecord, kinds: [u32; 4]) -> Vec<FixtureRecord> {
    let [wall, floor, ceiling, yard] = kinds;
    let looks = [
        Look {
            kind: wall,
            class: 9686,
            name: "Wall Hook",
            setup: 0x0200_0A8E,
            places: &evensong::WALLS,
        },
        Look {
            kind: floor,
            class: 11697,
            name: "Floor Hook",
            setup: 0x0200_0A8D,
            places: &evensong::FLOORS,
        },
        Look {
            kind: ceiling,
            class: 11698,
            name: "Ceiling Hook",
            setup: 0x0200_0A8C,
            places: &evensong::CEILINGS,
        },
        Look {
            kind: yard,
            class: 12679,
            name: "Yard Hook",
            setup: 0x0200_0A8D,
            places: &evensong::YARDS,
        },
    ];
    let hooks = looks.iter().flat_map(|look| {
        look.places
            .iter()
            .map(|(id, cell, [x, y, z], [qw, qz])| FixtureRecord {
                id: 0x7B2B_3000 + id,
                class: look.class,
                kind: look.kind,
                name: look.name.into(),
                setup: look.setup,
                icon: 0x20C0,
                value: 10,
                burden: 5,
                cell: 0xB2B3_0000 + cell,
                x: *x,
                y: *y,
                z: *z,
                qw: *qw,
                qz: *qz,
                ..plain.clone()
            })
    });
    hooks.collect()
}
