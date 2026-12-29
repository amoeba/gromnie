# Ticket launcher

Launches the real game client with a login ticket in place of a password, for
[linked accounts](../../docs/server/experiments.md#login-tickets). It's a thin program on top
of [alembic](https://github.com/amoeba/alembic)'s library, `libalembic`, with its own
workspace and lock file, so gromnie's build and tests don't include it.

```bash
cargo run -- --host localhost --account me --ticket TICKET
cargo run -- --host localhost --account me < ticket.txt
```

It launches the client that's selected in alembic's settings, with the DLL that's selected for
it, such as Decal's. `--client NAME` picks another one.

gromnie-server doesn't take tickets yet, so for now the login is refused.

## Setup

1. Install alembic from the branch of
   [its pull request](https://github.com/amoeba/alembic/pull/141) with `cargo xtask install`.
   This also installs the `cork.exe` that starts the client. An older one doesn't know
   `--ticket`.
2. Choose a client: `alembic config client scan`, then `alembic config client select 0`.

Other people who use the computer can see the ticket while the client runs, so a ticket
should only work once.
