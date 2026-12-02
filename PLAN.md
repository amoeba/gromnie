# Protocol completeness and uniformity audit

Date: 2026-11-29

## Question

Can gromnie receive and send every protocol message in a complete and uniform way?

## Verdict

**No.** The protocol layer is neither complete nor uniform.

The tables below are the original audit that motivated phase 1. Since then,
every opcode has a receive and send path (see
[Implementation status](#implementation-status-2026-11-29)). The remaining
receive-side gap is field fidelity in the typed conversion paths; the remaining
send-side gap is a generic nested game-action API. Silent omission is no longer
the problem.

Scope: the pinned protocol library `asheron-rs = "=0.2.0"` (`Cargo.toml:38`), whose generated enums define the protocol surface available to this workspace:

- 92 top-level S2C messages
- 100 nested `GameEvent` variants (inside `OrderedGameEvent`)
- 15 top-level C2S messages
- 156 `GameActionMessage` variants

## Receive coverage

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

There is no raw-network event fallback — only a TODO acknowledging this (`client.rs:1358-1360`).

## Send coverage

| Protocol layer | Defined | Reachable from gromnie |
|---|---:|---|
| Top-level C2S messages | 15 | 5 typed variants; the DDD response is hand-packed raw bytes (`crates/gromnie-client/src/client/constants.rs:19-23`) |
| Game actions | 156 | All can be queued natively via `queue_game_action` (`client.rs:604-620`), but scripting exposes only ~12 game-action helpers (`crates/gromnie-scripting-api/src/wit/gromnie-script.wit:372-422`) |

The outgoing queue is a closed six-variant enum (`crates/gromnie-client/src/client/messages/queue.rs:5-20`) with a matching branch in `send_outgoing_message` (`client.rs:1076-1107`). Adding a new top-level C2S message therefore requires editing multiple places rather than passing a `C2SMessage` to a generic sender.

## Uniformity problems

1. **Two different handler contracts.** `MessageHandler` requires each S2C handler to emit its own `ProtocolEvent` (`crates/gromnie-client/src/client/message_handler.rs:6-26`); `GameEventHandler` has the dispatcher emit it automatically (`crates/gromnie-client/src/client/game_event_handler.rs:11-23,74-82`). Both are documented as "the" uniform pattern.
2. **Wildcard matches hide drift.** Both dispatch matches end in `_ =>` arms. Adding a variant to `asheron-rs` will not fail compilation — it will silently join the unhandled pile.
3. **Errors are swallowed.** Every `dispatch_message`/`dispatch_game_event` call ends in `.ok()`; parse failures are logged only.
4. **Script event loss is worse than omission.** `s2c_event_to_wit` maps 12 of 20 Rust variants; unrecognized variants return a fake `LoginCreatePlayer { character_id: 0 }` (`crates/gromnie-scripting-host/src/wasm/wasm_script.rs:489-493`). The comment says it is filtered, but `client_event_to_wasm` (`wasm_script.rs:265-278`) performs no filtering, so scripts receive a bogus event. `ItemDeleteObject`, `ItemSetState`, `QualitiesPrivateUpdateInt`, `TextboxChatMessage`, `TurbineChat`, and `CharacterLogOff` are affected.
5. **Two dead event variants.** `S2CEvent::ItemOnViewContents` and `PlayerContainersReceived` are consumed by the TUI (`crates/gromnie/src/app.rs:583,603`) but never constructed by the client.
6. **Field loss in conversions.** For example, `TradeAddToTrade` drops `side` (`protocol_conversions.rs:254-260`), `CommunicationHearDirectSpeech` drops `secret_flags` (`protocol_conversions.rs:205-215`), and WIT `ItemCreateObjectMsg` keeps only `object_id` and `name` (`wasm_script.rs:384-389`) despite the Rust event carrying eight fields.
7. **Two WIT copies** (`crates/gromnie-scripting-api/src/wit/gromnie-script.wit` and `crates/gromnie-scripting-host/src/wit/gromnie-script.wit`) are currently byte-identical, and a test now enforces that.

## Tests do not guard completeness

Existing protocol tests cover a few conversions and one game-event dispatch (`protocol_conversions.rs:320-481`, `client.rs:2578-2648`). There is no test that enumerates the dependency's message enums and asserts a handler/sender exists for every variant, so the gaps above are silent by design.

## What would make the answer "yes"

1. **Exhaustive receiver registry:** one dispatch table keyed by `S2CMessage`/`GameEvent` variant, with no wildcard fallback; a CI parity test enumerating all 92 + 100 variants and asserting registration.
2. **One dispatch abstraction:** have S2C and game-event paths share the same parse -> emit -> handle contract; convert the five hand-rolled S2C paths into handlers, keeping the tolerant boot-message parser as an explicitly documented exception.
3. **Raw fidelity fallback:** emit a `RawNetworkMessage` (or equivalent) for unhandled/unparseable messages instead of dropping them.
4. **Uniform sender:** add `OutgoingMessageContent::C2S(C2SMessage)` plus `queue_message(C2SMessage)`, and expose a generic game-action API to scripts instead of per-action WIT functions.
5. **WIT parity enforcement:** generate or test WIT <-> Rust event parity, eliminate the placeholder fallback, and add fields currently lost in conversions.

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
8. This phase focuses on typed receive-side field fidelity. Low-risk scalar and
   list fields land first; movement blobs and complex object descriptors stay
   deferred until the simple gaps are closed.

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
  `ItemCreateObject` event and mirrored into the WIT record; wasm-script conversion
  tests assert that the flat weenie fields and the nested records both arrive at the script.

### Remaining gaps (intentional for this phase)

- No S2C, game-event, or C2S opcode is ignored or unsupported anymore. Messages
  without a dedicated typed event are available to Rust/JSON consumers and to
  scripts as `Parsed` JSON.
- Simple, movement, flat weenie, chat-blob, and full-descriptor receive fields are
  now preserved on typed Rust events and mirrored to WIT for the typed paths.
  Remaining complex cases: the `movement-data` blob field is deliberately Rust-only
  (kept out of the script-facing WIT to keep payloads small).
- A few typed Rust events still have no WIT variant (`ItemDeleteObject`,
  `ItemOnViewContents`, `PlayerContainersReceived`, `ItemSetState`,
  `QualitiesPrivateUpdateInt`, `CharacterLogOff`), so scripts skip those typed
  events. Messages with no typed Rust event continue to use generic `Parsed`
  JSON, which remains the full-fidelity fallback.
- ACE character creation and the DDD up-to-date response still use custom byte
  formats, now pinned by layout tests.
- Game-action scripting now exposes a generic `send-game-action` function that
  accepts a serde-tagged `GameActionMessage` as JSON, alongside the existing
  per-action helpers.
