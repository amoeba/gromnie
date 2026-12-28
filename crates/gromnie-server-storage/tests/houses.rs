//! Houses have to be bought and abandoned in the same way in every store: completely or
//! not at all, one for each account, and nobody pays for a house that they don't get.

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::experience::CharacterStats;
use gromnie_server_core::items::definitions::by_class;
use gromnie_server_core::items::moves::{Inventory, Move};
use gromnie_server_core::items::{ItemRecord, NewItem};
use gromnie_server_core::ownership::{Access, Purchase, RentPayment, WAIT};
use gromnie_server_core::store::{AddCharacter, MemoryStore, Store};
use gromnie_server_storage::SqliteStore;

const APPLE: u32 = 258;
const SACK: u32 = 166;
const NOON: u32 = 1_798_286_400;
const HOUSE: u32 = 127;

fn stores() -> [Box<dyn Store>; 2] {
    let sqlite = SqliteStore::in_memory().unwrap();
    [Box::new(MemoryStore::new()), Box::new(sqlite)]
}

async fn add_character(store: &dyn Store, account: &str, name: &str) -> u32 {
    let (setup, stats) = (CharacterSetup::default(), CharacterStats::new());
    let apples = [NewItem::new(APPLE, 5)];
    let added = store.create_character(account, name, setup, 0.0, Some(&stats), &apples);
    match added.await.unwrap() {
        AddCharacter::Added(id) => id,
        other => panic!("couldn't add {name}: {other:?}"),
    }
}

async fn add(store: &dyn Store, name: &str) -> u32 {
    store.create_account(name, "pw", 0.0).await.unwrap();
    add_character(store, name, name).await
}

/// In every house here. No character has this ID.
const CHEST: u32 = 0x7B2B_3027;

/// A purchase of this house for so many apples.
async fn plan(store: &dyn Store, id: u32, house: u32, now: u32, price: u32) -> Purchase {
    let items = store.list_items(id).await.unwrap();
    let apples: Vec<u32> = items.iter().map(|item| item.id).collect();
    let known = by_class(store.item_definitions(&[APPLE]).await.unwrap());
    let (inventory, _) = Inventory::new(items, &known);
    let deal = inventory.spend(&apples, &[(APPLE, price)]).unwrap().deal;
    Purchase {
        house,
        now,
        deal,
        storage: vec![CHEST],
    }
}

async fn buy(store: &dyn Store, id: u32, house: u32, now: u32) -> bool {
    let purchase = plan(store, id, house, now, 2).await;
    store.buy_house(id, &purchase).await.unwrap()
}

async fn apples(store: &dyn Store, id: u32) -> u32 {
    let items: Vec<ItemRecord> = store.list_items(id).await.unwrap();
    items.iter().map(|item| item.amount).sum()
}

/// House, owner and when it was bought
async fn owned(store: &dyn Store) -> Vec<(u32, u32, u32)> {
    let houses = store.owned_houses().await.unwrap().into_iter();
    houses
        .map(|it| (it.house, it.owner, it.bought_at))
        .collect()
}

#[tokio::test]
async fn a_house_is_paid_once_and_has_one_owner() {
    for store in stores() {
        let store = &*store;
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        let planned = plan(store, ari, HOUSE, NOON, 2).await;
        assert!(store.buy_house(ari, &planned).await.unwrap());
        assert_eq!(owned(store).await, [(HOUSE, ari, NOON)]);
        assert_eq!(apples(store, ari).await, 3);
        let bought = &store.owned_houses().await.unwrap()[0];
        assert_eq!((&*bought.owner_name, &*bought.account), ("Ari", "Ari"));

        // The same again, as if the client had asked twice, and with a new plan.
        assert!(!store.buy_house(ari, &planned).await.unwrap());
        assert!(!buy(store, ari, HOUSE, NOON).await);
        // Someone else, who was a moment too late.
        assert!(!buy(store, bo, HOUSE, NOON).await);
        assert_eq!((apples(store, ari).await, apples(store, bo).await), (3, 5));
        assert_eq!(owned(store).await, [(HOUSE, ari, NOON)]);
    }
}

