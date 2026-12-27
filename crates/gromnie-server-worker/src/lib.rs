//! gromnie-server: a minimal AC game server on Cloudflare Workers inbound UDP.
//!
//! Boundary: `gromnie-server-core` owns all wire-protocol and game logic
//! (shared with the native local binary). This crate is thin host glue only;
//! no protocol logic belongs here.
//!
//! The runtime invokes the worker once per client. Each invocation only relays
//! datagrams between its UDP socket (`udp.rs`) and the one Durable Object that
//! runs all connections (`world_object.rs`), so that players can meet.
//!
//! Storage: when the `AUTH`, `SHARD` and `WORLD` D1 bindings are configured
//! in `wrangler.toml`, accounts/characters/world info persist in D1 (same
//! three databases as the local SQLite adapter). Without the bindings they are
//! only in memory — fine for local dev, not durable.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod d1_store;
mod relay;
mod schema;
mod udp;
mod world_object;

use futures_util::StreamExt;
use worker::{Context, Env, Error, Method, Request, Result, WebSocket, WebsocketEvent, event};

use self::udp::UdpSocket;

/// Relay a client's datagrams until either side is done. That ends the client's
/// session, as the object drops its connection.
#[event(connect(udp))]
async fn connect(mut client: UdpSocket, env: Env, _ctx: Context) -> Result<()> {
    let server = open_connection(&env).await?;
    let mut events = server.events()?;
    relay::accept(&server)?;
    loop {
        tokio::select! {
            datagram = client.recv() => match datagram? {
                Some(datagram) => server.send_with_bytes(datagram)?,
                None => break,
            },
            event = events.next() => match event {
                Some(Ok(WebsocketEvent::Message(message))) => {
                    client.send(relay::datagram(&message)?).await?;
                }
                Some(Ok(WebsocketEvent::Close(_))) | None => break,
                Some(Err(err)) => return Err(err),
            },
        }
    }
    // It may already be closed.
    let _ = server.close::<&str>(None, None);
    Ok(())
}

/// Start a connection in the Durable Object that has the world.
async fn open_connection(env: &Env) -> Result<WebSocket> {
    let world = env
        .durable_object(world_object::BINDING)?
        .get_by_name(world_object::NAME)?;
    // Only the path matters to an object, but it has to be a whole URL.
    let mut request = Request::new("https://world/connect", Method::Get)?;
    request.headers_mut()?.set("Upgrade", "websocket")?;
    let response = world.fetch_with_request(request).await?;
    response
        .websocket()
        .ok_or_else(|| Error::RustError("the world refused the connection".into()))
}

/// Lightweight health endpoint so the storage backend used by this worker is
/// observable (useful for smoke tests and monitoring). The worker is
/// UDP-only for game traffic; this handler only serves HTTP.
#[event(fetch)]
async fn fetch(_req: worker::Request, env: Env, _ctx: Context) -> Result<worker::Response> {
    let body = match d1_store::D1Store::from_env(&env) {
        Some(store) => match store.migrate().await {
            Ok(()) => r#"{"service":"gromnie-server","storage":"d1","migrated":true}"#.to_string(),
            Err(err) => format!(
                "{{\"service\":\"gromnie-server\",\"storage\":\"d1\",\"migrated\":false,\"error\":\"{}\"}}",
                err
            ),
        },
        None => r#"{"service":"gromnie-server","storage":"memory","migrated":false}"#.to_string(),
    };
    let mut response = worker::Response::ok(body)?;
    let headers = response.headers_mut();
    headers.set("Content-Type", "application/json")?;
    Ok(response)
}
