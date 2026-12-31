//! The Durable Object that players meet in: it runs every client's
//! `Connection`, and they share its `World`.
//!
//! A Durable Object can't own an inbound UDP socket, so each worker invocation
//! relays its client's datagrams over a WebSocket, one per binary message.
//! Unlike a call per datagram, that lets the server send first.
//!
//! The world is only in memory, but for what characters are and have, and what
//! lies on the ground. When the object restarts, the WebSockets
//! close, and the clients have to log in again.

use std::panic::AssertUnwindSafe;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use gromnie_server_core::Connection;
use gromnie_server_core::handshake::Handshake;
use gromnie_server_core::items::placements;
use gromnie_server_core::looks;
use gromnie_server_core::passwords::Passwords;
use gromnie_server_core::rooms;
use gromnie_server_core::store::{MemoryStore, Store, StoreError};
use gromnie_server_core::tickets::{Logins, TicketChecker};
use gromnie_server_core::world::{UPKEEP_INTERVAL, World};
use gromnie_server_core::{fixtures, monsters, npcs, portals};
use tokio::sync::OnceCell;
use worker::wasm_bindgen; // `durable_object` needs it in scope
use worker::wasm_bindgen_futures::spawn_local;
use worker::{
    Date, Delay, DurableObject, Env, Error, EventStream, Request, Response, Result, State,
    WebSocket, WebSocketPair, WebsocketEvent, console_log, durable_object,
};

use crate::d1_store::D1Store;
use crate::relay;

pub(crate) const BINDING: &str = "WORLD_OBJECT";

/// There is one world, so there is one object.
pub(crate) const NAME: &str = "world";

/// Who can make login tickets, and what they call this server. See `wrangler.toml`.
const TICKET_KEY: &str = "TICKET_KEY";
const TICKET_SERVER: &str = "TICKET_SERVER";
/// "off" to only take tickets.
const PASSWORDS: &str = "PASSWORDS";

/// How long a client can take to log in. Otherwise datagrams from someone else
/// could keep us waiting forever.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// How many logins are checked at once, and how often after that, in seconds.
/// Each takes about 40 ms, and everyone in the world has to wait. So without
/// this, someone who sends lots of them could stop it.
const LOGIN_CHECKS: (u32, f64) = (20, 0.1);

fn now() -> f64 {
    Date::now().as_millis() as f64 / 1000.0
}

#[durable_object(fetch)]
pub struct WorldObject {
    env: Env,
    world: Arc<World>,
    /// A panic can't leave this half set, so it's fine to use after one.
    store: AssertUnwindSafe<OnceCell<Arc<dyn Store>>>,
    /// After a panic, nobody can log in until the object restarts at worst.
    passwords: AssertUnwindSafe<Arc<Passwords>>,
    logins: Logins,
}

impl DurableObject for WorldObject {
    fn new(_state: State, env: Env) -> Self {
        let (burst, interval) = LOGIN_CHECKS;
        let passwords = Passwords::inline().with_pace(burst, interval, now);
        Self {
            logins: logins(&env),
            env,
            world: Arc::new(World::new()),
            store: AssertUnwindSafe(OnceCell::new()),
            passwords: AssertUnwindSafe(Arc::new(passwords)),
        }
    }

    /// Start a client's connection, and return the WebSocket that carries its
    /// datagrams.
    async fn fetch(&self, _req: Request) -> Result<Response> {
        let store = self
            .store
            .get_or_try_init(|| open_store(&self.env))
            .await
            .map_err(|err| Error::RustError(format!("D1 migrations failed: {err}")))?
            .clone();
        let WebSocketPair { client, server } = WebSocketPair::new()?;
        relay::accept(&server)?;
        let world = self.world.clone();
        let passwords = self.passwords.clone();
        let logins = self.logins.clone();
        // This socket keeps the object in memory, and the world with it.
        spawn_local(async move {
            if let Err(err) = serve(&server, store, world, passwords, logins).await {
                console_log!("gromnie-server: connection failed: {err}");
            }
            // It may already be closed.
            let _ = server.close::<&str>(None, None);
        });
        Response::from_websocket(client)
    }
}

fn read(env: &Env, name: &str) -> Option<String> {
    env.var(name).ok().map(|value| value.to_string())
}

/// If a variable is wrong, whatever it's about is off.
fn logins(env: &Env) -> Logins {
    let logins = Logins {
        passwords: read(env, PASSWORDS).is_none_or(|value| value == "on"),
        tickets: ticket_checker(env),
    };
    if !logins.passwords && logins.tickets.is_none() {
        console_log!("gromnie-server: passwords and login tickets are off, so nobody can log in");
    }
    logins
}

