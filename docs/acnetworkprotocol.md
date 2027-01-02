# AC network protocol notes

This document records the parts of the Asheron's Call UDP login/world-entry
protocol that gromnie implements and has verified so far. It distinguishes
what is directly observed from retail captures or a live retail client from
what is inferred from the ACE server implementation.

## How this has been confirmed

Sources of truth, in order:

1. **Live retail client test** against gromnie's server (`#132`): login,
   DDD/roster, world entry, and subsequent traffic complete successfully.
2. **Retail packet captures** in `etc/data/pcaps/`:
   - `login.pcap` — LoginRequest through DDDOnEndDDD and plain ACKs.
   - `entergameworld.pcap` — EnterWorldRequest, EnterGameServerReady,
     CreatePlayer/Position events.
   - A sample of 108 January 2017 captures from 9 servers (not in this
     repository), used for the client fragment and group details below.
3. **ACE server source** (`ACE.Server/Network/`):
   - `NetworkSession.cs` (`SendBundle`, `FlushPackets`, optional headers,
     ACK sequencing)
   - `GameMessageGroup.cs` (queue/group values)
   - `ServerPacket.cs`, `PacketFragment.cs`, `PacketFragmentHeader.cs`
     (packet/fragment limits and layout)
   - `DerethDateTime.cs`, `Entity/Timers.cs` (portal time)
4. **Automated tests**:
   - `crates/gromnie-server-core/tests/crypto.rs` verifies the
     checksums of the packets we build, with and without encryption.
     asheron-rs tests the checksum and ISAAC keys against a retail capture.
   - `tests/flow.rs`, `tests/unit_protocol.rs`, `tests/boundary.rs`, and
     `crates/gromnie-server-storage/tests/e2e_flows.rs` cover the login flow,
     ACK behavior, queue packing, and early EnterWorldRequest ordering.
5. **Repository test client** (`crates/gromnie-server-test-client`) logs in,
   enters the world, and exchanges chat against a local server. It reads
   `SERVER`, `ACCOUNT`, `PASSWORD`, `TICKET`, `LOGIN_ONLY`, `CHARACTER`,
   `CREATE`, `CHAT`, `EMOTE`, `SOUL_EMOTE`, `TELEPORT`, `AFK` and `AFK_MESSAGE`.
   When `TICKET` is set (non-empty) the client sends the login request with
   the GlsTicket auth type and the ticket as its secret instead of `PASSWORD`.
   `LOGIN_ONLY=1` stops after printing the `LoginLoginCharacterSet` roster,
   printing `SUCCESS: logged in` and exiting without entering the world.

## Packet and fragment layout

Every AC UDP datagram begins with the 20-byte **TransitHeader** (little-endian):

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | Sequence (`u32`) |
| 4 | 4 | Flags (`u32`) |
| 8 | 4 | Checksum (`u32`, placeholder `0xbadd70dd` before calculation) |
| 12 | 2 | RecipientId (`u16`) |
| 14 | 2 | TimeSinceLastPacket (`u16`, low 16 bits of portal time) |
| 16 | 2 | Size (`u16`, bytes after this 20-byte header) |
| 18 | 2 | Iteration/table (`u16`) |

Flag bits set optional headers/body fields immediately before the payload,
in the order ACE/asheron-rs read them (e.g. `ACK_SEQUENCE` adds a `u32`
acknowledged sequence; `TIME_SYNC` adds a `f64` server time; `CONNECT_REQUEST`
adds the connect-request block). `BLOB_FRAGMENTS` (0x4) means the body is one
or more fragments; `ENCRYPTED_CHECKSUM` (0x2) selects the ISAAC-keyed checksum.

The body of a `BLOB_FRAGMENTS` message is one or more back-to-back fragments.
Each fragment starts with a 16-byte header:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | Fragment Sequence (`u32`; one per application message) |
| 4 | 4 | Fragment Id (`u32`; `0x80000000` for server messages; client ids are described below) |
| 8 | 2 | Count (`u16`; number of fragments for this message) |
| 10 | 2 | Size (`u16`; 16-byte fragment header + data) |
| 12 | 2 | Index (`u16`; 0-based fragment index) |
| 14 | 2 | Queue/Group (`u16`) |
| 16 | n | Data: message opcode (`u32` LE) + message payload |

