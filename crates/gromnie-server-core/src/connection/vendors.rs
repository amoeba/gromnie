//! Showing the client what a vendor has, buying it, and selling to the vendor.
//!
//! This is what retail servers sent in January 2017. In the captures from
//! WintersEbb, they sent it 243 times that asheron-rs can read.

use std::io::Cursor;
use std::iter;
use std::sync::Arc;

use asheron_rs::enums::{
    ChatFragmentType, ContainerProperties, GameEvent, PropertyInt, Sound, WeenieError,
};
use asheron_rs::gameactions::{VendorBuy, VendorSell};
use asheron_rs::gameevents::{CommunicationTransientString, VendorVendorInfo};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{ItemProfile, ItemProfileTypeNeg1, ObjectId, PackableList, VendorProfile};

use super::Connection;
use super::items::{Load, Place, container_type, describe, total_burden};
use super::kills::RETRY_AFTER;
use crate::items::deals::{Exchange, NoDeal, PYREAL, Unsold};
use crate::items::definitions::by_class;
use crate::items::moves::Inventory;
use crate::items::stock::Ware;
use crate::items::store::Moved;
use crate::items::{Definition, Item, Move, Stack, is_item_id};
use crate::npcs::Npc;
use crate::protocol;
use crate::spells::{SpellEffect, SpellRecord};
use crate::vendors::{Good, Shop};
use crate::world::character_locks::CharacterLocks;
use crate::world::{Presence, Used};

const CANNOT_BUY: &str = "You can't buy that.";
const CANNOT_SELL: &str = "You can't sell that.";
/// No capture shows this. It's what the client says itself, if it knows.
const TOO_EXPENSIVE: &str = "You don't have enough money";

/// Why a player can't buy or sell something.
enum Refused {
    /// The texts that the player reads
    Because(Vec<&'static str>),
    /// It makes no sense, or something went wrong that's in the log.
    Impossible,
}

impl Refused {
    fn because(reason: &'static str) -> Self {
        Self::Because(vec![reason])
    }
}

/// What the player reads about an item that a vendor doesn't take.
///
/// The first two are retail's. In the captures, items that say when examined that they can't
/// be sold got the first one: 49 of 49. The second one was for what isn't among the
/// vendor's kinds, or has no value: 20 of 20. They don't show the other two cases, nor
/// a value that's too low or too high for the vendor.
fn describe_unsold(reason: Unsold) -> &'static str {
    match reason {
        Unsold::NotForSale => "This item cannot be sold.",
        Unsold::Unwanted => "The item is unsellable.",
        Unsold::Kept => "You can't sell what you offer in a trade.",
        Unsold::NotEmpty => "You can't sell a pack that isn't empty.",
    }
}

type Items = PackableList<ItemProfile>;

/// The IDs and amounts that a client sent. In the captures, clients sent nothing
/// else. The upper bits of the amount say so.
fn wanted(items: &Items) -> Option<Vec<(u32, u32)>> {
    let items = items.list.iter().map(|item| match item {
        ItemProfile::Type0(item) => {
            Some((item.object_id.0, u32::try_from(item.packed_amount).ok()?))
        }
        _ => None,
    });
    items.collect()
}

/// The amount of what a vendor never runs out of, as retail sent it for nearly
/// all goods. The upper 8 bits also say that a `PublicWeenieDesc` follows.
const UNLIMITED: i32 = -1;

/// The most of one thing that the window can show, as retail sent amounts in 24 bits. All of
/// them set is `UNLIMITED`.
const MOST: u32 = 0x00FF_FFFE;

/// Something that a player sold. It's shown as it is, so with the value of all in its stack, and next
/// to it how many there are in all. In the captures, that was 40, 20 in a stack, for Mana Tonics that
/// were sold as two stacks.
fn resold_profile(ware: &Ware, vendor: u32) -> ItemProfile {
    let amount = ware.amount().min(MOST);
    ItemProfile::TypeNeg1(ItemProfileTypeNeg1 {
        // The upper 8 bits are those of `UNLIMITED`.
        packed_amount: (amount | !0x00FF_FFFF) as i32,
        object_id: ObjectId(ware.shown.id),
        weenie_description: describe(&ware.shown, Place::In(vendor), 0).weenie_description,
    })
}

