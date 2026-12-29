use std::time::Duration;

use gromnie_atproto_experiment::callback::wait_for_callback;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

async fn get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

/// Browsers open connections that they may never use.
#[tokio::test]
async fn only_the_right_login_is_accepted_even_if_a_connection_is_idle() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

    let requests = async {
        let wrong = get(port, "/callback?code=stolen&state=other").await;
        assert!(wrong.starts_with("HTTP/1.1 400"), "{wrong}");
        let icon = get(port, "/favicon.ico").await;
        assert!(icon.starts_with("HTTP/1.1 400"), "{icon}");
        let right = get(port, "/callback?code=a%2Bb&state=mine&iss=pds").await;
        assert!(right.starts_with("HTTP/1.1 200"), "{right}");
    };
    let both = async { tokio::join!(wait_for_callback(&listener, "mine"), requests).0 };
    let query = timeout(Duration::from_secs(10), both)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(query["code"], "a+b");
    assert_eq!(query["iss"], "pds");
}
