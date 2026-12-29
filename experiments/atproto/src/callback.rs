//! Where a player's browser comes back to after they signed in.

use std::{collections::HashMap, time::Duration};

use anyhow::Result;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use url::Url;

/// How long a connection can take to send its request.
const PATIENCE: Duration = Duration::from_secs(2);

/// Wait for the player's browser to come back, with the `state` of this login.
pub async fn wait_for_callback(
    listener: &TcpListener,
    state: &str,
) -> Result<HashMap<String, String>> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut buffer = vec![0; 8192];
        let length = match timeout(PATIENCE, stream.read(&mut buffer)).await {
            Ok(Ok(length)) => length,
            // Idle or broken, so it isn't the one to wait for.
            _ => continue,
        };
        let query = parse(&buffer[..length])
            .filter(|query| query.get("state").is_some_and(|found| found == state));
        let (status, text) = match query {
            Some(_) => ("200 OK", "Done. You can close this page."),
            None => ("400 Bad Request", "This isn't the login that was started."),
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        // The browser may be gone already.
        let _ = timeout(PATIENCE, stream.write_all(answer.as_bytes())).await;
        if let Some(query) = query {
            return Ok(query);
        }
    }
}

fn parse(request: &[u8]) -> Option<HashMap<String, String>> {
    let request = String::from_utf8_lossy(request);
    let path = request.split_whitespace().nth(1)?;
    let url = Url::parse("http://localhost").ok()?.join(path).ok()?;
    (url.path() == "/callback").then(|| url.query_pairs().into_owned().collect())
}
