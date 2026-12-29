# switchyard

Turns curated HTTP API calls into MCP tools.

An agent with a generic HTTP tool can already reach any API. What it cannot do is reach a *specific*
one the same way every time, with a bounded blast radius and a record of what happened. switchyard is
that missing piece: you declare an API call once — its URL template, its narrowed parameter list,
the projection that trims its response — and it becomes an MCP tool whose behaviour is fixed,
whose reachable origins are computable before it runs, and whose every invocation is logged
alongside a snapshot of the definition that produced it.

Three levels of use:

1. **Declarative** — define an `api_call` on a service, bind the service to an authorization as
   an **instance**, and list the instance on an endpoint: every api_call becomes a tool.
2. **Compositional** — a Rune script folds several calls (`api(instance, method, args)`) into one
   model-usable answer, and can keep small pieces of state between runs (`state_*`).
3. **Delegated** — an instance can call an API *as the caller* (Entra on-behalf-of, RFC 8693 token
   exchange) on their own token, never a shared service account; or as an app (client
   credentials), or with a stored token.
4. **Portable** — definitions export as a credential-free YAML pack; the recipient wires up their
   own authorization.
5. **Triggered** — a **hook** (`POST /hooks/{slug}`, verified by an `hmac` signature or a
   `token`) or a **schedule** (cron in a time zone) starts an approved script on its own; the
   script reads what started it with `event()`.
