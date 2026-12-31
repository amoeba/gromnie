//! Fellowship game actions and events, as ACE encodes them.

use asheron_rs::enums::{Channel, CharacterOptions1, FellowUpdateType, Sound, WeenieError};
use asheron_rs::gameevents::{
    CommunicationChannelBroadcast, FellowshipDismiss, FellowshipFullUpdate, FellowshipQuit,
    FellowshipUpdateFellow,
};
use asheron_rs::types::{self, ObjectId, PackableHashTable};

use super::Connection;
use super::world_entry::{
    EVENT_COMMUNICATION_WEENIE_ERROR, EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
    encode_weenie_error, encode_weenie_error_with_string, write_string16l, write_u32s,
};
use crate::experience::CharacterStats;
use crate::fellowship::{Action, Error, Event, Fellow, Loot, NotInvited, Sharing, Snapshot};
use crate::protocol::{CONFIRMATION_TYPE_FELLOWSHIP, encode_message};
use crate::world::{News, Presence, Sighting};

const EVENT_FELLOWSHIP_QUIT: u32 = 0x00A3;
const EVENT_FELLOWSHIP_DISMISS: u32 = 0x00A4;
const EVENT_FELLOWSHIP_UPDATE_DONE: u32 = 0x01C9;
const EVENT_FELLOWSHIP_FULL_UPDATE: u32 = 0x02BE;

const EVENT_FELLOWSHIP_DISBAND: u32 = 0x02BF;
const EVENT_FELLOWSHIP_UPDATE_FELLOW: u32 = 0x02C0;
const EVENT_COMMUNICATION_CHANNEL_BROADCAST: u32 = 0x0147;
const EVENT_CHARACTER_CONFIRMATION_REQUEST: u32 = 0x0274;
const EVENT_CHARACTER_CONFIRMATION_DONE: u32 = 0x0276;

// WeenieErrorWithString values from ACE.
const NOW_OPEN: u32 = 0x050B;
const NOW_CLOSED: u32 = 0x050C;
const NOW_LEADER: u32 = 0x050D;
const PASSED_LEADERSHIP: u32 = 0x050E;

/// `IgnoreFellowshipRequests` in ACE's CharacterOption, which asheron-rs has no name for.
const IGNORE_INVITATIONS: u32 = 0x02;

/// The first set of all of a player's options, with only the one about invitations.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(
        CharacterOptions1::IGNORE_FELLOWSHIP_REQUESTS,
        !stats.accepts_invitations,
    );
    all
}

/// What the inviter reads in the retail captures of January 2017. ACE has the first with a
/// small f, and an error next to it, which wasn't there in retail.
fn describe_not_invited(reason: NotInvited, name: &str) -> String {
    match reason {
        NotInvited::Unwilling => format!("{name} is not accepting Fellowship requests."),
        NotInvited::OwnFellow => format!("{name} is already in your fellowship."),
        NotInvited::OthersFellow => format!("{name} is already a member of a Fellowship."),
        NotInvited::Busy => format!("{name} is busy."),
    }
}

/// What a player reads about loot. All of it is from the retail captures of January 2017.
fn describe_loot(loot: &Loot) -> Vec<String> {
    match loot {
        Loot::Shared(name) => vec![
            format!("{name} has given you permission to loot his or her kills."),
            format!("{name} may now loot your kills."),
        ],
        Loot::Lost(name) => vec![format!(
            "You have lost permission to loot the kills of {name}."
        )],
        Loot::Ended(name) => vec![format!(
            "You no longer have permission to loot the kills of {name}."
        )],
        Loot::AllEnded => {
            vec!["You no longer have permission to loot anyone else's kills.".into()]
        }
        Loot::Revoked(name) => vec![format!("{name} may no longer loot your kills.")],
        Loot::NeverShared(name) => {
            vec![format!(
                "{name} does not have permission to loot your kills."
            )]
        }
    }
}

