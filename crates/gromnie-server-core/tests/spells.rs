//! Integration tests for spellbooks and spell bars. Clients never get an answer
//! about them, only the lists when they enter the world, as in retail.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Waker};

use asheron_rs::enums::{GameAction, GameEvent, SkillAdvancementClass, SpellBookFilterOptions};
use asheron_rs::gameactions::{
    CharacterAddSpellFavorite, CharacterRemoveSpellFavorite, CharacterSpellbookFilterEvent,
};
use asheron_rs::gameevents::LoginPlayerDescription;
use asheron_rs::readers::ACDataType;
use asheron_rs::types::{LayeredSpellId, SpellId};
use common::looks::*;
use common::*;
use gromnie_server_core::protocol::encode_message;

const CREATURE_ENCHANTMENT: u32 = 31;
const LIFE_MAGIC: u32 = 33;
const WAR_MAGIC: u32 = 34;
const VOID_MAGIC: u32 = 43;
const TRAINED: u32 = SkillAdvancementClass::Trained as u32;
const SPECIALIZED: u32 = SkillAdvancementClass::Specialized as u32;

/// Someone who specialized War Magic and trained Life Magic.
const MAGE: Choice = Choice {
    skills: &[(WAR_MAGIC, SPECIALIZED), (LIFE_MAGIC, TRAINED)],
    ..CHOICE
};
/// What retail servers gave them, in the order on the first spell bar. That's
/// from 14 logins of new characters in captures of January 2017.
const MAGES_SPELLS: [u16; 12] = [27, 86, 28, 64, 75, 92, 58, 5, 24, 6, 23, 25];
const FLAME_BOLT: u16 = 27;
const FORCE_BOLT: u16 = 86;
const LIGHTNING_BOLT: u16 = 75;
const HEAL_SELF: u16 = 6;
/// Nobody starts with this one.
const BLOOD_DRINKER: u16 = 35;

fn layered(id: u16) -> LayeredSpellId {
    LayeredSpellId {
        id: SpellId(id),
        layer: 0,
    }
}

fn add_spell(spell_id: LayeredSpellId, index: u32, spell_bar: u32) -> Vec<u8> {
    let data = encode_message(&CharacterAddSpellFavorite {
        spell_id,
        index,
        spell_bar,
    });
    game_action(GameAction::CharacterAddSpellFavorite as u32, &data)
}

fn add(spell: u16, index: u32, bar: u32) -> Vec<u8> {
    add_spell(layered(spell), index, bar)
}

fn remove(spell: u16, spell_bar: u32) -> Vec<u8> {
    let data = encode_message(&CharacterRemoveSpellFavorite {
        spell_id: layered(spell),
        spell_bar,
    });
    game_action(GameAction::CharacterRemoveSpellFavorite as u32, &data)
}

fn filter(options: SpellBookFilterOptions) -> Vec<u8> {
    let data = encode_message(&CharacterSpellbookFilterEvent { options });
    game_action(GameAction::CharacterSpellbookFilterEvent as u32, &data)
}

/// Send these, which the client gets no answer to.
async fn change(player: &mut Player, messages: impl IntoIterator<Item = Vec<u8>>) {
    for message in messages {
        assert_eq!(player.send(message).await, []);
    }
}

/// What the client is told about spells when it enters the world.
#[derive(Debug, PartialEq)]
struct Told {
    /// In the order of their numbers.
    known: Vec<u16>,
    bars: [Vec<u16>; 8],
    filter: SpellBookFilterOptions,
}

