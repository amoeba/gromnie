# Sign-in service

Players sign in with their AT Protocol identity, such as a Bluesky account, and their launcher
gets a [login ticket](../../docs/server/experiments.md#signed-tickets) for a game server. One
service works for many servers. It runs at <https://ac.treestats.net>, and has its own
workspace and lock file, so gromnie's build and tests don't include it.

```bash
alembic account login                               # once, in the browser
alembic account create server.treestats.net me
alembic launch --server server.treestats.net --account me
```

That's our [test server](../game-server). For one on your own computer, use `localhost`, and
start it with the public key from the site:

```bash
gromnie-server --ticket-server localhost --ticket-key PUBLIC_KEY
```

It only finds out who someone is. Which accounts are theirs is up to the game servers: a player can
have many on each, and a server gives an account to whoever created it.

## How it works

Signing in:

1. The launcher makes a secret and listens on a port of the player's computer. It opens
   `/sign-in?port=PORT&challenge=HASH`, where the hash is the SHA-256 of the secret, as base64url
   without padding.
2. The player types their handle and signs in at their own provider. The service only asks for
   their identity, and can't read or write anything of theirs. [Testers](#character-sheets) are
   also asked if it can write their character records.
3. The browser goes to `http://127.0.0.1:PORT/?code=CODE`, or `?error=refused` or
   `?error=failed`. If the player ticked that they started this on another computer, the page shows
   the code, such as `K7QM-4XWP`, and they type it into the launcher. Launchers can tick that
   beforehand with `&elsewhere=true`.
4. The launcher sends `{"code": CODE, "secret": SECRET}` to `/session` as JSON within 5 minutes.
   It gets `{"session", "did", "handle"}`. The handle is `null` if they typed their DID instead.

The browser shows the code, and not the launcher: otherwise, someone could send a player their own
link and code, and get in as them once they sign in.

With the session, launchers get tickets without the browser:

- `POST /ticket` with `{"server": ID, "account": NAME, "create": false}` returns
  `{"ticket", "server": {"id", "name", "host", "port"}}`. The ticket works for 2 minutes. With
  `true`, it creates the account. A status of 401 means that the player has to sign in again.
- `DELETE /session` logs out.

Both need the header `Authorization: Bearer SESSION`. A session works for all servers, until 90 days
after it was last used. Whoever has it can play as that person, so launchers have to keep it like a
password. Signing out at the provider doesn't end it.

`/servers` lists the servers as JSON.

## Servers

They're in [`servers.json`](servers.json). To add one, choose an ID that nobody else has, such as
its address, and deploy again. Its operator starts it with that ID as `--ticket-server`, and with
the public key from the site as `--ticket-key`.

All servers share the key, but a ticket only counts on the server that it names.

## Character sheets

A game server can send the sheet of each linked character when it leaves the world, and now and then
before that, signed with a key
of its own. If the player allowed it, the service writes the record to their repository and shows it
at `/servers/ID/characters/NAME`. If not, it keeps nothing of it.

**Only testers are asked for that so far,** because players can't choose yet which characters are
public. The last sign-in counts: whoever unticks "Publish my characters" then isn't published anymore, and
their pages are gone. Their records stay in their repository until they delete them. The
variable `TESTERS` has their DIDs, with spaces between them.

To let a server send sheets, make a key with `gromnie-server make-record-key FILE`, and add the public
one to `servers.json` as `record_key`. The server then starts with these:

```bash
--publish-to https://ac.treestats.net --publish-as did:web:ac.treestats.net:servers:ID --record-key FILE
```

The service hosts the DID document of each such server at `/servers/ID/did.json`, so anyone can
check the signatures.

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

**Sessions** are in `sessions.db` there: the DID, a hash of what the launcher has, and when it was last
used. If that's lost, everyone has to sign in again. Deleting it signs everyone out.

**Published characters** are in `characters.db` there, along with what lets the service write the
records of testers. Together with the private keys, whoever has it can write their character records,
but nothing else of theirs. If it's lost, the records stay, but the pages are gone until testers
sign in again and their characters' next sheets arrive. That's when they leave the world, or within
4 hours.

Logins that aren't done yet are only in memory, so a deploy ends them.
