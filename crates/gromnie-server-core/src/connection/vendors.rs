//! Showing the client what a vendor has.
//!
//! This is what retail servers sent in January 2017. In the captures from
//! WintersEbb, they sent it 243 times that asheron-rs can read.

use asheron_rs::enums::GameEvent;
use asheron_rs::gameevents::VendorVendorInfo;
use asheron_rs::types::{ItemProfile, ItemProfileTypeNeg1, ObjectId, PackableList, VendorProfile};

use super::Connection;
use super::items::{Place, describe};
use crate::items::{Item, Stack};
use crate::protocol;
use crate::vendors::{Good, Shop};

/// The amount of what a vendor never runs out of, as retail sent it for nearly
/// all goods. The upper 8 bits also say that a `PublicWeenieDesc` follows.
const UNLIMITED: u32 = u32::MAX;

fn profile(good: &Good, vendor: u32) -> ItemProfile {
    // One of it, as the client works out what more of them cost.
    let one = Item {
        id: good.id,
        stack: Stack {
            definition: good.definition.clone(),
            amount: 1,
        },
        container: 0,
        place: 0,
    };
    ItemProfile::TypeNeg1(ItemProfileTypeNeg1 {
        packed_amount: UNLIMITED,
        object_id: ObjectId(good.id),
        weenie_description: describe(&one, Place::In(vendor), 0).weenie_description,
    })
}

fn describe_shop(vendor: u32, shop: &Shop) -> VendorVendorInfo {
    let goods: Vec<_> = shop
        .goods
        .iter()
        .map(|good| profile(good, vendor))
        .collect();
    VendorVendorInfo {
        object_id: ObjectId(vendor),
        profile: VendorProfile {
            categories: shop.kinds,
            min_value: shop.min_value,
            max_value: shop.max_value,
            // The same for every vendor in the captures.
            deals_magic: true,
            buy_price: shop.buy_rate,
            sell_price: shop.sell_rate,
            // These are for vendors that don't take pyreals.
            currency_id: 0,
            currency_amount: 0,
            currency_name: String::new(),
        },
        items: PackableList {
            count: goods.len() as u32,
            list: goods,
        },
    }
}

impl Connection {
    /// Open the window with what a vendor sells.
    pub(super) fn build_shop(&mut self, vendor: u32, shop: &Shop) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&describe_shop(vendor, shop));
        self.build_ordered_game_event(character_id, GameEvent::VendorVendorInfo as u32, &payload)
    }
}
