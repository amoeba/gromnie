# gromnie-server — prototype Cloudflare inbound UDP AC server

Goal: prove an **asheron/gromnie client can log in to an AC-game-server-core
running on Cloudflare's inbound UDP support** (Spectrum-style UDP
`connect` triggers on Workers, public beta 2026-12-16).

## Protocol (as observed in gromnie client, asheron-rs 0.2.0)

Flow after client sends `LoginRequest` (flags LOGIN_REQUEST 0x10000, payload
CustomLoginRequest):

1. **LoginRequest** (client→server): 20-byte header + CustomLoginRequest:
   client_version string (i16 len+data), length u32, login_type u32
   (0x2 AdminAccountOverride), unknown u32 (0), timestamp i32,
   account string, account_to_login_as u32 (0), password (C# packed format).
2. **ConnectRequest** (server→client): flags CONNECT_REQUEST 0x40000,
   payload = ConnectRequestHeader { server_time f64, cookie u64, net_id i32,
   outgoing_seed u32, incoming_seed u32, unknown u32 }.
   Client stores cookie / net_id (session) / iteration (table) from header.
3. **ConnectResponse** (client→world port 9001): flags CONNECT_RESPONSE 0x80000,
   payload u64 cookie — client **ignores** errors when sending this; it does not
   block. (Note: a single Spectrum port can't serve both 9000/9001; the
   ConnectResponse send will fail silently — acceptable for the prototype.)
4. **DDDInterrogationMessage** (server→client): S2C message, BLOB_FRAGMENTS
   packet. Client replies DDD_RESPONSE_UP_TO_DATE (12 bytes: opcode 0xF7E6,
   language 1, empty iteration list count 0) as a GameAction fragment.
5. **LoginLoginCharacterSet** (server→client): S2C message, status u32,
   characters (PackableList<CharacterIdentity>), deleted_characters,
   num_allowed_characters u32, account string, use_turbine_chat bool,
   has_throneof_destiny bool. Client transitions to CharacterSelect.
6. **LoginSendEnterWorldRequest** (client→server): GameAction fragment with
   opcode 0xF7C8 + empty payload.
7. **LoginEnterGameServerReady** (server→client): opcode 0xF7DF, empty payload.
8. **LoginSendEnterWorld** (client→server): GameAction fragment with opcode
   0xF657 + ObjectId + account string.
9. **LoginWorldInfo** (server→client): opcode 0xF7E1 — connections,
   max_connections, world_name. **LoginCreatePlayer** (server→client): opcode
   0xF746 + ObjectId. **MovementPositionEvent** (server→client): opcode
   0xF748 + ObjectId + PositionPack (origin at landcell 0, spawn at 0,0,0).
   Client emits LoginSucceeded and enters InWorld.
10. Client then sends LoginComplete notification (GameAction, opcode from
    OrderedGameAction + CharacterLoginCompleteNotification) — we ignore it.

Character creation (either phase, before the world or after):
**Character_SendCharGenResult** (client→server): opcode 0xF656 + outer account
string + CharGenResult. Accepted in two formats: the standard protocol
(asheron-rs) format — redundant inner account string, u8 heritage/gender —
used by retail clients, and the ACE format — no inner account string, u32
heritage/gender, u32 skill classes — used by the gromnie test client. The new
character is appended to the account and the roster is re-sent (LoginLoginCharacterSet).

Chat (in world): **Ordered_GameAction** (client→server): opcode 0xF7B1 +
u32 sequence + GameAction opcode + action data. For Communication_Talk (0x15)
and Communication_TalkDirectByName (0x5D) the server echoes a
**Communication_HearSpeech** (opcode 0x2BB, sender id/name + text +
ChatFragmentType) back to the speaker.

## Workspace layout (member of the root gromnie workspace)

```
gromnie-server/
  core/                 # gromnie-server-core — pure logic (Connection, protocol, Store)
    Cargo.toml
    src/lib.rs          # crate root: Connection re-export + module wiring
    src/connection/     # the per-connection state machine (mod.rs + builders.rs,
                        # training.rs, game_actions.rs, state.rs)
    src/protocol.rs     # framing, parsing, message builders, opcodes
    src/store.rs        # Store trait + canonical schemas (auth/shard/world) + MemoryStore
    src/crypto.rs       # outgoing ISAAC seed derivation + packet encryption
    src/experience.rs   # levels, training, rank costs (pure game math)
    tests/flow.rs       # integration tests for the full flow
  storage/              # gromnie-server-storage — SQLite adapter for the Store trait
    Cargo.toml
    src/lib.rs          # SqliteStore (open_file / in_memory)
    tests/sqlite.rs     # contract parity + file round-trip
  worker/               # Cloudflare Worker crate (worker crate, wasm) — thin glue
    Cargo.toml
    wrangler.toml       # optional [[d1_databases]] AUTH/SHARD/WORLD
    src/lib.rs          # connect(udp) handler wiring socket <-> Connection
    src/d1_store.rs     # D1 adapter for the Store trait
  local/                # gromnie-server — native binary (tokio UDP, per-peer Connection)
    Cargo.toml
    src/main.rs
  test-client/          # headless driver (native gromnie client)
  README.md
```

## Prototype scope / limitations

- Accounts: auto-created on first login (any credentials accepted), backed by
  a pluggable `Store` trait (`core/src/store.rs`). The local binary stores
  them in SQLite (three databases: auth/shard/world, attached via one
  connection); the Worker stores them in three D1 databases when the
  `AUTH`/`SHARD`/`WORLD` bindings are configured, otherwise in memory.
- Characters: a single sentinel character per account (or empty list) —
  enough for a client to reach CharacterSelect and enter the world.
- ConnectResponse world-port send will fail silently (client ignores it).
- No game logic beyond the login flow; the world reports a single cell at origin.

## Testing

Local (no Cloudflare): `cargo run --release -p gromnie-server-local` →
UDP port (default 127.0.0.1:9000, override with HOST/PORT). Storage is
SQLite at `DATA_DIR` (default `./gromnie-data`); falls back to in-memory
if SQLite can't open. Or `wrangler dev` → UDP port for the Worker (in-memory
storage unless the AUTH/SHARD/WORLD D1 bindings are configured). Both drivers
share `core/`, so the flow is identical.