fn profile(good: &Good, vendor: u32) -> ItemProfile {
    // One of it, as the client works out what more of them cost.
    let one = Item {
        id: good.id,
        stack: Stack {
            definition: good.definition.clone(),
            amount: 1,
            uses: None,
            own: None,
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

/// Its own wares come first, as in 1,286 of 1,290 captured windows. `held` is how much the player has
/// of what the vendor takes instead of pyreals.
fn describe_shop(vendor: u32, shop: &Shop, held: u32, resold: &[Ware]) -> VendorVendorInfo {
    let goods = shop.goods.iter().map(|good| profile(good, vendor));
    let resold = resold.iter().map(|ware| resold_profile(ware, vendor));
    let goods: Vec<_> = goods.chain(resold).collect();
    let currency = shop.currency.as_ref();
    let currency_name = currency.map(|it| it.plural.as_ref().unwrap_or(&it.name));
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
            // All of them are empty for pyreals.
            currency_id: currency.map_or(0, |it| it.class),
            currency_amount: held,
            currency_name: currency_name.cloned().unwrap_or_default(),
        },
        items: PackableList {
            count: goods.len() as u32,
            list: goods,
        },
    }
}

impl Connection {
    /// Show the window with what a vendor sells, also what players sold to it. In the captures,
    /// others who had the window open got no new one: 616 times, and 2 aren't clear.
    ///
    /// The client takes the price of its last purchase off `held`, until the player chooses a tab or
    /// sells something, or the window opens again. So after a purchase, that's the number from before
    /// it, as in all 13 captured purchases from Ianto. After a sale, it's what's left.
    /// After a refusal, the client shows too few until then, but it checks the price and the room
    /// itself before it asks.
    fn build_shop(&mut self, vendor: u32, shop: &Shop, held: u32, resold: &[Ware]) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = protocol::encode_message(&describe_shop(vendor, shop, held, resold));
        self.build_ordered_game_event(character_id, GameEvent::VendorVendorInfo as u32, &payload)
    }

    /// How much there is among these items of what the vendor takes instead of pyreals, without what
    /// the player is about to trade away.
    fn held(&self, shop: &Shop, items: &[Item]) -> u32 {
        let Some(currency) = &shop.currency else {
            return 0;
        };
        let items = items.iter().filter(|item| {
            item.stack.class() == currency.class && item.is_carried() && !self.is_traded(item.id)
        });
        items.map(|item| u32::from(item.stack.amount)).sum()
    }

    /// Open the window of a vendor. If the store fails, it only has the vendor's own wares, and shows
    /// that the player has nothing to pay with, unless that's pyreals.
    pub(super) async fn open_shop(&mut self, vendor: &Npc) -> Vec<Vec<u8>> {
        let Some(shop) = &vendor.shop else {
            return Vec::new();
        };
        let mut dealing = Inventory::default();
        let mut held = 0;
        if let Some(locks) = self.lock_items(Some(vendor.id)).await {
            self.visit(&locks, vendor, None, &mut dealing).await;
            if shop.currency.is_some() {
                let (character_id, _) = self.actor_identity();
                let inventory = self.load_items(character_id).await;
                held = inventory.map_or(0, |it| self.held(shop, it.items()));
            }
        }
        self.build_shop(vendor.id, shop, held, &dealing.wares())
    }

    /// Have the inventory `deal_with` this vendor, who clears what players sold it first, if it's
    /// time. The locks are those of the player and the vendor, from `lock_items`: nobody else buys,
    /// sells or clears anything there meanwhile, or writes on what they have. For a sale, `seller` is
    /// the player. Returns nothing if the store fails.
    async fn visit(
        &self,
        _locks: &CharacterLocks,
        vendor: &Npc,
        seller: Option<u32>,
        inventory: &mut Inventory,
    ) -> Option<()> {
        let id = vendor.id;
        let goods = &vendor.shop.as_ref()?.goods;
        let goods: Vec<u32> = goods.iter().map(|good| good.definition.class).collect();
        let now = (self.now_fn)();
        let own = goods.len();
        // The store always knows, also if an answer got lost.
        let stock = self.load_items(id).await?;
        let owner = (!stock.records().is_empty()).then_some(id);
        let owners: Vec<u32> = owner.into_iter().chain(seller).collect();
        let written = self.written_items(&owners).await?;
        inventory.deal_with(id, goods.clone(), &stock, &written);
        let wares = inventory.wares();
        if !self.world.clears_stock(now, id, own, wares.len()) {
            self.world.has_stock(now, id, wares);
            return Some(());
        }
        if !stock.records().is_empty() {
            let planned = Move::fill(stock.records().to_vec(), &[]);
            let problem = match self.store.move_items(id, &planned).await {
                Ok(Some(_)) => None,
                Ok(None) => Some(format!("OUTDATED_STOCK of 0x{id:08X}")),
                Err(err) => Some(format!("STORE_ERROR move_items(0x{id:08X}): {err}")),
            };
            if let Some(problem) = problem {
                self.log(&problem);
                // The items are still there, so the world still lets players examine them.
                inventory.deal_with(id, goods, &Inventory::default(), &written);
                return None;
            }
            let count = stock.records().len();
            self.log(&format!("STOCK of 0x{id:08X} cleared: {count} items"));
        }
        inventory.deal_with(id, goods, &Inventory::default(), &written);
        self.world.has_stock(now, id, Vec::new());
        Some(())
    }

    /// Which items of these owners players wrote something on. Nobody may take one of those for
    /// new, so unlike in `load_inscription`, a failure counts.
    async fn written_items(&self, owners: &[u32]) -> Option<Vec<u32>> {
        if owners.is_empty() {
            return Some(Vec::new());
        }
        match self.store.written_items(owners).await {
            Ok(written) => Some(written),
            Err(err) => {
                self.log(&format!("STORE_ERROR written_items({owners:?}): {err}"));
                None
            }
        }
    }

    /// Buy something from a vendor, or sell something. The client doesn't let the
    /// player use anything until it's told that this is over, so there's always an
    /// answer.
    pub(super) async fn handle_deal(&mut self, opcode: u32, action_data: &[u8]) -> Vec<Vec<u8>> {
        if !self.has_character() {
            return Vec::new();
        }
        let mut data = Cursor::new(action_data);
        let is_purchase = opcode == protocol::GAME_ACTION_BUY;
        let (request, impossible) = if is_purchase {
            let request = VendorBuy::read(&mut data).ok();
            (request.map(|buy| (buy.object_id, buy.items)), CANNOT_BUY)
        } else {
            let request = VendorSell::read(&mut data).ok();
            (
                request.map(|sell| (sell.object_id, sell.items)),
                CANNOT_SELL,
            )
        };
        if request.is_none() {
            self.log(&format!(
                "UNPARSEABLE_DEAL opcode=0x{opcode:04x} size={}",
                action_data.len()
            ));
        }
        // Retail named the vendor in all 119 refused sales in the captures. The only purchase
        // that was refused there is in `buy`. For the others, ACE names the player.
        let (about, _) = self.actor_identity();
        let about = match &request {
            Some((ObjectId(vendor), _)) if !is_purchase => *vendor,
            _ => about,
        };
        let done = if !self.is_falling() && self.flow.item_moves.allow((self.now_fn)(), "") {
            match request {
                Some((ObjectId(vendor), items)) if is_purchase => self.buy(vendor, &items).await,
                Some((ObjectId(vendor), items)) => self.sell(vendor, &items).await,
                None => Err(Refused::Impossible),
            }
        } else {
            Err(Refused::because("You're too busy. Try again in a moment."))
        };
        done.unwrap_or_else(|refused| {
            let reasons = match refused {
                Refused::Because(reasons) => reasons,
                Refused::Impossible => vec![impossible],
            };
            self.refuse_deal(about, &reasons)
        })
    }

    /// The vendor with this ID, if the player is close enough.
    fn vendor(&self, id: u32) -> Result<Arc<Npc>, Refused> {
        let found = self.presence.as_ref().and_then(|p| p.use_object(id));
        match found {
            Some(Used::Npc(npc)) if npc.shop.is_some() => Ok(npc),
            Some(Used::TooFar) => Err(Refused::because("You're too far away.")),
            _ => Err(Refused::Impossible),
        }
    }

    async fn buy(&mut self, vendor: u32, items: &Items) -> Result<Vec<Vec<u8>>, Refused> {
        self.vendor(vendor)?;
        let locks = self.lock_items(Some(vendor)).await;
        let locks = locks.ok_or(Refused::Impossible)?;
        // They can have left while they waited.
        let npc = self.vendor(vendor)?;
        // They can die before it's stored.
        let customer = self.presence.as_ref().and_then(|it| it.customer());
        let shop = npc.shop.as_ref().ok_or(Refused::Impossible)?;
        let mut resold = Vec::new();
        let mut wanted_goods = Vec::new();
        for (id, amount) in wanted(items).ok_or(Refused::Impossible)? {
            match shop.goods.iter().find(|good| good.id == id) {
                Some(good) => wanted_goods.push((good.definition.clone(), amount)),
                None if is_item_id(id) => resold.push((id, amount)),
                None => return Err(Refused::Impossible),
            }
        }
        let wanted = wanted_goods;

        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let mut inventory = inventory.ok_or(Refused::Impossible)?;
        // Someone else may be about to get those.
        let ids = inventory.items().iter().map(|item| item.id);
        inventory.keep(ids.filter(|id| self.is_traded(*id)).collect());
        let visited = self.visit(&locks, &npc, None, &mut inventory).await;
        visited.ok_or(Refused::Impossible)?;
        let currency = shop.currency.as_ref().map_or(PYREAL, |it| it.class);
        let held = self.held(shop, inventory.items());
        let mut purchase = match inventory.buy_with(currency, shop.sell_rate, &wanted, &resold) {
            Ok(purchase) => purchase,
            Err(NoDeal::NoRoom) => {
                // Retail's, in the only such capture. The player had carried more before, so it
                // was about room there. It named nobody whom it's about, unlike for sales.
                let reasons = ["You are too encumbered to purchase that!"];
                let mut outputs = self.build_reasons(&reasons);
                outputs.extend(self.build_shop(vendor, shop, held, &inventory.wares()));
                outputs.extend(self.build_use_done(WeenieError::None));
                return Ok(outputs);
            }
            Err(NoDeal::SoldOut) => {
                // Someone else was faster, or the vendor cleared it, since the player saw the window.
                // No capture shows this. ACE leaves such things out without a word. This text and
                // the new window are our own.
                let mut outputs = self.build_reasons(&[CANNOT_BUY]);
                outputs.extend(self.build_shop(vendor, shop, held, &inventory.wares()));
                outputs.extend(self.build_use_done(WeenieError::None));
                return Ok(outputs);
            }
            // As in ACE
            Err(NoDeal::TooMany) => return Err(Refused::because("Invalid amount")),
            Err(NoDeal::TooExpensive) if shop.currency.is_some() => {
                return Err(Refused::because(TOO_EXPENSIVE));
            }
            Err(NoDeal::TooExpensive) => {
                return Err(Refused::because("You don't have enough pyreals."));
            }
            Err(_) => return Err(Refused::Impossible),
        };
        let after = purchase.after(&inventory, &vec![0; purchase.given.len()]);
        let max_burden = self.max_burden(character_id).await;
        if total_burden(after.iter()) > max_burden.map_err(|_| Refused::Impossible)? {
            // As in ACE, where that's also so for services, which weigh nothing (`ItemsToReceive.cs`).
            return Err(Refused::because("You are too encumbered to buy that!"));
        }
        let services = wanted.iter().map(|(definition, _)| definition);
        let services: Vec<_> = services.filter(|it| it.is_service()).cloned().collect();
        let services = self.services(&services).await;
        let services = services.ok_or(Refused::Impossible)?;
        let stored = self.store_deal(&locks, vendor, &inventory, &mut purchase);
        let (mut outputs, old, wares) = stored.await?;

        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        // As in the captures, Ianto's customers hear nothing about their pyreals.
        if shop.currency.is_none() || coins != old.coins() {
            outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        }
        if purchase.given.is_empty() {
            // Only services. This is retail's order for those. They don't change the burden. If
            // others gave the player something meanwhile, `store_deal` told that.
            outputs.extend(self.build_shop(vendor, shop, held, &wares));
            outputs.extend(self.build_use_done(WeenieError::None));
            outputs.extend(self.build_taken(&purchase.taken));
            self.order(&npc, customer, services);
            return Ok(outputs);
        }
        outputs.extend(self.build_taken(&purchase.taken));
        outputs.extend(self.build_sound(Sound::PickUpItem));
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        outputs.extend(self.build_given(&inventory, &purchase));
        // Retail did this too. It empties the client's list of what to buy.
        outputs.extend(self.build_shop(vendor, shop, held, &wares));
        outputs.extend(self.build_use_done(WeenieError::None));
        self.order(&npc, customer, services);
        Ok(outputs)
    }

    /// The spells of these services. `None` if a vendor can't cast one of them.
    async fn services(&self, services: &[Arc<Definition>]) -> Option<Vec<SpellRecord>> {
        let mut spells = Vec::new();
        if services.is_empty() {
            return Some(spells);
        }
        let world = self.world.clone();
        let known = self.known_spells(&world).await?;
        for service in services {
            let spell = known.iter().find(|it| Some(it.id) == service.spell);
            // TODO: Retail's vendors also cast spells that last.
            let spell = spell.filter(|it| it.does() == Some(SpellEffect::DispelOther));
            if spell.is_none() {
                self.log(&format!("UNUSABLE_SERVICE {}", service.class));
            }
            spells.push(spell?.clone());
        }
        Some(spells)
    }

    /// Have the vendor cast what this customer paid for.
    fn order(&self, vendor: &Arc<Npc>, customer: Option<u64>, spells: Vec<SpellRecord>) {
        if let Some((presence, customer)) = self.presence.as_ref().zip(customer) {
            presence.order_services((self.now_fn)(), vendor, customer, spells);
        }
    }

    /// Have the spells work that the player paid vendors for, if it's time. Returns what the client
    /// is told.
    pub(super) async fn receive_services(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let services = self.presence.as_ref().map(|it| it.take_services(now));
        let services = services.unwrap_or_default();
        if services.is_empty() {
            return Vec::new();
        }
        let mut outputs = self.drain_mailbox();
        let (me, _) = self.actor_identity();
        let mut services = services.into_iter();
        while let Some(service) = services.next() {
            let spell = &service.spell;
            // If they died since, that fails, as the death has to be stored first. If they only died
            // while it was being stored, it had worked before, and the client has to know.
            if let Some((ended, what)) = self.end_own(spell).await {
                outputs.extend(ended);
                // Such as their health, if they have less without those spells
                outputs.extend(self.drain_mailbox());
                let suffix = what.describe("dispels");
                let text = format!("{} casts {} on you{suffix}", service.by, spell.name);
                outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
                let (script, speed) = (spell.script as i32, spell.intensity());
                outputs.extend(self.build_script(me, script, speed));
                if let Some(presence) = &self.presence {
                    presence.show_effect(script, speed);
                }
            } else {
                // If someone else plays the character now, the vendor sees that.
                let Some(presence) = &self.presence else {
                    break;
                };
                // The store failed, now or for an earlier death. The player paid, so that's for
                // later, unless they just died. The vendor goes on.
                let now = (self.now_fn)();
                let waiting = iter::once(service).chain(services).collect();
                presence.keep_services(now, now + RETRY_AFTER, waiting);
                break;
            }
            if let Some(presence) = &self.presence {
                presence.end_service((self.now_fn)(), &service);
            }
        }
        // The vendor stands again.
        outputs.extend(self.drain_mailbox());
        outputs
    }

    async fn sell(&mut self, vendor: u32, items: &Items) -> Result<Vec<Vec<u8>>, Refused> {
        self.vendor(vendor)?;
        let locks = self.lock_items(Some(vendor)).await;
        let locks = locks.ok_or(Refused::Impossible)?;
        // They can have left while they waited.
        let npc = self.vendor(vendor)?;
        let shop = npc.shop.as_ref().ok_or(Refused::Impossible)?;
        let wanted = wanted(items).ok_or(Refused::Impossible)?;

        let (character_id, _) = self.actor_identity();
        let coins = match self.store.item_definitions(&[PYREAL]).await {
            Ok(definitions) => by_class(definitions).remove(&PYREAL),
            Err(err) => {
                self.log(&format!("STORE_ERROR item_definitions({PYREAL}): {err}"));
                None
            }
        };
        let coins = coins.ok_or(Refused::Impossible)?;
        let inventory = self.load_items(character_id).await;
        let mut inventory = inventory.ok_or(Refused::Impossible)?;
        let ids = inventory.items().iter().map(|item| item.id);
        inventory.keep(ids.filter(|id| self.is_traded(*id)).collect());
        let seller = Some(character_id);
        let visited = self.visit(&locks, &npc, seller, &mut inventory).await;
        visited.ok_or(Refused::Impossible)?;
        let sale = inventory.sell(&shop.terms(), &wanted, &coins);
        let mut reasons: Vec<_> = sale.unsold.into_iter().map(describe_unsold).collect();
        let mut sale = match sale.exchange {
            Ok(exchange) => exchange,
            Err(NoDeal::NoRoom) => {
                // Retail's: 75 of 75. It's about room all the same, see `Inventory::sell`.
                reasons.push("You are too encumbered to sell that!");
                return Err(Refused::Because(reasons));
            }
            Err(_) if !reasons.is_empty() => return Err(Refused::Because(reasons)),
            Err(_) => return Err(Refused::Impossible),
        };
        let after = sale.after(&inventory, &vec![0; sale.given.len()]);
        let held = self.held(shop, &after);
        let stored = self.store_deal(&locks, vendor, &inventory, &mut sale);
        let (stored, old, wares) = stored.await?;
        // Retail sent these before anything else, also when the rest was sold: 20 of 20.
        let mut outputs = self.build_reasons(&reasons);
        outputs.extend(stored);

        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        // Retail began with the last one: 424 of 427 times.
        for item in sale.taken.iter().rev() {
            if item.stack.amount > 0 {
                outputs.extend(self.build_stack_size(item));
                continue;
            }
            // That's how the client learns that the player doesn't have it anymore.
            self.flow.item_sequences.remove(&item.id);
            outputs.extend(self.build_item_position(item.id, vendor, 0, container_type(item)));
        }
        outputs.extend(self.build_sound(Sound::PickUpItem));
        outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        outputs.extend(self.build_given(&inventory, &sale));
        outputs.extend(self.build_shop(vendor, shop, held, &wares));
        outputs.extend(self.build_use_done(WeenieError::None));
        Ok(outputs)
    }

    /// Store a deal, and give the new items their IDs. Returns what the client is
    /// told first, its totals until the deal, and what the vendor has of players then. The
    /// totals after it are in `flow.load`. The locks are the same as for `visit`.
    async fn store_deal(
        &mut self,
        _locks: &CharacterLocks,
        vendor: u32,
        inventory: &Inventory,
        exchange: &mut Exchange,
    ) -> Result<(Vec<Vec<u8>>, Load, Vec<Ware>), Refused> {
        let (character_id, _) = self.actor_identity();
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            Ok(None) => {
                self.log(&format!("OUTDATED_DEAL of {character_id}"));
                return Err(Refused::Impossible);
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR make_deal({character_id}): {err}"));
                return Err(Refused::Impossible);
            }
        };
        let wares = inventory.wares_after(exchange.deal.change(), &moved.new_ids);
        self.world.change_stock(vendor, wares.clone());
        let (outputs, old) = self.settle_exchange("Deal", vendor, inventory, exchange, moved);
        Ok((outputs, old, wares))
    }

    /// The rest of `store_deal`, after `exchange` was stored: `what` it was, for
    /// the log, and with whom.
    pub(super) fn settle_exchange(
        &mut self,
        what: &str,
        with: u32,
        inventory: &Inventory,
        exchange: &mut Exchange,
        moved: Moved,
    ) -> (Vec<Vec<u8>>, Load) {
        let (character_id, name) = self.actor_identity();
        // The new totals count what others gave the player until now.
        let received = self.presence.as_mut().map(Presence::take_deliveries);
        let after = exchange.after(inventory, &moved.new_ids);
        // What the vendor had already has its ID.
        let new = exchange.given.iter_mut().filter(|item| item.id == 0);
        for (item, id) in new.zip(moved.new_ids) {
            item.id = id;
        }
        let sum = |items: &[Item]| -> Vec<_> {
            let items = items.iter();
            items
                .map(|item| (item.id, item.stack.class(), item.stack.amount))
                .collect()
        };
        self.log(&format!(
            "{what} of {name} ({character_id}) with 0x{with:08X}: got {:?}, left of what was given: {:?}",
            sum(&exchange.given),
            sum(&exchange.taken),
        ));
        let received = received.unwrap_or_default();
        self.build_received(received, inventory.items(), &after)
    }

    /// Tell the client about new items, each in front of the one before it.
    fn build_given(&mut self, inventory: &Inventory, exchange: &Exchange) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let mut outputs = Vec::new();
        for item in &exchange.given {
            let kind = container_type(item);
            if kind == ContainerProperties::Container {
                // Packs are sold empty.
                outputs.extend(self.build_contents(item.id, &[]));
            }
            outputs.extend(self.build_item_position(item.id, character_id, 0, kind));
            outputs.extend(self.build_objects(character_id, inventory, std::slice::from_ref(item)));
        }
        outputs
    }

    /// The player reads each of these.
    fn build_reasons(&mut self, reasons: &[&str]) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let mut outputs = Vec::new();
        for reason in reasons {
            let reason = protocol::encode_message(&CommunicationTransientString {
                message: (*reason).into(),
            });
            let event = GameEvent::CommunicationTransientString as u32;
            outputs.extend(self.build_ordered_game_event(character_id, event, &reason));
        }
        outputs
    }

    /// When retail servers refused a sale, they sent the same messages, also
    /// without an error.
    fn refuse_deal(&mut self, about: u32, reasons: &[&str]) -> Vec<Vec<u8>> {
        let mut outputs = self.build_reasons(reasons);
        outputs.extend(self.build_item_refusal(about, WeenieError::None));
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }
}
