//! Logging in with a signed ticket in place of a password.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::moderation::{Action, Record, Role};
use gromnie_server_core::store::{MemoryStore, Store};
use gromnie_server_core::tickets::{MAX_SECONDS, Ticket, TicketChecker, TicketKey};

const BOOTED: u32 = 0xF7DC;
const REFUSED: &str = " because the login ticket isn't valid, has expired or was used before";
const HERE: &str = "play.example.org";

fn login(account: &str, ticket: &str) -> Vec<u8> {
    let mut login = login_request_with(account, "");
    login[32..36].copy_from_slice(&0x4000_0002u32.to_le_bytes()); // GlsTicket
    login.truncate(login.len() - 8); // The empty password
    // As packed: 127 at most in one byte, or else two with the highest bit set
    let length = ticket.len() as u16;
    let packed = match u8::try_from(length) {
        Ok(length) if length < 128 => vec![length],
        _ => (length | 0x8000).to_be_bytes().to_vec(),
    };
    login.extend_from_slice(&(u32::from(length) + packed.len() as u32).to_le_bytes());
    login.extend_from_slice(&packed);
    login.extend_from_slice(ticket.as_bytes());
    login.resize(login.len().next_multiple_of(4), 0);
    packet(0x0001_0000, &login[20..])
}

fn connect_response() -> Vec<u8> {
    packet(0x0008_0000, &1u64.to_le_bytes())
}

struct Tickets {
    server: Server,
    key: TicketKey,
}

impl Tickets {
    /// A server that takes tickets, where bob has a character.
    async fn new() -> Self {
        let server = Server::new();
        server.add("bob", "Bob").await;
        let key = TicketKey::generate().unwrap();
        Self { server, key }
    }

    fn ticket(&self, account: &str) -> Ticket {
        Ticket::new(HERE, account, self.server.now() as u64 + 60).unwrap()
    }

    fn sign(&self, ticket: &Ticket) -> String {
        self.key.sign(ticket).unwrap()
    }

    fn connect(&self, account: &str) -> Player {
        let mut player = self.server.connect(account);
        let checker = TicketChecker::new(HERE, &self.key.public()).unwrap();
        *player.conn = player.conn.with_tickets(Arc::new(checker));
        player
    }

    async fn is_refused(&self, account: &str, ticket: &str) -> bool {
        let mut player = self.connect(account);
        player.send(login(account, ticket)).await;
        let told = player.send(connect_response()).await;
        if told == [(BOOTED, string_bytes(REFUSED))] {
            assert!(player.conn.is_over());
            return true;
        }
        assert!(!opcodes(&told).contains(&BOOTED), "{told:?}");
        go_on(&mut player).await;
        false
    }
}

/// Go on to character select, once connected.
async fn go_on(player: &mut Player) {
    roster(&player.send(message(0xF7E6, &[])).await);
}

#[tokio::test]
async fn a_ticket_logs_its_account_in() {
    let it = Tickets::new().await;
    let mut bob = it.connect("bob");
    bob.send(login("bob", &it.sign(&it.ticket("bob")))).await;
    bob.send(connect_response()).await;
    let received = bob.send(message(0xF7E6, &[])).await;
    assert_eq!(names(&roster(&received)), ["Bob"]);
}

/// Clients can send names in lowercase.
#[tokio::test]
async fn the_ticket_says_how_the_account_is_written() {
    let it = Tickets::new().await;
    it.server.add("Ann", "Annette").await;
    let mut ann = it.connect("ann");
    ann.send(login("ann", &it.sign(&it.ticket("Ann")))).await;
    ann.send(connect_response()).await;
    let received = ann.send(message(0xF7E6, &[])).await;
    assert_eq!(names(&roster(&received)), ["Annette"]);
    assert!(it.server.store.get_account("ann").await.unwrap().is_none());
}

