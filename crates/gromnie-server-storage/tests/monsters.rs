//! Monsters have to be the same in every store.

use std::path::PathBuf;

use gromnie_server_core::monsters::{
    AttackRecord, DropRecord, HoldRecord, IdleRecord, KillQuestRecord, KnownSpellRecord,
    ModelRecord, MonsterRecord, PartRecord, TileRecord, all, pets, temporary,
};
use gromnie_server_core::store::{MemoryStore, Store, world_schema};
use gromnie_server_core::treasure::{
    ChanceRecord, ColorRecord, DetailsRecord, MagicRecord, TreasureItemRecord, TreasureRecord,
    WeaponRecord,
};
use gromnie_server_storage::SqliteStore;
use rusqlite::Connection;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let name = format!("gromnie-monsters-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open_file(&self.0).unwrap()
    }

    /// The world database, as the operator can open it.
    fn world(&self) -> Connection {
        Connection::open(self.0.join("world.db")).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// These in the place of the temporary ones, and then all others that come with the server.
fn with_the_rest<const N: usize>(monsters: [MonsterRecord; N]) -> Vec<MonsterRecord> {
    let mut monsters = [monsters.to_vec(), all().split_off(temporary().len())].concat();
    monsters.sort_by_key(|monster| monster.id);
    monsters
}

/// Those that have a place
async fn monsters(store: &dyn Store) -> Vec<MonsterRecord> {
    let mut monsters = store.monsters().await.unwrap();
    monsters.retain(|monster| monster.id != 0);
    monsters
}

#[tokio::test]
async fn every_store_has_the_temporary_monsters() {
    let expected = [pets(), all()].concat();
    let reversed = expected.iter().rev().cloned().collect();
    let memory = MemoryStore::new().with_monsters(reversed);
    assert_eq!(memory.monsters().await.unwrap(), expected);
    let sqlite = SqliteStore::in_memory().unwrap();
    assert_eq!(sqlite.monsters().await.unwrap(), expected);
}

/// Pets all have the ID 0, so they're in the order of their classes.
#[tokio::test]
async fn every_store_has_several_pets_in_the_same_order() {
    let dir = TempDir::new("order-of-pets");
    let [golem] = pets().try_into().unwrap();
    drop(dir.open());
    dir.world()
        .execute_batch(&format!(
            "CREATE TEMP TABLE pet AS SELECT * FROM monster_definitions WHERE class = {0};
             UPDATE pet SET class = 1, temporary = 0;
             INSERT INTO monster_definitions SELECT * FROM pet;
             CREATE TEMP TABLE essence AS SELECT * FROM item_definitions WHERE pet = {0};
             UPDATE essence SET class = 0x7FFFFFFF, pet = 1, temporary = 0;
             INSERT INTO item_definitions SELECT * FROM essence;",
            golem.class
        ))
        .unwrap();
    let classes = async |store: &dyn Store| {
        let all = store.monsters().await.unwrap().into_iter();
        let pets = all.filter(|it| it.id == 0);
        pets.map(|it| it.class).collect::<Vec<_>>()
    };
    let first = MonsterRecord {
        class: 1,
        ..golem.clone()
    };
    let memory = MemoryStore::new().with_monsters(vec![golem.clone(), first]);
    assert_eq!(classes(&dir.open()).await, [1, golem.class]);
    assert_eq!(classes(&memory).await, [1, golem.class]);
}

/// A pet is there because an item summons it, and has no place even if monsters of its class do.
#[tokio::test]
async fn the_operator_can_change_pets() {
    let dir = TempDir::new("pets");
    let [mut golem] = pets().try_into().unwrap();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_definitions SET health = 55, temporary = 0 WHERE class = {0};
             UPDATE monster_models SET model = 1, temporary = 0 WHERE class = {0} AND part = 0;
             INSERT INTO monster_models (class, part, model) VALUES ({0}, 255, 2);
             INSERT INTO monster_placements (id, class, cell, x, y, z, qw, qz, respawn, home_radius, floor)
                 VALUES (0x7EDEE1F0, {0}, 0xA8B50034, 150, 84, 28, 1, 0, 60, 0, 0);",
            golem.class
        ))
        .unwrap();
    golem.health = 55;
    golem.models[0].model = 1;
    golem.models.push(ModelRecord {
        part: 255,
        model: 2,
    });
    let placed = MonsterRecord {
        id: 0x7EDE_E1F0,
        cell: 0xA8B5_0034,
        x: 150.0,
        y: 84.0,
        z: 28.0,
        qw: 1.0,
        respawn: 60,
        ..golem.clone()
    };
    let of_class = async |store: &dyn Store| {
        let all = store.monsters().await.unwrap().into_iter();
        all.filter(|it| it.class == golem.class).collect::<Vec<_>>()
    };
    let store = dir.open();
    assert_eq!(of_class(&store).await, [golem.clone(), placed.clone()]);
    drop(store);
    // Without an item for it, it's only a monster.
    let forget = "UPDATE item_definitions SET pet = NULL, temporary = 0 WHERE pet IS NOT NULL";
    assert_eq!(world.execute(forget, []), Ok(1));
    assert_eq!(of_class(&dir.open()).await, [placed]);
}

