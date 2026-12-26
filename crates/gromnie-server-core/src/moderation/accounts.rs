//! The accounts that are logged in, whether or not they're in the world.
//!
//! An account can have several connections. What moderators do has to reach all
//! of them, so each has an entry here from before its sanctions are loaded until
//! it's dropped.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

use super::Sanction;
use crate::throttle::Throttle;

/// How often a moderator can use commands: this many times at once, and then
/// once per interval, in seconds.
const COMMANDS: (u32, f64) = (20, 3.0);
/// The same for an account that reports others.
const REPORTS: (u32, f64) = (3, 300.0);
/// The same for an account that uses the channels for staff. Each use reads the
/// role of everyone who listens.
const STAFF_CHANNELS: (u32, f64) = (20, 3.0);

pub(crate) struct Accounts {
    state: Mutex<State>,
}

struct State {
    /// By token.
    entries: BTreeMap<u64, Entry>,
    last_token: u64,
    commands: Throttle,
    reports: Throttle,
    staff_channels: Throttle,
}

struct Entry {
    account: String,
    gag: Option<Sanction>,
    /// Whether a moderator changed `gag` since this was added. What was loaded
    /// from the store may be older than that.
    is_gag_current: bool,
    order: Option<Order>,
    notify: Arc<Notify>,
}

/// Something that a connection has to do because of a moderator.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Order {
    /// End, and tell the client this.
    End(String),
    /// Tell the player whether they can talk.
    GagChanged,
}

impl Default for Accounts {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                entries: BTreeMap::new(),
                last_token: 0,
                commands: Throttle::new(COMMANDS.0, COMMANDS.1),
                reports: Throttle::new(REPORTS.0, REPORTS.1),
                staff_channels: Throttle::new(STAFF_CHANNELS.0, STAFF_CHANNELS.1),
            }),
        }
    }
}

impl Accounts {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Add a connection of `account`, until the returned guard is dropped.
    pub(crate) fn log_in(self: &Arc<Self>, account: &str) -> Login {
        let notify = Arc::new(Notify::new());
        let mut state = self.lock();
        state.last_token += 1;
        let token = state.last_token;
        state.entries.insert(
            token,
            Entry {
                account: account.into(),
                gag: None,
                is_gag_current: false,
                order: None,
                notify: notify.clone(),
            },
        );
        Login {
            accounts: self.clone(),
            token,
            notify,
        }
    }

    pub(crate) fn is_logged_in(&self, account: &str) -> bool {
        let state = self.lock();
        state.entries.values().any(|entry| entry.account == account)
    }

    pub(crate) fn is_gagged(&self, account: &str, now: f64) -> bool {
        let state = self.lock();
        let mut entries = state.entries.values();
        entries.any(|e| e.account == account && e.gag.as_ref().is_some_and(|g| g.is_active(now)))
    }

    /// End every connection of `account`, and tell the clients why.
    pub(crate) fn boot(&self, account: &str, text: &str) {
        let mut state = self.lock();
        for entry in state.of(account) {
            entry.order(Order::End(text.into()));
        }
    }

    /// Change whether `account` can talk.
    pub(crate) fn set_gag(&self, account: &str, gag: Option<Sanction>) {
        let mut state = self.lock();
        for entry in state.of(account) {
            entry.gag = gag.clone();
            entry.is_gag_current = true;
            entry.order(Order::GagChanged);
        }
    }

    pub(crate) fn may_command(&self, now: f64, account: &str) -> bool {
        self.lock().commands.allow(now, account)
    }

    pub(crate) fn may_report(&self, now: f64, account: &str) -> bool {
        self.lock().reports.allow(now, account)
    }

    pub(crate) fn may_use_staff_channel(&self, now: f64, account: &str) -> bool {
        self.lock().staff_channels.allow(now, account)
    }
}

impl State {
    fn of(&mut self, account: &str) -> impl Iterator<Item = &mut Entry> {
        let entries = self.entries.values_mut();
        entries.filter(move |entry| entry.account == account)
    }
}

impl Entry {
    fn order(&mut self, order: Order) {
        // Nothing comes after the end.
        if !matches!(self.order, Some(Order::End(_))) {
            self.order = Some(order);
        }
        self.notify.notify_one();
    }
}

/// An account's connection.
pub(crate) struct Login {
    accounts: Arc<Accounts>,
    token: u64,
    notify: Arc<Notify>,
}

impl Login {
    /// Use the gag from the store, unless a moderator just changed it.
    pub(crate) fn set_stored_gag(&self, gag: Option<Sanction>) {
        if let Some(entry) = self.accounts.lock().entries.get_mut(&self.token)
            && !entry.is_gag_current
        {
            entry.gag = gag;
        }
    }

    /// The gag that keeps this account from talking now.
    pub(crate) fn gag(&self, now: f64) -> Option<Sanction> {
        let state = self.accounts.lock();
        let gag = state.entries.get(&self.token)?.gag.clone();
        gag.filter(|gag| gag.is_active(now))
    }

    /// Whether a moderator ended this connection and it doesn't know yet.
    pub(crate) fn is_ended(&self) -> bool {
        let state = self.accounts.lock();
        let entry = state.entries.get(&self.token);
        entry.is_none_or(|entry| matches!(entry.order, Some(Order::End(_))))
    }

    pub(crate) fn take_order(&self) -> Option<Order> {
        self.accounts
            .lock()
            .entries
            .get_mut(&self.token)?
            .order
            .take()
    }

    /// Wait until there may be an order. It's safe to cancel this.
    pub(crate) async fn wait(&self) {
        self.notify.notified().await;
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.accounts.lock().entries.remove(&self.token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gag(until: f64) -> Option<Sanction> {
        Some(Sanction {
            until: Some(until),
            reason: String::new(),
        })
    }

    #[test]
    fn a_stored_gag_does_not_undo_a_newer_decision() {
        let accounts = Arc::new(Accounts::default());
        let login = accounts.log_in("a");
        login.set_stored_gag(gag(10.0));
        assert!(login.gag(9.0).is_some() && login.gag(10.0).is_none());

        for (decision, stored) in [(None, gag(10.0)), (gag(10.0), None)] {
            // The store was read before a moderator changed it.
            let login = accounts.log_in("b");
            accounts.set_gag("b", decision.clone());
            login.set_stored_gag(stored);
            assert_eq!(login.gag(0.0), decision);
        }
    }

    #[test]
    fn orders_reach_every_connection_of_the_account_only() {
        let accounts = Arc::new(Accounts::default());
        let logins = ["a", "a", "b"].map(|account| accounts.log_in(account));
        accounts.boot("a", "Bye");
        accounts.set_gag("a", gag(10.0));
        let orders = logins.each_ref().map(Login::take_order);
        let end = Some(Order::End("Bye".into()));
        assert_eq!(orders, [end.clone(), end, None]);
        assert!(!accounts.is_gagged("b", 0.0));

        drop(logins);
        assert!(!accounts.is_logged_in("a"));
        assert!(accounts.lock().entries.is_empty());
    }
}
