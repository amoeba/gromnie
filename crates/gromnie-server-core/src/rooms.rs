//! Which rooms can be seen from which, in dungeons and other buildings.
//!
//! The game's files have a list of rooms for each room. Retail servers went by
//! them: in dungeons, they sent an object when its room came onto the list of the
//! room that the player was in. Clients have the same lists. They drop an object
//! that has been in none of these rooms for a while, without being asked to. See
//! `world::view` for what the server makes of that.
//!
//! These aren't in the repository, as they're from the game's files. The operator
//! can import them.

pub mod store;

use std::collections::BTreeMap;

use crate::store::Store;

/// The rooms of each landblock that has any.
pub type AllRooms = BTreeMap<u16, Rooms>;

/// The first and the last of some rooms in a row.
type Range = (u16, u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Room {
    sees_outside: bool,
    /// Which of the lists it has.
    list: usize,
}

/// The rooms of a landblock.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rooms {
    rooms: BTreeMap<u16, Room>,
    /// Each is in order. Many rooms have the same one.
    lists: Vec<Vec<Range>>,
}

/// The version of the format, for if another one follows.
const VERSION: u8 = 1;
const SEES_OUTSIDE: u8 = 1;
/// It has a list that another room had before.
const SAME_LIST: u8 = 2;

fn write_number(out: &mut Vec<u8>, mut number: usize) {
    while number > 0x7F {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

/// Reads numbers of up to 21 bits.
struct Numbers<'a>(std::slice::Iter<'a, u8>);

impl Numbers<'_> {
    fn byte(&mut self) -> Option<u8> {
        self.0.next().copied()
    }

    fn number(&mut self) -> Option<usize> {
        let mut number = 0;
        for shift in [0, 7, 14] {
            let byte = self.byte()?;
            number |= usize::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }

    /// A number that's this much after `last`.
    fn after(&mut self, last: u16) -> Option<u16> {
        last.checked_add(self.number()?.try_into().ok()?)
    }
}

impl Rooms {
    /// Each room has its number, whether the outside can be seen from it, and
    /// the numbers of the rooms that can be, in any order.
    pub fn new(rooms: impl IntoIterator<Item = (u16, bool, Vec<u16>)>) -> Self {
        let mut new = Self::default();
        let mut known: BTreeMap<Vec<Range>, usize> = BTreeMap::new();
        for (number, sees_outside, mut list) in rooms {
            list.sort_unstable();
            let mut ranges: Vec<Range> = Vec::new();
            for room in list {
                match ranges.last_mut() {
                    Some((_, last)) if room <= last.saturating_add(1) => *last = room,
                    _ => ranges.push((room, room)),
                }
            }
            let list = *known.entry(ranges).or_insert_with_key(|ranges| {
                new.lists.push(ranges.clone());
                new.lists.len() - 1
            });
            new.rooms.insert(number, Room { sees_outside, list });
        }
        new
    }

    /// Whether this is a room from which the outside can't be seen.
    pub(crate) fn is_closed(&self, number: u16) -> bool {
        let room = self.rooms.get(&number);
        room.is_some_and(|room| !room.sees_outside)
    }

    /// Whether someone in the room `from` sees what's in the room `to`, going by
    /// the lists. Other things decide that for rooms that see the outside, for
    /// the outside itself, and for unknown rooms, so it's `None` between these.
    pub(crate) fn sees(&self, from: u16, to: u16) -> Option<bool> {
        if !(self.is_closed(from) || self.is_closed(to)) {
            return None;
        }
        // Rooms aren't on their own lists.
        Some(from == to || self.lists(from, to))
    }

    fn lists(&self, from: u16, to: u16) -> bool {
        let list = self.rooms.get(&from).and_then(|it| self.lists.get(it.list));
        list.is_some_and(|ranges| {
            let next = ranges.partition_point(|(_, last)| *last < to);
            ranges.get(next).is_some_and(|(first, _)| *first <= to)
        })
    }

    /// For the store.
    fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        let mut written = BTreeMap::new();
        let mut last_number = 0;
        for (number, room) in &self.rooms {
            write_number(&mut out, usize::from(number - last_number));
            last_number = *number;
            let flag = if room.sees_outside { SEES_OUTSIDE } else { 0 };
            if let Some(place) = written.get(&room.list) {
                out.push(flag | SAME_LIST);
                write_number(&mut out, *place);
                continue;
            }
            written.insert(room.list, written.len());
            out.push(flag);
            let ranges = self.lists.get(room.list).map_or(&[][..], Vec::as_slice);
            write_number(&mut out, ranges.len());
            let mut end = 0;
            for (first, last) in ranges {
                write_number(&mut out, usize::from(first - end));
                write_number(&mut out, usize::from(last - first));
                end = *last;
            }
        }
        out
    }

    /// `None` if they aren't from `to_bytes`.
    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut numbers = Numbers(bytes.iter());
        if numbers.byte()? != VERSION {
            return None;
        }
        let mut new = Self::default();
        let mut number = 0;
        while !numbers.0.as_slice().is_empty() {
            number = numbers.after(number)?;
            let flags = numbers.byte()?;
            if flags & !(SEES_OUTSIDE | SAME_LIST) != 0 {
                return None;
            }
            let list = if flags & SAME_LIST != 0 {
                numbers.number().filter(|list| *list < new.lists.len())?
            } else {
                // The count can be wrong, so don't reserve anything for it.
                let mut ranges = Vec::new();
                let mut end = 0;
                for _ in 0..numbers.number()? {
                    let first = numbers.after(end)?;
                    end = numbers.after(first)?;
                    ranges.push((first, end));
                }
                new.lists.push(ranges);
                new.lists.len() - 1
            };
            let sees_outside = flags & SEES_OUTSIDE != 0;
            new.rooms.insert(number, Room { sees_outside, list });
        }
        Some(new)
    }
}

