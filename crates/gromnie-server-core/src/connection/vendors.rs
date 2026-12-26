//! Showing the client what a vendor has, and buying it.
//!
//! This is what retail servers sent in January 2017. In the captures from
//! WintersEbb, they sent it 243 times that asheron-rs can read.

use std::io::Cursor;

use asheron_rs::enums::{GameEvent, PropertyInt, Sound, WeenieError};
use asheron_rs::gameactions::VendorBuy;
use asheron_rs::gameevents::{CommunicationTransientString, VendorVendorInfo};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{ItemProfile, ItemProfileTypeNeg1, ObjectId, PackableList, VendorProfile};

use super::Connection;
use super::items::{Place, container_type, describe, total_burden, total_coins};
use crate::items::deals::NoDeal;
use crate::items::{Item, Stack};
use crate::protocol;
use crate::vendors::{Good, Shop};
use crate::world::Used;

const CANNOT_BUY: &str = "You can't buy that.";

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

    /// Buy something. The client doesn't let the player use anything until it's
    /// told that this is over, so there's always an answer.
    pub(super) async fn handle_buy(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        if !self.has_character() {
            return Vec::new();
        }
        let request = VendorBuy::read(&mut Cursor::new(action_data)).ok();
        if request.is_none() {
            self.log(&format!("UNPARSEABLE_BUY size={}", action_data.len()));
        }
        let bought = if self.flow.item_moves.allow((self.now_fn)(), "") {
            match request {
                Some(request) => self.buy(&request).await,
                None => Err(CANNOT_BUY),
            }
        } else {
            Err("You're too busy. Try again in a moment.")
        };
        bought.unwrap_or_else(|reason| self.refuse_deal(reason))
    }

    /// Returns what the client is told, or what to tell the player if it isn't
    /// possible.
    async fn buy(&mut self, request: &VendorBuy) -> Result<Vec<Vec<u8>>, &'static str> {
        let ObjectId(vendor) = request.object_id;
        let found = self.presence.as_ref().and_then(|p| p.use_object(vendor));
        let npc = match found {
            Some(Used::Npc(npc)) => npc,
            Some(Used::TooFar) => return Err("You're too far away."),
            _ => return Err(CANNOT_BUY),
        };
        let shop = npc.shop.as_ref().ok_or(CANNOT_BUY)?;
        let wanted = request.items.list.iter().map(|item| {
            // In the captures, clients only sent IDs and amounts. The upper bits of
            // the amount say so.
            let ItemProfile::Type0(item) = item else {
                return None;
            };
            let mut goods = shop.goods.iter();
            let good = goods.find(|good| good.id == item.object_id.0)?;
            Some((good.definition.clone(), item.packed_amount))
        });
        let wanted: Option<Vec<_>> = wanted.collect();
        let wanted = wanted.ok_or(CANNOT_BUY)?;

        let (character_id, name) = self.actor_identity();
        let inventory = self.load_items(character_id).await.ok_or(CANNOT_BUY)?;
        let purchase = inventory.buy(shop.sell_rate, &wanted);
        let mut purchase = purchase.map_err(|reason| match reason {
            NoDeal::BadRequest => CANNOT_BUY,
            NoDeal::TooExpensive => "You don't have enough pyreals.",
            NoDeal::NoRoom => "You don't have enough room in your main pack to buy that.",
        })?;
        // The IDs don't matter yet.
        let after = purchase.after(&inventory, &vec![0; purchase.bought.len()]);
        let burden = total_burden(after.iter());
        let max_burden = self.max_burden(character_id).await;
        if burden > max_burden.map_err(|_| CANNOT_BUY)? {
            // As in ACE
            return Err("You are too encumbered to buy that!");
        }
        let moved = match self.store.make_deal(character_id, &purchase.deal).await {
            Ok(Some(moved)) => moved,
            Ok(None) => {
                self.log(&format!("OUTDATED_PURCHASE of {character_id}"));
                return Err(CANNOT_BUY);
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR make_deal({character_id}): {err}"));
                return Err(CANNOT_BUY);
            }
        };
        for (item, id) in purchase.bought.iter_mut().zip(moved.new_ids) {
            item.id = id;
        }
        let sum = |items: &[Item]| {
            let items = items
                .iter()
                .map(|item| (item.stack.class(), item.stack.amount));
            items.collect::<Vec<_>>()
        };
        self.log(&format!(
            "Purchase of {name} ({character_id}) from 0x{vendor:08X}: {:?}, left of the coins: {:?}",
            sum(&purchase.bought),
            sum(&purchase.paid),
        ));

        let mut outputs = self.build_item_total(PropertyInt::CoinValue, total_coins(&after));
        for coins in &purchase.paid {
            outputs.extend(match coins.stack.amount {
                0 => self.build_item_gone(coins.id),
                _ => self.build_stack_size(coins),
            });
        }
        outputs.extend(self.build_sound(Sound::PickUpItem));
        if burden != total_burden(inventory.items().iter()) {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        for item in &purchase.bought {
            let kind = container_type(item);
            outputs.extend(self.build_item_position(item.id, character_id, 0, kind));
            outputs.extend(self.build_objects(
                character_id,
                &inventory,
                std::slice::from_ref(item),
            ));
        }
        // Retail did this too. It empties the client's list of what to buy.
        outputs.extend(self.build_shop(vendor, shop));
        outputs.extend(self.build_use_done(WeenieError::None));
        Ok(outputs)
    }

    /// Answer a request to sell something, which isn't possible yet.
    ///
    /// TODO: Do it instead.
    pub(super) fn refuse_sale(&mut self) -> Vec<Vec<u8>> {
        if !self.has_character() {
            return Vec::new();
        }
        self.refuse_deal("You can't sell anything yet.")
    }

    /// When retail servers refused a sale, they sent the same three messages, also
    /// without an error.
    fn refuse_deal(&mut self, message: &str) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let reason = protocol::encode_message(&CommunicationTransientString {
            message: message.into(),
        });
        let event = GameEvent::CommunicationTransientString as u32;
        let mut outputs = self.build_ordered_game_event(character_id, event, &reason);
        outputs.extend(self.build_item_refusal(character_id, WeenieError::None));
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }
}
