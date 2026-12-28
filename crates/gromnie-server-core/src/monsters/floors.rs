//! The pieces of floor that monsters in dungeons keep to.
//!
//! The server doesn't know where walls are. So each piece is a rectangle of flat floor without
//! any walls in it, and every straight way inside of one stays clear of them. A piece can lie
//! in several rooms, as clients have to know which one a monster is in: it has a tile for each.

use serde::Deserialize;

use crate::movement::Position;

/// How many tiles a floor can have.
const MAX_TILES: usize = 64;
/// How far outside of its floor something still counts as on it, in meters. Positions are
/// rounded.
const EDGE: f32 = 0.01;
/// How much of a floor can be covered twice or not at all, in square meters, as numbers are
/// rounded.
const ROUNDING: f64 = 0.01;
/// How much higher or lower someone on the same floor can be, in meters: they may jump. In
/// the Cave of Alabree, the next floor is 6 m higher, and this is half of that.
const MAX_STEP: f32 = 3.0;

/// The part of a floor in one room, as it's stored: a row of `monster_floors`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TileRecord {
    /// The landblock in the upper half, and the room in the lower one.
    pub cell: u32,
    /// Its sides, in meters from the landblock's southwest corner.
    pub west: f32,
    pub south: f32,
    pub east: f32,
    pub north: f32,
}

impl TileRecord {
    /// How much of this lies in `other` too, in square meters.
    fn shares(&self, other: &Self) -> f64 {
        let wide = self.east.min(other.east) - self.west.max(other.west);
        let long = self.north.min(other.north) - self.south.max(other.south);
        f64::from(wide.max(0.0)) * f64::from(long.max(0.0))
    }

    fn has(&self, [x, y]: [f32; 2]) -> bool {
        (self.west..=self.east).contains(&x) && (self.south..=self.north).contains(&y)
    }
}

/// A rectangle of flat floor.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Floor {
    tiles: Vec<TileRecord>,
    /// The sides of all tiles together.
    whole: TileRecord,
    /// How high the monster stands on it.
    height: f32,
}

impl Floor {
    /// The floor around a monster's home. `None` if that's somewhere else, or if the tiles
    /// aren't a rectangle in a dungeon, without holes.
    pub(crate) fn around(home: &Position, tiles: Vec<TileRecord>) -> Option<Self> {
        let mut whole = tiles.first()?.clone();
        for tile in &tiles {
            whole.west = whole.west.min(tile.west);
            whole.south = whole.south.min(tile.south);
            whole.east = whole.east.max(tile.east);
            whole.north = whole.north.max(tile.north);
        }
        let is_real = |tile: &TileRecord| {
            let sides = [tile.west, tile.south, tile.east, tile.north];
            sides.iter().all(|side| side.is_finite())
                && tile.west < tile.east
                && tile.south < tile.north
                && tile.cell >> 16 == home.cell >> 16
        };
        let covered: f64 = tiles.iter().map(|tile| tile.shares(tile)).sum();
        let pairs = tiles.iter().enumerate();
        let twice = pairs.flat_map(|(i, one)| tiles[i + 1..].iter().map(|it| one.shares(it)));
        let twice: f64 = twice.sum();
        let fits = home.is_indoors()
            && tiles.len() <= MAX_TILES
            && tiles.iter().all(is_real)
            && twice <= ROUNDING
            && (whole.shares(&whole) - covered).abs() <= ROUNDING;
        let floor = Self {
            tiles,
            whole,
            height: home.origin[2],
        };
        (fits && floor.has(home) && floor.put(*home).cell == home.cell).then_some(floor)
    }

    /// Whether someone at this place is on it, or jumps there.
    pub(crate) fn has(&self, there: &Position) -> bool {
        self.has_room_at(there, -EDGE)
    }

    /// Whether something this wide from the middle has room at this place.
    pub(crate) fn has_room_at(&self, there: &Position, radius: f32) -> bool {
        let ([x, y, z], whole) = (there.origin, &self.whole);
        there.is_indoors()
            && there.cell >> 16 == whole.cell >> 16
            && (z - self.height).abs() <= MAX_STEP
            && (whole.west + radius..=whole.east - radius).contains(&x)
            && (whole.south + radius..=whole.north - radius).contains(&y)
    }

