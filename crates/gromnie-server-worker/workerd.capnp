# Runs the worker on your own machine with workerd, the open source runtime of
# Cloudflare Workers. See the README next to this file.
#
# workerd marks D1 and storing Durable Objects on disk as experimental.

using Workerd = import "/workerd/workerd.capnp";

const config :Workerd.Config = (
  services = [
    (name = "gromnie", worker = .gromnie),
    (name = "d1", worker = .d1),
    # Where the databases are. `--directory-path data=...` sets it.
    (name = "data", disk = (writable = true)),
  ],
  sockets = [
    # `--socket-addr udp=...` changes these. Clients also log in through this
    # port, as they do on Cloudflare.
    (name = "udp", address = "*:9000", udp = (), service = "gromnie"),
    (name = "http", address = "127.0.0.1:8787", http = (), service = "gromnie"),
  ],
);

const gromnie :Workerd.Worker = (
  modules = [
    (name = "index.js", esModule = embed "build/index.js"),
    (name = "index_bg.wasm", wasm = embed "build/index_bg.wasm"),
  ],
  compatibilityDate = "2026-12-16",
  durableObjectNamespaces = [
    (className = "WorldObject", uniqueKey = "gromnie-world", enableSql = true),
  ],
  # The world is only in memory anyway. Characters are in D1.
  durableObjectStorage = (inMemory = void),
  bindings = [
    (name = "WORLD_OBJECT", durableObjectNamespace = "WorldObject"),
    (name = "AUTH", wrapped = .auth),
    (name = "SHARD", wrapped = .shard),
    (name = "WORLD", wrapped = .world),
  ],
);

const d1 :Workerd.Worker = (
  modules = [(name = "d1.js", bundled = "/workerd/d1.js")],
  compatibilityDate = "2026-12-16",
  # Changing the key or the directory starts with empty databases.
  durableObjectNamespaces = [
    (className = "D1Database", uniqueKey = "D1Database", enableSql = true),
  ],
  durableObjectStorage = (localDisk = "data"),
  bindings = [(name = "DATABASE", durableObjectNamespace = "D1Database")],
);

const auth :Workerd.Worker.Binding.WrappedBinding = (
  moduleName = "cloudflare-internal:d1-api",
  innerBindings = [(name = "fetcher",
    service = (name = "d1", props = (json = "{\"database\": \"auth\"}")))],
);
const shard :Workerd.Worker.Binding.WrappedBinding = (
  moduleName = "cloudflare-internal:d1-api",
  innerBindings = [(name = "fetcher",
    service = (name = "d1", props = (json = "{\"database\": \"shard\"}")))],
);
const world :Workerd.Worker.Binding.WrappedBinding = (
  moduleName = "cloudflare-internal:d1-api",
  innerBindings = [(name = "fetcher",
    service = (name = "d1", props = (json = "{\"database\": \"world\"}")))],
);
