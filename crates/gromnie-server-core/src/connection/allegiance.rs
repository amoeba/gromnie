//! Allegiance game actions and events.

use std::io::Cursor;

use asheron_rs::enums::{Channel, CharacterOptions1, ConfirmationType, Gender, HeritageGroup};
use asheron_rs::gameactions::CommunicationChannelBroadcast;
use asheron_rs::gameevents::{AllegianceAllegianceInfoResponseEvent, AllegianceAllegianceUpdate};
use asheron_rs::readers::{ACDataType, read_bool, read_u32};
use asheron_rs::types::{
    AllegianceData, AllegianceHierarchy, AllegianceProfile, AllegianceRecord, Frame, LandcellId,
    ObjectId, PHashTable, PackableList, Position, Quaternion, Vector3,
};

use super::Connection;
use super::charter::parse_order;
use super::world_entry::{write_string16l, write_u32s};
use crate::allegiance::{Event, Kin, Listed, Options, Profile};
use crate::charter::Order;
use crate::experience::CharacterStats;
use crate::items::grouped;
use crate::protocol::{
    GAME_ACTION_ALLEGIANCE_BREAK, GAME_ACTION_ALLEGIANCE_INFO_REQUEST,
    GAME_ACTION_ALLEGIANCE_SWEAR, GAME_ACTION_ALLEGIANCE_UPDATE_REQUEST,
    GAME_ACTION_CHANNEL_BROADCAST, GAME_ACTION_CONFIRMATION_RESPONSE, encode_message,
    parse_character_option, read_short_string,
};
use crate::store::StoreError;
use crate::world::{Presence, SpeechKind, Standing};

const EVENT_ALLEGIANCE_UPDATE: u32 = 0x0020;
const EVENT_ALLEGIANCE_UPDATE_DONE: u32 = 0x01C8;
const EVENT_ALLEGIANCE_LOGIN_NOTIFICATION: u32 = 0x027A;
const EVENT_ALLEGIANCE_INFO_RESPONSE: u32 = 0x027C;
const EVENT_CHARACTER_CONFIRMATION_REQUEST: u32 = 0x0274;
const EVENT_CHARACTER_CONFIRMATION_DONE: u32 = 0x0276;

const CONFIRMATION_TYPE_OATH: u32 = ConfirmationType::SwearAllegiance as u32;

/// What a client asks for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    Swear { patron: u32 },
    Break { other: u32 },
    Answer { context: u32, accept: bool },
    RequestUpdate(bool),
    LookUp { name: String },
    Say(Kin, String),
    Order(Order),
}

/// Parse an allegiance game action. `None` if it isn't one or is malformed.
pub(super) fn parse_action(opcode: u32, data: &[u8]) -> Option<Action> {
    let mut cursor = Cursor::new(data);
    Some(match opcode {
        GAME_ACTION_ALLEGIANCE_SWEAR => Action::Swear {
            patron: read_u32(&mut cursor).ok()?,
        },
        GAME_ACTION_ALLEGIANCE_BREAK => Action::Break {
            other: read_u32(&mut cursor).ok()?,
        },
        GAME_ACTION_ALLEGIANCE_UPDATE_REQUEST => {
            Action::RequestUpdate(read_bool(&mut cursor).ok()?)
        }
        GAME_ACTION_ALLEGIANCE_INFO_REQUEST => Action::LookUp {
            name: read_short_string(&mut cursor)?,
        },
        GAME_ACTION_CONFIRMATION_RESPONSE
            if read_u32(&mut cursor).ok()? == CONFIRMATION_TYPE_OATH =>
        {
            Action::Answer {
                context: read_u32(&mut cursor).ok()?,
                accept: read_bool(&mut cursor).ok()?,
            }
        }
        GAME_ACTION_CHANNEL_BROADCAST => {
            let chat = CommunicationChannelBroadcast::read(&mut cursor).ok()?;
            let all = [
                Kin::Vassals,
                Kin::Patron,
                Kin::Monarch,
                Kin::CoVassals,
                Kin::Everyone,
            ];
            let kin = all
                .into_iter()
                .find(|kin| channel_of(*kin) == chat.channel)?;
            Action::Say(kin, chat.message)
        }
        _ => Action::Order(parse_order(opcode, data)?),
    })
}

fn channel_of(kin: Kin) -> Channel {
    match kin {
        Kin::Vassals => Channel::VASSALS,
        Kin::Patron => Channel::PATRON,
        Kin::Monarch => Channel::MONARCH,
        Kin::CoVassals => Channel::CO_VASSALS,
        Kin::Everyone => Channel::ALLEGIANCE_BROADCAST,
    }
}

