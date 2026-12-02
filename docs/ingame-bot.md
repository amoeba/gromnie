# In-game bots: design sketch

Goal: a Rust program that uses gromnie to log in as a character and then act and
react to game events. Example bots: respond to any `@` tells with a fixed
auto-reply, or react to specific tells by casting spells.

This is a *sketch*. Where a choice is genuinely subjective, a few options are
proposed with a recommendation.

## 1. Big picture

```
┌──────────────────────────── your program ─────────────────────────────┐
│  main.rs        — parse config, build bot, run                         │
│  bot.rs         — the bot: event handling logic, state                 │
│  actions.rs     — (optional) bot-specific action vocabulary             │
└──────────────┬──────────────────────────────┬─────────────────────────┘
               │ consumes                      │ emits
               ▼                               ▼
      gromnie-events           gromnie-runner (event bus + client)
      (ProtocolEvent,
       ChatMessage, ...)  ──►  SimpleClientAction
                                    (SendChatSay,
                                     SendChatTell, ...)
```

A bot is, at heart, an `EventConsumer` plus a small piece of in-memory state.
Gromnie already gives us the plumbing:

- events arrive as `EventEnvelope { event: EventType, context, timestamp, source }`
- actions go back as `SimpleClientAction` over an `UnboundedSender`
- the runner spawns consumers as tasks and wires the event bus

What gromnie does *not* give us: spell casting, and most item/ability actions.
"Cast spell X" is not in `SimpleClientAction` today. That's the main extension
work.

## 2. Architecture

### 2.1 The bot as an async task

Option A (recommended): one task per bot, using the event-bus pattern — but
with an **async loop** (see 2.7) instead of the sync `EventConsumer::handle_event`
method, so bots can `.await` freely inside their handler.

Option B: an async event loop without the event bus — subscribe directly to the
client's raw `raw_event_rx`, and `.await` freely. More ergonomic for non-trivial
bots (timers, retries, cooldowns), but bypasses the multi-consumer fan-out and
the runner's lifecycle handling.

**Recommendation: Option A** for v1, with an escape hatch (Option B) behind a
feature flag if a bot needs deep async.

### 2.2 Spell casting

Tells/chat are already first-class. Casting needs new actions.

- Option A (recommended): extend `SimpleClientAction` with
  `CastSpell { spell_id: u32, target: SpellTarget }` where
  `SpellTarget` is `Self | Name(String) | ObjectId(u32)`. This mirrors
  `SendChatTell` and keeps the sender type shared.
- Option B: a separate `BotAction` enum alongside `SimpleClientAction`, with a
  translation layer to protocol actions in the runner. Cleaner separation, but
  doubles the action vocabulary for the whole workspace and needs everything
  re-plumbed.
- Option C: don't extend `SimpleClientAction` — send raw acprotocol messages
  from the bot. Precise but leaks the protocol layer into bot code and loses
  the clean event/action model.

### 2.3 Spell-book state

Casting a spell by id implies the character has that spell; before sending a
cast we want to know the spell list and refuse (with a message to the user)
when the requested spell is not in it.

From the protocol defs (asheron-rs), the spell list lives in the character's
`ACQualities`:

```rust
struct ACQualities {
    spell_book: Option<PackableHashTable<LayeredSpellId, SpellBookPage>>,
    enchantments: Option<EnchantmentRegistry>,
    ...
}
struct LayeredSpellId { id: SpellId, layer: u16 }  // SpellId(u16)
struct SpellBookPage { casting_likelihood: f32, casting_likelihood2: Option<f32>, unknown: Option<i32> }
struct EnchantmentRegistry { flags, life_spells, creature_spells, vitae, cooldowns }  // all Option<PackableList<Enchantment>|Enchantment>
struct Enchantment { id: LayeredSpellId, spell_category, power_level, start_time, duration, caster_id, ... }
```

