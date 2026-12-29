//! Packet builders: encode every S2C datagram the server sends.

use super::Connection;
use super::character_deletion::seconds_left;
use crate::packet_keys::{FIRST_SEQUENCE, PacketKeys};
use crate::protocol;
use crate::protocol::{
    Lost, OPCODE_CHARACTER_CHAR_GEN_VERIFICATION_RESPONSE, OPCODE_CHARACTER_CHARACTER_ERROR,
    OPCODE_DDD_END_DDD, OPCODE_DDD_INTERROGATION, OPCODE_EFFECTS_PLAYER_TELEPORT,
    OPCODE_LOGIN_CREATE_PLAYER, OPCODE_LOGIN_ENTER_GAME_SERVER_READY,
    OPCODE_LOGIN_LOGIN_CHARACTER_SET, OPCODE_LOGIN_WORLD_INFO,
};
use crate::store::{MAX_CHARACTERS, StoreError, WorldInfo};
use asheron_rs::enums::{CharGenResponseType, CharacterErrorType, GameMessageGroup};
use asheron_rs::messages::s2c::{
    CharacterCharGenVerificationResponse, CharacterCharGenVerificationResponseType1,
    CharacterCharacterError, DDDInterrogationMessage, DDDOnEndDDD, EffectsPlayerTeleport,
    LoginCreatePlayer, LoginEnterGameServerReady, LoginLoginCharacterSet, LoginWorldInfo,
};
use asheron_rs::network::crypto::Isaac;
use asheron_rs::types::{CharacterIdentity, ObjectId, PackableList};

// ACE's PortalYearTicks are seconds since the final retail day, midnight
// Eastern time (2017-01-31 17:00 UTC).
const PORTAL_TIME_EPOCH_UNIX: f64 = 1_485_882_000.0;

/// What our packets have as the number of the server.
const SERVER_ID: u16 = 0xB;

fn portal_time(unix_time: f64) -> f64 {
    unix_time - PORTAL_TIME_EPOCH_UNIX
}

impl Connection {
    /// Keep a packet that used up the next sequence number, in case it gets lost.
    fn keep(&mut self, packet: &[u8]) {
        let now = (self.now_fn)();
        self.flow.sent.add(now, self.flow.server_sequence, packet);
        self.flow.server_sequence += 1;
    }