#[tokio::test]
async fn tickets_that_are_not_for_this_login_are_refused() {
    let it = Tickets::new().await;
    let good = it.ticket("bob");
    let signed = it.sign(&good);
    let now = it.server.now() as u64;
    let expiring = |at| it.sign(&Ticket::new(HERE, "bob", at).unwrap());
    let elsewhere = Ticket::new("other.example.org", "bob", now + 60).unwrap();

    assert!(it.is_refused("ann", &signed).await, "for another account");
    assert!(it.is_refused("bob", &it.sign(&elsewhere)).await);
    assert!(it.is_refused("bob", &expiring(now)).await, "expired");
    let far = expiring(now + MAX_SECONDS + 1);
    assert!(it.is_refused("bob", &far).await, "good for too long");
    let other_key = TicketKey::generate().unwrap();
    assert!(it.is_refused("bob", &other_key.sign(&good).unwrap()).await);
    for wrong in ["", "ticket", &signed[1..], &format!("{signed}A")] {
        assert!(it.is_refused("bob", wrong).await, "{wrong:?}");
    }
    assert!(it.server.store.get_account("ann").await.unwrap().is_none());

    assert!(!it.is_refused("bob", &signed).await, "none used it up");
}

#[tokio::test]
async fn a_ticket_works_once() {
    let it = Tickets::new().await;
    let ticket = it.sign(&it.ticket("bob"));
    let mut bob = it.connect("bob");
    let request = bob.sealer.seal(&login("bob", &ticket));
    let answer = bob.conn.handle_datagram(&request).await;
    assert_eq!(answer.len(), 1);
    // The client repeats its login until it gets the answer.
    assert_eq!(bob.conn.handle_datagram(&request).await, answer);

    assert!(it.is_refused("bob", &ticket).await);
    let another = it.sign(&it.ticket("bob"));
    assert!(!it.is_refused("bob", &another).await);
}

/// Someone could time it so that the ticket expires while the server looks at it.
#[tokio::test]
async fn a_ticket_that_expires_during_the_login_does_not_count() {
    let store = Arc::new(FlakyStore::default());
    let mut it = Tickets::new().await;
    it.server = Server::with_store(store.clone());
    it.server.add("bob", "Bob").await;
    let ticket = it.sign(&it.ticket("bob"));
    let mut bob = it.connect("bob");
    bob.send(login("bob", &ticket)).await;

    it.server.wait(59);
    let unused = it.sign(&Ticket::new(HERE, "bob", it.server.now() as u64 + 1).unwrap());
    for ticket in [ticket, unused] {
        let mut thief = it.connect("bob");
        let slow = store.start(thief.send(login("bob", &ticket)));
        it.server.wait(1);
        slow.await;
        let told = thief.send(connect_response()).await;
        assert_eq!(told, [(BOOTED, string_bytes(REFUSED))]);
        it.server.set_back(1);
    }
}

/// Someone who saw the ticket could send it again. With a password, that's how a player
/// who lost the session comes back.
#[tokio::test]
async fn a_used_ticket_does_not_end_a_silent_session() {
    let it = Tickets::new().await;
    let ticket = it.sign(&it.ticket("bob"));
    let mut bob = it.connect("bob");
    bob.send(login("bob", &ticket)).await;
    bob.send(connect_response()).await;
    go_on(&mut bob).await;
    it.server.wait(30);
    assert!(bob.send(login("bob", &ticket)).await.is_empty());
    assert!(!bob.conn.is_over());
    let ready = bob.send(message(ENTER_WORLD_REQUEST, &[])).await;
    assert!(!ready.is_empty(), "the session goes on");
}