And the lifecycle: `MagicUpdateSpell` / `MagicRemoveSpell` game events carry
`LayeredSpellId`; gromnie already surfaces these as `GameEventMsg::EnchantmentUpdated`
and `EnchantmentRemoved`. Spell casting goes out as `GameActionMessage::MagicCastTargetedSpell`
/ `MagicCastUntargetedSpell`.

State the bot must hold:

- **spellbook** (`HashMap<LayeredSpellId, SpellBookPage>`) — the ids the
  character knows. This is the "we don't have that one" authority.
- **active enchantments** (`HashMap<LayeredSpellId, Enchantment>`) — spells
  currently in effect (life/creature/vitae/cooldowns), maintained from
  `EnchantmentUpdated`/`EnchantmentRemoved` and the initial `EnchantmentRegistry`.

Open questions:

- **Where does the spellbook come from?** No current gromnie path surfaces
  `ACQualities` into events (grep confirms no `spell_book` usage anywhere in
  the workspace). Options:
  - Option A (recommended): capture `ACQualities` in the client's initial-
    object tracking on character login, and expose the spellbook as a
    dedicated `ProtocolEvent::SpellBook { ... }` variant carrying the full
    map. Bots then keep a copy; no re-parsing needed per event.
  - Option B: bots parse `ACQualities` themselves from the raw object
    payload — no new event variant, but the bot depends on asheron-rs
    internals and sees full object state it doesn't care about.
- **How do misspellings surface?** Option A: the bot logs/tells the operator
  (and refuses the cast) in-process. Option B: a dedicated
  `BotEvent::SpellNotInBook { spell_id }` event so other consumers (e.g. a
  Discord bridge) can react. Recommend A with B available.
- **Name vs id**: the sheet in the doc should display `id:layer`; named spells
  (e.g. "Life Drain") would need a spell-name table (data file), which is a
  separate question — v1 stays id-based.

For the bot code, the intended flow (see 2.7.2 for the ergonomic shape):

```rust
let spell = LayeredSpellId { id: SpellId(id), layer: 0 };
// the harness checks the book; ctx.cast refuses otherwise — see 2.7.2
if state.spellbook.contains_key(&spell) {
    ctx.cast(id, target, state).await?; // routes through gromnie-client
}
```

The harness owns this validation — the bot never sees `spell_book` or
`SimpleClientAction` directly; it calls `ctx.cast(id, target, state)` and gets a
`Result` back.

### 2.4 Configuration

Option A (recommended): a single typed config (`BotConfig`) via `serde`.
Structured, compiled, reusable; the same value is constructible in code and
parseable from `bot.toml`.

```toml
# bot.toml
server    = "127.0.0.1:9000"
character = "MyBot"
account   = "my-account"        # from $GAME_ACCOUNT / $GAME_PASSWORD

[[rules]]
on = "tell"
pattern = "^hi"
action = { kind = "say_tell", message = "hello!" }

[[rules]]
on = "tell"
pattern = "life"
action = { kind = "cast", spell = 123, target = "self" }
```

```rust
#[derive(Deserialize)]
struct BotConfig {
    server: SocketAddr,
    character: String,
    account: String,
    rules: Vec<Rule>,               // typed; no HashMap-of-strings
}

#[derive(Deserialize)]
struct Rule {
    on: OnEvent,
    pattern: Regex,
    action: Action,
}

#[derive(Deserialize)]
enum OnEvent { Tell, Say, InWorld, CharacterError }

#[derive(Deserialize)]
enum Action {
    SayTell { message: String },
    Say { message: String },
    Cast { spell: u32, target: SpellTarget },
}
```

Option B: everything as a flat `HashMap<String, String>` freeform options blob.
Simplest, but loses compile-time checking; rejected.

Option C: TOML file + a separate `bot.toml` schema — nice for non-Rust users,
but the project is a Rust library; config-as-`serde`-derive gives the same
file format with type-safety. Keep the file format `serde`-parseable either way.

Credentials and secrets are never in the file — `account`/`password` resolve
from env vars at runtime (`std::env`), keeping `bot.toml` safe to commit.

### 2.5 Event normalization

