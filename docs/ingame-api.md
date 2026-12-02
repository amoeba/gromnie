# The gromnie API: design sketch

Goal: a Rust program that uses gromnie to log in as a character and then act and
react to game events. Example programs: respond to any `@` tells with a fixed
auto-reply, or react to specific tells by casting spells.

This is a *sketch*. Where a choice is genuinely subjective, a few options are
proposed with a recommendation.

## 1. Big picture

```
┌──────────────────────────── your program ─────────────────────────────┐
│  main.rs        — parse config, build the runtime, run                 │
│  app.rs         — the program: event handling logic, state              │
│  actions.rs     — (optional) program-specific action vocabulary         │
└──────────────┬──────────────────────────────┬─────────────────────────┘
               │ consumes                      │ emits
               ▼                               ▼
      gromnie-events           gromnie-runner (event bus + client)
      (ProtocolEvent,
       ChatMessage, ...)  ──►  SimpleClientAction
                                    (SendChatSay,
                                     SendChatTell, ...)
```

An in-game entry program is, at heart, a small struct holding its own logic
state, plus a handler that reads events off the bus and issues actions through a
typed handle. Gromnie already gives us the plumbing:

- events arrive as `EventEnvelope { event: EventType, context, timestamp, source }`
- actions go back as `SimpleClientAction` over an `UnboundedSender`
- the runner spawns consumers as tasks and wires the event bus

What gromnie does *not* give us: spell casting, and most item/ability actions.
"Cast spell X" is not in `SimpleClientAction` today. That's the main extension
work.

## 2. Architecture

### 2.1 The program as an async task

Option A (recommended): one task per program, using the event-bus pattern — but
with an **async loop** (see 2.7) instead of the sync `EventConsumer::handle_event`
method, so programs can `.await` freely inside their handler.

Option B: an async event loop without the event bus — subscribe directly to the
client's raw `raw_event_rx`, and `.await` freely. More ergonomic for non-trivial
programs (timers, retries, cooldowns), but bypasses the multi-consumer fan-out and
the runner's lifecycle handling.

**Recommendation: Option A** for v1, with an escape hatch (Option B) behind a
feature flag if a program needs deep async.

### 2.2 Spell casting

Tells/chat are already first-class. Casting needs new actions.

- Option A (recommended): extend `SimpleClientAction` with
  `CastSpell { spell_id: u32, target: SpellTarget }` where
  `SpellTarget` is `Self | Name(String) | ObjectId(u32)`. This mirrors
  `SendChatTell` and keeps the sender type shared.
- Option B: a separate `AppAction` enum alongside `SimpleClientAction`, with a
  translation layer to protocol actions in the runner. Cleaner separation, but
  doubles the action vocabulary for the whole workspace and needs everything
  re-plumbed.
- Option C: don't extend `SimpleClientAction` — send raw acprotocol messages
  from the program. Precise but leaks the protocol layer into program code and loses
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

The state the harness must hold:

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
    map. Programs then keep a copy; no re-parsing needed per event.
  - Option B: programs parse `ACQualities` themselves from the raw object
    payload — no new event variant, but the program depends on asheron-rs
    internals and sees full object state it doesn't care about.
- **How do misspellings surface?** Option A: the program logs/tells the operator
  (and refuses the cast) in-process. Option B: a dedicated
  `Event::SpellNotInBook { spell_id }` event so other consumers (e.g. a
  Discord bridge) can react. Recommend A with B available.
- **Name vs id**: the sheet in the doc should display `id:layer`; named spells
  (e.g. "Life Drain") would need a spell-name table (data file), which is a
  separate question — v1 stays id-based.

For the program code, the intended flow (see 2.7.2 for the ergonomic shape):

```rust
// the harness owns the book; ctx.cast does the validation internally
ctx.cast(id, target).await?; // routes through gromnie-client
```

The program never sees `spell_book` or `SimpleClientAction` directly; it calls
`ctx.cast(id, target)` and gets a `Result` back — with the refusal (and a
tell to the operator) happening inside the handle.

### 2.4 Configuration

Option A (recommended): a single typed config (`Config`) via `serde`.
Structured, compiled, reusable; the same value is constructible in code and
parseable from `config.toml`.

