//! Packet builders: encode every S2C datagram the server sends.

use super::Connection;
use crate::crypto::ISAAC;
use crate::protocol;
use crate::protocol::{
    OPCODE_CHARACTER_CHARACTER_ERROR, OPCODE_DDD_INTERROGATION, OPCODE_DDD_ON_END_DDD,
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
    CharacterCharacterError, DDDInterrogationMessage, EffectsPlayerTeleport, LoginCreatePlayer,
    LoginEnterGameServerReady, LoginLoginCharacterSet, LoginWorldInfo,
    MovementPositionAndMovementEvent, MovementPositionEvent,
};
use asheron_rs::types::{
    CharacterIdentity, InterpretedMotionState, LandcellId, MovementData, MovementDataType0,
    ObjectId, Origin, PackableList, PositionPack, Vector3,
};

impl Connection {
    /// Build a single-fragment S2C packet; bumps the sequence numbers.
    pub(crate) fn build_s2c_message(
        &mut self,
        opcode: u32,
        payload: &[u8],
        group: FragmentGroup,
    ) -> Vec<u8> {
        // Every packet after the handshake is encrypted (ACE: NetworkBundle
        // sets both flags for game messages). The key for this packet is its
        // sequence: the generator hands out one key per new packet.
        let key = self.flow.issac.as_mut().map(|isaac| isaac.next_key());
        let pkt = protocol::build_s2c_fragment_packet(
            self.flow.server_sequence,
            self.flow.table,
            0xB,
            self.flow.fragment_sequence,
            opcode,
            payload,
            group,
            key,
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
            server_time,
            cookie: self.flow.cookie,
            net_id: self.flow.net_id,
            outgoing_seed,
            incoming_seed: 0x1e4d_9a2c, // arbitrary; the client does not use it to verify us
            unknown: 0,
            server_id: 0xB,
            time: server_time as u64 as u16,
            iteration: 0x01,
        })
    }

    pub(crate) fn build_character_error(&mut self, reason: CharacterErrorType) -> Vec<u8> {
        let msg = CharacterCharacterError { reason };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(
            OPCODE_CHARACTER_CHARACTER_ERROR,
            &payload,
            FragmentGroup::Object,
        )
    }

    /// Build an ACK packet for a consumed client message. Retail ACK packets
    /// are plain: ACK_SEQUENCE flag only, checksum over header + body with the
    /// 0xbadd70dd placeholder (login.pcap, pkt10/12).
    pub(crate) fn build_ack(&mut self, ack_sequence: u32) -> Vec<u8> {
        let pkt = protocol::build_s2c_ack_packet(
            self.flow.server_sequence,
            self.flow.table,
            0xB,
            ack_sequence,
            None,
        );
        self.flow.server_sequence += 1;
        pkt
    }

    pub(crate) fn build_ddd_interrogation(&mut self) -> Vec<u8> {
        // Match the real server (login.pcap, pkt05): Event group and the
        // values the real server sends.
        let msg = DDDInterrogationMessage {
            servers_region: 1,
            name_rule_language: 1,
            product_id: 1,
            supported_languages: PackableList {
                count: 2,
                list: vec![0, 1],
            },
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_DDD_INTERROGATION, &payload, FragmentGroup::Event)
    }

    /// DDDOnEndDDD (0xF7EA): just the opcode, Event group (login.pcap, pkt08/09).
    pub(crate) fn build_ddd_on_end_ddd(&mut self) -> Vec<u8> {
        self.build_s2c_message(OPCODE_DDD_ON_END_DDD, &[], FragmentGroup::Event)
    }

    pub(crate) async fn build_login_character_set(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<u8>, StoreError> {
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
        let payload = protocol::encode_message(&msg);
        Ok(self.build_s2c_message(
            OPCODE_LOGIN_LOGIN_CHARACTER_SET,
            &payload,
            FragmentGroup::Private,
        ))
    }

    pub(crate) fn build_login_enter_game_server_ready(&mut self) -> Vec<u8> {
        let msg = LoginEnterGameServerReady {};
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(
            OPCODE_LOGIN_ENTER_GAME_SERVER_READY,
            &payload,
            FragmentGroup::Object,
        )
    }

    /// Roster + world info in one packet, matching the retail handshake
    /// (login.pcap, pkt07: LoginLoginCharacterSet then LoginWorldInfo).
    pub(crate) async fn build_world_info(&mut self) -> Vec<u8> {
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
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_WORLD_INFO, &payload, FragmentGroup::Private)
    }

    pub(crate) async fn build_roster_packet(
        &mut self,
        account_name: &str,
    ) -> Result<Vec<u8>, StoreError> {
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
        let roster_msg = LoginLoginCharacterSet {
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
        let roster_payload = protocol::encode_message(&roster_msg);

        let info = self.store.world_info().await.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR world_info: {err}"));
            WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            }
        });
        let world_msg = LoginWorldInfo {
            connections: 1,
            max_connections: info.max_connections,
            world_name: info.name,
        };
        let world_payload = protocol::encode_message(&world_msg);

        let key = self.flow.issac.as_mut().map(|isaac| isaac.next_key());
        let frag_base = self.flow.fragment_sequence;
        let fragments: [(u32, u32, &[u8], FragmentGroup); 2] = [
            (
                frag_base,
                OPCODE_LOGIN_LOGIN_CHARACTER_SET,
                &roster_payload,
                FragmentGroup::Private,
            ),
            (
                frag_base + 1,
                OPCODE_LOGIN_WORLD_INFO,
                &world_payload,
                FragmentGroup::Private,
            ),
        ];
        let pkt = protocol::build_s2c_multi_fragment_packet(
            self.flow.server_sequence,
            self.flow.table,
            0xB,
            &fragments,
            key,
        );
        self.flow.server_sequence += 1;
        self.flow.fragment_sequence += 2;
        Ok(pkt)
    }

    pub(crate) fn build_login_create_player(&mut self, character_id: u32) -> Vec<u8> {
        let msg = LoginCreatePlayer {
            character_id: ObjectId(character_id),
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(OPCODE_LOGIN_CREATE_PLAYER, &payload, FragmentGroup::Object)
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
        self.build_s2c_message(
            OPCODE_MOVEMENT_POSITION_EVENT,
            &payload,
            FragmentGroup::Object,
        )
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
        self.build_s2c_message(
            OPCODE_MOVEMENT_POSITION_AND_MOVEMENT_EVENT,
            &payload,
            FragmentGroup::Object,
        )
    }

    /// Send the Effects_PlayerTeleport event so the client applies the teleport.
    pub(crate) fn build_effects_player_teleport(&mut self) -> Vec<u8> {
        let msg = EffectsPlayerTeleport {
            object_teleport_sequence: 1,
        };
        let payload = protocol::encode_message(&msg);
        self.build_s2c_message(
            OPCODE_EFFECTS_PLAYER_TELEPORT,
            &payload,
            FragmentGroup::Object,
        )
    }
}