    /// The same place on this floor, in the room that it's in.
    pub(crate) fn put(&self, mut there: Position) -> Position {
        let ([x, y, _], whole) = (there.origin, &self.whole);
        let inside = [
            x.clamp(whole.west, whole.east),
            y.clamp(whole.south, whole.north),
        ];
        there.origin[2] = self.height;
        if let Some(tile) = self.tiles.iter().find(|tile| tile.has(inside)) {
            there.cell = tile.cell;
        }
        there
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(room: u32, [west, south, east, north]: [f32; 4]) -> TileRecord {
        TileRecord {
            cell: 0x0162_0000 | room,
            west,
            south,
            east,
            north,
        }
    }

    /// Two rooms side by side, and a third one along both.
    fn tiles() -> Vec<TileRecord> {
        vec![
            tile(0x100, [0.0, -10.0, 5.0, 0.0]),
            tile(0x101, [5.0, -10.0, 10.0, 0.0]),
            tile(0x102, [0.0, -14.0, 10.0, -10.0]),
        ]
    }

    fn at(cell: u32, origin: [f32; 3]) -> Position {
        Position::new(cell, origin, [1.0, 0.0, 0.0, 0.0]).unwrap()
    }

    fn home() -> Position {
        at(0x0162_0100, [2.0, -5.0, 6.0])
    }

    #[test]
    fn a_floor_is_one_rectangle_around_a_home_in_a_dungeon() {
        assert!(Floor::around(&home(), tiles()).is_some());
        let changes: [fn(&mut Vec<TileRecord>); 9] = [
            |tiles| tiles.clear(),
            |tiles| tiles.truncate(2), // Then the next one leaves a corner open
            |tiles| tiles[1].east = 9.0,
            |tiles| tiles[1].west = 4.0, // In two rooms at once
            |tiles| tiles[1].cell = 0x0163_0101,
            |tiles| tiles[1].north = f32::NAN,
            |tiles| (tiles[1].west, tiles[1].east) = (10.0, 5.0),
            |tiles| tiles[0].cell = 0x0162_0103, // Not the home's
            |tiles| *tiles = vec![tiles[0].clone(); MAX_TILES + 1],
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut tiles = tiles();
            change(&mut tiles);
            if i == 1 {
                tiles.push(tile(0x102, [0.0, -14.0, 5.0, -10.0]));
            }
            assert_eq!(Floor::around(&home(), tiles), None, "change {i}");
        }
        let elsewhere = at(0x0162_0100, [12.0, -5.0, 6.0]);
        assert_eq!(Floor::around(&elsewhere, tiles()), None);
        let mut outdoors = tiles();
        outdoors.iter_mut().for_each(|tile| tile.south = 0.0);
        outdoors.iter_mut().for_each(|tile| tile.north = 10.0);
        outdoors.truncate(2);
        let yard = at(0x0162_0001, [2.0, 5.0, 6.0]);
        outdoors[0].cell = yard.cell;
        assert_eq!(Floor::around(&yard, outdoors), None);
    }

    #[test]
    fn only_those_inside_of_its_sides_and_at_its_height_are_on_a_floor() {
        let floor = Floor::around(&home(), tiles()).unwrap();
        let has = |place| floor.has(&at(0x0162_0100, place));
        // In whatever room their client says that they are
        assert!(has([9.9, -13.9, 6.0]));
        assert!(has([10.005, 0.005, 6.0]));
        assert!(has([5.0, -5.0, 8.5]));
        assert!(!has([10.1, -5.0, 6.0]));
        assert!(!has([5.0, 0.1, 6.0]));
        assert!(!has([5.0, -5.0, 12.0]));
        assert!(!has([5.0, -5.0, 0.0]));
        assert!(!floor.has(&at(0x0163_0100, [5.0, -5.0, 6.0])));
        assert!(!floor.has(&at(0x0162_0001, [5.0, 0.0, 6.0])));
    }

    #[test]
    fn something_wide_needs_more_room() {
        let floor = Floor::around(&home(), tiles()).unwrap();
        let has_room = |place| floor.has_room_at(&at(0x0162_0100, place), 0.8);
        assert!(has_room([0.9, -0.9, 6.0]));
        // Between two of its rooms
        assert!(has_room([5.0, -10.0, 6.0]));
        assert!(!has_room([0.7, -0.9, 6.0]));
        assert!(!has_room([0.9, -0.7, 6.0]));
    }

    #[test]
    fn a_place_on_a_floor_is_in_its_room() {
        let floor = Floor::around(&home(), tiles()).unwrap();
        let put = |place| {
            let put = floor.put(at(0x0162_0100, place));
            (put.cell & 0xFFFF, put.origin[2])
        };
        assert_eq!(put([4.9, -5.0, 6.0]), (0x100, 6.0));
        assert_eq!(put([5.1, -5.0, 6.5]), (0x101, 6.0));
        assert_eq!(put([10.005, -13.0, 5.5]), (0x102, 6.0));
    }
}