fn told(received: &[Received]) -> Told {
    let is_it =
        |payload: &[u8]| payload[8..12] == (GameEvent::LoginPlayerDescription as u32).to_le_bytes();
    let mut events = received.iter().filter(|(opcode, _)| *opcode == GAME_EVENT);
    let (_, payload) = events.find(|(_, payload)| is_it(payload)).unwrap();
    let mut cursor = std::io::Cursor::new(&payload[12..]);
    let description = LoginPlayerDescription::read(&mut cursor).unwrap();
    assert_eq!(cursor.position() as usize, payload.len() - 12);

    let id = |spell: LayeredSpellId| {
        assert_eq!(spell.layer, 0);
        spell.id.0
    };
    let book = description.qualities.spell_book.map(|book| book.table);
    let mut known = Vec::new();
    for (spell, page) in book.into_iter().flatten() {
        assert_eq!(page.casting_likelihood, 2.0);
        known.push(id(spell));
    }
    known.sort_unstable();
    let module = description.player_module;
    let bars = [
        module.tab1_spells,
        module.tab2_spells,
        module.tab3_spells,
        module.tab4_spells,
        module.tab5_spells,
        module.tab6_spells,
        module.tab7_spells,
        module.tab8_spells,
    ];
    Told {
        known,
        bars: bars.map(|bar| bar.list.into_iter().map(id).collect()),
        filter: SpellBookFilterOptions::from_bits_retain(module.spell_book_filters.unwrap()),
    }
}

struct Test {
    server: Server,
    store: Arc<FlakyStore>,
    ari: u32,
}

impl Test {
    /// A server with Ari, who was created like this.
    async fn new(choice: Choice) -> Self {
        let store = Arc::new(FlakyStore::default());
        let server = Server::with_store(store.clone());
        register(&*store, "alice").await;
        let mut player = server.log_in("alice").await;
        let created = player.send(choice.message("alice", "Ari")).await;
        assert_eq!(opcodes(&created), [CHAR_GEN_RESPONSE, CHARACTER_LIST]);
        let ari = store.find("Ari").await;
        Self { server, store, ari }
    }

    /// Enter the world again after five minutes.
    async fn enter(&self) -> (Player, Told) {
        self.server.wait(300);
        let mut player = self.server.log_in("alice").await;
        let received = player.enter(self.ari).await;
        player.pushed();
        (player, told(&received))
    }

    async fn first_bar(&self) -> Vec<u16> {
        let [first, ..] = self.enter().await.1.bars;
        first
    }
}

/// From 38 logins of new characters who had trained at least one of these three
/// schools, in captures of January 2017. The last case is worked out from those.
#[tokio::test]
async fn new_characters_know_the_spells_that_retail_gave_them() {
    let creature = (CREATURE_ENCHANTMENT, TRAINED);
    let creature_specialized = (CREATURE_ENCHANTMENT, SPECIALIZED);
    let life = (LIFE_MAGIC, TRAINED);
    let life_specialized = (LIFE_MAGIC, SPECIALIZED);
    let war = (WAR_MAGIC, TRAINED);
    let war_specialized = (WAR_MAGIC, SPECIALIZED);
    let cases: [(Vec<_>, &[u16]); 9] = [
        (vec![], &[]),
        (vec![war], &[27, 86, 28, 64]),
        (vec![creature], &[1421, 18, 17]),
        (vec![war_specialized, life], &MAGES_SPELLS),
        (
            vec![war, life_specialized, creature],
            &[27, 86, 28, 64, 5, 24, 6, 23, 25, 1237, 7, 1421, 18, 17],
        ),
        (
            vec![life, creature_specialized],
            &[5, 24, 6, 23, 25, 1421, 18, 17, 1445, 653],
        ),
        (vec![life], &[5, 24, 6, 23, 25]),
        // Four logins were of someone with Void Magic. Their other spells don't work yet.
        (
            vec![life, (VOID_MAGIC, TRAINED)],
            &[5, 24, 6, 23, 25, 5339, 5387, 5395, 5349],
        ),
        (
            vec![life, (VOID_MAGIC, SPECIALIZED)],
            &[
                5, 24, 6, 23, 25, 5339, 5387, 5395, 5349, 5371, 5379, 5357, 5369,
            ],
        ),
    ];
    for (skills, expected) in cases {
        let skills = skills.leak();
        let test = Test::new(Choice { skills, ..CHOICE }).await;
        let (_, told) = test.enter().await;
        let mut known = expected.to_vec();
        known.sort_unstable();
        let mut bars: [Vec<u16>; 8] = Default::default();
        bars[0] = expected.to_vec();
        let filter = SpellBookFilterOptions::all(); // Shows everything
        assert_eq!(
            told,
            Told {
                known,
                bars,
                filter
            }
        );
    }
}

