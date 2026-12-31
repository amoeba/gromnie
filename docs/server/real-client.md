# Testing with the real client

`cargo xtask client` runs the real Asheron's Call client against a local
gromnie-server, or [one on another computer](#a-server-on-another-computer). It
takes screenshots, clicks and types, so a script or an agent can check what a
player would see. The client stays in the background: your mouse and keyboard focus
aren't touched.

It works on macOS and Linux.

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
`--fresh` deletes that import, so do it after `start` and before `create-character`.
If your Wine prefix is somewhere else, change the path here and below:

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
cargo xtask client stop --clean            # also deletes the Wine prefixes
```

Without `--as`, the player is `harness`.

## A server on another computer

`start` can join your own gromnie-server elsewhere, instead of starting one:

```bash
cargo xtask client start --as ann --server 192.168.1.5:9100
cargo xtask client start --as bob          # joins the same server
```

It has to listen on that address (`run --host`), and the port after it has to be
reachable too, both over UDP. The harness never stops that server, and its log and
databases aren't here. Once none of your clients run, the next `start` needs `--server`
again, or it starts a server here. The accounts have a password that everyone can read in the
harness's code, so only use this with a test server in your own network.

## Files

Everything is saved in `target/client-harness`:

- `server.log`: what the server received. Look for `UNHANDLED` to find messages
  it doesn't support.
- `PLAYER.log`: output from alembic and Wine.
- `PLAYER.png`: that player's latest screenshot, unless you gave a path.
- `PLAYER-display.log`: on Linux, output from that player's virtual display.
- `prefixes`: a clone of the Wine prefix for each player.
- `data`: the server's databases.

## Setup

You need:

- The game client in a Wine prefix, with `wine64` (on Linux, `wine`) on your
  `PATH`. The defaults are `~/.local/share/wineprefixes/asherons-call` and
  `C:\Turbine\Asheron's Call\acclient.exe`. To change them, set
  `GROMNIE_WINEPREFIX`, `GROMNIE_CLIENT_PATH` and `GROMNIE_WINE`. The game's folder
  must be in the prefix. If it's a link to somewhere else, all clients share it.
- [alembic](https://github.com/amoeba/alembic) on your `PATH`, which launches the
  client.

On macOS, you also need:

- mingw-w64 (`brew install mingw-w64`), which links the input driver.
- Screen Recording permission for the app you run it from.

On Linux, you also need:

- The Wine version that made the prefix, or one that can use it. Many newer ones
  can't use a 32-bit prefix.
- The 32-bit mingw-w64 and a virtual display:
  `sudo apt install gcc-mingw-w64-i686 xvfb`.
- 32-bit OpenGL, which Wine draws with: `sudo apt install libgl1-mesa-dri:i386`.
- Disk space for one copy of the prefix, about 3 GB, in `~/.cache/gromnie`.

Alembic has no Linux package, so build it from its checkout. This puts `alembic` in
`target/release`:

```bash
rustup target add i686-pc-windows-gnu
cargo build --release -p cork --target i686-pc-windows-gnu
cargo build --release -p cli
```

## How it works

- **Input:** `gromnie-client-driver` is a small Windows program that runs in the
  client's Wine prefix. It posts window messages to the client.
- **Screenshots:** macOS captures the client's window, even behind others. The
  harness cuts off the title bar.

- **Linux:** each client has a virtual display of its own, from Xvfb, which is
  captured instead. So the client never shows up on your desktop, and it needs no
  desktop at all. Its sound is off.

- **Several clients:** the game refuses to start twice in one Wine prefix. So
  `start` clones your prefix for each player, every time. On APFS a clone is
  instant and shares its disk space with the original, even though tools such as
  `du` count it in full.
  On Linux, the first `start` copies the prefix's large files to `~/.cache/gromnie`,
  as read-only files. All clones, from any checkout, have hard links to those, so
  each takes only about 50 MB more. That only works if the checkout is on the same
  disk as `~/.cache`. Otherwise, each clone is a full copy.

  `stop` leaves the clones and the shared files there. `stop --clean` deletes this
  checkout's clones too, or with `--as`, only that player's. The server keeps its
  accounts and characters, but the game's own settings are lost, as with every
  `start`. The shared files stay for the next `start`. To delete those as well, first
  run `stop --clean` in every checkout, and then delete
  `~/.cache/gromnie/client-files`.

  Your own prefix isn't changed, so you can play while the harness runs. On macOS,
  links in the prefix stay as they are. If its Documents folder is a link to yours,
  the clones share the game's settings there with your own client.

- **Processor use:** in each clone, `start` sets `csmt` to 0 under
  `HKCU\Software\Wine\Direct3D`. That turns off Wine's separate Direct3D thread,
  which keeps more than half a core busy per client even while it waits. On Linux,
  the processor also does the drawing, as a virtual display has no graphics card.
  That takes 2 to 3 cores per client, for about 30 frames a second. To use less, set
  `LP_NUM_THREADS` to 2 before `start`, for about 20 frames a second. The default
  is 4.

## Drawing with a graphics card on Linux

This takes far less than drawing with the processor: about half a core and 300 MB of
memory per client, at 30 frames a second. Set `GROMNIE_GPU` before `start`, or use
`--gpu`, with a part of the card's name:

```bash
export GROMNIE_GPU=RENOIR   # the graphics in a Ryzen 5000 processor
```

- The prefix needs [DXVK](https://github.com/doitsujin/dxvk), which Lutris installs.
- It was only tried with AMD cards and Mesa.
- If the computer has two cards, choose the one that your desktop doesn't use.
- A client can freeze when it enters the world. In most places that's rare, but beside
  the scriveners' building south of Holtburg, 7 of 10 entries froze. DXVK then waits
  for the card forever, and nobody knows why yet. Stop that player, and start them
  again without the card: drawing with the processor never froze there.

## Limits

- Each checkout has one server. Several checkouts can run at once: each server takes
  the first free ports from 9100 on, unless you choose with `--port`. `stop` only ends
  what its own checkout started.
- Names of characters can't have digits. The game leaves them out.
- It only connects to the server it starts or to the one that you name with `--server`,
  never to those saved in alembic. It doesn't check whether yours is a public one.
- Typing is limited to plain ASCII.
- Key combinations, such as Shift with another key, aren't supported.
- Don't minimise the client, or screenshots fail.

## Test

These play through login, chat, walking and logging back in, then do it with two
players:

```bash
cargo test -p xtask --test client_harness -- --ignored
```
