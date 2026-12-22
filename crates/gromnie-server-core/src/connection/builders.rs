//! Packet builders: encode every S2C datagram the server sends.

use super::Connection;
use crate::crypto::ISAAC;
use crate::protocol;
use crate::protocol::{
    OPCODE_CHARACTER_CHARACTER_ERROR, OPCODE_DDD_END_DDD, OPCODE_DDD_INTERROGATION,
    OPCODE_EFFECTS_PLAYER_TELEPORT, OPCODE_LOGIN_CREATE_PLAYER,
    OPCODE_LOGIN_ENTER_GAME_SERVER_READY, OPCODE_LOGIN_LOGIN_CHARACTER_SET,
    OPCODE_LOGIN_WORLD_INFO, OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT,
    OPCODE_MOVEMENT_POSITION_EVENT,
};
use crate::store::{StoreError, WorldInfo};
use asheron_rs::enums::{
    CharacterErrorType, FragmentGroup, MovementOption, PositionFlags, StanceMode,
};
use asheron_rs::messages::s2c::{
    CharacterCharacterError, DDDInterrogationMessage, DDDOnEndDDD, EffectsPlayerTeleport,
    LoginCreatePlayer, LoginEnterGameServerReady, LoginLoginCharacterSet, LoginWorldInfo,
    MovementPositionAndMovementEvent, MovementPositionEvent,
};
use asheron_rs::types::{
    CharacterIdentity, InterpretedMotionState, LandcellId, MovementData, MovementDataType0,
    ObjectId, Origin, PackableList, PositionPack, Vector3,
};

// ACE's PortalYearTicks are seconds since the final retail day, midnight
// Eastern time (2017-01-31 17:00 UTC).
const PORTAL_TIME_EPOCH_UNIX: f64 = 1_485_882_000.0;

fn portal_time(unix_time: f64) -> f64 {
    unix_time - PORTAL_TIME_EPOCH_UNIX
}