#[tokio::test]
async fn the_operator_can_replace_and_move_monsters() {
    let dir = TempDir::new("replace");
    let [first, second, third, chicken, child, road] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_definitions SET name = 'Bob''s Drudge', temporary = 0 WHERE class = {};
             UPDATE monster_definitions SET name = 'Not for long' WHERE class = {};
             UPDATE monster_placements SET x = 1, temporary = 0 WHERE id = {};
             INSERT INTO monster_placements (id, class, cell, x, y, z, qw, qz, respawn, home_radius, floor)
                 SELECT id + 0x80, class, cell, x, y, z, qw, qz, respawn, home_radius, floor FROM monster_placements WHERE id = {};",
            first.class, second.class, second.id, first.id
        ))
        .unwrap();
    drop(world);

    let mine = MonsterRecord {
        name: "Bob's Drudge".into(),
        ..first
    };
    let copy = MonsterRecord {
        id: mine.id + 0x80,
        ..mine.clone()
    };
    let moved = MonsterRecord { x: 1.0, ..second };
    assert_eq!(
        monsters(&dir.open()).await,
        with_the_rest([mine, moved, third, chicken, child, road, copy])
    );
}

/// As the worker's README says.
#[tokio::test]
async fn the_operator_can_have_a_monster_come_back_sooner() {
    let dir = TempDir::new("sooner");
    let times = async || {
        let all = monsters(&dir.open()).await.into_iter();
        let lords = all.filter(|it| it.class == 27255);
        lords.map(|it| it.respawn).collect::<Vec<_>>()
    };
    let change = |set: &str| {
        let sql = format!("UPDATE monster_placements SET {set} WHERE class = 27255");
        assert_eq!(dir.world().execute(&sql, []), Ok(1));
    };
    assert_eq!(times().await, [1800]);
    change("respawn = 5, temporary = 0");
    assert_eq!(times().await, [5]);
    change("temporary = 1");
    assert_eq!(times().await, [1800]);
}

#[tokio::test]
async fn the_operator_can_change_how_monsters_attack() {
    let dir = TempDir::new("attacks");
    let [mut first, mut second, third, chicken, child, road] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_attacks SET damage = 7, temporary = 0 WHERE class = {0} AND command = 0x62;
             INSERT INTO monster_attacks (class, command, height, target_height, lands, lasts, damage, variance, kind)
                 SELECT class, 0x65, height, target_height, lands, lasts, damage, variance, kind
                 FROM monster_attacks WHERE class = {0} AND command = 0x62;
             UPDATE monster_definitions SET class = 5, temporary = 0 WHERE class = {1};
             UPDATE monster_placements SET class = 5, temporary = 0 WHERE class = {1};",
            first.class, second.class
        ))
        .unwrap();
    drop(world);
    first.attacks[0].damage = 7.0;
    let copy = AttackRecord {
        command: 0x65,
        ..first.attacks[0].clone()
    };
    first.attacks.insert(3, copy);
    // A monster without any attacks or parts is fine.
    second.class = 5;
    second.attacks.clear();
    second.drops.clear();
    second.parts.clear();
    second.idles.clear();
    assert_eq!(
        monsters(&dir.open()).await,
        with_the_rest([first, second, third, chicken, child, road])
    );
}

