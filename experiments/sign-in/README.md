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

That's our [test server](../game-server). To let others play on yours, [list it](#servers). For one
that only you use, on your own computer, use `localhost`, and start it with the public key from the
site:

```bash
gromnie-server run --ticket-server localhost --ticket-key PUBLIC_KEY
```

Which accounts are theirs is up to the game servers: a player can
have many on each, and a server gives an account to whoever created it.

## How it works

Signing in:

1. The launcher makes a secret and listens on a port of the player's computer. It opens
   `/sign-in?port=PORT&challenge=HASH`, where the hash is the SHA-256 of the secret, as base64url
   without padding.
2. The player types their handle and signs in at their own provider. Without the tick for
   their characters, the service only asks for their identity, and can't read or write anything of
   theirs. With it, it can also write their [character records](#character-sheets), and the
   provider shows [our text](#the-text-on-the-permission-screen) for that.
3. The browser goes to `http://127.0.0.1:PORT/?code=CODE`, or `?error=refused` or
   `?error=failed`. If the player ticked that they started this on another computer, the page shows
   the code, such as `K7QM-4XWP`, and they type it into the launcher. Launchers can tick that
   beforehand with `&elsewhere=true`.
4. The launcher sends `{"code": CODE, "secret": SECRET}` to `/session` as JSON within 5 minutes.
   It gets `{"session", "did", "handle"}`. The handle is `null` if they typed their DID instead.

The browser shows the code, and not the launcher: otherwise, someone could send a player their own
link and code, and get in as them once they sign in.

With the session, launchers get tickets without the browser:

- `POST /ticket` with `{"server": SERVER, "account": NAME, "create": false}` returns
  `{"ticket", "server": {"did", "id", "name", "host", "port"}}`. `SERVER` is a DID or its last part,
  or the address, such as `play.example.org:9000`. The port can be left out if there's only one
  server at that host. The ticket works for 2 minutes. With
  `true`, it creates the account. A status of 401 means that the player has to sign in again.
- `DELETE /session` logs out.

Both need the header `Authorization: Bearer SESSION`. A session works for all servers, until 90 days
after it was last used. Whoever has it can play as that person, so launchers have to keep it like a
password. Signing out at the provider doesn't end it.

`/servers` lists the servers as JSON. The start page also shows how many accounts each has, if it
tells, and how many public characters. `/servers/ID` lists those, up to 500.

Players can also sign in on the site itself, at `/sign-in` without anything else. Their browser
then gets a cookie, which can't get tickets, and a launcher's session can't open their account
page. The start page shows whether they're signed in, and as whom, with a button to sign out.

## Servers

Anyone can list theirs:

```bash
gromnie-server setup    # asks for its name and address, and lists it
gromnie-server run
```

`setup` makes a key for the server, `server.key` in the folder `gromnie-data`, or in `DATA_DIR` if
that's set, and keeps the answers in `config.toml` there. To change something, run it again. For
scripts, `gromnie-server setup --help` lists the options that answer the questions.

`gromnie-server run --in-memory` tries something without telling the site. If the server should always
forget everything when it stops, use `setup --in-memory yes`.

What identifies a server is its key, and the site gives it a DID, such as
`did:web:ac.treestats.net:servers:k3v9x2m7q4w8p5ta`. That never changes. The name does if its
operator wants, and is only for people to read. Tickets for the server have the DID in them, and so
do the sheets that it sends.

No server can pass for another:

- Only whoever has its key can change what's listed, or send sheets for it.
- An address belongs to one server. To get one, a server has to be there: the site sends random
  bytes to that UDP port, and the server signs them. If there was another server at that address, it's
  not listed anymore, since that one isn't there now. It keeps its DID, and is listed again once it
  registers with another address.
- A name also belongs to one server. Capitals and spaces make no difference. Names can still
  look alike, so the site always shows the address too.
- A server can only send sheets of players who got a ticket for it here at least once. Otherwise,
  it could make up characters of anyone. The site doesn't tell the server if it ignored one.

The site doesn't check who runs a server, or what it does. If an operator loses the key, they
register again, as a new server.

`setup` sends `POST /servers`, which takes a
[registration](../../crates/gromnie-server-sheets/src/registration.rs): the
name, address and time, signed with the key. It returns `{"did", "ticket_key", "page"}`, or
`{"error"}` with what to tell the operator. To change the name or address, send another one with the
same key. The site only asks the server again if the address is new. It has to be a public IPv4
address, or a name for one. To try this on one computer, set `ALLOW_PRIVATE_SERVERS`.

To take a server off the list, remove it by the last part of its DID:

```bash
docker exec ac-sign-in.web.1 /gromnie-sign-in remove-server ID
```

Nothing stops it from registering again.

[`servers.json`](servers.json) has the ones that come with the site. Their tickets have the ID
from there instead of a DID. They can't be changed or replaced by a registration.

All servers share the ticket key, but a ticket only counts on the server that it names.

## Character sheets

A game server can send the sheet of each linked character when it leaves the world, and now and then
before that, signed with a key of its own. If the player allowed it when they signed in, the
service puts the record where they chose. If not, it keeps nothing of it.

Players choose that for each character, and for new ones, at `/account`:

- **Public**, the default: the record is in their public repository. It's shown at
  `/servers/ID/characters/NAME`.
- **Private**: it's in a [space](https://atproto.com/specs/space) of theirs, with the type
  `net.treestats.ac.private`. Only they can see it at `/account`. It isn't encrypted: the
  operators of their provider, of the game server and of this service can read it.
- **Not uploaded**: the service only keeps the name, so that they can choose something else later.

If they change that, the record moves at once, and the old one is deleted. Others can have copied a
public one before. If their provider can't be reached, it isn't shown here anymore, and the rest
happens when they save again or the next sheet arrives.

Not every provider has spaces yet. Those leave them out of what they allow, and then nothing
private is uploaded, and nothing is made public instead. If there are private records from an earlier
sign-in that allowed them, they stay until another one does.

**Stopping:** "Delete everything" deletes all records that the service wrote, and ends its
permission. If they allow it again, nothing is uploaded until they choose that. The last sign-in
also counts: without the tick, the service stops writing records and showing characters, but those
at the provider stay.

Servers that are listed send them by themselves.

The server also reports when its world began, at `/reports`. After it starts over, such as our test
server on each restart, the service hides the characters from before and deletes their records. If a
provider can't be reached, it tries again after each report.

The service hosts the DID document of each such server at `/servers/ID/did.json`, so anyone can
check the signatures.

## Moderation

Moderators sign in on the site like everyone else. On the page of a character or a server, they
then have a button to hide it. `/moderation` lists what's hidden, and can show it again. The DIDs of
moderators are in `MODERATORS`, with commas between them:

```bash
dokku config:set ac-sign-in MODERATORS=did:plc:...
```

It only takes DIDs, since a handle can go to someone else. The start page shows the DID of whoever is
signed in. Whoever is taken out of the list can't moderate anymore, also if they're still signed in.

- **A hidden character** isn't on the site for anyone, also after new sheets or if its player makes it
  private and public again. The player sees that at `/account`. If the server starts over, the
  character is gone, and so is this.
- **A hidden server** and its characters aren't on the site or in the JSON list, also if it registers
  again with the same key. People who know its address can still play there.

Records stay in the player's public repository, since that belongs to them. Moderators can't see private
characters.

## The text on the permission screen

Players' providers ask them if this service can write their characters. The title and text there,
and what exactly it allows, are a
[permission set](https://atproto.com/guides/permission-sets), `net.treestats.ac.authCharacters`.
Anyone can look it up, starting from a DNS record:

1. The TXT record of `_lexicon.ac.treestats.net` has the DID of an account,
   `ac-lexicon.pds.treestats.net`, which is only for this.
2. That account has the set as a public record, of the type `com.atproto.lexicon.schema`:
   `at://did:plc:ug7f57scdl77pqb36iu6tpd3/com.atproto.lexicon.schema/net.treestats.ac.authCharacters`.

To change the text, sign in to that account and replace the record. Providers can keep the old one
for a while. If a provider can't look it up, the service asks for the same permissions one by one,
and the screen has the provider's own words for them.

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
used. If that's lost, everyone has to sign in again. Deleting it signs everyone out. `visits.db`
is the same for browsers.

**Servers** that registered are in `servers.db` there, and who got a ticket for which. **Keep a copy of it:** if it's lost, they get
new DIDs when they register again. Until then, nobody can log in there
with a ticket. Sheets from before still name the old DID, and nobody can check those anymore.

**Characters** are in `characters.db` there: what players chose, the newest sheets, also the
private ones, and what lets the service write their records. Together with the private keys,
whoever has it can read and write those, but nothing else of theirs. If it's lost, the records
stay, but the service doesn't know of them or of what players chose until they sign in again and
their characters' next sheets arrive. That's when they leave the world, or within 4 hours. **New
sheets are then public again,** also those of characters that were private.

Logins that aren't done yet are only in memory, so a deploy ends them.
