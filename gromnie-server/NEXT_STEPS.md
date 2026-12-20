# Next steps — get the real AC client logged in and in the world

## The goal

Get the **real retail Asheron's Call client** — the graphical client launched
through the launcher (ThwargLauncher / Mag-ACClientLauncher), not gromnie's own
client — logged in and into the game world, driven by gromnie-server.

The current local flow (gromnie-server login port 9000 + world port 9001) gets
the handshake started and the gromnie terminal test client fully through to the
world, but the retail client still does not get past the handshake. Understanding
**why** is the job — and it should be figured out from reading two reference
repos, not by guessing.

## The two reference repos

You should be able to work out exactly how the retail client handles login —
and therefore how gromnie-server must answer it — from these two repos alone.
(The protocol schema in [amoeba/asheron-rs](https://github.com/amoeba/asheron-rs)
remains the wire-format reference for byte layouts; see `AGENTS.md`.)

1. **[acemulator/ACE](https://github.com/acemulator/ACE)** — the reference
   Asheron's Call server. Clone it (e.g. `git clone https://github.com/acemulator/ACE.git`;
   used at `/tmp/ace-src` during development).
   - `Source/ACE.Server/Network/Handlers/AuthenticationHandler.cs` — the handshake flow:
     send ConnectRequest → wait for ConnectResponse → send CharacterList +
     DDDInterrogation → wait for the client → ...
   - `Source/ACE.Server/Network/NetworkSession.cs` — checksum, header values
     (ServerId 0x0B, iteration 0x01, HeaderTime = low 16 bits of server time),
     two-port routing, sequence/ack/retransmit semantics.
   - `Source/ACE.Server/Network/Packets/PacketoutboundConnectRequest.cs` — the exact
     ConnectRequest payload (double serverTime, ulong cookie, uint clientId,
     uint outgoing seed, uint incoming seed, uint padding).
   - `Source/ACE.Common/...` — Hash32/ISAAC checksums, `IsPlainChecksumValid`.

2. **[Mag-nus/Mag-ACClient](https://github.com/Mag-nus/Mag-ACClient)** — a real
   C# client for ACE servers, built on ACE's libraries (`Source/ACE.*`), whose
   docs describe what the retail client actually does on the wire. Clone it
   (e.g. `git clone https://github.com/Mag-nus/Mag-ACClient.git`; used at
   `$HOME/src/amoeba/Mag-ACClient`).
   - `Source/ACE.Networking/Client/Protocol/ClientProtocol.cs` — the client's
     handshake: `HandleConnectRequest` (requires `packet.Sequence == 0`, plain
     (unencrypted) checksum, no Retransmission flag — otherwise the packet is dropped),
     `SendConnectResponse` (cookie-only 8-byte payload to the **second** port),
     `ConnectRequestHeader.Read` (cookie, netId, seeds, server time).
   - `Source/ACE.Networking/Common/Packets/ConnectRequestHeader.cs` — exact ConnectRequest layout.
   - `docs/ACE.Networking.md` — the retail client's login flow in detail:
     LoginRequest → ConnectRequest → ConnectResponse (sent to port + 1, resent
     every 0.333 s until the first real packet arrives), then everything else to
     the secondary port; sequence/ack cadence; header values (`ServerId 0x0B`,
     iteration 0x01).
   - `Source/Mag-ACClient.Core/Networking/ClientSession.cs` — how the client
     walks from connecting through the character list into the world.

## What is already done

- Two-port listener (login port + world port) in `local/src/main.rs`.
- ACE-style handshake phases in `core/src/lib.rs`: AwaitLogin →
  AwaitConnectResponse → AwaitDDDResponse → AwaitEnterWorldRequest →
  AwaitEnterWorld → Ready.
- ConnectRequest now matches ACE: sequence 0, ServerId 0x0B, iteration 0x01,
  HeaderTime = low 16 bits of the server time, checksum placeholder `0xBADD70DD`
  (plain checksum — the retail client rejects anything else).
- `LoginRequestHeader` is parsed via asheron-rs (`read_string` /
  `read_string32l`), not a hand-rolled parser (see `core/src/protocol.rs`,
  regression test `core/tests/parse_login_request.rs`).
- Storage: `add_character` uses a global max id (cross-account PK fix).
- gromnie terminal test client (same client library as the real client) gets a
  full flow: login → character list → enter world, and all `flow` integration
  tests pass (`cargo test`).

## What is still missing / to try

1. **Launch the real retail client** (ThwargLauncher window, click Play, or
   `$HOME/ac-linux/run.sh Mag-ACClientLauncher.exe`) against gromnie-server in a
   tmux session and read the log: does it send the LoginRequest, does it get the
   ConnectRequest, does it send the ConnectResponse (and on which port)?
2. Compare the retail client's ConnectResponse handling with
   `Source/ACE.Networking/Common/Packets/ConnectRequestHeader.cs` and
   `ClientProtocol.cs` in Mag-ACClient: sequence, flags, size, checksum mode.
   If the retail client drops the ConnectRequest, the likely remaining cause is a
   checksum or flag mismatch — validate our outgoing bytes by parsing them back
   with asheron-rs' `C2SPacket` / Mag-ACClient's parser (tests exist in
   Mag-ACClient.Core.Tests for retail packet captures).
3. Once the handshake completes, work through the rest of the retail flow:
   character list (`LoginLoginCharacterSet`), DDD interrogation/response,
   enter-world request/response, and the world-login packets.
4. Keep gromnie-server's behavior parity with ACE in mind — when gromnie-server
   disagrees with ACE about client-facing behavior, fix gromnie-server (the
   retail client defines what the client must get).

## Quick reference

- Ground truth and known discrepancies: `AGENTS.md`
- Local run (from repo root): `cargo run -p gromnie-server-local -- --host 0.0.0.0 --port 9000`
  (storage in `gromnie-data/`, logging via `GROMNIE_LOG_LEVEL=debug`,
  default `info`)
- Smoke test (from repo root): `SERVER=127.0.0.1:9000 ACCOUNT=root PASSWORD=root cargo run -p gromnie-server-test-client`
- Tests (from repo root): `cargo test -p gromnie-server-core -p gromnie-server-local -p gromnie-server-storage -p gromnie-server-worker` (worker e2e tests are opt-in via
  `GROMNIE_E2E_WORKER=1` + wrangler)