```toml
# config.toml
server    = "127.0.0.1:9000"
character = "MyProgram"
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
struct Config {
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

Option C: TOML file + a separate `config.toml` schema — nice for non-Rust users,
but the project is a Rust library; config-as-`serde`-derive gives the same
file format with type-safety. Keep the file format `serde`-parseable either way.

Credentials and secrets are never in the file — `account`/`password` resolve
from env vars at runtime (`std::env`), keeping `config.toml` safe to commit.

### 2.5 Event normalization

`ProtocolEvent::as_chat_message()` collapses most chat into
`ChatMessage { text, message_type }`, but program logic needs structure (sender,
target, is-a-tell).

- Option A (recommended): add a `Event` facade — a structured enum over the
  events programs care about (`Tell { sender, message }`, `Say { sender, message }`,
  `SystemMessage`, `InWorld`, `CharacterError`, ...). One-shot conversion, hot
  path stays a match.
- Option B: programs match directly on `ProtocolEvent`. More verbose, but no new
  abstraction.

**Recommendation: Option A** with thin helpers: `Event::from(&ProtocolEvent)`
and `Event::is_tell()`.

The full facade (proposed):

```rust
#[derive(Debug, Clone)]
pub enum Event {
    /// `@` tell received
    Tell { sender: String, message: String },
    /// Channel message received
    Say { sender: String, message: String },
    /// System/world message (login, entering world, logout, ...)
    SystemMessage { text: String },
    /// The character entered the world (game event, not system event)
    InWorld,
    /// Named/described game event we can surface to programs later
    GameEvent(std::sync::Arc<GameEventMsg>),
    /// A character error arrived (e.g., insufficient mana)
    CharacterError { error_code: u32, error_message: String },
}

impl Event {
    /// Returns `None` for events the program doesn't care about — they never
    /// reach program code. Adding a new variant never forces programs to change.
    pub fn from_protocol(ev: &ProtocolEvent) -> Option<Event> { /* ... */ }

    pub fn is_tell(&self) -> bool { matches!(self, Event::Tell { .. }) }
    pub fn sender(&self) -> Option<&str> { /* tell/say only */ }
}
```

Option B (direct match on `ProtocolEvent`) keeps full fidelity at the cost of
boilerplate: every program arm has to handle unrelated protocol chatter. The facade
solves it by filtering — only program-relevant events reach the program at all.

**Filtering or catch-all? (the current recommendation)** `Event::from(&ProtocolEvent)`
returns `Option<Event>` — `None` means "not program-relevant", and the harness
drops that event before it reaches the program. The program's `match` is thus
exhaustive over the variants it actually wants, with no catch-all arm, and
adding a new facade variant is not a breaking change to programs (they simply don't
see it unless they match it).

The one case that needs a raw `ProtocolEvent` is a program that wants full
visibility — expose `ctx.protocol_event()` as an opt-in escape hatch rather
than a catch-all. Recommend Option A + filtering for v1.

## 2.6 Where this lives in the repo

Option A (recommended): a new `gromnie-api` crate (like `gromnie-cli`, but a
library) holding the program state/events plumbing and the example programs; programs are
then binaries in `gromnie-cli` (or a new `program-cli`) that link `gromnie-api`.
Clean library/binary split, testable without clap.

Option B: everything in `gromnie-cli` (a `program/` submodule). Less crate churn,
but `discord-bot`/`load-tester` stay generic and program users can't depend on a
library without depending on the CLI.

Option C: a submodule of `gromnie-runner`. Wrong fit: the runner is infra
(lifecycle, event bus, multi-client orchestration), not program logic.

**Recommendation: Option A.** The load-bearing pieces land elsewhere:

| Piece | Where |
| --- | --- |
| `ProtocolEvent::SpellBook` capture + active-enchantment tracking | `gromnie-client` (initial-object handling) + `gromnie-events` (typed event variant) |
| `SimpleClientAction::CastSpell` + translation to acprotocol | `gromnie-events` (action enum) + `gromnie-client` (dispatcher) |
| `Event` facade + `LayeredSpellId`-based spellbook state | new `gromnie-api` crate |
| Example programs (`AutoResponder`, `TellSpell`) | `gromnie-api` (library) + `gromnie-cli` (thin binaries) |

## 2.7 Ergonomics: making the user experience better

The current sketch has one hard-to-swallow wart: a program is a sync
`EventConsumer::handle_event(&mut self, envelope)` — which means the
natural operations programs want (`await` timers, sleeps, retries, cooldowns)
don't fit inside the handler. The recommendations below fix that, and the
rest of the rough edges.

### 2.7.1 The shape of the API: three options

Option A (recommended): **async event loop**, with the program as a struct that
implements `async fn on_event`. The runner subscribes a `Stream` of events
(the broadcast bus, wrapped via `tokio_stream`) into the program's task:

```rust
struct MyProgram { /* state */ }

