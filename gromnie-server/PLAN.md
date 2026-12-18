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
7. **LoginCreatePlayer** (server→client): fragment with opcode 0xF7CE? (check
   generated opcodes) + ObjectId. Client emits LoginSucceeded and enters InWorld.
8. Client then sends LoginComplete notification (GameAction, opcode from
   OrderedGameAction + CharacterLoginCompleteNotification) — we ignore it.

## Workspace layout (new, excluded from root gromnie workspace)

```
gromnie-server/
  Cargo.toml            # [workspace]
  worker/               # Cloudflare Worker crate (worker crate, wasm)
    Cargo.toml
    wrangler.toml
    src/lib.rs          # connect(udp) handler + protocol state machine
  README.md
```

## Prototype scope / limitations

- Accounts: auto-created on first login (any credentials accepted), stored in
  per-isolate memory. No durable storage yet (prototype).
- Characters: a single sentinel character per account (or empty list) —
  enough for a client to reach CharacterSelect and enter the world.
- ConnectResponse world-port send will fail silently (client ignores it).
- No game logic beyond login.

## Testing

Local: `cf dev` (or `wrangler dev`) → UDP port; `gromnie-cli connect
127.0.0.1:9000` (or native gromnie client) with a real/test account.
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

Verified (3/3 runs):

    gromnie-server/target/debug/test-client
    -> LoginRequest -> ConnectRequest -> DDDInterrogationMessage
       -> DDDInterrogationResponse (client) -> LoginLoginCharacterSet
       -> LoginSendEnterWorldRequest (client) -> LoginCreatePlayer
       -> InWorld -> SUCCESS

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
