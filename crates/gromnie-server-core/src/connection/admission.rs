//! Which datagrams a connection acts on.
//!
//! Anyone can send a datagram that seems to come from a player's address. Only
//! the player can encrypt its checksum with the right key though, so that's
//! what everything after the handshake takes.

use asheron_rs::enums::PacketHeaderFlags;

use super::Connection;
use super::state::Phase;
use crate::protocol::{
    ClientPacket, ParsedLoginRequest, Secret, parse_connect_response, read_c2s_packet,
};

/// How long a client that says goodbye with a plain checksum, as retail clients
/// did when they quit, has to prove that it wasn't. Those that are still there
/// send something encrypted every few seconds.
const GOODBYE_SECONDS: f64 = 30.0;

/// How long a client has to be silent before it can start over, or can't enter the
/// world with a message that waited. Those of retail sent something at least every 5
/// seconds 99.98% of the time.
const SILENT_SECONDS: f64 = 5.0;

pub(super) enum Admission {
    /// It's from the client, or it's a step of the handshake that fits.
    Accepted(ClientPacket),
    /// It's a login that replaces the current session, which the player lost.
    Again(ClientPacket),
    /// It must not do anything. At most, it gets an answer.
    Answered(Vec<Vec<u8>>),
}

impl Connection {
    /// Whether the last datagram was from the client for sure. If not, it could
    /// be from anyone, so a host shouldn't take it as a sign of life, or send
    /// anything to where it came from.
    ///
    /// Nor is a login that got no further a sign of life, or whoever repeats it
    /// could keep the connection alive for good.
    pub fn trusts_sender(&self) -> bool {
        self.trusts_sender && self.flow.phase != Phase::AwaitLogin
    }

    /// Whether the client said that it leaves. `is_over` turns true after a
    /// while then, even if no more datagrams arrive.
    pub fn is_leaving(&self) -> bool {
        self.flow.leaves_at.is_some()
    }

    pub(super) fn admit(&mut self, datagram: &[u8]) -> Admission {
        let Some(packet) = ClientPacket::read(datagram) else {
            return self.drop_datagram("malformed");
        };
        if packet.is_encrypted() {
            return self.admit_encrypted(packet);
        }
        if !packet.is_plain() {
            return self.drop_datagram("wrong checksum");
        }
        let flags = packet.header.flags;
        match self.flow.phase {
            Phase::AwaitLogin if flags == PacketHeaderFlags::LOGIN_REQUEST => {
                if ParsedLoginRequest::parse(datagram).is_none() {
                    return self.drop_datagram("malformed login");
                }
                Admission::Accepted(packet)
            }
            Phase::AwaitConnectResponse if flags == PacketHeaderFlags::CONNECT_RESPONSE => {
                if parse_connect_response(datagram) != Some(self.flow.cookie) {
                    return self.drop_datagram("wrong cookie");
                }
                Admission::Accepted(packet)
            }
            Phase::AwaitLogin => self.drop_datagram("not logged in"),
            _ => self.answer_plain(datagram, packet),
        }
    }

    fn admit_encrypted(&mut self, packet: ClientPacket) -> Admission {
        // Until the client connected, its packets couldn't do anything yet.
        // Their keys shouldn't be used up for that.
        if let Phase::AwaitLogin | Phase::AwaitConnectResponse = self.flow.phase {
            return self.drop_datagram("not connected");
        }
        let keys = self.flow.client_keys.as_mut();
        if !keys.is_some_and(|keys| keys.use_up(packet.header.sequence, packet.key())) {
            return self.drop_datagram("wrong key, or received before");
        }
        self.forget_first_reply();
        self.flow.leaves_at = None;
        self.flow.acknowledgments.hear(packet.header.sequence);
        Admission::Accepted(packet)
    }

    /// Handle a packet with a plain checksum, that anyone could have sent, when
    /// it's too late for one that does something.
    fn answer_plain(&mut self, datagram: &[u8], packet: ClientPacket) -> Admission {
        let flags = packet.header.flags;
        // Besides those of the handshake, retail clients only sent these.
        let expected = PacketHeaderFlags::LOGIN_REQUEST
            | PacketHeaderFlags::CONNECT_RESPONSE
            | PacketHeaderFlags::ACK_SEQUENCE
            | PacketHeaderFlags::REQUEST_RETRANSMIT
            | PacketHeaderFlags::DISCONNECT
            | PacketHeaderFlags::CICMDCOMMAND;
        if !expected.contains(flags) {
            return self.drop_datagram("not encrypted");
        }
        if flags == PacketHeaderFlags::LOGIN_REQUEST {
            return self.log_in_again(datagram, packet);
        }
        // Retail clients sent about 4 in 10 requests like this, without anything else.
        if flags == PacketHeaderFlags::REQUEST_RETRANSMIT {
            let missing = read_c2s_packet(datagram).and_then(|it| it.retransmit_sequences);
            let resent = missing.map(|missing| self.resend(&missing.list, false));
            return Admission::Answered(resent.unwrap_or_default());
        }
        if flags.contains(PacketHeaderFlags::DISCONNECT) && self.flow.leaves_at.is_none() {
            self.log("DISCONNECT received, but it isn't encrypted");
            self.flow.leaves_at = Some((self.now_fn)() + GOODBYE_SECONDS);
        }
        Admission::Answered(Vec::new())
    }

    /// Clients repeat their login until they get an answer. Like ACE, send the
    /// same one again, as a new one could cross with the client's reply to it.
    ///
    /// Once the client has it, a login can only mean that the player is back
    /// after losing the session, so it starts a new one. That takes the
    /// password, or anyone could do it, and some silence, as a repeat can also
    /// arrive late. A ticket isn't enough, as it only works once.
    fn log_in_again(&self, datagram: &[u8], packet: ClientPacket) -> Admission {
        let same = ParsedLoginRequest::parse(datagram).is_some_and(|l| self.is_logged_in_as(&l));
        let Some(credentials) = self.flow.credentials.as_ref().filter(|_| same) else {
            return Admission::Answered(Vec::new());
        };
        let is_ticket = matches!(credentials.secret, Some(Secret::Ticket(_)));
        if credentials.reply.is_empty() && !is_ticket && self.is_silent() {
            return Admission::Again(packet);
        }
        Admission::Answered(credentials.reply.clone())
    }

    /// Whether nothing came from the client for so long that it's probably gone.
    pub(super) fn is_silent(&self) -> bool {
        (self.now_fn)() - self.flow.last_heard >= SILENT_SECONDS
    }

    /// Whether this is the connection for `login`, even if it was refused.
    pub(crate) fn is_logged_in_as(&self, login: &ParsedLoginRequest) -> bool {
        self.flow
            .credentials
            .as_ref()
            .is_some_and(|known| login.account == known.account && login.secret == known.secret)
    }

    /// Whether the client had the wrong password or ticket, or none.
    pub(crate) fn is_refused(&self) -> bool {
        self.flow.mistake.is_some()
    }

    pub(super) fn forget_first_reply(&mut self) {
        if let Some(credentials) = &mut self.flow.credentials {
            credentials.reply.clear();
        }
    }

    /// Someone can send lots of these, so they aren't all logged.
    fn drop_datagram(&mut self, why: &str) -> Admission {
        self.flow.dropped += 1;
        let dropped = self.flow.dropped;
        if dropped.is_power_of_two() {
            self.log(&format!(
                "DROPPED {why}, number {dropped} on this connection"
            ));
        }
        Admission::Answered(Vec::new())
    }
}
