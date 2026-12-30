# Dev containers — `idealyst configure devcontainer`

`idealyst configure` is the home for one-off "set up this aspect of the
project" actions. Its first subcommand, `configure devcontainer`, initializes
(or updates) a [Dev Container](https://containers.dev/) for a project and lets
you toggle optional add-ons: the sidecar services a real app needs — a
database, Redis, an S3-compatible object store, a Playwright MCP browser —
and AI coding agents (Claude Code, Codex) installed inside the container with
your host login carried over.

```
idealyst configure devcontainer            # interactive wizard
idealyst configure devcontainer --non-interactive --database=postgres --redis
idealyst configure devcontainer --non-interactive --claude --codex
```

## What it generates

The command owns exactly one file and appends one reference. Everything else
is yours to edit.

```
.devcontainer/
  devcontainer.json               # yours — we only ensure it lists the managed file
  docker-compose.yml              # yours — the base `dev` service; never rewritten
  docker-compose.idealyst.yml     # OURS — regenerated wholesale every run
```

- **`docker-compose.idealyst.yml`** holds every idealyst-managed service. It is
  regenerated in full on each run, so don't hand-edit it. Docker Compose merges
  the two compose files, so the managed services join the same network (each
  reachable by its service name) and a small `<dev>:` override merges connection
  env vars + `depends_on` into your base dev service.
- **`devcontainer.json`** is touched to make sure its `dockerComposeFile`
  array lists `docker-compose.idealyst.yml` (at most once), and — only when an
  AI agent is enabled — to add its `features` / keyed `postCreateCommand`
  entries (see [AI coding agents](#ai-coding-agents) for the ownership rules).
- If no devcontainer exists yet, a minimal compose-based one is **scaffolded**
  (a Rust dev container + the two compose files).

### Ownership — we never touch your services

Every managed service has an idealyst **canonical name** (`database`, `redis`,
`minio`) and lives only in the managed file. If you add your own `minio` (or
anything else) to `docker-compose.yml` under a different key, it is never in our
file and never touched. The managed file also carries an `x-idealyst` metadata
block (a `x-`-prefixed key Docker Compose ignores) recording which services are
enabled — that's how a re-run knows what to preselect.

## Services

| Canonical name | Variants | Injects into the dev service |
| --- | --- | --- |
| `database` | `postgres` (default), `mysql` | `DATABASE_URL` |
| `redis` | — | `REDIS_URL` |
| `minio` | — | `MINIO_ENDPOINT`, `MINIO_ACCESS_KEY`, `MINIO_SECRET_KEY` |
| `playwright` | — | `PLAYWRIGHT_MCP_URL` |

The `minio` service is an S3-compatible store, RustFS (`rustfs/rustfs`,
pinned), under the `minio` name, host name and env: `minio/minio` can no
longer be pulled from Docker Hub. Its console is on 9001 at
`/rustfs/console/`. RustFS does not read MinIO's data, so it starts from an
empty volume (`idealyst-rustfs-data`); a project upgrading from the MinIO
service keeps its old `idealyst-minio-data` volume until it removes it.

Each data-bearing service also declares a named volume so its data survives
container rebuilds. No host ports are published — the dev container reaches
each sidecar by service name on the compose network.

### Playwright MCP

`playwright` runs the official [Playwright MCP](https://github.com/microsoft/playwright-mcp)
server image (`mcr.microsoft.com/playwright/mcp`) as a sidecar, with its
bundled headless Chromium — so AI agents in the dev container can drive a
real browser over MCP without a browser (or its ~1 GB of dependencies) ever
entering the dev image. The server speaks streamable HTTP at
`$PLAYWRIGHT_MCP_URL` (`http://playwright:8931/mcp`; legacy SSE clients use
`/sse` instead). Hook it up to Claude Code inside the container with:

```
claude mcp add --transport http playwright "$PLAYWRIGHT_MCP_URL"
```

The sidecar's Chromium reaches your app by compose service name — a dev
server listening on `0.0.0.0:3000` in the dev container is
`http://dev:3000` to the browser (not `localhost`, which inside the sidecar
is the sidecar itself). The service passes `--allowed-hosts playwright:8931`
because the server rejects requests whose `Host` header isn't allowlisted (a
DNS-rebinding guard that would otherwise 403 the compose-network name).

## AI coding agents

Two more registry entries install an AI agent CLI *inside* the dev container
instead of running a sidecar:

| Canonical name | Installs via | Variants | Injects into the dev service |
| --- | --- | --- | --- |
| `claude` | The **native installer** (`curl -fsSL https://claude.ai/install.sh \| bash`) in a keyed `postCreateCommand` — no Node.js needed. Anthropic's devcontainer feature is deliberately *not* used: it still wraps the deprecated npm package and its Node auto-install fails on non-Node base images. | `host` (default), `volume` | `CLAUDE_CONFIG_DIR` + a config-dir mount |
| `codex` | `ghcr.io/devcontainers/features/node` + a keyed `postCreateCommand` running `npm install -g @openai/codex` (npm is Codex's official channel; OpenAI publishes no devcontainer feature) | `host` (default), `volume` | `CODEX_HOME` + a config-dir mount |

The variant picks where the CLI's config directory — credentials, settings,
history — lives:

- **`host`** (default): bind-mounts the host's `~/.claude` / `~/.codex` into
  the container, so an existing host login **carries over automatically** — no
  re-login inside the container. The mount lands at a fixed path
  (`/idealyst/agents/<id>`) because a compose mount target can't reference the
  container user's home; `CLAUDE_CONFIG_DIR` / `CODEX_HOME` point the CLI at
  it. Note for macOS Claude Code users: if your host login lives in the
  Keychain rather than `~/.claude/.credentials.json`, the first run in the
  container asks you to log in once; the credential is then written to the
  mounted dir and it's automatic from there. To skip even that one login you
  can seed the file from the Keychain yourself —
  `security find-generic-password -s "Claude Code-credentials" -w > ~/.claude/.credentials.json && chmod 600 ~/.claude/.credentials.json`
  — with the caveat that host (Keychain) and container (file) then hold the
  same grant and refresh it independently.
- **`volume`**: a named Docker volume — nothing shared with the host. Log in
  once per project; the login survives container rebuilds. A keyed
  `postCreateCommand` chowns the volume to the container user (fresh named
  volumes mount root-owned).

## The `idealyst` CLI

`idealyst-cli` installs the `idealyst` CLI itself into the container — an
idealyst project's devcontainer wants it for `idealyst dev` / `lint` /
`configure`. It is a source build from the framework registry
(`cargo install idealyst-cli --index sparse+https://crates.idealyst.io/index/ --locked`),
which is slow cold, so the install root lives in a named volume
(`idealyst-cli-cache`) and the keyed `postCreateCommand` skips the build when
the cached binary already exists — you pay the compile once per project, not
per rebuild. A `/usr/local/bin/idealyst` symlink (refreshed each create) puts
it on PATH. Requires a Rust toolchain in the base image (true for the
scaffolded Rust base). To move a cached CLI to the newest release, run
`idealyst update` in the container — it rebuilds into the same
`/idealyst/cli` root — or drop the volume.

### Ownership in `devcontainer.json`

Agent installs are the one case where idealyst edits more of your
`devcontainer.json` than the `dockerComposeFile` list: it adds `features`
entries and keyed `postCreateCommand` entries (object form, `idealyst-`
prefixed keys). Which keys idealyst added is recorded in the managed compose
file's `x-idealyst.devcontainer` block, and **removal only ever deletes those
keys**. If you already had the feature installed (any version tag) it is left
alone and stays yours; a pre-existing bare-string `postCreateCommand` is
converted to a keyed object entry (`main`) so ours can sit beside it —
semantics unchanged, and it's never removed.

## Full-stack apps: the page's dev stream

A full-stack page (one served by the project's own server) gets
livereload, overlay and hot patches and its build badge from `idealyst
dev`'s stream at `/__idealyst/reload`. In a container the browser can only
reach ports that are forwarded, so where that stream lives matters:

- **Servers built on the framework's `server::router()`** proxy
  `/__idealyst/*` to the dev session (it names the stream in
  `IDEALYST_DEV_STREAM` when it starts the server). The page reaches it on
  its own origin — the app's port, which is forwarded anyway. Nothing to
  configure; the session logs `page dev stream: same-origin through the app
  server`.
- **Any other server** cannot proxy it, and the stream is on a port of its
  own. Pin it in `dev.toml`:

  ```toml
  stream_port = 4777
  ```

  (or `idealyst dev --stream-port 4777`). Inside a container it binds on
  every interface, and `idealyst configure devcontainer` adds it to
  `forwardPorts` with a `portsAttributes` label (`idealyst dev stream`,
  silent auto-forward); change or remove the setting and re-run configure
  to move or drop that entry — only the labelled entry is ever touched.
  The session warns `forward port 4777 to reach the page's dev stream`.

With neither, the stream is on a random loopback port and the session
warns that a devcontainer will not forward it.

### When the dev session is killed

A memory-tight container's OOM killer can SIGKILL `idealyst dev`, which
then runs none of its teardown. The panel cannot restore the terminal,
so the shell echoes mouse escape codes (`^[[<35;49;20M`) until you run
`reset`. The project server does not keep the app's port: a server on
`server::router()` exits when the dev process is gone, and the next
`idealyst dev` stops any other server the killed session left running
(see `docs/server-functions.md`). Give the container more memory, or
build with fewer jobs, if the kills recur.

## The Robot relay

`idealyst dev` hosts a Robot relay that a web app dials (over a WebSocket)
so the MCP server, `idealyst test` and the inspector can drive it. The
relay listens on a random loopback port of the dev process, which a host
browser cannot reach through a container. So the page reaches the relay
on its own origin instead, the same way it reaches the dev stream:

- `--web` in local mode, without a server: the dev web server answers
  `/__idealyst/relay` on the app's port and splices it to the relay.
- A full-stack app whose server is built on `server::router()`: the
  server proxies `/__idealyst/relay` to the relay (it names the relay in
  `IDEALYST_DEV_RELAY` when it starts the server).

The page's robot client dials `/__idealyst/relay` on its own origin
first, then the relay's own URL (`window.IDEALYST_ROBOT_RELAY_URL`).
If the connection drops, it dials again. Nothing to configure and no
extra port to forward. A full-stack server that is not built on the
framework's router cannot proxy the relay, so in a container its page
has no robot bridge.

The relay takes an app only from a page served from loopback or from an
IP address. A forwarded port whose browser URL is a DNS name, such as Codespaces'
`https://<name>-<port>.app.github.dev`, must be listed in
`IDEALYST_ROBOT_ALLOWED_ORIGINS`. Until it is, the robot line reads
`close 1008: origin not allowed`. See "Who may connect" in
[robot.md](robot.md#who-may-connect).

The page shows whether this worked: the dev overlay's badge gets a robot
line, `● robot connected`, or the URLs it tried and when it retries.
The `--interactive` panel lists every app connected to the relay.

### Driving the app from an MCP server on the host

The relay's other side is a TCP bridge that the MCP server connects to.
By default it is on a random loopback port, which is fine when the MCP
server runs in the container too. To drive the app from an MCP server on
the host, pin the bridge's port in `dev.toml`:

```toml
robot_port = 4778
```

(or `idealyst dev --robot-port 4778`). With it set:

- inside a container, the bridge listens on every interface;
- `idealyst configure devcontainer` adds the port to `forwardPorts`,
  labelled `idealyst robot bridge`;
- the session writes `<project>/.idealyst/robot.json`, in the app's own
  directory. The project directory is shared with the host, so an
  `idealyst mcp` started in that directory or below it finds the app
  through this file and connects to the forwarded port. You can also
  pass it directly with `idealyst mcp --robot-port 4778`.

An MCP server started anywhere else, such as the workspace root of an
app in `crates/app`, or another project, does not see that file. To
list the app to every MCP server on the host, add it to the relay
catalog, `~/.idealyst/relays.toml`:

```toml
[[relay]]
app = "my app"                       # label, used when robot.json is absent
dir = "~/code/my-project/crates/app" # the app's directory on the host
port = 4778                          # its robot_port
```

Each scan connects to every listed port and lists the live ones, with
`dir` as the app's `project_root`.

If the port is already taken, the session warns and falls back to a
random loopback port. The panel's header and its robot block show
the port in use, and a pinned port is marked `(pinned)`.

### Driving the dev session from an MCP server on the host

The MCP server's build tools (`dev_session` `status`, `log`, `rebuild`
and `wait`) talk to the session's control endpoint and event stream. In
a container both are on random loopback ports, and the session registers
in the container's `~/.idealyst/dev-sessions`, so an MCP server on the
host cannot see it. Pin both in `dev.toml`:

```toml
control_port = 4779
events_port = 4780
```

For a single run, `--control-port` and `--events-port` override these
settings. Forward any override the host needs to reach. When a pinned
port is busy the session logs a fallback to an ephemeral loopback
listener inside the container. The bound events URL is written to
`.idealyst/events.url`.

With them set:

- inside a container, both listen on every interface;
- `idealyst configure devcontainer` adds them to `forwardPorts`,
  labelled `idealyst dev control` and `idealyst dev events`;
- the session writes `<project>/.idealyst/dev-session.json` (owner-only:
  it holds the control token). An MCP server on the host reads it in its
  working directory and the directories above, and in every `dir` of the
  relay catalog, while the control port answers. Paths come back as the
  host's.

`dev_session` `stop` refuses a container session: its pid is the
container's. Stop it in the container.

## Interactive mode (default)

Running with no flags (and a real terminal) opens a wizard:

- **Already-configured services** get a per-service choice: *Leave as is*,
  *Reconfigure* (reset to a chosen/default variant), or *Remove*.
- **Not-yet-configured services** are offered in a multi-select to add.
- Services with variants (the database) prompt for the variant.

Only the changes you make are applied; anything left "as is" is untouched.

## Non-interactive mode

Pass `--non-interactive` (or run without a TTY, e.g. in CI). One optional-value
flag per service, plus a generic `--service` escape hatch:

| Flag | Effect |
| --- | --- |
| `--minio` | Enable (no-op + warning if already configured) |
| `--minio=remove` | Remove the service |
| `--minio=reconfigure` | Reset to the default variant (blank config) |
| `--database=mysql` | Ensure the `mysql` variant (adds or switches) |
| `--playwright` | Playwright MCP server + headless Chromium sidecar |
| `--claude` | Claude Code in the container, sharing the host login (`host` variant) |
| `--claude=volume` | Claude Code with an isolated per-project login |
| `--codex` | Codex in the container, sharing the host `~/.codex` login |
| `--idealyst-cli` | The `idealyst` CLI in the container (volume-cached source build) |
| `--service <id>[=…]` | Same, for any registered service without a dedicated flag |

`remove` and `reconfigure` are reserved verbs; any other value is treated as a
variant id and validated against the service. Removing the last managed service
deletes `docker-compose.idealyst.yml` and de-references it. An empty invocation
(`idealyst configure devcontainer --non-interactive`) still ensures a base
devcontainer exists.

## Same engine from the MCP server

The logic lives in the shared `configure` crate (`crates/tools/configure`), so
an agent can do the same thing over MCP via the **`configure_project`**
tool — pass `target: "devcontainer"`, `dir` and `items: [{ id, variant?, action? }]` and get back the change
report. The CLI's interactive wizard is the only thing layered on top; both
front-ends drive the identical non-interactive `apply`.

## Extending — adding a service

The service set is a registry, so adding one is a two-step change with no edits
to the CLI or MCP wiring:

1. Implement `DevService` in a new
   `crates/tools/configure/src/devcontainer/services/<id>.rs` — its canonical
   id, label, optional variants, and a `fragment()` returning its
   contributions: an optional compose service mapping (sidecars), env vars +
   mounts for the dev service, named volumes, and any `devcontainer.json`
   `features` / keyed `postCreateCommand` entries (in-container tools like
   `claude`/`codex`).
2. Add it to `registry()` in
   `crates/tools/configure/src/devcontainer/service.rs`.

The wizard checklist, the generic `--service <id>` flag, and the MCP tool all
pick it up automatically. (A dedicated `--<id>` CLI flag is the only optional
extra — add one field in `cmd/configure/devcontainer.rs` if you want the
ergonomic shorthand.)