/// The WeenieError code for an error, or a text if there is none.
fn error_code(error: Error) -> Result<u32, &'static str> {
    Ok(match error {
        Error::AlreadyInviting => WeenieError::YoureTooBusy as u32, // As in the captures
        Error::MustBeLeader => 0x041D,                              // YouMustBeLeaderOfFellowship
        Error::Full => 0x041E,                                      // YourFellowshipIsFull
        Error::NameNotPermitted => 0x041F,                          // FellowshipNameIsNotPermitted
        Error::TimedOut => 0x04DC,                                  // FellowshipTimeout
        Error::NotInFellowship => 0x050F,                           // YouDoNotBelongToAFellowship
        Error::AlreadyInFellowship => return Err("You are already in a fellowship."),
        Error::TargetIsSelf => return Err("You can't do that to yourself."),
        Error::TargetUnavailable => return Err("That player isn't available."),
        Error::TargetNotFellow => return Err("That player isn't in your fellowship."),
        Error::MessageTooLong => return Err("That message is too long."),
    })
}

/// The payload of Fellowship_FullUpdate.
fn encode_full_update(fellowship: &Snapshot) -> Vec<u8> {
    // How many buckets the hash tables have: ACE's
    const MEMBER_BUCKETS: u16 = 16;
    const OTHER_BUCKETS: u16 = 32;
    let members = fellowship.members.iter();
    encode_message(&FellowshipFullUpdate {
        fellowship: types::Fellowship {
            members: PackableHashTable {
                count: fellowship.members.len() as u16,
                max_size: MEMBER_BUCKETS,
                table: members.map(|it| (ObjectId(it.id), to_client(it))).collect(),
            },
            name: fellowship.name.clone(),
            leader_id: ObjectId(fellowship.leader),
            share_xp: fellowship.sharing != Sharing::Nothing,
            // In the captures, it's off if they share nothing.
            even_xp_split: fellowship.sharing == Sharing::Evenly,
            open: fellowship.open,
            locked: false,
            recently_departed: PackableHashTable {
                count: 0,
                max_size: OTHER_BUCKETS,
                table: Default::default(),
            },
            locks: PackableHashTable {
                count: 0,
                max_size: OTHER_BUCKETS,
                table: Default::default(),
            },
        },
    })
}

fn to_client(fellow: &Fellow) -> types::Fellow {
    let [max_health, max_stamina, max_mana] = fellow.max_vitals;
    let [current_health, current_stamina, current_mana] = fellow.vitals;
    types::Fellow {
        xp_cached: 0,
        lum_cached: 0,
        level: fellow.level,
        max_health,
        max_stamina,
        max_mana,
        current_health,
        current_stamina,
        current_mana,
        share_loot: fellow.shares_loot,
        name: fellow.name.clone(),
    }
}

/// The payload of Fellowship_UpdateFellow. Clients take all of it, whatever its
/// type is: that only says what to draw again.
fn encode_fellow(fellow: &Fellow, update_type: FellowUpdateType) -> Vec<u8> {
    encode_message(&FellowshipUpdateFellow {
        object_id: ObjectId(fellow.id),
        fellow: to_client(fellow),
        update_type,
    })
}

impl Connection {
    /// Do what the client asked for. Returns what it's told, in order.
    pub(crate) fn handle_fellowship_action(&mut self, action: Action) -> Vec<Vec<u8>> {
        // Members see the name, and so does everyone who's invited.
        if let Action::Create { .. } | Action::Say(_) = action
            && let Some(refusal) = self.refuse_gagged()
        {
            return refusal;
        }
        self.log(&format!("Fellowship: {action:?}"));
        let now = (self.now_fn)();
        if let Some(presence) = &self.presence {
            presence.act(now, action);
        }
        self.drain_mailbox()
    }

    /// Change the option to ignore invitations, if it's that one. Returns whether it is.
    pub(super) async fn handle_invitation_option(&self, option: u32, on: bool) -> bool {
        if option == IGNORE_INVITATIONS {
            self.accept_invitations(!on).await;
        }
        option == IGNORE_INVITATIONS
    }

    pub(super) async fn set_invitation_option(&self, all: CharacterOptions1) {
        self.accept_invitations(!all.contains(CharacterOptions1::IGNORE_FELLOWSHIP_REQUESTS))
            .await;
    }

    pub(super) fn accept_all_invitations(&self, on: bool) {
        if let Some(presence) = &self.presence {
            presence.accept_at_once(on);
        }
    }

    /// Set whether the player shares loot, from the next fellowship on.
    pub(super) fn offer_loot(&self, on: bool) {
        if let Some(presence) = &self.presence {
            presence.offer_loot(on);
        }
    }

