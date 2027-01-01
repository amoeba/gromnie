# gromnie-server: experiments

Ideas that the maintainer wants to try out, tracked apart from the game's mechanics.

**An experiment in here isn't in gromnie-server's scope.** [`mechanics.md`](mechanics.md) says
what is, and only the maintainer changes that. An experiment runs outside the
`gromnie-server*` crates until the maintainer decides that it goes in.

## AT Protocol accounts

Players could link their game account to their AT Protocol identity, the kind that Bluesky
uses. The server could then publish signed records of their characters to the player's own
data server (PDS), where armory sites and other servers can read them. They'd also outlast the
game server.

**The names are Zefir's now.** The service is called Zefir, so its host is `zefir.treestats.net`,
record types such as `net.treestats.zefir.character` start with `net.treestats.zefir.`, and server
identities use that host. [#672](https://github.com/amoeba/gromnie/issues/672) tracked the old
placeholder names, and what changing each one took.

Decided by the maintainer on 2026-12-28:

- Linking is optional. Local accounts stay the default.
- Characters are public by default (2026-12-29, before that it was the other way around). Players
  are told so when they sign in, also that it shows which characters are theirs and roughly when
  they last played. They can make each one private or not publish it.
- The server stores the permanent identifier (DID), not the handle, which can change.
- Each server has its own signing key, made when the server is set up.
- Record types are named under `zefir.treestats.net`, so they start with `net.treestats.zefir.`.
- Characters are copied at first. Moving them for real can come later, so nothing should
  rule it out.
- Linked players log in with a login ticket, which the retail client can send in place of a
  password. A generated password is the fallback.
- Web sign-in runs apart from the game server, best on its own host.

| Step | What it shows | Status |
| --- | --- | --- |
| Test PDS | A place for test accounts, at `pds.treestats.net` | Done: 2 test accounts can write, read and delete records |
| Ticket test | Whether the real client logs in with a ticket that we made up | Done: [it does](#login-tickets) |
| Prototype | A program outside the server signs in and writes one signed profile. A second one finds and checks it. It also shows if an OAuth crate works in a Worker | Done: [both work](#prototype). OAuth crates were only compiled for a Worker, not run in one |
| Tickets in the server | gromnie-server takes [signed tickets](#signed-tickets), if the operator turns them on | Done. The maintainer brought optional linking into scope on 2026-12-28 |
| Accounts linked to DIDs | Tickets say who someone is, and the server knows [whose accounts are whose](#signed-tickets). It can also do without passwords | Done |
| Sign-in service | [Web sign-in](#sign-in-service) for many servers, and a ticket for whoever signed in | It runs at `zefir.treestats.net` |
| Public sheets | The server signs a [basic sheet](#character-sheets), and the service publishes and shows it | Done, for everyone who allows it. The maintainer brought it into scope on 2026-12-29 |
| Control over sheets | Signing in on the website, and choosing what's public, private or not published | Done |
| Listing servers | Anyone can [list their server](https://github.com/amoeba/zefir#servers), and none can pass for another. `gromnie-server setup` does it | Done, as decided by the maintainer on 2026-12-29 |
| Overview | Which servers there are, how many accounts and public characters they have, and lists of those | Done |
| Copies | Carrying a name, looks and titles to another server | Needs a decision on scope |
| Transfers | Moving a character with its items between servers that trust each other | Needs a decision on scope, and a second operator |

### Login tickets

Tried with the real client on 2026-12-28:

```
acclient.exe -h HOST -p PORT -a ACCOUNT -glsticketdirect TICKET
```

- The client sends any text as the ticket, unchanged and unencrypted. 34 and 300 characters
  both work.
- The login has the type for a ticket with an account name (0x40000002), and the name from
  `-a`. Without `-a`, the client sent nothing in 45 seconds.
- It sends the same packet every 2 seconds until the server answers. So a ticket that works
  once must still allow repeats from the same address and port.
- With a server changed for the test to take the ticket as a password, the client reached the
  character screen.

[`experiments/ticket-launcher`](../../experiments/ticket-launcher) launches the client this
way, through alembic's library. With it, the real client sent the ticket unchanged.

#### Signed tickets

gromnie-server only takes tickets if a site [lists it](https://github.com/amoeba/zefir#servers), or if the
operator gives it a public key. Whatever has the private
key says who someone is, by their DID. Which accounts that lets them into is up to the server,
which keeps its own list and doesn't ask anybody.

```bash
gromnie-server make-ticket-key ticket.key    # prints the public key
gromnie-server run --ticket-server localhost --ticket-key PUBLIC_KEY
gromnie-server make-ticket --key ticket.key --server localhost --did DID --create ACCOUNT    # for testing
```

- **What a ticket says:** the DID, the account that they asked for, whether to play on it or create
  it, the server, when it expires and a random ID. The server's name is whatever the operator
  chose. A ticket for another server doesn't count, even with the same key.
- **New accounts:** if the name is free, a ticket for creating it makes the account and links it to
  the DID. Nobody knows a password for it. A ticket to play doesn't, so a typo makes no account.
  An identity can have many accounts.
- **Accounts that exist** only take tickets if they're linked to the DID. The operator does that
  with `gromnie-server link-account ACCOUNT DID`, and undoes it with `unlink-account`. That's
  also how someone who lost their identity gets their account back. If they tried to log in,
  the log has their DID.
- **Passwords** still work, also for linked accounts that have one, and moderators can use either.
  With `run --no-passwords`, the server only takes tickets.
- **Time:** the server refuses tickets that last for more than 5 minutes, and those from
  `make-ticket` last for one. So both computers need the right time.
- **Once:** used tickets stay in the database until 5 minutes after they expire, as a
  Worker forgets everything when it stops. A repeat from the same address and port gets the
  same answer again, as clients send those. A player who lost the session can come back from the
  same port with a new ticket, but not with the used one.
- **The private key** can log in to every account that's linked, so it shouldn't be on the server.
  To replace it, give the server both public keys for a while, with `--ticket-key` twice.
- **Not private yet:** tickets are signed, but not encrypted. Whoever sees a player's network
  traffic can read the DID. That has to change before real players use this.
- The format is in [`tickets.rs`](../../crates/gromnie-server-core/src/tickets.rs). The signature
  is Ed25519. With usual names, a ticket has about 200 characters.

### Sign-in service

[`Zefir`](https://github.com/amoeba/zefir) runs at <https://zefir.treestats.net>. Decided by
the maintainer on 2026-12-28: one service for many servers, and alembic's CLI as the launcher for
now.

1. Players prove who they are, once for all servers: `alembic account login` opens their browser.
   The service keeps them signed in until they haven't played for 90 days.
2. They create any number of accounts on each server: `alembic account create SERVER NAME`. The
   server links the account to their DID, and only its operator can change that.
3. They play on those: `alembic launch --server SERVER --account NAME` gets a new ticket each time,
   without the browser.

Tried on 2026-12-28 with a test account and a real browser: signing in, the way back to alembic,
and gromnie-server taking the ticket, which had 190 characters. The real client then showed the
character screen, on a server without passwords. When someone else signed in for the same
account, it said that the name is taken, and isn't linked to their identity.

Missing before real players use it:

- DIDs in tickets have to be encrypted, see above.
- The list of servers is a file, so operators can't add theirs.
- Nothing limits how often someone can begin a login, apart from how many at once.

### Character sheets

Decided by the maintainer on 2026-12-29. When a character of a linked account leaves the world, and
every 15 minutes before that if its sheet changed (every 4 hours if not), the server signs a sheet
and sends it to the sign-in service, if that lists the server. The service writes it to the
player's account if they allowed it, and [shows the public ones](https://github.com/amoeba/zefir#character-sheets).

- **What's in it:** name, server, level, heritage, gender, title, attributes, vitals and trained
  skills, all without enchantments, the character's ID on its server, and when the server signed it.
- **What isn't:** the name of the account, where the character is, what it carries, and its allegiance.
- **What it still gives away:** all of a player's characters are in one repository, next to their
  handle. The time of the record is about when they last played.
- **The record** has the type `net.treestats.zefir.character`, version 2, and is made in
  [`gromnie-server-sheets`](../../crates/gromnie-server-sheets/src/lib.rs). The service hosts the
  servers' DID documents, as game servers have no website.
- **Titles:** the server only knows the names of those that new characters get, so sheets leave out
  others.
- **Players choose** for each character if it's public, private or not uploaded. Public is the
  default, as decided by the maintainer.
- **Private sheets** go into a [space](https://atproto.com/specs/space), which is in public beta
  since 2026-12-01. That controls who can read them, but it isn't encryption: the player's provider
  still can, and so can the sign-in service.

**Reports:** when the server starts and every 15 minutes, it also signs a small report: since when
its shard database exists, and how many accounts it has. `setup --count-accounts no` leaves out the
number.
If the world began again since a sheet was signed, that character doesn't exist anymore, so the
service hides it and deletes its record. That needs a new world to be a new shard database.

### Server identity

A server that registers with [`gromnie-server setup`](https://github.com/amoeba/zefir#servers) gets a DID on our site,
`did:web:zefir.treestats.net:servers:RANDOM`. That's a web address in another form: the document with
the server's public key is at `https://zefir.treestats.net/servers/RANDOM/did.json`. It's an IRI that
anyone can look up, and the server needs no website of its own. But it only works as long as the
site does, and whoever runs the site could put another key there.

**An idea for later: did:plc.** That's what Bluesky's accounts use. The operator would hold the keys
that can change it, so the server would stay the same without our site, and could move to another
one. It would also get a lasting public entry in a directory that Bluesky runs, and its operator would
have to keep one more key safe. Servers could switch, with a statement signed by the same key that
both DIDs are theirs.

### Prototype

[`experiments/atproto`](../../experiments/atproto) ran against the test PDS on 2026-12-28,
with the consent page in a real browser:

- Signing in, renewing the session without the player, publishing and signing out all work.
- The PDS enforces the narrow permission: it refused a record of another type.
- Starting from only the handle, the second program finds the character and checks its
  signature against the key in the server's DID document.
- As a player with full access to their own repository, changing the level or copying the
  record to another account makes the check fail.
- **An older record put back still passes.** Only someone who has seen a later one can tell.
  So transfers need more than a signature.
- **The consent page is vague.** It says "Repository: Publish changes", without the type of
  record, and shows the address of the client instead of its name. The sign-in service now
  has [a text of its own](https://github.com/amoeba/zefir#the-text-on-the-permission-screen) there.

The prototype uses `atproto-oauth`, which only supports web services that keep a key of their
own, and doesn't compile for a Worker (0.15.0). `atrium-oauth` (0.3.0), `jacquard-oauth`
(0.12.2) and `atproto-attestation` (0.15.0), which signs the records, do.

An idea for later: achievements as records of their own.
