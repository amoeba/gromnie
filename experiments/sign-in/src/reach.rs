//! Finds out whether a server is at the address that it says.

use std::{net::IpAddr, time::Duration};

use atproto_identity::egress::non_public_range;
use gromnie_server_sheets::{Challenge, PublicKey};
use tokio::{
    net::{UdpSocket, lookup_host},
    time::{Instant, timeout, timeout_at},
};

const LOOKUP_TIME: Duration = Duration::from_secs(5);
/// Datagrams can get lost, so it asks again after this long.
const ANSWER_TIME: Duration = Duration::from_secs(1);
const TRIES: usize = 5;
/// An answer is shorter.
const MAX_ANSWER: usize = 256;

/// Ask the server at this address to sign something with `key`. Fails with what to tell its
/// operator. Unless `allow_private`, this only asks public addresses: anyone can choose one.
pub async fn challenge(
    host: &str,
    port: u16,
    key: &PublicKey,
    allow_private: bool,
) -> Result<(), String> {
    let found = timeout(LOOKUP_TIME, lookup_host((host, port))).await;
    let Ok(Ok(found)) = found else {
        return Err(format!("there's no address for {host}"));
    };
    let is_allowed = |ip: IpAddr| ip.is_ipv4() && (allow_private || non_public_range(ip).is_none());
    let address = found.into_iter().find(|it| is_allowed(it.ip()));
    let address = address.ok_or(format!("{host} has no public IPv4 address"))?;

    let failed = |err: std::io::Error| format!("couldn't ask {address}: {err}");
    let socket = UdpSocket::bind("0.0.0.0:0").await.map_err(failed)?;
    let challenge = Challenge::new(rand::random());
    let mut buffer = [0; MAX_ANSWER];
    for _ in 0..TRIES {
        // Some systems say here that the last one was refused, so try again.
        let _ = socket.send_to(&challenge.question(), address).await;
        let until = Instant::now() + ANSWER_TIME;
        // From wherever: only what's at the address got the random bytes.
        while let Ok(received) = timeout_at(until, socket.recv_from(&mut buffer)).await {
            match received {
                Ok((length, _)) if challenge.is_answer(&buffer[..length], key) => return Ok(()),
                Ok(_) => {}
                Err(_) => {
                    tokio::time::sleep_until(until).await;
                    break;
                }
            }
        }
    }
    Err(format!(
        "your server didn't answer at {address} (UDP). Is the port open, and forwarded to this computer?"
    ))
}

#[cfg(test)]
mod tests {
    use gromnie_server_sheets::Key;

    use super::*;

    /// Such as from the internal address of a server that runs on the same computer. That it
    /// knows the random bytes shows that they arrived there.
    #[tokio::test]
    async fn answers_can_come_from_another_address() {
        let asked = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = asked.local_addr().unwrap().port();
        let key = Key::generate().unwrap();
        let public = key.public().unwrap();
        tokio::spawn(async move {
            let mut buffer = [0; MAX_ANSWER];
            let (length, from) = asked.recv_from(&mut buffer).await.unwrap();
            let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            other.send_to(b"something else", from).await.unwrap();
            let answer = key.answer(&buffer[..length]).unwrap();
            other.send_to(&answer, from).await.unwrap();
        });
        challenge("127.0.0.1", port, &public, true).await.unwrap();
    }

    /// Anyone could have the site send datagrams around its own network.
    #[tokio::test]
    async fn private_addresses_are_not_asked() {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let key = Key::generate().unwrap().public().unwrap();
        for host in ["127.0.0.1", "localhost", "10.0.0.1", "169.254.169.254"] {
            let why = challenge(host, port, &key, false).await.unwrap_err();
            assert!(why.contains("no public"), "{why}");
        }
        assert!(socket.try_recv(&mut [0; 9]).is_err());
    }
}
