//! Logging in with a signed ticket in place of a password.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::*;
use gromnie_server_core::moderation::{Action, Record, Role};
use gromnie_server_core::store::Store;
use gromnie_server_core::tickets::{Logins, MAX_SECONDS, Ticket, TicketChecker, TicketKey};

const BOOTED: u32 = 0xF7DC;
const REFUSED: &str = " because the login ticket isn't valid, has expired or was used before";
const NOT_LINKED: &str = " because the account name is taken, and isn't linked to your identity";
const NO_ACCOUNT: &str =
    " because this server has no account with that name. Create it with your launcher first";
const NO_PASSWORDS: &str =
    " because this server doesn't take passwords. Start the game with its launcher instead";
const HERE: &str = "play.example.org";
/// Who bob is.
const BOB: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const SOMEONE: &str = "did:web:someone.example.org";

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

/// Add an account that a ticket made.
async fn add_linked(store: &dyn Store, account: &str) {
    let added = store.create_linked_account(account, "hash", 0.0, BOB);
    assert!(added.await.unwrap());
}

struct Tickets {
    store: Arc<FlakyStore>,
    server: Server,
    key: TicketKey,
}

impl Tickets {
    /// A server that takes tickets, where bob has a character.
    async fn new() -> Self {
        let store = Arc::new(FlakyStore::default());
        let server = Server::with_store(store.clone());
        add_linked(&*store, "bob").await;
        server.add("bob", "Bob").await;
        let key = TicketKey::generate().unwrap();
        Self { store, server, key }
    }

    fn ticket(&self, account: &str) -> Ticket {
        self.ticket_of(BOB, account)
    }

    fn ticket_of(&self, did: &str, account: &str) -> Ticket {
        Ticket::new(HERE, account, did, self.server.now() as u64 + 60).unwrap()
    }

    fn sign(&self, ticket: &Ticket) -> String {
        self.key.sign(ticket).unwrap()
    }

    fn connect(&self, account: &str) -> Player {
        self.connect_to(account, true)
    }

    fn connect_to(&self, account: &str, passwords: bool) -> Player {
        let mut player = self.server.connect(account);
        let checker = TicketChecker::new(HERE, [self.key.public()]).unwrap();
        *player.conn = player.conn.with_logins(Logins {
            passwords,
            tickets: Some(Arc::new(checker)),
        });
        player
    }

    async fn is_refused(&self, account: &str, ticket: &str) -> bool {
        let why = self.refusal(account, ticket).await;
        assert!(why.is_none_or(|why| why == REFUSED), "{why:?}");
        why.is_some()
    }

    /// Why the server doesn't take a ticket.
    async fn refusal(&self, account: &str, ticket: &str) -> Option<&'static str> {
        let mut player = self.connect(account);
        player.send(login(account, ticket)).await;
        let told = player.send(connect_response()).await;
        for why in [REFUSED, NOT_LINKED, NO_ACCOUNT] {
            if told == [(BOOTED, string_bytes(why))] {
                assert!(player.conn.is_over());
                return Some(why);
            }
        }
        assert!(!opcodes(&told).contains(&BOOTED), "{told:?}");
        go_on(&mut player).await;
        None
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
    add_linked(&*it.store, "Ann").await;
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
    let expiring = |at| it.sign(&Ticket::new(HERE, "bob", BOB, at).unwrap());
    let elsewhere = Ticket::new("other.example.org", "bob", BOB, now + 60).unwrap();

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
    let it = Tickets::new().await;
    let store = &it.store;
    let ticket = it.sign(&it.ticket("bob"));
    let mut bob = it.connect("bob");
    bob.send(login("bob", &ticket)).await;

