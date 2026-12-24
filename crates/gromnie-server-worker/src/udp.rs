//! Inbound UDP socket with a fallback for runtimes that deliver each
//! datagram as a plain `Uint8Array` chunk rather than a `Datagram`
//! instance (the local `wrangler dev` runtime does).
//!
//! This is a local copy of the published `worker` crate's `UdpSocket`
//! with that fallback applied; behavior otherwise matches upstream.

use worker::js_sys::{Reflect, Uint8Array, futures::JsFuture};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::web_sys::{ReadableStreamDefaultReader, WritableStreamDefaultWriter};
use worker::worker_sys::Socket as RawSocket;
use worker::{Error, FromSocket, Result};

#[derive(Debug)]
pub struct UdpSocket {
    reader: ReadableStreamDefaultReader,
    writer: WritableStreamDefaultWriter,
    pending: Option<JsFuture>,
}

unsafe impl Send for UdpSocket {}
unsafe impl Sync for UdpSocket {}

impl FromSocket for UdpSocket {
    fn from_raw(
        socket: RawSocket,
    ) -> std::result::Result<Self, impl Into<Box<dyn std::error::Error>>> {
        if socket.protocol().as_deref() != Some("udp") {
            return Err(Error::RustError(
                "received a non-UDP socket in a UDP connect handler".into(),
            ));
        }
        let writer = socket.writable()?.get_writer()?;
        let reader = socket
            .readable()?
            .get_reader()
            .dyn_into()
            .map_err(|_| Error::RustError("the UDP socket has no default reader".into()))?;
        Ok(Self {
            reader,
            writer,
            pending: None,
        })
    }
}

impl UdpSocket {
    /// Receives one datagram, or `None` when the UDP flow has ended.
    pub async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        let result = self
            .pending
            .get_or_insert_with(|| JsFuture::from(self.reader.read()))
            .await;
        self.pending = None;
        let value = result?;

        let done = Reflect::get(&value, &JsValue::from_str("done"))?
            .as_bool()
            .unwrap_or(false);
        if done {
            return Ok(None);
        }

        let value = Reflect::get(&value, &JsValue::from_str("value"))?;
        // The local runtime delivers each datagram as a plain `Uint8Array`
        // chunk. Newer runtimes deliver a `Datagram` instance; accept both.
        if let Ok(datagram) = value.clone().dyn_into::<worker::worker_sys::Datagram>() {
            return Ok(Some(datagram.data().to_vec()));
        }
        let bytes: Uint8Array = value.dyn_into().map_err(|value| {
            Error::RustError(format!(
                "UDP stream returned a non-Datagram value: {value:?}"
            ))
        })?;
        Ok(Some(bytes.to_vec()))
    }

    /// Sends one datagram.
    ///
    /// The local runtime expects a plain `Uint8Array` chunk; newer runtimes
    /// accept a `Datagram` instance. Send a plain `Uint8Array`, which both
    /// runtimes accept.
    pub async fn send(&mut self, data: impl AsRef<[u8]>) -> Result<()> {
        let data = Uint8Array::from(data.as_ref());
        let value: JsValue = data.into();
        JsFuture::from(self.writer.write_with_chunk(&value)).await?;
        Ok(())
    }
}
