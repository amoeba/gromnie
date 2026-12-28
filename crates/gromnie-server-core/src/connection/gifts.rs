//! Giving items to other players. For NPCs, see `hand_ins`.

use asheron_rs::enums::{CharacterOptions1, Sound, WeenieError, WeenieErrorWithString};
use asheron_rs::gameactions::InventoryGiveObjectRequest;

use super::Connection;
use super::errands::Task;
use super::items::{container_id, container_type, parse, reason, total_burden};
use super::world_entry::{
    EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING, encode_weenie_error_with_string,
};
use crate::experience::CharacterStats;
use crate::items::Item;
use crate::items::moves::Refusal;
use crate::npcs::{FIRST_NPC_ID, LAST_NPC_ID};
use crate::world::gifts::{Gift, NoRecipient, Recipient};

/// The number of the option to accept gifts, from ACE's CharacterOption.
const ACCEPT_GIFTS: u32 = 0x06;

/// The first set of all of a player's options, with only the one about gifts.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(CharacterOptions1::ALLOW_GIVE, !stats.refuses_gifts);
    all
}

/// Why someone doesn't get a gift.
pub(super) enum NoGift {
    Reason(WeenieError),
    /// It's about the one who should get it, and this is their name.
    About(WeenieErrorWithString, String),
}

impl From<WeenieError> for NoGift {
    fn from(reason: WeenieError) -> Self {
        Self::Reason(reason)
    }
}

impl From<NoRecipient> for NoGift {
    fn from(reason: NoRecipient) -> Self {
        Self::Reason(match reason {
            NoRecipient::Unknown => WeenieError::NoObject,
            NoRecipient::TooFar(_) => WeenieError::YouHaveMovedTooFar,
        })
    }
}

impl Connection {
    /// Give an item to another player, or to an NPC. Returns what the client is
    /// told. It waits for an answer, so there has to be one even if nothing happens.
    pub(super) async fn handle_gift(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(request) = parse::<InventoryGiveObjectRequest>(action_data) else {
            self.log(&format!("UNPARSEABLE_GIFT size={}", action_data.len()));
            return Vec::new();
        };
        if !self.has_character() {
            return Vec::new();
        }
        let id = request.object_id.0;
        if self.is_dying() || !self.flow.item_moves.allow((self.now_fn)(), "") {
            return self.build_item_refusal(id, WeenieError::YoureTooBusy);
        }
        let (character_id, name) = self.actor_identity();
        self.log(&format!("Gift of {name} ({character_id}): {request:?}"));
        // Walking away could end the trade.
        if self.is_traded(id) {
            return self.build_item_refusal(id, WeenieError::TradeItemBeingTraded);
        }
        self.go_and_do(Task::Give(request)).await
    }

    /// The same, once the character is near enough.
    pub(super) async fn do_gift(&mut self, request: InventoryGiveObjectRequest) -> Vec<Vec<u8>> {
        let id = request.object_id.0;
        let (character_id, name) = self.actor_identity();
        let is_npc = (FIRST_NPC_ID..=LAST_NPC_ID).contains(&request.target_id.0);
        let given = if is_npc {
            self.give_to_npc(request).await
        } else {
            self.give(character_id, name, request).await
        };
        match given {
            Ok(outputs) => outputs,
            Err(NoGift::Reason(reason)) => self.build_item_refusal(id, reason),
            Err(NoGift::About(error, name)) => {
                // Like retail, repeat the error's number. ACE sends `None`.
                let reason = WeenieError::try_from(error.clone() as u32);
                let reason = reason.unwrap_or(WeenieError::None);
                let mut outputs = self.build_error_about(error, &name);
                outputs.extend(self.build_item_refusal(id, reason));
                outputs
            }
        }
    }

