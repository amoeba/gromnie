# Test server

A gromnie-server that anyone with an AT Protocol identity can try, at `server.treestats.net`, UDP ports
9000 and 9001. It doesn't take passwords, only tickets from the [sign-in service](https://github.com/amoeba/zefir):

```bash
alembic account login                                  # once
alembic account create server.treestats.net NAME
alembic launch --server server.treestats.net --account NAME
```

Everything is only in memory, so **accounts and characters are gone whenever the server
restarts**, such as after most changes to it on main. Create the account again then.
That also means that nobody is a moderator: roles belong to accounts.

## Deploy

[`deploy-server.yml`](../../.github/workflows/deploy-server.yml) deploys main whenever a commit
changes the server. It doesn't wait for the tests. To deploy what's checked out instead, with the
same tools as the sign-in service:

```bash
./deploy.sh znc.treestats.net
```

The Dokku app was set up once, like this:

```bash
dokku apps:create gromnie-server
dokku storage:ensure-directory --chown herokuish gromnie-server
dokku storage:mount gromnie-server /var/lib/dokku/data/storage/gromnie-server:/data:ro
dokku config:set --no-restart gromnie-server DATA_DIR=/data
dokku resource:limit --memory 256m gromnie-server
dokku proxy:disable gromnie-server     # it's no website
dokku domains:disable gromnie-server
dokku checks:disable gromnie-server    # the old one has to free the ports first
dokku docker-options:add gromnie-server deploy "--init -p 9000:9000/udp -p 9001:9001/udp"
```

Docker opens the ports itself, whatever `ufw` says.

**Looks and rooms** come from the game's files, which aren't on the VPS. The server reads them
from `world.db` in that folder when it starts, ignores the rest of the file, and never writes there. To make that file, or a new
one after an update that needs another [import](../../docs/server/mechanics.md#looks), do this on
your computer:

```bash
export DATA_DIR=$(mktemp -d)
gromnie-server import-looks "path/to/client_portal.dat"
gromnie-server import-rooms "path/to/client_cell_1.dat"
scp "$DATA_DIR/world.db" znc.treestats.net:
ssh znc.treestats.net sudo install -m 644 world.db /var/lib/dokku/data/storage/gromnie-server/
ssh znc.treestats.net dokku ps:restart gromnie-server
```

**The listing** on the [sign-in service](https://github.com/amoeba/zefir#servers) is in `config.toml` in that folder, and
the server's key in `server.key`. **Keep a copy of the key:** without it, the server has to
register as a new one, and the public records of its characters name the old one. To change
the listing, or to make it again, stop the server and run `setup` in its place:

```bash
ssh -t znc.treestats.net
dokku ps:stop gromnie-server
sudo ufw allow in on docker0 to any port 9000 proto udp
docker run --rm -it --init -p 9000:9000/udp -e DATA_DIR=/data \
  -v /var/lib/dokku/data/storage/gromnie-server:/data dokku/gromnie-server:latest setup --in-memory yes
sudo ufw delete allow in on docker0 to any port 9000 proto udp
dokku ps:start gromnie-server
```

The firewall rule is only needed because the sign-in service runs on the same computer: its
container can't reach the public address of another one otherwise.

It asks for everything. The answers for this one: list it, `gromnie test server`,
`server.treestats.net`, show the number of accounts, and no passwords.

**GitHub's key** is the secret `DEPLOY_KEY` of the environment `test-server`, which only main can
use. It's in `~/.ssh/authorized_keys` on the VPS with a fixed command, so it can replace this app
and do nothing else:

```
restrict,command="env -u SSH_ORIGINAL_COMMAND dokku git:from-archive gromnie-server --" ssh-ed25519 ...
```

Without `env -u`, Dokku would run whatever command the key's owner sends.
