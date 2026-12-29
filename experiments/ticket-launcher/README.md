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

gromnie-server takes [signed tickets](../../docs/server/experiments.md#signed-tickets). To try
it with one that you made yourself, run this from the root of the repository:

```bash
cargo run -p gromnie-server -- make-ticket --key ticket.key --server localhost \
  --did did:web:me.example.org --create me |
  cargo run --manifest-path experiments/ticket-launcher/Cargo.toml -- --host localhost --account me
```

## Setup

1. Install [alembic](https://github.com/amoeba/alembic) with `cargo xtask install`.
   This also installs the `cork.exe` that starts the client. An older one doesn't know
   `--ticket`.
2. Choose a client: `alembic config client scan`, then `alembic config client select 0`.

Other people who use the computer can see the ticket while the client runs, so a ticket
should only work once.
