# The gromnie API: handler-based client design

Goal: a Rust program that logs in as a character and then acts and reacts to
game events. Example programs: respond to any `@` tells with a fixed
auto-reply, or react to specific tells by casting spells.

This document describes the **settled design**. It replaced the earlier
"Harness + State + factory" sketch; every piece marked **[proposed]** does not
exist in the repo yet.

## 1. Big picture

```
your program
    │
    │  registers handlers, then
    ▼
GromnieClient ──► driver loop (protocol, scene, reconnect)
    │                  │
    │                  └─► event queue: ClientEvent
    ▼
dispatch task ──► handlers in registration order
                      │
                      └─► Ctx ──► game actions (say / tell)
```

A program is a closure that captures its own state and returns a future. The
dispatch loop lives inside the client; the handler never touches the
`ClientHandle` or the wire.

The program owns its state. The client owns the connection, the scene, and
the event stream, plus a small amount of harness-side state (see §7).

## 2. Construction

The library takes explicit values. Env-driven configuration is an explicit
opt-in, never a silent default.

```rust
// explicit, the library's default:
let client = GromnieClient::builder()
    .with_server("127.0.0.1:9000")
    .with_account("me", "hunter2")
    .with_character("My Character")   // optional: auto-enter world
    .connect()
    .await?;

// explicit opt-in for scripts/programs:
let client = GromnieClient::builder_from_env()?
    .connect()
    .await?;
```

`builder_from_env()` reads `GROMNIE_SERVER`, `GROMNIE_ACCOUNT`,
`GROMNIE_PASSWORD`, and optionally `GROMNIE_CHARACTER`. It fails with
`ApiError::MissingServer` / `MissingAccount` / `MissingPassword` if any
required variable is unset. The builder itself is never populated from the
environment.

Credentials are never logged or Debug-printed; they are only used to build
the login request.

## 3. Handlers

```rust
client.on_event(|event, ctx| async move {
    match event {
        ClientEvent::Protocol(ProtocolEvent::S2C(
            S2CEvent::HearSpeech { message, .. } | S2CEvent::HearDirectSpeech { message, .. },
        )) => println!("chat: {message}"),
        _ => {}
    }
    Ok(())
});

client.run().await?;
```

- Handlers are registered **before** `run()`.
- A handler is `FnMut` and can capture mutable state, e.g. `move |event,
  ctx| async move { last_cast.await; ... }`. Each handler is called in
  registration order, one event at a time.
- Handlers get every event while the client runs. Events wait for a slow handler,
  and gromnie logs a warning if very many are waiting.
- After the client stops, handlers have 5 seconds to finish the events that are
  still waiting. Then `run()` drops the rest and logs a warning.
- `Ctx` (see §4) is the handler's only channel back to the client.
- A handler that returns `Err` is logged and skipped; the next handler and
  the next event proceed. A handler that panics kills the dispatch task
  (not the client).
- Handlers see the raw `ClientEvent`. There is intentionally no event facade
  yet — see §8.

## 4. The `Ctx` handle

```rust
pub struct Ctx { /* owned: game-action sender + scene watch */ }

impl Ctx {
    pub async fn say(&self, message: impl Into<String>) -> Result<(), ApiError>;
    pub async fn tell(&self, recipient: impl Into<String>, message: impl Into<String>)
        -> Result<(), ApiError>;
    pub fn scene(&self) -> Scene;
    pub fn in_world(&self) -> bool;
    pub fn character_name(&self) -> Option<String>;
}
```

`Ctx` owns a clone of the client's game-action sender and scene watch
channel, so it is `'static` and can be captured by spawned futures. It is
read-only over the client's scene; mutations happen only through sends. The
future is owned by the dispatch task; handlers never touch the driver loop.

Chat is the built-in vocabulary. Adding more actions (casting, movement) is
the next step — see §7.

## 5. Lifecycle: `run()`, handle, shutdown

```rust
let handle = client.handle();                 // cheap clone, before run()

tokio::spawn(async move {
    tokio::signal::ctrl_c().await.unwrap();
    handle.shutdown();
});

let exit = client.run().await?;               // returns LoopExit
```

- `run()` **consumes the client** and blocks until the driver loop stops —
  either via a `handle.shutdown()` (or an explicit `client.disconnect()`), an
  unrecoverable error, or an external signal. It returns the `LoopExit`.
- `handle()` returns `ClientControls`, a cheap cloneable shape:
  - `shutdown()` — request shutdown (loop stops on its next iteration).
  - `exit_reason()` — the reason the loop stopped.
  - `wait_for_exit()` — resolve once the loop stops.
  - `when_in_world()` — resolve with the `InWorldScene` once the scene is
    `InWorld` (or `None` if the loop exits first).

There is intentionally no `start()`/`stop()` pair; the handle plus `run()`
covers the same ground. Programs that need to keep the client alive for
*another* task (e.g. a TUI driving the same client) can hold the handle and
drop `run()` into a separate task — but that is not the default path and is
not recommended for simple programs.

## 6. Example programs

### Chat logger

```rust
use gromnie_client::api::GromnieClient;
use gromnie_client::client::{ClientEvent, ProtocolEvent, S2CEvent};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut client = GromnieClient::builder_from_env()?
        .with_character("MyCharacter")
        .connect()
        .await?;

    client.on_event(|event, _ctx| async move {
        match event {
            ClientEvent::Protocol(ProtocolEvent::S2C(
                S2CEvent::HearDirectSpeech { sender_name, message, .. },
            )) => println!("{sender_name}: {message}"),
            _ => {}
        }
        Ok(())
    });

    let _exit = client.run().await?;
    Ok(())
}
```

### Auto-responder

```rust
let mut client = GromnieClient::builder_from_env()?.connect().await?;

client.on_event(|event, ctx| async move {
    if let ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearDirectSpeech {
        sender_name,
        message,
        ..
    })) = event
    {
        if message.starts_with('@') {
            ctx.tell(&sender_name, "hello!").await?;
        }
    }
    Ok(())
});

client.run().await?;
```

## 7. Future work (not in this design)

- **Speech and chat extraction.** Handlers receive raw `ClientEvent`s today.
  A small `Event` facade over the chat variants (`Tell { sender, message }`,
  `Say { sender, message }`, ...) would make handlers match on the
  facade instead of on `TextBoxChatMessage`. Not built yet.
- **Spell casting.** Casting a spell is not a `GameActionMessage` today. It
  needs an instruction payload that is either synthesized locally or
  sourced from a known-good ACE session. Spellbook state (`ACQualities.spell_book`)
  is not surfaced by the client yet. This is the main extension work — see the
  prior sketch sections for the options (typed `Ctx::cast` vs adding
  `SimpleClientAction::CastSpell`).
- **State owned by the client.** The `State` (spellbook, active enchantments,
  in-world flag) the earlier sketch proposed is not built yet either; handlers
  today read the scene via `Ctx::scene()` / `Ctx::in_world()` /
  `Ctx::character_name()`.
- **Factory helpers** for the simple auto-responder shapes. Not built yet.

## 8. Non-goals and constraints

- No `EventConsumer` fan-out. The dispatch task is one stream, one task.
- No `Event` facade yet (see §7). Programs extract what they need from the
  raw `ClientEvent`.
- No WASM scripting integration.
- No `start()`/`stop()` handle API — the handle + `run()` path is the
  single lifecycle.