#[tokio::test]
async fn the_operator_can_change_what_protects_monsters() {
    let dir = TempDir::new("parts");
    let [mut first, mut second, third, chicken, child, road] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_definitions SET fire_armor = 1.5, temporary = 0 WHERE class = {0};
             UPDATE monster_parts SET armor = 90, high = 0.5, temporary = 0 WHERE class = {0} AND part = 0;
             INSERT INTO monster_parts (class, part, armor, high, medium, low, high_behind, medium_behind, low_behind)
                 VALUES ({1}, 21, 3, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6);",
            first.class, second.class
        ))
        .unwrap();
    drop(world);
    first.fire_armor = 1.5;
    first.parts[0].armor = 90;
    first.parts[0].high = 0.5;
    second.parts.push(PartRecord {
        part: 21,
        armor: 3,
        high: 0.1,
        medium: 0.2,
        low: 0.3,
        high_behind: 0.4,
        medium_behind: 0.5,
        low_behind: 0.6,
    });
    assert_eq!(
        monsters(&dir.open()).await,
        with_the_rest([first, second, third, chicken, child, road])
    );
}

#[tokio::test]
async fn the_operator_can_change_what_monsters_leave() {
    let dir = TempDir::new("drops");
    let [mut first, mut second, third, chicken, child, road] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_drops SET most = 9, chance = 0.25, temporary = 0 WHERE class = {0} AND item = 3669;
             UPDATE monster_drops SET own_values = 'value=3', temporary = 0 WHERE class = {0} AND item = 13222;
             INSERT INTO monster_drops (class, item, least, most, chance, own_values) VALUES ({0}, 258, 2, 2, 0.5, ''), ({1}, 314, 1, 1, 1.0, 'damage=5');",
            first.class, second.class
        ))
        .unwrap();
    drop(world);
    let drop = |item, amount| DropRecord {
        item,
        least: amount,
        most: amount,
        chance: 1.0,
        own_values: String::new(),
    };
    first.drops[0].most = 9;
    first.drops[0].chance = 0.25;
    first.drops[1].own_values = "value=3".into();
    let mut apples = drop(258, 2);
    apples.chance = 0.5;
    first.drops.insert(0, apples);
    let own_values = "damage=5".into();
    let dagger = DropRecord {
        own_values,
        ..drop(314, 1)
    };
    second.drops.insert(0, dagger);
    assert_eq!(
        monsters(&dir.open()).await,
        with_the_rest([first, second, third, chicken, child, road])
    );
}

/// What's different about the items of treasure, also about one that the operator added.
#[tokio::test]
async fn the_operator_can_change_what_treasure_is_like() {
    let dir = TempDir::new("treasure-details");
    let mut expected = MemoryStore::new().treasure_details().await.unwrap();
    assert!(!expected.is_empty());
    let store = dir.open();
    assert_eq!(store.treasure_details().await.unwrap(), expected);
    drop(store);
    dir.world()
        .execute_batch(
            "INSERT INTO treasure_chances (list, result, chance) VALUES ('steel', 64, 1.0);
             INSERT INTO treasure_colors (list, material, palette, chance) VALUES ('red', 64, 14, 1.0);
             INSERT INTO treasure_details (tier, item, workmanships, materials, colors, armors, worth, lighter, magic) VALUES
                 (2, 415, 'steel', 'steel', 'red', '', 1.5, 0, ''), (2, 416, 'steel', 'steel', '', 'steel', 1.5, 1, 'fire');
             INSERT INTO treasure_spells (list, slot, spell, level, chance, name) VALUES ('fire', 2, 28, 1, 0.5, ''), ('fire', 1, 27, 3, 1.0, 'Flame');
             INSERT INTO treasure_weapons (tier, item, damages, variances, attacks, defenses, factors, mana_conversions, faster) VALUES
                 (2, 416, 'steel', '', 'steel', '', '', 'steel', 1);
             UPDATE treasure_weapons SET faster = 0, temporary = 0 WHERE tier = 1;
             UPDATE treasure_details SET worth = 2.5, temporary = 0 WHERE tier = 1;",
        )
        .unwrap();
    let steel = vec![ChanceRecord {
        result: 64,
        chance: 1.0,
    }];
    let red = ColorRecord {
        material: 64,
        palette: 14,
        chance: 1.0,
    };
    for details in &mut expected {
        details.worth = 2.5;
        if let Some(weapon) = &mut details.weapon {
            weapon.faster = 0;
        }
    }
    let first = DetailsRecord {
        tier: 2,
        item: 415,
        workmanships: steel.clone(),
        materials: steel.clone(),
        colors: Some(vec![red]),
        armors: None,
        worth: 1.5,
        lighter: 0,
        weapon: None,
        magic: None,
    };
    let second = DetailsRecord {
        item: 416,
        colors: None,
        armors: Some(steel.clone()),
        lighter: 1,
        weapon: Some(WeaponRecord {
            damages: Some(steel.clone()),
            attacks: Some(steel.clone()),
            mana_conversions: Some(steel),
            faster: 1,
            ..WeaponRecord::default()
        }),
        magic: Some(vec![
            MagicRecord {
                slot: 1,
                spell: 27,
                level: 3,
                chance: 1.0,
                name: "Flame".into(),
            },
            MagicRecord {
                slot: 2,
                spell: 28,
                level: 1,
                chance: 0.5,
                name: String::new(),
            },
        ]),
        ..first.clone()
    };
    expected.extend([first, second]);
    let found = dir.open().treasure_details().await.unwrap();
    assert_eq!(found, expected);
}

