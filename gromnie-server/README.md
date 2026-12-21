# gromnie-server

A prototype Asheron's Call (AC) game server core. The same logic runs in
two drivers — a Cloudflare Worker (inbound UDP) and a native local binary
(`gromnie-server`) — plus a headless driver client that drives the real
gromnie client through login.

## Layout

- `core/` — `gromnie-server-core`, the pure server logic. No worker/WASM
  dependencies: a `Connection` owns the flow state and turns each inbound
  datagram into outbound datagrams (`handle_datagram`, async). Account
  auto-creation, character storage and all the message builders live here,
  backed by a `Store` trait (`core/src/store.rs`) so every driver can inject
  its own persistence.
- `storage/` — `gromnie-server-storage`, the SQLite adapter for the `Store`
  trait. Mirrors the classic three-database layout (auth/shard/world) over
  an attached-database connection: `open_file(dir)` attaches `auth.db`,
  `shard.db`, `world.db`; `in_memory()` uses three `:memory:` databases with
  the same schema and queries.
- `worker/` — the Cloudflare Worker (Rust, `wasm32-unknown-unknown`).
  Thin glue: builds a `Connection` per socket, loops `recv()`/
  `handle_datagram`/`send()`. Uses a D1 adapter (`worker/src/d1_store.rs`)
  when `AUTH`/`SHARD`/`WORLD` bindings are configured; otherwise falls back
  to in-memory storage.
- `local/` — `gromnie-server`, the native local binary. Binds a UDP port,
  tracks one `Connection` per peer (re-created on a fresh `LoginRequest`),
  and prints the same log lines. No Cloudflare required. Storage is
  SQLite by default (`DATA_DIR`, default `./gromnie-data`); falls back to
  in-memory storage if SQLite can't open.
- The AC flow itself (in `core/`): `LoginRequest` → `ConnectRequest`/
  `ConnectResponse` → `DDDInterrogationMessage` → `DDDInterrogationResponse`
  (client) → `LoginLoginCharacterSet` → `LoginSendEnterWorldRequest`
  (client) → `LoginEnterGameServerReady` → `LoginSendEnterWorld` (client) →
  `LoginWorldInfo` + `LoginCreatePlayer` + `MovementPositionEvent` → client
  enters the world.
- Character creation: a retail `Character_SendCharGenResult` (0xF656) is
  parsed in the standard (asheron-rs) format, with a tolerant fallback for
  the ACE format used by the gromnie test client; the character is added to
  the account and the roster is re-sent.
- Chat: an `Ordered_GameAction` (0xF7B1) carrying `Communication_Talk`
  (0x15) or `Communication_TalkDirectByName` (0x5D) is echoed back as a
  `Communication_HearSpeech` (0x2BB).
- Emotes: `Communication_Emote` (0x1DF) / `Communication_SoulEmote` (0x1E1)
  are echoed back as `Communication_HearEmote` (0x1E0) /
  `Communication_HearSoulEmote` (0x1E2) with the sender's id, name and text.
- Teleport: the six empty-payload teleport actions (PKL arena 0x26, PK arena
  0x27, Lifestone 0x63, House 0x262, Mansion 0x278, Marketplace 0x28D)
  relocate the actor and reply with `Movement_PositionAndMovementEvent`
  (0xF619) + `Effects_PlayerTeleport` (0xF751).
- AFK / squelch: `Communication_SetAFKMode` (0xF), `Communication_SetAFKMessage`
  (0x10), `Communication_ModifyCharacterSquelch` (0x58) and
  `Communication_ModifyAccountSquelch` (0x59) are accepted and logged
  (fire-and-forget, no state change).
- `test-client/` — headless driver binary using the native gromnie client.
  Prints SUCCESS when it reaches the world.
- `worker-patches/worker-0.9.0/` — vendored `worker` crate with a small
  shim: the local dev runtime delivers each datagram as a plain
  `Uint8Array` chunk (per the inbound-UDP docs) and `worker` 0.9.0's
  `UdpSocket` expected a `Datagram` instance. The vendored copy accepts
  both. Pinned via `[patch.crates-io]` in the root `Cargo.toml`.
- `PLAN.md` — protocol notes and deployment plan.

## Quick start

Prereqs: Rust. For the local binary, that's all — build and run:

```bash
cargo run --release -p gromnie-server-local
```

The server listens on `127.0.0.1:9000` by default (override with `--host` and
`--port`; the world port is the login port + 1) and prints the same log lines
as the worker: emotes, chat echoes,
teleports, AFK acks, and any unhandled message. Then run the test client in
another terminal:

```bash
cargo run -p gromnie-server-test-client
```

For the Worker instead, see the deployment section below.

### Quick start — Worker

Prereqs: Rust (with `wasm32-unknown-unknown` target), `worker-build`,
and Node + Wrangler (no `cf dev` support for Rust Workers yet).

1. Build the worker:

   ```bash
   cd gromnie-server/worker
   worker-build --release --panic-unwind
   ```