`ProtocolEvent::as_chat_message()` collapses most chat into
`ChatMessage { text, message_type }`, but bot logic needs structure (sender,
target, is-a-tell).

- Option A (recommended): add a `BotEvent` facade — a structured enum over the
  events bots care about (`Tell { sender, message }`, `Say { sender, message }`,
  `SystemMessage`, `InWorld`, `CharacterError`, ...). One-shot conversion, hot
  path stays a match.
- Option B: bots match directly on `ProtocolEvent`. More verbose, but no new
  abstraction.

**Recommendation: Option A** with thin helpers: `BotEvent::from(&ProtocolEvent)`
and `BotEvent::is_tell()`.

The full facade (proposed):

```rust
#[derive(Debug, Clone)]
pub enum BotEvent {
    /// `@` tell received
    Tell { sender: String, message: String },
    /// Channel message received
    Say { sender: String, message: String },
    /// System/world message (login, entering world, logout, ...)
    SystemMessage { text: String },
    /// The character entered the world (game event, not system event)
    InWorld,
    /// Named/described game event we can surface to bots later
    GameEvent(std::sync::Arc<GameEventMsg>),
    /// A character error arrived (e.g., insufficient mana)
    CharacterError { error_code: u32, error_message: String },
    /// Not a bot-relevant event — bots should ignore it
    Other(crate::protocol_event::ProtocolEvent),
}

impl From<&ProtocolEvent> for BotEvent { /* ... */ }

impl BotEvent {
    pub fn is_tell(&self) -> bool { matches!(self, BotEvent::Tell { .. }) }
    pub fn sender(&self) -> Option<&str> { /* tell/say only */ }
}
```

Option B (direct match on `ProtocolEvent`) keeps full fidelity at the cost of
boilerplate — the `Other` catch-all above makes it a *non-breaking* fallback
for events the facade doesn't model yet, which is why bots can keep matching
directly if they want.

**Drop the raw `Other` in favor of nothing?** `Other` is deliberately
non-exhaustive-friendly: adding a new facade variant is backwards compatible
because callers match `Other` as a wildcard.

## 2.6 Where this lives in the repo

Option A (recommended): a new `gromnie-bot` crate (like `gromnie-cli`, but a
library) holding the bot state/events plumbing and the example bots; bots are
then binaries in `gromnie-cli` (or a new `bot-cli`) that link `gromnie-bot`.
Clean library/binary split, testable without clap.

Option B: everything in `gromnie-cli` (a `bot/` submodule). Less crate churn,
but `discord-bot`/`load-tester` stay generic and bot users can't depend on a
library without depending on the CLI.

Option C: a submodule of `gromnie-runner`. Wrong fit: the runner is infra
(lifecycle, event bus, multi-client orchestration), not bot logic.

**Recommendation: Option A.** The load-bearing pieces land elsewhere:

| Piece | Where |
| --- | --- |
| `ProtocolEvent::SpellBook` capture + active-enchantment tracking | `gromnie-client` (initial-object handling) + `gromnie-events` (typed event variant) |
| `SimpleClientAction::CastSpell` + translation to acprotocol | `gromnie-events` (action enum) + `gromnie-client` (dispatcher) |
| `BotEvent` facade + `LayeredSpellId`-based spellbook state | new `gromnie-bot` crate |
| Example bots (`AutoResponder`, `TellSpell`) | `gromnie-bot` (library) + `gromnie-cli` (thin binaries) |

## 2.7 Ergonomics: making the user experience better

The current sketch has one hard-to-swallow wart: a bot is a sync
`EventConsumer::handle_event(&mut self, envelope)` — which means the
natural operations bots want (`await` timers, sleeps, retries, cooldowns)
don't fit inside the handler. The recommendations below fix that, and the
rest of the rough edges.

### 2.7.1 The shape of the API: three options

Option A (recommended): **async event loop**, with the bot as a struct that
implements `async fn on_event`. The runner subscribes a `Stream` of events
(the broadcast bus, wrapped via `tokio_stream`) into the bot's task:

