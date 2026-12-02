# Writing an in-game bot with gromnie

This guide is a practical path to your first bot. It reflects the ergonomics
recommendations in [`ingame-bot.md`](./ingame-bot.md) §2.7 (async loop, `BotCtx`,
harness-owned state, declarative rules). Anything marked **[proposed]** does not
exist in the repo yet.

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
use gromnie_bot::{bot, BotResult, SpellTarget};

let mut bot = bot! {
    server: "127.0.0.1",
    character: "MyBot",

    on tell "^hi" => ctx.tell(sender, "hello!"),
    on tell "life" => ctx.cast(123, SpellTarget::Self_, state),
};

bot.run().await?;
```

Hand-written, when the bot is stateful or needs async logic:

```rust
struct AutoResponder { auto_reply: String }

impl AutoResponder {
    async fn on_event(&mut self, ev: BotEvent, state: &BotState, ctx: &BotCtx) -> BotResult<()> {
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

The harness gives you: a `BotCtx` handle (`ctx.say/tell/cast`), an
`&BotState` (spellbook, active enchantments, in-world flag), and a stream of
`BotEvent`s. **You never** touch `SimpleClientAction`, `EventEnvelope`, or the
client loop yourself.

## 4. The `BotCtx` handle

```rust
impl BotCtx {
    pub async fn say(&self, message: &str) -> BotResult<()>;
    pub async fn tell(&self, name: &str, message: &str) -> BotResult<()>;
    pub async fn cast(&self, spell_id: u32, target: SpellTarget, state: &BotState) -> BotResult<()>;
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

Bots read `state.spellbook` for validation; the *refusal path* lives next
to `ctx.cast()` so every caller gets it for free.

## 6. Testing

**[proposed]** a `FakeTransport` + `RecordingBotCtx` harness (mirroring
`load-tester`'s plumbing): drive `bot.on_event(...)` with hand-built
`BotEvent`s and a `Vec<SimpleClientAction>` sink — no server needed. This
covers auto-reply behavior and the "we don't have that one" refusal branch
without any real connection.

## 7. What NOT to do

- Don't extend the WASM scripting system (`gromnie-scripting-*`) to cover bots
  — it's for live-reloadable scripts, not stateful bots.
- Don't parse `ACQualities` in the bot — the conversion lives in
  `gromnie-client`/`gromnie-events`.
- Don't hand-construct `SimpleClientAction` in bot code — the `BotCtx` handle
  exists for that.
- Don't write `handle_event`-style sync code if you can avoid it — prefer the
  async loop; that's the default ergonomic surface.

## 8. Open questions

- Exact cast payload (targeted vs untargeted, `layer`, object-id selection) —
  needs a protocol spike; the existing cast path lives behind the
  scripting-host's separate `game_action_tx` and is a spike starting point,
  not a copy-paste target.
- Concurrency model: multiple bots on one bus (dev) vs one bot per process
  (prod).
- Whether the declarative macro is worth it in v1 or whether plain closures
  give 80% of the value.
- Spell name table ("Life Drain") — separate data question; v1 stays id-based.