impl MyProgram {
    // ev: normalized Event | ctx: the action handle (also carries &State)
    async fn on_event(&mut self, ev: Event, ctx: &Ctx) -> Result<()> {
        if let Event::Tell { sender, ref message } = ev {
            ctx.tell(&sender, "hello").await?;
        }
        Ok(())
    }
}

// in the runner-side harness:
let mut events = EventStream::new(event_bus_rx);
let mut state = State::default();
loop {
    let Some(ev) = events.next().await else { break };
    let Some(app_ev) = Event::from_protocol(&ev.event) else { continue };  // not API-relevant noise never reaches your code
    if let Some(book) = ev.as_spell_book() {          // harness owns the state machine
        state.apply_spell_book(book);
    }
    if let Some((id, duration, caster_id, power)) = ev.as_enchantment_updated() {
        state.apply_enchantment_updated(id, duration, caster_id, power);
    }
    if let Some(id) = ev.as_enchantment_removed() {
        state.apply_enchantment_removed(id);
    }
    // fresh borrowed handle each event — it borrows the latest state
    let ctx = Ctx::for_event(action_tx, &state, /* operator_channel: */ None);
    if program.on_event(app_ev, &ctx).await.is_err() {
        // log + surface the failure (tell the operator / log line) — never panic
    }
}
```

One await point per event, no manual task spawning, no sync/async mismatch.
This is the same mental model as axum/tokio actors and the async handlers in
discord frameworks (poise/serenity): one event, one `.await` point.

Option B: keep the sync `EventConsumer` and ask programs to spawn async side
tasks. Cheap to implement (it's literally what `LoggingConsumer` does today)
but gives programs a footgun and forces manual concurrency everywhere.

Option C: keep sync handlers but provide a `Ctx::defer(future)` that spawns
the future in the event's context. Nice middle ground — but it hides task
spawning and makes "which is in flight" invisible.

**Recommendation: Option A, with Option C as an escape hatch for fire-and-forget
work.**

### 2.7.2 Action handle (`Ctx`) — not `SimpleClientAction` in the program's hands

Today a program constructs `SimpleClientAction::SendChatTell { recipient_name, .. }`
by hand. Instead the program gets a typed handle that hides the wire format:

```rust
pub struct Ctx<'a> {
    action_tx: tokio::sync::mpsc::UnboundedSender<SimpleClientAction>,
    state: &'a State,                               // harness-owned, read-only
    operator_channel: Option<String>,                  // for refusal tells
}

impl<'a> Ctx<'a> {
    async fn send(&self, action: SimpleClientAction) -> Result<()> {
        self.action_tx.send(action).map_err(|_| Error::ChannelClosed)
    }

    pub async fn say(&self, message: &str) -> Result<()> {
        self.send(SimpleClientAction::SendChatSay { message: message.into() }).await
    }

    pub async fn tell(&self, name: &str, message: &str) -> Result<()> {
        self.send(SimpleClientAction::SendChatTell {
            recipient_name: name.into(),
            message: message.into(),
        }).await
    }

    // the everyday case — cast on self, no target arg
    pub async fn cast_self(&self, spell_id: u32) -> Result<()> {
        self.cast(spell_id, SpellTarget::Self_).await
    }

