# gromnie-server — unhandled-feature sketch

Ordered by value. Everything here is *sketched*, not implemented — see the
"Status" note at the bottom. All items reuse the existing worker framing,
the per-account state in `lib.rs`, and the gromnie-client's existing
S2C handlers (all of which exist already; the worker just never sends
the messages to trigger them).

Already implemented: /say (Communication_Talk 0x15) and /tell
(Communication_TalkDirectByName 0x5D) echoed as `Communication_TextboxString`.

---

## 1. Emotes (highest value, small)

### 1a. Communication_Emote / Communication_SoulEmote

- **Client sends** (Ordered_GameAction 0xF7B1, nested): `Communication_Emote`
  0x1DF or `Communication_SoulEmote` 0x1E1, payload = single string (`message`).
- **Server does**: echo back `Communication_HearEmote` (0x1E0) or
  `Communication_HearSoulEmote` (0x1E2) — both structs are
  `{ sender_id: ObjectId, sender_name: String, text: String }` — with the
  character's id and name.
- **Client side**: already handles both messages (emits
  `S2CEvent::HearEmote` / `S2CEvent::HearSoulEmote`). Only missing piece:
  a `GromnieClient::emote()` / `soul_emote()` helper that constructs the
  nested game action via `GameActionMessage::CommunicationEmote { message }`
  (and `CommunicationSoulEmote`) and a `CHAT_EMOTE` env-var hook in the
  test client.
- **Effort**: small. ~1 new enum variant path in `protocol.rs` parse, one
  send helper in `lib.rs`, one client helper.

### 1b. Upgrade /say / /tell echo to HearSpeech (0x2BB)

- `Communication_HearSpeech` = `{ message, sender_name, sender_id: ObjectId,
  type: ChatFragmentType }` — the standard "player speaks" message, carried
  as both `GameEventMsg` and `S2CEvent::HearSpeech` (already handled).
- The server currently echoes say/tell as `Communication_TextboxString`.
  Worth ALSO sending `Communication_HearSpeech` (or switching to it) so the
  client emits `S2CEvent::HearSpeech` and displays "Hero says: ...".
- Double-echo (TextboxString + HearSpeech) risks double-display in real
  clients; switch, don't double up.
- **Effort**: small. Swap the existing `send_chat_textbox_string` path for
  a `send_hear_speech` helper with the same ChatFragmentType mapping.

### 1c. Turbine chat (0xF7DE) — likely skip, "investigate only"

- C2S + S2C `Communication_TurbineChat` with blob-dispatch variants
  (Type1 = room/display/text, Typed3 = channel relay, Typed5 = friend
  group admin). Payload is a 25-byte header + tagged blob — parseable with
  asheron-rs's full structs (they're in the crate).
- Only useful with real multi-player channel state; the client's handlers
  for it are sparse. **Recommend: do not implement.** Document the opcode,
  log it, move on. Revisit if the client supports parsing S2C
  Communication_TurbineChat.

## 2. Teleportation

### 2a. Effects_PlayerTeleport (S2C 0xF751) + Movement_PositionAndMovementEvent (0xF619)

- **Client sends** (Ordered_GameAction 0xF7B1, nested): teleport game actions:
  - `Character_TeleToPKArena` (0x27) / `Character_TeleToPKLArena` (0x26) — empty payload
  - `Character_TeleToLifestone` (0x63) — empty payload
  - `House_TeleToHouse` (0x262) / `House_TeleToMansion` (0x278) — empty payload
  - `Character_TeleToMarketplace` (0x28D) — empty payload
  - `Advocate_Teleport` (0xD6) — `{ object_id: String, destination: Position }`
- **Server does**: pick a deterministic destination (e.g. arena origin at
  landcell 0, 0,0,0 or a fixed "teleport destination" patch), reply with:
  1. `Movement_PositionAndMovementEvent` (0xF619): `{ object_id, position:
     PositionPack, movement_data: MovementData { ... } }` — lands the
     player. The client handles this as `S2CEvent::MovementPositionAndMovementEvent`.
  2. `Effects_PlayerTeleport` (0xF751): `{ object_teleport_sequence: u16 }`
     — the client logs + emits `S2CEvent::EffectsPlayerTeleport` (already handled).
- **Client side**: no helpers today — add `GromnieClient::teleport_to(
  TeleportTarget)` (or `teleport_to_arena()` / `teleport_to_lifestone()`)
  that constructs the right nested game action, plus test-client env var
  `TELEPORT=<arena|lifestone>`.