/// A type of the operator's own, with a list of how many things there are and the same kinds, and
/// another item for everyone.
#[tokio::test]
async fn the_operator_can_change_the_treasure_of_monsters() {
    let dir = TempDir::new("treasure");
    let mut expected = all();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "INSERT INTO treasure_types (type, tier, mundane_amounts, mundane_kinds, plain_amounts, plain_kinds, magic_amounts, magic_kinds) VALUES (9, 1, 'three', 'mundane 8', 'none', 'plain 8', 'one', 'magic 8');
             INSERT INTO treasure_chances (list, result, chance) VALUES ('three', 3, 1.0);
             UPDATE monster_definitions SET treasure = 9, temporary = 0 WHERE class = {};
             UPDATE monster_definitions SET treasure = 10, temporary = 0 WHERE class = {};
             UPDATE treasure_items SET chance = 0.5, temporary = 0 WHERE item = 8329;
             INSERT INTO treasure_items (tier, kind, item, least, most, chance) VALUES (1, 14, 691, 2, 3, 0.5), (2, 14, 689, 1, 1, 1.0);",
            expected[0].class, expected[1].class
        ))
        .unwrap();
    drop(world);
    let few = expected.iter().find(|it| it.treasure == 465).unwrap();
    let (few, plain, magic) = (few.mundane.clone(), few.plain.clone(), few.magic.clone());
    (expected[0].treasure, expected[0].mundane) = (9, few);
    expected[0].plain = plain;
    expected[0].magic = magic;
    expected[0].mundane.amounts = vec![ChanceRecord {
        result: 3,
        chance: 1.0,
    }];
    // There's no such type.
    let class = expected[1].class;
    for monster in expected.iter_mut().filter(|it| it.class == class) {
        (monster.treasure, monster.mundane) = (10, TreasureRecord::default());
        monster.plain = TreasureRecord::default();
        monster.magic = TreasureRecord::default();
    }
    for monster in &mut expected {
        let items = &mut monster.mundane.items;
        if let Some(at) = items.iter().position(|it| it.item == 8329) {
            items[at].chance = 0.5;
            let scarabs = TreasureItemRecord {
                item: 691,
                least: 2,
                most: 3,
                ..items[at].clone()
            };
            items.insert(at, scarabs);
        }
    }
    assert_eq!(monsters(&dir.open()).await, expected);
}

/// Until #754, Drudge Skulkers always left these two. Rows of the operator stay.
#[tokio::test]
async fn drops_that_the_server_no_longer_has_go() {
    let dir = TempDir::new("old-drops");
    drop(dir.open());
    let class = all()[0].class;
    let add = |temporary: u32| {
        let rows = format!(
            "INSERT INTO monster_drops (class, item, least, most, chance, own_values, temporary) VALUES
                 ({class}, 415, 1, 1, 1.0, 'armor=130;material=64;workmanship=3', {temporary}),
                 ({class}, 31769, 1, 1, 1.0, 'damage=16;material=76;workmanship=5', {temporary});"
        );
        dir.world().execute_batch(&rows).unwrap();
    };
    add(1);
    assert_eq!(monsters(&dir.open()).await, all());
    add(0);
    let changed = monsters(&dir.open()).await;
    let items: Vec<_> = changed[0].drops.iter().map(|it| it.item).collect();
    assert_eq!(items, [415, 3669, 13222, 20854, 31769]);
}