    pub async fn cast(&self, spell_id: u32, target: SpellTarget) -> Result<()> {
        let spell = LayeredSpellId { id: SpellId(spell_id as u16), layer: 0 };
        if !self.state.spellbook.contains_key(&spell) {
            // refuse + tell the operator — one place, every caller gets it
            self.tell("Operator", &format!("refused: spell {spell_id} not in spellbook")).await?;
            return Err(Error::SpellNotInBook(spell_id));
        }
        self.send(SimpleClientAction::CastSpell { spell_id, target }).await
    }

    // convenience accessors — read-only view of the harness-owned state
    pub fn state(&self) -> &State { self.state }
    pub fn in_world(&self) -> bool { self.state.in_world }
    pub fn uptime(&self) -> Option<Duration> { self.state.uptime() }
    pub fn character(&self) -> Option<&str> { self.state.character_name() }
}
```

`cast()` does the book validation internally (build `LayeredSpellId`, check
the map, refuse + tell the operator on miss) — the program never sees the
`SimpleClientAction` enum, and never re-tracks the book.

`Ctx<'a>` carries `&'a State` rather than an `Arc<RwLock<State>>` —
the harness builds a fresh handle each event; a plain reference is borrow-checked
and free, and the async/`Send` dance disappears.

Option A/B noted under 2.2 for where `CastSpell` lives — the handle is where
it is *consumed*, so the two are separable.

### 2.7.3 State owned by the harness, not the program

Today each program manually keeps its own spellbook / enchantment copies. Better:
the `gromnie-api` runtime subscribes the bus itself, owns the `State`
(spellbook, active enchantments, in-world flag), forwards events as `Event`,
and hands the program a read-only `&State`. Programs write only their own logic
state. That removes a whole class of staleness bugs and shrinks the guide.

```rust
#[derive(Default)]
pub struct State {
    pub spellbook: HashMap<LayeredSpellId, SpellBookPage>,
    pub active_enchantments: HashMap<LayeredSpellId, Enchantment>,
    pub in_world: bool,
    pub last_login: Option<Instant>,   // uptime tracking, surfaced to UIs
}