Tests: `cargo test -p gromnie-server-core` covers the flow (login → DDD →
roster → world entry → chat/emote/soul-emote/teleport/AFK echoes →
unhandled logging). `local/tests/e2e_sqlite.rs` drives the real binary over
real UDP (login + roster + world + chat, login failure, character creation,
persistence across restart). `worker/tests/e2e_d1.rs` boots `wrangler dev`
(local D1) and drives the worker over UDP (login + world entry with D1
persistence across restart, chat echo) — gated behind
`GROMNIE_E2E_WORKER=1`, needs `wrangler` + a built `build/index.js`.
Deploy: `wrangler deploy`; Spectrum UDP worker-origin app on a zone —
**requires Pro/Business plan** (Free zones don't support Spectrum UDP worker
apps; one UDP app per zone). Local dev does NOT require that.

## Status — implemented & verified locally

The prototype is built and verified end-to-end locally:

- `gromnie-server/worker` — Rust Worker (`worker` crate) implementing the
  login/DDD/character-set/enter-world flow over inbound UDP
  (`#[event(connect(udp))]`).
- `gromnie-server/test-client` — headless driver using the native gromnie
  client; reaches `InWorld` and prints SUCCESS.
- `gromnie-server/worker-patches/worker-0.9.0` — vendored copy of the
  `worker` crate with a two-line shim: the local dev runtime delivers each
  datagram as a plain `Uint8Array` chunk (per the inbound-UDP docs), and
  `worker` 0.9.0's `UdpSocket` expects a `Datagram` instance. The local copy
  accepts both. Pinned via `[patch.crates-io]` in `gromnie-server/Cargo.toml`.
- Inbound dev server: bundled workerd 1.20261216.1 does **not** handle inbound
  UDP; use the newer standalone binary via `MINIFLARE_WORKERD_PATH`.

Verified (full flow) — locally against **both** drivers (native binary and
`wrangler dev` Worker):

    cargo run --release -p gromnie-server-local
    gromnie-server/target/debug/test-client
    -> LoginRequest -> ConnectRequest -> DDDInterrogationMessage
       -> DDDInterrogationResponse (client) -> LoginLoginCharacterSet
       -> LoginSendEnterWorldRequest (client) -> LoginEnterGameServerReady
       -> LoginSendEnterWorld (client) -> LoginWorldInfo + LoginCreatePlayer
       + MovementPositionEvent -> InWorld -> SUCCESS

    CREATE=Testling -> roster re-sent with the new character -> client enters
       the world as it -> SUCCESS

    CHAT="hello gromnie" -> client sends Ordered_GameAction -> server echoes
       Communication_HearSpeech -> SUCCESS

## Deployment

`wrangler deploy` requires Pro/Business plan for Spectrum UDP worker-origin
apps (Free-plan zones are rejected). This is the only remaining step; local
dev/e2e via `wrangler dev` is fully functional.

## Local dev notes

- `npm i -g wrangler` (or `npx wrangler@latest`) — no `cf dev` support for
  Rust Workers yet.
- `cd gromnie-server/worker && npx wrangler@latest dev --ip 127.0.0.1`
  (set `MINIFLARE_WORKERD_PATH` to an older bundled workerd on darwin arm64).
- UDP port 9000 bound; HTTP health endpoint on 8787.
- Test client reads `SERVER`/`ACCOUNT`/`PASSWORD`/`CHARACTER` env vars.
