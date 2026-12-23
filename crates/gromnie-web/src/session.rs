//! Drives a connected client until its session ends.

use std::future::Future;
use std::time::Duration;

use futures_util::future::{Either, select};
use futures_util::pin_mut;
use gromnie_client::client::Client;
use gromnie_client::instant::Instant;

use crate::util::log_error;

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

/// Why a session ended.
#[derive(Debug)]
pub(crate) enum SessionEnd {
    /// The server didn't answer in time. The client has already emitted events
    /// that say so.
    TimedOut,
    RecvFailed(std::io::Error),
}

/// Run the client until its session ends.
///
/// `tick` returns a future that resolves after a short delay. It bounds how
/// long queued actions, keepalives and timeouts wait when the server is quiet.
pub(crate) async fn run<T: Future<Output = ()>>(
    client: &mut Client,
    tick: impl Fn() -> T,
    on_packet: impl Fn(&[u8]),
) -> SessionEnd {
    let mut buf = vec![0u8; 65536];
    let mut last_keepalive = Instant::now();

    loop {
        let received = {
            let recv = client.recv_packet(&mut buf);
            let tick = tick();
            pin_mut!(recv, tick);
            match select(recv, tick).await {
                Either::Left((received, _)) => Some(received),
                Either::Right(_) => None,
            }
        };
        match received {
            Some(Ok((len, addr))) => {
                on_packet(&buf[..len]);
                client.process_packet(&buf[..len], len, &addr).await;
                client.process_messages();
            }
            Some(Err(e)) => return SessionEnd::RecvFailed(e),
            None => {}
        }

        if client.check_state_timeout() {
            return SessionEnd::TimedOut;
        }

        client.process_actions();
        client.process_game_actions();
        if let Err(e) = client.send_pending_messages().await {
            log_error(&format!("send_pending error: {e}"));
        }

        if last_keepalive.elapsed() >= KEEPALIVE_INTERVAL {
            if let Err(e) = client.send_keepalive().await {
                log_error(&format!("keepalive error: {e}"));
            }
            last_keepalive = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gromnie_client::client::{ServerInfo, SimpleClientAction};
    use gromnie_client::transport::{ClientTransport, TransportChannel, TransportFuture};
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
            mpsc::channel(256).0,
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

    fn connect_request() -> Vec<u8> {
        const CONNECT_REQUEST: u32 = 0x0004_0000;
        let mut packet = vec![0; 20 + 32];
        packet[4..8].copy_from_slice(&CONNECT_REQUEST.to_le_bytes());
        packet[16..18].copy_from_slice(&32u16.to_le_bytes());
        packet
    }

    #[tokio::test]
    async fn sends_queued_chat_while_the_server_is_quiet() {
        let mut h = harness().await;
        h.incoming.send(connect_request()).unwrap();
        let session = run(&mut h.client, tick, |_| {});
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
        let session = run(&mut h.client, tick, |_| {});
        let end = tokio::time::timeout(Duration::from_secs(5), session)
            .await
            .expect("the login should time out");
        assert!(matches!(end, SessionEnd::TimedOut), "{end:?}");
    }

    #[tokio::test]
    async fn ends_when_the_connection_closes() {
        let mut h = harness().await;
        drop(h.incoming);
        let end = run(&mut h.client, tick, |_| {}).await;
        assert!(matches!(end, SessionEnd::RecvFailed(_)), "{end:?}");
    }
}
