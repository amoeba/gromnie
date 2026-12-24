//! The WebSocket between a client's worker invocation and the world. Each binary
//! message is one datagram.

use worker::js_sys::Reflect;
use worker::wasm_bindgen::JsValue;
use worker::ws_events::MessageEvent;
use worker::{Error, Result, WebSocket};

/// Accept either end of the WebSocket.
pub(crate) fn accept(socket: &WebSocket) -> Result<()> {
    // The default is `Blob`, which `worker` can't read.
    let binary_type = JsValue::from_str("arraybuffer");
    Reflect::set(socket.as_ref(), &"binaryType".into(), &binary_type)?;
    socket.accept()
}

pub(crate) fn datagram(message: &MessageEvent) -> Result<Vec<u8>> {
    message
        .bytes()
        .ok_or_else(|| Error::RustError("received a message that isn't binary".into()))
}
