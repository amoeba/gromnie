# Testing with the real client

`cargo xtask client` runs the real Asheron's Call client against a local
gromnie-server. It takes screenshots, clicks and types, so a script or an agent
can check what a player would see. The client stays in the background: your
mouse and keyboard focus aren't touched.

It only works on macOS for now.

## Quick start

```bash
cargo xtask client start --fresh          # new server data, then log in
cargo xtask client create-character Bob   # ends up in the world
cargo xtask client chat "hello"
cargo xtask client screenshot             # prints the PNG's path
cargo xtask client click 942 688          # a pixel in the PNG is a point to click
cargo xtask client key w --hold-ms 1500   # walk forward
cargo xtask client stop
```

Without `--fresh`, `start` keeps earlier characters. Use `enter-world` to play
the selected one. `cargo xtask client --help` lists every command.

Characters have plain faces and no hair until you import what players can look
like, and those that you create before that never get the clothes that they chose.
`--fresh` deletes that import, so do it after `start` and before `create-character`:

```bash
DATA_DIR=target/client-harness/data cargo run -p gromnie-server -- \
  import-looks "$HOME/.local/share/wineprefixes/asherons-call/drive_c/Turbine/Asheron's Call/client_portal.dat"
```

Dungeons need the lists of rooms, or players miss objects in them. Import them in
the same way, and then restart the server: use `stop`, and `start` without
`--fresh`.

```bash
DATA_DIR=target/client-harness/data cargo run --release -p gromnie-server -- \
  import-rooms "$HOME/.local/share/wineprefixes/asherons-call/drive_c/Turbine/Asheron's Call/client_cell_1.dat"
```

## More than one player

Each player has a name, which is also their account. Choose one with `--as`:

```bash
cargo xtask client start --fresh --as ann
cargo xtask client start --as bob          # joins the same server
cargo xtask client create-character Ann --as ann
cargo xtask client create-character Bob --as bob
cargo xtask client chat "hi Bob" --as ann
cargo xtask client screenshot --as bob
cargo xtask client stop --as ann           # without --as, stops everything
```

Without `--as`, the player is `harness`.

## Files

Everything is saved in `target/client-harness`:

- `server.log`: what the server received. Look for `UNHANDLED` to find messages
  it doesn't support.
- `PLAYER.log`: output from alembic and Wine.
- `PLAYER.png`: that player's latest screenshot, unless you gave a path.
- `prefixes`: a clone of the Wine prefix for each player.
- `data`: the server's databases.

## Setup

You need:

- The game client in a Wine prefix, with `wine64` on your `PATH`. The defaults
  are `~/.local/share/wineprefixes/asherons-call` and
  `C:\Turbine\Asheron's Call\acclient.exe`. To change them, set
  `GROMNIE_WINEPREFIX`, `GROMNIE_CLIENT_PATH` and `GROMNIE_WINE`.
- [alembic](https://github.com/amoeba/alembic), which launches the client.
- mingw-w64 (`brew install mingw-w64`), which links the input driver.
- Screen Recording permission for the app you run it from.

## How it works

- **Input:** `gromnie-client-driver` is a small Windows program that runs in the
  client's Wine prefix. It posts window messages to the client.
- **Screenshots:** macOS captures the client's window, even behind others. The
  harness cuts off the title bar.

- **Several clients:** the game refuses to start twice in one Wine prefix. So
  `start` clones your prefix for each player, every time. On APFS a clone is
  instant and shares its disk space with the original, even though tools such as
  `du` count it in full. Your own prefix isn't changed, so you can play while
  the harness runs.

- **Processor use:** in each clone, `start` sets `csmt` to 0 under
  `HKCU\Software\Wine\Direct3D`. That turns off Wine's separate Direct3D thread,
  which keeps more than half a core busy per client even while it waits.

## Limits

- Each checkout has one server. To run two checkouts at once, give the second
  one another `--port`.
- It only connects to the server it starts, never to a live one.
- Typing is limited to plain ASCII.
- Key combinations, such as Shift with another key, aren't supported.
- Don't minimise the client, or screenshots fail.

## Test

These play through login, chat, walking and logging back in, then do it with two
players:

```bash
cargo test -p xtask --test client_harness -- --ignored
```
