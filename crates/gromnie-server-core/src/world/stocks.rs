//! What players sold to vendors, who sell it again.
//!
//! It's in the store, see `items::stock`. The world only knows what the windows showed last,
//! so that players can examine it, and when it was last time to clear it.
//!
//! In the captures, everything that players had sold to a vendor was gone at once, about every
//! 300 seconds (298 to 311), if the vendor had more than about 100 wares, its own included: the most
//! that stayed were 96, and the fewest that went 106. That's a conclusion. Two cases don't
//! fit: one vendor lost all 41 when it had only 54 wares in all, and another only the oldest 8 of 23.
//! Here, it's the same clock for all vendors, and it only matters when someone uses the vendor.
//!
//! After a restart, vendors only have their own wares.

use std::collections::BTreeMap;

use super::World;
use crate::items::Stack;
use crate::items::stock::Ware;

/// How often vendors clear what players sold them, in seconds.
const CLEARS_EVERY: f64 = 300.0;
/// With more wares than this, its own included, a vendor clears it.
const MAX_WARES: usize = 100;

/// Which of the times between two clearings it is.
fn round(now: f64) -> f64 {
    (now / CLEARS_EVERY).floor()
}

struct Stock {
    round: f64,
    wares: Vec<Ware>,
}

/// What each vendor has that someone used since the server started.
#[derive(Default)]
pub(super) struct Stocks(BTreeMap<u32, Stock>);

impl Stocks {
    /// The ware that a vendor's window shows with this ID.
    pub(super) fn ware(&self, vendor: u32, id: u32) -> Option<Stack> {
        let mut wares = self.0.get(&vendor)?.wares.iter();
        let ware = wares.find(|ware| ware.shown.id == id)?;
        Some(ware.shown.stack.clone())
    }
}

impl World {
    /// Whether a vendor has to clear what players sold it, before anyone sees or buys
    /// anything. It has these `wares` of them, and that many of its `own`. If the clock was set
    /// back, that's also another round.
    pub(crate) fn clears_stock(&self, now: f64, vendor: u32, own: usize, wares: usize) -> bool {
        match self.lock().stocks.0.get(&vendor) {
            // Something can be left from before a restart.
            None => true,
            Some(stock) => stock.round != round(now) && own + wares > MAX_WARES,
        }
    }

    /// Someone bought from a vendor, or sold to it, so it has these wares of players now. It
    /// doesn't matter if it's another round by now: that's for the next one who uses it.
    pub(crate) fn change_stock(&self, vendor: u32, wares: Vec<Ware>) {
        if let Some(stock) = self.lock().stocks.0.get_mut(&vendor) {
            stock.wares = wares;
        }
    }

    /// A vendor has exactly these wares of players at this time, when it was cleared if it had to be.
    pub(crate) fn has_stock(&self, now: f64, vendor: u32, wares: Vec<Ware>) {
        let round = round(now);
        self.lock().stocks.0.insert(vendor, Stock { round, wares });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendors_clear_a_large_stock_every_300_seconds() {
        let world = World::default();
        let clears = |now, wares| world.clears_stock(now, 7, 53, wares);
        assert!(clears(1000.0, 0), "after a restart");
        world.has_stock(1000.0, 7, Vec::new());
        // 900 to 1200 is one round.
        assert!(!clears(1199.0, 48));
        assert!(clears(1200.0, 48));
        assert!(!clears(1200.0, 47));
        world.has_stock(1200.0, 7, Vec::new());
        assert!(!clears(1200.0, 48));
        // The clock was set back.
        assert!(clears(300.0, 48));
        assert!(!clears(300.0, 47));
    }
}
