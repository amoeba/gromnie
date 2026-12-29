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
| Test PDS | A place for test accounts, at `pds.treestats.net` | Being set up |
| Ticket test | Whether the real client sends a ticket that we made up. So far, that's only known from its decompiled code | Not started |
| Prototype | A program outside the server signs in and writes one signed profile. A second one finds and checks it. It also shows if an OAuth crate works in a Worker | Not started |
| Optional linking | Web sign-in, accounts linked to DIDs, tickets | Needs a decision on scope |
| Public profiles | Publishing for each character, with a preview, and deletion | Needs a decision on scope |
| Full sheets and copies | Carrying a name, looks and titles to another server | Needs a decision on scope |
| Transfers | Moving a character with its items between servers that trust each other | Needs a decision on scope, and a second operator |

Ideas for later: achievements as records of their own, and a launcher that signs players in
and gets their ticket.