impl State {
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
touches `SpellBook`/`Enchantment`. Programs read `&State` via `ctx.state()` on every `on_event` call. Note this is
*shared* mutable state owned by the harness — a program that wraps it too would
drift from the harness-owned copy, which is why the `Ctx` handle
(§2.7.2) is the deliberately thin, read-only way to query it.

### 2.7.4 Declarative sugar for the simple cases

Auto-responders don't deserve a hand-written `impl` block. Factory functions
cover the common shapes:

```rust
let program = gromnie_api::auto_respond(Regex::new("^hi")?, "hello!");
// or
let program = gromnie_api::cast_on_tell(Regex::new("life")?, 123);
```

Option A (recommended): small factory functions / closures for the known
shapes. 80% of the value, no macro machinery.

Option B: a `macro_rules!` sugar (`on tell "^hi" => ctx.tell(sender, "hi!")`).
Most concise, but adds a second shape to implement and document; defer it until
the factories prove out.

Option C: hand-written `impl` for nothing — no sugar, most boilerplate.

Anything stateful keeps a hand-written `impl` regardless.

### 2.7.5 (research) How other Rust projects do it

- **Poise/serenity** (discord-bots): one `Framework` builds a framework with a
  single `event_handler: |framework, event| Box::pin(async move { ... match event ... })`
  closure. State lives behind `framework.user_data`; the handler matches on the
  typed event enum and calls `ctx.reply()`. This is exactly the shape we want in
  `gromnie-api` — one task, `match event`, a `Ctx` handle instead of raw
  `SimpleClientAction`.
- **oxidized-client-headless** (headless Minecraft Java Edition clients, Rust):
  full protocol lifecycle (handshake → login → configuration → play), builder
  pattern (`Client::builder().address(...).username(...).build().await?`), and a
  high-level "program" API on top of the low-level client. Worth mirroring:
  builder-based construction, not `run_client_with_action_channel(...)` with
  closures everywhere.
- **Async design/pattern practice**: keep the event handler's public shape async
  (`async fn on_event`) — Rust async is an architectural contract, not just
  syntax; the sync-only variant is the worse ergonomic surface for anything
  beyond trivial rules. Prefer `.await` inside handlers over spawning tasks for
  trivial `tell`s.

### 2.7.6 Errors and cancellation

Every side effect returns `Result`. Program handlers should be able to bail out
with `?`, and a failure inside the handler should be logged and surfaced to
the operator (a tell or a log line), never panic the event loop. `Drop` on the
bus receiver cancels cleanly.

The recoverable error type (proposed):

```rust
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("spell {0} is not in the spellbook")]
    SpellNotInBook(u32),
    #[error("channel closed — client is shutting down")]
    ChannelClosed,
    #[error("action failed: {0}")]
    ActionFailed(String),
    #[error("program rule hit an error: {0}")]
    RuleError(String),
}
```


`Error` is one recoverable type; handlers may return `Err` freely — the
harness logs and surfaces the failure and continues. Never `panic!` inside a
handler.

### 2.7.7 What this means for the example programs

```rust
struct TellSpell { pattern: Regex, spell_id: u32 }

impl TellSpell {
    async fn on_event(&mut self, ev: Event, ctx: &Ctx) -> Result<(), Error> {
        if let Event::Tell { ref message, .. } = ev {
            if self.pattern.is_match(message) {
                ctx.cast_self(self.spell_id).await?;
            }
        }
        Ok(())
    }
}
```

No manual book check, no manual target arg, no manual construction of
actions, no manual task spawning. The same goes for `AutoResponder`: one
line of `on_event`.

### Summary of recommendations

- Async event loop (`tokio_stream`-wrapped broadcast bus) + `async fn on_event`
- `Ctx<'a>` handle: `say`/`tell`/`cast`/`cast_self` + read-only state accessors, owning action construction
- `State` owned by the harness — spellbook, enchantments, in-world flag, uptime — read via `ctx.state()`
- `Event` facade over `ProtocolEvent` (non-program-relevant events filtered before they reach programs)
- Factory helpers / plain closures for the simple auto-responder shapes
- `Result` everywhere; handler failures logged/surfaced, never panicked

## 2.8 Remaining ergonomic gaps (from review)

The seven improvements below close the remaining gaps of the §2.7 shape. Each
lists options with a recommendation; all are **[proposed]**.

### 2.8.1 Multi-program fan-out (one connection, many programs)

Today the harness is one program. For dev/prod, parity with the Discord runner
isn't needed — a single `EventBus` broadcasts to N consumers naturally:

```rust
let runtime = Runtime::builder()
    .server("127.0.0.1:9000")
    .character("MyProgram")
    .program(AutoResponder::new("hello!"))       // task 1
    .program(TellSpell::new(Regex::new("life")?, 123))  // task 2
    .build()
    .await?;

runtime.run().await?;
```

The harness owns the connection and one `State`; each program subscribes to the
same broadcast stream and gets its own `Ctx` (fresh borrow per event).
Spellbook/enchantment state stays shared — it's a character property. Programs
share the bus but never the state; program-local logic state stays in `self`.

Option A (recommended): one runtime, N programs — matches `run_client_with_action_channel`'s
fan-out and the multi-consumer design in `event_bus.rs`.

Option B: one runtime per program, separate connections per program. Simpler per
program, but doubles connections and wastes the shared spellbook.

### 2.8.2 Lifecycle and shutdown

`run()` should be async and handle shutdown, not return a JoinHandle nobody
cleans up:

```rust
// simple case: blocks until ctrl-c / SIGTERM, then cancels the client task
runtime.run().await?;

// advanced case (programs, tests, Discord surfaces): explicit handle
let handle = runtime.start().await?;      // spawns tasks, returns handle
// ... do stuff, inspect state ...
handle.stop().await?;                      // cancels the client task
```

Ready detection: programs learn their character is in world via
`Event::InWorld`; the runtime additionally exposes
`runtime.when_in_world().await` for UIs/surfaces that need it outside a program.

Option A (recommended): builder + async `run()` convenience + explicit
`RuntimeHandle`. Mirrors the `Framework::builder()` + `run()` shape used by
poise/serenity.

### 2.8.3 Convenience accessors on `Ctx`

Already added in §2.7.2: `cast_self(spell_id)` and `ctx.state()/.in_world()`/`.uptime()`/`.character()`. Two more useful ones:

```rust
impl Ctx<'_> {
    pub async fn cast_self(&self, spell_id: u32) -> Result<()>;     // done
    pub fn uptime(&self) -> Option<Duration>;                          // in 2.7.2
    pub fn me(&self) -> Option<&str>;                                  // = character_name, alias
    pub fn protocol_event(&self) -> Option<&ProtocolEvent>;            // opt-in raw escape hatch
}
```

`protocol_event()` is the *only* raw access — a non-program-relevant event (a
spellbook update, a chat event the program ignores) is never visible to programs,
and a program that needs fidelity opts in explicitly here.

**Recommendation**: add `me()` as a short alias for `character_name()` and
`protocol_event()` as the sole raw escape hatch. Skip a bare `uptime_str()`
formatted helper — format it in the program with `{:.#?}` / `Duration` directly;
keeps the handle small.

### 2.8.4 Spawn escape hatch for non-trivial work

`Ctx` wraps the harness's `tokio::spawn` so fire-and-forget work doesn't
leak or hide:

```rust
impl Ctx<'_> {
    pub fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static)
        -> tokio::task::JoinHandle<()>;
}
```

Tasks are tracked by the harness and abort on `stop()` — nothing leaks past
shutdown. This is the promoted Option C from §2.7.1 — Option A for the common
case, `spawn` for the rare one.

### 2.8.5 Config and secrets

`Config::from_file("config.toml")` — never `include_str!` in examples. Secrets
(account/password) are never in the file; resolved from env at runtime.

Option A (recommended): typed serde struct + `from_file` + env resolution at
runtime.
Option B: env-only config, no file. Too rigid for repeatable rigs.
Option C: `include_str!` as shown in the sketch. Convenient for prototypes,
wrong for anything that gets committed.

### 2.8.6 Test harness ergonomics

```rust
let mut harness = gromnie_api::TestHarness::new(MyProgram::default());
harness.feed(Event::Tell { sender: "X".into(), message: "life".into() })
        .feed(Event::InWorld);      // plain Vec-style feed; returns Self for chaining
let actions = harness.actions();      // Vec<SimpleClientAction>
let state   = harness.state();        // &State (spellbook, enchantments)
```

Note the default state fixture: `TestHarness::without_spell(123)` constructs a
`State` missing spell 123 — the refusal path in one line. `TestHarness` is
the composing type over the `RecordingCtx` + `for_test()` primitives from
§5.

One construction path for unit tests (no server, no event bus); the same
harness drives the refusal branch. The `RecordingCtx`/`for_test()` pieces
from §5 are the primitives inside this.

**Recommendation**: one `TestHarness` type + `program.on_event()` directly for the
nearest-to-unit tests; the full bus+loop integration test only once the
harness exists.

### 2.8.7 What this means for the example programs

`AutoResponder` becomes a 3-line, state-free program; `TellSpell` becomes a 6-line,
state-free program; a program with a cooldown timer keeps its own `last_cast: Instant`
in `self` and calls `ctx.spawn()` for the re-arm task. No shared `Arc`s, no
hand-rolled tasks, no manual channels.

## 2.9 The gromnie API vs the shipped discord-bot

The shipped `discord-bot` binary (`crates/gromnie-cli/src/bin/discord-bot.rs`
plus `DiscordConsumer` in `gromnie-runner`) is already a *program*: it consumes the
game's events and emits actions back over the same channel. Comparing the two
designs honestly shows they are the same program with two different
"surfaces", not two unrelated systems.

### Side by side

| Aspect | discord-bot (shipped) | gromnie API (this sketch) |
| --- | --- | --- |
| What it does | forwards in-game chat to a Discord channel; uptime command (slash + messages) | auto-replies, spell casts, custom reactions |
| Event source | `DiscordConsumer` via `run_client_with_action_channel` → `EventBusManager` (sync `handle_event`) | `async fn on_event` over an async event stream |
| Action channel | `Arc<Mutex<Option<UnboundedSender<SimpleClientAction>>>>` handed to a slash-command handler, with a 5 s `tokio::time::timeout` handshake | `Ctx` handle — the runtime gives the handler a typed, `async` action API at registration time |
| State | `Arc<RwLock<UptimeData>>` shared between the Discord-side handler and the game-side consumer, updated via `tokio::spawn` from inside `handle_event` | `State` owned by the harness (spellbook, enchantments, in-world flag), programs get `&State` |
| Execution model | sync `handle_event` + manual `tokio::spawn` for HTTP sends (footgun-prone) | one async loop, `.await` everywhere |
| Errors | `error!` log-and-continue (chat send failure) | `Result` everywhere; handler failures logged/surfaced, never panicked |
| Lifecycle | two tasks in one binary: game client + serenity client, `tokio::select!` on shutdown | one harness task: stream events → `program.on_event(...)` |
| Duplicates | Discord-side handler (ready/slash/message) duplicates lifecycle logic already in `LoggingConsumer` (e.g. `log_common_protocol_event`) | the harness is the single owner of lifecycle; programs only express business logic |

### Narrowing them

Option A (recommended for v1, minimal disruption): **the Discord bridge is one program in the same harness.** The harness owns: client, bus, event→`Event` normalization, state. The Discord binary becomes a thin wrapper that registers a `discord_bridge` program plus a serenity-side command surface, both driven by the same `Ctx`-style handle.

```rust
let runtime = Runtime::builder()
    .server("127.0.0.1:9000")
    .character("MyProgram")
    .program(discord_bridge(config.discord_channel_id))  // forwards chat → Discord
    .build()
    .await?;

// serenity-side handler: uptime command talks to the same runtime
let uptime = runtime.state().await?.uptime();  // typed access, no Arc<Mutex<>>
```

This keeps the working discord-bot (HTTP, slash commands, uptime) alive while
removing its two worst parts: the `Arc<Mutex<Option<UnboundedSender>>>`
handshake and the sync-consumer-with-spawned-tasks pattern. The runtime is
reusable for any other bridge (Slack, a TUI, a future web UI) — Discord becomes
one of N "surfaces".

Option B (more general, bigger): **one runtime, N surfaces.** A `Runtime`
owns the client + bus + `State`; each surface (Discord, TUI, program logic) is a
separate task that subscribes to a typed `RuntimeEvent` stream and holds a
`SurfaceCtx` handle. Replaces `EventConsumer`/`run_client_with_action_channel`
entirely. More idiomatic and elegant, but it rewrites `discord-bot` and every
consumer — too big for this increment.

Option C (do nothing): keep both as-is. Simplest, but the sketch and the shipped
discord-bot drift further apart every release.

**Recommendation: Option A for v1.** It narrows the two systems where they
actually differ (action handle, runtime ownership, state model) while leaving
the working discord-bot intact. Option B is the natural next step once the
harness exists and a second surface (TUI) proves the "N surfaces" idea.

### What this buys the discord-bot

- `Ctx`-style typed actions replace the hand-rolled `SimpleClientAction`
  `send` — including the cast path the sketch adds.
- `State` (uptime, in-world flag, spellbook) is readable from the
  serenity-side handler or commands directly, no `tokio::spawn` for state
  updates.
- The `handle_event`/`tokio::spawn` pattern disappears for the bridge; the
  bridge is just a program with an async handler.
- Chat forwarding and game events share one normalization path
  (`Event::from(&event)`) instead of `as_chat_message()` + log helpers.

## 3. The example programs

### TellSpell end to end

`examples/tell_spell.rs`:

```rust
use gromnie_api::{Error, Ctx, Event};
use regex::Regex;

pub struct TellSpell {
    pub pattern: Regex,
    pub spell_id: u32,
}

impl TellSpell {
    pub async fn on_event(&mut self, ev: Event, ctx: &Ctx)
        -> Result<(), Error>
    {
        if let Event::Tell { ref message, .. } = ev {
            if self.pattern.is_match(message) {
                ctx.cast_self(self.spell_id).await?;
            }
        }
        Ok(())
    }
}
```

`main.rs` (hand-written mode — the factory helpers in §2.7.4 are the 80% shortcut):

```rust
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    // from a file: no secrets in the (committable) file; secrets from env
    let config = gromnie_api::Config::from_file("config.toml")?;
    let mut program = TellSpell { pattern: Regex::new("life")?, spell_id: 123 };

    let runtime = gromnie_api::Runtime::builder()
        .server(config.server)
        .character(config.character)
        .program(program)   // harness takes ownership of the state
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
// 3. subscribe to the bus; normalize events to Event (non-events dropped)
// 4. apply spellbook / enchantment events to State
// 5. loop: program.on_event(&ev, &ctx) — fresh borrowed ctx each event
// 6. on shutdown: cancel the client task
```



### Declarative sugar for the simple cases

The common shapes are factory functions — the equivalent of `AutoResponder` in a
line, without a struct or a macro:

```rust
let program = gromnie_api::auto_respond(Regex::new("^hi")?, "hello!");
```

Options when the factories are not what you want:

- **Closures with state** (recommended for non-trivial cases): hand-written
  `impl` or a struct holding its state and calling `ctx.tell/cast_self`.
- **Factory with targets** (`cast_on_tell(pattern, spell)`): covers
  cast-on-tell with self as target; use a hand-written `impl` for named
  targets or multi-step behavior.
- **A `macro_rules!` sugar** (`on tell "^hi" => ctx.tell(...)`): optional,
  deferred — most concise, but adds a second shape to document.



### Auto-responder (respond to any `@` tell)

```rust
pub struct AutoResponder { pub auto_reply: String }

impl AutoResponder {
    async fn on_event(&mut self, ev: Event, ctx: &Ctx) -> Result<(), Error> {
        if let Event::Tell { sender, .. } = ev {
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
2. **Execution environment**: do programs run in-process (same task) or in
   `gromnie-scripting` WASM? WASM was designed for live-reloadable scripts and
   is probably wrong for stateful programs. Recommend in-process.
3. **Concurrency**: multiple programs in one process (one `EventBus`, multiple
   consumers) vs one program per process? Probably the former for dev, latter for
   prod. Not yet decided.
4. **Tests**: `gromnie-runner` has no program-level tests. Suggest a `FakeTransport`
   + `FakeActionSink` harness mirroring `load-tester`'s multi-client plumbing.

## 5. Testing (proposed)

### What to test and how

- **AutoResponder / TellSpell handlers**: drive `program.on_event(...)` directly with hand-built `Event`s; assert actions via a `RecordingCtx`. No server, no IPC.

```rust
let mut program = TellSpell { pattern: Regex::new("life")?, spell_id: 123 };
let mut harness = TestHarness::new(program);                  // §2.8.6
harness.feed(Event::Tell { sender: "X".into(), message: "life drain!".into() })
        .feed(Event::InWorld);

assert!(matches!(
    harness.actions().as_slice(),
    [SimpleClientAction::CastSpell { spell_id: 123, .. }]
));
```

- **Refusal branch**: `TestHarness::without_spell(123)` — same program, state without the spell; assert `Error::SpellNotInBook(123)` is surfaced and no `CastSpell` action is emitted.

- **Harness-level integration**: a `FakeTransport` + in-memory event bus drives 2–3 scripted `Event`s through the real loop; asserts state application (`spellbook` population, enchantments add/remove) and that `program.on_event` sees the right state. Heavy test, kept small.

**Recommendation**: start with the unit-level `TestHarness` tests (cheap, cover the program logic); add the `FakeTransport` integration test only once the harness exists.

## 6. Recommended v1 scope


- Extend `SimpleClientAction` with `CastSpell` (with `SpellTarget`).
- Capture the character spellbook (`ACQualities.spell_book`) into events and
  track it (`HashMap<LayeredSpellId, SpellBookPage>`), plus active enchantments
  (`EnchantmentRegistry`) updated by `MagicUpdateSpell`/`MagicRemoveSpell`.
- New `gromnie-api` crate with the program state/events plumbing (`Event`,
  spellbook/enchantment tracking) and the example programs; reusable over the
  existing event-bus plumbing.
- `AutoResponder` and `TellSpell` programs as example + test targets.
- `FakeTransport` harness for tests.

Do **not** extend the WASM scripting system to cover this; it has a different
shape.
