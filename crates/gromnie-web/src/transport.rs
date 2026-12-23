use std::cell::RefCell;
use std::collections::HashMap;
use std::future::poll_fn;
use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::lock::Mutex;
use futures_util::{SinkExt, Stream, StreamExt};
use send_wrapper::SendWrapper;
use wasm_bindgen::prelude::*;

use gromnie_client::client::ServerInfo;
use gromnie_client::transport::{ClientTransport, TransportChannel, TransportFuture};
use wisp_mux::packet::StreamType;
use wisp_mux::stream::MuxStream;
use wisp_mux::ws::Payload;

use crate::{BrowserWispTransportWrite, ClientState};

pub(crate) type NetLogCallback = Rc<RefCell<Option<js_sys::Function>>>;

pub(crate) fn format_net_entry(dir: &str, channel: &str, bytes: &[u8]) -> String {
    if bytes.len() >= 8 {
        let seq = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let flags = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let hex = gromnie_wisp::hex_preview(bytes, 32);
        let ellipsis = if bytes.len() > 32 { " ..." } else { "" };
        format!(
            "[{}] {} seq={} flags=0x{:08X} len={} | {}{}",
            dir,
            channel,
            seq,
            flags,
            bytes.len(),
            hex,
            ellipsis
        )
    } else {
        let hex = gromnie_wisp::hex_preview(bytes, usize::MAX);
        format!("[{}] {} len={} | {}", dir, channel, bytes.len(), hex)
    }
}

/// Poll for an item from any of the streams, and remove the ones that have
/// closed. Yields `None` once they all have.
///
/// The streams stay in the map, so giving up on a wait doesn't close them.
fn poll_any<K, S: Stream + Unpin>(
    streams: &mut HashMap<K, S>,
    cx: &mut Context<'_>,
) -> Poll<Option<S::Item>> {
    let mut item = None;
    streams.retain(|_, stream| {
        if item.is_some() {
            return true;
        }
        match stream.poll_next_unpin(cx) {
            Poll::Ready(Some(next)) => {
                item = Some(next);
                true
            }
            Poll::Ready(None) => false,
            Poll::Pending => true,
        }
    });
    if item.is_some() || streams.is_empty() {
        Poll::Ready(item)
    } else {
        Poll::Pending
    }
}

pub struct WispUdpTransport {
    state: SendWrapper<Arc<Mutex<ClientState>>>,
    streams: SendWrapper<HashMap<TransportChannel, MuxStream<BrowserWispTransportWrite>>>,
    net_log: SendWrapper<NetLogCallback>,
}

impl WispUdpTransport {
    pub(crate) fn new(
        state: Arc<Mutex<ClientState>>,
        stream: MuxStream<BrowserWispTransportWrite>,
        net_log: NetLogCallback,
    ) -> Self {
        let mut streams = HashMap::new();
        streams.insert(TransportChannel::Login, stream);
        Self {
            state: SendWrapper::new(state),
            streams: SendWrapper::new(streams),
            net_log: SendWrapper::new(net_log),
        }
    }

    fn log_send(&self, channel: TransportChannel, bytes: &[u8]) {
        if let Some(cb) = self.net_log.borrow().as_ref() {
            let ch = match channel {
                TransportChannel::Login => "Login",
                TransportChannel::World => "World",
            };
            let msg = format_net_entry("TX", ch, bytes);
            cb.call1(&JsValue::NULL, &msg.into()).ok();
        }
    }

    async fn ensure_stream(
        &mut self,
        server: &ServerInfo,
        channel: TransportChannel,
    ) -> Result<(), std::io::Error> {
        if self.streams.contains_key(&channel) {
            return Ok(());
        }

        let port = match channel {
            TransportChannel::Login => server.login_port,
            TransportChannel::World => server.world_port,
        };

        let state = self.state.lock().await;
        let mux = state.mux.as_ref().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotConnected, "WISP not connected")
        })?;

        let stream = mux
            .new_stream(StreamType::Udp, server.host.clone(), port)
            .await
            .map_err(std::io::Error::other)?;

        self.streams.insert(channel, stream);
        Ok(())
    }
}

impl ClientTransport for WispUdpTransport {
    fn send<'a>(
        &'a mut self,
        server: &'a ServerInfo,
        channel: TransportChannel,
        bytes: Vec<u8>,
    ) -> TransportFuture<'a, ()> {
        Box::pin(async move {
            self.log_send(channel, &bytes);
            self.ensure_stream(server, channel).await?;
            let stream = self.streams.get_mut(&channel).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "Stream not found")
            })?;
            stream
                .send(Payload::from(bytes))
                .await
                .map_err(std::io::Error::other)
        })
    }

    fn recv<'a>(&'a mut self, buf: &'a mut [u8]) -> TransportFuture<'a, (usize, SocketAddr)> {
        Box::pin(async move {
            if self.streams.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "No streams available",
                ));
            }

            match poll_fn(|cx| poll_any(&mut self.streams, cx)).await {
                Some(Ok(payload)) => {
                    let data: Vec<u8> = payload.into();
                    let len = std::cmp::min(data.len(), buf.len());
                    buf[..len].copy_from_slice(&data[..len]);
                    let addr: SocketAddr = "0.0.0.0:0".parse().unwrap();
                    Ok((len, addr))
                }
                Some(Err(e)) => Err(std::io::Error::other(format!("{}", e))),
                None => Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "All streams closed",
                )),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc;
    use futures_util::task::noop_waker;

    fn poll(streams: &mut HashMap<&str, mpsc::UnboundedReceiver<u8>>) -> Poll<Option<u8>> {
        poll_any(streams, &mut Context::from_waker(&noop_waker()))
    }

    #[test]
    fn streams_stay_open_while_waiting() {
        let (login_tx, login) = mpsc::unbounded();
        let (world_tx, world) = mpsc::unbounded();
        let mut streams = HashMap::from([("login", login), ("world", world)]);

        assert_eq!(poll(&mut streams), Poll::Pending);

        world_tx.unbounded_send(1).unwrap();
        assert_eq!(poll(&mut streams), Poll::Ready(Some(1)));
        login_tx.unbounded_send(2).unwrap();
        assert_eq!(poll(&mut streams), Poll::Ready(Some(2)));
    }

    #[test]
    fn closed_streams_are_removed() {
        let (login_tx, login) = mpsc::unbounded::<u8>();
        let (world_tx, world) = mpsc::unbounded();
        let mut streams = HashMap::from([("login", login), ("world", world)]);

        drop(login_tx);
        assert_eq!(poll(&mut streams), Poll::Pending);
        assert!(!streams.contains_key("login"));

        drop(world_tx);
        assert_eq!(poll(&mut streams), Poll::Ready(None));
    }
}
