// Protocol constants used throughout the client module

pub const PACKET_HEADER_SIZE: usize = 20;
pub const CHECKSUM_OFFSET: usize = 8;
pub const CHECKSUM_PLACEHOLDER: u32 = 0xbadd70dd;
pub const FRAGMENT_HEADER_SIZE: usize = 16; // sequence(4) + id(4) + count(2) + size(2) + index(2) + group(2)
// Retail limits: the most data in one fragment, and the most bytes after a packet's header
pub const FRAGMENT_CHUNK_SIZE: usize = 448;
pub const MAX_PACKET_BODY_SIZE: usize = FRAGMENT_HEADER_SIZE + FRAGMENT_CHUNK_SIZE;

// How often retail clients repeat the ConnectResponse until the server answers it.
// ClientNet::ProcessConnection in amoeba/acclient-source-split compares with 0.333333333
// seconds. In captures from January 2017, the median time between two of them is 0.337.
pub const CONNECT_RESPONSE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(333);

// UI delay for connection flow to make progress visible (1 second)
pub const UI_DELAY_MS: u64 = 1000;
