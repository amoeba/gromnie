# Sign-in service

Players sign in with their AT Protocol identity, such as a Bluesky account, and their launcher
gets a [login ticket](../../docs/server/experiments.md#signed-tickets) for a game server. One
service works for many servers. It runs at <https://ac.treestats.net>, and has its own
workspace and lock file, so gromnie's build and tests don't include it.

```bash
alembic account login server.treestats.net
```

That's our [test server](../game-server). For one on your own computer, use `localhost`, and
start it with the public key from the site:

```bash
gromnie-server --ticket-server localhost --ticket-key PUBLIC_KEY
```

It only finds out who someone is, and forgets it again. Which accounts are theirs is up to the
game server.

## How it works

1. The launcher makes a secret and listens on a port of the player's computer. It opens
   `/sign-in?server=ID&account=NAME&port=PORT&challenge=HASH`, where the hash is the SHA-256 of
   the secret, as base64url without padding. Without an account, it's the one
   that has the player's handle as its name.
2. The player types their handle and signs in at their own provider. The service only asks for
   their identity, and can't read or write anything of theirs.
3. The browser goes to `http://127.0.0.1:PORT/?code=CODE`, or `?error=refused` or
   `?error=failed`. If the player ticked that they started this on another computer, the page shows
   the code, such as `K7QM-4XWP`, and they type it into the launcher. Launchers can tick that
   beforehand with `&elsewhere=true`.
4. The launcher sends `{"code": CODE, "secret": SECRET}` to `/ticket` as JSON within 5 minutes.
   It gets `{"ticket", "account", "server": {"id", "name", "host", "port"}}`. The ticket works
   for 2 minutes.

The browser shows the code, and not the launcher: otherwise, someone could send a player their own
link and code, and get in as them once they sign in.

`/servers` lists the servers as JSON.

## Servers

They're in [`servers.json`](servers.json). To add one, choose an ID that nobody else has, such as
its address, and deploy again. Its operator starts it with that ID as `--ticket-server`, and with
the public key from the site as `--ticket-key`.

All servers share the key, but a ticket only counts on the server that it names.

## Deploy

The VPS has too little memory to build it, so `deploy.sh` does that on your computer. It needs
[`cargo-zigbuild`](https://github.com/rust-cross/cargo-zigbuild) and the target
`x86_64-unknown-linux-musl`:

```bash
./deploy.sh znc.treestats.net
```

The Dokku app was set up once, like this:

```bash
dokku apps:create ac-sign-in
dokku domains:set ac-sign-in ac.treestats.net
dokku storage:ensure-directory --chown herokuish ac-sign-in
dokku storage:mount ac-sign-in /var/lib/dokku/data/storage/ac-sign-in:/data
dokku config:set --no-restart ac-sign-in PUBLIC_HOST=ac.treestats.net DATA_DIR=/data
dokku resource:limit --memory 128m ac-sign-in
dokku ports:set ac-sign-in http:80:5000
dokku letsencrypt:enable ac-sign-in    # after the first deploy
```

**The private keys** are in `keys.json` in that folder, and nowhere else. The service made them
when it first started. Whoever has them can log in to every linked account on every server that
trusts this service. If they're lost, delete the file: the service makes new ones when it
starts, and each operator needs the new public key.

Logins that aren't done yet are only in memory, so a deploy ends them.