    async fn accept_invitations(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.accept_invitations(on)) {
            self.save(|stats| stats.accepts_invitations = on).await;
        }
    }

    /// Build the packets for all that the world has for this client so far.
    pub(super) fn drain_mailbox(&mut self) -> Vec<Vec<u8>> {
        let mut outputs = Vec::new();
        while let Some(event) = self.presence.as_mut().and_then(Presence::try_next) {
            outputs.extend(self.build_news(event));
        }
        // Someone else can have what the character wore.
        outputs.extend(self.end_worn_spells());
        if self.presence.as_ref().is_some_and(Presence::is_replaced) {
            if let Some(logging_off) = &mut self.logging_off {
                // If it isn't there yet, `next_push` waits for it.
                if let Some(roster) = logging_off.roster.take() {
                    outputs.extend(self.finish_log_off(roster));
                }
                return outputs;
            }
            self.presence = None;
            self.log("Another connection plays this character now");
            outputs.extend(self.end_lost_attack());
            let text = "Your character has entered the world from somewhere else.";
            outputs.extend(self.build_textbox_string(text));
        }
        outputs
    }

    pub(super) fn build_news(&mut self, news: News) -> Vec<Vec<u8>> {
        match news {
            News::Fellowship(event) => self.build_fellowship_event(event),
            News::Allegiance(event) => self.build_allegiance_event(event),
            News::Heard(speech) => self.build_heard(&speech),
            News::Told(tell) => self.build_told(&tell),
            News::Fireworks(id) => {
                let sees = self.presence.as_ref().is_some_and(|p| p.sees(id));
                if sees {
                    self.build_fireworks(id)
                } else {
                    Vec::new()
                }
            }
            News::Attunes(lifestone) => self.build_sound_of(lifestone, Sound::LifestoneOn, 1.0),
            News::Answered(id) => self.build_sound_of(id, super::altars::ANSWER, 1.0),
            News::Starts(text) => self.build_starts(&text),
            News::Tinkered(text) => self.build_tinkered(&text),
            News::Augmented(text) | News::Permit(text) => self.build_textbox_string(&text),
            News::Players => self.build_sightings(),
            News::Assessed(name) => self.build_assessed(&name),
            News::Friends => self.build_changed_friends(),
            News::PageDue => {
                self.start_waiting_work();
                Vec::new()
            }
            News::Rent(news) => self.build_rent_news(news),
            News::Guest { owner, news } => self.build_guest_news(&owner, news),
            News::Offered { from, gift } => {
                self.build_textbox_string(&format!("{from} tries to give you {gift}."))
            }
        }
    }

    /// Show the client who and what came or moved, and remove who left.
    pub(super) fn build_sightings(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let sightings = self.presence.as_mut().map(|presence| presence.look(now));
        let mut outputs = Vec::new();
        for sighting in sightings.unwrap_or_default() {
            outputs.extend(match sighting {
                Sighting::Displaced(displaced) => self.build_displaced(displaced),
                Sighting::Shown(shown) => {
                    let (id, _) = self.actor_identity();
                    self.build_visibility(id, shown)
                }
                Sighting::Appeared(avatar, state) => self.build_appearance(&avatar, state),
                Sighting::NpcAppeared(npc, state) => self.build_npc(&npc, &state),
                Sighting::MonsterAppeared(monster, bearing) => {
                    self.build_monster(&monster, bearing)
                }
                Sighting::CorpseAppeared(corpse) => self.build_corpse(&corpse),
                Sighting::PortalAppeared(portal) => self.build_portal(&portal),
                Sighting::PetAppeared(pet, bearing, owner) => self.build_pet(&pet, bearing, owner),
                Sighting::FixtureAppeared(fixture, door, tenancy, hung) => {
                    self.build_fixture(&fixture, door, &tenancy, &hung)
                }
                Sighting::HookChanged(fixture, tenancy, hung) => {
                    self.build_hook(&fixture, &tenancy, &hung)
                }
                Sighting::HookTurned(id, hung) => self.build_hook_turned(id, &hung),
                Sighting::TenancyChanged(fixture, tenancy) => {
                    self.build_tenancy(&fixture, &tenancy)
                }
                Sighting::AccessChanged(fixture, tenancy) => {
                    self.build_restrictions(&fixture, &tenancy)
                }
                Sighting::DoorMoved(id, door) => self.build_door_moved(id, door),
                Sighting::AltarUsed(id, uses, answer) => self.build_altar_used(id, uses, answer),
                Sighting::LockTurned(id, chest) => self.build_lock_turned(id, chest),
                Sighting::Restyled(id, appearance, number) => {
                    self.build_look(id, &appearance, number)
                }
                Sighting::Turned(id, status, number) => {
                    self.build_killer_status(id, status, number)
                }
                Sighting::Moved(id, changes) => self.build_changes(id, changes),
                Sighting::Vanished(id, hidden) => self.build_visibility(id, hidden),
                Sighting::Left(id) => self.build_player_delete_object(id),
                Sighting::ItemAppeared(item, spot) => self.build_ground_item(&item, spot),
                Sighting::ItemLeft(id) => self.build_ground_item_gone(id),
                Sighting::Holds(held) => self.build_held_item(&held),
                Sighting::PutAway(id) => self.build_put_away(id),
                Sighting::Fight(fight) => self.build_fight(fight),
                Sighting::Received(delivery) => {
                    let clothes = self.flow.wardrobe.clothes.clone();
                    let mut told = self.build_delivery(delivery);
                    told.extend(self.show_clothes(&clothes));
                    told
                }
            });
        }
        outputs
    }

    /// What someone said in a chat channel. The speaker's own copy has no name,
    /// which clients show as "You say".
    pub(super) fn build_channel_broadcast(
        &mut self,
        channel: Channel,
        sender_name: &str,
        message: &str,
    ) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = encode_message(&CommunicationChannelBroadcast {
            channel,
            sender_name: sender_name.to_string(),
            message: message.to_string(),
        });
        self.build_ordered_game_event(id, EVENT_COMMUNICATION_CHANNEL_BROADCAST, &payload)
    }

    fn build_fellowship_event(&mut self, event: Event) -> Vec<Vec<u8>> {
        let with_string = |error, text: &str| {
            (
                EVENT_COMMUNICATION_WEENIE_ERROR_WITH_STRING,
                encode_weenie_error_with_string(error, text),
            )
        };
        let (opcode, payload) = match event {
            Event::Update(fellowship) => (
                EVENT_FELLOWSHIP_FULL_UPDATE,
                encode_full_update(&fellowship),
            ),
            Event::Joined(fellow) => {
                let payload = encode_fellow(&fellow, FellowUpdateType::FullUpdate);
                (EVENT_FELLOWSHIP_UPDATE_FELLOW, payload)
            }
            Event::Vitals(fellow) => {
                let payload = encode_fellow(&fellow, FellowUpdateType::UpdateVitals);
                (EVENT_FELLOWSHIP_UPDATE_FELLOW, payload)
            }
            Event::Level(fellow) => {
                let payload = encode_fellow(&fellow, FellowUpdateType::UpdateStats);
                let (id, _) = self.actor_identity();
                // Whoever it is reads about it with the rest of what they gained.
                let mut outputs = if fellow.id == id {
                    Vec::new()
                } else {
                    let text = format!("{} is now level {}!", fellow.name, fellow.level);
                    self.build_textbox_string(&text)
                };
                let update = EVENT_FELLOWSHIP_UPDATE_FELLOW;
                outputs.extend(self.build_ordered_game_event(id, update, &payload));
                return outputs;
            }
            Event::UpdateDone => (EVENT_FELLOWSHIP_UPDATE_DONE, Vec::new()),
            Event::Quit(id) => {
                let object_id = ObjectId(id);
                let quit = FellowshipQuit { object_id };
                (EVENT_FELLOWSHIP_QUIT, encode_message(&quit))
            }
            Event::Dismiss(id) => {
                let object_id = ObjectId(id);
                let dismiss = FellowshipDismiss { object_id };
                (EVENT_FELLOWSHIP_DISMISS, encode_message(&dismiss))
            }
            Event::Disband => (EVENT_FELLOWSHIP_DISBAND, Vec::new()),
            Event::Loot(loot) => {
                let texts = describe_loot(&loot).into_iter();
                return texts
                    .flat_map(|text| self.build_textbox_string(&text))
                    .collect();
            }
            Event::SetOpen(true, fellowship) => with_string(NOW_OPEN, &fellowship),
            Event::SetOpen(false, fellowship) => with_string(NOW_CLOSED, &fellowship),
            Event::NewLeader(name) => with_string(NOW_LEADER, &name),
            Event::PassedLeadership(name) => with_string(PASSED_LEADERSHIP, &name),
            Event::Invite { context, inviter } => {
                let mut payload = Vec::new();
                write_u32s(&mut payload, &[CONFIRMATION_TYPE_FELLOWSHIP, context]);
                write_string16l(&mut payload, &inviter);
                (EVENT_CHARACTER_CONFIRMATION_REQUEST, payload)
            }
            Event::InviteDone { context } => {
                let mut payload = Vec::new();
                write_u32s(&mut payload, &[CONFIRMATION_TYPE_FELLOWSHIP, context]);
                (EVENT_CHARACTER_CONFIRMATION_DONE, payload)
            }
            Event::Chat { sender, message } => {
                return self.build_channel_broadcast(Channel::FELLOW, &sender, &message);
            }
            Event::NotInvited(reason, name) => {
                return self.build_textbox_string(&describe_not_invited(reason, &name));
            }
            // The next three are in the captures like this, without an error.
            Event::Declined(name) => {
                let text = format!("{name} has declined your offer of fellowship.");
                return self.build_textbox_string(&text);
            }
            Event::Unanswered(name) => {
                let text = format!("{name} did not respond to your offer of fellowship.");
                return self.build_textbox_string(&text);
            }
            Event::TooLate(name) => {
                let text =
                    format!("You waited too long to confirm the fellowship offered by {name}.");
                return self.build_textbox_string(&text);
            }
            Event::Error(error) => match error_code(error) {
                Ok(code) => (EVENT_COMMUNICATION_WEENIE_ERROR, encode_weenie_error(code)),
                Err(text) => return self.build_textbox_string(text),
            },
        };
        let (id, _) = self.actor_identity();
        self.build_ordered_game_event(id, opcode, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use asheron_rs::gameevents::FellowshipFullUpdate;
    use asheron_rs::readers::ACDataType;
    use asheron_rs::types::ObjectId;
    use std::io::Cursor;

    fn fellowship(members: &[u32]) -> Snapshot {
        let mut stats = CharacterStats::new();
        stats.level = 7;
        stats.vitals[1].ranks = 2;
        stats.vitals[2].current = 3;
        Snapshot {
            name: "Café".into(),
            leader: 17,
            sharing: Sharing::Evenly,
            open: true,
            members: members
                .iter()
                .map(|id| Fellow::new(*id, &format!("P{id:02}"), &stats))
                .collect(),
        }
    }

    #[test]
    fn asheron_reads_a_full_update() {
        let payload = encode_full_update(&fellowship(&[2, 17, 1]));
        let mut cursor = Cursor::new(&payload[..]);
        let read = FellowshipFullUpdate::read(&mut cursor).unwrap().fellowship;
        assert_eq!(cursor.position(), payload.len() as u64);

        assert_eq!(read.name, "Café");
        assert_eq!(read.leader_id, ObjectId(17));
        assert!(read.share_xp && read.even_xp_split && read.open && !read.locked);
        assert_eq!((read.members.count, read.members.max_size), (3, 16));
        assert_eq!(read.recently_departed.max_size, 32);
        assert_eq!(read.locks.max_size, 32);
        let member = &read.members.table[&ObjectId(2)];
        assert_eq!((member.name.as_str(), member.level), ("P02", 7));
        assert_eq!((member.max_stamina, member.current_stamina), (62, 50));
        assert_eq!((member.max_mana, member.current_mana), (60, 3));
        assert!(!member.share_loot);
    }

    #[test]
    fn clients_are_told_how_fellows_share() {
        for (sharing, expected) in [
            (Sharing::Nothing, (false, false)),
            (Sharing::ByLevel, (true, false)),
            (Sharing::Evenly, (true, true)),
        ] {
            let payload = encode_full_update(&Snapshot {
                sharing,
                ..fellowship(&[17])
            });
            let read = FellowshipFullUpdate::read(&mut Cursor::new(&payload[..]));
            let read = read.unwrap().fellowship;
            assert_eq!((read.share_xp, read.even_xp_split), expected);
        }
    }

    #[test]
    fn members_are_in_hash_table_order() {
        // Each member takes 52 bytes: an ID, 10 u32s, and a padded name.
        let payload = encode_full_update(&fellowship(&[2, 33, 17, 16, 1]));
        let ids: Vec<u32> = (0..5)
            .map(|i| u32::from_le_bytes(payload[4 + i * 52..][..4].try_into().unwrap()))
            .collect();
        assert_eq!(ids, [16, 33, 17, 1, 2]);
    }
}
