//! Host-side architecture: actor-per-connection with a supervisor. A
//! supervisor owns both UDP sockets and per-peer connection tasks (spawned
//! per peer); connection tasks reply directly on the shared sockets. Each
//! connection task spawns an idle-timeout child ([`IdleTimer`]) that is
//! re-armed on every inbound datagram — the seam for future per-connection
//! children (write-behind, cache refresh, …).

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use gromnie_server_core::Connection;
use gromnie_server_core::passwords::Passwords;
use gromnie_server_core::protocol::{
    MAX_C2S_PACKET_SIZE, Secret, parse_connect_response, parse_login_request,
};
use gromnie_server_core::sheets::Sheets;
use gromnie_server_core::store::Store;
use gromnie_server_core::tickets::Logins;
use gromnie_server_core::world::{UPKEEP_INTERVAL, World};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

const MAX_CONNECTIONS: usize = 10_000;
/// How many logins can wait for the client to show that it's really at the
/// address that they came from. The oldest makes room for a new one, so that
/// someone who makes up lots of them can't keep players out.
const MAX_HALF_OPEN: usize = 1_000;
/// The same for one IP address, whose oldest makes room then.
const MAX_HALF_OPEN_PER_IP: usize = 64;
const REAPER_INTERVAL: Duration = Duration::from_secs(5);
/// How often to see if a client that seemed to say goodbye is really gone.
const LEAVING_INTERVAL: Duration = Duration::from_secs(1);