```rust
struct MyBot { /* state */ }

impl MyBot {
    async fn on_event(&mut self, ev: BotEvent, state: &BotState, ctx: &BotCtx) -> BotResult<()> {
        if let BotEvent::Tell { sender, ref message } = ev {
            ctx.tell(&sender, "hello").await?;
        }
        Ok(())
    }
}

// in the runner-side harness:
let mut events = EventStream::new(event_bus_rx);
let mut state = BotState::default();
let ctx = BotCtx::new(action_tx, /* operator_channel: */ None);
loop {
    let Some(ev) = events.next().await else { break };
    let bot_ev = ev.into_bot();                       // normalize once, not per consumer
    if let Some(book) = ev.as_spell_book() {          // harness owns the state machine
        state.apply_spell_book(book);
    }
    if let Some((id, duration, caster_id, power)) = ev.as_enchantment_updated() {
        state.apply_enchantment_updated(id, duration, caster_id, power);
    }
    if let Some(id) = ev.as_enchantment_removed() {
        state.apply_enchantment_removed(id);
    }
    if bot.on_event(bot_ev, &state, &ctx).await.is_err() {
        // log + surface the failure (tell the operator / log line) — never panic
    }
}
```

One await point per event, no manual task spawning, no sync/async mismatch.
This is the same mental model as axum/tokio actors and the async handlers in
discord frameworks (poise/serenity): one event, one `.await` point.