Confirmed in `login.pcap`:

- A single packet can carry multiple fragments. pkt08 contains
  `LoginLoginCharacterSet` (0xF658) followed by `LoginWorldInfo` (0xF7E1) in
  one packet.
- `Size` is the payload size after the 20-byte TransitHeader; each
  fragment's `Size` includes its own 16-byte header.
- Large messages use `Count`/`Index`; ACE caps a packet body at **464 bytes**
  and uses at most **448 bytes** of message data per fragment
  (`ServerPacket.MaxPacketSize` / `PacketFragment.MaxFragmentDataSize`).

Confirmed in the 108-capture sample:

- Clients kept to the same limits: up to 448 bytes of data per fragment and
  never more than 464 bytes after the packet header.
- All fragments of a message share its sequence and id. They often arrived out
  of order.
- About 10% of client packets with fragments held more than one.
- The low 24 bits of a client fragment's id are the message's sequence. The
  high byte was `0x23` for groups 4 and 5 and `0x03` for groups 2 and 3; its
  meaning is unknown.

## Checksums and ISAAC

The checksum and ISAAC keys come from `asheron_rs::network::crypto`, which is
tested against a known-good retail packet. The packets gromnie builds with them
are tested in `crates/gromnie-server-core/tests/crypto.rs`:

- `checksum(data)` starts with `data.len() << 16`, adds little-endian
  `u32` words, then adds any trailing bytes shifted into higher positions.
- A packet header checksum is computed over the 20-byte header with the
  checksum field replaced by `0xbadd70dd`.
- Payload checksum is the wrapping sum over every fragment of:
  `checksum(fragment_header) + checksum(fragment_data)`.
  Summing per fragment matters for multi-fragment packets.
- Plain packet checksum = header checksum + payload checksum.
- Encrypted packet checksum = header checksum + (payload checksum XOR ISAAC
  key), with the flag `ENCRYPTED_CHECKSUM` (`0x2`).
- Each side has its own ISAAC keys. The ConnectRequest supplies both seeds;
  gromnie creates fresh ones for each connection. Each side's first encrypted
  packet has sequence 2 and the first key.
- The client's key belongs to the packet's sequence: sequence 3 has the second
  key, and so on, also if packets get lost or arrive out of order.

gromnie-server checks this for everything that clients send:

- The handshake is plain: LoginRequest, and also ConnectResponse, though the
  client has the seeds by then.
- Messages, pings and everything else that a session consists of need the right
  key, and each key works once. Retail clients encrypted all of these.
- Retail clients also sent some packets with a plain checksum: ACKs, requests to
  send packets again, `CICMDCOMMAND` and `DISCONNECT`. The server ignores them,
  with two exceptions. A plain `DISCONNECT` ends the session if nothing encrypted
  follows within 30 seconds. And a packet that only asks for lost packets gets
  them or hears that they're gone, but only so often, as anyone could have sent it.