/// A change to one option, by its number, unless it isn't about allegiances.
fn set_option(options: &mut Options, option: u32, on: bool) {
    match option {
        IGNORE_REQUESTS => options.ignore_offers = on,
        SHOW_LOGONS => options.show_logins = on,
        LISTEN_TO_CHAT => options.mute_chat = !on,
        _ => {}
    }
}

const IGNORE_REQUESTS: u32 = 0x01;
const SHOW_LOGONS: u32 = 0x18;
const LISTEN_TO_CHAT: u32 = 0x1B;

/// The first set of all of a player's options, with only those about
/// allegiances.
pub(super) fn to_client_options(options: Options) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(
        CharacterOptions1::IGNORE_ALLEGIANCE_REQUESTS,
        options.ignore_offers,
    );
    all.set(
        CharacterOptions1::DISPLAY_ALLEGIANCE_LOGON_NOTIFICATIONS,
        options.show_logins,
    );
    all.set(CharacterOptions1::HEAR_ALLEGIANCE_CHAT, !options.mute_chat);
    all
}

fn from_client_options(all: CharacterOptions1) -> Options {
    Options {
        ignore_offers: all.contains(CharacterOptions1::IGNORE_ALLEGIANCE_REQUESTS),
        show_logins: all.contains(CharacterOptions1::DISPLAY_ALLEGIANCE_LOGON_NOTIFICATIONS),
        mute_chat: !all.contains(CharacterOptions1::HEAR_ALLEGIANCE_CHAT),
    }
}

/// The payload of Allegiance_AllegianceUpdate.
fn encode_update(profile: Option<&Profile>, now: f64) -> Vec<u8> {
    encode_message(&AllegianceAllegianceUpdate {
        rank: profile.map_or(0, |profile| profile.rank),
        profile: to_client_profile(profile, now),
    })
}