6. **Agents** — a Claude Code agent runs on a runner with a prepared workspace, reaching only its
   endpoints over MCP: `oneshot` returns a value checked against its schema; `session` is a chat
   (in the UI, over `/api/v1/agents/{agent}/sessions/{id}/messages`, or a script's `agent_send`)
   that ends after an idle timeout and continues with the next message.

It is explicitly **not** an aggregator of existing MCP servers, not a generic OpenAPI→MCP
generator, and not a host for anyone else's credentials.

## Quick start

```bash
cp .env.example .env          # set DATABASE_URL and SY_SECRET_KEYS (echo "k1:$(openssl rand -base64 32)")
make db-create                # role + database on your local Postgres
make migrate                  # apply the schema
make seed                     # propose examples/demo.pack.yaml as space drafts
make dev-user                 # a local password admin (dev only, needs SY_PASSWORD_LOGIN=true)
make demo-upstream            # terminal 2: the fake API the demo pack curates
make run                      # terminal 3: server on :8080
```

`make seed` (like every change to the shared space) only proposes **drafts**: sign in as the admin
and approve the change set in the UI (**Changes**) before the `demo` endpoint exists. The CLI
never approves.

**Login is OIDC in production** (`SY_OIDC_*`): the account is created by the first sign-in and its
permissions come from the ID token's permission claim (`member`, `admin`, `endpoint.<slug>.call`,
…). For local development without an IdP, set `SY_PASSWORD_LOGIN=true` and create password users
with `switchyard user add <email> --perms member,admin` (`make dev-user`). `serve` refuses to start
with neither. Definitions live in the **shared space** or in each user's **personal space**; slugs
are unique across both. Every `member` reads the space; an `editor` or `admin` changes it only by
proposing a **pending version** (credentials, authorizations and external apps stay `admin`'s),
and an `approver` (or `admin`) approves or rejects a whole change set in the UI, by the hash the
screen showed. Production keeps running the approved versions; a draft runs only for its author,
in test runs. `SY_APPROVAL_FOUR_EYES=true` keeps the authors of a set from approving it; with it off an
approver may **save and approve** their own change at once (audited as `applied_directly`). A personal
space has no versions — a change applies at once. Hooks, schedules, external apps and `app`
authorizations are space-only (`admin`).

**Commands** (roadmap Fáze 4, Fáze 6) are shell scripts — a list of lines run as one `/bin/sh -e`
script, like a CI job — that **runners** run as tools; the server itself spawns no process. Typed
parameters reach the script only as environment variables (never as text), plus an empty
environment, the **scope variables** it names in `vars` (masked in the output, live lines too), a
working directory per run, hard limits and a kill of the whole process group. Every command names its runners by labels
(`runner: {labels}`); without a matching runner online a run waits its `queue_ttl`, then expires.
**Approving a command lets it run on those runners** with the daemon's user and network, so
production should set `SY_APPROVAL_FOUR_EYES=true`. A personal command runs only on its owner's own
runner. See [`docs/scripting_commands.md`](docs/scripting_commands.md).

**Scope variables** (Fáze 12) are the secrets a command or agent gets, like CI/CD variables: set
one in the UI (Variables, or `PUT /api/vars/{NAME}?scope=personal|space`) — the value is sealed
in the database and never shown again, only replaced or deleted. A space variable is `admin`'s, a
personal one its owner's; neither is versioned. A definition names the ones its process receives
(`vars: [GITHUB_TOKEN]`) and reads only its own scope's; a missing one refuses the run
(`missing_var`) before anything runs.

**Authoring over MCP.** A token minted with `control_plane: true` reaches bare `POST /mcp`: tools
to define and test services, api_calls, scripts, endpoints, commands, skills and agents
(`command.*`, `skill.*`, `agent.*` with `*.preview` and `*.test`) under exactly the `/api` rules
— a space write is only a draft, a test of a draft only for its approver/admin author — plus
`var.list` (names only). It never creates instances, authorizations or variable values. Such a
token has its owner's full rights and never carries endpoint grants (minting both is refused).

**Runners** (Fáze 6, [`docs/runners.md`](docs/runners.md)): register one in the UI (Runners) or with
`switchyard runner add --space --name build-1 --labels linux,dig` — the token is printed once — put
the token in a file only the daemon's user can read (`chmod 600`) and start
`switchyard-runner daemon --server https://sy.example.com --token-file /path/to/token` (or
`make runner` against a local server). It dials out over a WebSocket (`/runner/connect`), so it
works behind NAT; run it as a dedicated OS user — a command has the daemon's rights. The image
carries `switchyard-runner`; tools for commands come from a derived image
(`examples/Dockerfile.commands`). In Kubernetes give `/tmp` an `emptyDir` with a `sizeLimit` and
restrict the runner pod's egress: the SSRF guard does not apply to a command's own connections.

**k8s Jobs** (Fáze 9, [`docs/runners.md`](docs/runners.md#k8s-job-fáze-9)): a space command or
agent with `runner: {image: …}` (no labels) runs in a Kubernetes Job of that image — one pod per
run, and only there. `SY_K8S_NAMESPACE` turns the one pool on; the server creates the Job, a static
runner (`ghcr.io/xmiksay/switchyard-runner`, `make image-runner`) is installed into it by an init
container and connects back with a one-shot token. Namespace, RBAC and NetworkPolicy examples are
in [`examples/k8s/`](examples/k8s/), operations in [`docs/operations.md`](docs/operations.md) §7;
`make test-kind` runs the manual test against a `kind` cluster.
The demo pack's `demo` instance has no authorization (a pack never carries one); bind one in the
UI (Instances, Authorizations) when an upstream needs a credential.

The demo needs no credentials and no network: `make demo-upstream` serves a small catalogue on
`127.0.0.1:8089`, and the demo pack curates it. Set `SY_ALLOW_LOOPBACK_UPSTREAM=1` so the SSRF
guard permits a loopback upstream — it refuses one by default, which is the point.

Mint a token and try it:

```bash
switchyard token mint --label demo
curl -s -X POST http://127.0.0.1:8080/mcp/demo \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call",
       "params":{"name":"get-item","arguments":{"id":"3"}}}'
```

Add `--endpoint demo` (repeatable) to restrict the minted token to specific endpoints. A token
carries its owner's current permissions (calling the space `demo` endpoint takes `admin`,
`approver` or `endpoint.demo.call`) and stops working while the owner is disabled.

The same tool over the HTTP API (bearer only; `200` when the run ends within `wait`, else `202`
with its `run_id` and `Location`, then `GET /api/v1/runs/{id}` or the SSE stream
`/api/v1/runs/{id}/events`; `GET /api/v1/demo/openapi.json` describes every tool you may call):

```bash
curl -s -X POST 'http://127.0.0.1:8080/api/v1/demo/get-item?wait=30' \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -d '{"id":"3"}'
```

For a machine with no person behind it, an admin mints a **space token** — exactly the listed
space endpoints, always expiring: `switchyard token mint --space --label ci --endpoint demo
--expires-in-days 90` (or the Access Tokens screen).

The upstream returns an item with `owner`, `secret_internal_id` and a `_links` block; the tool
returns `{"id":"3","title":"Item 3"}`. That difference is the product. Ask for id `999` and you
get `isError: true` carrying the upstream's own 404 message rather than its error body dressed up
as data.

A hook (Hooks screen, or `POST /api/hooks`) gives a sender a URL. A GitHub-style `hmac` hook
over the script `echo` with the secret `s3cret` takes a delivery like this — `202` and the script
runs asynchronously; the same `X-GitHub-Delivery` again is a `200 duplicate`:

```bash
BODY='{"ref":"main"}'
SIG="sha256=$(printf '%s' "$BODY" | openssl dgst -sha256 -hmac s3cret -hex | sed 's/^.* //')"
curl -s -X POST http://127.0.0.1:8080/hooks/gh -H 'Content-Type: application/json' \
  -H "X-Hub-Signature-256: $SIG" -H 'X-GitHub-Delivery: d-1' -H 'X-GitHub-Event: push' -d "$BODY"
```

**Plugins** bundle a service, its tools, a hook preset and a hook: GitHub, GitLab, Slack and
Telegram are built in (`plugins/`, embedded in the binary). An admin installs one on the Plugins
screen — preview, then install: everything arrives as drafts to approve in Changes — fills its
token there, then sets the hook's secret, picks the handler script and enables it. The handler
shapes a delivery with the plugin's normalizer, e.g.
`endpoint("github", "github-normalize", #{ "event": json_stringify(event())? })`. See
[`docs/plugins.md`](docs/plugins.md).

**A coding agent on GitHub or GitLab** (Fáze 10, the replacement of `agent`): install the
plugin, then import the example pack [`examples/forge/`](examples/forge/) (`switchyard import
--space examples/forge/github-agent.pack.yaml`), adapt its bot name, trigger label, runner and
budgets, approve, and point the plugin's hook at its handler. An issue assigned to the bot,
labelled, or mentioning `@bot` starts a session agent with the repository checked out; later
mentions go into the same session; the agent answers with a comment. Setup:
[`docs/operations.md`](docs/operations.md) §8.

Then point a client at it:

```bash
claude mcp add --transport http switchyard http://localhost:8080/mcp/demo
```

## Commands

`make help` lists everything. The ones that matter day to day:

| | |
|---|---|
| `make check` | fast typecheck, no SPA build |
| `make verify` | lint + all tests — the pre-"done" gate |
| `make test-int [TEST=<module>]` | integration tests (one binary, `tests/it`; `TEST=hooks_intake` runs one module); **`TEST_DATABASE_URL` is required** (a Postgres role with `CREATEDB`) — it fails without it |
| `make test-db-clean` | drop every test template and scratch database, a live run's too — use it only when no test run is active; test runs clean up after themselves and sweep dead runs' leftovers (advisory locks: `TEST_DATABASE_URL` must be a direct Postgres session, no transaction-mode pooler; [`docs/testing.md`](docs/testing.md)) |
| `make run` / `make dev` / `make runner` | server on :8080 / vite on :5173 proxying to it / a runner daemon against it (`SY_RUNNER_TOKEN_FILE`) |
| `make db-create` / `make migrate` / `make db-reset` | create the DB / apply the schema / recreate and migrate |
| `make image` / `make image-runner` | build the container image `switchyard:dev` / the static runner image `switchyard-runner:dev` |
| `make test-kind` | the manual k8s Job test against a `kind` cluster `sy-test` (needs `kind`, `kubectl`, `docker`; not in CI) |
| `switchyard user add <email> --perms member,admin` | create a dev password user (served only with `SY_PASSWORD_LOGIN=true`) |
| `switchyard user disable\|enable <email\|id>` | block a user everywhere at once / undo it |
| `switchyard call <slug> --arg k=v --raw [--endpoint <slug>]` | run one api_call, raw and projected side by side |
| `switchyard token mint --label <l> [--endpoint <slug>] [--owner <email\|id>]` | mint a bearer token, optionally restricted to specific endpoints |
| `switchyard token mint --space --label <l> --endpoint <slug> --expires-in-days <n>` | mint a space system token (no owner, exactly those space endpoints); `token list --space` lists them |
| `switchyard import --space\|--user <email\|id> <pack>` | propose a pack as space drafts, or import it into a personal space |
| `switchyard export --endpoint <slug>` | write a portable YAML pack |
| `switchyard plugin list` / `switchyard plugin install <name> [--dry-run] [--param k=v]` | the built-in plugins / install or update one as space drafts (secrets only in the UI) |
| `switchyard secrets status` / `switchyard secrets rotate [--dry-run]` | count sealed values per key / rewrap them onto the active key |

`--owner` is only needed once more than one account exists.

## Container & release

Operating it — one replica with `strategy: Recreate` (leader lock), `/healthz` and `/metrics`,
backups, escrow of `SY_SECRET_KEYS` and the restore drill — is [`docs/operations.md`](docs/operations.md).

`make image` builds `switchyard:dev` from the `Dockerfile`: a Node stage builds the SPA (version from
`.nvmrc`), a Rust stage embeds it into the release binary, and the runtime stage is
`debian:bookworm-slim` with only `ca-certificates`. The image runs as UID 10001, needs no writable
path other than `/tmp` (a read-only root FS works), and defaults to `ENTRYPOINT ["switchyard"]`,
`CMD ["serve"]`, so any CLI subcommand runs in it too (`docker run … switchyard:dev user disable someone@example.com`).

```bash
docker run --rm -p 8080:8080 --read-only --tmpfs /tmp \
  -e DATABASE_URL=postgres://switchyard:…@db:5432/switchyard \
  -e SY_BASE_URL=https://switchyard.example.com \
  -e SY_SECRET_KEYS=k1:… -e SY_OIDC_ISSUER=… -e SY_OIDC_CLIENT_ID=… -e SY_OIDC_CLIENT_SECRET=… \
  switchyard:dev
```

`serve` applies pending migrations itself at startup; without a reachable database it exits
non-zero after the pool's connect timeout (~30 s). Runtime configuration is all environment:

| Variable | |
|---|---|
| `DATABASE_URL` | required |
| `SY_SECRET_KEYS` | required — `kid:base64(32 bytes)`, comma-separated, first active; seals every stored secret |
| `SY_HOST` / `SY_PORT` | preset to `0.0.0.0` / `8080` in the image |
| `SY_BASE_URL` | the public origin — the OAuth issuer; set it, the default is the bind address |
| `SY_OIDC_ISSUER` / `SY_OIDC_CLIENT_ID` / `SY_OIDC_CLIENT_SECRET` | the login IdP, all three or none; the issuer must be https (http only to loopback) |
| `SY_OIDC_EXTRA_SCOPES` / `SY_OIDC_PERMS_CLAIM` / `SY_PERMS_TTL_HOURS` | extra login scopes / permission claim name (`perms`) / snapshot TTL (168 h) |
| `SY_OIDC_ALLOWED_CLIENTS` / `SY_OIDC_AUDIENCES` / `SY_OIDC_TENANT_ID` | raw login-IdP access tokens on `/mcp`: allowed `azp`/`appid` (empty = off) / accepted `aud` (default the client id) / required `tid` |
| `SY_FEDERATED_TOKEN_FILE` | workload-identity token file for `federated` external apps (default `AZURE_FEDERATED_TOKEN_FILE`) |
| `SY_PASSWORD_LOGIN` | dev/test only: the local password form, off by default |
| `SY_STATE_MAX_VALUE_BYTES` / `SY_STATE_MAX_KEYS` / `SY_STATE_MAX_COMPARES` | optional script state store limits (64 KiB / 10 000 keys per scope / 10 compares per run) |
| `SY_METRICS_TOKEN` | the bearer `GET /metrics` (Prometheus text) asks for; unset, it is not served. `GET /healthz` needs none |
| `SY_RUN_MAX_DURATION` / `SY_API_MAX_WAIT` | the run watchdog in seconds (300) / the cap of `?wait=` on `/api/v1` in seconds (120) |
| `SY_COMMAND_MAX_DURATION` / `SY_COMMAND_MAX_OUTPUT_BYTES` | ceilings over a command's own `max_duration` (3600 s) and per-stream output (1 MiB); the daemon reads them too |
| `SY_PERSONAL_RUNNERS` | members may register runners of their own for their personal commands (default `true`) |
| `SY_RUNNER_HEARTBEAT_SECS` / `SY_RUNNER_LEASE_TTL_SECS` | a runner's heartbeat (10 s) / how long a lease lives without one (30 s, at least twice the heartbeat) before its run is `interrupted` |
| `SY_RUNNER_TOKEN_TTL_DAYS` | a runner token's sliding lifetime, renewed over the WebSocket past half of it (90) |
| `SY_RUNNER_SERVER` / `SY_RUNNER_TOKEN_FILE` | **daemon:** the server's URL (https; http only on loopback) / the token file (mode 600, default `$XDG_CONFIG_HOME/switchyard-runner/token`) |
| `SY_RUNNER_CAPACITY` / `SY_RUNNER_WORKDIR` | **daemon:** jobs at once (2) / root of the per-run working directories (`/tmp/sy-runner`) |
| `SY_RUNNER_MEMORY_BYTES` / `SY_RUNNER_MAX_FILE_BYTES` | **daemon:** `RLIMIT_AS` (2 GiB, `0` = none) / `RLIMIT_FSIZE` (256 MiB) of a command's process |
| `SY_RUNNER_GIT` / `SY_RUNNER_CLAUDE` | **daemon (F7):** absolute paths of `git` for setup checkouts (`/usr/bin/git`) and of the Claude Code CLI for agents (`/usr/local/bin/claude`) |
| `SY_RUNNER_CLAUDE_CONFIG_DIR` / `SY_RUNNER_AGENT_MEMORY_BYTES` | **daemon (F7):** where the operator logged the CLI in (unset: the run's own empty `home/.claude`; or pass `ANTHROPIC_API_KEY` / `CLAUDE_CODE_OAUTH_TOKEN` to the daemon — switchyard holds no Claude credential) / `RLIMIT_AS` of an agent's CLI (`0` = none, the default: Node reserves a large address space) |
| `SY_K8S_NAMESPACE` | **server (F9):** the namespace of k8s Jobs; set, the k8s pool runs definitions with `runner.image` (unset: they fail `k8s_disabled`) |
| `SY_K8S_CAPACITY` / `SY_K8S_CPU` / `SY_K8S_MEMORY` / `SY_K8S_EPHEMERAL_STORAGE` | **server (F9):** Jobs at once (4, 1–64) / each pod's requests = limits (`1`, `2Gi`, `4Gi`; the last is the work volume's size, the pod gets it + 640Mi) |
| `SY_K8S_START_TIMEOUT_SECS` / `SY_K8S_RUNNER_IMAGE` / `SY_K8S_SERVER_URL` | **server (F9):** from the Job to its pod's `hello` (300) / the init container (`ghcr.io/xmiksay/switchyard-runner:<version>`) / where pods connect (`SY_BASE_URL`; `http://<svc>.svc[.cluster.local]` as the in-cluster opt-in) |
| `SY_K8S_CLAUDE_SECRET` / `SY_K8S_IMAGE_PULL_SECRETS` / `SY_K8S_JOB_SERVICE_ACCOUNT` | **server (F9):** a Secret with the Claude login mounted into agent Jobs only / pull Secrets / the pods' ServiceAccount (`switchyard-job`) |
| `SY_K8S_API_URL` / `SY_K8S_TOKEN_FILE` / `SY_K8S_CA_FILE` | **server (F9):** the k8s API and the server's ServiceAccount credentials (in-cluster defaults) |
| `SY_RUNNER_JOB_TOKEN` | **`switchyard-runner job` (F9):** the Job's one-shot token, from its Secret (set by the Job, not by you) |
| `SY_AGENT_MAX_DURATION` / `SY_AGENT_MAX_BUDGET_USD` / `SY_AGENT_USER_DAILY_USD` | **server (F7):** ceiling over an agent's `max_duration_ms` (3600 s) / the highest `max_budget_usd` an agent may have (10) / optional spend per user and UTC day across the agents they start |
| `SY_RETENTION_DAYS` | runs, finished hook deliveries, schedule firings and ended agent sessions are kept this many days (30; `0` keeps); a delivery's body dedupe outlives it. Session agents (F8) add no variable: their runner workspaces live under `SY_RUNNER_WORKDIR/sessions/` for each agent's `workspace_ttl_ms` |
| `RUST_LOG`, `NO_COLOR` | optional |

**Releasing:** bump `version` in `Cargo.toml`, merge, then push a tag `vX.Y.Z` matching it.
`.github/workflows/release.yml` reruns the CI gate, refuses a tag that differs from `Cargo.toml`,
and pushes `ghcr.io/xmiksay/switchyard:X.Y.Z` (+ the runner image) — no `latest`. Every push to
`master` reruns the same gate in that workflow and then pushes the server image as
`master-<YYYYMMDDHHmmss>` (the commit time in UTC, so the tags sort alphabetically) and
`sha-<short>`; the test instance https://sy.sc-l.eu (Argo CD Image Updater) follows the newest
`master-…`, the production instance https://switchyard.sc-l.eu (being set up) the `X.Y.Z` release
tags (see `docs/operations.md` §1). The package is public (no pull secret).

The F13 deployment lives in the f13 `deploy` repo (Argo CD); it still runs the pre-rename image
and moves to switchyard later, by hand (see `docs/roadmap.md`). Argo CD
Image Updater picks up new `X.Y.Z` tags from there.

## How it is built

Single Rust crate — Axum, SeaORM/Postgres, Rune — with a Vue 3 SPA (the read-write admin UI)
embedded in the binary by `rust-embed`, so deployment is one file. `build.rs` builds the SPA, and
writes a placeholder first so a clean clone compiles with no Node installed.

Permissions come from the IdP's claim (`member`, `editor`, `approver`, `admin`,
`endpoint.<slug>.call|review`, `agent.<slug>.*`), matched exactly and enforced in one module
(`src/authz`). The session cookie works only on the admin API; `/mcp*` and `/api/v1/*` take a
bearer token only (service token, OAuth access token, or — with `SY_OIDC_ALLOWED_CLIENTS` — a raw
access token of the login IdP). Every secret is sealed in the database through a replaceable
`SecretBackend` (today a local AES-256-GCM keyring).
See [`docs/architecture.md`](docs/architecture.md) for the auth model and data model, and
[`docs/scripting.md`](docs/scripting.md) for what a Rune script can call.

The design document is [`plan.md`](plan.md) (a historical record — its final section notes where
the implementation deliberately diverged); the module map and the invariants are in
[`docs/architecture.md`](docs/architecture.md) and the crate-level docs in `src/lib.rs`.
