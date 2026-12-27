//! How large the futures are that hosts wait for. Whoever awaits one has all of it in
//! its own future, and debug builds also copy it on the stack. The tests nest so many
//! of them that a thread's 2 MB weren't enough on Windows.

#[allow(dead_code, reason = "each test crate uses its own part")]
mod common;

use common::*;

/// In bytes. Without boxes, two of them were 10 and 14 KB.
const MOST: usize = 512;

#[tokio::test]
async fn hosts_can_nest_the_futures_of_a_connection() {
    let server = Server::new();
    let mut player = server.connect("ari");
    let datagram = size_of_val(&player.conn.handle_datagram(&[]));
    let wake = size_of_val(&player.conn.wake());
    let push = size_of_val(&player.conn.next_push());
    let sizes = [datagram, wake, push];
    assert!(sizes.iter().all(|size| *size <= MOST), "{sizes:?}");
}
