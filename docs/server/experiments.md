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
| Optional linking | Web sign-in, accounts linked to DIDs, tickets | Needs a decision on scope |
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
  character screen. gromnie-server itself still refuses tickets.

[`experiments/ticket-launcher`](../../experiments/ticket-launcher) launches the client this
way, through alembic's library. With it, the real client sent the ticket unchanged.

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
