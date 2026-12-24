//! gromnie-server: a minimal AC game server on Cloudflare Workers inbound UDP.
//!
//! Boundary: `gromnie-server-core` owns all wire-protocol and game logic
//! (shared with the native local binary). This file is thin host glue only —
//! it adapts the worker runtime's UDP socket events (via `udp.rs`) + `Env`/`Context`
//! to the core `Connection`; no protocol logic belongs here.
//!
//! Storage: when the `AUTH`, `SHARD` and `WORLD` D1 bindings are configured
//! in `wrangler.toml`, accounts/characters/world info persist in D1 (same
//! three databases as the local SQLite adapter). Without the bindings (or on
//! migration failure) the worker falls back to in-memory storage — fine for
//! local dev, not durable.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod d1_store;
mod udp;

use std::sync::Arc;

use gromnie_server_core::Connection;
use gromnie_server_core::store::{MemoryStore, Store};
use worker::{Context, Date, Env, Result, event};

use self::udp::UdpSocket;

#[event(connect(udp))]
async fn connect(mut socket: UdpSocket, env: Env, _ctx: Context) -> Result<()> {
    let store: Arc<dyn Store> = match d1_store::D1Store::from_env(&env) {
        Some(s) => match s.migrate().await {
            Ok(()) => {
                worker::console_log!("gromnie-server: using D1 store");
                Arc::new(s)
            }
            Err(err) => {
                worker::console_log!(
                    "gromnie-server: D1 migrations failed ({err}); falling back to in-memory store"
                );
                Arc::new(MemoryStore::new())
            }
        },
        None => {
            worker::console_log!("gromnie-server: D1 bindings absent; using in-memory store");
            Arc::new(MemoryStore::new())
        }
    };

    let mut conn = Connection::new(
        || Date::now().as_millis() as f64 / 1000.0,
        |msg| worker::console_log!("{}", msg),
        store,
    )
    // Each connection also has a world to itself, so players can't meet: sharing
    // one between invocations would take a Durable Object.
    //
    // Cloudflare only gives most plans one UDP port, and a second one would be
    // a separate flow that can't share this connection.
    .without_world_port();

    while let Some(datagram) = socket.recv().await? {
        for bytes in conn.handle_datagram(&datagram).await {
            socket.send(&bytes).await?;
        }
    }
    Ok(())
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
