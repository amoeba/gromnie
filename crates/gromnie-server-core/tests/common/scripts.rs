//! Using NPCs, and what players hear from them.

use std::time::Duration;

use asheron_rs::enums::{GameAction, WeenieError};
use gromnie_server_core::npcs::{NpcRecord, temporary};

use super::items::*;
use super::running::SPAWN;
use super::*;

pub fn text(text: &str) -> Told {
    Told::Text(text.into())
}

pub fn use_npc(npc: &NpcRecord) -> Vec<u8> {
    action(GameAction::InventoryUseEvent, &[npc.id])
}

/// One of the temporary NPCs, close enough to new characters, and looking at them.
pub fn near(name: &str) -> NpcRecord {
    let npc = temporary().into_iter().find(|npc| npc.name == name);
    let [x, y, z] = SPAWN;
    NpcRecord {
        cell: SPAWN_CELL,
        x,
        y: y + 2.0,
        z,
        qw: 0.0,
        qz: 1.0,
        ..npc.unwrap()
    }
}

/// What the player hears when the next line is due, and how many seconds that takes.
pub async fn next(player: &mut Player) -> (f64, Vec<Told>) {
    let pause = player.conn.wakes_in().unwrap();
    let mut received = player.wake().await;
    while player.conn.wakes_in() == Some(Duration::ZERO) {
        received.extend(player.wake().await);
    }
    (pause.as_secs_f64(), told(&received))
}

impl Test {
    /// Use the NPC, and check everything that it says, with the pause before each. What
    /// hand-ins test about experience is left out.
    pub async fn hears(&self, player: &mut Player, npc: &NpcRecord, lines: &[(f64, Told)]) {
        let used = (0.0, Told::Used(WeenieError::None));
        let mut received = vec![(0.0, tell(player, use_npc(npc)).await)];
        while player.conn.wakes_in().is_some() {
            received.push(next(player).await);
        }
        let mut heard = Vec::new();
        for (pause, told) in received {
            let told = told.into_iter().filter(|told| {
                use Told::*;
                !matches!(
                    told,
                    Experience(_) | Unspent(_) | Level(_) | Credits(_) | Advanced(_)
                )
            });
            let pauses = std::iter::once(pause).chain(std::iter::repeat(0.0));
            heard.extend(pauses.zip(told));
        }
        let expected = std::iter::once(&used).chain(lines);
        assert_eq!(heard, expected.cloned().collect::<Vec<_>>());
    }
}
