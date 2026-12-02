# The gromnie API: a practical guide

This guide is a practical path to your first in-game program. It reflects the ergonomics
recommendations in [`ingame-api.md`](./ingame-api.md) §2.7–2.8 (async loop,
`Ctx` carrying state, harness-owned state, factory helpers). Anything marked
**[proposed]** does not exist in the repo yet.

The recommended shape is informed by two well-trodden Rust references:
[poise/serenity](https://github.com/serenity-rs/poise) (single async `event_handler`
+ `framework.user_data` state) for the event loop, and
[oxidized-client-headless](https://github.com/oxidized-mc/client-headless) (builder-pattern
client + high-level program API) for the construction flow.

## 1. Mental model

A program is a struct holding its own logic state, plus an `async fn on_event` that
reads events off the bus and issues actions through a `Ctx` handle. The
harness owns everything that's shared: connection, lifecycle, event bus, the
spellbook/enchantment state, and action construction.

```
server ──► gromnie-client ──► EventWrapper ──► EventBus ──► harness ──► your program (&Ctx)
              ▲                                                     │
              └──────────── SimpleClientAction (action_tx) ◄────────┘
```

## 2. Layout

**[proposed]** a new `gromnie-api` crate holds the harness and example programs;
binaries in `gromnie-cli` link it. Existing pieces stay where they are:

| Concern | Crate |
| --- | --- |
| `ProtocolEvent` / `SimpleClientAction` types | `gromnie-events` |
| Action dispatch to acprotocol | `gromnie-client` |
| Event bus, consumer tasks, lifecycle | `gromnie-runner` |
| The harness, `Event`, `Ctx`, `State`, examples | `gromnie-api` (new) |
| Binaries | `gromnie-cli` |

## 3. A program, in the shape we want

Hand-written, when the program is stateful or needs async logic:

```rust
struct AutoResponder { auto_reply: String }

impl AutoResponder {
    async fn on_event(&mut self, ev: Event, ctx: &Ctx) -> Result<()> {
        if let Event::Tell { sender, .. } = ev {
            ctx.tell(&sender, &self.auto_reply).await?;
        }
        Ok(())
    }
}

// No `trait` — a plain struct with an inherent `on_event` is the ergonomic
// surface. (The sketch deliberately removes the trait: an in-game program is
// *mostly* an async fn.)
```

The simple shapes have factory helpers, so you can write the whole thing in
one line — `gromnie_api::auto_respond(Regex::new("^hi")?, "hello!")` for an
auto-responder, `gromnie_api::cast_on_tell(Regex::new("life")?, 123)` for
cast-on-tell — but anything stateful keeps the hand-written `impl`.

The harness gives you a `Ctx` handle per event (`ctx.say/tell/cast_self`,
plus read-only accessors like `ctx.state()`/`ctx.in_world()`), and a stream of
program-relevant `Event`s — non-relevant protocol noise is filtered before it
reaches you. **You never** touch `SimpleClientAction`, `EventEnvelope`, or the
client loop yourself. (No `State` param: the program reads it through
`ctx.state()`.)

To run it end to end:

```rust
let config = Config::from_file("config.toml")?;
let program = gromnie_api::auto_respond(Regex::new("^hi")?, "hello!");

let runtime = Runtime::builder()
    .server(config.server)
    .character(config.character)
    .program(program)
    .build()
    .await?;
runtime.run().await?;
```

## 4. The `Ctx` handle

```rust
impl Ctx<'_> {
    pub async fn say(&self, message: &str) -> Result<()>;
    pub async fn tell(&self, name: &str, message: &str) -> Result<()>;
    pub async fn cast(&self, spell_id: u32, target: SpellTarget) -> Result<()>;
    pub async fn cast_self(&self, spell_id: u32) -> Result<()>;   // no target arg
    pub fn state(&self) -> &State;     // spellbook, enchantments, in_world
    pub fn in_world(&self) -> bool;
    pub fn uptime(&self) -> Option<Duration>;
    pub fn me(&self) -> Option<&str>;     // = character_name()
    pub fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) -> JoinHandle<()>;
}
```

