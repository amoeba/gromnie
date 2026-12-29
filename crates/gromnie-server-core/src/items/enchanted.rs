//! Spells that someone cast on an item, and when they run out.
//!
//! In the captures of January 2017, their time went by while the item's owner was in the world.
//! They don't show what happens to it otherwise, so the rest is from ACE at commit 5929bee, where
//! it belongs to the item (`EnchantmentManager.HeartBeat`): it goes on with the next owner, on
//! the ground, and in chests, hooks and corpses (`Container_Tick.cs`). ACE stops it there while
//! the landblock isn't loaded. There's nothing like that here, so it always goes on.
//!
//! They're stored with the item: see `own`.

use crate::enchantments::{Change, Enchantment, Enchantments, FIRST_LAYER, Standing};

/// What the time is for an item when it gets another owner, or none.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Time {
    /// How many seconds its owner has been played.
    pub(crate) age: u32,
    /// The clock, in seconds.
    pub(crate) now: u32,
}

/// At least one spell.
#[derive(Clone, Debug, PartialEq)]
pub struct Enchanted {
    /// Their ends are as in `Enchantment::until` if someone carries the item, and otherwise by
    /// the clock.
    spells: Vec<Enchantment>,
    is_carried: bool,
}

impl Enchanted {
    /// `None` if there are none.
    fn new(spells: Vec<Enchantment>, is_carried: bool) -> Option<Self> {
        (!spells.is_empty()).then_some(Self { spells, is_carried })
    }

    /// Read what `text` wrote. `None` if it makes no sense.
    pub(super) fn parse(text: &str, is_carried: bool) -> Option<Self> {
        let spells: Option<Vec<_>> = text.split('+').map(parse_spell).collect();
        Self::new(spells?, is_carried)
    }

    /// The spells with a plus sign between them, and commas between the numbers of each.
    pub(super) fn text(&self) -> String {
        let spells = self.spells.iter().map(|it| {
            let Change { kind, key, points } = it.change;
            let (spell, category, power, caster) = (it.spell, it.category, it.power, it.caster);
            let (duration, until) = (it.duration, it.until.unwrap_or_default());
            format!("{spell},{category},{power},{caster},{duration},{until},{kind},{key},{points}")
        });
        spells.collect::<Vec<_>>().join("+")
    }

    pub(super) fn is_carried(&self) -> bool {
        self.is_carried
    }

    /// Someone has the item now, or still has it. `None` if no spell is left.
    pub(super) fn begun(self, time: Time) -> Option<Self> {
        match self.is_carried {
            true => Some(self),
            false => self.moved(time.now, time.age, true),
        }
    }

    /// Nobody carries the item anymore. `None` if no spell is left.
    pub(super) fn stopped(self, time: Time) -> Option<Self> {
        match self.is_carried {
            true => self.moved(time.age, time.now, false),
            false => Some(self),
        }
    }

    /// What's left at `from` is left at `to`.
    fn moved(&self, from: u32, to: u32, is_carried: bool) -> Option<Self> {
        // The clock can have been set back, but nothing lasts longer than when it began.
        let left = |it: &Enchantment| it.until?.checked_sub(from).filter(|left| *left > 0);
        let spells = self.spells.iter().filter_map(|it| {
            Some(Enchantment {
                until: Some(to.saturating_add(left(it)?.min(it.duration))),
                ..it.clone()
            })
        });
        Self::new(spells.collect(), is_carried)
    }

    /// Those that didn't run out, for an owner who has been played for `time` seconds, or at that
    /// time if nobody carries the item.
    pub(crate) fn at(&self, time: u32) -> Vec<Enchantment> {
        let there = self.spells.iter().filter(|it| it.is_there(time));
        there.cloned().collect()
    }

    /// The numbers of the spells that ran out after `from` seconds, and until `to`.
    pub(crate) fn ended(&self, from: u32, to: u32) -> Vec<u16> {
        let spells = self.spells.iter().filter(|_| self.is_carried);
        let ended = spells.filter(|it| it.until.is_some_and(|until| from < until && until <= to));
        ended.map(|it| it.spell).collect()
    }

    /// When the next spell runs out after `from`, as for the owner's age.
    pub(crate) fn next_end(&self, from: u32) -> Option<u32> {
        let ends = self.spells.iter().filter(|_| self.is_carried);
        let ends = ends.filter_map(|it| it.until);
        ends.filter(|until| *until > from).min()
    }

