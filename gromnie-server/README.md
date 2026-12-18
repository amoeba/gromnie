# gromnie-server

A prototype Asheron's Call (AC) game server core running on Cloudflare's
inbound UDP support, paired with a headless driver client that drives the
real gromnie client through login.

## Layout

- `worker/` — the Cloudflare Worker (Rust, `wasm32-unknown-unknown`).
  Handles inbound UDP via `#[event(connect(udp))]` and implements the AC
  login flow: `LoginRequest` → `ConnectRequest`/`ConnectResponse` →
  `DDDInterrogationMessage` → `DDDInterrogationResponse` (client) →
  `LoginLoginCharacterSet` → `LoginSendEnterWorldRequest` (client) →
  `LoginCreatePlayer` → client enters the world.
- `test-client/` — headless driver binary using the native gromnie client.
  Prints SUCCESS when it reaches the world.
- `worker-patches/worker-0.9.0/` — vendored `worker` crate with a small
  shim: the local dev runtime delivers each datagram as a plain
  `Uint8Array` chunk (per the inbound-UDP docs) and `worker` 0.9.0's
  `UdpSocket` expected a `Datagram` instance. The vendored copy accepts
  both. Pinned via `[patch.crates-io]` in `gromnie-server/Cargo.toml`.
- `PLAN.md` — protocol notes and deployment plan.

## Quick start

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

3. Run the test client (in another terminal):

   ```bash
   cd gromnie-server
   cargo run -p gromnie-server-test-client
   ```

   Env vars: `SERVER` (default `127.0.0.1:9000`), `ACCOUNT` (`testuser`),
   `PASSWORD` (`testpass`), `CHARACTER` (`Hero`).

Expected output: the client reaches `InWorld` and prints
`SUCCESS: connected to worker, listed characters, and entered the world`.

## Design notes / limitations

- Accounts are auto-created on first login (any credentials accepted);
  a single sentinel character (`Hero`, id 1) is created per account.
- State is per-isolate memory — no durable storage. Restarting the dev
  server resets everything.
- A single Spectrum port can't serve both the login (9000) and world
  (9001) ports; the client's ConnectResponse fire-and-forget send to the
  world port fails silently (the client ignores that error). Known and
  acceptable for this prototype.
- No game logic beyond login. The InWorld scene is reached but the game
  world itself is not implemented.
- Prototype scope only — do not deploy to a real zone without fleshing
  out durable accounts, character management, and the world port.

## Deployment

`wrangler deploy` requires a Pro/Business plan for Spectrum UDP
worker-origin apps (Free-plan zones are rejected; one UDP app per zone).
Local dev is the test path; deployment is the known/blocked path until a
plan upgrade is available.
