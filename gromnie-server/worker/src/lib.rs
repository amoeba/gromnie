//! gromnie-server: a minimal AC game server on Cloudflare Workers inbound UDP.
//!
//! Thin glue: all logic lives in `gromnie-server-core` (shared with the
//! native local binary). This file only adapts the worker runtime's
//! `UdpSocket` + `Env`/`Context` event to the core `Connection`.
//!
//! Storage: when the `AUTH`, `SHARD` and `WORLD` D1 bindings are configured
//! in `wrangler.toml`, accounts/characters/world info persist in D1 (same
//! three databases as the local SQLite adapter). Without the bindings (or on
//! migration failure) the worker falls back to in-memory storage — fine for
//! local dev, not durable.

mod d1_store;

use std::sync::Arc;

use gromnie_server_core::Connection;
use gromnie_server_core::store::{MemoryStore, Store};
use worker::{Context, Date, Env, Result, UdpSocket, event};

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
    );

    while let Some(datagram) = socket.recv().await? {
        for bytes in conn.handle_datagram(&datagram).await {
            socket.send(&bytes).await?;
        }
    }
    Ok(())
}
