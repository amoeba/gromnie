//! Finds out which login is from the client, on a host with one port.
//!
//! Anyone can send a login that seems to come from a player's address. Until
//! the client uses the keys that it got in the answer, each login gets a
//! connection of its own, so that none gets in the way of another.

use std::collections::VecDeque;

use crate::Connection;
use crate::protocol::parse_login_request;

/// How many logins from an address can be answered at once. The oldest makes
/// room for a new one.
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
            for connection in &mut self.logins {
                if connection.is_logged_in_as(&login) && !connection.is_over() {
                    return connection.handle_datagram(datagram).await;
                }
            }
            let mut connection = (self.connect)();
            let answer = connection.handle_datagram(datagram).await;
            if connection.is_logged_in_as(&login) {
                if self.logins.len() == MAX_LOGINS {
                    self.logins.pop_front();
                }
                self.logins.push_back(connection);
            }
            return answer;
        }
        for index in 0..self.logins.len() {
            let answer = self.logins[index].handle_datagram(datagram).await;
            if self.logins[index].trusts_sender() {
                self.done = self.logins.remove(index);
                self.logins.clear();
                return answer;
            }
        }
        Vec::new()
    }

    /// The client's connection, once it's clear which one that is.
    pub fn take_connection(&mut self) -> Option<Connection> {
        self.done.take()
    }
}