fn ticket_checker(env: &Env) -> Option<Arc<TicketChecker>> {
    let (server, key) = match (read(env, TICKET_SERVER), read(env, TICKET_KEY)) {
        (None, None) => return None,
        (server, key) => (server.unwrap_or_default(), key.unwrap_or_default()),
    };
    match TicketChecker::new(&server, key.split_whitespace()) {
        Ok(checker) => Some(Arc::new(checker)),
        Err(err) => {
            console_log!("gromnie-server: login tickets are off: {err}");
            None
        }
    }
}

/// D1 if it's configured. An error must not lead to the memory store, or
/// players would lose what they do until the object restarts.
async fn open_store(env: &Env) -> std::result::Result<Arc<dyn Store>, StoreError> {
    let Some(store) = D1Store::from_env(env) else {
        console_log!("gromnie-server: D1 bindings absent; using in-memory store");
        let store = MemoryStore::new()
            .with_npcs(npcs::temporary().to_vec())
            .with_monsters([monsters::all(), monsters::pets()].concat())
            .with_portals([&portals::temporary()[..], &portals::unplaced()].concat())
            .with_fixtures(fixtures::temporary())
            .with_placements(placements::temporary().to_vec());
        return Ok(Arc::new(store));
    };
    store.migrate().await?;
    console_log!("gromnie-server: using D1 store");
    let notices = [looks::notice(&store).await, rooms::notice(&store).await];
    for notice in notices.into_iter().flatten() {
        console_log!("gromnie-server: {notice}");
    }
    Ok(Arc::new(store))
}

/// Run one client's connection until its socket closes.
async fn serve(
    socket: &WebSocket,
    store: Arc<dyn Store>,
    world: Arc<World>,
    passwords: Arc<Passwords>,
    logins: Logins,
) -> Result<()> {
    let mut events = socket.events()?;
    let connect = {
        let store = store.clone();
        let world = world.clone();
        move || {
            Connection::new(now, |msg| console_log!("{}", msg), store.clone())
                .with_world(world.clone())
                .with_passwords(passwords.clone())
                // Cloudflare only gives most plans one UDP port, and a second
                // one would be a separate flow that can't share this
                // connection.
                .without_world_port()
                .with_logins(logins.clone())
        }
    };
    let connection = tokio::select! {
        connection = shake_hands(socket, &mut events, connect) => connection?,
        () = Delay::from(HANDSHAKE_TIMEOUT) => None,
    };
    let Some(mut connection) = connection else {
        return Ok(());
    };
    let result = relay_datagrams(socket, &mut events, &mut connection, &world, &*store).await;
    connection.close().await;
    result
}

/// Relay datagrams until it's clear which connection is the client's. Returns
/// nothing if the socket closes first.
async fn shake_hands(
    socket: &WebSocket,
    events: &mut EventStream<'_>,
    connect: impl Fn() -> Connection + 'static,
) -> Result<Option<Connection>> {
    let mut handshake = Handshake::new(connect);
    while let Some(event) = events.next().await {
        let WebsocketEvent::Message(message) = event? else {
            break;
        };
        let datagram = relay::datagram(&message)?;
        for answer in handshake.handle_datagram(&datagram).await {
            socket.send_with_bytes(answer)?;
        }
        if let Some(connection) = handshake.take_connection() {
            return Ok(Some(connection));
        }
    }
    Ok(None)
}

async fn relay_datagrams(
    socket: &WebSocket,
    events: &mut EventStream<'_>,
    connection: &mut Connection,
    world: &World,
    store: &dyn Store,
) -> Result<()> {
    // Each connection does this for the whole world, so that no timer keeps the
    // object awake once everyone has left.
    let mut upkeep = pin!(Delay::from(UPKEEP_INTERVAL));
    loop {
        let wakes_in = connection.wakes_in();
        let acknowledges_in = connection.acknowledges_in();
        let datagrams = tokio::select! {
            event = events.next() => match event {
                Some(Ok(WebsocketEvent::Message(message))) => {
                    let datagram = relay::datagram(&message)?;
                    connection.handle_datagram(&datagram).await
                }
                Some(Ok(WebsocketEvent::Close(_))) | None => return Ok(()),
                Some(Err(err)) => return Err(err),
            },
            pushes = connection.next_push() => pushes,
            () = Delay::from(wakes_in.unwrap_or_default()), if wakes_in.is_some() => {
                connection.wake().await
            }
            () = Delay::from(acknowledges_in.unwrap_or_default()), if acknowledges_in.is_some() => {
                connection.acknowledge()
            }
            () = &mut upkeep => {
                if world.keep_current(now())
                    && let Err(err) = world.clear_ground(store, now()).await
                {
                    console_log!("gromnie-server: couldn't clear the ground: {err}");
                }
                upkeep.set(Delay::from(UPKEEP_INTERVAL));
                Vec::new()
            }
        };
        for datagram in datagrams {
            socket.send_with_bytes(datagram)?;
        }
        if connection.is_over() {
            return Ok(());
        }
    }
}
