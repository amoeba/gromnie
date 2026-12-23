//! Host-side architecture: actor-per-connection with a supervisor. A
//! supervisor owns both UDP sockets and per-peer connection tasks (spawned
//! per peer); connection tasks reply directly on the shared sockets. Each
//! connection task spawns an idle-timeout child ([`IdleTimer`]) that is
//! re-armed on every inbound datagram — the seam for future per-connection
//! children (write-behind, cache refresh, …).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use gromnie_server_core::Connection;
use gromnie_server_core::protocol::{is_login_request, parse_connect_response};
use gromnie_server_core::store::Store;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

const MAX_CONNECTIONS: usize = 10_000;
const REAPER_INTERVAL: Duration = Duration::from_secs(5);

pub struct ServerArgs {
    pub host: String,
    pub port: u16,
    pub store: Arc<dyn Store>,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    pub idle_timeout: Duration,
}

enum ConnectionMsg {
    Datagram {
        datagram: Vec<u8>,
        peer: SocketAddr,
        from_world: bool,
    },
}

#[derive(Clone)]
struct ConnectionHandle {
    tx: mpsc::Sender<ConnectionMsg>,
    /// The address that the client logged in from.
    peer: SocketAddr,
    cookie: u64,
}

#[derive(Clone)]
struct ConnectionCtx {
    login_socket: Arc<UdpSocket>,
    world_socket: Arc<UdpSocket>,
    store: Arc<dyn Store>,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    idle_timeout: Duration,
}

/// Idle-timeout child task; cancelled + respawned on activity.
struct IdleTimer {
    child: JoinHandle<()>,
    timeout: Duration,
}

impl IdleTimer {
    fn spawn(timeout: Duration) -> Self {
        let child = tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
        });
        Self { child, timeout }
    }

    fn rearm(self) -> Self {
        self.child.abort();
        Self::spawn(self.timeout)
    }

    fn cancel(self) {
        self.child.abort();
    }
}

pub async fn run(args: ServerArgs) -> std::io::Result<()> {
    let ServerArgs {
        host,
        port,
        store,
        now,
        log_fn,
        idle_timeout,
    } = args;

    let bind = format!("{host}:{port}");
    let world_bind = format!("{host}:{}", port + 1);

    let login_socket = Arc::new(UdpSocket::bind(&bind).await?);
    let world_socket = Arc::new(UdpSocket::bind(&world_bind).await?);

    info!("listening on {bind} (UDP login)");
    info!("listening on {world_bind} (UDP world)");

    let ctx = || ConnectionCtx {
        login_socket: login_socket.clone(),
        world_socket: world_socket.clone(),
        store: store.clone(),
        now: now.clone(),
        log_fn: log_fn.clone(),
        idle_timeout,
    };

    // A host can have more than one UDP client connected at once (for example,
    // the launcher probes the login server while the game client is logging
    // in). Key sessions by the complete endpoint so that one source port does
    // not replace another session from the same IP address. A client that uses
    // a socket for each of our ports has an entry for each.
    let mut connections: HashMap<SocketAddr, ConnectionHandle> = HashMap::new();
    let mut login_buf = vec![0u8; 65535];
    let mut world_buf = vec![0u8; 65535];
    let mut reaper = tokio::time::interval(REAPER_INTERVAL);
    reaper.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let (peer, from_world, datagram) = tokio::select! {
            res = login_socket.recv_from(&mut login_buf) => {
                let (len, peer) = res?;
                (peer, false, login_buf[..len].to_vec())
            }
            res = world_socket.recv_from(&mut world_buf) => {
                let (len, peer) = res?;
                (peer, true, world_buf[..len].to_vec())
            }
            _ = reaper.tick() => {
                let mut dead = Vec::new();
                for (peer, handle) in connections.iter() {
                    if handle.tx.is_closed() {
                        dead.push(*peer);
                    }
                }
                for peer in dead {
                    connections.remove(&peer);
                    debug!("reaped stale connection {peer}");
                }
                continue;
            }
        };

        debug_inbound_datagram(&datagram, from_world, peer, datagram.len());

        let is_login = is_login_request(&datagram);
        if is_login {
            info!("connect attempt from {peer}");
            if let Some(stale) = connections.remove(&peer) {
                info!("resetting stale connection for {peer}");
                connections.retain(|_, handle| !handle.tx.same_channel(&stale.tx));
            }
        }

        // The ConnectResponse is the first packet a client sends to the world
        // port. Like ACE, find its connection by cookie and IP address, as its
        // port can differ from the one that logged in.
        if let Some(cookie) = parse_connect_response(&datagram)
            && let Some(handle) = connections
                .values()
                .find(|handle| handle.cookie == cookie && handle.peer.ip() == peer.ip())
                .cloned()
        {
            // Keep one address besides the login one, so that a client can't
            // fill the map. It's fine for these to go over the cap.
            connections
                .retain(|addr, other| *addr == other.peer || !other.tx.same_channel(&handle.tx));
            connections.insert(peer, handle);
        }

        if !connections.contains_key(&peer) {
            if connections.len() >= MAX_CONNECTIONS {
                warn!("connection cap reached ({MAX_CONNECTIONS}); dropping datagram from {peer}");
                continue;
            }
            let handle = ConnectionHandle::spawn(peer, ctx());
            debug!("new connection for {peer}");
            connections.insert(peer, handle);
        }

        // Non-blocking forward: a full queue or dead task drops the datagram
        // for that peer only (UDP is lossy; other peers are unaffected).
        let msg = ConnectionMsg::Datagram {
            datagram: datagram.clone(),
            peer,
            from_world,
        };
        let mut delivered = false;
        if let Some(handle) = connections.get_mut(&peer) {
            match handle.tx.try_send(msg) {
                Ok(()) => delivered = true,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    warn!("connection task for {peer} is overloaded; dropping datagram");
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    debug!("stale connection handle for {peer}; respawning");
                    connections.remove(&peer);
                }
            }
        }
        if !delivered && !connections.contains_key(&peer) {
            let handle = ConnectionHandle::spawn(peer, ctx());
            debug!("respawned connection task for {peer}");
            let tx = handle.tx.clone();
            connections.insert(peer, handle);
            let _ = tx.try_send(ConnectionMsg::Datagram {
                datagram,
                peer,
                from_world,
            });
        }
    }
}