    /// Tell the client about an error that has to do with `name`.
    pub(super) fn build_error_about(
        &mut self,
        error: WeenieErrorWithString,
        name: &str,
    ) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let payload = encode_weenie_error_with_string(error as u32, name);
        let event = EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING;
        self.build_ordered_game_event(character_id, event, &payload)
    }

    fn recipient(&self, id: u32) -> Result<Recipient, NoRecipient> {
        let presence = self.presence.as_ref().ok_or(NoRecipient::Unknown)?;
        presence.recipient(id)
    }

    /// If someone doesn't want gifts, they're told what it would have been.
    fn check_acceptance(&self, to: &Recipient, gift: &str) -> Result<(), NoGift> {
        if to.accepts {
            return Ok(());
        }
        if let Some(presence) = &self.presence {
            presence.offer_in_vain(to.id, gift.into());
        }
        let error = WeenieErrorWithString::IsNotAcceptingGiftsRightNow;
        Err(NoGift::About(error, to.name.clone()))
    }

    /// Returns what the client is told, which is what retail servers sent.
    async fn give(
        &mut self,
        character_id: u32,
        name: String,
        request: InventoryGiveObjectRequest,
    ) -> Result<Vec<Vec<u8>>, NoGift> {
        let (id, amount) = (request.object_id.0, request.amount);
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded.into());
        }
        let to = self.recipient(request.target_id.0)?;
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        let (stack, _) = inventory.part(id, amount).map_err(reason)?;
        let label = stack.label();
        self.check_acceptance(&to, &label)?;
        let theirs = self.load_items(to.id).await;
        let mut theirs = theirs.ok_or(WeenieError::ActionCancelled)?;
        theirs.close(self.recipient(to.id)?.offers);
        let too_much = || NoGift::About(WeenieErrorWithString::CannotCarryAnymore, to.name.clone());
        let planned = inventory.give(id, amount, to.id, &theirs);
        let (planned, left, mut new) = planned.map_err(|refusal| match refusal {
            Refusal::TheirsFull => too_much(),
            refusal => reason(refusal).into(),
        })?;
        let had = theirs.items();
        let has = [had, std::slice::from_ref(&new)].concat();
        let burdens = [had, &has].map(|items| total_burden(items.iter()));
        if burdens[1] > burdens[0] && burdens[1] > self.max_burden(to.id).await? {
            return Err(too_much());
        }
        let locks = self.lock_items(Some(to.id)).await;
        let locks = locks.ok_or(WeenieError::ActionCancelled)?;
        // A lot can happen while the store is busy. This is when the other player
        // accepts the gift: if they turn gifts off or leave while it's stored, they
        // still get it.
        let to = self.recipient(to.id)?;
        self.check_acceptance(&to, &label)?;
        if to.offers.contains(&new.container) {
            return Err(WeenieError::ActionCancelled.into());
        }
        let changed = self.change_items(&locks, None, None, &inventory, &planned);
        let (mut outputs, moved) = changed.await?;
        if let Some(id) = moved.new_ids.first() {
            new.id = *id;
        }
        match left {
            Some(left) => outputs.extend(self.build_stack_size(&left)),
            None => {
                let kind = container_type(&new);
                outputs.extend(self.build_item_position(id, to.id, 0, kind));
            }
        }
        outputs.extend(self.build_textbox_string(&format!("You give {} {label}.", to.name)));
        if let Some(presence) = &self.presence {
            let (from, item) = (name, new);
            presence.hand_over((self.now_fn)(), to.id, Gift { from, item });
        }
        Ok(outputs)
    }

    /// Another player gave this one something.
    pub(super) fn build_gift(&mut self, gift: Gift) -> Vec<Vec<u8>> {
        let Gift { from, item } = gift;
        let mut outputs = Vec::new();
        outputs.extend(self.build_new_totals(&[], std::slice::from_ref(&item)));
        let text = format!("{from} gives you {}.", item.stack.label());
        outputs.extend(self.build_textbox_string(&text));
        outputs.extend(self.sound(Sound::ReceiveItem));
        outputs.extend(self.build_given_item(&item));
        outputs
    }

    /// Someone gave the player this item. The client shows it in front.
    pub(super) fn build_given_item(&mut self, item: &Item) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let container = container_id(item.container, character_id);
        let mut outputs = self.build_new_item(item, container);
        if item.stack.capacity().is_some() {
            // Only empty ones are given.
            outputs.extend(self.build_contents(item.id, &[]));
        }
        outputs
    }

    /// Change the option to accept gifts, if it's that one. Returns whether it is.
    pub(super) async fn handle_gift_option(&self, option: u32, on: bool) -> bool {
        if option == ACCEPT_GIFTS {
            self.accept_gifts(on).await;
        }
        option == ACCEPT_GIFTS
    }

    pub(super) async fn set_gift_option(&self, all: CharacterOptions1) {
        self.accept_gifts(all.contains(CharacterOptions1::ALLOW_GIVE))
            .await;
    }

    async fn accept_gifts(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.refuse_gifts(!on)) {
            self.save(|stats| stats.refuses_gifts = !on).await;
        }
    }
}