2. Start the dev server:

   ```bash
   npx wrangler@latest dev --ip 127.0.0.1
   ```

   The local bundled workerd (1.20261216.x) does not handle inbound UDP;
   point wrangler at a newer standalone workerd instead:

   ```bash
   MINIFLARE_WORKERD_PATH=/path/to/workerd npx wrangler@latest dev --ip 127.0.0.1
   ```

   (e.g. `node_modules/@cloudflare/workerd-darwin-arm64/bin/workerd` from a
   fresh `npx` cache — anything ≥ 1.20261217.)

   **Local D1**: to exercise the durable path without deploying, uncomment
   the `[[d1_databases]]` bindings in `worker/wrangler.toml` and create the
   three databases with `wrangler d1 create gromnie-auth` (and `gromnie-shard`,
   `gromnie-world`), then paste the printed `database_id` values into the
   config. Migrations run automatically on the first `connect()` event, and
   the health endpoint (`curl http://127.0.0.1:8788/`) reports whether the
   D1 store is active and migrations succeeded.

3. Run the test client (in another terminal):

   ```bash
   cargo run -p gromnie-server-test-client
   ```

   Env vars: `SERVER` (default `127.0.0.1:9000`), `ACCOUNT` (`testuser`),
   `PASSWORD` (`testpass`), `CHARACTER` (`Hero`), `CREATE` (optional —
   create this character, then check it appears in the roster), `CHAT`
   (optional — send this message after entering the world and wait for the
   server echo), `EMOTE` / `SOUL_EMOTE` (optional — perform the emote /
   soul emote and wait for the echo), `TELEPORT` (optional — one of
   `pk_arena`, `pkl_arena`, `lifestone`, `house`, `mansion`, `marketplace`;
   wait for the `EffectsPlayerTeleport` echo), `AFK` + `AFK_MESSAGE`
   (optional — toggle AFK state and set the AFK message; ack-only, the
   server logs the ack and the client exits SUCCESS).

Expected output: the client reaches `InWorld` and prints
`SUCCESS: connected to worker, listed characters, and entered the world`.
With `CREATE=<name>`: the roster gains the new character and the client
enters the world as it. With `CHAT=<text>`: the server echoes the text
back as a HearSpeech line and the client prints `SUCCESS: chat echo received`.

## Tests

The `core/` crate carries the integration tests for the full flow
(login → DDD → roster → world entry → chat/emote/teleport/AFK echoes,
unhandled-message logging), and `storage/` carries the SQLite-adapter
tests (contract-parity with the in-memory adapter + a file round-trip):

```bash
cargo test -p gromnie-server-core -p gromnie-server-storage -p gromnie-server-local
```

Two end-to-end test suites drive real drivers with the real gromnie
client:

- `local/tests/e2e_sqlite.rs` — spawns the actual `gromnie-server` binary
  with a temp `DATA_DIR` and covers login+roster+world+chat, login
  failure (wrong password for an existing account), character creation
  + world entry, and persistence across restart. Covered by `cargo test`
  and runs in seconds.
- `worker/tests/e2e_d1.rs` — boots `wrangler dev` (local D1) and drives
  the worker over UDP, covering the full login + world entry flow with
  D1 persistence (account/character survive a restart) and chat echo.
  These are gated behind `GROMNIE_E2E_WORKER=1` (they need `wrangler`,
  a built `build/index.js`, and take ~30-60s):

  ```bash
  cd gromnie-server/worker && worker-build --release --panic-unwind
  GROMNIE_E2E_WORKER=1 cargo test -p gromnie-server-worker --test e2e_d1
  ```

## Design notes / limitations

- Accounts are auto-created on first login; a single sentinel character
  (`Hero`, id 1) is created per account. Existing accounts are checked:
  wrong passwords are rejected (no replies) — accounts with mismatched
  credentials never appear in the roster.
- The worker exposes a small HTTP health endpoint (`GET /` → JSON) reporting
  which storage backend is active and whether migrations succeeded — useful
  for smoke tests and monitoring.
- Characters created via `Character_SendCharGenResult` are kept in the
  same store.
- Storage is pluggable via the `Store` trait (`core/src/store.rs`). The
  local binary uses three SQLite databases (auth/shard/world) under
  `DATA_DIR` (default `./gromnie-data`) and falls back to in-memory
  storage if SQLite can't open. The worker uses three D1 databases when
  the `AUTH`/`SHARD`/`WORLD` bindings are configured in `wrangler.toml`
  (see below) and falls back to in-memory storage without them.
- A single Spectrum port can't serve both the login (9000) and world
  (9001) ports; the client's ConnectResponse fire-and-forget send to the
  world port fails silently (the client ignores that error). Known and
  acceptable for this prototype.
- No game logic beyond the login flow: the world is reported as a single
  cell with the character at origin (`MovementPositionEvent`), and chat /
  emotes are echoed back to the speaker. Teleports relocate the actor to
  the sentinel origin and are acked with a position update + teleport
  effect. One pawn in an empty world — no NPCs, no movement, no combat.
- Prototype scope only — do not deploy to a real zone without fleshing
  out durable accounts, character management, and the world port.

## Deployment

`wrangler deploy` requires a Pro/Business plan for Spectrum UDP
worker-origin apps (Free-plan zones are rejected; one UDP app per zone).
Local dev is the test path; deployment is the known/blocked path until a
plan upgrade is available.
