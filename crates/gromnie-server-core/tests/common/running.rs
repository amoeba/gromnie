//! Running from place to place, as a client would report it.

use super::allegiance::words;
use super::*;

const AUTONOMOUS_POSITION: u32 = 0xF753;

/// Where characters enter the world.
pub const SPAWN: [f32; 3] = [84.0, 7.1, 94.005];

/// Run east or west, from one distance east of the spawn point to another.
pub async fn run(player: &mut Player, server: &Server, from: f32, to: f32) -> Vec<Received> {
    run_after(player, server, 0, from, to).await
}

/// The same for someone who was teleported this many times since they entered.
pub async fn run_after(
    player: &mut Player,
    server: &Server,
    teleports: u16,
    from: f32,
    to: f32,
) -> Vec<Received> {
    let steps = ((to - from).abs() / 10.0).ceil();
    let mut received = Vec::new();
    for step in 1..=steps as u32 {
        server.wait(1);
        let x = SPAWN[0] + from + (to - from) * step as f32 / steps;
        let block = (x / 192.0).floor();
        let x = x - block * 192.0;
        let cell = ((0xA9 + block as u32) << 24) | 0xB4_0000 | ((x / 24.0) as u32 * 8 + 1);
        let place = [x, SPAWN[1], SPAWN[2], 1.0, 0.0, 0.0, 0.0];
        // The server's clock only goes up, so it can number the actions.
        let mut data = words(&[server.now() as u32, AUTONOMOUS_POSITION, cell]);
        data.extend(place.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1u16, 0, teleports, 0, 1, 0]; // The last two are the contact.
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        received.extend(player.send(message(0xF7B1, &data)).await);
    }
    received
}