/// The player lost the session, and came back from the same port with another ticket.
#[tokio::test]
async fn a_new_ticket_replaces_a_silent_session() {
    let store = Arc::new(FlakyStore::default());
    let mut it = Tickets::new().await;
    it.server = Server::with_store(store.clone());
    it.server.add("bob", "Bob").await;
    let mut bob = it.connect("bob");
    bob.send(login("bob", &it.sign(&it.ticket("bob")))).await;
    bob.send(connect_response()).await;
    go_on(&mut bob).await;

    let new = login("bob", &it.sign(&it.ticket("bob")));
    it.server.wait(4);
    assert!(bob.send(new.clone()).await.is_empty(), "not silent yet");
    it.server.wait(5);
    let used = it.sign(&it.ticket("bob"));
    assert!(!it.is_refused("bob", &used).await);
    let forged = TicketKey::generate().unwrap().sign(&it.ticket("bob"));
    let others = [
        login("bob", &used),
        login("bob", &forged.unwrap()),
        login("ann", &it.sign(&it.ticket("ann"))),
    ];
    for other in others {
        assert!(bob.send(other).await.is_empty());
    }
    store.failing.store(true, Ordering::Relaxed);
    assert!(bob.send(new.clone()).await.is_empty());
    store.failing.store(false, Ordering::Relaxed);
    let ready = bob.send(message(ENTER_WORLD_REQUEST, &[])).await;
    assert!(!ready.is_empty(), "the session goes on");

    it.server.wait(5);
    let request = bob.sealer.seal(&new);
    let answer = bob.conn.handle_datagram(&request).await;
    assert_eq!(answer.len(), 1);
    assert_eq!(bob.conn.handle_datagram(&request).await, answer);
    bob.sealer.receive(&answer[0]);
    bob.send(connect_response()).await;
    go_on(&mut bob).await;
}

/// As with a password. But nobody knows one for it.
#[tokio::test]
async fn a_ticket_can_make_a_new_account() {
    let it = Tickets::new().await;
    assert!(!it.is_refused("new", &it.sign(&it.ticket("new"))).await);
    let account = it.server.store.get_account("new").await.unwrap().unwrap();
    assert!(account.password_hash.starts_with("$argon2id$"));

    let mut other = it.connect("new");
    other.send(login_request("new")).await;
    let told = other.send(connect_response()).await;
    assert_eq!(opcodes(&told), [BOOTED], "the password is wrong");
}

#[tokio::test]
async fn banned_accounts_stay_out() {
    let store = MemoryStore::new();
    let mut it = Tickets::new().await;
    it.server = Server::with_store(Arc::new(store.clone()));
    for account in ["bob", "staff"] {
        register(&store, account).await;
    }
    store.set_role("staff", Role::Moderator).unwrap();
    let ban = Record {
        at: it.server.now(),
        moderator_account: "staff".into(),
        moderator: "Staff".into(),
        action: Action::Ban,
        account: "bob".into(),
        character: "Bob".into(),
        until: None,
        reason: String::new(),
    };
    assert!(store.moderate(Role::Moderator, &ban).await.unwrap());

    let mut bob = it.connect("bob");
    let told = bob.send(login("bob", &it.sign(&it.ticket("bob")))).await;
    assert_eq!(opcodes(&told), [0xF7C1], "Login_AccountBanned");
    assert!(bob.conn.is_over());
}

/// The client can send the same ticket again once the store works.
#[tokio::test]
async fn a_failing_store_does_not_use_the_ticket_up() {
    let store = Arc::new(FlakyStore::default());
    let mut it = Tickets::new().await;
    it.server = Server::with_store(store.clone());
    let ticket = it.sign(&it.ticket("bob"));
    let mut bob = it.connect("bob");
    store.failing.store(true, Ordering::Relaxed);
    assert!(bob.send(login("bob", &ticket)).await.is_empty());
    store.failing.store(false, Ordering::Relaxed);
    assert!(!it.is_refused("bob", &ticket).await);
}

#[tokio::test]
async fn passwords_still_work() {
    let it = Tickets::new().await;
    let mut bob = it.connect("bob");
    bob.log_in().await;
    bob.start().await;
}