- A repeated LoginRequest gets the same answer again. Once the client has used
  its keys, it starts a new session instead, but only with the same account and
  password, and after 5 seconds without anything encrypted. With a
  [login ticket](server/experiments.md#signed-tickets), that takes a new one from
  whoever the account is linked to, as the used one doesn't count anymore.

Messages are handled in the order of their packets. If one is missing, those in later
packets wait. The server asks for it 0.2 seconds after a newer packet, and then every
0.6 seconds. After 120 seconds, or if the client rejects the request, it goes on
without it. Pings, acknowledgments and requests never wait.

`tests/crypto.rs` asserts that:
- gromnie's single- and multi-fragment encrypted packets verify the way the
  retail client checks them;
- unencrypted packets use the plain checksum.

## Portal time

`PortalYearTicks` is seconds since the retail world's final in-game day:

- epoch: `2017-01-31 12:00:00 EST` = `2017-01-31 17:00:00 UTC`
  (`1_485_882_000` Unix seconds);
- ACE computes it as
  `(DateTime.UtcNow.AddHours(-5) - retailDayLast_RealWorld).TotalSeconds`;
- TimeSync sends it as an `f64`, while packet header `Time` is
  `(u16)PortalYearTicks` and wraps every 65,536 seconds (~18.2 hours);
- gromnie uses the same conversion for ConnectRequest time, packet header
  time, ACKs, and the initial TimeSync.

## Queues / fragment groups

asheron-rs calls the field `GameMessageGroup`, as ACE does, though ACE also
calls it a **Queue**. Values observed or implemented:

| Value | ACE queue | asheron-rs name | Uses |
| --- | --- | --- | --- |
| `0x02` | ControlQueue | `Control` | C2S Object_SendForceObjdesc (0xF6EA) |
| `0x03` | WeenieQueue | `Weenie` | C2S OrderedGameAction (0xF7B1), all actions |
| `0x04` | LoginQueue | `Logon` | C2S character creation (0xF656), EnterWorldRequest (0xF7C8), EnterWorld (0xF657), log off (0xF653), Communication_TurbineChat (0xF7DE) |
| `0x05` | DatabaseQueue | `Database` | S2C DDDInterrogation (0xF7E5); C2S DDDRequestData (0xF7E3), DDDInterrogationResponse (0xF7E6); DDDOnEndDDD (0xF7EA) both ways |
| `0x09` | UIQueue | `UIQueue` | S2C CharacterList (0xF658), ServerName/LoginWorldInfo (0xF7E1), EnterGameServerReady (0xF7DF) |
| `0x0A` | SmartboxQueue | `SmartBox` | S2C generic game/object messages |

The C2S uses come from the 108-capture sample, where clients sent each message
type in only one group. The S2C uses were seen in `login.pcap` and
`entergameworld.pcap`.

ACE also defines `Invalid=0x00`, `EventQueue=0x01`, `SecureControl=0x06`,
`SecureWeenie=0x07`, `SecureLogin=0x08`, `Observer=0x0B`. Those values are
known from ACE, but their client-side ordering/dispatch behavior for gromnie
messages has not been capture-verified.

## Bundling, ordering, and ACKs

ACE's `NetworkSession` uses one current `NetworkBundle` per queue:

- Messages in the **same queue** enqueued in the same batch may share a
  packet. Different queues are never coalesced into one packet.
- Queues flush in ascending numeric order.
- Within a bundle, messages are packed in enqueue order while they fit within
  the 464-byte body limit, splitting individual messages at 448 data bytes.
  `UIQueue` stops at the first message that does not fit to preserve
  order; other queues may skip a non-fitting message and try later ones.
- ACK, TimeSync, and EchoResponse are optional packet headers written once on
  the first packet of a bundle. ACE normally sends ACKs on its header-only
  `InvalidQueue` bundle rather than inside arbitrary game-message packets.
- ACK-only server packets **reuse the current server sequence** and do not
  consume a new sequence (`FlushPackets` sets `Header.Sequence =
  PacketSequence.CurrentValue`). Confirmed in `login.pcap` pkt11, which ACKs
  the client's DDDOnEndDDD echo at the same server sequence as the preceding
  DDDOnEndDDD packet.
- Clients keep their packets until the server acknowledges them. Retail servers
  did that every 2.0 seconds with the number of the newest packet, however many
  had come, and repeated it if there weren't any. ACE has the same interval.
  Retail added it to another packet if it was just sending one. gromnie-server
  always sends it on its own. While a packet is missing, there's none, as the
  client couldn't send that one again afterwards.
- Clients may set `ACK_SEQUENCE` alongside `BLOB_FRAGMENTS`; the parser must
  handle the optional ACK field before fragments (`asheron-rs` handles this).

gromnie's `protocol::pack_s2c_messages` implements this queue-bundle packing
algorithm and `build_s2c_fragment_packet_from_fragments` emits the matching
fragment headers and per-fragment checksum. The server sends every message
through it, which splits the long ones. Only `LoginCharacterSet` +
`LoginWorldInfo` are sent in one packet; other messages get their own.

## Confirmed login / world-entry sequence

Observed in `login.pcap` + `entergameworld.pcap` and working with the retail
client:

1. C2S `LoginRequest` (flag `0x00010000`).
2. S2C `ConnectRequest` at packet sequence 0 with cookie, server/client seeds,
   and portal time.
3. C2S `ConnectResponse` carrying the cookie. Clients repeat it every third of a
   second until the server answers. ACE relies on that: it ignores this packet
   until it has checked the password.
4. S2C initial `TimeSync` at server sequence 2.
5. S2C `DDDInterrogation` (0xF7E5), DatabaseQueue 0x5, server sequence 3:
   `servers_region=1`, `name_rule_language=1`, `product_id=1`,
   `supported_languages=[0,1]`.
6. C2S `DDDInterrogationResponse` (0xF7E6), DatabaseQueue 0x5 (client may
   send plain keep-alive ACKs around this exchange).
7. S2C ACK for the DDD response.
8. S2C packet containing `LoginLoginCharacterSet` (0xF658) and
   `LoginWorldInfo` (0xF7E1) as two UIQueue 0x9 fragments.
9. S2C `DDDOnEndDDD` (0xF7EA), DatabaseQueue 0x5.
10. C2S `DDDOnEndDDD` echo (0xF7EA) -> S2C ACK.
11. C2S `LoginSendEnterWorldRequest` (0xF7C8), LogonQueue 0x4
    -> S2C `LoginEnterGameServerReady` (0xF7DF), UIQueue 0x9.
12. C2S `LoginSendEnterWorld` (0xF657) -> S2C character info/chat-channel
    events, welcome text, `LoginCreatePlayer` (0xF746) + player
    `ItemCreateObject` (0xF745), movement/position events, and welcome
    experience updates (see “World-entry messages implemented” below).

gromnie also accepts `LoginSendEnterWorldRequest` before the DDD response;
in that early-ordering path the post-DDD roster bundle is skipped, so the
server defers `LoginWorldInfo` until `LoginSendEnterWorld` and emits it before
`LoginCreatePlayer` (covered by a flow test).

## Known gaps / not yet confirmed

- ACE's timed bundle flushing (minimum time between bundles, 20-second
  TimeSync cadence) is simplified to request-driven
  immediate sends.