/// Like in retail, this doesn't say anything about officers, the message of the
/// day or the lock. All of it is zero for a player without an allegiance, except
/// for the version of the layout, the size of the table and the bindstone's
/// rotation.
fn to_client_profile(profile: Option<&Profile>, now: f64) -> AllegianceProfile {
    let listed = profile.map_or(&[][..], |profile| &profile.listed);
    let mut members = listed.iter().map(|member| AllegianceRecord {
        tree_parent: ObjectId(member.parent),
        allegiance_data: to_client_member(member, now),
    });
    let monarch_data = members.next().map(|monarch| monarch.allegiance_data);
    let zero = Vector3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    AllegianceProfile {
        total_members: profile.map_or(0, |profile| profile.members),
        total_vassals: profile.map_or(0, |profile| profile.followers),
        hierarchy: AllegianceHierarchy {
            record_count: listed.len() as u16,
            old_version: 0xB,
            officers: PHashTable {
                packed_size: 1 << 24, // An index: 23 buckets, all empty
                table: Default::default(),
            },
            officer_titles: PackableList {
                count: 0,
                list: Vec::new(),
            },
            monarch_broadcast_time: 0,
            monarch_broadcasts_today: 0,
            spokes_broadcast_time: 0,
            spokes_broadcasts_today: 0,
            motd: String::new(),
            motd_set_by: String::new(),
            chat_room_id: profile.map_or(0, |profile| profile.room),
            bindpoint: Position {
                landcell: LandcellId(0),
                frame: Frame {
                    origin: zero.clone(),
                    orientation: Quaternion {
                        w: 1.0,
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                },
            },
            allegiance_name: profile.map_or(String::new(), |profile| profile.name.clone()),
            name_last_set_time: profile.map_or(0.0, |profile| profile.named_at) as u32,
            is_locked: false,
            approved_vassal: 0,
            monarch_data,
            records: members.collect(),
        },
    }
}

fn to_client_member(member: &Listed, now: f64) -> AllegianceData {
    // From ACE (`AllegianceIndex`), as asheron-rs has no names for them
    const LOGGED_IN: u32 = 0x1;
    const HAS_ALLEGIANCE_AGE: u32 = 0x4;
    const HAS_PACKED_LEVEL: u32 = 0x8;
    const PASSES_UP: u32 = 0x10;
    let record = &member.record;
    let online = if member.online { LOGGED_IN } else { 0 };
    let oath = record.oath.as_ref();
    let passes_up = match oath.is_some_and(|oath| oath.passes_up) {
        true => PASSES_UP,
        false => 0,
    };
    let service = oath.map(|oath| oath.service(record.merits.played, now));
    let service = service.unwrap_or_default();
    let skill = |level: u32| u16::try_from(level).unwrap_or(u16::MAX);
    // Clients choose these numbers when they create a character.
    let gender = u8::try_from(record.gender).ok();
    let heritage = u8::try_from(record.heritage_group).ok();
    AllegianceData {
        character_id: ObjectId(record.id),
        xp_cached: record.waiting,
        xp_tithed: oath.map_or(0, |oath| oath.passed_up),
        flags: HAS_ALLEGIANCE_AGE | HAS_PACKED_LEVEL | online | passes_up,
        gender: gender
            .and_then(|gender| Gender::try_from(gender).ok())
            .unwrap_or(Gender::Invalid),
        heritage: heritage
            .and_then(|heritage| HeritageGroup::try_from(heritage).ok())
            .unwrap_or(HeritageGroup::Invalid),
        rank: member.rank as u16,
        level: Some(record.level),
        loyalty: skill(record.merits.loyalty),
        leadership: skill(record.merits.leadership),
        time_online: Some(service.played as u64),
        allegiance_age: Some(service.sworn_for as u32),
        name: record.name.clone(),
    }
}

/// Experience that waited for a character, and its stats before and after it got that.
struct Collected {
    waited: u32,
    old: CharacterStats,
    new: CharacterStats,
}

impl Connection {
    /// Do what the client asked for. Returns what it's told, in order.
    pub(super) async fn handle_allegiance_action(&mut self, action: Action) -> Vec<Vec<u8>> {
        let action = match action {
            Action::Say(kin, text) => return self.say(SpeechKind::Kin(kin), text),
            action => action,
        };
        if matches!(&action, Action::Order(order) if order.is_speech())
            && let Some(refusal) = self.refuse_gagged()
        {
            return refusal;
        }
        let (id, name) = self.actor_identity();
        self.log(&format!("Allegiance of {name} ({id}): {action:?}"));
        let now = (self.now_fn)();
        let store = self.store.clone();
        let Some(presence) = &self.presence else {
            return Vec::new();
        };
        let mut answer = Vec::new();
        let result = match action {
            Action::Swear { patron } => presence.offer_oath(&*store, now, patron).await,
            Action::Answer { context, accept } => {
                presence.answer_offer(&*store, now, context, accept).await
            }
            Action::Order(order) => presence.order(&*store, now, &order).await,
            Action::Break { other } => presence.break_oath(&*store, other).await,
            Action::RequestUpdate(true) if presence.may_look_up(now) => {
                let loaded = self.world.load_oaths(&*store).await;
                answer = match loaded {
                    Ok(()) => self.build_standing(true),
                    Err(_) => self.build_textbox_string(NOT_LOADED),
                };
                loaded
            }
            // The client gets updates whether it wants them or not.
            Action::RequestUpdate(_) | Action::Say(..) => Ok(()),
            Action::LookUp { name } => {
                let found = presence.look_up(&*store, now, &name).await;
                answer = match found {
                    Ok(Ok((member, profile))) => {
                        let payload = encode_message(&AllegianceAllegianceInfoResponseEvent {
                            target_id: ObjectId(member),
                            profile: to_client_profile(Some(&profile), now),
                        });
                        self.build_ordered_game_event(id, EVENT_ALLEGIANCE_INFO_RESPONSE, &payload)
                    }
                    Ok(Err(text)) => self.build_textbox_string(text),
                    Err(err) => {
                        self.log(&format!("STORE_ERROR allegiance_members: {err}"));
                        self.build_textbox_string(NOT_LOADED)
                    }
                };
                Ok(())
            }
        };
        if let Err(err) = result {
            self.log(&format!("STORE_ERROR allegiance of {name} ({id}): {err}"));
        }
        answer.extend(self.drain_mailbox());
        answer
    }

    /// Make sure that the world knows who swore to whom. If that fails, the
    /// client isn't told about an allegiance until it works. Returns whether it
    /// did.
    pub(super) async fn load_oaths(&self) -> bool {
        let loaded: Result<(), StoreError> = self.world.load_oaths(&*self.store).await;
        if let Err(err) = &loaded {
            self.log(&format!("STORE_ERROR allegiance_members: {err}"));
        }
        // The store can still have gags that are over.
        self.world.expire((self.now_fn)());
        loaded.is_ok()
    }

    /// Tell the client about its allegiance after entering the world, if it has
    /// one.
    pub(super) fn build_first_standing(&mut self) -> Vec<Vec<u8>> {
        self.build_standing(false)
    }

    /// Give the character the experience that its vassals earned for it while it wasn't in
    /// the world. Returns what the client is told, which retail sent before anything else
    /// about the allegiance. If the store fails, it waits for the next time. The character's
    /// items have to be locked.
    pub(super) async fn collect_waiting(&mut self) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let collected = match self.store_waiting(id).await {
            Ok(collected) => collected,
            Err(err) => {
                self.log(&format!("STORE_ERROR collect_experience({id}): {err}"));
                return Vec::new();
            }
        };
        let Some(Collected { waited, old, new }) = collected else {
            return Vec::new();
        };
        self.world.forget_waiting(id, waited.into());
        let gained = new.total_experience - old.total_experience;
        self.show_stats(&new);
        let mut outputs = self.settle_gain(&new, old.granted_level(), gained);
        let text = format!(
            "Your Vassals have produced experience points for you. Taking your skills as a leader into account, you gain {} xp.",
            grouped(waited.into())
        );
        outputs.extend(self.build_textbox_string(&text));
        outputs
    }

    /// Returns `None` if nothing waits for the character.
    async fn store_waiting(&self, id: u32) -> Result<Option<Collected>, StoreError> {
        const ATTEMPTS: usize = 5;
        for _ in 0..ATTEMPTS {
            let waited = self.store.waiting_experience(id).await?;
            if waited == 0 {
                return Ok(None);
            }
            let old = self.store.get_stats(id).await?;
            let old = old.ok_or_else(|| StoreError::new("the character has no stats"))?;
            let mut new = old.clone();
            new.receive_experience(waited.into());
            let stored = self.store.collect_experience(id, &old, &new, waited);
            if stored.await? {
                return Ok(Some(Collected { waited, old, new }));
            }
            // A vassal earned more in between.
        }
        Err(StoreError::new("it changes all the time"))
    }

    /// Tell the client what its player sees of the allegiance now, and in which
    /// room it can chat if that changed. Without an allegiance, it's only told if
    /// `always` or if it had one. The first time after entering the world, this
    /// comes with the message of the day.
    fn build_standing(&mut self, always: bool) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let standing = self.presence.as_ref().and_then(|it| it.standing(now));
        let Some(Standing { profile, listens }) = standing else {
            return Vec::new();
        };
        let (id, _) = self.actor_identity();
        let mut outputs = Vec::new();
        let awaits_motd = std::mem::take(&mut self.flow.awaits_motd);
        let room = profile.as_ref().map_or(0, |profile| profile.room);
        let old_room = std::mem::replace(&mut self.flow.allegiance_room, room);
        // The client doesn't take its own rank from the profile.
        let rank = profile.as_ref().map_or(0, |profile| profile.rank);
        if rank != std::mem::replace(&mut self.flow.allegiance_rank, rank) {
            outputs.extend(self.build_rank_update(rank));
        }
        if profile.is_none() && old_room == 0 && !always {
            return outputs;
        }
        if room != old_room {
            if listens && old_room != 0 {
                outputs.extend(self.build_left_chat_channel(id, CHANNEL_NAME));
            }
            if listens && room != 0 {
                outputs.extend(self.build_joined_chat_channel(id, CHANNEL_NAME));
            }
            outputs.extend(self.build_chat_room_tracker(id));
        }
        let payload = encode_update(profile.as_ref(), (self.now_fn)());
        outputs.extend(self.build_ordered_game_event(id, EVENT_ALLEGIANCE_UPDATE, &payload));
        let no_error = 0u32.to_le_bytes();
        outputs.extend(self.build_ordered_game_event(id, EVENT_ALLEGIANCE_UPDATE_DONE, &no_error));
        let motd = self.presence.as_ref().and_then(Presence::motd);
        if let Some(motd) = motd.filter(|_| awaits_motd) {
            outputs.extend(self.build_textbox_string(&motd));
        }
        outputs
    }

    pub(super) fn build_allegiance_event(&mut self, event: Event) -> Vec<Vec<u8>> {
        let mut payload = Vec::new();
        let opcode = match event {
            Event::Changed => {
                // It can already have seen this, because it asked.
                let presence = self.presence.as_ref();
                return if presence.is_some_and(Presence::has_allegiance_news) {
                    self.build_standing(false)
                } else {
                    Vec::new()
                };
            }
            Event::Text(text) => return self.build_textbox_string(&text),
            Event::BootedFromChat => {
                let (id, _) = self.actor_identity();
                let mut outputs = self.build_textbox_string(BOOTED_FROM_CHAT);
                if self.flow.allegiance_room != 0 {
                    outputs.extend(self.build_left_chat_channel(id, CHANNEL_NAME));
                    outputs.extend(self.build_chat_room_tracker(id));
                }
                return outputs;
            }
            Event::Offer { context, name } => {
                write_u32s(&mut payload, &[CONFIRMATION_TYPE_OATH, context]);
                write_string16l(&mut payload, &name);
                EVENT_CHARACTER_CONFIRMATION_REQUEST
            }
            Event::OfferDone { context } => {
                write_u32s(&mut payload, &[CONFIRMATION_TYPE_OATH, context]);
                EVENT_CHARACTER_CONFIRMATION_DONE
            }
            Event::Login { member, online } => {
                write_u32s(&mut payload, &[member, online.into()]);
                EVENT_ALLEGIANCE_LOGIN_NOTIFICATION
            }
        };
        let (id, _) = self.actor_identity();
        self.build_ordered_game_event(id, opcode, &payload)
    }

    /// Give the client what `speaker` said to these relatives.
    pub(super) fn build_kin_chat(
        &mut self,
        kin: Kin,
        speaker_id: u32,
        speaker: &str,
        text: &str,
    ) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let speaker = if speaker_id == id { "" } else { speaker };
        self.build_channel_broadcast(channel_of(kin), speaker, text)
    }

    /// Change an option about allegiances. `None` if this is about another one,
    /// and otherwise what the client is told.
    pub(super) async fn handle_allegiance_option(&mut self, data: &[u8]) -> Option<Vec<Vec<u8>>> {
        let (option, on) = parse_character_option(data)?;
        if ![IGNORE_REQUESTS, SHOW_LOGONS, LISTEN_TO_CHAT].contains(&option) {
            return None;
        }
        let mut outputs = Vec::new();
        let is_booted = |presence: &Option<Presence>| {
            let presence = presence.as_ref();
            presence.is_some_and(Presence::is_booted_from_chat)
        };
        if on && option == LISTEN_TO_CHAT && is_booted(&self.presence) {
            let rejoin = Action::Order(Order::RejoinChat);
            outputs = self.handle_allegiance_action(rejoin).await;
            if is_booted(&self.presence) {
                return Some(outputs);
            }
        }
        let changed = self.choose(|options| set_option(options, option, on)).await;
        let (id, _) = self.actor_identity();
        if changed && option == LISTEN_TO_CHAT && self.flow.allegiance_room != 0 {
            outputs.extend(if on {
                self.build_joined_chat_channel(id, CHANNEL_NAME)
            } else {
                self.build_left_chat_channel(id, CHANNEL_NAME)
            });
            outputs.extend(self.build_chat_room_tracker(id));
        }
        Some(outputs)
    }

    /// Set all options about allegiances at once.
    pub(super) async fn set_allegiance_options(&self, all: CharacterOptions1) {
        self.choose(|options| *options = from_client_options(all))
            .await;
    }

    /// Change and store what the player chose. Returns whether it was still
    /// theirs to change.
    async fn choose(&self, change: impl FnOnce(&mut Options)) -> bool {
        let presence = self.presence.as_ref();
        let Some(options) = presence.and_then(|p| p.choose(change)) else {
            return false;
        };
        self.save(|stats| stats.allegiance = options).await;
        true
    }
}

