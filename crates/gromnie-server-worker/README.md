# gromnie-server-worker

The gromnie server on Cloudflare Workers. Each client's UDP flow invokes the
worker, which relays its datagrams to one Durable Object. That object runs every
connection and has the world, so players can meet. Accounts and characters are
in D1.

The world is only in memory: when the object restarts, for example because of a
deploy, everyone has to log in again and fellowships end.

Build it first:

```bash
cargo install worker-build@0.9.0
worker-build --release --panic-unwind
```

## Run it on Cloudflare

See the comments in [`wrangler.toml`](wrangler.toml) for the databases. Public
UDP traffic also needs a
[Spectrum application](https://developers.cloudflare.com/spectrum/how-to/route-traffic-to-a-worker/)
on a paid zone.

## Run it on your own machine

[workerd](https://workerd.dev) is the open source runtime of Cloudflare Workers:

```bash
mkdir -p data
npx workerd serve --experimental --verbose workerd.capnp --directory-path=data="$PWD/data"
```

It listens on UDP port 9000 and keeps the databases in `data`. workerd considers
its D1 and on-disk storage experimental, so back that directory up.

If you don't need Cloudflare's runtime, the native `gromnie-server` is simpler.

## Test it

```bash
GROMNIE_E2E_WORKER=1 cargo test --test e2e_d1 -- --test-threads=1        # wrangler dev
GROMNIE_E2E_WORKER=workerd cargo test --test e2e_d1 -- --test-threads=1  # workerd
```