#[tokio::test]
async fn spell_bars_stay_after_logging_in_again() {
    let test = Test::new(MAGE).await;
    let (mut player, _) = test.enter().await;
    // To the front of another bar, between two others, and behind them. The
    // client often asks for a place after the end.
    change(
        &mut player,
        [
            add(FLAME_BOLT, 0, 7),
            add(HEAL_SELF, 0, 7),
            add(FORCE_BOLT, 1, 7),
            add(LIGHTNING_BOLT, 40, 7),
            add(FLAME_BOLT, 0, 1),
        ],
    )
    .await;
    let (mut player, told) = test.enter().await;
    assert_eq!(told.bars[0], MAGES_SPELLS);
    assert_eq!(told.bars[1], [FLAME_BOLT]);
    let last = [HEAL_SELF, FORCE_BOLT, FLAME_BOLT, LIGHTNING_BOLT];
    assert_eq!(told.bars[7], last);

    // The client moves a spell like this.
    change(&mut player, [remove(HEAL_SELF, 7), add(HEAL_SELF, 2, 7)]).await;
    // This one isn't there.
    change(&mut player, [remove(HEAL_SELF, 1)]).await;
    let (mut player, told) = test.enter().await;
    let last = [FORCE_BOLT, FLAME_BOLT, HEAL_SELF, LIGHTNING_BOLT];
    assert_eq!(told.bars[7], last);
    assert_eq!(told.bars[1], [FLAME_BOLT]);

    // Even if it leaves out the first half, a bar has each spell once.
    change(&mut player, [add(FORCE_BOLT, 3, 7)]).await;
    let last = [FLAME_BOLT, HEAL_SELF, LIGHTNING_BOLT, FORCE_BOLT];
    assert_eq!(test.enter().await.1.bars[7], last);
}

#[tokio::test]
async fn what_the_spellbook_shows_stays_after_logging_in_again() {
    let test = Test::new(MAGE).await;
    let (mut player, _) = test.enter().await;
    let shown = SpellBookFilterOptions::WAR | SpellBookFilterOptions::LEVEL1;
    change(&mut player, [filter(shown)]).await;
    let (mut player, told) = test.enter().await;
    assert_eq!(told.filter, shown);
    // Only what exists is kept.
    let made_up = SpellBookFilterOptions::from_bits_retain(0xFFFF_C002);
    change(&mut player, [filter(made_up)]).await;
    let (mut player, told) = test.enter().await;
    assert_eq!(told.filter, SpellBookFilterOptions::ITEM);
    change(&mut player, [filter(SpellBookFilterOptions::NONE)]).await;
    let (_, told) = test.enter().await;
    assert_eq!(told.filter, SpellBookFilterOptions::NONE);
}

#[tokio::test]
async fn impossible_changes_to_spell_bars_do_nothing() {
    let test = Test::new(MAGE).await;
    let (mut player, before) = test.enter().await;
    let layer = LayeredSpellId {
        layer: 1,
        ..layered(FLAME_BOLT)
    };
    change(
        &mut player,
        [
            add(BLOOD_DRINKER, 0, 0),
            add(0, 0, 0),
            add(u16::MAX, 0, 0),
            add(FLAME_BOLT, 0, 8),
            add(FLAME_BOLT, 0, u32::MAX),
            add_spell(layer, 0, 1),
            remove(FLAME_BOLT, 8),
            remove(FLAME_BOLT, u32::MAX),
            remove(BLOOD_DRINKER, 0),
        ],
    )
    .await;
    for opcode in [
        GameAction::CharacterAddSpellFavorite,
        GameAction::CharacterRemoveSpellFavorite,
        GameAction::CharacterSpellbookFilterEvent,
    ] {
        change(&mut player, [game_action(opcode as u32, &[])]).await;
    }
    assert_eq!(test.enter().await.1, before);
}