`cast()` validates the spell against the spellbook before sending and refuses
(with a tell-back to the operator) when the character doesn't have it. Spell
book state is owned by the harness (see below) — programs query it, never re-track
it.

## 5. The spell-book state (for casting)

Protocol facts (see the sketch §2.3):

- The spell list lives in `ACQualities.spell_book`:
  `PackableHashTable<LayeredSpellId, SpellBookPage>`, where
  `LayeredSpellId = { id: SpellId /* u16 */, layer: u16 }`.
- `ACQualities.enchantments` (`EnchantmentRegistry`) tracks active enchantments;
  `MagicUpdateSpell` / `MagicRemoveSpell` game events carry `LayeredSpellId`.
- gromnie today does not surface `ACQualities` at all. **[proposed]** capture
  it at login and expose it as a `ProtocolEvent::SpellBook { ... }` variant;
  the harness then maintains:

```rust
pub struct SpellBook { inner: HashMap<LayeredSpellId, SpellBookPage> }
pub struct ActiveSpells { inner: HashMap<LayeredSpellId, Enchantment> }
```

Programs read `ctx.state().spellbook` for validation; the *refusal path* lives
next to `ctx.cast()` so every caller gets it for free.

## 6. Testing

**[proposed]** a `TestHarness` (composing a `RecordingCtx` and a recording
`Vec<SimpleClientAction>` sink, mirroring `load-tester`'s plumbing): feed
`Event`s straight in and assert the actions and the state. No server, no
IPC:

```rust
let mut harness = TestHarness::new(AutoResponder::new("hi!"));
harness.feed(Event::Tell { sender: "X".into(), message: "hey".into() });
assert!(matches!(harness.actions().as_slice(),
    [SimpleClientAction::SendChatTell { recipient_name: n, .. }] if n == "X"));
```

`TestHarness::without_spell(123)` swaps the state for one missing spell 123 —
the refusal branch, in one line.

## 7. Ergonomic notes

- `on_event` takes `(ev, ctx)` — no state parameter. State is read through
  `ctx.state()` (harness-owned, read-only); your own logic state stays in
  `self`.
- `ctx.cast(id, target)` validates against the spellbook; `ctx.cast_self(id)`
  covers the common case. Never hand-check the spellbook or construct
  `SimpleClientAction::CastSpell`.
- `ctx.spawn(future)` is the escape hatch for timers/re-arms (tracked, aborted
  on shutdown). Everything else stays in the handler.
- Multi-program: `Runtime::builder().program(a).program(b)` — one connection, one bus,
  one shared character state; programs never share each other.
- Config comes from `Config::from_file("config.toml")`; secrets from env.

## 8. What NOT to do

- Don't extend the WASM scripting system (`gromnie-scripting-*`) to cover programs
  — it's for live-reloadable scripts, not stateful programs.
- Don't parse `ACQualities` in the program — the conversion lives in
  `gromnie-client`/`gromnie-events`.
- Don't hand-construct `SimpleClientAction` in program code — the `Ctx` handle
  exists for that.
- Don't write `handle_event`-style sync code if you can avoid it — prefer the
  async loop; that's the default ergonomic surface.

## 9. Open questions

- Exact cast payload (targeted vs untargeted, `layer`, object-id selection) —
  needs a protocol spike; the existing cast path lives behind the
  scripting-host's separate `game_action_tx` and is a spike starting point,
  not a copy-paste target.
- Concurrency model: multiple programs on one bus (dev) vs one program per process
  (prod).
- Whether factory sugar (`auto_respond`, `cast_on_tell`) is enough in v1, or
  whether a `macro_rules!` sugar earns its place.
- Factory sugar vs `Ctx::spawn` for fire-and-forget — both; factories for known
  shapes, `spawn` inside a handler.
- Raw `ProtocolEvent` access via `ctx.protocol_event()` as the only opt-in
  escape hatch — recommended.
- Spell name table ("Life Drain") — separate data question; v1 stays id-based.