Option B: keep the sync `EventConsumer` and ask bots to spawn async side
tasks. Cheap to implement (it's literally what `LoggingConsumer` does today)
but gives bots a footgun and forces manual concurrency everywhere.

Option C: keep sync handlers but provide a `BotCtx::defer(future)` that spawns
the future in the event's context. Nice middle ground — but it hides task
spawning and makes "which is in flight" invisible.

**Recommendation: Option A, with Option C as an escape hatch for fire-and-forget
work.**

### 2.7.2 Action handle (`BotCtx`) — not `SimpleClientAction` in the bot's hands

Today a bot constructs `SimpleClientAction::SendChatTell { recipient_name, .. }`
by hand. Instead the bot gets a typed handle that hides the wire format:

```rust
pub struct BotCtx {
    action_tx: tokio::sync::mpsc::UnboundedSender<SimpleClientAction>,
    operator_channel: Option<String>, // optional "tell operator" for refusals
}

impl BotCtx {
    async fn send(&self, action: SimpleClientAction) -> BotResult<()> {
        self.action_tx.send(action).map_err(|_| BotError::ChannelClosed)
    }

    pub async fn say(&self, message: &str) -> BotResult<()> {
        self.send(SimpleClientAction::SendChatSay { message: message.into() }).await
    }

    pub async fn tell(&self, name: &str, message: &str) -> BotResult<()> {
        self.send(SimpleClientAction::SendChatTell {
            recipient_name: name.into(),
            message: message.into(),
        }).await
    }

    pub async fn cast(&self, spell_id: u32, target: SpellTarget, state: &BotState) -> BotResult<()> {
        // spellbook check lives in one place, not in every bot
        let spell = LayeredSpellId { id: SpellId(spell_id as u16), layer: 0 };
        if !state.spellbook.contains_key(&spell) {
            self.tell("Operator", &format!("refused: spell {spell_id} not in spellbook")).await?;
            return Err(BotError::SpellNotInBook(spell_id));
        }
        self.send(SimpleClientAction::CastSpell { spell_id, target }).await
    }
}
```

Note the `cast()` signature takes `state: &BotState` explicitly: the harness
owns the state, so `cast()` gets it by reference rather than owning an `Arc`
(the alternative is sharing `Arc<RwLock<BotState>>` into the handle, which
forces the async/`Send` dance; a plain `&BotState` is borrow-checked and free).

Option: hand the bot a bare `Arc<RwLock<BotState>>` instead of a handle —
simpler, but it loses the `cast()` refusal path. Not recommended.

`cast()` does the book validation internally (build `LayeredSpellId`, check
the map, refuse + tell the operator on miss). The bot never sees the
`SimpleClientAction` enum. This also centralizes the spell-book state machine:
the runner owns it, bots query it.

Option A/B noted under 2.2 for where `CastSpell` lives — the handle is where
it is *consumed*, so the two are separable.

### 2.7.3 State owned by the harness, not the bot

Today each bot manually keeps its own spellbook / enchantment copies. Better:
the `gromnie-bot` runtime subscribes the bus itself, owns the `BotState`
(spellbook, active enchantments, in-world flag), forwards events as `BotEvent`,
and hands the bot a read-only `&BotState`. Bots write only their own logic
state. That removes a whole class of staleness bugs and shrinks the guide.

```rust
#[derive(Default)]
pub struct BotState {
    pub spellbook: HashMap<LayeredSpellId, SpellBookPage>,
    pub active_enchantments: HashMap<LayeredSpellId, Enchantment>,
    pub in_world: bool,
    pub last_login: Option<Instant>,   // uptime tracking, surfaced to UIs
}

impl BotState {
    pub fn apply_spell_book(&mut self, book: HashMap<LayeredSpellId, SpellBookPage>) {
        self.spellbook = book;
    }
    pub fn apply_enchantment_updated(&mut self, id: LayeredSpellId, duration: u64, caster_id: u32, power: u32) {
        self.active_enchantments.insert(id, Enchantment { id, duration, caster_id, power, ..Default::default() });
    }
    pub fn apply_enchantment_removed(&mut self, id: LayeredSpellId) {
        self.active_enchantments.remove(&id);
    }
}
```

The harness owns this state through the event stream; it is the only place that
touches `SpellBook`/`Enchantment`. Bots get `&BotState` (or an iterator/view)
on every `on_event` call. Note this is *shared* mutable state — a bot that
wraps it too would drift from the harness-owned copy, which is why the handle
(§2.7.2) is deliberately the only way to query it.

### 2.7.4 Declarative rules for the simple cases

Auto-responders don't deserve an `impl` block. A tiny declarative macro:

```rust
let bot = bot! {
    server: "127.0.0.1", character: "MyBot",
    on tell "^hi"   => ctx.tell(sender, "hello!"),
    on tell "life"  => ctx.cast(123, SpellTarget::Self_, state),
};
```

This is Option C from the earlier sketch, promoted: it can live as "sugar on
top of the async event loop" rather than its own execution model. A hand-written
`impl` is still available for stateful bots. If the macro feels like too much
work for v1, plain closures (`on_tell(Regex, |ctx, sender, msg| ...)`) give
80% of the value with no proc-macro.

### 2.7.5 (research) How other Rust projects do it

- **Poise/serenity** (Discord bots): one `Framework` builds a framework with a
  single `event_handler: |framework, event| Box::pin(async move { ... match event ... })`
  closure. State lives behind `framework.user_data`; the handler matches on the
  typed event enum and calls `ctx.reply()`. This is exactly the shape we want in
  `gromnie-bot` — one task, `match event`, a `BotCtx` handle instead of raw
  `SimpleClientAction`.
- **oxidized-client-headless** (headless Minecraft Java Edition clients, Rust):
  full protocol lifecycle (handshake → login → configuration → play), builder
  pattern (`Client::builder().address(...).username(...).build().await?`), and a
  high-level "bot" API on top of the low-level client. Worth mirroring:
  builder-based construction, not `run_client_with_action_channel(...)` with
  closures everywhere.
- **Async design/pattern practice**: keep the event handler's public shape async
  (`async fn on_event`) — Rust async is an architectural contract, not just
  syntax; the sync-only variant is the worse ergonomic surface for anything
  beyond trivial rules. Prefer `.await` inside handlers over spawning tasks for
  trivial `tell`s.

### 2.7.6 Errors and cancellation

Every side effect returns `Result`. Bot handlers should be able to bail out
with `?`, and a failure inside the handler should be logged and surfaced to
the operator (a tell or a log line), never panic the event loop. `Drop` on the
bus receiver cancels cleanly.

The recoverable error type (proposed):

```rust
#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error("spell {0} is not in the spellbook")]
    SpellNotInBook(u32),
    #[error("channel closed — client is shutting down")]
    ChannelClosed,
    #[error("action failed: {0}")]
    ActionFailed(String),
    #[error("bot rule hit an error: {0}")]
    RuleError(String),
}
```


`BotError` is one recoverable type; handlers may return `Err` freely — the
harness logs and surfaces the failure and continues. Never `panic!` inside a
handler.

### 2.7.7 What this means for the example bots

```rust
struct TellSpell { pattern: Regex, spell_id: u32 }

impl TellSpell {
    async fn on_event(&mut self, ev: BotEvent, state: &BotState, ctx: &BotCtx) -> Result<(), BotError> {
        if let BotEvent::Tell { ref message, .. } = ev {
            if self.pattern.is_match(message) {
                ctx.cast(self.spell_id, SpellTarget::Self_, state).await?;
            }
        }
        Ok(())
    }
}
```

No manual book check, no manual construction of actions, no manual task
spawning. The same goes for `AutoResponder`: one line of `on_event`.

### Summary of recommendations

- Async event loop (`tokio_stream`-wrapped broadcast bus) + `async fn on_event`
- `BotCtx` handle (`say`/`tell`/`cast`/`spellbook`) owning action construction
- `BotState` owned by the harness — spellbook, enchantments, in-world flag
- Declarative rule sugar (macro, or plain closures) for auto-responders
- `Result` everywhere; handler failures logged/surfaced, never panicked

## 2.8 In-game bots vs the Discord bot

The shipped `discord-bot` binary (`crates/gromnie-cli/src/bin/discord-bot.rs`
plus `DiscordConsumer` in `gromnie-runner`) is already a *bot*: it consumes the
game's events and emits actions back over the same channel. Comparing the two
designs honestly shows they are the same program with two different
"surfaces", not two unrelated systems.

### Side by side

| Aspect | Discord bot (shipped) | In-game bot (this sketch) |
| --- | --- | --- |
| What it does | forwards in-game chat to a Discord channel; uptime command (slash + messages) | auto-replies, spell casts, custom reactions |
| Event source | `DiscordConsumer` via `run_client_with_action_channel` → `EventBusManager` (sync `handle_event`) | `async fn on_event` over an async event stream |
| Action channel | `Arc<Mutex<Option<UnboundedSender<SimpleClientAction>>>>` handed to a slash-command handler, with a 5 s `tokio::time::timeout` handshake | `BotCtx` handle — the runtime gives the handler a typed, `async` action API at registration time |
| State | `Arc<RwLock<UptimeData>>` shared between the Discord-side handler and the game-side consumer, updated via `tokio::spawn` from inside `handle_event` | `BotState` owned by the harness (spellbook, enchantments, in-world flag), bots get `&BotState` |
| Execution model | sync `handle_event` + manual `tokio::spawn` for HTTP sends (footgun-prone) | one async loop, `.await` everywhere |
| Errors | `error!` log-and-continue (chat send failure) | `Result` everywhere; handler failures logged/surfaced, never panicked |
| Lifecycle | two tasks in one binary: game client + serenity client, `tokio::select!` on shutdown | one harness task: stream events → `bot.on_event(...)` |
| Duplicates | Discord-side handler (ready/slash/message) duplicates lifecycle logic already in `LoggingConsumer` (e.g. `log_common_protocol_event`) | the harness is the single owner of lifecycle; bots only express business logic |

### Narrowing them

Option A (recommended for v1, minimal disruption): **the Discord bot is a chat-bridge bot built on the same harness.** The harness owns: client, bus, event→`BotEvent` normalization, state. The Discord binary becomes a thin wrapper that registers a `DiscordBridge` bot plus a serenity-side command surface, both driven by the same `BotCtx`-style handle.

```rust
let runtime = BotRuntime::builder()
    .server("127.0.0.1:9000")
    .character("MyBot")
    .bot(discord_bridge(config.discord_channel_id))  // forwards chat → Discord
    .build();

// serenity-side handler: uptime command talks to the same runtime
let uptime = runtime.state().uptime();  // typed access, no Arc<Mutex<>>
```

This keeps the working discord bot (HTTP, slash commands, uptime) alive while
removing its two worst parts: the `Arc<Mutex<Option<UnboundedSender>>>`
handshake and the sync-consumer-with-spawned-tasks pattern. The runtime is
reusable for any other bridge (Slack, a TUI, a future web UI) — Discord becomes
one of N "surfaces".

Option B (more general, bigger): **one runtime, N surfaces.** A `Runtime`
owns the client + bus + `BotState`; each surface (Discord, TUI, bot logic) is a
separate task that subscribes to a typed `RuntimeEvent` stream and holds a
`SurfaceCtx` handle. Replaces `EventConsumer`/`run_client_with_action_channel`
entirely. More idiomatic and elegant, but it rewrites `discord-bot` and every
consumer — too big for this increment.

Option C (do nothing): keep both as-is. Simplest, but the sketch and the shipped
discord bot drift further apart every release.

**Recommendation: Option A for v1.** It narrows the two systems where they
actually differ (action handle, runtime ownership, state model) while leaving
the working discord bot intact. Option B is the natural next step once the
harness exists and a second surface (TUI) proves the "N surfaces" idea.

### What this buys the discord bot

- `BotCtx`-style typed actions replace the hand-rolled `SimpleClientAction`
  `send` — including the cast path the sketch adds.
- `BotState` (uptime, in-world flag, spellbook) is readable from the
  serenity-side handler or commands directly, no `tokio::spawn` for state
  updates.
- The `handle_event`/`tokio::spawn` pattern disappears for the bridge; the
  bridge is just a bot with an async handler.
- Chat forwarding and game events share one normalization path
  (`BotEvent::from(&event)`) instead of `as_chat_message()` + log helpers.

## 3. The example bots

### TellSpell end to end

`bots/tell_spell.rs`:

```rust
use gromnie_bot::{BotError, BotState, BotCtx, BotEvent, SpellTarget};
use regex::Regex;

pub struct TellSpell {
    pub pattern: Regex,
    pub spell_id: u32,
}

impl TellSpell {
    pub async fn on_event(&mut self, ev: BotEvent, state: &BotState, ctx: &BotCtx)
        -> Result<(), BotError>
    {
        if let BotEvent::Tell { ref message, .. } = ev {
            if self.pattern.is_match(message) {
                ctx.cast(self.spell_id, SpellTarget::Self_, state).await?;
            }
        }
        Ok(())
    }
}
```

`main.rs` (hand-written mode — the `bot!` macro below is the 80% shortcut):

```rust
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let config: gromnie_bot::BotConfig = toml::from_str(include_str!("bot.toml"))?;
    let mut bot = TellSpell { pattern: Regex::new("life")?, spell_id: 123 };

    let runtime = gromnie_bot::BotRuntime::builder()
        .server(config.server)
        .character(config.character)
        .bot(bot)   // harness takes ownership of the state
        .build()
        .await?;

    runtime.run().await?;
    Ok(())
}
```

What the harness does internally (no code here — this is the *consuming* side):

```rust
// 1. connect + authenticate
// 2. spawn client task + capture action_tx
// 3. subscribe to EventBus; normalize events to BotEvent
// 4. apply spellbook / enchantment events to BotState
// 5. loop events -> bot.on_event(...) with &BotState and a BotCtx
// 6. on shutdown: cancel the client task
```



### The `bot!` macro (proposed)

The `bot!` macro (proposed) gives the equivalent of `AutoResponder` in 3 lines
— useful for the simple case; hand-written `impl` for anything stateful:

```rust
let mut bot = bot! {
    server: "127.0.0.1",
    character: "MyBot",
    on tell "^hi"   => ctx.tell(sender, "hello!"),
    on tell "life"  => ctx.cast(123, SpellTarget::Self_, state),
};
bot.run().await?;
```

Options when the macro is not what you want:

- **Plain closures** (no proc-macro): `on tell "^hi" => |ctx, sender, msg| ...`.
  80% of the value, no macro machinery — the natural pick for most codebases.
- **Builder with methods** (`.on_tell("^hi", |ctx| async { ... })`): a middle
  ground — explicit, typed, and keeps state ownership obvious.
- **`bot!` proc-macro**: most concise, but the generated code must still be
  async-loop-compatible and fall back gracefully for non-trivial handlers.



### Auto-responder (respond to any `@` tell)

```rust
pub struct AutoResponder { pub auto_reply: String }

impl AutoResponder {
    async fn on_event(&mut self, ev: BotEvent, state: &BotState, ctx: &BotCtx) -> Result<(), BotError> {
        if let BotEvent::Tell { sender, .. } = ev {
            ctx.tell(&sender, &self.auto_reply).await?;
        }
        Ok(())
    }
}
```

## 4. Open questions

1. **Casting**: acprotocol spell casting needs an instruction payload. Is that
   something we can synthesize locally, or must we scrape a known-good cast from
   actestclient/ACE? Needs a spike.
2. **Execution environment**: do bots run in-process (same task) or in
   `gromnie-scripting` WASM? WASM was designed for live-reloadable scripts and
   is probably wrong for stateful bots. Recommend in-process.
3. **Concurrency**: multiple bots in one process (one `EventBus`, multiple
   consumers) vs one bot per process? Probably the former for dev, latter for
   prod. Not yet decided.
4. **Tests**: `gromnie-runner` has no bot-level tests. Suggest a `FakeTransport`
   + `FakeActionSink` harness mirroring `load-tester`'s multi-client plumbing.

## 5. Testing (proposed)

### What to test and how

- **AutoResponder / TellSpell handlers**: drive `on_event` directly with hand-built `BotEvent`s; assert the actions emitted. Use a `RecordingBotCtx` whose `action_tx` sink is a `Vec<SimpleClientAction>` (mirrored on `load-tester` plumbing). No server needed.

```rust
let mut bot = TellSpell { pattern: Regex::new("life")?, spell_id: 123 };
let (action_tx, mut sink) = tokio::sync::mpsc::unbounded_channel::<SimpleClientAction>();
let ctx = BotCtx::for_test(action_tx);   // test constructor
let state = BotState::with_spell(123);

bot.on_event(BotEvent::Tell { sender: "X".into(), message: "life drain!".into() }, &state, &ctx)
    .await
    .unwrap();

assert!(matches!(sink.try_recv(), Ok(SimpleClientAction::CastSpell { spell_id: 123, .. })));
```

- **Refusal branch**: same harness, state *without* the spell — assert `BotError::SpellNotInBook(123)` and no `CastSpell` action.

- **Harness-level integration**: a `FakeTransport` + in-memory event bus drives 2–3 scripted `BotEvent`s through the real loop; asserts state application (`spellbook` population, enchantments add/remove) and that `bot.on_event` sees the right state. Heavy test, kept small.

**Recommendation**: start with the unit-level `RecordingBotCtx` tests (cheap, cover the bot logic); add the `FakeTransport` integration test only once the harness exists.

## 6. Recommended v1 scope


- Extend `SimpleClientAction` with `CastSpell` (with `SpellTarget`).
- Capture the character spellbook (`ACQualities.spell_book`) into events and
  track it (`HashMap<LayeredSpellId, SpellBookPage>`), plus active enchantments
  (`EnchantmentRegistry`) updated by `MagicUpdateSpell`/`MagicRemoveSpell`.
- New `gromnie-bot` crate with the bot state/events plumbing (`BotEvent`,
  spellbook/enchantment tracking) and the example bots; reusable over the
  existing event-bus plumbing.
- `AutoResponder` and `TellSpell` bots as example + test targets.
- `FakeTransport` harness for tests.

Do **not** extend the WASM scripting system to cover this; it has a different
shape.