/// What an older version of the server had in its lists would add to the new chances, so that they'd
/// be more than 1. Rows of the operator stay.
#[tokio::test]
async fn treasure_that_the_server_no_longer_has_goes() {
    let dir = TempDir::new("old-treasure");
    drop(dir.open());
    let add = |temporary: u32| {
        let world = dir.world();
        let rows = format!(
            "INSERT INTO treasure_chances (list, result, chance, temporary) VALUES ('mundane 7', 99, 0.5, {temporary});
             INSERT INTO treasure_items (tier, kind, item, least, most, chance, temporary) VALUES (1, 14, 691, 1, 1, 0.5, {temporary});
             INSERT INTO treasure_details (tier, item, workmanships, materials, colors, armors, worth, lighter, magic, temporary) VALUES (1, 691, 'one', 'one', '', '', 1.0, 0, '', {temporary});
             INSERT INTO treasure_spells (list, slot, spell, level, chance, name, temporary) VALUES ('melee magic', 1, 99, 1, 0.5, '', {temporary});
             INSERT INTO treasure_weapons (tier, item, damages, variances, attacks, defenses, factors, mana_conversions, faster, temporary) VALUES (1, 415, '', '', '', '', '', '', 1, {temporary});
             INSERT INTO treasure_colors (list, material, palette, chance, temporary) VALUES ('metal armor', 64, 99, 0.5, {temporary});"
        );
        world.execute_batch(&rows).unwrap();
    };
    add(1);
    let store = dir.open();
    assert_eq!(monsters(&store).await, all());
    let known = MemoryStore::new().treasure_details().await.unwrap();
    assert_eq!(store.treasure_details().await.unwrap(), known);
    drop(store);
    add(0);
    let store = dir.open();
    let details = store.treasure_details().await.unwrap();
    let has_color = |it: &DetailsRecord| it.colors.iter().flatten().any(|it| it.palette == 99);
    assert!(details.iter().any(|it| it.item == 691));
    assert!(details.iter().any(has_color));
    let girth = details.iter().find(|it| it.item == 415).unwrap();
    assert!(girth.weapon.is_some());
    let changed = monsters(&store).await;
    let skulker = &changed[0].mundane;
    assert!(skulker.kinds.iter().any(|it| it.result == 99));
    assert!(skulker.items.iter().any(|it| it.item == 691));
}

#[tokio::test]
async fn the_operator_can_change_what_monsters_cast_hold_and_look_like() {
    let dir = TempDir::new("spells");
    let [mut first, second, mut third, chicken, child, road] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_definitions SET war_magic = 70, stamina = 130, mana = 20, translucency = 0.25, temporary = 0 WHERE class = {1};
             UPDATE monster_spells SET chance = 0.5, temporary = 0 WHERE class = {1} AND spell = 58;
             INSERT INTO monster_spells (class, spell, chance, lands, lasts) VALUES ({0}, 27, 1.0, 0.25, 0.5);
             UPDATE monster_textures SET new = 7, temporary = 0 WHERE class = {1} AND part = 0 AND old = 0x18BA;
             INSERT INTO monster_holds (class, item) VALUES ({0}, 31717), ({0}, 12741);",
            first.class, third.class
        ))
        .unwrap();
    drop(world);
    first.spells.push(KnownSpellRecord {
        spell: 27,
        chance: 1.0,
        lands: 0.25,
        lasts: 0.5,
    });
    third.war_magic = 70;
    (third.stamina, third.mana, third.translucency) = (130, 20, 0.25);
    third.spells[0].chance = 0.5;
    third.textures[0].new = 7;
    first.holds = [12741, 31717].map(|item| HoldRecord { item }).to_vec();
    assert_eq!(
        monsters(&dir.open()).await,
        with_the_rest([first, second, third, chicken, child, road])
    );
}

#[tokio::test]
async fn the_operator_can_change_what_calm_monsters_do() {
    let dir = TempDir::new("idles");
    let [first, mut second, third, mut chicken, child, road] = temporary();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_idles SET chance = 0.5, x = -2.5, temporary = 0 WHERE class = {1} AND number = 20;
             INSERT INTO monster_idles (class, number, kind, chance, command, heading, x, y)
                 VALUES ({0}, 7, 11, 0.25, 0, 90.0, 0.0, 0.0);",
            second.class, chicken.class
        ))
        .unwrap();
    drop(world);
    second.idles.push(IdleRecord {
        number: 7,
        kind: 11,
        chance: 0.25,
        heading: 90.0,
        ..IdleRecord::default()
    });
    chicken.idles[20].chance = 0.5;
    chicken.idles[20].x = -2.5;
    assert_eq!(
        monsters(&dir.open()).await,
        with_the_rest([first, second, third, chicken, child, road])
    );
}