impl Connection {
    pub(crate) fn build_time_sync(&mut self, server_time: f64) -> Vec<u8> {
        let key = self
            .flow
            .issac
            .as_mut()
            .map(|isaac| isaac.next_key())
            .unwrap_or(0);
        let pkt = protocol::build_s2c_time_sync_packet(
            self.flow.server_sequence,
            self.flow.table,
            0xB,
            portal_time(server_time),
            key,
        );
        self.flow.server_sequence += 1;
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
            let key = self.flow.issac.as_mut().map(|isaac| isaac.next_key());
            let meta = protocol::S2CPacketMeta {
                sequence: self.flow.server_sequence,
                table: self.flow.table,
                server_id: 0xB,
                time,
                encrypted_key: key,
            };
            packets.push(protocol::build_s2c_fragment_packet_from_fragments(
                meta, &fragments,
            ));
            self.flow.server_sequence += 1;
        }
        packets
    }

    /// Build a single-message S2C packet; bumps the sequence numbers.
    pub(crate) fn build_s2c_message(&mut self, opcode: u32, payload: &[u8]) -> Vec<u8> {
        self.build_s2c_message_in_group(opcode, payload, FragmentGroup::Object)
    }

    fn build_s2c_message_in_group(
        &mut self,
        opcode: u32,
        payload: &[u8],
        group: FragmentGroup,
    ) -> Vec<u8> {
        // Every packet after the handshake is encrypted (ACE: NetworkBundle
        // sets both flags for game messages). The key for this packet is its
        // sequence: the generator hands out one key per new packet.
        let key = self.flow.issac.as_mut().map(|isaac| isaac.next_key());
        let meta = protocol::S2CPacketMeta {
            sequence: self.flow.server_sequence,
            table: self.flow.table,
            server_id: 0xB,
            time: portal_time((self.now_fn)()) as u64 as u16,
            encrypted_key: key,
        };
        let pkt = protocol::build_s2c_fragment_packet(
            meta,
            self.flow.fragment_sequence,
            protocol::OutgoingMessage {
                opcode,
                payload,
                group,
            },
        );
        self.flow.server_sequence += 1;
        self.flow.fragment_sequence += 1;
        pkt
    }

    pub(crate) fn build_connect_request(&mut self, server_time: f64) -> Vec<u8> {
        // A fresh outgoing seed per connection, as ACE generates one per
        // session. The pack is the server's answer to the client's login
        // request; the retail client verifies every later packet's checksum
        // against it.
        self.flow.seed_counter += 1;
        let mix = (server_time.to_bits())
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(self.flow.seed_counter as u64 ^ 0x1B4D_31A5_542A_EFD3u64);
        let outgoing_seed = mix as u32 ^ (mix >> 32) as u32;
        self.flow.outgoing_seed = outgoing_seed;
        self.flow.issac = Some(ISAAC::new(outgoing_seed));

        // The retail client requires the connect request to carry sequence 0
        // (retail: ClientNet::HandleConnectionRequest); the low 16 bits of the
        // server's seconds are the header time, as ACE does.
        protocol::build_connect_request_packet(protocol::ConnectRequestParams {
            sequence: 0,
            server_time: portal_time(server_time),
            cookie: self.flow.cookie,
            net_id: self.flow.net_id,
            outgoing_seed,
            incoming_seed: 0x1e4d_9a2c, // arbitrary; the client does not use it to verify us
            unknown: 0,
            server_id: 0xB,
            time: portal_time(server_time) as u64 as u16,
            iteration: 0x01,
        })
    }

    pub(crate) fn build_character_error(&mut self, reason: CharacterErrorType) -> Vec<u8> {
        let msg = CharacterCharacterError { reason };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_CHARACTER_CHARACTER_ERROR, &payload)
    }

    /// Build an ACK packet for a consumed client message. Retail ACK packets
    /// are plain: ACK_SEQUENCE flag only, checksum over header + body with the
    /// 0xbadd70dd placeholder (login.pcap, pkt10/12). ACK-only packets reuse
    /// the current outgoing sequence and do not consume a sequence number.
    pub(crate) fn build_ack(&mut self, ack_sequence: u32) -> Vec<u8> {
        protocol::build_s2c_ack_packet(
            self.flow.server_sequence.saturating_sub(1),
            self.flow.table,
            0xB,
            portal_time((self.now_fn)()) as u64 as u16,
            ack_sequence,
            None,
        )
    }

    pub(crate) fn build_ddd_interrogation(&mut self) -> Vec<u8> {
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
        self.build_s2c_message_in_group(OPCODE_DDD_INTERROGATION, &payload, FragmentGroup::Event)
    }

    pub(crate) fn build_ddd_end_ddd(&mut self) -> Vec<u8> {
        let msg = DDDOnEndDDD {};
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message_in_group(OPCODE_DDD_END_DDD, &payload, FragmentGroup::Event)
    }

    async fn encode_login_character_set(&self, account_name: &str) -> Result<Vec<u8>, StoreError> {
        let account = self.characters_for(account_name).await?;
        let characters: Vec<CharacterIdentity> = account
            .iter()
            .map(|c| CharacterIdentity {
                character_id: ObjectId(c.id),
                name: c.name.clone(),
                seconds_greyed_out: 0,
            })
            .collect();
        let num_allowed = 5u32;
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
            num_allowed_characters: num_allowed,
            account: account_name.to_string(),
            use_turbine_chat: false,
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
    ) -> Result<Vec<u8>, StoreError> {
        let payload = self.encode_login_character_set(account_name).await?;
        // ACE queues CharacterList on UIQueue (0x9), which is also the
        // fragment group the retail client expects for this message.
        Ok(self.build_s2c_message_in_group(
            OPCODE_LOGIN_LOGIN_CHARACTER_SET,
            &payload,
            FragmentGroup::Private,
        ))
    }

    /// Build a standalone LoginWorldInfo packet (fallback for the early
    /// EnterWorldRequest ordering path where the roster bundle was skipped).
    pub(crate) async fn build_world_info(&mut self) -> Vec<u8> {
        let payload = self.encode_world_info().await;
        self.build_s2c_message_in_group(OPCODE_LOGIN_WORLD_INFO, &payload, FragmentGroup::Private)
    }

    /// Build the post-DDD roster bundle: CharacterList and ServerName
    /// (LoginWorldInfo) are both UIQueue messages, so ACE enqueues them into
    /// the same bundle and SendBundle packs them into one packet (login.pcap
    /// pkt08 has two fragments in one packet).
    pub(crate) async fn build_login_character_set_and_world_info(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<Vec<u8>>, StoreError> {
        let roster_payload = self.encode_login_character_set(account_name).await?;
        let world_payload = self.encode_world_info().await;
        let messages = [
            protocol::OutgoingMessage {
                opcode: OPCODE_LOGIN_LOGIN_CHARACTER_SET,
                payload: &roster_payload,
                group: FragmentGroup::Private,
            },
            protocol::OutgoingMessage {
                opcode: OPCODE_LOGIN_WORLD_INFO,
                payload: &world_payload,
                group: FragmentGroup::Private,
            },
        ];
        Ok(self.build_s2c_messages(&messages))
    }

    pub(crate) fn build_login_enter_game_server_ready(&mut self) -> Vec<u8> {
        let msg = LoginEnterGameServerReady {};
        let payload = protocol::encode_message(&msg);
        // ACE queues EnterGameServerReady on UIQueue (fragment group 0x9).
        self.build_s2c_message_in_group(
            OPCODE_LOGIN_ENTER_GAME_SERVER_READY,
            &payload,
            FragmentGroup::Private,
        )
    }

    pub(crate) fn build_login_create_player(&mut self, character_id: u32) -> Vec<u8> {
        let msg = LoginCreatePlayer {
            character_id: ObjectId(character_id),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_CREATE_PLAYER, &payload)
    }

    /// Position of the character in world space (origin at landcell 0, spawn point).
    pub(crate) fn build_movement_position_event(&mut self, character_id: u32) -> Vec<u8> {
        let msg = MovementPositionEvent {
            object_id: ObjectId(character_id),
            position: PositionPack {
                flags: PositionFlags::empty(),
                origin: Origin {
                    landcell: LandcellId(0),
                    location: Vector3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                },
                w_quat: None,
                x_quat: None,
                y_quat: None,
                z_quat: None,
                velocity: None,
                placement_id: None,
                object_instance_sequence: 0,
                object_position_sequence: 0,
                object_teleport_sequence: 0,
                object_force_position_sequence: 0,
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_MOVEMENT_POSITION_EVENT, &payload)
    }

    /// Send the character's position + movement event (after the player teleports).
    pub(crate) fn build_movement_position_and_movement_event(
        &mut self,
        character_id: u32,
    ) -> Vec<u8> {
        let msg = MovementPositionAndMovementEvent {
            object_id: ObjectId(character_id),
            position: PositionPack {
                flags: PositionFlags::empty(),
                origin: Origin {
                    landcell: LandcellId(0),
                    location: Vector3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                },
                w_quat: None,
                x_quat: None,
                y_quat: None,
                z_quat: None,
                velocity: None,
                placement_id: None,
                object_instance_sequence: 0,
                object_position_sequence: 0,
                object_teleport_sequence: 1,
                object_force_position_sequence: 0,
            },
            movement_data: MovementData::Type0(MovementDataType0 {
                object_movement_sequence: 1,
                object_server_control_sequence: 1,
                autonomous: 0,
                option_flags: MovementOption::None,
                stance: StanceMode::NonCombat,
                state: InterpretedMotionState {
                    flags: 0,
                    current_style: None,
                    forward_command: None,
                    sidestep_command: None,
                    turn_command: None,
                    forward_speed: None,
                    sidestep_speed: None,
                    turn_speed: None,
                    commands: vec![],
                },
                sticky_object: None,
            }),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT, &payload)
    }

    /// Send the Effects_PlayerTeleport event so the client applies the teleport.
    pub(crate) fn build_effects_player_teleport(&mut self) -> Vec<u8> {
        let msg = EffectsPlayerTeleport {
            object_teleport_sequence: 1,
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_EFFECTS_PLAYER_TELEPORT, &payload)
    }
}
