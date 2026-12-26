//! One step of driving a [`Client`], shared by every loop that does so.
//!
//! The loops themselves differ in how they lock the client, take commands and
//! report errors, so they stay with their platforms: `driver` for native
//! clients, `gromnie-web` for browsers and `gromnie-ios-bridge` for iOS.

use std::future::Future;
use std::time::Duration;

use crate::client::Client;
use crate::instant::Instant;

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

/// What a loop should do after a [`Pump::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Continue,
    /// The server didn't answer in time and the client won't try again. It has
    /// already emitted events that say so.
    TimedOut,
}

/// Why a [`Pump::step`] stopped early.
#[derive(Debug)]
pub enum PumpError {
    Recv(std::io::Error),
    Send(std::io::Error),
}

impl std::fmt::Display for PumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PumpError::Recv(e) => write!(f, "receive failed: {e}"),
            PumpError::Send(e) => write!(f, "send failed: {e}"),
        }
    }
}

impl std::error::Error for PumpError {}

/// State kept between steps.
pub struct Pump {
    buf: Vec<u8>,
    last_keepalive: Instant,
}

impl Default for Pump {
    fn default() -> Self {
        Self::new()
    }
}

impl Pump {
    pub fn new() -> Self {
        Self {
            buf: vec![0; 65536],
            last_keepalive: Instant::now(),
        }
    }

    /// Wait for a packet or for `tick`, then do everything that's due: handle
    /// the packet, check for timeouts, send what's queued, retry the login,
    /// repeat the ConnectResponse and send a keepalive.
    ///
    /// `tick` should resolve after a short delay. It bounds how long the rest
    /// waits when the server is quiet. `on_packet` sees each packet before the
    /// client handles it.
    pub async fn step(
        &mut self,
        client: &mut Client,
        tick: impl Future<Output = ()>,
        on_packet: impl FnOnce(&[u8]),
    ) -> Result<Step, PumpError> {
        let received = tokio::select! {
            biased;
            received = client.recv_packet(&mut self.buf) => Some(received),
            () = tick => None,
        };
        if let Some(received) = received {
            let (len, peer) = received.map_err(PumpError::Recv)?;
            on_packet(&self.buf[..len]);
            client.process_packet(&self.buf[..len], len, &peer).await;
            client.process_messages();
        }

        if client.check_state_timeout() {
            return Ok(Step::TimedOut);
        }

        // A failure to send one thing shouldn't hold up the rest.
        let mut sent = client.send_queued().await;

        // Off by default, see `Client::set_login_retry`.
        if client.should_retry() {
            client.update_retry_time();
            sent = sent.and(client.do_login().await);
        }

        sent = sent.and(client.repeat_connect_response().await);

        // The server would drop it before, and then miss its sequence number.
        if !client.awaits_connection() && self.last_keepalive.elapsed() >= KEEPALIVE_INTERVAL {
            self.last_keepalive = Instant::now();
            sent = sent.and(client.send_keepalive().await);
        }

        sent.map_err(PumpError::Send)?;
        Ok(Step::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::constants::PACKET_HEADER_SIZE;
    use crate::client::{ServerInfo, SimpleClientAction};
    use crate::transport::{ClientTransport, TransportChannel, TransportFuture};
    use asheron_rs::enums::PacketHeaderFlags;
    use std::net::SocketAddr;
    use tokio::sync::mpsc;

    /// Delivers the packets it's given, then stays quiet.
    struct FakeTransport {
        incoming: mpsc::UnboundedReceiver<Vec<u8>>,
        sent: mpsc::UnboundedSender<Vec<u8>>,
    }

    impl ClientTransport for FakeTransport {
        fn send<'a>(
            &'a mut self,
            _server: &'a ServerInfo,
            _channel: TransportChannel,
            bytes: Vec<u8>,
        ) -> TransportFuture<'a, ()> {
            let _ = self.sent.send(bytes);
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
            Box::pin(async move {
                let packet = self
                    .incoming
                    .recv()
                    .await
                    .ok_or(std::io::ErrorKind::ConnectionReset)?;
                buf[..packet.len()].copy_from_slice(&packet);
                Ok((packet.len(), "127.0.0.1:9000".parse().unwrap()))
            })
        }
    }

