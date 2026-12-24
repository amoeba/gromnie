use asheron_rs::network::FRAGMENT_CHUNK_SIZE;

/// A message that's still missing fragments.
///
/// `asheron_rs::network::Fragment` tracks received chunks in a process-wide map
/// keyed only by sequence, so clients in the same process lose each other's
/// messages. This keeps that state with the client that owns it.
pub(crate) struct PendingMessage {
    data: Vec<u8>,
    received: Vec<bool>,
}

impl PendingMessage {
    pub(crate) fn new(count: u16) -> Self {
        Self {
            data: vec![0; count as usize * FRAGMENT_CHUNK_SIZE],
            received: vec![false; count as usize],
        }
    }

    /// Adds a fragment's data, ignoring it if it doesn't fit in the message.
    pub(crate) fn add(&mut self, index: usize, data: &[u8]) {
        let start = index * FRAGMENT_CHUNK_SIZE;
        if let Some(received) = self.received.get_mut(index)
            && let Some(chunk) = self.data.get_mut(start..start + data.len())
        {
            chunk.copy_from_slice(data);
            *received = true;
        }
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.received.iter().all(|&received| received)
    }

    /// The message's chunks, zero-padded to a whole number of chunks. Message
    /// parsers know their own length.
    pub(crate) fn into_data(self) -> Vec<u8> {
        self.data
    }
}
