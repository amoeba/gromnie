//! gromnie-server-core: the shared AC server logic.
//!
//! Driven identically by the Cloudflare Worker and the native local binary,
//! both of which inject a storage adapter (`Store`) — SQLite, in-memory
//! SQLite, or Cloudflare D1 (see `store`):
//!
//! ```no_run
//! use std::sync::Arc;
//! use gromnie_server_core::store::MemoryStore;
//! use gromnie_server_core::Connection;
//!
//! # async fn f() {
//! let mut conn = Connection::new(
//!     || 0.0,
//!     |_msg| {},
//!     Arc::new(MemoryStore::new()),
//! );
//! let replies = conn.handle_datagram(&[]).await;
//! conn.close().await;
//! # }
//! ```
//!
//! Handles the Asheron's Call login flow plus the basics needed to play:
//!   LoginRequest -> ConnectRequest -> TimeSync + DDDInterrogationMessage
//!   -> DDD_RESPONSE_UP_TO_DATE (client)
//!   -> LoginLoginCharacterSet + LoginWorldInfo (one packet) + DDDOnEndDDD
//!   -> DDDOnEndDDD echo (client) -> ACK
//!   -> LoginSendEnterWorldRequest (client) -> LoginEnterGameServerReady
//!   -> LoginSendEnterWorld (client) -> character info/chat channels +
//!      LoginCreatePlayer + ItemCreateObject + MovementPositionEvent + XP updates
//!
//! Also supports character creation (Character_SendCharGenResult) including
//! heritage/gender-based player setup persisted for world entry, storing the
//! chosen looks and clothes, which everyone sees (`looks`) and a barber can
//! change, movement
//! (Movement_MoveToState, Movement_AutonomousPosition and Movement_Jump), local
//! chat and emotes that everyone nearby gets (Communication_Talk,
//! Communication_Emote and Communication_SoulEmote), tells to one player in the
//! world (Communication_TalkDirectByName), the General, Trade, LFG and
//! Roleplay channels (Communication_TurbineChat), teleports (empty-payload teleport game actions),
//! training (attributes, vitals and skills), squelches and filters, AFK mode, friends
//! lists, titles, which channels a player listens to, logging off to character select,
//! deleting and restoring characters, and how long a character has been played
//! and when it was created. Players whose connections share a `world` can form fellowships.
//! They can also swear allegiance to each other, which lasts when they log off.
//! Characters carry the items that the operator gave them (`items`). NPCs stand in
//! the world, say a line to players who use them (`npcs`), and give them
//! experience for items that they want (`npc_emotes`). Monsters stand in it too
//! (`monsters`), and players can see their health. Portals take players somewhere
//! else (`portals`). Signs, doors and houses stand there as well (`fixtures`,
//! `houses`).
//!
//! Moderators that the operator chose can boot, ban and gag players from chat,
//! and players can report others (`moderation`). They have chat channels of their
//! own, and so do advocates, who can't do any of that.
//!
//! Accounts are auto-created on first login (any credentials accepted), without
//! characters: players have to create one, with a name that follows the retail
//! client's rules and that nobody else has. Durable accounts/characters live in
//! the configured `Store` (SQLite locally, D1 on the Worker).
//!
//! `connection` holds the per-connection state machine and its helpers;
//! `handshake` finds out which login is from the client,
//! `protocol` owns the wire types, `experience` the leveling/training math,
//! `skills` the skills and their costs, `movement` where characters are and how
//! they move, `fellowship` the fellowship rules, `allegiance` those of
//! allegiances, `squelch` whom players don't want to hear, `titles` what
//! characters can call themselves, `examine` what they see of each other,
//! `time_played` how long they have been
//! played, `world` what connections share, `recipes` what they can make out of items, `contracts` the list of
//! their quests, `throttle` how often things may
//! happen, `passwords` how those are stored, `tickets` what can take their place, `links` whose accounts those are for, and `store` the persistence
//! contract.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod allegiance;
mod alterations;
pub mod appearance;
mod armor;
pub mod augmentations;
mod bolts;
mod bows;
mod charter;
pub mod chests;
pub mod client_packets;
mod cloaks;
mod combat;
mod components;
mod connection;
pub mod contracts;
pub mod corpses;
mod deaths;
mod dyes;
mod emotes;
pub mod enchantments;
mod examine;
pub mod experience;
mod fellowship;
pub mod fixtures;
mod fragments;
pub mod hand_ins;
pub mod handshake;
mod healing;
mod hooks;
pub mod houses;
pub mod items;
mod killers;
pub mod links;
mod lockpicks;
pub mod looks;
mod mana_conversion;
pub mod moderation;
pub mod monsters;
mod movement;
mod name;
pub mod npc_emotes;
pub mod npc_looks;
pub mod npcs;
pub mod options;
pub mod ownership;
mod packet_keys;
pub mod passing_up;
pub mod passwords;
pub mod portals;
pub mod protocol;
mod received_packets;
pub mod recipes;
mod regeneration;
pub mod rooms;
mod salvage;
mod sent_packets;
pub mod shard_sql;
pub mod sheets;
pub mod shortcuts;
pub mod skills;
pub mod spells;
pub mod squelch;
pub mod stamps;
pub mod store;
mod tailoring;
mod throttle;
pub mod tickets;
pub mod ties;
mod time_played;
mod tinkering;
pub mod titles;
mod towns;
pub mod treasure;
pub mod vendors;
pub mod vitae;
pub mod world;

pub use connection::Connection;