    struct Harness {
        client: Client,
        actions: mpsc::UnboundedSender<SimpleClientAction>,
        incoming: mpsc::UnboundedSender<Vec<u8>>,
        sent: mpsc::UnboundedReceiver<Vec<u8>>,
    }

    async fn harness() -> Harness {
        let (incoming, incoming_rx) = mpsc::unbounded_channel();
        let (sent_tx, sent) = mpsc::unbounded_channel();
        let (mut client, actions) = Client::new_with_transport(
            1,
            "127.0.0.1:9000".to_string(),
            "acct".to_string(),
            "pw".to_string(),
            None,
            crate::client::event_queue().0,
            false,
            Box::new(FakeTransport {
                incoming: incoming_rx,
                sent: sent_tx,
            }),
        )
        .await;
        client.set_ui_delay(Duration::ZERO);
        Harness {
            client,
            actions,
            incoming,
            sent,
        }
    }

    fn tick() -> impl Future<Output = ()> {
        tokio::time::sleep(Duration::from_millis(5))
    }

    /// Steps the client until its session ends.
    async fn run(client: &mut Client) -> Result<Step, PumpError> {
        let mut pump = Pump::new();
        loop {
            match pump.step(client, tick(), |_| {}).await {
                Ok(Step::Continue) => {}
                end => return end,
            }
        }
    }

    fn connect_request() -> Vec<u8> {
        packet(PacketHeaderFlags::CONNECT_REQUEST, &[0; 32])
    }

    /// A packet from the server with only a header and `body`.
    fn packet(flags: PacketHeaderFlags, body: &[u8]) -> Vec<u8> {
        let mut packet = vec![0; PACKET_HEADER_SIZE];
        packet[4..8].copy_from_slice(&flags.bits().to_le_bytes());
        packet[16..18].copy_from_slice(&(body.len() as u16).to_le_bytes());
        packet.extend_from_slice(body);
        packet
    }

    /// Steps the client for a while, then returns the flags of what it sent.
    async fn sent_within(h: &mut Harness, pump: &mut Pump, time: Duration) -> Vec<u32> {
        let steps = async {
            loop {
                pump.step(&mut h.client, tick(), |_| {}).await.unwrap();
            }
        };
        let _ = tokio::time::timeout(time, steps).await;
        std::iter::from_fn(|| h.sent.try_recv().ok())
            .map(|sent| u32::from_le_bytes(sent[4..8].try_into().unwrap()))
            .collect()
    }

    /// ACE ignores a ConnectResponse until it has checked the password.
    #[tokio::test]
    async fn repeats_the_connect_response_until_the_server_answers() {
        let connect_response = PacketHeaderFlags::CONNECT_RESPONSE.bits();
        let mut h = harness().await;
        let mut pump = Pump::new();
        h.incoming.send(connect_request()).unwrap();
        let sent = sent_within(&mut h, &mut pump, Duration::from_millis(900)).await;
        assert!((2..=3).contains(&sent.len()), "{sent:x?}");
        assert!(sent.iter().all(|flags| *flags == connect_response));

        // ACE sends these on a timer, even before it has checked the password.
        let ack = packet(PacketHeaderFlags::ACK_SEQUENCE, &[0; 4]);
        h.incoming.send(ack).unwrap();
        let sent = sent_within(&mut h, &mut pump, Duration::from_millis(500)).await;
        assert!(sent.contains(&connect_response), "{sent:x?}");

        let time_sync = packet(PacketHeaderFlags::TIME_SYNC, &[0; 8]);
        h.incoming.send(time_sync).unwrap();
        let sent = sent_within(&mut h, &mut pump, Duration::from_millis(500)).await;
        assert!(sent.is_empty(), "the server answered");

        // It's late, as the server had already sent it again.
        h.incoming.send(connect_request()).unwrap();
        let sent = sent_within(&mut h, &mut pump, Duration::from_millis(500)).await;
        assert!(sent.is_empty(), "the client is already connected");
    }

