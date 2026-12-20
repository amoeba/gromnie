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

## Known discrepancies to be aware of

These differences between the current gromnie-server and the ground truth
have caused real "retail client never connects" failures:

1. **Password parsing**: ACE's `ReadString32L` reads UTF-16 chars;
   asheron-rs's `read_string32l` reads `u32 data length - 1` WINDOWS-1252 bytes
   after discarding the first packed-length byte. The gromnie parser in
   `core/src/protocol.rs` currently does neither exactly — it reads the u32
   as `_total`, treats the first byte as the length (no prefix discard,
   no >255 two-byte case), and accounts the account_to_login_as as a raw u32
   (should be a string). The net effect for a plain short password (e.g.
   `root`) is the correct answer, but longer passwords and non-empty
   `AccountToLoginAs` will mis-parse.
2. **Message order**: gromnie-server sends `ConnectRequest` +
   `DDDInterrogation` back-to-back and expects `DDD_RESPONSE_UP_TO_DATE`.
   ACE sends ConnectRequest → Client ConnectResponse → CharacterList +
   DDDInterrogation. The retail client's `ConnectResponse` is not handled by
   the current gromnie-server phases.
3. **Retail client behavior**: the real graphical client sends a sentinel
   "Thwarg-Launcher" ping (`acservertracker:jj9h26hcsggc`, NetAuthType=Account,
   no password) — the gromnie-server currently has special-case Pong handling
   for it; `AccountPassword` logins (e.g. `root`) follow the full handshake.