- **Effort**: small-to-medium. Mostly the "which game action" decision and
  the MovementData struct; no game logic needed (in-world position is faked
  the same as the current sentinel "hero stands at origin").

### 2b. MovementGameAction echo (0x??) — do not bother

- Server doesn't simulate movement; nonsense to echo `MovementDoMovementCommand`.
  Explicitly out of scope.

## 3. Other cheap chat-adjacent wins

### 3a. Communication_ModifyCharacterSquelch / ModifyAccountSquelch (0x58 / 0x59) — trivial ack

- Client sends when user mutes/unmutes. Server can just reply nothing /
  ack — client doesn't seem to expect a reply (verify; it may expect S2C
  0xF7E1-ish ack). Cheap to verify via the unhandled-message log.

### 3b. Communication_SetAFKMode / SetAFKMessage (0xF / 0x10) — trivial ack

- Client sends when user enters AFK. No meaningful server behavior in a
  prototype; log-and-ignore with a clear "UNHANDLED_ORDERED_GAME_ACTION"
  reason is sufficient. Optionally log the AFK status change at INFO level.

### 3c. Channel broadcast (Communication_ChannelBroadcast 0x147) — later

- Requires channel state (channels, membership). Out of scope for the
  sentinel-character prototype; log and move on.

## Out of scope for this prototype

- Combat (all Combat_* actions), qualities (every Qualities_* S2C), inventory
  (Item_* S2C), houses (House_* S2C), fellowship/house/allegiance S2C
  messages, DDD_DataMessage/ErrorMessage, admin flows, Ordered_GameEvent
  (0xF7B0) — the outer envelope for server-to-client game events.

## Recommended build order

1. Emotes (1a) + HearSpeech swap (1b) + client emote helper + test-client
   env var (`EMOTE=text`). Verify: test client prints `HearEmote`.
2. Teleport (2a) + client helper + test-client env var (`TELEPORT=arena`).
   Verify: test client logs teleport effect event + moves position.
3. AFK/squelch acks (3a/3b) — cheap; piggyback on the logging work.
4. Turbine chat (1c) — only if the client gains real parsing support.

## Status

All items are unimplemented. Unhandled messages from each of these paths
already log clearly (`UNHANDLED_ORDERED_GAME_ACTION` with action opcode,
payload hex preview; `UNHANDLED_MESSAGE` with opcode name for full
fragments), so an agent attached to the dev server can see exactly what
the client sends and verify a fix per the protocol-coverage table in
`PROTOCOL.md`.

---

## Status — implemented 2026-12-19

- ✅ 1a. Communication_Emote (0x1DF) / Communication_SoulEmote (0x1E1) → echo
  `Communication_HearEmote` (0x1E0) / `Communication_HearSoulEmote` (0x1E2)
  with sender id + name + text. Client helper `emote()` / `soul_emote()`;
  test client `EMOTE=` / `SOUL_EMOTE=` env vars.
- ✅ 1b. /say and /tell now echo via `Communication_HearSpeech` (0x2BB)
  (switched from Communication_TextboxString). Same ChatFragmentType
  mapping (Speech / OutgoingTell). Client emits S2CEvent::HearSpeech.
- ⚠️ 1c. Turbine chat (0xF7DE) — intentionally not implemented.
- ✅ 2a. Teleport — six empty-payload game actions (PKL arena 0x26, PK arena
  0x27, Lifestone 0x63, House 0x262, Mansion 0x278, Marketplace 0x28D) relocate
  the actor to the sentinel origin and reply with
  `Movement_PositionAndMovementEvent` (0xF619, MovementDataType0) +
  `Effects_PlayerTeleport` (0xF751, sequence 1). Client helper
  `teleport_to(TeleportTarget::...)`; test client `TELEPORT=` env var.
- ✅ 3. AFK/squelch acks — `Communication_SetAFKMode` (0xF),
  `Communication_SetAFKMessage` (0x10), `Communication_ModifyCharacterSquelch`
  (0x58), `Communication_ModifyAccountSquelch` (0x59) accepted and logged.
  Client helper `set_afk_mode()` / `set_afk_message()`; test client `AFK=` /
  `AFK_MESSAGE=` env vars. No state change applied (fire-and-forget).
- ⬜ Advocate_Teleport (0xD6) — has a payload (object_id + position); only
  supported empty-payload teleports are handled.
- ⬜ Turn to position / turn to object (MoveTo$270/0x271, TurnTo$270/0x271,
  TurnTo$272...) and `Movement_SetObjectMovement` (0xF74C) — the "move around"
  feature; needs a real position model.