/// What the last owner left goes with the purchase, and not if there's none.
#[tokio::test]
async fn only_a_new_owner_empties_the_chest() {
    for store in stores() {
        let store = &*store;
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        assert!(buy(store, ari, HOUSE, NOON).await);
        let left = [NewItem::new(APPLE, 7)];
        let fill = Move::fill(Vec::new(), &left);
        assert!(store.move_items(CHEST, &fill).await.unwrap().is_some());
        assert!(!buy(store, bo, HOUSE, NOON).await);
        assert_eq!(store.list_items(CHEST).await.unwrap().len(), 1);
        store.abandon_house(ari).await.unwrap();
        assert_eq!(apples(store, bo).await, 5);
        assert!(buy(store, bo, HOUSE, NOON).await);
        assert_eq!(store.list_items(CHEST).await.unwrap(), []);
        assert_eq!((apples(store, ari).await, apples(store, bo).await), (3, 3));
    }
}

/// A pack in the chest keeps what's in it, whoever has it.
#[tokio::test]
async fn a_pack_comes_out_of_the_chest_with_its_contents() {
    for store in stores() {
        let store = &*store;
        let known = by_class(store.item_definitions(&[APPLE, SACK]).await.unwrap());
        let ari = add(store, "Ari").await;
        assert!(buy(store, ari, HOUSE, NOON).await);
        let fill = Move::fill(Vec::new(), &[NewItem::new(SACK, 1), NewItem::new(APPLE, 7)]);
        let filled = store.move_items(CHEST, &fill).await.unwrap().unwrap();
        let [sack, apple] = filled.new_ids[..] else {
            panic!("{filled:?}");
        };
        let inventory = async |owner| {
            let items = store.list_items(owner).await.unwrap();
            let (inventory, wrong) = Inventory::new(items, &known);
            assert_eq!(wrong, []);
            inventory
        };
        let packed = inventory(CHEST).await.put(apple, sack, 0).unwrap().0;
        assert!(store.move_items(CHEST, &packed).await.unwrap().is_some());

        let mut reaches = inventory(ari).await;
        reaches.reach_into(CHEST, &inventory(CHEST).await, None);
        let taken = reaches.put(sack, 0, 0).unwrap().0;
        assert!(store.move_items(ari, &taken).await.unwrap().is_some());
        assert_eq!(store.move_items(ari, &taken).await.unwrap(), None);
        assert_eq!(store.list_items(CHEST).await.unwrap(), []);
        let own = store.list_items(ari).await.unwrap();
        let own = own.iter().find(|item| item.id == apple).unwrap();
        assert_eq!((own.container, own.amount), (sack, 7));
    }
}

/// The world reads what hangs on hooks like this.
#[tokio::test]
async fn items_of_several_containers_come_at_once() {
    const HOOKS: [u32; 3] = [0x7B2B_3022, 0x7B2B_3023, 0x7B2B_3024];
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari").await;
        for (hook, amount) in [(HOOKS[2], 1), (HOOKS[0], 2)] {
            let item = NewItem::new(APPLE, amount);
            let fill = Move::fill(Vec::new(), &[item]);
            assert!(store.move_items(hook, &fill).await.unwrap().is_some());
        }
        let found = store.list_items_of(&HOOKS).await.unwrap();
        let amounts: Vec<_> = found.iter().map(|(id, item)| (*id, item.amount)).collect();
        assert_eq!(amounts, [(HOOKS[0], 2), (HOOKS[2], 1)]);
        let alone = store.list_items(HOOKS[0]).await.unwrap();
        assert_eq!(alone, [found[0].1.clone()]);
        assert_eq!(store.list_items_of(&[]).await.unwrap(), []);
        assert_eq!(apples(store, ari).await, 5);
    }
}

