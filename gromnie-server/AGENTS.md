# Sources of ground truth — Asheron's Call protocol

Three sources are authoritative when it comes to how the retail Asheron's Call
client and the emulator wire protocol are defined. When in doubt (especially
while debugging a login/handshake mismatch against the real retail client),
check them in this order.

## 1. ACProtocol/protocol.xml — authoritative schema

Path: `$HOME/src/amoeba/asheron-rs/ACProtocol/protocol.xml`
(a git submodule of [amoeba/asheron-rs](https://github.com/amoeba/asheron-rs),
checked out with `git submodule update --init`)

This is THE reference for the wire format:
- packet layout (`PacketHeader`), packet flags
  (`LoginRequest = 0x00010000`, `ConnectResponse`, `ConnectRequest`, …)
- `LoginRequestHeader` (line ~5409):
  - `ClientVersion` : string (i16 length + data, padded to 4-byte alignment)
  - `Length`        : uint
  - `AuthType`      : NetAuthType — `0x00000001` = Account,
                    `0x00000002` = AccountPassword,
                    `0x40000002` = GlsTicket
  - `Flags`         : AuthFlags — `0x0` None, `0x1` EnableCrypto,
                    `0x2` AdminAccountOverride, `0x4` ExtraData
  - `Sequence`      : uint (also called `Timestamp` in ACE)
  - `Account`       : string
  - `AccountToLoginAs` : string (admin-only; empty for ordinary clients)
  - switch on `AuthType`:
    - `0x02` AccountPassword → `Password` : WString
    - `0x40000002` GlsTicket → `GlsTicket` : string
- `string`: i16 length (or i32 if length == -1), data, padded to 4-byte alignment
- `WString`: custom 32-bit-length wire format (`read_string32l` /
  `write_string32l` in asheron-rs) — u32 data length, then a packed length
  (1 byte if < 128, 2 bytes with the high bit set otherwise), then data
- `ConnectRequestHeader` (line ~5445):
  - `ServerTime`: double, `Cookie`: ulong, `NetID`: int,
    `OutgoingSeed`: uint, `IncomingSeed`: uint, `Unknown`: DWORD
- See also the `Enums` section (NetAuthType, AuthFlags, PacketHeaderFlags,
  S2CMessage/C2S packet flags) for handshake-related enums.

## 2. asheron-rs — generated Rust from protocol.xml

Path: `$HOME/src/amoeba/asheron-rs/` (clone of
[amoeba/asheron-rs](https://github.com/amoeba/asheron-rs), submodule
`ACProtocol` required)

Generated Rust code derived from protocol.xml. Reuse these instead of
hand-rolling wire format:
- `crates/asheron-rs/src/generated/types/mod.rs` — `LoginRequestHeader`
  reader (line ~3272) and `LoginRequestHeaderType2`/`Type40000002`.
  - Type2 (AccountPassword) reads the password with `read_string32l(reader, false)`
  - Type40000002 (GlsTicket) reads `gls_ticket` with `read_string`
- `crates/asheron-rs/src/network/packet_parser.rs` — C2S packet parsing
  (fragments, headers, `BlobFragments`).
- `crates/asheron-rs/src/readers/mod.rs` — primitive readers:
  `read_string` (i16 length + data, padded to 4), `read_wstring` (UTF-16,
  packed 1–2 byte length) and `read_string32l` (u32 data length + packed
  length prefix + WINDOWS-1252 data, used for the password).

## 3. ACE (acemulator/ACE) — reference server implementation

Path: `/tmp/ace-src` (or clone of
[acemulator/ACE](https://github.com/acemulator/ACE))

The reference Asheron's Call server — useful for behavior parity, not for
protocol exactness. Key files:
- `Source/ACE.Server/Network/Packets/PacketOutboundConnectRequest.cs` — the exact
  ConnectRequest payload (double serverTime, ulong cookie, uint clientId, uint
  outgoing seed, uint incoming seed, uint padding).
- `Source/ACE.Server/Network/Packets/PacketInboundLoginRequest.cs` —
  parses the inbound login request (see "known discrepancies" below).
- `Source/ACE.Server/Network/Extensions/BinaryReaderExtensions.cs` —
  `ReadString16L` (ushort length + data, padded to 4 incl. the 2-byte length)
  and `ReadString32L` (uint data length, packed 1–2 byte length prefix, then
  UTF-16 chars — note this differs from asheron-rs below).
- `Source/ACE.Server/Network/Handlers/AuthenticationHandler.cs` — the real
  handshake flow:
  1. Send `ConnectRequest` as soon as the login request parses.
  2. If `NetAuthType < AccountPassword` (i.e. no password):
     - sentinel account `acservertracker:jj9h26hcsggc` (Thwarg-Launcher ping)
       → send `GameMessageCharacterError(ServerCrash1)` ("Pong") and close;
     - anything else → send `GameMessageCharacterError(AccountInvalid)` and close.
  3. For AccountPassword: verify the password (with auto-account-creation and
     banned/in-use checks), set the session to `AuthConnectResponse`.
  4. On the client's `ConnectResponse` packet, send
     `GameMessageCharacterList` + `GameMessageServerName` +
     `GameMessageDDDInterrogation` (character list first).

## 4. Mag-ACClient (Mag-nus/Mag-ACClient) — reference client implementation

Path: `$HOME/src/amoeba/Mag-ACClient` (clone of
[Mag-nus/Mag-ACClient](https://github.com/Mag-nus/Mag-ACClient))

A C# client for ACE servers, built on ACE's libraries (`Source/ACE.*`), with
docs describing what the retail client actually does on the wire. Key files:
- `Source/ACE.Networking/Client/Protocol/ClientProtocol.cs` — the client's
  handshake: `HandleConnectRequest` (the retail client requires
  `packet.Sequence == 0`, a plain (unencrypted) checksum and no Retransmission
  flag — anything else is dropped), `SendConnectResponse` (cookie-only 8-byte
  payload sent to the **second** port, resent every 0.333 s until the first
  real packet arrives), `ConnectRequestHeader.Read` (cookie, netId, seeds,
  server time).
- `Source/ACE.Networking/Common/Packets/ConnectRequestHeader.cs` — exact
  ConnectRequest byte layout (double ServerTime, ulong Cookie, uint NetId,
  uint ServerSeed, uint ClientSeed, uint Unknown).
- `docs/ACE.Networking.md` — the retail client's login flow in detail.
- `Source/Mag-ACClient.Core/Networking/ClientSession.cs` — walking from
  connecting through the character list into the world.

## Known discrepancies to be aware of

These differences between the current gromnie-server and the ground truth
have caused real "retail client never connects" failures:

1. **Password parsing**: ACE's `ReadString32L` reads UTF-16 chars;
   asheron-rs's `read_string32l` reads `u32 data length - 1` WINDOWS-1252 bytes
   after discarding the first packed-length byte. The gromnie parser in
   `core/src/protocol.rs` uses asheron-rs's `read_string32l` (with a
   regression test for a captured retail datagram in
   `core/tests/parse_login_request.rs`), matching the wire format the retail
   client actually sends — though note the ACE server reads UTF-16, so
   accented or wide-character passwords may still differ between the two.
2. **Message order**: gromnie-server (as of the ACE-matching handshake work)
   sends `ConnectRequest` only on login, then on the client's `ConnectResponse`
   sends `CharacterList` + `DDDInterrogation` — matching ACE. The earlier
   single-shot `ConnectRequest + DDDInterrogation` flow is gone.
3. **Retail client behavior**: the real graphical client sends a sentinel
   "Thwarg-Launcher" ping (`acservertracker:jj9h26hcsggc`, NetAuthType=Account,
   no password) — the gromnie-server currently has special-case Pong handling
   for it; `AccountPassword` logins (e.g. `root`) follow the full handshake.

## Boundaries

Who owns what across the stack:

- **asheron-rs** owns the wire protocol: packet/message *definitions* and
  parsing/serialization primitives. The core protocol module (`core/src/protocol.rs`)
  adapts those to the server's needs — checksum computation, legacy/compatibility
  parsing paths, and game-flow helpers — and is the only code allowed to bridge
  protocol knowledge and flow control. Do not re-implement protocol logic in
  hosts, test-client, or storage.
- **gromnie-server core** owns the login/game flow state machine and
  per-connection state: it decides which messages to send when, and tracks
  each connection's progress through the handshake and the game. It is a
  small module tree (`core/src/connection/`): `mod.rs` is the orchestration
  and `Connection` itself, `state.rs` the internal phase machine and scratch
  state, `builders.rs` the S2C packet builders, `training.rs` the
  experience/attribute/vital flow (thin wiring over `core/src/experience.rs`),
  and `game_actions.rs` the ordered-game-action handlers (chat/emote/teleport/
  chargen/training dispatch).
- **`core/src/experience.rs`** owns character game-domain state: levels,
  attribute/vital training, and the leveling/training math.
- **store is persistence, not game rules**: it persists accounts, characters,
  and world info/stats (as JSON or rows) and returns them. It must not encode
  protocol or gameplay logic.
- **hosts** (the `local` binary and the Cloudflare `worker`) are glue only:
  they wire a transport to the core and pick a `Store` adapter. They must not
  re-implement protocol parsing.

The three store backends — `memory` (built in), SQLite (`storage` crate), and
D1 (`worker`) — are adapters behind the `Store` trait in `core/src/store.rs`.