pub struct ServerArgs {
    pub host: String,
    pub port: u16,
    pub store: Arc<dyn Store>,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    pub idle_timeout: Duration,
    pub passwords: Arc<Passwords>,
    pub logins: Logins,
    /// Gets the sheets of linked characters, if anyone wants them.
    pub sheets: Option<Sheets>,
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

/// A login that anyone could have sent so far. There can be more than one from
/// an address, as someone else's must not get in the way of the player's.
struct HalfOpen {
    handle: ConnectionHandle,
    account: String,
    /// `None` if it came without one
    secret: Option<Secret>,
}

/// The oldest one makes room, so only that many later logins can push a player's
/// out. Those with a wrong password count too, as made-up accounts would do the
/// same.
fn add_half_open(half_open: &mut VecDeque<HalfOpen>, login: HalfOpen) {
    half_open.retain(|half_open| !half_open.handle.tx.is_closed());
    let ip = login.handle.peer.ip();
    let mut same_ip = (0..half_open.len()).filter(|&i| half_open[i].handle.peer.ip() == ip);
    let oldest = same_ip.next();
    if 1 + same_ip.count() >= MAX_HALF_OPEN_PER_IP {
        oldest.map(|oldest| half_open.remove(oldest));
    } else if half_open.len() >= MAX_HALF_OPEN {
        half_open.pop_front();
    }
    half_open.push_back(login);
}

#[derive(Clone)]
struct ConnectionCtx {
    login_socket: Arc<UdpSocket>,
    world_socket: Arc<UdpSocket>,
    store: Arc<dyn Store>,
    now: Arc<dyn Fn() -> f64 + Send + Sync>,
    log_fn: Arc<dyn Fn(&str) + Send + Sync>,
    idle_timeout: Duration,
    world: Arc<World>,
    passwords: Arc<Passwords>,
    logins: Logins,
    sheets: Option<Sheets>,
}

impl ConnectionCtx {
    async fn send(&self, datagrams: Vec<Vec<u8>>, (peer, from_world): (SocketAddr, bool)) {
        let socket = if from_world {
            &self.world_socket
        } else {
            &self.login_socket
        };
        for datagram in datagrams {
            if let Err(e) = socket.send_to(&datagram, peer).await {
                warn!("send to {peer} failed: {e}");
            }
        }
    }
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

/// Hash passwords on threads of their own. They leave at least half of the
/// processor to everything else, and use less than 80 MiB.
pub fn hash_in_background() -> Passwords {
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    Passwords::new((processors / 2).clamp(1, 4), |job| {
        tokio::task::spawn_blocking(job);
    })
}

pub async fn run(args: ServerArgs) -> std::io::Result<()> {
    let ServerArgs {
        host,
        port,
        store,
        now,
        log_fn,
        idle_timeout,
        passwords,
        logins,
        sheets,
    } = args;

    let bind = format!("{host}:{port}");
    let world_bind = format!("{host}:{}", port + 1);

    let login_socket = Arc::new(UdpSocket::bind(&bind).await?);
    let world_socket = Arc::new(UdpSocket::bind(&world_bind).await?);

    info!("listening on {bind} (UDP login)");
    info!("listening on {world_bind} (UDP world)");

    let world = Arc::new(World::new());
    let ctx = || ConnectionCtx {
        login_socket: login_socket.clone(),
        world_socket: world_socket.clone(),
        store: store.clone(),
        now: now.clone(),
        log_fn: log_fn.clone(),
        idle_timeout,
        world: world.clone(),
        passwords: passwords.clone(),
        logins: logins.clone(),
        sheets: sheets.clone(),
    };

    // A host can have more than one UDP client connected at once (for example,
    // the launcher probes the login server while the game client is logging
    // in). Key sessions by the complete endpoint so that one source port does
    // not replace another session from the same IP address. A client that uses
    // a socket for each of our ports has an entry for each.
    let mut connections: HashMap<SocketAddr, ConnectionHandle> = HashMap::new();
    let mut half_open: VecDeque<HalfOpen> = VecDeque::new();
    let mut login_buf = vec![0u8; 65535];
    let mut world_buf = vec![0u8; 65535];
    let mut reaper = tokio::time::interval(REAPER_INTERVAL);
    reaper.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut world_upkeep = std::pin::pin!(keep_world_current(&world, &*store, &*now));

    loop {
        let received = tokio::select! {
            res = login_socket.recv_from(&mut login_buf) => {
                res.map(|(len, peer)| (peer, false, login_buf[..len].to_vec()))
            }
            res = world_socket.recv_from(&mut world_buf) => {
                res.map(|(len, peer)| (peer, true, world_buf[..len].to_vec()))
            }
            _ = reaper.tick() => {
                half_open.retain(|half_open| !half_open.handle.tx.is_closed());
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
            never = &mut world_upkeep => match never {},
        };
        let (peer, from_world, datagram) = match received {
            Ok(received) => received,
            Err(err) if is_about_a_client(&err) => continue,
            Err(err) => return Err(err),
        };

        debug_inbound_datagram(&datagram, from_world, peer, datagram.len());

        if datagram.len() > MAX_C2S_PACKET_SIZE {
            debug!("dropping datagram from {peer}, as it's too long");
            continue;
        }

        // The ConnectResponse is the first packet a client sends to the world
        // port. Like ACE, find its connection by cookie and IP address, as its
        // port can differ from the one that logged in.
        if let Some(cookie) = parse_connect_response(&datagram)
            && let Some(handle) = half_open
                .iter()
                .map(|half_open| &half_open.handle)
                .chain(connections.values())
                .find(|handle| handle.cookie == cookie && handle.peer.ip() == peer.ip())
                .cloned()
        {
            if !connections.contains_key(&handle.peer) && connections.len() >= MAX_CONNECTIONS {
                warn!("connection cap reached ({MAX_CONNECTIONS}); dropping datagram from {peer}");
                continue;
            }
            half_open.retain(|other| other.handle.peer != handle.peer);
            // Keep one address besides the login one, so that a client can't
            // fill the map. It's fine for these to go over the cap.
            connections
                .retain(|addr, other| *addr == other.peer || !other.tx.same_channel(&handle.tx));
            connections.insert(handle.peer, handle.clone());
            connections.insert(peer, handle);
        }

        let connected = connections.get(&peer).filter(|c| !c.tx.is_closed());
        let handle = if let Some(handle) = connected {
            // A login is up to this connection too. It must not end it, since
            // anyone can send one.
            handle
        } else if let Some(login) = parse_login_request(&datagram) {
            let known = half_open.iter().position(|half_open| {
                half_open.handle.peer == peer
                    && half_open.account == login.account
                    && half_open.secret == login.secret
                    && !half_open.handle.tx.is_closed()
            });
            let index = known.unwrap_or_else(|| {
                info!("connect attempt from {peer}");
                let login = HalfOpen {
                    handle: ConnectionHandle::spawn(peer, ctx()),
                    account: login.account,
                    secret: login.secret,
                };
                add_half_open(&mut half_open, login);
                half_open.len() - 1
            });
            &half_open[index].handle
        } else {
            // It would only be dropped, and doesn't have to make us hold a
            // connection for whoever sends it.
            debug!("dropping datagram from {peer}, who isn't connected");
            continue;
        };

        // Non-blocking forward: a full queue or dead task drops the datagram
        // for that peer only (UDP is lossy; other peers are unaffected).
        let msg = ConnectionMsg::Datagram {
            datagram,
            peer,
            from_world,
        };
        if let Err(mpsc::error::TrySendError::Full(_)) = handle.tx.try_send(msg) {
            warn!("connection task for {peer} is overloaded; dropping datagram");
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
    .with_cookie(cookie)
    .with_world(ctx.world.clone())
    .with_passwords(ctx.passwords.clone())
    .with_logins(ctx.logins.clone())
    .with_sheets(ctx.sheets.clone());
    let mut idle = IdleTimer::spawn(ctx.idle_timeout);
    // Where the last datagram that's surely from the client came from, and which
    // port it was for.
    let mut client = (peer, false);
    let mut leaving = tokio::time::interval(LEAVING_INTERVAL);
    leaving.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    while !conn.is_over() {
        let wakes_in = conn.wakes_in();
        let acknowledges_in = conn.acknowledges_in();
        tokio::select! {
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                let ConnectionMsg::Datagram { datagram, peer, from_world } = msg;
                let replies = conn.handle_datagram(&datagram).await;
                if conn.trusts_sender() {
                    client = (peer, from_world);
                    // Handling the datagram can outlast the timeout, and that
                    // time isn't the client's.
                    idle = idle.rearm();
                }
                ctx.send(replies, client).await;
            }
            // This says nothing about the client, so it doesn't count as
            // activity.
            pushes = conn.next_push() => {
                ctx.send(pushes, client).await;
            }
            () = tokio::time::sleep(wakes_in.unwrap_or_default()), if wakes_in.is_some() => {
                let pushes = conn.wake().await;
                ctx.send(pushes, client).await;
            }
            () = tokio::time::sleep(acknowledges_in.unwrap_or_default()), if acknowledges_in.is_some() => {
                let datagrams = conn.acknowledge();
                ctx.send(datagrams, client).await;
            }
            // To see if it has left by now
            _ = leaving.tick(), if conn.is_leaving() => {}
            _ = &mut idle.child => {
                info!("connection {peer} idle > {:?}; shutting down", ctx.idle_timeout);
                break;
            }
        }
    }

    idle.cancel();
    conn.close().await;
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

/// Do what's due in the world, even if no client sends anything.
async fn keep_world_current(
    world: &World,
    store: &dyn Store,
    now: &(dyn Fn() -> f64 + Send + Sync),
) -> Infallible {
    let mut interval = tokio::time::interval(UPKEEP_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        world.expire(now());
        if let Err(err) = world.clear_ground(store, now()).await {
            warn!("couldn't remove old items from the ground: {err}");
        }
    }
}

/// Whether an error from the socket only means that a client which the server
/// wrote to is gone, as Windows reports it. That must not end the server for
/// everyone else.
fn is_about_a_client(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::ConnectionReset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_errors_about_the_socket_end_the_server() {
        assert!(is_about_a_client(&ErrorKind::ConnectionReset.into()));
        for kind in [ErrorKind::NotConnected, ErrorKind::PermissionDenied] {
            assert!(!is_about_a_client(&kind.into()));
        }
    }

    /// They would have to come from many addresses.
    #[test]
    fn many_logins_from_one_address_only_replace_each_other() {
        let (tx, _receiver) = mpsc::channel(1);
        let mut half_open = VecDeque::new();
        let mut log_in = |ip: [u8; 4], port| {
            let handle = ConnectionHandle {
                tx: tx.clone(),
                peer: (ip, port).into(),
                cookie: 0,
            };
            let (account, secret) = Default::default();
            add_half_open(
                &mut half_open,
                HalfOpen {
                    handle,
                    account,
                    secret,
                },
            );
            half_open.iter().any(|h| h.handle.peer.port() == 1)
        };
        log_in([10, 0, 0, 1], 1);
        for port in 2..5_000 {
            assert!(log_in([10, 0, 0, 2], port), "{port}");
        }
        // The next one from the same address as the first replaces it once there
        // are too many.
        for port in 2..=MAX_HALF_OPEN_PER_IP as u16 {
            assert!(log_in([10, 0, 0, 1], port), "{port}");
        }
        assert!(!log_in([10, 0, 0, 1], u16::MAX));

        // In total, there's still a limit.
        log_in([10, 0, 0, 1], 1);
        let others = (0..=u8::MAX).flat_map(|a| (0..4).map(move |b| [10, 1, a, b]));
        assert!(!others.map(|ip| log_in(ip, 2)).last().unwrap());
        assert_eq!(half_open.len(), MAX_HALF_OPEN);
    }

    #[test]
    fn logins_that_ended_make_room_before_the_others() {
        let login = |tx: &mpsc::Sender<ConnectionMsg>, port| HalfOpen {
            handle: ConnectionHandle {
                tx: tx.clone(),
                peer: ([10, 0, 0, 1], port).into(),
                cookie: 0,
            },
            account: String::new(),
            secret: None,
        };
        let (open, _receiver) = mpsc::channel(1);
        let closed = mpsc::channel(1).0;
        let mut half_open = VecDeque::new();
        for port in 1..MAX_HALF_OPEN_PER_IP as u16 {
            add_half_open(&mut half_open, login(&open, port));
        }
        add_half_open(&mut half_open, login(&closed, 1_000));
        add_half_open(&mut half_open, login(&open, 1_001));
        assert_eq!(half_open[0].handle.peer.port(), 1);
        assert_eq!(half_open.len(), MAX_HALF_OPEN_PER_IP);
    }

    use asheron_rs::enums::PacketHeaderFlags;
    use asheron_rs::writers::{write_i32, write_string, write_string32l, write_u32};
    use gromnie_server_core::appearance::CharacterSetup;
    use gromnie_server_core::client_packets::PacketSealer;
    use gromnie_server_core::experience::CharacterStats;
    use gromnie_server_core::protocol::{
        build_c2s_fragment_packet, build_c2s_packet, parse_fragment,
    };
    use std::sync::atomic::{AtomicU64, Ordering};

    use gromnie_server_core::items::{GiveItem, Stack};
    use gromnie_server_core::npcs::{self, NpcRecord};
    use gromnie_server_core::recipes;
    use gromnie_server_core::store::{AddCharacter, MemoryStore, Played};

    fn login_request(account: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut payload);
        write_string(&mut cursor, "1802").unwrap();
        write_u32(&mut cursor, 0).unwrap();
        write_u32(&mut cursor, 2).unwrap(); // AdminAccountOverride
        write_u32(&mut cursor, 0).unwrap();
        write_i32(&mut cursor, 0).unwrap();
        write_string(&mut cursor, account).unwrap();
        write_string(&mut cursor, "").unwrap();
        write_string32l(&mut cursor, "pw", false).unwrap();
        let size = payload.len() as u16;
        let flags = PacketHeaderFlags::LOGIN_REQUEST;
        let packet = build_c2s_packet(0, flags, 0, 0, size, 0, &payload);
        PacketSealer::default().seal(&packet)
    }

    async fn test_ctx(idle_timeout: Duration) -> ConnectionCtx {
        let socket = || async { Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()) };
        ConnectionCtx {
            login_socket: socket().await,
            world_socket: socket().await,
            store: Arc::new(MemoryStore::new()),
            now: Arc::new(|| 0.0),
            log_fn: Arc::new(|_| {}),
            idle_timeout,
            world: Arc::new(World::new()),
            passwords: Arc::new(hash_in_background()),
            logins: Logins::default(),
            sheets: None,
        }
    }

    /// A client that's in the world.
    struct Client {
        handle: ConnectionHandle,
        /// What it uses for the world port.
        socket: UdpSocket,
        world_port: SocketAddr,
        id: u32,
        sealer: std::sync::Mutex<PacketSealer>,
    }

    impl Client {
        async fn enter(ctx: &ConnectionCtx, account: &str) -> Self {
            let login_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let peer = login_socket.local_addr().unwrap();
            let handle = ConnectionHandle::spawn(peer, ctx.clone());
            let login = ConnectionMsg::Datagram {
                datagram: login_request(account),
                peer,
                from_world: false,
            };
            assert!(handle.tx.send(login).await.is_ok());
            let mut sealer = PacketSealer::default();
            let mut connect_request = [0; 1024];
            let len = login_socket.recv(&mut connect_request).await.unwrap();
            sealer.receive(&connect_request[..len]);
            let cookie = handle.cookie.to_le_bytes();
            let mut client = Self {
                handle,
                socket: UdpSocket::bind("127.0.0.1:0").await.unwrap(),
                world_port: ctx.world_socket.local_addr().unwrap(),
                id: 0,
                sealer: sealer.into(),
            };
            let flags = PacketHeaderFlags::CONNECT_RESPONSE;
            client
                .send(build_c2s_packet(0, flags, 0, 0, 8, 0, &cookie))
                .await;
            client.message(0xF7E6, &[]).await; // DDD_InterrogationResponse
            client.message(0xF7C8, &[]).await; // Login_SendEnterWorldRequest
            client.receive(0xF7DF).await; // Login_EnterGameServerReady
            let setup = CharacterSetup::default();
            let added = ctx.store.add_character(account, account, setup, 0.0).await;
            let Ok(AddCharacter::Added(id)) = added else {
                panic!("adding a character: {added:?}");
            };
            client.id = id;
            // Others can invite it to a fellowship.
            let stats = CharacterStats {
                accepts_invitations: true,
                ..CharacterStats::new()
            };
            ctx.store.save_stats(id, &stats).await.unwrap();
            let mut enter = client.id.to_le_bytes().to_vec();
            enter.extend_from_slice(&[0; 4]); // No account name
            client.message(0xF657, &enter).await; // Login_SendEnterWorld
            client.receive(0xF746).await; // Login_CreatePlayer
            client
        }

        async fn send(&self, datagram: Vec<u8>) {
            let datagram = self.sealer.lock().unwrap().seal(&datagram);
            let sent = self.handle.tx.send(ConnectionMsg::Datagram {
                datagram,
                peer: self.socket.local_addr().unwrap(),
                from_world: true,
            });
            assert!(sent.await.is_ok());
        }

        async fn message(&self, opcode: u32, payload: &[u8]) {
            self.send(build_c2s_fragment_packet(2, 1, 0, 1, opcode, payload))
                .await;
        }

        async fn action(&self, opcode: u32, data: &[u8]) {
            let payload = [&[0; 4], &opcode.to_le_bytes()[..], data].concat();
            self.message(0xF7B1, &payload).await;
        }

        /// Wait for a message or game event, and return what follows its
        /// opcode. It has to come from the world port.
        async fn receive(&self, wanted: u32) -> Vec<u8> {
            let receive = async {
                let mut buf = [0; 1024];
                loop {
                    let (len, from) = self.socket.recv_from(&mut buf).await.unwrap();
                    assert_eq!(from, self.world_port);
                    let Some((_, opcode, payload)) = parse_fragment(&buf[..len]) else {
                        continue;
                    };
                    if opcode == wanted {
                        return payload;
                    }
                    if opcode == 0xF7B0 && payload[8..12] == wanted.to_le_bytes() {
                        return payload[12..].to_vec();
                    }
                }
            };
            tokio::time::timeout(Duration::from_secs(10), receive)
                .await
                .unwrap_or_else(|_| panic!("didn't receive 0x{wanted:04x}"))
        }

        /// Invite `other` and have it accept.
        async fn recruit(&self, other: &Client) {
            self.action(0xA5, &other.id.to_le_bytes()).await;
            let mut answer = other.receive(0x274).await; // Its type and context
            answer.truncate(8);
            answer.extend_from_slice(&1u32.to_le_bytes());
            other.action(0x275, &answer).await;
            other.receive(0x2BE).await;
        }
    }

    const CREATE_FELLOWSHIP: &[u8] = b"\x02\0Us\x01\0\0\0";

    #[tokio::test]
    async fn pushes_reach_a_client_without_keeping_it_connected() {
        let ctx = test_ctx(Duration::from_secs(1)).await;
        let leader = Client::enter(&ctx, "leader").await;
        let friend = Client::enter(&ctx, "friend").await;
        leader.action(0xA2, CREATE_FELLOWSHIP).await;
        leader.recruit(&friend).await;

        // Keep telling the friend something for longer than the timeout.
        for i in 0..15u32 {
            leader.action(0x291, &((i + 1) % 2).to_le_bytes()).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        friend.receive(0x28B).await;
        assert!(friend.handle.tx.is_closed(), "pushes kept it connected");
        assert!(!leader.handle.tx.is_closed());
        ctx.world.expire(5.0); // The friend has logged off by then.
        assert_eq!(leader.receive(0xA3).await, friend.id.to_le_bytes());
    }

    /// Anyone can send a datagram that seems to come from a player.
    #[tokio::test]
    async fn others_cannot_keep_a_client_connected_or_take_its_replies() {
        let ctx = test_ctx(Duration::from_secs(1)).await;
        let leader = Client::enter(&ctx, "leader").await;
        let friend = Client::enter(&ctx, "friend").await;
        leader.action(0xA2, CREATE_FELLOWSHIP).await;
        leader.recruit(&friend).await;

        let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        for i in 0..15u32 {
            let forged = friend.handle.tx.try_send(ConnectionMsg::Datagram {
                datagram: build_c2s_fragment_packet(3, 1, 0, 1, 0xF7C8, &[]),
                peer: other.local_addr().unwrap(),
                from_world: true,
            });
            // Its queue closes once it's gone.
            assert!(forged.is_ok() || i > 5);
            leader.action(0x291, &((i + 1) % 2).to_le_bytes()).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        friend.receive(0x28B).await; // Fellows still hear about each other
        assert!(friend.handle.tx.is_closed(), "forgeries kept it connected");
        assert!(other.try_recv(&mut [0; 1024]).is_err());
    }

    #[tokio::test]
    async fn a_connection_that_is_reset_leaves_the_world() {
        let ctx = test_ctx(Duration::from_secs(60)).await;
        let leader = Client::enter(&ctx, "leader").await;
        let friend = Client::enter(&ctx, "friend").await;
        leader.action(0xA2, CREATE_FELLOWSHIP).await;
        leader.recruit(&friend).await;

        let Client { handle, id, .. } = friend;
        drop(handle);
        let motion = leader.receive(0xF74C).await; // The friend logs off
        assert_eq!(motion[..4], id.to_le_bytes());
        ctx.world.expire(5.0);
        assert_eq!(leader.receive(0xA3).await, id.to_le_bytes());
    }

    #[tokio::test]
    async fn held_back_movement_is_told_soon() {
        let started = std::time::Instant::now();
        let ctx = ConnectionCtx {
            now: Arc::new(move || started.elapsed().as_secs_f64()),
            ..test_ctx(Duration::from_secs(60)).await
        };
        let mover = Client::enter(&ctx, "mover").await;
        let watcher = Client::enter(&ctx, "watcher").await;
        // More than others are told about at once
        for _ in 0..100 {
            mover.action(0x28D, &[]).await; // Recall to the marketplace, which takes no time
        }
        let latest = async {
            loop {
                let update = watcher.receive(0xF748).await; // MovementPositionEvent
                let teleports = u16::from_le_bytes([update[44], update[45]]);
                if update[..4] == mover.id.to_le_bytes() && teleports == 100 {
                    break;
                }
            }
        };
        tokio::select! {
            () = latest => {}
            never = keep_world_current(&ctx.world, &*ctx.store, &*ctx.now) => match never {},
            () = tokio::time::sleep(Duration::from_secs(3)) => panic!("not told"),
        }
    }

    /// The client doesn't send anything while it waits.
    #[tokio::test]
    async fn an_npc_goes_on_talking_after_a_pause() {
        let [greeter, flinrala, ..] = npcs::temporary();
        let near = NpcRecord {
            cell: greeter.cell,
            x: greeter.x,
            y: greeter.y,
            ..flinrala
        };
        let store = Arc::new(MemoryStore::new().with_npcs(vec![near.clone()]));
        let started = std::time::Instant::now();
        let ctx = ConnectionCtx {
            store: store.clone(),
            now: Arc::new(move || started.elapsed().as_secs_f64()),
            ..test_ctx(Duration::from_secs(60)).await
        };
        let client = Client::enter(&ctx, "ari").await;
        let given = near.emotes.iter().filter(|emote| emote.item != 0);
        // First, she turns to the player.
        let emotes: Vec<_> = given.skip(1).take(3).collect();
        let wanted = emotes[0].item;
        let axe = store.item_definitions(&[wanted]).await.unwrap().remove(0);
        let given = store.give_item("ari", Stack::new(axe, 1).unwrap());
        let GiveItem::Given(axe) = given.unwrap() else {
            panic!("couldn't give it");
        };
        let request = [near.id, axe, 1].map(u32::to_le_bytes).concat();
        client.action(0xCD, &request).await; // Inventory_GiveObjectRequest
        for line in emotes {
            let said = client.receive(0x2BD).await; // Communication_HearDirectSpeech
            let text = line.text.as_bytes();
            assert!(said.windows(text.len()).any(|part| part == text));
        }
        client.receive(0x2CF).await; // Qualities_PrivateUpdateInt64
    }

    #[tokio::test]
    async fn crafting_takes_a_second_whatever_else_the_client_sends() {
        let started = std::time::Instant::now();
        // This character can't cook, and nothing should fail by chance.
        let [mut dough, ..] = recipes::temporary();
        dough.skill = 0;
        let store = Arc::new(MemoryStore::new().with_recipes(vec![dough]));
        let ctx = ConnectionCtx {
            store: store.clone(),
            now: Arc::new(move || started.elapsed().as_secs_f64()),
            ..test_ctx(Duration::from_secs(60)).await
        };
        let cook = Client::enter(&ctx, "cook").await;
        let mut items = Vec::new();
        for class in [4761, 4746] {
            // Flour and water
            let definition = store.item_definitions(&[class]).await.unwrap().remove(0);
            let one = Stack::new(definition, 1).unwrap();
            let GiveItem::Given(id) = store.give_item("cook", one).unwrap() else {
                panic!("couldn't give {class}");
            };
            items.extend(id.to_le_bytes());
        }
        let started = std::time::Instant::now();
        cook.action(0x35, &items).await; // InventoryUseWithTargetEvent
        for _ in 0..8 {
            cook.action(0x1E9, &1u32.to_le_bytes()).await; // CharacterRequestPing
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        cook.receive(0xF7E0).await; // CommunicationTextboxString
        let taken = started.elapsed();
        assert!(taken >= Duration::from_secs(1), "{taken:?}");
    }

    #[tokio::test]
    async fn dropped_items_disappear_after_ten_minutes() {
        let store = Arc::new(MemoryStore::new());
        let seconds = Arc::new(AtomicU64::new(1000));
        let clock = seconds.clone();
        let ctx = ConnectionCtx {
            store: store.clone(),
            now: Arc::new(move || clock.load(Ordering::Relaxed) as f64),
            ..test_ctx(Duration::from_secs(60)).await
        };
        let client = Client::enter(&ctx, "dropper").await;
        // Cheaper ones disappear sooner.
        let mut pyreals = store.item_definitions(&[273]).await.unwrap();
        let pyreals = Stack::new(pyreals.remove(0), 500).unwrap();
        let GiveItem::Given(pyreals) = store.give_item("dropper", pyreals).unwrap() else {
            panic!("not given");
        };
        client.action(0x1B, &pyreals.to_le_bytes()).await; // Drop it
        assert_eq!(client.receive(0x19A).await, pyreals.to_le_bytes());
        assert_eq!(store.ground_items().await.unwrap().len(), 1);

        seconds.fetch_add(600, Ordering::Relaxed);
        let deleted = tokio::select! {
            deleted = client.receive(0xF747) => deleted,
            never = keep_world_current(&ctx.world, &*ctx.store, &*ctx.now) => match never {},
        };
        assert_eq!(deleted[..4], pyreals.to_le_bytes());
        assert_eq!(store.ground_items().await.unwrap(), []);
    }

    #[tokio::test]
    async fn a_client_that_goes_silent_keeps_its_time_played() {
        let ctx = ConnectionCtx {
            now: Arc::new(|| {
                let since_1970 = std::time::UNIX_EPOCH.elapsed();
                since_1970.unwrap().as_secs_f64()
            }),
            ..test_ctx(Duration::from_millis(1500)).await
        };
        let client = Client::enter(&ctx, "silent").await;
        tokio::time::timeout(Duration::from_secs(10), client.handle.tx.closed())
            .await
            .expect("the client should be dropped once it's idle");
        let played = ctx
            .store
            .save_played(client.id, Played::default())
            .await
            .unwrap()
            .seconds;
        assert!((1..10).contains(&played), "{played}");
    }

    /// Or it could take up room for as long as the client keeps trying.
    #[tokio::test]
    async fn repeating_a_wrong_password_does_not_keep_a_client_connected() {
        let ctx = test_ctx(Duration::from_secs(1)).await;
        let hash = ctx.passwords.hash("other").await.unwrap();
        let created = ctx.store.create_account("bob", &hash, 0.0).await;
        assert!(created.unwrap());
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer = socket.local_addr().unwrap();
        let handle = ConnectionHandle::spawn(peer, ctx);
        for i in 0..15 {
            let sent = handle.tx.try_send(ConnectionMsg::Datagram {
                datagram: login_request("bob"),
                peer,
                from_world: false,
            });
            assert!(sent.is_ok() || i > 5);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(handle.tx.is_closed(), "logins kept it connected");
    }

    /// Otherwise nobody else could do anything while someone logs in.
    #[tokio::test]
    async fn hashing_a_password_does_not_keep_the_thread() {
        let passwords = hash_in_background();
        let hash = std::pin::pin!(passwords.hash("pw"));
        tokio::select! {
            biased;
            _ = hash => panic!("this thread did it"),
            () = std::future::ready(()) => {}
        }
        assert!(passwords.hash("pw").await.is_ok());
    }

    /// Creating an account can take longer than the idle timeout on a slow disk.
    #[tokio::test(flavor = "multi_thread")]
    async fn time_spent_on_a_datagram_does_not_count_as_idle() {
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer = client.local_addr().unwrap();
        let handle = ConnectionHandle::spawn(
            peer,
            ConnectionCtx {
                now: Arc::new(|| {
                    std::thread::sleep(Duration::from_millis(600));
                    0.0
                }),
                ..test_ctx(Duration::from_millis(500)).await
            },
        );

        let datagram = login_request("slow");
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
