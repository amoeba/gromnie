# Writing an in-game bot with gromnie

This guide is a practical path to your first bot. It reflects the ergonomics
recommendations in [`ingame-bot.md`](./ingame-bot.md) §2.7–2.8 (async loop,
`BotCtx` carrying state, harness-owned state, declarative rules). Anything marked
**[proposed]** does not exist in the repo yet.

The recommended shape is informed by two well-trodden Rust references:
[poise/serenity](https://github.com/serenity-rs/poise) (single async `event_handler`
+ `framework.user_data` state) for the event loop, and
[oxidized-client-headless](https://github.com/oxidized-mc/client-headless) (builder-pattern
client + high-level bot API) for the construction flow.

## 1. Mental model

A bot is a struct holding its own logic state, plus an `async fn on_event` that
reads events off the bus and issues actions through a `BotCtx` handle. The
harness owns everything that's shared: connection, lifecycle, event bus, the
spellbook/enchantment state, and action construction.

```
server ──► gromnie-client ──► EventWrapper ──► EventBus ──► harness ──► your bot (&BotCtx)
              ▲                                                     │
              └──────────── SimpleClientAction (action_tx) ◄────────┘
```

## 2. Layout

**[proposed]** a new `gromnie-bot` crate holds the harness and example bots;
binaries in `gromnie-cli` link it. Existing pieces stay where they are:

| Concern | Crate |
| --- | --- |
| `ProtocolEvent` / `SimpleClientAction` types | `gromnie-events` |
| Action dispatch to acprotocol | `gromnie-client` |
| Event bus, consumer tasks, lifecycle | `gromnie-runner` |
| Bot harness, `BotEvent`, `BotCtx`, `BotState`, examples | `gromnie-bot` (new) |
| Binaries | `gromnie-cli` |

## 3. A bot, in the shape we want

```rust
use gromnie_bot::{bot, BotResult};

let mut bot = bot! {
    server: "127.0.0.1",
    character: "MyBot",

    on tell "^hi" => ctx.tell(sender, "hello!"),
    on tell "life" => ctx.cast_self(123),
};

bot.run().await?;
```

Hand-written, when the bot is stateful or needs async logic:

```rust
struct AutoResponder { auto_reply: String }

impl AutoResponder {
    async fn on_event(&mut self, ev: BotEvent, ctx: &BotCtx) -> BotResult<()> {
        if let BotEvent::Tell { sender, .. } = ev {
            ctx.tell(&sender, &self.auto_reply).await?;
        }
        Ok(())
    }
}

// No `trait Bot` — a plain struct with an inherent `on_event` is the
// ergonomic surface. (The sketch removes it deliberately: it was the wrong
// shape for a bot that is *mostly* an async fn.)
```

The harness gives you a `BotCtx` handle per event (`ctx.say/tell/cast_self`,
plus read-only accessors like `ctx.state()`/`ctx.in_world()`), and a stream of
bot-relevant `BotEvent`s — non-relevant protocol noise is filtered before it
reaches you. **You never** touch `SimpleClientAction`, `EventEnvelope`, or the
client loop yourself. (No `BotState` param: the bot reads it through
`ctx.state()`.)

## 4. The `BotCtx` handle

```rust
impl BotCtx<'_> {
    pub async fn say(&self, message: &str) -> BotResult<()>;
    pub async fn tell(&self, name: &str, message: &str) -> BotResult<()>;
    pub async fn cast(&self, spell_id: u32, target: SpellTarget) -> BotResult<()>;
    pub async fn cast_self(&self, spell_id: u32) -> BotResult<()>;   // no target arg
    pub fn state(&self) -> &BotState;     // spellbook, enchantments, in_world
    pub fn in_world(&self) -> bool;
    pub fn uptime(&self) -> Option<Duration>;
    pub fn me(&self) -> Option<&str>;     // = character_name()
    pub fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) -> JoinHandle<()>;
}
```

`cast()` validates the spell against the spellbook before sending and refuses
(with a tell-back to the operator) when the character doesn't have it. Spell
book state is owned by the harness (see below) — bots query it, never re-track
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

Bots read `ctx.state().spellbook` for validation; the *refusal path* lives
next to `ctx.cast()` so every caller gets it for free.

## 6. Testing

**[proposed]** a `TestHarness` (composing a `RecordingBotCtx` and a recording
`Vec<SimpleClientAction>` sink, mirroring `load-tester`'s plumbing): feed
`BotEvent`s straight in and assert the actions and the state. No server, no
IPC:

```rust
let mut harness = TestHarness::new(AutoResponder::new("hi!"));
harness.feed(BotEvent::Tell { sender: "X".into(), message: "hey".into() });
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
- Multi-bot: `BotRuntime::builder().bot(a).bot(b)` — one connection, one bus,
  one shared character state; bots never share each other.
- Config comes from `BotConfig::from_file("bot.toml")`; secrets from env.

## 8. What NOT to do

- Don't extend the WASM scripting system (`gromnie-scripting-*`) to cover bots
  — it's for live-reloadable scripts, not stateful bots.
- Don't parse `ACQualities` in the bot — the conversion lives in
  `gromnie-client`/`gromnie-events`.
- Don't hand-construct `SimpleClientAction` in bot code — the `BotCtx` handle
  exists for that.
- Don't write `handle_event`-style sync code if you can avoid it — prefer the
  async loop; that's the default ergonomic surface.

## 9. Open questions

- Exact cast payload (targeted vs untargeted, `layer`, object-id selection) —
  needs a protocol spike; the existing cast path lives behind the
  scripting-host's separate `game_action_tx` and is a spike starting point,
  not a copy-paste target.
- Concurrency model: multiple bots on one bus (dev) vs one bot per process
  (prod).
- Whether the declarative macro is worth it in v1 or whether plain closures
  give 80% of the value.
- `bot!` vs `BotCtx::spawn` for fire-and-forget — recommended: keep both.
- Raw `ProtocolEvent` access via `ctx.protocol_event()` as the only opt-in
  escape hatch — recommended.
- Spell name table ("Life Drain") — separate data question; v1 stays id-based.
