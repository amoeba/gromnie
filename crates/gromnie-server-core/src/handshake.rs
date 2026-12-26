//! Finds out which login is from the client, on a host with one port.
//!
//! Anyone can send a login that seems to come from a player's address. Until
//! the client uses the keys that it got in the answer, each login gets a
//! connection of its own, so that none gets in the way of another.

use std::collections::VecDeque;

use crate::Connection;
use crate::protocol::parse_login_request;

/// How many logins from an address can be answered at once. The oldest makes
/// room for a new one, but those that were refused go first. They're only kept
/// to answer repeats, and to see that the client knows.
pub const MAX_LOGINS: usize = 64;

pub struct Handshake {
    connect: Box<dyn Fn() -> Connection>,
    logins: VecDeque<Connection>,
    done: Option<Connection>,
}

impl Handshake {
    /// `connect` starts a connection for a login.
    pub fn new(connect: impl Fn() -> Connection + 'static) -> Self {
        Self {
            connect: Box::new(connect),
            logins: VecDeque::new(),
            done: None,
        }
    }

    /// Handle one inbound datagram, and return the ones to send back. Check
    /// `take_connection` afterwards.
    pub async fn handle_datagram(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        if let Some(login) = parse_login_request(datagram) {
            self.logins.retain(|connection| !connection.is_over());
            for connection in &mut self.logins {
                if connection.is_logged_in_as(&login) {
                    return connection.handle_datagram(datagram).await;
                }
            }
            let mut connection = (self.connect)();
            let mut answer = connection.handle_datagram(datagram).await;
            if connection.is_logged_in_as(&login) {
                if self.logins.len() == MAX_LOGINS {
                    // Those that a moderator ended make room first. Tell them
                    // now, as they won't be there to answer later.
                    for ended in &mut self.logins {
                        answer.extend(ended.follow_order());
                    }
                    self.logins.retain(|connection| !connection.is_over());
                }
                self.logins.push_back(connection);
                if self.logins.len() > MAX_LOGINS {
                    let refused = self.logins.iter().position(Connection::is_refused);
                    self.logins.remove(refused.unwrap_or(0));
                }
            }
            return answer;
        }
        let mut answers = Vec::new();
        let mut index = 0;
        while let Some(connection) = self.logins.get_mut(index) {
            // A moderator may have ended it. Then this is what the client is
            // told, whoever the datagram is from.
            answers.extend(connection.handle_datagram(datagram).await);
            if connection.trusts_sender() {
                self.done = self.logins.remove(index);
                self.logins.clear();
            } else if connection.is_over() {
                self.logins.remove(index);
            } else {
                index += 1;
            }
        }
        answers
    }

    /// The client's connection, once it's clear which one that is.
    pub fn take_connection(&mut self) -> Option<Connection> {
        self.done.take()
    }
}
