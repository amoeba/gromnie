//! Every store has to keep the corpses of players in the same way.

use gromnie_server_core::corpses::CorpseRecord;
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_storage::SqliteStore;

fn corpse(id: u32, killer: &str) -> CorpseRecord {
    CorpseRecord {
        id,
        character_id: 7,
        name: "Ari".into(),
        heritage_group: 3,
        gender: 2,
        killer: killer.into(),
        looter: (id == 9).then_some(8),
        place: "2847146009 84 7.1 94.005 1 0".into(),
        since: 1_798_286_400.25,
        until: 1_798_290_000.0,
    }
}

#[tokio::test]
async fn corpses_are_kept_until_they_are_removed() {
    let sqlite = SqliteStore::in_memory().unwrap();
    let stores: [Box<dyn Store>; 2] = [Box::new(MemoryStore::new()), Box::new(sqlite)];
    for store in stores {
        let (first, second) = (corpse(5, "Tan Rat"), corpse(9, "K'nath"));
        store.add_corpse(&second).await.unwrap();
        store.add_corpse(&first).await.unwrap();
        assert!(store.add_corpse(&corpse(5, "Bo")).await.is_err());
        assert_eq!(store.corpses().await.unwrap(), [first, second.clone()]);
        store.remove_corpse(5).await.unwrap();
        store.remove_corpse(5).await.unwrap();
        assert_eq!(store.corpses().await.unwrap(), [second]);
    }
}