    /// The `old` spells of an item with a new one, and how that gets along with these and with
    /// those that the item has itself, `own`. The time is as for `at`.
    ///
    /// Spells that can't work again, because a stronger or newer one lasts longer, are gone then.
    /// So nobody can fill the store by casting more and more of them.
    pub(crate) fn add(
        old: Option<&Self>,
        new: Enchantment,
        own: Vec<Enchantment>,
        time: u32,
        is_carried: bool,
    ) -> (Self, Standing) {
        let old = old.map_or(Vec::new(), |old| old.at(time));
        let mut all = Enchantments::of_item(old, own);
        let standing = all.add_to_thing(new);
        let cast = all.cast();
        let is_useless = |(index, it): (usize, &Enchantment)| {
            cast.iter().enumerate().any(|(other_index, other)| {
                let is_better = (other.power, other_index) > (it.power, index);
                other.category == it.category && is_better && other.until >= it.until
            })
        };
        let left = cast.iter().enumerate().filter(|it| !is_useless(*it));
        // Clients aren't told about layers of these.
        let spells = left.map(|(_, it)| Enchantment {
            layer: FIRST_LAYER,
            ..it.clone()
        });
        let spells = spells.collect();
        (Self { spells, is_carried }, standing)
    }
}

fn parse_spell(text: &str) -> Option<Enchantment> {
    let mut numbers = text.split(',');
    let spell = Enchantment {
        spell: numbers.next()?.parse().ok()?,
        layer: FIRST_LAYER,
        category: numbers.next()?.parse().ok()?,
        power: numbers.next()?.parse().ok()?,
        caster: numbers.next()?.parse().ok()?,
        duration: numbers.next()?.parse().ok()?,
        until: Some(numbers.next()?.parse().ok()?),
        early: 0,
        caster_name: None,
        change: Change {
            kind: numbers.next()?.parse().ok()?,
            key: numbers.next()?.parse().ok()?,
            points: numbers.next()?.parse().ok()?,
        },
    };
    let is_whole = numbers.next().is_none() && spell.change.points.is_finite();
    is_whole.then_some(spell)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spells::temporary;

    fn spell(id: u16, caster: u32, power: u32, age: u32) -> Enchantment {
        let spell = temporary().into_iter().find(|it| it.id == 51).unwrap();
        Enchantment {
            spell: id,
            power,
            ..Enchantment::cast(&spell, caster, age)
        }
    }

    fn with(old: Option<&Enchanted>, new: Enchantment, age: u32) -> Enchanted {
        Enchanted::add(old, new, Vec::new(), age, true).0
    }

    fn left(it: &Enchanted, age: u32) -> Vec<u16> {
        it.at(age).iter().map(|it| it.spell).collect()
    }

    #[test]
    fn the_time_goes_on_with_the_next_owner() {
        let cast = with(None, spell(51, 1, 1, 500), 500);
        assert_eq!(left(&cast, 2299), [51]);
        assert_eq!(left(&cast, 2300), [0; 0]);
        let time = |age, now| Time { age, now };
        let stopped = cast.clone().stopped(time(1500, 70_000)).unwrap();
        assert_eq!(left(&stopped, 70_799), [51], "800 seconds by the clock");
        assert_eq!(left(&stopped, 70_800), [0; 0]);
        assert_eq!(
            stopped.clone().stopped(time(9999, 1)),
            Some(stopped.clone())
        );
        assert_eq!(stopped.clone().begun(time(9000, 70_800)), None);
        let next = stopped.clone().begun(time(9000, 70_300)).unwrap();
        assert_eq!(next.clone().begun(time(50, 1)), Some(next.clone()));
        assert_eq!((left(&next, 9499), left(&next, 9500)), (vec![51], vec![]));
        assert_eq!((next.next_end(0), next.next_end(9500)), (Some(9500), None));
        assert_eq!(next.ended(9499, 9500), [51]);
        assert_eq!(next.ended(9500, 9600), [0; 0]);
        assert_eq!(cast.stopped(time(2300, 70_000)), None);
        // The clock was set back.
        let next = stopped.begun(time(10, 0)).unwrap();
        assert_eq!(next.next_end(0), Some(1810));
    }

    #[test]
    fn spells_are_read_as_they_were_written() {
        let bane = temporary().into_iter().find(|it| it.id == 37).unwrap();
        let both = with(None, spell(51, 0x5000_0001, 1, 500), 500);
        let both = with(Some(&both), Enchantment::cast(&bane, 2, 600), 600);
        let text = "51,160,1,1342177281,1800,2300,36868,28,20+37,174,1,2,1800,2400,36872,13,0.111";
        assert_eq!(both.text(), text);
        assert_eq!(Enchanted::parse(text, true), Some(both));
    }

    #[test]
    fn only_spells_that_can_work_again_stay() {
        // A stronger one that ends first
        let mut both = with(None, spell(1482, 1, 50, 0), 0);
        both = with(Some(&both), spell(51, 1, 1, 100), 100);
        assert_eq!(left(&both, 100), [1482, 51]);
        assert_eq!(left(&both, 1850), [51]);
        // Now the weaker one ends first.
        both = with(Some(&both), spell(1482, 1, 50, 200), 200);
        assert_eq!(left(&both, 200), [1482]);
        // The same from many others
        for caster in 2..100 {
            both = with(
                Some(&both),
                spell(1482, caster, 50, 200 + caster),
                200 + caster,
            );
        }
        assert_eq!(left(&both, 300), [1482]);
    }
}