const NOT_LOADED: &str = "Couldn't look that up. Try again later.";

/// What the client calls the channel for allegiance chat.
const CHANNEL_NAME: &str = "Allegiance";

/// As in retail, except for the officer's reason. That would be a way to say
/// something to someone who squelched the officer.
const BOOTED_FROM_CHAT: &str =
    "You have been booted from your allegiance chat room. Use \"@allegiance chat on\" to rejoin.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passing_up::Merits;
    use crate::store::{MemberRecord, Oath};

    #[test]
    fn options_survive_a_client() {
        for bits in 0..8 {
            let options = Options {
                ignore_offers: bits & 1 != 0,
                show_logins: bits & 2 != 0,
                mute_chat: bits & 4 != 0,
            };
            assert_eq!(from_client_options(to_client_options(options)), options);
        }
        // What a client sets on its own, according to ACE
        let defaults = CharacterOptions1::from_bits_retain(0x50C4_A54A);
        assert_eq!(from_client_options(defaults), Options::default());
    }

    #[test]
    fn nobody_has_an_empty_profile() {
        // Like in retail, whose message has 16 more bytes for its headers
        let payload = encode_update(None, 0.0);
        assert_eq!(payload.len(), 100);
        let nonzero: Vec<usize> = (0..100).filter(|at| payload[*at] != 0).collect();
        assert_eq!(nonzero, [14, 19, 70, 71], "version, buckets and rotation");
    }

    #[test]
    fn an_update_has_everyone_in_order() {
        let listed = |id, name: &str, sworn_at: Option<f64>, parent, rank, online| Listed {
            record: MemberRecord {
                id,
                account: String::new(),
                name: name.to_string(),
                heritage_group: 2,
                gender: 2,
                level: id + 100,
                oath: sworn_at.map(|sworn_at| Oath {
                    patron: parent,
                    sworn_at,
                    played_at: 50,
                    passes_up: online,
                    passed_up: id * 1000,
                }),
                merits: Merits {
                    loyalty: id * 10,
                    leadership: id * 20,
                    played: 80,
                },
                waiting: id * 7,
            },
            parent,
            rank,
            online,
        };
        let profile = Profile {
            rank: 1,
            members: 3,
            followers: 2,
            room: 0x1001,
            name: "Caf\u{e9}".to_string(),
            named_at: 77.5,
            listed: vec![
                listed(1, "Mo", None, 0, 2, true),
                // An oath can't be from the future, but clocks can change.
                listed(3, "Vassal", Some(1001.0), 1, 1, false),
                listed(2, "Bo", Some(900.0), 1, 0, true),
            ],
        };
        let words = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let expected: [Vec<u8>; 13] = [
            words(&[1, 3, 2, 3 | 0xB << 16, 1 << 24, 0, 0, 0, 0, 0, 0, 0]),
            words(&[0x1001, 0, 0, 0, 0, 1f32.to_bits(), 0, 0, 0]),
            b"\x04\0Caf\xE9\0\0".to_vec(),
            words(&[77, 0, 0]),
            words(&[1, 7, 0, 0xD]),
            b"\x02\x02\x02\0".to_vec(),
            words(&[101, 10 | 20 << 16, 0, 0]),
            b"\x02\0Mo".to_vec(),
            [
                words(&[1, 3, 21, 3000, 0xC]),
                b"\x02\x02\x01\0".to_vec(),
                words(&[103, 30 | 60 << 16, 30, 0]),
            ]
            .concat(),
            b"\x06\0Vassal".to_vec(),
            words(&[1, 2, 14, 2000, 0x1D]),
            b"\x02\x02\0\0".to_vec(),
            [words(&[102, 20 | 40 << 16, 30, 100]), b"\x02\0Bo".to_vec()].concat(),
        ];
        assert_eq!(encode_update(Some(&profile), 1000.0), expected.concat());
    }

    #[test]
    fn lengths_are_not_trusted() {
        for opcode in [
            GAME_ACTION_ALLEGIANCE_INFO_REQUEST,
            GAME_ACTION_CHANNEL_BROADCAST,
        ] {
            let channel = Channel::PATRON.bits().to_le_bytes();
            let prefix = match opcode {
                GAME_ACTION_CHANNEL_BROADCAST => &channel[..],
                _ => &[],
            };
            for text in [&b"\xFF\xFF\xFF\xFF\xFF\x7F"[..], b"\x09\0Hi", b"\x02"] {
                let data = [prefix, text].concat();
                assert_eq!(parse_action(opcode, &data), None);
            }
            assert!(parse_action(opcode, &[prefix, b"\x02\0Hi"].concat()).is_some());
        }
    }

    #[test]
    fn clients_only_get_heritages_that_exist() {
        let member = |heritage_group, gender| {
            let listed = Listed {
                record: MemberRecord {
                    id: 1,
                    account: String::new(),
                    name: "Mo".to_string(),
                    level: 1,
                    heritage_group,
                    gender,
                    oath: None,
                    merits: Merits::default(),
                    waiting: 0,
                },
                parent: 0,
                rank: 0,
                online: false,
            };
            let data = to_client_member(&listed, 0.0);
            (data.heritage, data.gender)
        };
        assert_eq!(member(13, 1), (HeritageGroup::OlthoiAcid, Gender::Male));
        for (heritage, gender) in [(14, 3), (257, 258), (u32::MAX, u32::MAX)] {
            let expected = (HeritageGroup::Invalid, Gender::Invalid);
            assert_eq!(member(heritage, gender), expected);
        }
    }
}
