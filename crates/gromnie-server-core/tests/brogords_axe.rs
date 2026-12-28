//! An integration test for the whole quest Brogord's Axe, from Holtburg to the cave
//! and back, with the world as it comes with the server.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;

use asheron_rs::enums::{GameAction, S2CMessage};
use asheron_rs::messages::s2c::{EffectsPlayerTeleport, ItemCreateObject};
use common::allegiance::words;
use common::items::{self, action, give, put};
use common::*;
use gromnie_server_core::fixtures;
use gromnie_server_core::items::placements;
use gromnie_server_core::npcs;
use gromnie_server_core::portals;
use gromnie_server_core::store::MemoryStore;

const AXE: u32 = 5027;
const LETTER: u32 = 30492;
const ARMORY_DOOR: u32 = 5030;

/// A player who goes from place to place.
struct Traveler {
    server: Server,
    player: Player,
    sequence: u32,
    teleport: u16,
}

impl Traveler {
    /// Go to this cell, and to these meters in its landblock, within 10 seconds.
    /// Returns the items and NPCs that come into sight.
    async fn go(&mut self, cell: u32, [x, y, z]: [f32; 3]) -> Vec<Received> {
        self.server.wait(10);
        let now = self.server.now();
        let store = &*self.server.store;
        self.server.world.clear_ground(store, now).await.unwrap();
        self.sequence += 1;
        let position = GameAction::MovementAutonomousPosition as u32;
        let mut data = words(&[self.sequence, position, cell]);
        let frame = [x, y, z, 1.0, 0.0, 0.0, 0.0];
        data.extend(frame.into_iter().flat_map(f32::to_le_bytes));
        let stamps = [1, 0, self.teleport, 0, 1, 0];
        data.extend(stamps.into_iter().flat_map(u16::to_le_bytes));
        let mut received = self.player.send(message(0xF7B1, &data)).await;
        received.extend(self.player.pushed());
        received
    }

    /// Use a portal without walking there, from less than 5 m away. Returns what comes into sight there.
    async fn use_portal(&mut self, portal: u32) -> Vec<Received> {
        let request = action(GameAction::InventoryUseEvent, &[portal]);
        self.player.send(request).await;
        let mut received = self.player.wake().await;
        received.extend(self.player.pushed());
        self.arrive(&received);
        received
    }

    /// A portal took the player somewhere.
    fn arrive(&mut self, received: &[Received]) {
        let teleport = S2CMessage::EffectsPlayerTeleport as u32;
        let mut teleports = received.iter().filter(|(opcode, _)| *opcode == teleport);
        let (_, payload) = teleports.next().expect("it takes players somewhere");
        let teleport: EffectsPlayerTeleport = items::read(payload);
        self.teleport = teleport.object_teleport_sequence;
    }

    async fn experience(&self, id: u32) -> u64 {
        let stats = self.server.store.get_stats(id).await.unwrap();
        stats.unwrap().total_experience
    }
}

/// The ID of the object with this class among those that came into sight.
fn seen(received: &[Received], class: u32) -> Option<u32> {
    let objects = received
        .iter()
        .filter(|(opcode, _)| *opcode == S2CMessage::ItemCreateObject as u32);
    let mut objects = objects.map(|(_, payload)| items::read::<ItemCreateObject>(payload));
    let object = objects.find(|object| object.weenie_description.weenie_class_id.0 == class);
    object.map(|object| object.object_id.0)
}

/// The places of the items are from retail captures of January 2017.
#[tokio::test]
async fn players_bring_the_axe_and_the_letter_from_the_cave_to_flinrala() {
    let store = MemoryStore::new()
        .with_npcs(npcs::temporary().into())
        .with_portals(portals::temporary().into())
        .with_fixtures(fixtures::temporary())
        .with_placements(placements::temporary().into());
    let server = Server::with_store(Arc::new(store));
    let id = server.add("alice", "Ari").await;
    let player = server.enter("alice", id).await;
    let mut ari = Traveler {
        server,
        player,
        sequence: 0,
        teleport: 0,
    };
    let [cave, surface, ..] = portals::temporary();
    let [_, flinrala, ..] = npcs::temporary();

    // Neither lies in Holtburg, or on the way to the portal.
    let to_the_cave = [
        (0xA9B4_0001, [20.0, 7.0, 90.0]),
        (0xA9B3_0001, [20.0, 170.0, 80.0]),
        (0xA8B3_0001, [150.0, 170.0, 70.0]),
        (0xA8B3_0001, [90.0, 150.0, 60.0]),
        (0xA8B3_0001, [30.0, 150.0, 50.0]),
        (0xA7B3_0001, [170.0, 140.0, 30.0]),
        (cave.cell, [120.0, 135.0, 24.8]),
    ];
    for (cell, place) in to_the_cave {
        let received = ari.go(cell, place).await;
        assert_eq!(seen(&received, AXE).or(seen(&received, LETTER)), None);
    }
    // Without the lists of rooms, they can be seen from far away.
    let mut received = ari.use_portal(cave.id).await;

    // Not farther at once than the server believes.
    let halls = [[60.0, -60.0, 9.0], [60.0, -100.0, 6.0]];
    received.extend(ari.go(0x0162_013D, halls[0]).await);
    let mut found = Vec::new();
    for (class, cell, place) in [
        (LETTER, 0x0162_013D, [32.8556, -152.551, 6.079]),
        (AXE, 0x0162_018C, [89.5741, -162.328, 6.0]),
    ] {
        received.extend(ari.go(cell, halls[1]).await);
        if class == AXE {
            // Clients don't let anyone through while it's closed.
            received.extend(ari.go(0x0162_018A, [90.0, -153.5, 6.0]).await);
            let door = seen(&received, ARMORY_DOOR).expect("it's in front of the axe");
            let opened = ari
                .player
                .send(action(GameAction::InventoryUseEvent, &[door]));
            let motion = S2CMessage::MovementSetObjectMovement as u32;
            assert!(opcodes(&opened.await).contains(&motion));
        }
        let [x, y, z] = place;
        received.extend(ari.go(cell, [x + 1.0, y, z]).await);
        let item = seen(&received, class).expect("it lies there");
        let received = ari.player.send(put(item, id, 0)).await;
        let taken = S2CMessage::InventoryPickupEvent as u32;
        assert!(opcodes(&received).contains(&taken), "{received:?}");
        found.push(item);
    }

    ari.go(surface.cell, halls[1]).await;
    ari.go(surface.cell, halls[0]).await;
    // Walking into it is enough.
    let received = ari.go(surface.cell, [70.0, -2.0, 12.0]).await;
    ari.arrive(&received);
    // Around the first portal
    ari.go(0xA7B3_0001, [120.0, 110.0, 30.0]).await;
    for (cell, place) in to_the_cave.into_iter().rev().skip(1) {
        ari.go(cell, place).await;
    }
    ari.go(0xA9B4_0001, [60.0, 20.0, 94.0]).await;
    ari.go(flinrala.cell, [102.0, 44.0, 94.005]).await;
    let before = ari.experience(id).await;
    for (item, reward) in found.into_iter().zip([15_000, 30_000]) {
        ari.player.send(give(flinrala.id, item, 1)).await;
        assert_eq!(ari.experience(id).await, before + reward);
        ari.server.wait(10);
    }
    let left = ari.server.store.list_items(id).await.unwrap();
    let quest = left
        .iter()
        .filter(|item| [AXE, LETTER].contains(&item.class));
    assert_eq!(quest.count(), 0);
}
