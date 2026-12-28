//! End-to-end test: a real `gromnie-client` plays on the real binary, though many of its
//! packets get lost on the way.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use asheron_rs::enums::PacketHeaderFlags;
use common::TestServer;
use gromnie_client::api::GromnieClient;
use gromnie_client::client::ServerInfo;
use gromnie_client::transport::{
    ClientTransport, NativeUdpTransport, TransportChannel, TransportFuture,
};
use gromnie_events::{ClientEvent, ProtocolEvent, S2CEvent};

/// Loses every third packet of the session, but only the first time.
struct Lossy {
    udp: NativeUdpTransport,
    lost: Arc<AtomicUsize>,
}

impl ClientTransport for Lossy {
    fn send<'a>(
        &'a mut self,
        server: &'a ServerInfo,
        channel: TransportChannel,
        bytes: Vec<u8>,
    ) -> TransportFuture<'a, ()> {
        let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let flags = PacketHeaderFlags::from_bits_retain(number(4));
        if flags.contains(PacketHeaderFlags::ENCRYPTED_CHECKSUM)
            && !flags.contains(PacketHeaderFlags::RETRANSMISSION)
            && number(0).is_multiple_of(3)
        {
            self.lost.fetch_add(1, Ordering::Relaxed);
            return Box::pin(async { Ok(()) });
        }
        self.udp.send(server, channel, bytes)
    }

    fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
        self.udp.recv(buf)
    }
}

#[tokio::test]
async fn a_player_can_play_although_packets_get_lost() {
    const LINES: usize = 10;
    let server = TestServer::spawn("lost-packets", None);
    let lost = Arc::default();
    let transport = Lossy {
        udp: NativeUdpTransport::bind_ephemeral().await.unwrap(),
        lost: Arc::clone(&lost),
    };
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("ari", "pw")
        .with_transport(Box::new(transport))
        .with_connect_timeout(Duration::from_secs(45))
        .connect()
        .await
        .expect("login should succeed");
    client.create_character("Ari").await.expect("create");
    client.enter_world("Ari").await.expect("enter the world");

    let mut events = client.subscribe();
    let lines: Vec<_> = (0..LINES).map(|i| format!("Line {i}")).collect();
    for line in &lines {
        client.say(line).await.expect("say should queue");
    }
    let mut heard = Vec::new();
    let all = async {
        while heard.len() < LINES {
            let event = events.recv().await.expect("the client should go on");
            if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearSpeech {
                message, ..
            })) = event
            {
                heard.push(message);
            }
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(45), all).await;
    assert_eq!(heard, lines);
    assert!(result.is_ok());
    assert!(lost.load(Ordering::Relaxed) > LINES / 3);
}
