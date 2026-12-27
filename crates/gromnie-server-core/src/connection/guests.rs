//! The guests of a house, opening it to everyone, and booting.
//!
//! What the owner reads, the order, and the guest list are from an owner in the retail
//! captures of January 2017 who tried nearly all of this. Five new guests and four booted
//! players are in there, too. ACE's texts are used where there's no capture:
//! `Player_House.cs`. What's said about allegiances and storage isn't supported yet.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use asheron_rs::enums::{ChatFragmentType, GameEvent, WeenieError};
use asheron_rs::gameactions::HouseSetOpenHouseStatus;
use asheron_rs::gameevents::HouseUpdateHAR;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{GuestInfo, HAR, ObjectId, PackableHashTable, PackableList};

use super::Connection;
use super::fixtures::{OPEN_HOUSE, RESTRICTIONS_VERSION};
use super::friends::MAX_NAME_LENGTH;
use crate::ownership::Access;
use crate::protocol;
use crate::store::CharacterKey;
use crate::world::homes::Home;

/// ACE's `House.MaxGuests`. The longest list in the captures had 100.
const MAX_GUESTS: usize = 128;
/// How many buckets the guest list has. The one with a guest in the captures had this,
/// and the empty one 32.
const LIST_BUCKETS: u16 = 128;

/// What the owner of a house wants. A name isn't one that exists yet.
pub(super) enum Order {
    Add(String),
    Remove(String),
    RemoveAll,
    SetOpen(bool),
    Boot(String),
    BootAll,
    List,
}

impl Order {
    pub(super) fn set_open(action_data: &[u8]) -> Option<Self> {
        let status = HouseSetOpenHouseStatus::read(&mut Cursor::new(action_data));
        status.ok().map(|it| Self::SetOpen(it.open_house))
    }

    /// An order that only takes a name.
    pub(super) fn with_name(action_data: &[u8], order: fn(String) -> Self) -> Option<Self> {
        let name = protocol::parse_name(action_data)?;
        // Longer ones don't exist, and are said back to the owner.
        let name = name.trim().chars().take(MAX_NAME_LENGTH).collect();
        Some(order(name))
    }
}

impl Connection {
    /// Do what the owner of a house wants. As in ACE, the account's other characters
    /// can't decide about it. Returns what the client is told.
    pub(super) async fn handle_house_order(&mut self, order: Option<Order>) -> Vec<Vec<u8>> {
        let Some(order) = order else {
            self.log("UNPARSEABLE_HOUSE_ORDER");
            return Vec::new();
        };
        if !self.flow.item_moves.allow((self.now_fn)(), "") {
            return self.build_error(WeenieError::YoureTooBusy);
        }
        self.settle_rents().await;
        let (id, _) = self.actor_identity();
        let account = self.flow.account.clone().unwrap_or_default();
        let Some(home) = self.world.home_of(&account) else {
            return self.build_error(WeenieError::YouMustOwnHouseToUseCommand);
        };
        if home.house.owner != id {
            return self.build_error(WeenieError::OnlyHouseOwnerCanUseCommand);
        }
        match order {
            Order::Add(name) => self.add_guest(&home, &name).await,
            Order::Remove(name) => self.remove_guest(&home, &name).await,
            Order::RemoveAll => self.remove_guests(&home).await,
            Order::SetOpen(is_open) => self.set_open(&home, is_open).await,
            Order::Boot(name) => self.boot(&home, &name),
            Order::BootAll => self.boot_all(&home),
            Order::List => self.build_guests(&home),
        }
    }

