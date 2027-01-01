# AT Protocol prototype

The prototype from [`docs/server/experiments.md`](../../docs/server/experiments.md#at-protocol-accounts).
It isn't part of gromnie-server, and has its own workspace and lock file, so gromnie's
build and tests don't include it.

- `publish` signs a player in through their browser and publishes a made-up character,
  signed with the server's key.
- `check` starts from a handle, like an armory site: it finds the player's characters and
  checks who signed them.

```bash
cargo test
cargo run --bin publish -- HANDLE 42
cargo run --bin check -- HANDLE
```

`publish` asks for permission to write `net.treestats.zefir.character` records and nothing else.

## The server that it stands in for

Both programs act for `did:web:proto.pds.treestats.net`. Its private keys are in
`~/.config/gromnie-atproto-test/server.json`. That address only serves two public files,
and sends players who signed in back to `publish` on their own computer. To set it up:

```bash
cargo run --bin setup -- host/site   # makes keys if there are none
```

Then build the image in [`host`](host) and serve it there over HTTPS.

## What a signature shows

`check` refuses a record that was edited, copied to another player, moved to another record
key, or signed with a key that isn't in the DID document of the server it names.

It can't tell if a record is the latest one. A player can put an old one back, and its
signature is still right. `snapshot` goes up with each record, so whoever has seen a later
one can tell. It also can't tell if a server is honest: each site has to choose which ones
it trusts.