    /// Send the packets again that the client asks for. `proven` says that the
    /// request is surely from the client.
    pub(crate) fn resend(&mut self, sequences: &[u32], proven: bool) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let time = portal_time(now) as u64 as u16;
        let Some(resent) = self.flow.sent.resend(now, time, sequences, proven) else {
            return Vec::new();
        };
        let mut datagrams = resent.datagrams;
        // Nobody can miss a packet that was never sent.
        let sent = FIRST_SEQUENCE..self.flow.server_sequence;
        let missing = resent.missing.into_iter();
        let (gone, never_sent): (Vec<_>, Vec<_>) = missing.partition(|it| sent.contains(it));
        self.log_never_sent(&never_sent, proven);
        if never_sent.is_empty() || !datagrams.is_empty() || !gone.is_empty() {
            self.log(&format!(
                "RESENT {} packets, {} are gone",
                datagrams.len(),
                gone.len()
            ));
        }
        if !gone.is_empty() {
            datagrams.push(self.build_lost(Lost::Gone(gone)));
        }
        datagrams
    }

    /// Log that the client asked for these packets, which shouldn't happen. It can ask
    /// again and again, so only the first, second, fourth request and so on are logged.
    fn log_never_sent(&mut self, sequences: &[u32], proven: bool) {
        // They're in order.
        let (Some(first), Some(last)) = (sequences.first(), sequences.last()) else {
            return;
        };
        // Those that anyone could have sent mustn't hide the client's own.
        let (requests, kind) = if proven {
            (&mut self.flow.refused_requests, "encrypted")
        } else {
            (&mut self.flow.refused_plain_requests, "not encrypted")
        };
        *requests += 1;
        let number = *requests;
        if !number.is_power_of_two() {
            return;
        }
        let flow = &self.flow;
        let account = flow.account.as_deref().unwrap_or("-");
        let character = flow.character_id.map_or("-".into(), |id| id.to_string());
        let acknowledged = flow.sent.acknowledged();
        let acknowledged = acknowledged.map_or("-".into(), |it| it.to_string());
        self.log(&format!(
            "REFUSED_RESEND account={account} character={character}: {} packets from {first} to \
             {last} were never sent. The next is {}, and the client's last \
             acknowledgment was for {acknowledged}. Number {number} on this connection, {kind}",
            sequences.len(),
            flow.server_sequence,
        ));
    }

    /// Ask for the packets that the client sent, but that didn't arrive.
    pub(crate) fn ask_for_lost_packets(&mut self) -> Option<Vec<u8>> {
        let missing = self.flow.received.request((self.now_fn)());
        if missing.is_empty() {
            return None;
        }
        self.log(&format!("asked for {} lost packets", missing.len()));
        Some(self.build_lost(Lost::Missing(missing)))
    }

    fn build_lost(&self, lost: Lost) -> Vec<u8> {
        protocol::build_s2c_lost(
            self.flow.server_sequence - 1,
            self.flow.table,
            SERVER_ID,
            portal_time((self.now_fn)()) as u64 as u16,
            lost,
        )
    }

    pub(crate) fn build_time_sync(&mut self, server_time: f64) -> Vec<u8> {
        let key = self
            .flow
            .isaac
            .as_mut()
            .map(|isaac| isaac.next_key())
            .unwrap_or(0);
        let pkt = protocol::build_s2c_time_sync_packet(
            self.flow.server_sequence,
            self.flow.table,
            SERVER_ID,
            portal_time(server_time),
            key,
        );
        self.keep(&pkt);
        pkt
    }

    pub(crate) fn build_echo_response(&mut self, client_time: f32) -> Vec<u8> {
        let key = self
            .flow
            .isaac
            .as_mut()
            .map(|isaac| isaac.next_key())
            .unwrap_or(0);
        let pkt = protocol::build_s2c_echo_response_packet(
            self.flow.server_sequence,
            self.flow.table,
            SERVER_ID,
            portal_time((self.now_fn)()) as u64 as u16,
            client_time,
            0.0, // we answer right away
            key,
        );
        self.keep(&pkt);
        pkt
    }

    /// Build one or more S2C packets from a batch of queued messages, using
    /// ACE's per-queue bundle packing. Each packet consumes one server
    /// sequence and one ISAAC key; each message consumes one fragment sequence.
    pub(crate) fn build_s2c_messages(
        &mut self,
        messages: &[protocol::OutgoingMessage<'_>],
    ) -> Vec<Vec<u8>> {
        if messages.is_empty() {
            return Vec::new();
        }
        let packed = protocol::pack_s2c_messages(messages, self.flow.fragment_sequence);
        self.flow.fragment_sequence += messages.len() as u32;
        let time = portal_time((self.now_fn)()) as u64 as u16;
        let mut packets = Vec::with_capacity(packed.len());
        for fragments in packed {
            // Every packet after the handshake is encrypted (ACE: NetworkBundle
            // sets both flags for game messages). The key for this packet is its
            // sequence: the generator hands out one key per new packet.
            let key = self.flow.isaac.as_mut().map(|isaac| isaac.next_key());
            let meta = protocol::S2CPacketMeta {
                sequence: self.flow.server_sequence,
                table: self.flow.table,
                server_id: SERVER_ID,
                time,
                encrypted_key: key,
            };
            let packet = protocol::build_s2c_fragment_packet_from_fragments(meta, &fragments);
            self.keep(&packet);
            packets.push(packet);
        }
        packets
    }

    /// Build the packets for a message to the player: text, or news about their
    /// own character. The retail client drops messages in the wrong queue.
    pub(crate) fn build_ui_message(&mut self, opcode: u32, payload: &[u8]) -> Vec<Vec<u8>> {
        self.build_s2c_message_in_group(opcode, payload, GameMessageGroup::UIQueue)
    }

    /// Build the packets for a message about an object in the world, such as
    /// where it is.
    pub(crate) fn build_object_message(&mut self, opcode: u32, payload: &[u8]) -> Vec<Vec<u8>> {
        self.build_s2c_message_in_group(opcode, payload, GameMessageGroup::SmartBox)
    }

    pub(crate) fn build_s2c_message_in_group(
        &mut self,
        opcode: u32,
        payload: &[u8],
        group: GameMessageGroup,
    ) -> Vec<Vec<u8>> {
        self.build_s2c_messages(&[protocol::OutgoingMessage {
            opcode,
            payload,
            group,
        }])
    }

    /// Returns nothing if there's no randomness to be had, as others could
    /// guess the seeds then.
    pub(crate) fn build_connect_request(&mut self, server_time: f64) -> Option<Vec<u8>> {
        // Fresh seeds per connection, as ACE generates them. Each side verifies
        // the other's later packets with one of them.
        let seeds = getrandom::u64();
        let Ok(seeds) = seeds.inspect_err(|err| self.log(&format!("no random seeds: {err}")))
        else {
            return None;
        };
        let (outgoing_seed, incoming_seed) = (seeds as u32, (seeds >> 32) as u32);
        self.flow.outgoing_seed = outgoing_seed;
        self.flow.isaac = Some(Isaac::new(outgoing_seed));
        self.flow.client_keys = Some(PacketKeys::new(incoming_seed));

        // The retail client requires the connect request to carry sequence 0
        // (retail: SharedNet::ProcessNewSeqNum); the low 16 bits of the
        // server's seconds are the header time, as ACE does.
        Some(protocol::build_connect_request_packet(
            protocol::ConnectRequestParams {
                sequence: 0,
                server_time: portal_time(server_time),
                cookie: self.flow.cookie,
                net_id: self.flow.net_id,
                outgoing_seed,
                incoming_seed,
                unknown: 0,
                server_id: SERVER_ID,
                time: portal_time(server_time) as u64 as u16,
                iteration: 0x01,
            },
        ))
    }

    pub(crate) fn build_character_error(&mut self, reason: CharacterErrorType) -> Vec<Vec<u8>> {
        let msg = CharacterCharacterError { reason };
        let payload = protocol::encode_message(&msg);
        self.build_ui_message(OPCODE_CHARACTER_CHARACTER_ERROR, &payload)
    }

    /// Build an ACK packet for a consumed client message. Retail ACK packets
    /// are plain: ACK_SEQUENCE flag only, checksum over header + body with the
    /// 0xbadd70dd placeholder (login.pcap, pkt10/12). ACK-only packets reuse
    /// the current outgoing sequence and do not consume a sequence number.
    pub(crate) fn build_ack(&mut self, ack_sequence: u32) -> Vec<u8> {
        protocol::build_s2c_ack_packet(
            self.flow.server_sequence.saturating_sub(1),
            self.flow.table,
            SERVER_ID,
            portal_time((self.now_fn)()) as u64 as u16,
            ack_sequence,
            None,
        )
    }

    pub(crate) fn build_ddd_interrogation(&mut self) -> Vec<Vec<u8>> {
        let msg = DDDInterrogationMessage {
            // Match the retail login capture (login.pcap): region 1,
            // language 1, product 1, and supported languages [0, 1].
            servers_region: 1,
            name_rule_language: 1,
            product_id: 1,
            supported_languages: PackableList {
                count: 2,
                list: vec![0, 1],
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message_in_group(
            OPCODE_DDD_INTERROGATION,
            &payload,
            GameMessageGroup::Database,
        )
    }

    pub(crate) fn build_ddd_end_ddd(&mut self) -> Vec<Vec<u8>> {
        let msg = DDDOnEndDDD {};
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message_in_group(OPCODE_DDD_END_DDD, &payload, GameMessageGroup::Database)
    }

    async fn encode_login_character_set(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<u8>, StoreError> {
        self.remove_deleted().await;
        let account = self.characters_for(account_name).await?;
        let now = (self.now_fn)();
        self.flow.roster = account.iter().map(|c| (c.id, c.name.clone())).collect();
        let characters: Vec<CharacterIdentity> = account
            .iter()
            .map(|c| CharacterIdentity {
                character_id: ObjectId(c.id),
                name: c.name.clone(),
                seconds_greyed_out: seconds_left(c.delete_at, now),
            })
            .collect();
        let msg = LoginLoginCharacterSet {
            status: 0,
            characters: PackableList {
                count: characters.len() as u32,
                list: characters,
            },
            deleted_characters: PackableList {
                count: 0,
                list: Vec::new(),
            },
            num_allowed_characters: MAX_CHARACTERS as u32,
            account: account_name.to_string(),
            use_turbine_chat: true,
            has_throneof_destiny: false,
        };
        Ok(protocol::encode_message(&msg))
    }

    async fn encode_world_info(&self) -> Vec<u8> {
        let info = self.store.world_info().await.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR world_info: {err}"));
            WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            }
        });
        let msg = LoginWorldInfo {
            connections: 1,
            max_connections: info.max_connections,
            world_name: info.name,
        };
        protocol::encode_message(&msg)
    }

    pub(crate) async fn build_login_character_set(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<Vec<u8>>, StoreError> {
        let payload = self.encode_login_character_set(account_name).await?;
        // ACE queues CharacterList on UIQueue (0x9), which is also the
        // fragment group the retail client expects for this message.
        Ok(self.build_s2c_message_in_group(
            OPCODE_LOGIN_LOGIN_CHARACTER_SET,
            &payload,
            GameMessageGroup::UIQueue,
        ))
    }

    /// Build a standalone LoginWorldInfo packet (fallback for the early
    /// EnterWorldRequest ordering path where the roster bundle was skipped).
    pub(crate) async fn build_world_info(&mut self) -> Vec<Vec<u8>> {
        let payload = self.encode_world_info().await;
        self.build_s2c_message_in_group(
            OPCODE_LOGIN_WORLD_INFO,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    /// Build the post-DDD roster bundle: CharacterList and ServerName
    /// (LoginWorldInfo) are both UIQueue messages, so ACE enqueues them into
    /// the same bundle and SendBundle packs them into one packet (login.pcap
    /// pkt08 has two fragments in one packet).
    pub(crate) async fn build_login_character_set_and_world_info(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<Vec<u8>>, StoreError> {
        let roster = self.encode_roster(account_name).await?;
        Ok(self.build_roster(&roster))
    }

    /// The payloads of the character list and the world info.
    pub(crate) async fn encode_roster(
        &mut self,
        account_name: &str,
    ) -> Result<[Vec<u8>; 2], StoreError> {
        let roster_payload = self.encode_login_character_set(account_name).await?;
        Ok([roster_payload, self.encode_world_info().await])
    }

    pub(crate) fn build_roster(
        &mut self,
        [roster_payload, world_payload]: &[Vec<u8>; 2],
    ) -> Vec<Vec<u8>> {
        let messages = [
            protocol::OutgoingMessage {
                opcode: OPCODE_LOGIN_LOGIN_CHARACTER_SET,
                payload: roster_payload,
                group: GameMessageGroup::UIQueue,
            },
            protocol::OutgoingMessage {
                opcode: OPCODE_LOGIN_WORLD_INFO,
                payload: world_payload,
                group: GameMessageGroup::UIQueue,
            },
        ];
        self.build_s2c_messages(&messages)
    }

    pub(crate) fn build_login_enter_game_server_ready(&mut self) -> Vec<Vec<u8>> {
        let msg = LoginEnterGameServerReady {};
        let payload = protocol::encode_message(&msg);
        // ACE queues EnterGameServerReady on UIQueue (fragment group 0x9).
        self.build_s2c_message_in_group(
            OPCODE_LOGIN_ENTER_GAME_SERVER_READY,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    pub(crate) fn build_char_gen_verification_response(
        &mut self,
        character_id: u32,
        name: &str,
    ) -> Vec<Vec<u8>> {
        let msg = CharacterCharGenVerificationResponse::Type1(
            CharacterCharGenVerificationResponseType1 {
                character_id: ObjectId(character_id),
                name: name.to_string(),
                seconds_until_deletion: 0,
            },
        );
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message_in_group(
            OPCODE_CHARACTER_CHAR_GEN_VERIFICATION_RESPONSE,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    /// Tell the client why it didn't get a character.
    pub(crate) fn build_char_gen_refusal(&mut self, reason: CharGenResponseType) -> Vec<Vec<u8>> {
        // asheron-rs only has the message for success. This is all of it.
        self.build_s2c_message_in_group(
            OPCODE_CHARACTER_CHAR_GEN_VERIFICATION_RESPONSE,
            &(reason as u32).to_le_bytes(),
            GameMessageGroup::UIQueue,
        )
    }

    pub(crate) fn build_login_create_player(&mut self, character_id: u32) -> Vec<Vec<u8>> {
        let msg = LoginCreatePlayer {
            character_id: ObjectId(character_id),
        };
        let payload = protocol::encode_message(&msg);
        self.build_object_message(OPCODE_LOGIN_CREATE_PLAYER, &payload)
    }

    /// Send the Effects_PlayerTeleport event so the client applies the teleport.
    pub(crate) fn build_effects_player_teleport(&mut self, sequence: u16) -> Vec<Vec<u8>> {
        let msg = EffectsPlayerTeleport {
            object_teleport_sequence: sequence,
        };
        let payload = protocol::encode_message(&msg);
        self.build_object_message(OPCODE_EFFECTS_PLAYER_TELEPORT, &payload)
    }
}
