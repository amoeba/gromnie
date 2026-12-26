//! End-to-end login test: a real `gromnie-client` logs in to the real binary,
//! though the `ConnectResponse` doesn't always get through, or gets through
//! more than once.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asheron_rs::enums::PacketHeaderFlags;
use common::TestServer;
use gromnie_client::api::{ApiError, GromnieClient};
use gromnie_client::client::{ClientError, ServerInfo};
use gromnie_client::transport::{
    ClientTransport, NativeUdpTransport, TransportChannel, TransportFuture,
};

/// Like ACE, which ignores a `ConnectResponse` until it has checked the
/// password: the first `ignored` of them do nothing. Each one after that
/// arrives `copies` times.
struct Handshake {
    udp: NativeUdpTransport,
    ignored: usize,
    copies: usize,
    sent: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl ClientTransport for Handshake {
    fn send<'a>(
        &'a mut self,
        server: &'a ServerInfo,
        channel: TransportChannel,
        bytes: Vec<u8>,
    ) -> TransportFuture<'a, ()> {
        Box::pin(async move {
            let flags = PacketHeaderFlags::CONNECT_RESPONSE.bits().to_le_bytes();
            if bytes[4..8] != flags {
                return self.udp.send(server, channel, bytes).await;
            }
            let sent = {
                let mut sent = self.sent.lock().unwrap();
                sent.push(bytes.clone());
                sent.len()
            };
            if sent > self.ignored {
                for _ in 0..self.copies {
                    self.udp.send(server, channel, bytes.clone()).await?;
                }
            }
            Ok(())
        })
    }

    fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
        self.udp.recv(buf)
    }
}

/// Log in. Also returns each `ConnectResponse` that the client sent.
async fn log_in(
    server: &TestServer,
    ignored: usize,
    copies: usize,
    timeout: Duration,
) -> (Result<GromnieClient, ApiError>, Arc<Mutex<Vec<Vec<u8>>>>) {
    let sent = Arc::default();
    let transport = Handshake {
        udp: NativeUdpTransport::bind_ephemeral().await.unwrap(),
        ignored,
        copies,
        sent: Arc::clone(&sent),
    };
    let client = GromnieClient::builder()
        .with_server(format!("127.0.0.1:{}", server.port))
        .with_account("ari", "pw")
        .with_transport(Box::new(transport))
        .with_login_timeout(timeout)
        .with_connect_timeout(Duration::from_secs(20));
    (client.connect().await, sent)
}

#[tokio::test]
async fn logs_in_when_the_first_connect_responses_are_ignored() {
    let server = TestServer::spawn("connect-response-ignored", None);
    let (client, sent) = log_in(&server, 2, 1, Duration::from_secs(10)).await;
    let client = client.expect("login should succeed");
    let sent = sent.lock().unwrap().clone();
    assert!(sent.len() >= 3, "sent {} times", sent.len());
    assert!(sent.iter().all(|again| *again == sent[0]), "{sent:02x?}");
    client.create_character("Ari").await.expect("create");
}

#[tokio::test]
async fn repeated_connect_responses_do_no_harm() {
    let server = TestServer::spawn("connect-response-repeated", None);
    let (client, _) = log_in(&server, 0, 20, Duration::from_secs(10)).await;
    let client = client.expect("login should succeed");
    client.create_character("Ari").await.expect("create");
    client.enter_world("Ari").await.expect("enter the world");
}

#[tokio::test]
async fn gives_up_when_every_connect_response_is_ignored() {
    let server = TestServer::spawn("connect-response-lost", None);
    let (client, sent) = log_in(&server, usize::MAX, 1, Duration::from_secs(2)).await;
    let Err(error) = client else {
        panic!("login should fail");
    };
    assert!(
        matches!(error, ApiError::Client(ClientError::LoginTimeout)),
        "{error}"
    );
    // One every third of a second, for 2 seconds.
    let sent = sent.lock().unwrap().len();
    assert!((2..=7).contains(&sent), "sent {sent} times");
}