/// The most that a player did at once in the captures would have needed 241.
#[tokio::test]
async fn spell_bars_can_only_change_so_often() {
    let test = Test::new(MAGE).await;
    let (mut player, _) = test.enter().await;
    for _ in 0..150 {
        change(&mut player, [remove(FLAME_BOLT, 0), add(FLAME_BOLT, 0, 0)]).await;
    }
    change(&mut player, [remove(FLAME_BOLT, 0)]).await;
    change(&mut player, [filter(SpellBookFilterOptions::NONE)]).await;
    let (mut player, told) = test.enter().await;
    assert_eq!(told.bars[0], MAGES_SPELLS);
    assert_eq!(told.filter, SpellBookFilterOptions::all());
    change(&mut player, [remove(FLAME_BOLT, 0)]).await;
    assert_eq!(test.first_bar().await, MAGES_SPELLS[1..]);
}

#[tokio::test]
async fn whoever_was_replaced_cannot_change_spell_bars() {
    let test = Test::new(MAGE).await;
    let (mut old, _) = test.enter().await;
    let (new, _) = test.enter().await;
    old.send(remove(FLAME_BOLT, 0)).await;
    old.send(filter(SpellBookFilterOptions::NONE)).await;
    drop((old, new));
    let (_, told) = test.enter().await;
    assert_eq!(told.bars[0], MAGES_SPELLS);
    assert_eq!(told.filter, SpellBookFilterOptions::all());
}

#[tokio::test]
async fn whoever_is_replaced_while_the_store_is_busy_changes_no_spell_bar() {
    let test = Test::new(MAGE).await;
    let (mut old, _) = test.enter().await;
    test.store.hanging_stats.store(true, Ordering::Relaxed);
    let mut late = pin!(old.send(remove(FLAME_BOLT, 0)));
    let mut context = Context::from_waker(Waker::noop());
    assert!(late.as_mut().poll(&mut context).is_pending());
    test.store.hanging_stats.store(false, Ordering::Relaxed);
    let (mut new, _) = test.enter().await;
    change(&mut new, [remove(FORCE_BOLT, 0)]).await;
    assert_eq!(late.await, []);
    drop(new);
    let mut left = MAGES_SPELLS.to_vec();
    left.retain(|spell| *spell != FORCE_BOLT);
    assert_eq!(test.first_bar().await, left);
}

#[tokio::test]
async fn a_failing_store_keeps_the_last_spell_bars() {
    let test = Test::new(MAGE).await;
    let (mut player, _) = test.enter().await;
    test.store.failing.store(true, Ordering::Relaxed);
    change(&mut player, [remove(FLAME_BOLT, 0)]).await;
    test.store.failing.store(false, Ordering::Relaxed);
    assert_eq!(test.first_bar().await, MAGES_SPELLS);
}

/// Otherwise they would never get their spells.
#[tokio::test]
async fn nobody_is_created_while_the_spells_cannot_be_read() {
    const DATABASE_DOWN: u32 = 6;
    let store = Arc::new(FlakyStore::default());
    let server = Server::with_store(store.clone());
    register(&*store, "alice").await;
    let mut player = server.log_in("alice").await;
    store.failing_spells.store(true, Ordering::Relaxed);
    let refused = player.send(MAGE.message("alice", "Ari")).await;
    assert_eq!(opcodes(&refused), [CHAR_GEN_RESPONSE]);
    assert_eq!(
        only(&refused, CHAR_GEN_RESPONSE),
        DATABASE_DOWN.to_le_bytes()
    );
    store.failing_spells.store(false, Ordering::Relaxed);
    let created = player.send(MAGE.message("alice", "Ari")).await;
    assert_eq!(opcodes(&created), [CHAR_GEN_RESPONSE, CHARACTER_LIST]);
}
