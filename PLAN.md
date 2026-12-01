# Protocol completeness and uniformity audit

Date: 2026-11-29 — refreshed 2026-11-29 to reflect shipped work (full descriptors to scripts,
typed WIT parity, WIT-copy enforcement, ACE/DDD pins). The audit tables and uniformity
list below are historical records; the current state lives in Implementation status.

## Question

Can gromnie receive and send every protocol message in a complete and uniform way?

## Verdict

**No — for the original audit question; mostly superseded now.** This plan opened
with a "No" to the question in this file, and the audit tables below remain as a
historical record. Since then, every opcode has a receive and send path, no
wire message is silently dropped, and typed receive conversions preserve the
fields already mirrored — including the full `ObjDesc` / `PhysicsDesc` /
`PublicWeenieDesc` on `ItemCreateObject`. The current status lives in
[Implementation status](#implementation-status-2026-11-29).

The remaining structural gaps: the two dead game-event variants
(`ItemOnViewContents` / `PlayerContainersReceived`, consumed by the TUI but
never constructed) and the flat, hand-written WIT records (full typed codegen
remains deferred).

Scope: the pinned protocol library `asheron-rs = "=0.2.0"` (`Cargo.toml:38`), whose generated enums define the protocol surface available to this workspace:

- 92 top-level S2C messages
- 100 nested `GameEvent` variants (inside `OrderedGameEvent`)
- 15 top-level C2S messages
- 156 `GameActionMessage` variants

## Receive coverage

*Historical — the pre-work audit baseline. The gaps in these tables are
closed; see Implementation status below.*

| Protocol layer | Defined | Handled | Gap |
|---|---:|---:|---|
| Top-level S2C messages | 92 | 20 (`crates/gromnie-client/src/client/client.rs:1362-1493`) | 71 fall into `Unhandled S2CMessage` logging (`client.rs:1490-1493`) |
| Nested `OrderedGameEvent` types | 100 | 13 (`client.rs:1542-1688`) | 87 fall into `Unhandled GameEvent` logging (`client.rs:1686-1688`) |
| Rust `S2CEvent` -> WIT/script events | 20 Rust variants | 12 WIT variants | 6 emitted events have no WIT representation |

Of the 20 handled S2C messages:

- 15 use the typed `MessageHandler` dispatch (`crates/gromnie-client/src/client/message_handlers.rs`).
- 5 use bespoke parser functions:
  - `CommunicationTextboxString` (`client.rs:1743+`)
  - `CommunicationTurbineChat` (`client.rs:1725-1740`)
  - `LoginLogOffCharacter` (`client.rs:1425-1428`)
  - `LoginAccountBooted` (`message_handlers.rs:110-157`)
  - `LoginEnterGameServerReady` (`client.rs:1694-1722`)
- The `OrderedGameEvent` wrapper itself is parsed inline (`client.rs:1362-1382`).

There is no raw-network event fallback — only a TODO acknowledging this (`client.rs:1358-1360`). *Since superseded: `ProtocolEvent::Parsed` provides a full-fidelity fallback for every parseable message, and unknown/unparseable messages are emitted as `Unhandled`.*

## Send coverage

*Historical — the pre-work audit baseline. The game-action row is no longer
accurate: `send-game-action` is exposed to scripts and every action is queueing
natively today.*

| Protocol layer | Defined | Reachable from gromnie |
|---|---:|---|
| Top-level C2S messages | 15 | 5 typed variants; the DDD response is hand-packed raw bytes (`crates/gromnie-client/src/client/constants.rs:19-23`) |
| Game actions | 156 | All can be queued natively via `queue_game_action` (`client.rs:604-620`), but scripting exposes only ~12 game-action helpers (`crates/gromnie-scripting-api/src/wit/gromnie-script.wit:372-422`) |

The outgoing queue is a closed six-variant enum (`crates/gromnie-client/src/client/messages/queue.rs:5-20`) with a matching branch in `send_outgoing_message` (`client.rs:1076-1107`). Adding a new top-level C2S message therefore requires editing multiple places rather than passing a `C2SMessage` to a generic sender.

## Uniformity problems

1. **Two different handler contracts (open).** `MessageHandler` requires each S2C handler to emit its own `ProtocolEvent` (`crates/gromnie-client/src/client/message_handler.rs:6-26`); `GameEventHandler` has the dispatcher emit it automatically (`crates/gromnie-client/src/client/game_event_handler.rs:11-23,74-82`). One contract remains a deferral, not a defect.
2. **Wildcard matches hide drift (closed).** Receive dispatch is routed through `s2c_coverage` / `game_event_coverage` (`crates/gromnie-client/src/client/protocol_coverage.rs`); the only wildcard arm remains the defensive `S2cCoverage::Ignored` diagnostic path. Adding a variant to `asheron-rs` fails compilation until it is classified.
3. **Errors are swallowed (closed).** Every `dispatch_message` / `dispatch_game_event` call ends in a typed registry match with no `.ok()` — parse failures are logged on the stable `net` target and emitted as `Unhandled`.
4. **Script event loss is worse than omission (closed).** `s2c_event_to_wit` returns `Option` at every layer; unrecognized variants are skipped, and all 20 Rust variants map to WIT variants now. No fake `LoginCreatePlayer` placeholder is emitted.
5. **Two dead event variants (still open).** `S2CEvent::ItemOnViewContents` and `PlayerContainersReceived` are consumed by the TUI (`crates/gromnie/src/app.rs:583,603`) but never constructed by the client. No producer exists today; scripts receive these only through synthetic/test events.
6. **Field loss in conversions (closed).** Simple scalars, movement blobs, chat blobs, flat weenie fields, and the full `ObjDesc` / `PhysicsDesc` / `PublicWeenieDesc` are all preserved on the typed paths and mirrored to WIT (`ItemCreateObject` carries the full descriptors via nested `obj-desc-msg` / `physics-desc-msg` / `public-weenie-desc-msg` records).
7. **Two WIT copies (closed).** The host and guest-facing WIT copies are byte-identical, enforced by `wit_copies_are_identical`.


## Tests guarding completeness

Current coverage: ratchet + drift tests that enumerate the 92/100/15 opcodes
against the coverage registry (`protocol_coverage.rs`); dispatch tests asserting
typed/parsed/unhandled behavior; conversion tests asserting the restored
receive fields survive both the `asheron-rs` -> `S2CEvent`/`GameEventMsg` step
and the Rust -> WIT step; a byte-identical WIT-parity test; and pinned
ACE/DDD byte-layout tests. Adding a variant to the pinned `asheron-rs` fails
compilation until it is classified.

## What would make the answer "yes" — status

1. **Exhaustive receiver registry (done).** One dispatch table keyed by `S2CMessage`/`GameEvent` variant, with no wildcard fallback; ratchet/drift tests enumerate all 92 + 100 variants.
2. **One dispatch abstraction (open).** S2C and game-event paths still carry two contracts (`MessageHandler` vs `GameEventHandler`); the five hand-rolled S2C paths still exist. A single shared contract remains the standing deferral.
3. **Raw fidelity fallback (done).** `ProtocolEvent::Parsed` preserves the full payload as JSON for every message without a dedicated typed event; `Unhandled` carries unknown opcodes and parse failures with raw bytes.
4. **Uniform sender (done).** `OutgoingMessageContent::C2S(C2SMessage)` + `queue_c2s_message` cover every top-level C2S opcode; the generic `send-game-action` WIT function exposes all 156 game actions to scripts.
5. **WIT parity enforcement (done).** WIT copies are byte-identical and enforced by a test; the placeholder fallback is eliminated; the flat and nested WIT records preserve the fields that were lost. Full per-variant WIT codegen remains deferred.

## Design decisions (2026-11-29)

1. Phase 1 allows `Ignored(reason)` classifications. We will iterate toward typed
   handlers later; the guard's job first is to make every omission explicit.
2. `S2CEvent` stays a faithful mirror of protocol.xml. A raw/unhandled message is
   **not** an `S2CEvent`. It will be represented as a sibling
   `ProtocolEvent::Unhandled(UnhandledMessage)` and, most importantly, logged
   cleanly so it can be detected.
3. Full WIT codegen is deferred, but typed receive conversions are being made
   field-complete in small layers, with existing WIT records kept in sync.
4. The coverage registry is the single source of truth used by production
   dispatch and by tests.
5. Phase 2 closes the receive gaps with a generic full-fidelity path: every
   otherwise-ignored S2C/game event is parsed with the generated `asheron_rs`
   message enums and emitted as `ProtocolEvent::Parsed`. Chat-bearing messages
   that need normalization get dedicated typed events. `Unhandled` is reserved
   for unknown opcodes, short headers, and parse failures.
6. Every top-level C2S opcode is reachable through `queue_c2s_message` and the
   generic `C2SMessage::write` serializer. ACE character creation and the DDD
   up-to-date response remain documented custom byte formats.
7. Scripts receive a generic `Parsed` WIT record (JSON fields plus wrapper
   metadata) instead of a generated typed variant per message. Typed WIT parity
   is filled selectively where a typed event already exists; full codegen stays
   separate follow-up work.
8. This phase focused on typed receive-side field fidelity. Low-risk scalar and
   list fields landed first; movement blobs and the complex `ObjDesc` /
   `PhysicsDesc` / `PublicWeenieDesc` descriptors followed and are now preserved
   on the typed paths (and the full descriptors are now mirrored to WIT as
   nested records).

## Implementation progress

- [x] Record decisions.
- [x] Add `ProtocolEvent::Unhandled` and clean `Unhandled` logging.
- [x] Add exhaustive coverage registry for 92 S2C / 100 game events / 15 C2S
      opcodes, with explicit `Ignored(reason)` for today's gaps.
- [x] Route receive dispatch through the registry.
- [x] Add drift, ratchet, and behavior tests.
- [x] Update this plan with final status and remaining gaps.
- [x] Replace every ignored S2C/game-event classification with a parsed path
      that preserves all protocol fields (`ProtocolEvent::Parsed`).
- [x] Add typed chat events for emotes and pop-up strings.
- [x] Expose `queue_c2s_message` so every C2S opcode uses the generic sender.
- [x] Update the coverage ratchets and add dispatch/field-fidelity tests.
- [x] Deliver `Parsed` events to scripts through a generic WIT record and filter.
- [x] Restore missing fields on typed WIT events, add typed chat variants, and
      add filters for the newly distinct system lifecycle events.
- [x] Restore simple fields dropped by typed receive conversions and mirror them
      in the existing WIT records.
- [x] Restore movement blobs on typed receive conversions and extend the WIT
      `position-pack` record in sync.
- [x] Preserve turbine-chat extra data and `ItemCreateObject` weenie fields,
      mirroring them in the existing WIT records.
- [x] Add WIT variants and host mapping for
      `ItemDeleteObject` / `ItemOnViewContents` / `PlayerContainersReceived` /
      `ItemSetState` / `QualitiesPrivateUpdateInt` / `CharacterLogOff`.
- [x] Expose a generic game-action API to scripts (`send-game-action`).
- [x] Enforce WIT parity between the host and guest-facing copies (byte-identical
      test in `gromnie-scripting-host`).
- [x] Pin the two documented custom byte formats with tests: the DDD
      up-to-date response layout and the ACE `CharGenResult` serialization
      (u32 heritage/gender, no account string).
- [x] Preserve the full `ObjDesc` / `PhysicsDesc` / `PublicWeenieDesc` on the
      typed `ItemCreateObject` event (boxed, Rust-only; WIT stays flat).
## Implementation status (2026-11-29)

### What changed

- `ProtocolEvent` now has four variants: two typed (`S2C`, `GameEvent`) and
  two fallbacks:
  - `Parsed(ParsedProtocolMessage)`: a successfully parsed message with no
    dedicated typed event. It carries the opcode, message name, network
    sequence, optional `OrderedGameEvent` metadata (object id + event sequence),
    and the complete payload as JSON. This preserves fields that typed events
    and WIT do not mirror yet.
  - `Unhandled(UnhandledMessage)`: an unknown opcode, short header, or parse
    failure, with raw bytes and a reason.
- `S2CEvent` remains a faithful protocol.xml mirror. Chat-bearing ignored
  messages now have typed variants: `HearEmote`, `HearSoulEmote`, and
  `GameEventMsg::PopUpString`, all normalized through `as_chat_message()`.
- Every ignored, unknown, or unparseable wire message is logged once on the
  stable `net` target with `Unhandled message opcode=... type=... seq=...
  bytes=... reason=...`, then emitted as `Unhandled`. Parsed messages get a
  separate `Parsed message opcode=... type=... seq=...` debug line.
- `client/protocol_coverage.rs` is the single source of truth. It contains the
  exhaustive opcode lists and `match` functions for all 92 S2C, 100 game-event,
  and 15 C2S opcodes. Bumping `asheron-rs` now fails compilation until the new
  variant is classified.
- Current registry counts (the ratchet baseline):
  - S2C: 17 typed, 6 custom, 69 parsed, 0 ignored.
  - Game events: 14 typed, 86 parsed, 0 ignored.
  - C2S: 13 typed, 2 custom (ACE character creation, raw DDD response),
    0 unsupported.
- Receive dispatch routes every opcode through `s2c_coverage` /
  `game_event_coverage`. Typed and custom handlers keep their existing behavior;
  all remaining opcodes parse through the generated `asheron_rs::message`
  enums and emit `Parsed` instead of being dropped.
- `queue_c2s_message` exposes the uniform send path for any top-level
  `asheron_rs::message::C2SMessage`. Login request, enter-world request,
  enter-world, and logoff use it; `OutgoingMessageContent::C2S` serializes with
  `C2SMessage::write`. ACE character creation and the raw DDD up-to-date
  response remain documented exceptions; `GameAction` remains the nested raw
  helper path.
- Scripting conversion returns `Option` at every layer. `Parsed` messages are
  delivered to scripts as a generic WIT record with opcode, message name,
  sequence, optional `OrderedGameEvent` metadata, and the payload as JSON.
  Typed events now preserve the fields already present in Rust for
  `ItemCreateObject`, connecting/updating progress, disconnects, reconnects, and
  chat messages. Progress, disconnect, and reconnect filters let scripts
  subscribe to those formerly hidden lifecycle events. `Unhandled` and typed
  events with no WIT mapping are skipped
  rather than replaced with fake `LoginCreatePlayer { character_id: 0 }` / empty
  `TransientString` events.
- Typed receive conversions now preserve movement fields: `MovementPositionEvent` and
  `MovementPositionAndMovementEvent` carry `PositionPack` flags, velocity,
  placement id, and all four sequence numbers; `MovementPositionAndMovementEvent` and
  `MovementSetObjectMovement` carry the full `MovementData` blob. Existing WIT records
  were extended in sync (`position-flags`, `velocity`, `placement-id`, and the four
  sequences on `position-pack`); the `MovementData` blob itself is intentionally
  Rust-only and kept out of the script-facing WIT.
- Typed receive conversions now preserve flat weenie fields: `ItemCreateObject` now carries
  `plural_name`, `stack_size`, `max_stack_size`, `cooldown_id`, and `cooldown_duration`
  from `PublicWeenieDesc`, mirroring the same values into the WIT record.
- **Full descriptors to scripts.** `item-create-object-msg` carries `obj-desc` /
  `physics-desc` / `weenie-desc` as optional nested records (`obj-desc-msg`,
  `physics-desc-msg`, `public-weenie-desc-msg`) so scripts can react to
  object-instance-sequence tracking, state/scale changes, and container overflow
  (items-capacity vs contents). The flat scalar fields are kept; opaque
  `PackedDWORD` weenie-class-id/icon fields and `RestrictionDB` restrictions are
  deliberately excluded (parser discards the value / no WIT hash-table type).
- Typed receive conversions now preserve chat-blob fields: `TurbineChat` now carries
  `extra_data_size` and `h_result` alongside the existing fields.
- Typed receive conversions now preserve the simple fields they previously
  dropped: `LoginCharacterSet` status, deleted characters, Turbine chat flag, and
  Throne of Destiny flag; speech sender IDs and ranged speech range;
  `DDDInterrogation` supported languages; `ItemSetState` and
  `QualitiesPrivateUpdateInt` sequences; and the `HearDirectSpeech` secret flags
  and `TradeAddToTrade` side game-event fields. Existing WIT records were
  extended so scripts see the same data.

### Tests

- Coverage lists are unique and contain the expected 92/100/15 opcodes.
- Classification counts are pinned to the baseline above; a dedicated test
  asserts that no opcode is left ignored or unsupported, and every explicit
  custom reason is non-empty.
- Unknown S2C/game-event opcodes, short headers, and parse failures emit
  `Unhandled` events with useful reasons. The stable `net` log line is asserted
  verbatim.
- Parsed S2C and game-event messages preserve all fields and the
  `OrderedGameEvent` wrapper metadata; emote messages emit typed chat events.
- Game actions are parsed from serde-tagged JSON and queued uniformly; garbage
  input is rejected with `false`.
- Custom handlers still emit their typed events.
- Generic C2S serialization writes the declared opcode, and
  `queue_c2s_message` places a typed message on the outgoing queue.
- Scripting delivers `Parsed` events with JSON fields and game-event metadata,
  preserves typed `ItemCreateObject`, system lifecycle, chat, and receive-field
  fidelity details, and skips `Unhandled` plus typed events with no WIT mapping.
- Conversion tests assert that the newly restored receive fields survive both
  the `asheron-rs` -> `S2CEvent`/`GameEventMsg` step and the Rust -> WIT step.
- Full `ObjDesc`/`PhysicsDesc`/`PublicWeenieDesc` fields are preserved on the typed
  `ItemCreateObject` event and mirrored into the WIT record; wasm-script conversion tests
  (e.g. `item_create_object_full_descriptors_are_delivered_to_scripts`) assert that the
  flat weenie fields and the nested records both arrive at the script.

### Remaining gaps (intentional for this phase)

- No S2C, game-event, or C2S opcode is ignored or unsupported anymore. Messages
  without a dedicated typed event are available to Rust/JSON consumers and to
  scripts as `Parsed` JSON.
- Simple, movement, chat-blob, flat weenie, and full-descriptor receive fields
  are now preserved on typed Rust events and mirrored to WIT for the typed
  paths. The `movement-data` blob itself remains deliberately Rust-only (kept
  out of the script-facing WIT to keep payloads small).
- ACE character creation and the DDD up-to-date response still use custom byte
  formats, now pinned by layout tests.
- Game-action scripting now exposes a generic `send-game-action` function that
  accepts a serde-tagged `GameActionMessage` as JSON, alongside the existing
  per-action helpers.
- `S2CEvent::ItemOnViewContents` and `S2CEvent::PlayerContainersReceived` are
  consumed by the TUI and mirrored to WIT, but no client code constructs them
  yet — they remain dead events pending real producers.
- Full per-variant WIT codegen is still deferred; the typed records are flat
  and hand-written, with `Parsed` JSON as the full-fidelity fallback.
