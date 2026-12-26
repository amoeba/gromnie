# gromnie in-game API: a practical guide

This guide walks through writing a small Rust program against gromnie —
logging in as a character, reacting to game events, and sending actions.

> Scope: this is a working sketch. The API exists today for the chat paths
> and scene queries; spell casting and the event facade are still future
> work (see `docs/ingame-api.md` §7).

## 1. Build a client

The library never reads the environment behind your back. Give it explicit
values, or ask it to read the environment on purpose:

```rust
use gromnie_client::api::GromnieClient;

// Explicit:
let client = GromnieClient::builder()
    .with_server("127.0.0.1:9000")
    .with_account("me", "hunter2")
    .with_character("MyCharacter")   // optional: auto-enter the world
    .connect()
    .await?;

// Opt-in env-driven:
let client = GromnieClient::builder_from_env()?
    .with_character("MyCharacter")
    .connect()
    .await?;
```

`builder_from_env()` reads `GROMNIE_SERVER`, `GROMNIE_ACCOUNT`,
`GROMNIE_PASSWORD` (required) and `GROMNIE_CHARACTER` (optional). It fails
with `ApiError::MissingServer` / `MissingAccount` / `MissingPassword` if any
required variable is unset.

## 2. Register handlers

```rust
use gromnie_client::client::{ClientEvent, ProtocolEvent, S2CEvent};

let mut client = GromnieClient::builder_from_env()?
    .with_character("MyCharacter")
    .connect()
    .await?;

client.on_event(|event, ctx| async move {
    match event {
        // direct (@) tells — note there is no sender on TextboxChatMessage;
        // direct speech carries sender_name.
        ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearDirectSpeech {
            sender_name,
            message,
            ..
        })) => {
            if message.starts_with('@') {
                ctx.tell(&sender_name, "hello!").await?;
            }
        }
        // nearby chat
        ClientEvent::Protocol(ProtocolEvent::S2C(S2CEvent::HearSpeech {
            sender_name,
            message,
            ..
        })) => {
            println!("{sender_name}: {message}");
        }
        _ => {}
    }
    Ok(())
});
```

Handlers are registered before `run()`. You can register more than one; they
run in registration order, one event at a time. Mutable state lives in the
closure's captured environment — handlers are `FnMut`, so `let mut lines =
0; client.on_event(move |event, _ctx| async move { lines += 1; ... })` works.

A handler that returns `Err` is logged and skipped. A handler that panics
kills the dispatch task (and with it event delivery), so keep handlers total
and small.

## 3. Run until you're done

```rust
let handle = client.handle();                 // cheap clone; e.g. for Ctrl+C

// optional: request a graceful shutdown from a second task
tokio::spawn(async move {
    tokio::signal::ctrl_c().await.ok();
    handle.shutdown();
});

let exit = client.run().await?;   // consumes `client`; blocks until shutdown
println!("loop exited: {exit:?}");
```

`run()` consumes the client and blocks until the driver loop stops — via
`handle.shutdown()`, an explicit `client.disconnect()`, an unrecoverable
error, or an external signal. It returns the `LoopExit`.

Before it returns, your handlers have 5 seconds to finish the events that are
still waiting. After that, `run()` drops the rest and logs a warning. So don't
rely on a slow handler to see the last events, such as the disconnect.

`client.handle()` returns a cloneable `ClientControls` with:

- `shutdown()` — ask the loop to stop
- `exit_reason()` — why it stopped (after the fact)
- `wait_for_exit()` — resolve once it stops
- `when_in_world()` — resolve with the `InWorldScene` once you're in the world

## 4. Things you can do inside a handler

### Chat

```rust
ctx.say("hello world").await?;
ctx.tell("Some Character", "hello!").await?;
```

### Read the scene

```rust
let scene = ctx.scene();       // Scene::Connecting / CharacterSelect / InWorld / ...
if let Some(name) = ctx.character_name() {
    println!("I am {name}");
}
if ctx.in_world() { /* ... */ }
```

### Spawn work

`Ctx` is `'static`, so it can be captured by spawned futures:

```rust
ctx.say("long task starting").await?;
tokio::spawn(async move { /* clone ctx if you need sends */ });
```

## 5. What is not there yet

- **Spell casting** — there is no `Ctx::cast`. Casting needs an instruction
  payload and spellbook state that the client does not surface yet. The
  sketch in `docs/ingame-api.md` §7 is the direction to iterate on.
- **Event facade** — handlers match on raw `ClientEvent`. A small
  `Event` facade (`Tell`/`Say`/...) would make handlers match on meaningful
  variants, not `S2CEvent`. Not built yet.
- **Client-owned state** — no `State` type yet. Scene access via `Ctx` is
  the current way to keep state.

## 6. Error semantics

- A handler returning `Err(ApiError)` is logged and skipped — the loop keeps
  going.
- `client.connect()` failing returns `Err(ApiError)` — the program's entry
  point decides what to do (log and exit, retry, ...).
- `run()` returns the `LoopExit`, which explains how the loop ended
  (`Shutdown`, `Error { .. }`).
- There is no `Result` threading *inside* the dispatch loop: refusal-ish
  events (e.g. a tell the character can't process) are silent skips, not
  fatal errors.
