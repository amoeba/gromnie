use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::pin::Pin;

#[cfg(not(target_arch = "wasm32"))]
use tracing::{debug, warn};

use crate::client::ServerInfo;

pub type TransportFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, std::io::Error>> + Send + 'a>>;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub enum TransportChannel {
    Login,
    World,
}

pub trait ClientTransport: Send + Sync {
    fn send<'a>(
        &'a mut self,
        server: &'a ServerInfo,
        channel: TransportChannel,
        bytes: Vec<u8>,
    ) -> TransportFuture<'a, ()>;

    fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)>;
}

#[cfg(not(target_arch = "wasm32"))]
pub struct NativeUdpTransport {
    socket: tokio::net::UdpSocket,
    /// Where the server's packets come from: both ports of each address that
    /// something was sent to. Its name can stand for more than one.
    servers: Vec<SocketAddr>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeUdpTransport {
    pub async fn bind_ephemeral() -> Result<Self, std::io::Error> {
        let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
        Ok(Self {
            socket,
            servers: Vec::new(),
        })
    }

    fn expect_answers(&mut self, server: &ServerInfo, sent_to: SocketAddr) {
        // What's sent to 0.0.0.0 reaches this computer.
        let ip = match sent_to.ip() {
            ip if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
            ip => ip,
        };
        for port in [server.login_port, server.world_port] {
            let address = SocketAddr::new(ip, port);
            if !self.servers.contains(&address) {
                self.servers.push(address);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ClientTransport for NativeUdpTransport {
    fn send<'a>(
        &'a mut self,
        server: &'a ServerInfo,
        channel: TransportChannel,
        bytes: Vec<u8>,
    ) -> TransportFuture<'a, ()> {
        Box::pin(async move {
            let dest_addr = match channel {
                TransportChannel::Login => server.login_addr().await?,
                TransportChannel::World => server.world_addr().await?,
            };
            debug!(
                target: "net",
                "📤 TX {} bytes -> {} [{:?}]: {:02X?}",
                bytes.len(),
                dest_addr,
                channel,
                bytes
            );
            self.expect_answers(server, dest_addr);
            self.socket.send_to(&bytes, dest_addr).await?;
            Ok(())
        })
    }

    /// Packets from anyone else are ignored. Retail clients did that too, but only
    /// compared the IP address, not the port: Mag-nus/acclient-AI-RE at 6d74cf58,
    /// 2013 build, `ClientNet::VerifyHeader`. Here, that would let in packets from
    /// other servers on the same computer, such as in tests.
    fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
        Box::pin(async move {
            loop {
                let (size, from_addr) = self.socket.recv_from(buf).await?;
                if !self.servers.contains(&from_addr) {
                    warn!(target: "net", "Ignored {} bytes from {}, which isn't the server", size, from_addr);
                    // Many of these mustn't keep the caller from its other work.
                    tokio::task::yield_now().await;
                    continue;
                }
                debug!(
                    target: "net",
                    "📥 RX {} bytes <- {}: {:02X?}",
                    size,
                    from_addr,
                    &buf[..size]
                );
                return Ok((size, from_addr));
            }
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::UdpSocket;

    async fn socket() -> (UdpSocket, u16) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        (socket, port)
    }

    /// What arrives soon.
    async fn receive(transport: &mut NativeUdpTransport) -> Option<Vec<u8>> {
        let mut buf = [0; 64];
        let received = tokio::time::timeout(Duration::from_millis(200), transport.recv(&mut buf));
        let (size, _) = received.await.ok()?.unwrap();
        Some(buf[..size].to_vec())
    }

    #[tokio::test]
    async fn only_packets_from_the_server_arrive() {
        let (login, login_port) = socket().await;
        let (world, world_port) = socket().await;
        let (stranger, _) = socket().await;
        for host in ["127.0.0.1", "localhost"] {
            let server = ServerInfo {
                host: host.into(),
                login_port,
                world_port,
            };
            let mut transport = NativeUdpTransport::bind_ephemeral().await.unwrap();
            let port = transport.socket.local_addr().unwrap().port();
            let client = ("127.0.0.1", port);

            stranger.send_to(b"too early", client).await.unwrap();
            assert_eq!(receive(&mut transport).await, None, "{host}");

            let sent = transport.send(&server, TransportChannel::Login, b"login".into());
            sent.await.unwrap();
            stranger.send_to(b"stranger", client).await.unwrap();
            login.send_to(b"from login", client).await.unwrap();
            world.send_to(b"from world", client).await.unwrap();
            for expected in [&b"from login"[..], b"from world"] {
                let received = receive(&mut transport).await;
                assert_eq!(received.as_deref(), Some(expected), "{host}");
            }
            assert_eq!(receive(&mut transport).await, None, "{host}");
        }
    }

    /// Not every system can send there.
    #[tokio::test]
    async fn answers_from_0_0_0_0_come_from_this_computer() {
        let mut transport = NativeUdpTransport::bind_ephemeral().await.unwrap();
        let server = ServerInfo::new("0.0.0.0".into(), 9000);
        for _ in 0..2 {
            transport.expect_answers(&server, "0.0.0.0:9000".parse().unwrap());
            let expected = ["127.0.0.1:9000", "127.0.0.1:9001"].map(|it| it.parse().unwrap());
            assert_eq!(transport.servers, expected);
        }
    }
}
