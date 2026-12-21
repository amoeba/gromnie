//! Host-side connection architecture: actor-per-connection with a supervisor.
//!
//! One supervisor task owns the login + world sockets and a map of per-peer
//! connection tasks (actor-per-connection). The supervisor reads datagrams,
//! detects stale logins, routes to the right task and reaps dead handles.
//! Replies are sent by the connection tasks directly on the shared sockets —
//! tokio's `UdpSocket` is clonable and `Send + Sync` — so the supervisor stays
//! hot-path-only.
//!
//! Each connection task owns a small registry of child tasks, spawned through
//! an [`IdleTimer`]. The one spawned today is the idle-timeout timer: any
//! inbound datagram re-arms it, and the task self-terminates when the client
//! goes silent (UDP is connectionless — inactivity is the only observable
//! disconnect). The same pattern is the intended seam for future per-connection
//! work (stats write-behind, cache refresh, …). The supervisor tracks every
//! connection task and owns the whole tree: it spawns, resets (login) and
//! reaps (idle).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use gromnie_server_core::Connection;
use gromnie_server_core::protocol::is_login_request;
use gromnie_server_core::store::Store;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

/// Bound on concurrent connection tasks; excess datagrams are logged and dropped.
const MAX_CONNECTIONS: usize = 10_000;

/// How often the supervisor reaps handles whose task exited on its own.
const REAPER_INTERVAL: Duration = Duration::from_secs(5);

/// Arguments for [`run`].
pub struct ServerArgs {
    pub host: String,
    pub port: u16,
    pub store: Arc<dyn Store>,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    /// Idle timeout for per-connection tasks (overridable for tests).
    pub idle_timeout: Duration,
}

/// One inbound datagram, sent to a connection task.
enum ConnectionMsg {
    Datagram {
        datagram: Vec<u8>,
        peer: SocketAddr,
        from_world: bool,
    },
}

struct ConnectionHandle {
    tx: mpsc::Sender<ConnectionMsg>,
}

/// Everything a per-peer connection task needs, cloned per task.
#[derive(Clone)]
struct ConnectionCtx {
    login_socket: Arc<UdpSocket>,
    world_socket: Arc<UdpSocket>,
    store: Arc<dyn Store>,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    idle_timeout: Duration,
}

/// A self-owned child task that completes when the client has been idle for
/// the configured timeout. Re-armed (cancelled + respawned) on every inbound
/// datagram.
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

    /// Cancel this timer and respawn it (activity was seen).
    fn rearm(self) -> Self {
        self.child.abort();
        Self::spawn(self.timeout)
    }

    /// Cancel the child.
    fn cancel(self) {
        self.child.abort();
    }
}

/// The core loop: bind sockets, run the supervisor, spawn per-peer tasks.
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

    info!("listening on {bind} (UDP login)");
    info!("listening on {world_bind} (UDP world)");

    let login_socket = Arc::new(UdpSocket::bind(&bind).await?);
    let world_socket = Arc::new(UdpSocket::bind(&world_bind).await?);

    let ctx = || ConnectionCtx {
        login_socket: login_socket.clone(),
        world_socket: world_socket.clone(),
        store: store.clone(),
        now: now.clone(),
        log_fn: log_fn.clone(),
        idle_timeout,
    };

    let mut connections: HashMap<IpAddr, ConnectionHandle> = HashMap::new();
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
                // Reap handles whose task exited on its own (idle timeout).
                let mut dead = Vec::new();
                for (ip, handle) in connections.iter() {
                    if handle.tx.is_closed() {
                        dead.push(*ip);
                    }
                }
                for ip in dead {
                    connections.remove(&ip);
                    debug!("reaped stale connection {ip}");
                }
                continue;
            }
        };

        let peer_ip = peer.ip();
        debug_inbound_datagram(&datagram, from_world, peer, datagram.len());

        let is_login = is_login_request(&datagram);
        if is_login {
            info!("connect attempt from {peer}");
            if connections.remove(&peer_ip).is_some() {
                info!("resetting stale connection for {peer}");
            }
        }

        // Get (or spawn) the peer's connection task.
        if !connections.contains_key(&peer_ip) {
            if connections.len() >= MAX_CONNECTIONS {
                warn!(
                    "connection cap reached ({MAX_CONNECTIONS}); dropping datagram from {peer_ip}"
                );
                continue;
            }
            let handle = ConnectionHandle::spawn(peer, ctx());
            debug!("new connection for {peer}");
            connections.insert(peer_ip, handle);
        }

        // Forward the datagram to the peer's task. Non-blocking: if the
        // peer's queue is full or the task died in the meantime, the
        // datagram is logged and dropped for that peer only (UDP is
        // lossy; other peers are unaffected).
        let msg = ConnectionMsg::Datagram {
            datagram: datagram.clone(),
            peer,
            from_world,
        };
        let mut delivered = false;
        if let Some(handle) = connections.get_mut(&peer_ip) {
            match handle.tx.try_send(msg) {
                Ok(()) => delivered = true,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    warn!("connection task for {peer_ip} is overloaded; dropping datagram");
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    debug!("stale connection handle for {peer_ip}; respawning");
                    connections.remove(&peer_ip);
                }
            }
        }
        if !delivered && !connections.contains_key(&peer_ip) {
            let handle = ConnectionHandle::spawn(peer, ctx());
            debug!("respawned connection task for {peer_ip}");
            let tx = handle.tx.clone();
            connections.insert(peer_ip, handle);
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
        tokio::spawn(connection_task(peer, ctx, rx));
        Self { tx }
    }
}

/// A per-peer actor: owns the `Connection` state machine, its child tasks
/// (the idle-timeout timer) and replies to the socket directly.
async fn connection_task(
    peer: SocketAddr,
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
    );
    let mut idle = IdleTimer::spawn(ctx.idle_timeout);

    loop {
        tokio::select! {
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                let ConnectionMsg::Datagram { datagram, peer, from_world } = msg;

                // Any activity re-arms the idle timer (cancel + respawn the
                // child — the pattern for all future per-connection children).
                idle = idle.rearm();

                let replies = conn.handle_datagram(&datagram).await;
                let socket = if from_world { &ctx.world_socket } else { &ctx.login_socket };
                for out in replies {
                    if let Err(e) = socket.send_to(&out, peer).await {
                        warn!("send reply to {peer} failed: {e}");
                    }
                }
            }
            _ = &mut idle.child => {
                info!("connection {peer} idle > {:?}; shutting down", ctx.idle_timeout);
                break;
            }
        }
    }

    idle.cancel();
}

/// Host-local debug view of an inbound datagram.
///
/// Reads the packet flags and first fragment opcode straight from the raw
/// bytes (no `gromnie_server_core::protocol` helpers) and logs them.
/// Stale-login detection is left to the core's `is_login_request`.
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