/// How many a quest asks for is its limit. One that isn't there can't be done.
#[tokio::test]
async fn the_operator_decides_which_quests_count_a_monster() {
    let dir = TempDir::new("quests");
    let mut expected = all();
    // The first are the Mukkirs.
    let counter = expected.iter().find_map(|it| it.quests.first());
    let counter = counter.unwrap().quest.clone();
    drop(dir.open());
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE quest_definitions SET max_solves = 20, temporary = 0 WHERE name = '{counter}';
             INSERT INTO monster_quests (class, quest, silent) VALUES (7, '{counter}', 0), (7, 'Bob''s', 1);"
        ))
        .unwrap();
    drop(world);
    let quest = |quest: &str, silent, max_solves| KillQuestRecord {
        quest: quest.into(),
        silent,
        max_solves,
    };
    for counted in expected.iter_mut().flat_map(|it| &mut it.quests) {
        if counted.quest == counter {
            counted.max_solves = 20;
        }
    }
    expected[0].quests = vec![quest("Bob's", 1, 0), quest(&counter, 0, 20)];
    assert_eq!(monsters(&dir.open()).await, expected);
}

#[tokio::test]
async fn the_operator_can_change_where_monsters_in_dungeons_go() {
    let dir = TempDir::new("floors");
    drop(dir.open());
    let mut expected = all();
    let count = expected.iter().rposition(|it| it.floor != 0).unwrap() + 1;
    let last = expected[count - 1].clone();
    let world = dir.world();
    world
        .execute_batch(&format!(
            "UPDATE monster_floors SET north = -50.0, temporary = 0 WHERE floor = {0} AND cell = {1};
             INSERT INTO monster_floors (floor, cell, west, south, east, north) VALUES (100, 0x01620200, 1.0, 2.0, 3.0, 4.5);
             UPDATE monster_placements SET floor = 100, temporary = 0 WHERE id = {2};",
            last.floor,
            last.tiles[0].cell,
            last.id - 1
        ))
        .unwrap();
    drop(world);
    expected[count - 1].tiles[0].north = -50.0;
    expected[count - 2].floor = 100;
    expected[count - 2].tiles = vec![TileRecord {
        cell: 0x0162_0200,
        west: 1.0,
        south: 2.0,
        east: 3.0,
        north: 4.5,
    }];
    assert_eq!(monsters(&dir.open()).await, expected);
}