- Client behavior for queues other than 0x02-0x05, 0x09 and 0x0A is inferred
  from ACE, not verified against retail captures.
- The server reassembles C2S messages of up to 64 fragments, and holds up to 16
  incomplete ones per connection. Those limits are gromnie's own.

## Inspecting captures

`cargo run -p xtask -- pcap etc/data/pcaps/entergameworld.pcap` prints one
concise line per assembled message (direction, opcode, type, payload length,
fragment sequence/count, queue). Add `--raw` for payload hex or `--limit N`.
The tool uses asheron-rs's PCAP reader and generated opcode enums, but keeps
its own direction-scoped fragment assembly so multiple fragments (e.g. the
player description) and repeated fragment sequence numbers in both directions
are handled correctly.

## World-entry messages implemented

After `LoginSendEnterWorld` (0xF657), gromnie sends the messages the retail
client uses to populate character info, register chat channels, and create the
player object in the 3D world:

- `OrderedGameEvent` (0xF7B0, UIQueue 0x9): `Login_PlayerDescription` (0x0013)
  with name, level, experience, attributes/vitals, skills and skill credits,
  player options, the IDs of the items in the main pack, their total burden
  (`EncumbranceVal`) and the total of the coins (`CoinValue`). The list of
  equipped items is always empty.
- `OrderedGameEvent`: `Social_CharacterTitleTable` (0x0029, version 1 followed
  by display title and PackableList of titles — confirmed by
  `entergameworld.pcap`) and `Social_FriendsUpdate` (0x0021, empty full list).
- `OrderedGameEvent`: `Communication_WeenieError` (0x028A) with
  `TurbineChatIsEnabled` (0x051D), then per channel
  `Communication_WeenieErrorWithString` (0x028B) with
  `YouHaveEnteredThe_Channel` (0x051B) and `Communication_ChatRoomTracker`
  (0x0295) carrying the General/Trade/LFG/Roleplay channel ids.