/// What to tell the operator when the server starts, if some objects in dungeons
/// will be missing.
pub async fn notice(store: &dyn Store) -> Option<String> {
    match store.has_rooms().await {
        Ok(true) => None,
        Ok(false) => Some(
            "players won't see everything in dungeons, as nobody imported which rooms can be seen from which. Use import-rooms to do that"
                .into(),
        ),
        Err(err) => Some(format!("players won't see everything in dungeons: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made_up() -> Rooms {
        Rooms::new([
            (0x100, false, vec![0x105, 0x101, 0x102]),
            (0x101, false, vec![0x100]),
            (0x102, true, vec![0x103]),
            (0x103, true, vec![0x100, 0xFFFD]),
            (0x105, false, vec![0x101, 0x102, 0x105]),
            (0x300, false, vec![]),
            (0x301, false, vec![0x100]),
        ])
    }

    #[test]
    fn rooms_see_what_is_on_their_list() {
        let rooms = made_up();
        for (from, to, sees) in [
            (0x100, 0x100, Some(true)),
            (0x100, 0x101, Some(true)),
            (0x100, 0x102, Some(true)),
            (0x100, 0x103, Some(false)),
            (0x100, 0x104, Some(false)),
            (0x100, 0x105, Some(true)),
            (0x100, 0x106, Some(false)),
            (0x101, 0x105, Some(false)), // Only the other way round
            (0x300, 0x100, Some(false)),
            (0x300, 0x300, Some(true)),
        ] {
            assert_eq!(rooms.sees(from, to), sees, "{from:X} to {to:X}");
        }
    }

    #[test]
    fn the_lists_only_decide_about_closed_rooms() {
        let rooms = made_up();
        assert_eq!(rooms.sees(0x102, 0x103), None);
        assert_eq!(rooms.sees(0x103, 0x102), None);
        assert_eq!(rooms.sees(0x102, 0x19), None, "outdoors");
        assert_eq!(rooms.sees(0x102, 0x200), None, "unknown");
        assert_eq!(rooms.sees(0x103, 0x100), Some(true));
        assert_eq!(rooms.sees(0x102, 0x100), Some(false));
        assert_eq!(rooms.sees(0x19, 0x100), Some(false));
        assert_eq!(rooms.sees(0x100, 0x19), Some(false));
    }

    #[test]
    fn the_store_gets_the_same_rooms_back() {
        for rooms in [made_up(), Rooms::default()] {
            assert_eq!(Rooms::from_bytes(&rooms.to_bytes()), Some(rooms));
        }
        let bytes = made_up().to_bytes();
        assert_eq!(made_up().lists.len(), 5, "two are there twice");
        for end in 0..bytes.len() {
            // It can end after a room.
            let part = Rooms::from_bytes(&bytes[..end]);
            assert_ne!(part, Some(made_up()));
        }
    }

    #[test]
    fn bytes_that_make_no_sense_are_refused() {
        for bytes in [
            &[][..],
            &[2],                            // Another version
            &[1, 1, 4],                      // An unknown flag
            &[1, 1, 2, 0],                   // The same list as none
            &[1, 1, 0, 0xFF, 0xFF, 0x7F],    // Too many ranges
            &[1, 1, 0, 0xFF, 0xFF, 0xFF, 1], // Too long a number
            &[1, 1, 0, 1, 0xFF, 0xFF, 3, 1], // Past the last room
        ] {
            assert_eq!(Rooms::from_bytes(bytes), None, "{bytes:?}");
        }
    }
}