#[test]
fn the_database_refuses_what_a_server_could_not_read() {
    let dir = TempDir::new("checks");
    drop(dir.open());
    let world = dir.world();
    for change in [
        "UPDATE monster_placements SET id = 0x50000001 WHERE id = (SELECT MIN(id) FROM monster_placements)",
        "UPDATE monster_placements SET id = 0x80000000 WHERE id = (SELECT MIN(id) FROM monster_placements)",
        "UPDATE monster_placements SET x = 'here'",
        "UPDATE monster_definitions SET name = ''",
        "UPDATE monster_definitions SET health = 0",
        "UPDATE monster_definitions SET level = -1",
        "UPDATE monster_definitions SET stamina = -1",
        "UPDATE monster_definitions SET mana = -1",
        "UPDATE monster_definitions SET translucency = 1.1",
        "UPDATE monster_definitions SET scale = 9e999",
        "UPDATE monster_definitions SET palette = 4294967296",
        "UPDATE monster_attacks SET command = 65536",
        "UPDATE monster_attacks SET height = 0",
        "UPDATE monster_attacks SET target_height = 4",
        "UPDATE monster_attacks SET lasts = 6.0",
        "UPDATE monster_attacks SET damage = -1.0",
        "UPDATE monster_attacks SET variance = 1.1",
        "UPDATE monster_parts SET armor = -1",
        "UPDATE monster_parts SET high = 1.1",
        "UPDATE monster_parts SET low_behind = -0.1",
        "UPDATE monster_definitions SET fire_armor = -1.0",
        "UPDATE monster_spells SET spell = 65536",
        "UPDATE monster_spells SET chance = 1.1",
        "UPDATE monster_spells SET lasts = 6.0",
        "UPDATE monster_textures SET part = 256",
        "UPDATE monster_textures SET new = 0x5000001",
        "UPDATE monster_models SET part = 256",
        "UPDATE monster_models SET model = 0x1000001",
        "UPDATE monster_holds SET item = -1",
        "UPDATE monster_quests SET quest = ''",
        "UPDATE monster_drops SET least = 0",
        "UPDATE monster_drops SET most = 65536",
        "UPDATE monster_drops SET chance = 1.1",
        "UPDATE monster_drops SET chance = -0.1",
        "UPDATE monster_drops SET own_values = NULL",
        "UPDATE monster_definitions SET treasure = -1",
        "UPDATE treasure_types SET tier = 9",
        "UPDATE treasure_types SET mundane_kinds = ''",
        "UPDATE treasure_chances SET chance = 1.1",
        "UPDATE treasure_chances SET result = -1",
        "UPDATE treasure_items SET least = 0",
        "UPDATE treasure_items SET most = 65536",
        "UPDATE treasure_items SET chance = -0.1",
        "UPDATE treasure_types SET plain_amounts = ''",
        "UPDATE treasure_types SET plain_kinds = ''",
        "UPDATE treasure_types SET magic_amounts = ''",
        "UPDATE treasure_types SET magic_kinds = ''",
        "UPDATE treasure_details SET tier = 9",
        "UPDATE treasure_details SET item = -1",
        "UPDATE treasure_details SET workmanships = ''",
        "UPDATE treasure_details SET materials = ''",
        "UPDATE treasure_details SET colors = NULL",
        "UPDATE treasure_details SET armors = NULL",
        "UPDATE treasure_details SET worth = -1.0",
        "UPDATE treasure_details SET worth = 1000001.0",
        "UPDATE treasure_details SET lighter = 2",
        "UPDATE treasure_details SET magic = NULL",
        "UPDATE treasure_spells SET list = ''",
        "UPDATE treasure_spells SET slot = -1",
        "UPDATE treasure_spells SET spell = -1",
        "UPDATE treasure_spells SET level = 9",
        "UPDATE treasure_spells SET chance = 1.1",
        "UPDATE treasure_spells SET name = NULL",
        "UPDATE treasure_weapons SET tier = 9",
        "UPDATE treasure_weapons SET item = -1",
        "UPDATE treasure_weapons SET damages = NULL",
        "UPDATE treasure_weapons SET variances = NULL",
        "UPDATE treasure_weapons SET attacks = NULL",
        "UPDATE treasure_weapons SET defenses = NULL",
        "UPDATE treasure_weapons SET factors = NULL",
        "UPDATE treasure_weapons SET mana_conversions = NULL",
        "UPDATE treasure_weapons SET faster = 2",
        "UPDATE treasure_colors SET list = ''",
        "UPDATE treasure_colors SET material = -1",
        "UPDATE treasure_colors SET palette = -1",
        "UPDATE treasure_colors SET chance = 1.1",
        "UPDATE monster_definitions SET peaceful = 2",
        "UPDATE monster_definitions SET idles_every = 1.0",
        "UPDATE monster_idles SET chance = 1.1",
        "UPDATE monster_idles SET command = 65536",
        "UPDATE monster_idles SET heading = -1.0",
        "UPDATE monster_idles SET x = 21.0",
        "UPDATE monster_placements SET floor = -1",
        "UPDATE monster_floors SET floor = 0",
        "UPDATE monster_floors SET west = 'here'",
    ] {
        assert!(world.execute(change, []).is_err(), "{change}");
    }
}

#[test]
fn the_schema_only_writes_what_is_missing_or_outdated() {
    let world = Connection::open_in_memory().unwrap();
    let changed = || {
        let before = world.total_changes();
        world.execute_batch(&world_schema(None)).unwrap();
        world.total_changes() - before
    };
    assert!(changed() > 0);
    assert_eq!(changed(), 0);
    let outdate = "UPDATE monster_definitions SET name = 'Old' WHERE class = 7";
    assert_eq!(world.execute(outdate, []).unwrap(), 1);
    assert_eq!(changed(), 1);
}