- `Communication_TextboxString` (0xF7E0) welcome message and
  `Qualities_PrivateUpdateInt` (0x02CD) Age update.
- `Login_CreatePlayer` (0xF746, SmartBoxQueue 0xA) followed by
  `Item_CreateObject` (0xF745, SmartBoxQueue 0xA) for the player creature with
  name, physics state/flags, the body setup id selected by the character's
  heritage/gender at creation, and the place where characters arrive in the
  town chosen at creation (`towns.rs`), such as `0xA9B40019` in Holtburg. The
  client draws the town from its own cell/portal DATs, without any
  server-supplied DAT or DDD data.
- `Movement_PositionEvent` (0xF748) with the same PositionPack
  (including orientation quaternion and IsGrounded flag). Remember that
  PositionPack orientation presence bits are inverted (`OrientationHasNoW/X/Y/Z`):
  a set bit means that the value isn't sent. asheron-rs reads and writes them that way.
- `Item_CreateObject` for each item in the main pack, after the player and their
  position. It names the player as its container and has no position. Then, for
  each side pack, `Item_OnViewContents` (0x0196) with the IDs of what's in it,
  and an `Item_CreateObject` for each.

## Character creation

The server never creates a character by itself. A new account gets an empty
`LoginLoginCharacterSet` (0xF658), and the player has to create a character with
C2S `Character_SendCharGenResult` (0xF656). The server answers with S2C
`Character_CharGenVerificationResponse` (0xF643):

- Success: `u32` 1 (OK), then the character's id, name and seconds until
  deletion. A new `LoginLoginCharacterSet` follows.
- Refusal: only the `u32` reason. No character set follows. asheron-rs can't
  read refusals, so gromnie-client decodes them itself.

| Reason | Name | When gromnie-server sends it |
| --- | --- | --- |
| 3 | NameInUse | Any account has a character with that name, whatever its case |
| 4 | NameBanned | The name breaks the rules below |
| 5 | Corrupt | The skills are impossible: too expensive, unknown or retired, or not 55 of them. Or an attribute isn't from 10 to 100, or they're more than 330 in all; those of Olthoi aren't checked. Or the starting town isn't one of the client's five start areas |
| 6 | Corrupt_0x0006 (ACE's DatabaseDown) | The character couldn't be stored |
| 7 | AdminPrivilegeDenied | Never |

The rules are those that the retail client applies while the player types:

- At most 32 characters: ASCII letters, spaces, hyphens and apostrophes.
- No two spaces in a row, and a letter on both sides of each hyphen.
- A letter next to each apostrophe, which can't come first or be doubled.

The server drops spaces around the name and fixes its case instead of refusing
it: `bob` becomes `Bob`. Players choose the case of the first letter of later
words, and of the letter after prefixes such as `Mc`. Roman numerals stay as
they are. The response has the name that was stored.

## Basic player appearance / setup

Character creation establishes the player's appearance setup:

- `Character_SendCharGenResult` (0xF656) is parsed (both protocol.xml and ACE
  layouts) for the character name plus `HeritageGroup` and `Gender`. The
  server persists those fields and derives `PhysicsDesc.SetupId` from the
  retail CharacterGenerator table (human heritages share setup `0x02000001`
  for male and `0x0200004E` for female; non-human heritages have their own
  setups).
  It also stores the chosen face, hair, skin and clothes (`looks.rs`), and the
  starting town (`towns.rs`).
- On successful creation the server sends
  `Character_CharGenVerificationResponse` (0xF643, OK) with the new character
  id/name and then re-sends `LoginLoginCharacterSet` (0xF658).
- On world entry the persisted setup is sent in the player
  `Item_CreateObject`'s `PhysicsDesc.SetupId`; `Login_PlayerDescription`
  also carries `HeritageGroup` and `Gender` int properties.
- The same `Item_CreateObject` has an `ObjDesc` with the palettes, textures and
  models of the chosen face, hair, eyes, skin and clothes, if the operator
  imported what players can choose from (`looks/tables.rs`). Without that, it's
  empty and the client shows the basic body model.

The clothes are only part of the look. Nobody can wear items yet, and there are
no objects in the world other than players.
