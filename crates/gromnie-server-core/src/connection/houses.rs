//! Buying a house, paying its rent, abandoning it, and what its owner and others are told
//! about that.
//!
//! The messages and their order are those of 8 purchases, 10 refusals, 2 abandoned houses,
//! 27 payments of rent, 1 paid period that ended and 8 lost houses in the retail captures
//! of January 2017.

use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::enums::{
    ChatFragmentType, GameEvent, PropertyInstanceId, PropertyInt, PropertyString, S2CMessage,
    WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameactions::{
    HouseBuyHouse, HouseListAvailableHouses, HouseQueryLord, HouseRentHouse,
};
use asheron_rs::gameevents::{
    HouseAvailableHouses, HouseHouseData, HouseHouseStatus, HouseHouseTransaction,
    HouseUpdateRentPayment, HouseUpdateRentTime,
};
use asheron_rs::messages::s2c::{
    HouseUpdateRestrictions, QualitiesUpdateInstanceId, QualitiesUpdateString,
};
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{HouseData, ObjectId, PackableList};

use super::Connection;
use super::examine::int;
use super::fixtures::{house_name, price, profile, rent, restrictions};
use super::npcs::wire_position;
use crate::fixtures::{Fixture, Kind};
use crate::houses::Offer;
use crate::items::Item;
use crate::items::moves::Inventory;
use crate::ownership::{Access, OwnedHouse, Purchase, RentPayment, WAIT};
use crate::protocol;
use crate::world::Used;
use crate::world::homes::{Displaced, Home, RentNews, Tenancy};

/// Why someone can't buy a house. Retail's captures only have refusals without a reason.
/// The reasons are ACE's.
enum Refused {
    WithoutReason,
    HasOne,
    TooLowLevel(u32),
    TooSoon,
}

impl Connection {
    /// Buy the house of a crystal with the items that the client offers.
    pub(super) async fn handle_buy_house(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Ok(request) = HouseBuyHouse::read(&mut Cursor::new(action_data)) else {
            self.log(&format!(
                "UNPARSEABLE_HOUSE_PURCHASE size={}",
                action_data.len()
            ));
            return self.build_house_transaction(WeenieError::HouseBuyFailed);
        };
        let offered: Vec<u32> = request.items.list.iter().map(|id| id.0).collect();
        let bought = if !self.is_falling() && self.flow.item_moves.allow((self.now_fn)(), "") {
            self.buy_house(request.object_id.0, &offered).await
        } else {
            Err(Refused::WithoutReason)
        };
        let reason = match bought {
            Ok(outputs) => return outputs,
            Err(reason) => reason,
        };
        let mut outputs = match reason {
            Refused::WithoutReason => Vec::new(),
            Refused::HasOne => self.build_textbox_string("You already own a house!"),
            Refused::TooLowLevel(level) => self.build_error_about(
                WeenieErrorWithString::YouMustBeAboveLevelToBuyHouse,
                &level.to_string(),
            ),
            Refused::TooSoon => self.build_error(WeenieError::YouMustWaitToPurchaseHouse),
        };
        outputs.extend(self.build_house_transaction(WeenieError::HouseBuyFailed));
        outputs
    }

    async fn buy_house(&mut self, crystal: u32, offered: &[u32]) -> Result<Vec<Vec<u8>>, Refused> {
        let crystal = self.crystal(crystal).ok_or(Refused::WithoutReason)?;
        let Kind::Crystal(offer) = &crystal.kind else {
            return Err(Refused::WithoutReason);
        };
        let account = self.flow.account.clone().ok_or(Refused::WithoutReason)?;
        let (id, name) = self.actor_identity();
        self.settle_rents().await;
        if self.world.home_of(&account).is_some() {
            return Err(Refused::HasOne);
        }
        if self.world.tenancy(offer.number).home.is_some() {
            return Err(Refused::WithoutReason);
        }
        let failed = |error, what: &str| {
            self.log(&format!("STORE_ERROR {what}({id}): {error}"));
            Refused::WithoutReason
        };
        let stats = self.store.get_stats(id).await;
        let level = stats.map_err(|it| failed(it, "get_stats"))?;
        if level.map_or(1, |stats| stats.level) < offer.min_level {
            return Err(Refused::TooLowLevel(offer.min_level));
        }
        let now = (self.now_fn)() as u32;
        let last = self.store.last_house_purchase(&account).await;
        let last = last.map_err(|it| failed(it, "last_house_purchase"))?;
        if last.is_some_and(|at| at.saturating_add(WAIT) > now) {
            // That may have been this house, without anyone here hearing about it.
            self.refresh_homes().await;
            return Err(Refused::TooSoon);
        }
        let characters = self.store.list_characters(&account).await;
        let characters = characters.map_err(|it| failed(it, "list_characters"))?;

        let locks = self.lock_items(None).await;
        let _locks = locks.ok_or(Refused::WithoutReason)?;
        let inventory = self.load_payment(id).await.ok_or(Refused::WithoutReason)?;
        let price = offer.price.iter().map(|cost| (cost.item, cost.amount));
        let payment = inventory.spend(offered, &price.collect::<Vec<_>>());
        let payment = payment.map_err(|_| Refused::WithoutReason)?;
        let purchase = Purchase {
            house: offer.number,
            now,
            deal: payment.deal.clone(),
            storage: self.world.storage_of(offer.number),
        };
        let bought = self.store.buy_house(id, &purchase).await;
        let bought = bought.map_err(|it| failed(it, "buy_house"));
        if !matches!(bought, Ok(true)) {
            if bought.is_ok() {
                self.log(&format!("OUTDATED_HOUSE_PURCHASE of {id}"));
            }
            self.refresh_homes().await;
            return Err(Refused::WithoutReason);
        }

        let home = Home {
            house: OwnedHouse {
                house: offer.number,
                owner: id,
                owner_name: name.clone(),
                account,
                bought_at: now,
                rent_since: now,
                rent_paid: 0,
                access: Access::default(),
            },
            residents: characters
                .iter()
                .map(|it| it.id)
                .filter(|it| *it != id)
                .collect(),
        };
        let booted = self.world.sell_home((self.now_fn)(), home.clone());
        self.log(&format!("{name} ({id}) bought house {}", offer.number));

        let received = self.presence.as_mut().map(|it| it.take_deliveries());
        let after = payment.after(&inventory, &[]);
        let received = received.unwrap_or_default();
        let (mut outputs, _) = self.build_received(received, inventory.items(), &after);
        outputs.extend(self.build_load());
        outputs.extend(self.build_taken(&payment.taken));
        outputs.extend(self.build_item_total(PropertyInt::HousePurchaseTimestamp, int(now)));
        outputs.extend(self.build_textbox_string("Congratulations!  You now own this dwelling."));
        outputs.extend(self.build_house_data(&home, &crystal, offer));
        outputs.extend(self.build_booted(&booted));
        outputs.extend(self.build_house_profile(&crystal, offer));
        outputs.extend(self.drain_mailbox());
        Ok(outputs)
    }

    /// When the account last bought a house. The client says from when on it can buy another
    /// one: right away, if the store fails.
    pub(super) async fn last_house_purchase(&self, account: &str) -> Option<u32> {
        match self.store.last_house_purchase(account).await {
            Ok(time) => time,
            Err(err) => {
                self.log(&format!("STORE_ERROR last_house_purchase: {err}"));
                None
            }
        }
    }

    /// Find out who owns the houses, as the store may know other owners than the world
    /// does. If that fails, it's done when the next account logs in.
    pub(super) async fn refresh_homes(&self) {
        let now = (self.now_fn)();
        self.world.doubt_homes();
        if let Err(err) = self.world.refresh_homes(&*self.store, now).await {
            self.log(&format!("STORE_ERROR owned_houses: {err}"));
        }
    }

    /// The character's items, for paying with them. Those that someone else may be about to
    /// get are kept.
    pub(super) async fn load_payment(&self, id: u32) -> Option<Inventory> {
        let mut inventory = self.load_items(id).await?;
        let ids = inventory.items().iter().map(|item| item.id);
        inventory.keep(ids.filter(|id| self.is_traded(*id)).collect());
        Some(inventory)
    }

    /// Pay rent with the items that the client offers, or a part of it. As in retail,
    /// anyone can do that who gets to the crystal.
    ///
    /// Retail's captures have no refusals. The text is ACE's. The retail client asks for
    /// the house's profile again after any `HouseTransaction`.
    pub(super) async fn handle_pay_rent(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Ok(request) = HouseRentHouse::read(&mut Cursor::new(action_data)) else {
            self.log(&format!("UNPARSEABLE_RENT size={}", action_data.len()));
            return self.build_house_transaction(WeenieError::HouseRentFailed);
        };
        let offered: Vec<u32> = request.items.list.iter().map(|id| id.0).collect();
        let paid = if !self.is_falling() && self.flow.item_moves.allow((self.now_fn)(), "") {
            self.pay_rent(request.object_id.0, &offered).await
        } else {
            None
        };
        paid.unwrap_or_else(|| self.build_house_transaction(WeenieError::HouseRentFailed))
    }

    async fn pay_rent(&mut self, crystal: u32, offered: &[u32]) -> Option<Vec<Vec<u8>>> {
        let crystal = self.crystal(crystal)?;
        let Kind::Crystal(offer) = &crystal.kind else {
            return None;
        };
        let (id, name) = self.actor_identity();
        self.settle_rents().await;
        let _locks = self.lock_items(None).await?;
        let inventory = self.load_payment(id).await?;
        let home = self.world.tenancy(offer.number).home?;
        let before = home.house.rent();
        let missing = offer.rent.amount.saturating_sub(before.paid);
        if missing == 0 {
            let mut outputs = self.build_textbox_string(
                "The maintenance has already been paid for this period.\nYou may not prepay next period's maintenance.",
            );
            outputs.extend(self.build_house_transaction(WeenieError::HouseRentFailed));
            return Some(outputs);
        }
        let spent = inventory.spend_up_to(offered, offer.rent.item, missing);
        let (payment, amount) = spent.ok()?;
        let planned = RentPayment {
            rent: before,
            paid: before.paid + amount,
            deal: payment.deal.clone(),
        };
        let paid = self.store.pay_rent(id, &planned).await;
        if !matches!(paid, Ok(true)) {
            self.log(&match paid {
                Err(err) => format!("STORE_ERROR pay_rent({id}): {err}"),
                Ok(_) => format!("OUTDATED_RENT of {id}"),
            });
            self.refresh_homes().await;
            return None;
        }
        self.world.set_rent(&before, before.since, planned.paid);
        self.log(&format!(
            "{name} ({id}) paid {amount} for house {}",
            offer.number
        ));

        let received = self.presence.as_mut().map(|it| it.take_deliveries());
        let after = payment.after(&inventory, &[]);
        let received = received.unwrap_or_default();
        let (mut outputs, _) = self.build_received(received, inventory.items(), &after);
        outputs.extend(self.build_load());
        outputs.extend(self.build_textbox_string(if amount == missing {
            "Maintenance paid."
        } else {
            "Maintenance partially paid."
        }));
        outputs.extend(self.build_taken(&payment.taken));
        if before.owner == id {
            let home = self.world.tenancy(offer.number).home;
            let payload = protocol::encode_message(&HouseUpdateRentPayment {
                rent: rent(offer, home.as_deref()),
            });
            let event = GameEvent::HouseUpdateRentPayment as u32;
            outputs.extend(self.build_ordered_game_event(id, event, &payload));
        }
        outputs.extend(self.build_house_profile(&crystal, offer));
        outputs.extend(self.drain_mailbox());
        Some(outputs)
    }

    /// Collect the rent of all houses whose period is over, or take them away. There are
    /// no timers for that, so call this whenever it could matter to somebody.
    pub(super) async fn settle_rents(&self) {
        let now = (self.now_fn)();
        match self.world.settle_rents(&*self.store, now).await {
            Ok(lost) => lost
                .iter()
                .for_each(|rent| self.log(&format!("{} lost house {}", rent.owner, rent.house))),
            Err(err) => self.log(&format!("STORE_ERROR settle_rents: {err}")),
        }
    }

    /// Whether the character lost its house and wasn't told yet. This is only true once.
    pub(super) async fn forget_loss(&self, id: u32) -> bool {
        let lost = self.store.forget_loss(id).await;
        lost.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR forget_loss({id}): {err}"));
            false
        })
    }

    /// What someone who enters the world is told about their house: that it's lost, or
    /// that its rent isn't paid.
    ///
    /// TODO: 12 times, retail also said the latter later on, a few times every hour. When
    /// it did isn't known.
    pub(super) fn build_house_reminder(&mut self, is_lost: bool) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        if is_lost {
            outputs.extend(self.build_loss());
        }
        let account = self.flow.account.clone().unwrap_or_default();
        let home = self.world.home_of(&account);
        let is_due = |home: &Home| {
            let crystal = self.world.crystal_of(home.house.house);
            crystal.is_some_and(|it| match &it.kind {
                Kind::Crystal(offer) => home.house.rent_paid < offer.rent.amount,
                _ => false,
            })
        };
        if home.is_some_and(|home| is_due(&home)) {
            outputs.extend(self.build_typed_textbox_string(
                "Warning!  You have not paid your maintenance costs for the last 30 day maintenance period.  Please pay these costs by this deadline or you will lose your house, and all your items within it.",
                ChatFragmentType::System,
            ));
        }
        outputs
    }

    pub(super) fn build_rent_news(&mut self, news: RentNews) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        match news {
            RentNews::Collected { next } => {
                let mut outputs = self.build_textbox_string("Maintenance has been collected!");
                let payload = protocol::encode_message(&HouseUpdateRentTime { rent_time: next });
                let event = GameEvent::HouseUpdateRentTime as u32;
                outputs.extend(self.build_ordered_game_event(id, event, &payload));
                outputs
            }
            RentNews::Lost => {
                self.may_have_lost_house = true;
                Vec::new()
            }
        }
    }

    /// Tell the player that the house is lost, unless they know. If the connection ends
    /// before this, it's done at the next login.
    pub(super) async fn finish_loss(&mut self) -> Vec<Vec<u8>> {
        self.may_have_lost_house = false;
        let (id, _) = self.actor_identity();
        // Another connection may play the character now.
        if self.is_in_world() && self.forget_loss(id).await {
            return self.build_loss();
        }
        Vec::new()
    }

    fn build_loss(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = self.build_house_status(WeenieError::HouseEvicted);
        outputs.extend(self.build_textbox_string("Your house has reverted due to non-payment of the maintenance costs.  All items stored in the house have been lost."));
        // They may have bought another since.
        outputs.extend(self.build_home());
        outputs
    }

    /// How much the character carries now.
    fn build_load(&mut self) -> Vec<Vec<u8>> {
        let (burden, coins) = (self.flow.load.burden(), self.flow.load.coins());
        let mut outputs = self.build_item_total(PropertyInt::EncumbranceVal, burden);
        outputs.extend(self.build_item_total(PropertyInt::CoinValue, coins));
        outputs
    }

    /// What's left of the items that the character paid with.
    fn build_taken(&mut self, taken: &[Item]) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        for item in taken {
            outputs.extend(match item.stack.amount {
                0 => self.build_item_gone(item.id),
                _ => self.build_stack_size(item),
            });
        }
        outputs
    }

    /// The crystal with this ID, if the player is close enough to use it.
    fn crystal(&self, id: u32) -> Option<Arc<Fixture>> {
        match self.presence.as_ref()?.use_object(id)? {
            Used::Fixture(fixture) => Some(fixture),
            _ => None,
        }
    }

    /// Give up the house. Only its owner can, not the account's other characters.
    pub(super) async fn handle_abandon_house(&mut self) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        let account = self.flow.account.clone().unwrap_or_default();
        self.settle_rents().await;
        let Some(home) = self.world.home_of(&account) else {
            return self.build_error(WeenieError::YouMustOwnHouseToUseCommand);
        };
        if home.house.owner != id {
            return self.build_error(WeenieError::OnlyHouseOwnerCanUseCommand);
        }
        let Some(_locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        match self.store.abandon_house(id).await {
            // Without one, it was given up before, but the answer was lost. Someone else
            // may own it by now.
            Ok(_) => self.world.forget_owners(&[id]),
            Err(err) => {
                self.log(&format!("STORE_ERROR abandon_house({id}): {err}"));
                self.refresh_homes().await;
                return Vec::new();
            }
        }
        self.log(&format!(
            "{name} ({id}) abandoned house {}",
            home.house.house
        ));
        let mut outputs = self.build_textbox_string("You abandon your house!");
        outputs.extend(self.build_house_status(WeenieError::BadParam));
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// Answer which house the account has. The client asks when it enters the world. For
    /// those without a house, retail always answered with this number.
    pub(super) async fn handle_query_house(&mut self) -> Vec<Vec<u8>> {
        self.settle_rents().await;
        self.build_home()
    }

    fn build_home(&mut self) -> Vec<Vec<u8>> {
        let account = self.flow.account.clone().unwrap_or_default();
        if let Some(home) = self.world.home_of(&account)
            && let Some(crystal) = self.world.crystal_of(home.house.house)
            && let Kind::Crystal(offer) = &crystal.kind
        {
            return self.build_house_data(&home, &crystal, offer);
        }
        self.build_house_status(WeenieError::BadParam)
    }

    /// Answer what a house costs. The client asks again after a refused purchase.
    pub(super) async fn handle_query_lord(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        self.settle_rents().await;
        let request = HouseQueryLord::read(&mut Cursor::new(action_data)).ok();
        let crystal = request.and_then(|it| self.crystal(it.object_id.0));
        match crystal.as_ref().map(|it| (it, &it.kind)) {
            Some((crystal, Kind::Crystal(offer))) => self.build_house_profile(crystal, offer),
            _ => Vec::new(),
        }
    }

    /// Answer which houses of a kind nobody owns. The client shows how many there are, and where they
    /// are on the map, apart from apartments.
    ///
    /// TODO: The client says that it only shows the first 400 if there are more. No capture has
    /// that many, and neither does this server.
    pub(super) async fn handle_list_houses(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let mut request = Cursor::new(action_data);
        let Ok(HouseListAvailableHouses { type_ }) = HouseListAvailableHouses::read(&mut request)
        else {
            return Vec::new();
        };
        self.settle_rents().await;
        let list = self.world.free_houses(&type_);
        let count = list.len() as u32;
        let payload = protocol::encode_message(&HouseAvailableHouses {
            type_,
            houses: PackableList { count, list },
            num_houses: count as i32,
        });
        let (id, _) = self.actor_identity();
        self.build_ordered_game_event(id, GameEvent::HouseAvailableHouses as u32, &payload)
    }

    /// Tell the client that its character had to leave a house, or came back after dying.
    /// The text is retail's.
    pub(super) fn build_displaced(&mut self, displaced: Displaced) -> Vec<Vec<u8>> {
        let text = displaced
            .evicted_by
            .map(|owner| format!("You have been booted out of {owner}'s house!"));
        let mut outputs = match text {
            Some(text) => self.build_textbox_string(&text),
            None => Vec::new(),
        };
        outputs.extend(self.build_correction(displaced.correction));
        outputs.extend(self.forget_errand());
        outputs
    }

    pub(super) fn build_house_profile(&mut self, crystal: &Fixture, offer: &Offer) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let home = self.world.tenancy(offer.number).home;
        let payload = protocol::encode_message(&profile(crystal.id, offer, home.as_deref()));
        self.build_ordered_game_event(id, GameEvent::HouseHouseProfile as u32, &payload)
    }

    fn build_house_data(&mut self, home: &Home, crystal: &Fixture, offer: &Offer) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&HouseHouseData {
            data: HouseData {
                buy_time: home.house.bought_at,
                rent_time: home.house.rent_since,
                type_: offer.kind.clone(),
                maintenance_free: false,
                buy: price(&offer.price, true),
                rent: rent(offer, Some(home)),
                position: wire_position(&crystal.position),
            },
        });
        self.build_ordered_game_event(id, GameEvent::HouseHouseData as u32, &payload)
    }

    fn build_house_status(&mut self, status: WeenieError) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&HouseHouseStatus {
            notice_type: status as u32,
        });
        self.build_ordered_game_event(id, GameEvent::HouseHouseStatus as u32, &payload)
    }

    fn build_house_transaction(&mut self, notice: WeenieError) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&HouseHouseTransaction {
            notice_type: notice as u32,
        });
        self.build_ordered_game_event(id, GameEvent::HouseHouseTransaction as u32, &payload)
    }

    /// Show the client that a house has another owner, or none anymore. For the house's
    /// own object, this also changes who can go in.
    ///
    /// The retail client doesn't show a crystal's new name before the crystal appears
    /// again.
    ///
    /// TODO: Retail also said this about doors.
    pub(super) fn build_tenancy(&mut self, fixture: &Fixture, tenancy: &Tenancy) -> Vec<Vec<u8>> {
        // Retail numbered each kind of message on its own.
        let sequence = tenancy.changes as u8;
        let object_id = ObjectId(fixture.id);
        let home = tenancy.home.as_deref();
        let owner = protocol::encode_message(&QualitiesUpdateInstanceId {
            sequence,
            object_id,
            key: PropertyInstanceId::HouseOwner,
            value: ObjectId(home.map_or(0, |home| home.house.owner)),
        });
        let mut outputs =
            self.build_ui_message(S2CMessage::QualitiesUpdateInstanceId as u32, &owner);
        if let Kind::Crystal(_) = &fixture.kind {
            let name = protocol::encode_message(&QualitiesUpdateString {
                sequence,
                object_id,
                key: PropertyString::Name,
                value: house_name(fixture, home),
            });
            outputs.extend(self.build_ui_message(S2CMessage::QualitiesUpdateString as u32, &name));
            outputs.extend(self.build_pose(fixture.id, home.is_some(), tenancy.changes));
        } else {
            outputs.extend(self.build_restrictions(fixture, tenancy));
        }
        outputs
    }

    /// Show the client that others can go into a house than before. It only needs that for
    /// the house's own object.
    pub(super) fn build_restrictions(
        &mut self,
        fixture: &Fixture,
        tenancy: &Tenancy,
    ) -> Vec<Vec<u8>> {
        if !matches!(fixture.kind, Kind::House(_)) {
            return Vec::new();
        }
        let rules = protocol::encode_message(&HouseUpdateRestrictions {
            sequence: tenancy.changes as u8,
            sender_id: ObjectId(fixture.id),
            restrictions: restrictions(tenancy.home.as_deref()),
        });
        self.build_ui_message(S2CMessage::HouseUpdateRestrictions as u32, &rules)
    }
}