    /// ACE drops them until it has checked the password, and then waits for
    /// their sequence numbers.
    #[tokio::test]
    async fn sends_no_keepalive_until_the_server_answers() {
        let mut h = harness().await;
        let mut pump = Pump::new();
        let overdue = Instant::now() - KEEPALIVE_INTERVAL;
        pump.last_keepalive = overdue;
        h.incoming.send(connect_request()).unwrap();
        let sent = sent_within(&mut h, &mut pump, Duration::from_millis(100)).await;
        assert_eq!(sent, [PacketHeaderFlags::CONNECT_RESPONSE.bits()]);

        pump.last_keepalive = overdue;
        let time_sync = packet(PacketHeaderFlags::TIME_SYNC, &[0; 8]);
        h.incoming.send(time_sync).unwrap();
        let sent = sent_within(&mut h, &mut pump, Duration::from_millis(100)).await;
        let keepalive = PacketHeaderFlags::TIME_SYNC | PacketHeaderFlags::ENCRYPTED_CHECKSUM;
        assert_eq!(sent, [keepalive.bits()]);
    }

    #[tokio::test]
    async fn repeated_connect_requests_do_not_put_off_the_timeout() {
        let mut h = harness().await;
        h.client.set_login_timeout(Duration::from_millis(300));
        let incoming = h.incoming.clone();
        let repeat = async {
            while incoming.send(connect_request()).is_ok() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let end = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                end = run(&mut h.client) => end,
                () = repeat => unreachable!("the client is still there"),
            }
        });
        let end = end.await.expect("the login should time out");
        assert!(matches!(end, Ok(Step::TimedOut)), "{end:?}");
    }

    #[tokio::test]
    async fn sends_queued_chat_while_the_server_is_quiet() {
        let mut h = harness().await;
        h.incoming.send(connect_request()).unwrap();
        let session = run(&mut h.client);
        let check = async {
            h.sent.recv().await.expect("a reply to the handshake");
            tokio::time::sleep(Duration::from_millis(50)).await;
            while h.sent.try_recv().is_ok() {}
            h.actions
                .send(SimpleClientAction::SendChatSay {
                    message: "hello there".to_string(),
                })
                .unwrap();
            loop {
                let packet = h.sent.recv().await.unwrap();
                if packet.windows(11).any(|bytes| bytes == b"hello there") {
                    break;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                end = session => panic!("session ended: {end:?}"),
                () = check => {}
            }
        })
        .await
        .expect("the chat should be sent without waiting for a packet");
    }

    #[tokio::test]
    async fn ends_when_the_server_never_answers() {
        let mut h = harness().await;
        h.client.set_login_timeout(Duration::from_millis(50));
        let session = run(&mut h.client);
        let end = tokio::time::timeout(Duration::from_secs(5), session)
            .await
            .expect("the login should time out");
        assert!(matches!(end, Ok(Step::TimedOut)), "{end:?}");
    }

    #[tokio::test]
    async fn failing_sends_do_not_hold_up_the_timeout() {
        let mut h = harness().await;
        h.client.set_login_timeout(Duration::from_millis(50));
        let mut pump = Pump::new();
        let steps = async {
            loop {
                // There's no session, so this fails every time.
                h.actions
                    .send(SimpleClientAction::SendChatSay {
                        message: "hello".to_string(),
                    })
                    .unwrap();
                if let Ok(step) = pump.step(&mut h.client, tick(), |_| {}).await {
                    break step;
                }
            }
        };
        let step = tokio::time::timeout(Duration::from_secs(5), steps)
            .await
            .expect("the login should time out");
        assert_eq!(step, Step::TimedOut);
    }

    #[tokio::test]
    async fn ends_when_the_connection_closes() {
        let mut h = harness().await;
        drop(h.incoming);
        let end = run(&mut h.client).await;
        assert!(matches!(end, Err(PumpError::Recv(_))), "{end:?}");
    }
}