    async fn add_guest(&mut self, home: &Home, name: &str) -> Vec<Vec<u8>> {
        self.remove_deleted().await; // They could have the name.
        let guest = match self.store.find_character(CharacterKey::Name(name)).await {
            Ok(Some(guest)) => guest,
            Ok(None) => return self.build_textbox_string(&format!("{name} not found")),
            Err(err) => {
                self.log(&format!("STORE_ERROR find_character: {err}"));
                return Vec::new();
            }
        };
        let access = &home.house.access;
        if guest.id == home.house.owner {
            return self.build_textbox_string("You already have access to your house.");
        }
        if access.guests.contains_key(&guest.id) || home.residents.contains(&guest.id) {
            let text = format!("{} is already on your guest list.", guest.name);
            return self.build_textbox_string(&text);
        }
        if access.guests.len() >= MAX_GUESTS {
            let text =
                format!("Your guest list has already reached the maximum limit ({MAX_GUESTS})");
            return self.build_textbox_string(&text);
        }
        let mut access = access.clone();
        access.guests.insert(guest.id, guest.name.clone());
        if self.change_access(home, access).await.is_none() {
            return Vec::new();
        }
        self.world
            .tell_guest(guest.id, &home.house.owner_name, true);
        let text = format!("{} has been added to your guest list.", guest.name);
        let mut outputs = self.build_textbox_string(&text);
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// As in ACE, a guest who's in the house has to leave. Someone who was removed for good
    /// can have had the same name, so this can be more than one.
    async fn remove_guest(&mut self, home: &Arc<Home>, name: &str) -> Vec<Vec<u8>> {
        if home.house.owner_name.eq_ignore_ascii_case(name) {
            return self.build_textbox_string("You have permanent access to your house.");
        }
        let mut access = home.house.access.clone();
        let is_meant = |guest: &String| guest.eq_ignore_ascii_case(name);
        let mut removed = access.guests.clone();
        removed.retain(|_, guest| is_meant(guest));
        access.guests.retain(|_, guest| !is_meant(guest));
        // The one who was created last
        let Some(name) = removed.values().next_back().cloned() else {
            let text = format!("{name} is not on your guest list.");
            return self.build_textbox_string(&text);
        };
        let Some(booted) = self.dismiss(home, access, &removed).await else {
            return Vec::new();
        };
        let text = format!("{name} removed from your guest list.");
        let mut outputs = self.build_textbox_string(&text);
        outputs.extend(self.build_booted(&booted));
        outputs.extend(self.drain_mailbox());
        outputs
    }

    async fn remove_guests(&mut self, home: &Arc<Home>) -> Vec<Vec<u8>> {
        let removed = &home.house.access.guests;
        if removed.is_empty() {
            return self.build_textbox_string("Your house guest list is empty.");
        }
        let access = Access {
            guests: BTreeMap::new(),
            ..home.house.access
        };
        let Some(booted) = self.dismiss(home, access, removed).await else {
            return Vec::new();
        };
        let mut outputs = self.build_booted(&booted);
        let text = "You have removed all the guests from your house.";
        outputs.extend(self.build_textbox_string(text));
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// These aren't guests anymore. They have to leave, also if the house is open: as in
    /// ACE, they can come back then. Returns the names of those who were there, or `None`
    /// if nothing changed.
    async fn dismiss(
        &mut self,
        home: &Arc<Home>,
        access: Access,
        removed: &BTreeMap<u32, String>,
    ) -> Option<Vec<String>> {
        let mut booted = self.change_access(home, access).await?;
        let (id, _) = self.actor_identity();
        let now = (self.now_fn)();
        for (guest, name) in removed {
            booted.extend(self.world.boot(now, home, id, Some(name)));
            self.world.tell_guest(*guest, &home.house.owner_name, false);
        }
        Some(booted)
    }

    /// As in ACE, only the guests can stay when it's closed.
    async fn set_open(&mut self, home: &Home, is_open: bool) -> Vec<Vec<u8>> {
        if home.house.access.is_open == is_open {
            return self.build_textbox_string(if is_open {
                "You already have an open house."
            } else {
                "Your house is already closed to the public."
            });
        }
        let access = Access {
            is_open,
            ..home.house.access.clone()
        };
        let Some(booted) = self.change_access(home, access).await else {
            return Vec::new();
        };
        let mut outputs = self.build_textbox_string(if is_open {
            "Your house is now open to the public."
        } else {
            "Your house is now closed to the public."
        });
        outputs.extend(self.build_booted(&booted));
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// Store who can go in, and tell the world. Returns the names of those who had to
    /// leave, or `None` if it didn't change.
    async fn change_access(&mut self, home: &Home, access: Access) -> Option<Vec<String>> {
        let house = &home.house;
        let change = (house.house, house.owner);
        let stored = self
            .store
            .set_house_access(change.0, change.1, &house.access, &access)
            .await;
        match stored {
            Ok(true) => {
                let now = (self.now_fn)();
                let booted = self.world.set_access(now, home, access);
                if booted.is_none() {
                    self.refresh_homes().await;
                }
                Some(booted.unwrap_or_default())
            }
            Ok(false) => {
                self.refresh_homes().await;
                None
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR set_house_access: {err}"));
                self.refresh_homes().await;
                None
            }
        }
    }

    fn boot(&mut self, home: &Arc<Home>, name: &str) -> Vec<Vec<u8>> {
        let online = self.world.find(name).into_iter().next();
        let Some((name, _)) = online else {
            return self.build_textbox_string(&format!("{name} is not online."));
        };
        let (id, _) = self.actor_identity();
        let booted = self.world.boot((self.now_fn)(), home, id, Some(&name));
        if booted.is_empty() {
            return self.build_textbox_string(&format!("{name} is not on your property."));
        }
        self.build_booted(&booted)
    }

    fn boot_all(&mut self, home: &Arc<Home>) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let booted = self.world.boot((self.now_fn)(), home, id, None);
        if booted.is_empty() {
            let is_there = self.world.is_at_home(home, id);
            let other = if is_there { "else " } else { "" };
            let text = format!("There is no one {other}on your property.");
            return self.build_textbox_string(&text);
        }
        self.build_booted(&booted)
    }

    /// Tell the owner who had to leave.
    pub(super) fn build_booted(&mut self, names: &[String]) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        for name in names {
            outputs.extend(self.build_textbox_string(&format!("Booted {name} from your house.")));
        }
        outputs
    }

    /// Tell a player that they're a guest now, or not anymore. The first is retail's, and
    /// the second ACE's.
    pub(super) fn build_guest_news(&mut self, owner: &str, is_welcome: bool) -> Vec<Vec<u8>> {
        if is_welcome {
            let text = format!(
                "{owner} has added you to their home's guest list.  You now have access to their home."
            );
            return self.build_typed_textbox_string(&text, ChatFragmentType::Tell);
        }
        let text = format!("{owner} has removed you from their house guest list.");
        self.build_textbox_string(&text)
    }

    fn build_guests(&mut self, home: &Home) -> Vec<Vec<u8>> {
        let access = &home.house.access;
        let guests = access.guests.iter().map(|(id, name)| {
            let guest = GuestInfo {
                has_storage_permission: false,
                guest_name: name.clone(),
            };
            (ObjectId(*id), guest)
        });
        let roommates = home.residents.iter().copied().map(ObjectId);
        let list = protocol::encode_message(&HouseUpdateHAR {
            guest_list: HAR {
                version: RESTRICTIONS_VERSION,
                bitmask: if access.is_open { OPEN_HOUSE } else { 0 },
                monarch_id: ObjectId(0),
                guest_list: PackableHashTable {
                    count: access.guests.len() as u16,
                    max_size: LIST_BUCKETS,
                    table: guests.collect(),
                },
                roommate_list: PackableList {
                    count: home.residents.len() as u32,
                    list: roommates.collect(),
                },
            },
        });
        let (id, _) = self.actor_identity();
        self.build_ordered_game_event(id, GameEvent::HouseUpdateHAR as u32, &list)
    }
}
