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

Decided by the maintainer on 2026-12-28:

- Linking is optional. Local accounts stay the default.
- Linking publishes nothing. Players turn on publishing for each character.
- The server stores the permanent identifier (DID), not the handle, which can change.
- Each server has its own signing key, made when the server is set up.
- Record types are named under `ac.treestats.net`, so they start with `net.treestats.ac.`.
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
| Sign-in service | Web sign-in, accounts linked to DIDs, and a ticket for whoever signed in | Next |
| Public profiles | Publishing for each character, with a preview, and deletion | Needs a decision on scope |
| Full sheets and copies | Carrying a name, looks and titles to another server | Needs a decision on scope |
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

gromnie-server only takes tickets if the operator gives it a public key. Whatever has the private
key decides who can log in to which account, and the server doesn't ask it anything. Passwords
still work as before.

```bash
gromnie-server make-ticket-key ticket.key    # prints the public key
gromnie-server --ticket-server localhost --ticket-key PUBLIC_KEY
gromnie-server make-ticket --key ticket.key --server localhost ACCOUNT    # for testing
```

- **What a ticket says:** the account, the server, when it expires and a random ID. The server's
  name is whatever the operator chose. A ticket for another server doesn't count, even with the
  same key.
- **Time:** the server refuses tickets that last for more than 5 minutes, and those from
  `make-ticket` last for one. So both computers need the right time.
- **Once:** used tickets stay in the database until 5 minutes after they expire, as a
  Worker forgets everything when it stops. A repeat from the same address and port gets the
  same answer again, as clients send those. A player who lost the session can come back from the
  same port with a new ticket, but not with the used one.
- **New accounts:** a ticket for an account that doesn't exist creates it, as a password does.
  Nobody knows a password for it.
- **Accounts that exist:** the server trusts the key for every account, also for those with
  a password and those of moderators. The sign-in service has to find out whose they are.
- **The private key** can log in to any account, so it shouldn't be on the server.
- The format is in [`tickets.rs`](../../crates/gromnie-server-core/src/tickets.rs). The signature
  is Ed25519. With usual names, a ticket has about 170 characters.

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
  record, and shows the address of the client instead of its name. A published permission set
  may give it better words, which hasn't been tried.

The prototype uses `atproto-oauth`, which only supports web services that keep a key of their
own, and doesn't compile for a Worker (0.15.0). `atrium-oauth` (0.3.0), `jacquard-oauth`
(0.12.2) and `atproto-attestation` (0.15.0), which signs the records, do.

Ideas for later: achievements as records of their own, and a launcher that signs players in
and gets their ticket.