    it.server.wait(59);
    let unused = it.sign(&Ticket::new(HERE, "bob", BOB, it.server.now() as u64 + 1).unwrap());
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
    let it = Tickets::new().await;
    let store = &it.store;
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
        login("bob", &it.sign(&it.ticket_of(SOMEONE, "bob"))),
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
    let create = || it.sign(&it.ticket("new").creating());
    assert_eq!(it.refusal("new", &create()).await, None);
    assert_eq!(it.refusal("new", &create()).await, None, "it's theirs");
    assert_eq!(it.refusal("new", &it.sign(&it.ticket("new"))).await, None);
    let account = it.server.store.get_account("new").await.unwrap().unwrap();
    assert!(account.password_hash.starts_with("$argon2id$"));

    let mut other = it.connect("new");
    other.send(login_request("new")).await;
    let told = other.send(connect_response()).await;
    assert_eq!(opcodes(&told), [BOOTED], "the password is wrong");
}

/// Or a typo would.
#[tokio::test]
async fn a_ticket_to_play_makes_no_account() {
    let it = Tickets::new().await;
    let play = it.sign(&it.ticket("new"));
    assert_eq!(it.refusal("new", &play).await, Some(NO_ACCOUNT));
    assert!(it.store.get_account("new").await.unwrap().is_none());
    let create = it.sign(&it.ticket("new").creating());
    assert_eq!(it.refusal("new", &create).await, None);
    assert_eq!(it.refusal("new", &play).await, None, "not used up");
}

/// Whoever has the key can't get into other accounts.
#[tokio::test]
async fn a_ticket_is_only_for_linked_accounts() {
    let it = Tickets::new().await;
    it.server.add("ann", "Ann").await;
    let ticket = it.sign(&it.ticket("ann"));
    assert_eq!(it.refusal("ann", &ticket).await, Some(NOT_LINKED));
    let someone = it.sign(&it.ticket_of(SOMEONE, "bob"));
    assert_eq!(it.refusal("bob", &someone).await, Some(NOT_LINKED));
    let taken = it.sign(&it.ticket_of(SOMEONE, "bob").creating());
    assert_eq!(it.refusal("bob", &taken).await, Some(NOT_LINKED));

    let store = &it.store.inner;
    assert!(store.link_account("ann", BOB).unwrap());
    assert_eq!(it.refusal("ann", &ticket).await, None, "not used up");
    let mut ann = it.connect("ann");
    ann.log_in().await;
    ann.start().await;

    assert!(store.unlink_account("ann").unwrap());
    let ticket = it.sign(&it.ticket("ann"));
    assert_eq!(it.refusal("ann", &ticket).await, Some(NOT_LINKED));
}

/// Two can ask for the same new name at once.
#[tokio::test]
async fn a_new_account_is_for_whoever_was_first() {
    let it = Tickets::new().await;
    let [mine, theirs] = [BOB, SOMEONE].map(|did| it.sign(&it.ticket_of(did, "new").creating()));
    let mut slow = it.connect("new");
    let login = it.store.start_after(2, slow.send(login("new", &mine)));
    assert_eq!(it.refusal("new", &theirs).await, None);
    login.await;
    let told = slow.send(connect_response()).await;
    assert_eq!(told, [(BOOTED, string_bytes(NOT_LINKED))]);
}

#[tokio::test]
async fn a_server_can_do_without_passwords() {
    let it = Tickets::new().await;
    register(&*it.store, "ann").await;
    for account in ["ann", "new"] {
        let mut player = it.connect_to(account, false);
        player.send(login_request(account)).await;
        let told = player.send(connect_response()).await;
        assert_eq!(told, [(BOOTED, string_bytes(NO_PASSWORDS))]);
        assert!(player.conn.is_over());
    }
    assert!(it.store.get_account("new").await.unwrap().is_none());

    let mut bob = it.connect_to("bob", false);
    bob.send(login("bob", &it.sign(&it.ticket("bob")))).await;
    bob.send(connect_response()).await;
    go_on(&mut bob).await;
}

#[tokio::test]
async fn banned_accounts_stay_out() {
    let it = Tickets::new().await;
    let store = &it.store.inner;
    register(store, "staff").await;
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
    let it = Tickets::new().await;
    let store = &it.store;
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
    let mut ann = it.connect("ann");
    ann.log_in().await;
    ann.start().await;
}
