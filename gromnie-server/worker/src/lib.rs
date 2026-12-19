//! gromnie-server: a minimal AC game server on Cloudflare Workers inbound UDP.
//!
//! Thin glue: all logic lives in `gromnie-server-core` (shared with the
//! native local binary). This file only adapts the worker runtime's
//! `UdpSocket` + `Env`/`Context` event to the core `Connection`.

use gromnie_server_core::Connection;
use worker::{Context, Date, Env, Result, UdpSocket, event};

#[event(connect(udp))]
async fn connect(mut socket: UdpSocket, _env: Env, _ctx: Context) -> Result<()> {
    let mut conn = Connection::new(
        || Date::now().as_millis() as f64 / 1000.0,
        |msg| worker::console_log!("{}", msg),
    );

    while let Some(datagram) = socket.recv().await? {
        for bytes in conn.handle_datagram(&datagram) {
            socket.send(&bytes).await?;
        }
    }
    Ok(())
}
