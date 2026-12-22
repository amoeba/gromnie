# gromnie-server — C2S/S2C protocol coverage

Every message in asheron-rs 0.2.0 (`C2SMessage` and `S2CMessage` in
`generated/enums/mod.rs`), classified for the gromnie-server worker.

"Supported" means: the worker parses it and replies/acts correctly.
"Not supported" means the datagram arrives and is logged (see
`UNHANDLED_MESSAGE` below) and otherwise ignored.

## C2S — client → server

### Supported

| Opcode | Message | Notes |
|---|---|---|
| — (flags 0x10000) | LoginRequest (handshake packet, not in enum) | CustomLoginRequest parsed; any credentials accepted; account auto-created |
| 0xF656 | Character_SendCharGenResult | Standard (asheron-rs) format, with an ACE-format fallback for the gromnie test client |
| 0xF657 | Login_SendEnterWorld | Parsed; drives world entry |
| 0xF7C8 | Login_SendEnterWorldRequest | Empty payload; drives LoginEnterGameServerReady |
| 0xF7E6 | DDD_InterrogationResponseMessage | Only the "up to date" sub-case is handled (other iterations logged and ignored) |
| 0xF7B1 | Ordered_GameAction | Nested `Communication_Talk` (0x15) and `Communication_TalkDirectByName` (0x5D) are echoed back as `Communication_HearSpeech` lines; `Communication_Emote` (0x1DF) and `Communication_SoulEmote` (0x1E1) are echoed back as `Communication_HearEmote` (0x1E0) / `Communication_HearSoulEmote` (0x1E2); the six empty-payload teleport actions (0x26/0x27/0x63/0x262/0x278/0x28D) relocate the actor to the origin and reply with `Movement_PositionAndMovementEvent` + `Effects_PlayerTeleport`; AFK/squelch actions (0xF/0x10/0x58/0x59) are accepted and logged; nested `Character_LoginCompleteNotification` (0xa1) is known-and-ignored. All other nested game actions are logged as `UNHANDLED_ORDERED_GAME_ACTION` |

### Not supported

| Opcode | Message | Category |
|---|---|---|
| 0xF653 | Login_LogOffCharacter | Login lifecycle |
| 0xF655 | Character_CharacterDelete | Character management |
| 0xF6EA | Object_SendForceObjdesc | Items |
| 0xF7CC | Admin_SendAdminGetServerVersion | Admin |
| 0xF7CD | Social_SendFriendsCommand | Social |
| 0xF7D9 | Admin_SendAdminRestoreCharacter | Admin |
| 0xF7DE | Communication_TurbineChat | Turbine chat |
| 0xF7E3 | DDD_RequestDataMessage | DDD |
| 0xF7EA | DDD_OnEndDDD | DDD |
| 0xF7EB | DDD_EndDDDMessage | DDD |

Also unsupported: all nested game-action opcodes inside Ordered_GameAction
(~120: Combat, Magic, Inventory, Movement, Fellowship, House, Allegiance,
Writing, Admin, Character, Game, etc.) — logged per message.

## S2C — server → client

### Supported (sent by the worker)

| Opcode | Message | Notes |
|---|---|---|
| — (flags 0x40000) | ConnectRequest (handshake packet, not in enum) | ConnectRequestHeader: server_time f64, cookie u64, net_id i32, outgoing seed, incoming seed, unknown |
| 0xF7E5 | DDD_InterrogationMessage | Sent at handshake |
| 0xF658 | Login_LoginCharacterSet | Sent at character select (and again after character creation) |
| 0xF7DF | Login_EnterGame_ServerReady | Empty payload |
| 0xF7E1 | Login_WorldInfo | connections 1/1, world_name "gromnie" |
| 0xF746 | Login_CreatePlayer | Character's ObjectId |
| 0xF748 | Movement_PositionEvent | PositionPack at origin (landcell 0, 0,0,0) |
| 0x1E0 | Communication_HearEmote | Emote echo (sender id, name, text) |
| 0x1E2 | Communication_HearSoulEmote | Soul emote echo |
| 0x2BB | Communication_HearSpeech | Say (Speech) and tell (OutgoingTell) echo with sender id + name |
| 0xF619 | Movement_PositionAndMovementEvent | MovementDataType0 at origin (teleport) |
| 0xF751 | Effects_PlayerTeleport | object_teleport_sequence 1 (teleport) |

### Not supported (not sent; the client may still receive others)

Entire categories, not individual messages:

- **Login lifecycle beyond the flow**: Login_AwaitingSubscriptionExpiration (0xF651),
  Login_LogOffCharacter (0xF653), Login_AccountBanned (0xF7C1), Login_AccountBooted (0xF7DC)
- **Character/visual**: Character_CharGenVerificationResponse (0xF643),
  Character_SetPlayerVisualDesc (0xF630), Character_CharacterDelete (0xF655),
  Character_CharacterError (0xF659), Character_ServerSaysAttemptFailed (0x00A0)
- **Combat**: Combat_HandlePlayerDeathEvent (0x019E)
- **Qualities** (36 messages, 0x01D1–0x02EA): Private/Remove Int, Bool, Float, String, DataId,
  InstanceId, Position, Int64; Update Int, Bool, Float, String, DataId, InstanceId, Position,
  Skill, SkillLevel, SkillAC, Attribute, AttributeLevel, Attribute2nd, Attribute2ndLevel
- **Communication**: Communication_HearRangedSpeech (0x02BC), Communication_TurbineChat (0xF7DE)
- **Movement**: Movement_SetObjectMovement (0xF74C), Movement_VectorUpdate (0xF74E)
- **Items/inventory**: Item_ObjDescEvent (0xF625), Item_CreateObject (0xF745),
  Item_DeleteObject (0xF747), Item_ParentEvent (0xF749), Inventory_PickupEvent (0xF74A),
  Item_SetState (0xF74B), Item_UpdateObject (0xF7DB), Item_ServerSaysRemove (0x0024),
  Item_UpdateStackSize (0x0197)
- **Effects**: Effects_SoundEvent (0xF750), Effects_PlayScriptId (0xF754), Effects_PlayScriptType (0xF755)
- **Admin**: Admin_Environs (0xEA60), Admin_ReceiveAccountData (0xF7CA),
  Admin_ReceivePlayerData (0xF7CB)
- **DDD**: DDD_DataMessage (0xF7E2), DDD_ErrorMessage (0xF7E4), DDD_BeginDDDMessage (0xF7E7),
  DDD_OnEndDDD (0xF7EA)
- **Game events**: Ordered_GameEvent (0xF7B0) — the outer envelope for nested
  server-sent game events is not sent

## Unhandled-message logging

The worker logs a single line for every datagram it cannot handle, e.g.:

```
UNHANDLED_MESSAGE phase=AwaitLogin frag_id=1 flags=0x00000004 opcode=0xf7ea (DDD_OnEndDDD) size=5 payload=01 02 03 04 05
```

Fields: phase, flags, opcode hex + name (`name_of_c2s_opcode`), payload size,
hex preview of the first 32 payload bytes (or the raw datagram for
unparseable packets). Ordered_GameAction inner opcodes produce
`UNHANDLED_ORDERED_GAME_ACTION opcode=0xNNNN size=N payload=...`, and parse
failures produce `UNPARSEABLE_CHARGEN_RESULT` / `UNPARSEABLE_ORDERED_GAME_ACTION`
with the raw payload preview.

Non-Silent (known and ignored): Character_LoginCompleteNotification (0xa1) —
normally sent after world entry — is silenced.