#[tokio::test]
async fn nothing_is_bought_if_the_items_changed() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari").await;
        let outdated = plan(store, ari, HOUSE, NOON, 2).await;
        let items = store.list_items(ari).await.unwrap();
        let known = by_class(store.item_definitions(&[APPLE]).await.unwrap());
        let (inventory, _) = Inventory::new(items.clone(), &known);
        let eaten = inventory.spend(&[items[0].id], &[(APPLE, 1)]).unwrap();
        assert!(store.make_deal(ari, &eaten.deal).await.unwrap().is_some());
        assert!(!store.buy_house(ari, &outdated).await.unwrap());
        assert_eq!((owned(store).await, apples(store, ari).await), (vec![], 4));
        assert_eq!(store.last_house_purchase("Ari").await.unwrap(), None);
    }
}

#[tokio::test]
async fn an_account_has_one_house_and_waits_30_days_for_the_next() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari").await;
        let alt = add_character(store, "Ari", "Alt").await;
        assert!(buy(store, ari, HOUSE, NOON).await);
        let later = NOON + WAIT;
        assert!(!buy(store, alt, 128, later).await, "one for each account");

        assert_eq!(store.abandon_house(alt).await.unwrap(), None, "not theirs");
        assert_eq!(store.abandon_house(ari).await.unwrap(), Some(HOUSE));
        assert_eq!(store.abandon_house(ari).await.unwrap(), None);
        assert!(owned(store).await.is_empty());
        assert_eq!(store.last_house_purchase("Ari").await.unwrap(), Some(NOON));

        assert!(!buy(store, alt, HOUSE, later - 1).await);
        assert_eq!(apples(store, alt).await, 5);
        assert!(buy(store, alt, HOUSE, later).await);
        assert_eq!(owned(store).await, [(HOUSE, alt, later)]);
        assert_eq!(store.last_house_purchase("Ari").await.unwrap(), Some(later));
    }
}

#[tokio::test]
async fn a_house_is_free_again_when_its_owner_is_removed() {
    for store in stores() {
        let store = &*store;
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        assert!(buy(store, ari, HOUSE, NOON).await);
        assert!(store.delete_character("Ari", ari, 100.0).await.unwrap());
        assert_eq!(owned(store).await.len(), 1, "they could still come back");
        assert_eq!(store.remove_deleted(100.0).await.unwrap(), [ari]);
        assert!(owned(store).await.is_empty());
        assert!(buy(store, bo, HOUSE, NOON).await);
    }
}

#[tokio::test]
async fn a_loss_is_forgotten_when_the_character_is_removed() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari").await;
        assert!(buy(store, ari, HOUSE, NOON).await);
        let unpaid = store.owned_houses().await.unwrap()[0].rent();
        assert!(store.lose_house(&unpaid).await.unwrap());
        assert!(store.delete_character("Ari", ari, 100.0).await.unwrap());
        assert_eq!(store.remove_deleted(100.0).await.unwrap(), [ari]);
        assert!(!store.forget_loss(ari).await.unwrap());
    }
}

/// A payment of 1 apple for a house, as its rent is now.
async fn plan_rent(store: &dyn Store, payer: u32) -> RentPayment {
    let rent = store.owned_houses().await.unwrap()[0].rent();
    let deal = plan(store, payer, HOUSE, NOON, 1).await.deal;
    let paid = rent.paid + 1;
    RentPayment { rent, paid, deal }
}

/// When the period started, and what's paid
async fn rent(store: &dyn Store) -> (u32, u32) {
    let rent = store.owned_houses().await.unwrap()[0].rent();
    (rent.since, rent.paid)
}

