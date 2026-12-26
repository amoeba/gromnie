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

use futures_util::StreamExt;
use gromnie_server_core::Connection;
use gromnie_server_core::store::{MemoryStore, Store, StoreError};
use gromnie_server_core::world::{UPKEEP_INTERVAL, World};
use tokio::sync::OnceCell;
use worker::wasm_bindgen; // `durable_object` needs it in scope
use worker::wasm_bindgen_futures::spawn_local;
use worker::{
    Date, Delay, DurableObject, Env, Error, Request, Response, Result, State, WebSocket,
    WebSocketPair, WebsocketEvent, console_log, durable_object,
};

use crate::d1_store::D1Store;
use crate::relay;

pub(crate) const BINDING: &str = "WORLD_OBJECT";

/// There is one world, so there is one object.
pub(crate) const NAME: &str = "world";

fn now() -> f64 {
    Date::now().as_millis() as f64 / 1000.0
}

#[durable_object(fetch)]
pub struct WorldObject {
    env: Env,
    world: Arc<World>,
    /// A panic can't leave this half set, so it's fine to use after one.
    store: AssertUnwindSafe<OnceCell<Arc<dyn Store>>>,
}

impl DurableObject for WorldObject {
    fn new(_state: State, env: Env) -> Self {
        Self {
            env,
            world: Arc::new(World::new()),
            store: AssertUnwindSafe(OnceCell::new()),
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
        // This socket keeps the object in memory, and the world with it.
        spawn_local(async move {
            if let Err(err) = serve(&server, store, world).await {
                console_log!("gromnie-server: connection failed: {err}");
            }
            // It may already be closed.
            let _ = server.close::<&str>(None, None);
        });
        Response::from_websocket(client)
    }
}

/// D1 if it's configured. An error must not lead to the memory store, or
/// players would lose what they do until the object restarts.
async fn open_store(env: &Env) -> std::result::Result<Arc<dyn Store>, StoreError> {
    let Some(store) = D1Store::from_env(env) else {
        console_log!("gromnie-server: D1 bindings absent; using in-memory store");
        return Ok(Arc::new(MemoryStore::new()));
    };
    store.migrate().await?;
    console_log!("gromnie-server: using D1 store");
    Ok(Arc::new(store))
}

/// Run one client's connection until its socket closes.
async fn serve(socket: &WebSocket, store: Arc<dyn Store>, world: Arc<World>) -> Result<()> {
    let mut connection = Connection::new(now, |msg| console_log!("{}", msg), store.clone())
        .with_world(world.clone())
        // Cloudflare only gives most plans one UDP port, and a second one would
        // be a separate flow that can't share this connection.
        .without_world_port();
    let result = relay_datagrams(socket, &mut connection, &world, &*store).await;
    connection.close().await;
    result
}

async fn relay_datagrams(
    socket: &WebSocket,
    connection: &mut Connection,
    world: &World,
    store: &dyn Store,
) -> Result<()> {
    let mut events = socket.events()?;
    // Each connection does this for the whole world, so that no timer keeps the
    // object awake once everyone has left.
    let mut upkeep = pin!(Delay::from(UPKEEP_INTERVAL));
    loop {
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