impl ConnectionHandle {
    fn spawn(peer: SocketAddr, ctx: ConnectionCtx) -> Self {
        let (tx, rx) = mpsc::channel::<ConnectionMsg>(64);
        let cookie = rand::random();
        tokio::spawn(connection_task(peer, cookie, ctx, rx));
        Self { tx, peer, cookie }
    }
}

async fn connection_task(
    peer: SocketAddr,
    cookie: u64,
    ctx: ConnectionCtx,
    mut rx: mpsc::Receiver<ConnectionMsg>,
) {
    let mut conn = Connection::new(
        {
            let now = ctx.now.clone();
            move || now()
        },
        {
            let log_fn = ctx.log_fn.clone();
            move |msg: &str| log_fn(msg)
        },
        ctx.store.clone(),
    )
    .with_cookie(cookie);
    let mut idle = IdleTimer::spawn(ctx.idle_timeout);

    loop {
        tokio::select! {
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                let ConnectionMsg::Datagram { datagram, peer, from_world } = msg;

                let replies = conn.handle_datagram(&datagram).await;
                let socket = if from_world { &ctx.world_socket } else { &ctx.login_socket };
                for out in replies {
                    if let Err(e) = socket.send_to(&out, peer).await {
                        warn!("send reply to {peer} failed: {e}");
                    }
                }

                // Handling the datagram can outlast the timeout, and that time
                // isn't the client's.
                idle = idle.rearm();
            }
            _ = &mut idle.child => {
                info!("connection {peer} idle > {:?}; shutting down", ctx.idle_timeout);
                break;
            }
        }
    }

    idle.cancel();
}

fn debug_inbound_datagram(datagram: &[u8], from_world: bool, peer: SocketAddr, len: usize) {
    const FLAGS_OFFSET: usize = 4;
    const FRAGMENT_OPCODE_OFFSET: usize = 20 + 16; // packet header + fragment header
    const CONNECT_RESPONSE_FLAG: u32 = 0x0008_0000;

    let read_u32 = |offset: usize| -> u32 {
        datagram
            .get(offset..offset + 4)
            .and_then(|slice| slice.try_into().ok())
            .map(u32::from_le_bytes)
            .unwrap_or(0)
    };

    let flags = read_u32(FLAGS_OFFSET);
    let opcode = read_u32(FRAGMENT_OPCODE_OFFSET);
    debug!(
        "recv ({}) from {peer} len={len} flags=0x{flags:08x} opcode=0x{opcode:04x}{}",
        if from_world { "world" } else { "login" },
        if flags & CONNECT_RESPONSE_FLAG != 0 {
            " connect_response"
        } else {
            ""
        }
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use asheron_rs::enums::PacketHeaderFlags;
    use asheron_rs::writers::{write_i32, write_string, write_string32l, write_u32};
    use gromnie_server_core::protocol::build_c2s_packet;
    use gromnie_server_core::store::MemoryStore;

    fn login_request() -> Vec<u8> {
        let mut payload = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut payload);
        write_string(&mut cursor, "1802").unwrap();
        write_u32(&mut cursor, 0).unwrap();
        write_u32(&mut cursor, 2).unwrap(); // AdminAccountOverride
        write_u32(&mut cursor, 0).unwrap();
        write_i32(&mut cursor, 0).unwrap();
        write_string(&mut cursor, "slow").unwrap();
        write_string(&mut cursor, "").unwrap();
        write_string32l(&mut cursor, "pw", false).unwrap();
        let size = payload.len() as u16;
        build_c2s_packet(0, PacketHeaderFlags::LOGIN_REQUEST, 0, 0, size, 0, &payload)
    }

    /// Creating an account can take longer than the idle timeout on a slow disk.
    #[tokio::test(flavor = "multi_thread")]
    async fn time_spent_on_a_datagram_does_not_count_as_idle() {
        let socket = || async { Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()) };
        let client = socket().await;
        let peer = client.local_addr().unwrap();
        let handle = ConnectionHandle::spawn(
            peer,
            ConnectionCtx {
                login_socket: socket().await,
                world_socket: socket().await,
                store: Arc::new(MemoryStore::new()),
                now: Arc::new(|| {
                    std::thread::sleep(Duration::from_millis(600));
                    0.0
                }),
                log_fn: Arc::new(|_| {}),
                idle_timeout: Duration::from_millis(500),
            },
        );

        let datagram = login_request();
        let sent = handle.tx.try_send(ConnectionMsg::Datagram {
            datagram,
            peer,
            from_world: false,
        });
        assert!(sent.is_ok());
        let mut buf = [0; 1024];
        let reply = client.recv_from(&mut buf);
        tokio::time::timeout(Duration::from_secs(10), reply)
            .await
            .expect("the server should reply")
            .unwrap();

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!handle.tx.is_closed(), "the client was dropped as idle");
        tokio::time::timeout(Duration::from_secs(10), handle.tx.closed())
            .await
            .expect("the client should be dropped once it's idle");
    }
}