#[tokio::test]
async fn rent_is_paid_once_and_by_anyone() {
    for store in stores() {
        let store = &*store;
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        assert!(buy(store, ari, HOUSE, NOON).await);
        assert_eq!(rent(store).await, (NOON, 0));
        let (first, other) = (plan_rent(store, ari).await, plan_rent(store, bo).await);
        assert!(store.pay_rent(ari, &first).await.unwrap());
        assert!(!store.pay_rent(ari, &first).await.unwrap(), "again");
        assert!(!store.pay_rent(bo, &other).await.unwrap(), "at once");
        assert_eq!((apples(store, ari).await, apples(store, bo).await), (2, 5));
        assert_eq!(rent(store).await, (NOON, 1));
        let other = plan_rent(store, bo).await;
        assert!(store.pay_rent(bo, &other).await.unwrap());
        assert_eq!((apples(store, bo).await, rent(store).await), (4, (NOON, 2)));

        // With items that changed since
        let outdated = plan_rent(store, bo).await;
        let paid = plan(store, bo, HOUSE, NOON, 1).await;
        assert!(store.make_deal(bo, &paid.deal).await.unwrap().is_some());
        assert!(!store.pay_rent(bo, &outdated).await.unwrap());
        assert_eq!((apples(store, bo).await, rent(store).await), (3, (NOON, 2)));
    }
}

#[tokio::test]
async fn a_period_ends_once_and_only_as_it_was_planned() {
    for store in stores() {
        let store = &*store;
        let ari = add(store, "Ari").await;
        assert!(buy(store, ari, HOUSE, NOON).await);
        let unpaid = store.owned_houses().await.unwrap()[0].rent();
        let payment = plan_rent(store, ari).await;
        assert!(store.pay_rent(ari, &payment).await.unwrap());
        assert!(!store.lose_house(&unpaid).await.unwrap(), "just paid");
        assert!(!store.collect_rent(&unpaid, NOON + 9).await.unwrap());
        assert!(!store.forget_loss(ari).await.unwrap());

        let paid = store.owned_houses().await.unwrap()[0].rent();
        assert!(store.collect_rent(&paid, NOON + 9).await.unwrap());
        assert!(!store.collect_rent(&paid, NOON + 9).await.unwrap());
        assert_eq!(rent(store).await, (NOON + 9, 0));

        let unpaid = store.owned_houses().await.unwrap()[0].rent();
        assert!(store.lose_house(&unpaid).await.unwrap());
        assert!(!store.lose_house(&unpaid).await.unwrap());
        assert!(owned(store).await.is_empty());
        assert!(store.forget_loss(ari).await.unwrap());
        assert!(!store.forget_loss(ari).await.unwrap(), "they were told");
    }
}

async fn access(store: &dyn Store) -> Access {
    store.owned_houses().await.unwrap()[0].access.clone()
}

#[tokio::test]
async fn an_owner_decides_who_can_go_in() {
    for store in stores() {
        let store = &*store;
        let (ari, bo) = (add(store, "Ari").await, add(store, "Bo").await);
        assert!(buy(store, ari, HOUSE, NOON).await);
        let closed = Access::default();
        assert_eq!(access(store).await, closed);

        let mut guests = closed.clone();
        guests.guests.insert(bo, "Bo".into());
        let mut open = guests.clone();
        open.is_open = true;
        open.hides_hooks = true;
        let set = async |owner, before: &Access, after: &Access| {
            let set = store.set_house_access(HOUSE, owner, before, after);
            set.await.unwrap()
        };
        assert!(!set(bo, &closed, &open).await, "not their house");
        assert_eq!(access(store).await, closed);
        assert!(set(ari, &closed, &guests).await);
        assert_eq!(access(store).await, guests);
        assert!(!set(ari, &closed, &open).await, "it changed since then");
        assert_eq!(access(store).await, guests);
        assert!(set(ari, &guests, &open).await);
        assert_eq!(access(store).await, open);

        // Paying rent doesn't change it, but the next owner starts without guests.
        let payment = plan_rent(store, ari).await;
        assert!(store.pay_rent(ari, &payment).await.unwrap());
        assert_eq!(access(store).await, open);
        assert_eq!(store.abandon_house(ari).await.unwrap(), Some(HOUSE));
        assert!(!set(ari, &open, &closed).await, "not theirs anymore");
        assert!(buy(store, bo, HOUSE, NOON).await);
        assert_eq!(access(store).await, closed);
    }
}
