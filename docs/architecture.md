# Architecture

## Stack

| | |
|---|---|
| Language | Rust 2024, single crate, modules only |
| Web | Axum 0.8 + Tokio |
| Persistence | SeaORM 1.1 + PostgreSQL |
| Upstream HTTP | reqwest 0.12 with a custom guarded DNS resolver |
| Scripting | Rune 0.14 (exact pin), async, `Context::with_config(false)` plus this crate's stdlib and host API |
| Projection | `serde_json_path` (RFC 9535) |
| Frontend | Vue 3 + TypeScript + Vite + Tailwind 4 + Pinia, embedded via `rust-embed` |
| Errors | `anyhow` above the model boundary, `thiserror` below it |
| Logging / CLI | `tracing` / `clap` |
| Release | `Dockerfile` (Node → Rust → `debian:bookworm-slim`), pushed to GHCR by `release.yml` on a `vX.Y.Z` tag |

## The central idea

There is a **compile step** between "rows in Postgres" and "execution": `resolve::EndpointPlan`.

```
rows (or an imported YAML pack)
        │
        ▼
   resolve::build_plan ───► every statically checkable invariant is decided HERE
        │                    I1 declared-calls  I2 reachable origins
        │                    I3 template compile  I5 auth↔origin binding
        │                    I6 budget folding
        ▼
  EndpointPlan (immutable, cached, generation-guarded)
        │
        ├──► server::mcp     tools/list, tools/call, invoke
        ├──► script          Rune, api() / api_many() / api_try() / state_*()
        └──► cli             switchyard call / script run
                 │
                 ▼
            runtime::Executor ──► http:: bind → guard → auth → send → body → project
                 │
                 ▼
            runs + run_calls (definition snapshot, redacted I/O, per-call timings)
```

The executor re-checks the cheap invariants at send time as defence in depth, but it never
*computes* them. A half-valid endpoint never serves: any failure in `resolve` fails the whole plan.

## Layering rule

`sea_orm` is a dependency of exactly three modules — `entity/`, `migration/`, `store/`. Stores
return `model::` types; an `entity::Model` must never escape `store/`.

Everything above that line (`resolve`, `runtime`, `http`, `script`, `schema`, `project`, `pack`) is
pure over hand-built structs and unit-testable with no database. That is what keeps the unit suite
fast and the integration suite small, and it is worth defending against convenience.

## Modules

| Module | Responsibility |
|---|---|
| `config` | Resolved process config. `from_env` → `from_lookup` seam so parsing is testable without touching the process environment. |
| `db` | Connection, and migrations run under a Postgres advisory lock (SeaORM takes none of its own, so two replicas would race). |
| `observe` | Tracing setup and the request span. Records no headers, ever. |
| `model` | Domain types. No `sea_orm`, no clock, no I/O. |
| `schema` | Generates the MCP `inputSchema` from the typed param list, and binds caller arguments against that list — never against the generated schema. |
| `http` | The upstream client. Where I2, I3 and I4 are physically enforced. |
| `secret` | `Secret`: no `Debug`/`Display`/`Serialize`, `pub(crate)` exits only into a sensitive `HeaderValue` or an IdP token request; `Keyring` seals every stored secret (AES-256-GCM, AAD per row). |
| `authz` | Pure authorization: the permission claim parser (`Perms`), `Principal`, `check(caller, endpoint, tool, verb)`, `can_read`/`can_write`/`can_test_run`/`can_read_run`. |
| `project` | Declarative JSONPath projection. |
| `resolve` | Rows → validated `EndpointPlan`. The invariant chokepoint. |
| `runtime` | Budgets, dispatch, fan-out, partial failure, the tagged `{kind, message, status}` error object (`error_object`) every failed call is described by, the audit record. |
| `script` | Rune: sandboxed engine (instruction budget, memory limit, wall-clock watchdog), the host API (`api`/`api_many`/`api_try`, `state_*`), the bridge from the VM's blocking thread to the run's task, the date/JSON/YAML/regex/text standard library. See [`docs/scripting.md`](scripting.md) for the full script-callable reference. |
| `store` | Per-aggregate façades over the database, including `StateStore` for the script state store. |
| `entity`, `migration` | SeaORM entities and in-crate migrations. |
| `pack` | Portable YAML export/import — carries no auth providers at all (an api_call names none of its own, and a pack has no `auth_providers` map either). |
| `server` | Login (OIDC, `server::grant` refresh; dev password form), the account gate (`server::principal`), MCP data plane, OAuth 2.1 AS, the `/api/v1` bearer-only stub, the read-write admin JSON API (CRUD over every definition plus `POST /api/{api_calls,scripts}/{slug}/test`, `GET /api/endpoints/{slug}/plan`, `GET /api/endpoints/{slug}/pack`, `POST /api/packs/import`), embedded SPA. |
| `cli` | Local-process entry points, including everything an agent must never be able to do. |

## Auth model

**Identity comes from the login IdP (OIDC), permissions from its claim** (roadmap Fáze 2a,
[`identity.md`](identity.md) §2/§7, [`design.md`](design.md) §3). The account is created by the
first sign-in and matched on `(issuer, subject)`, never on email. The login asks for `openid profile
email offline_access` plus `SY_OIDC_EXTRA_SCOPES`, validates the ID token (`iss`, `aud`/`azp`, `exp`,
`nonce`; no signature check — the token comes straight from the token endpoint over TLS, OIDC Core
§3.1.3.7) and stores the claim named by `SY_OIDC_PERMS_CLAIM` as the user's **permission snapshot**
(`users.permissions`). The refresh token becomes a **session grant** (`grants`, sealed); when a
session is used after the grant's access token expired, `server::grant` refreshes it under a row
lock (exactly one `/token` call however many requests race) and re-reads the claim from the new ID
token. `invalid_grant` deletes the grant and with it the session; a refresh without an ID token
keeps the snapshot, an ID token without the claim empties it (`[]`, access ends at once), and
`SY_PERMS_TTL_HOURS` (7 days) bounds how old a snapshot may get.

**Password login is a dev/test option only** (roadmap O1): `SY_PASSWORD_LOGIN=true` shows the form
and serves `POST /login`; users come from `switchyard user add <email> --perms …`, their list is
stored locally and never expires. `serve` refuses to start with neither login configured.

**One gate, every entry point** (`server::principal::load_principal`): the user exists, is not
disabled (`users.disabled_at`, `switchyard user disable|enable`), the snapshot carries `member`
and — for an OIDC user — is younger than the TTL; a password user passes only while
`SY_PASSWORD_LOGIN` is on (off, its existing sessions and tokens get the same `401` as disabled). Session, OAuth token and service token all pass
through it on every request; the result is an `authz::Principal`.

**Authorization is one pure module, `authz`** — the claim × scope matrix is unit-tested there:

| | space object | own personal object | another user's personal object |
|---|---|---|---|
| read | every `member` | owner | `admin` only (metadata, never secrets) |
| write | `admin` only (until 2c) | owner | nobody |
| call an endpoint | `admin`, `approver`, `endpoint.<slug>.call` | owner | nobody |
| review its runs | `admin`, `endpoint.<slug>.review` | owner | `admin` |
| test-run | `approver`, `admin` | owner | nobody |

Claims match exactly (`endpoint.<slug>.call`, no wildcards; a near miss grants nothing). A refusal
on another user's object answers exactly like a missing one (`404`, MCP `-32001`); a space write by
a member is `403`. Runs are visible to their initiator, the owner of a personal run, `admin`, and —
for space runs — the holder of that endpoint's `review`.

| Kind | Resolved from | Can reach |
|---|---|---|
| `Session` | the `sy_session` cookie, via `Caller`'s `FromRequestParts` impl | `/api/*` (the SPA's admin API) only — refused on `/api/v1/*` |
| `Oauth` | an OAuth 2.1 access token (`server::auth::authenticate_bearer`) | `/mcp*`, `/api/v1/*` — with the granting user's permissions |
| `ServiceToken` | a bearer minted by `switchyard token mint` or `POST /api/tokens` | `/mcp*`, `/api/v1/*` — the owner's current permissions ∩ the token's endpoint grants |
| `Cli` | running the `switchyard` binary directly | everything; a process that can run it already has full DB and key access |

The cookie/bearer split is structural (design §2): `Caller`'s extractor never inspects
`Authorization`, and the bearer paths never read the cookie. `/api/v1/*` exists only as a
bearer-authenticated stub until Fáze 2d. Tokens and session cookies are 256-bit CSPRNG output stored
as sha256; passwords get argon2id.

The MCP control plane (bare `/mcp`) writes the caller's personal space by default; `scope: space`
works for an `admin` only (roadmap O6).

## Data model

Five definition entities, each in one scope, plus identity, grants, tokens and audit.

| Entity | Holds |
|---|---|
| `service` | Base URL, origin allowlist, rate limit, default headers, timeouts, concurrency. The thing that changes when a pack is shared. A path on the base URL (`https://host/api/v1`) is a prefix every api_call's `path_template` is appended to; a query string or fragment is rejected at write time. |
| `auth_provider` | Kind (bearer / api key / OAuth), the credential source — either the env **key name** (space only) or the value itself, sealed on the row (a personal provider) — declared scopes, and the origin it is bound to. `service_id` is `UNIQUE`: a service has at most one, and every api_call on it uses it — an api_call carries no auth reference of its own. |
| `api_call` | One operation: method, path template, typed params, projection, read/write class, idempotency, tags. |
| `script` | A Rune composition, its declared api_calls, its budgets. |
| `endpoint` | What an agent sees: a tag expression over api_calls and scripts, aliases, budgets, a read/write ceiling. |

Grouping is by **tags, many-to-many** — not a tree. A tag comes from the service, the domain and
the read/write class; an endpoint selects with an expression over them.

**Scope** (design §2): every definition — `service`, `auth_provider`, `api_call`, `script`,
`endpoint` — and every `run` and `state_entries` row carries `scope_kind` (`space` | `user`) and a
nullable `owner_id`, kept consistent by a `CHECK`. Slugs are `UNIQUE` per kind **across every
scope** — no shadowing; endpoint slugs `agents`, `runs`, `openapi` are reserved. A definition
references only definitions in its own scope (the space never calls a personal one); stores filter
every lookup through `store::in_scope`. `tags` and their membership joins have no scope — a tag is
a shared vocabulary hanging off already-scoped rows. Writes to the space are `admin`-only until 2c.

Identity: `users` (an OIDC identity *or* a dev password — `ck_users_one_login` —, the permission
snapshot, `disabled_at`), `grants` (sealed IdP refresh tokens: `session` now, `mcp`/`trigger` in
2b/Fáze 3), `sessions` (hashed cookies, bound to their grant; the hourly retention sweep deletes an expired
session together with its grant, and `session` grants left with no session after an hour), `service_tokens` +
`service_token_endpoints`, and the OAuth AS's `oauth_*` tables. The schema is a squashed baseline
(`m0001_identity`, `m0002_definitions`, `m0003_runs_state`); Fáze 2 recreates the database, and the
sub-phases may edit the baseline until the first switchyard release.

**Secrets are sealed** (identity §8, `secret::keyring`): AES-256-GCM with keys from
`SY_SECRET_KEYS` (`kid:base64,…`, the first active), stored as `{kid, nonce, ct}` JSONB with AAD
`(table, column, row id)` so a ciphertext cannot be moved to another row. Two columns hold one:
`auth_providers.credential_value` (a personal provider's own credential) and
`grants.refresh_token`. A `credential_env_key` (`SY_CRED_*` only, checked on write and at send
time) is a space-only source — a user never uses a process-wide credential (identity §3).
Everything else credential-shaped is a hash or never touches the database (the OIDC client
secret).

I4 forbids a credential reaching a model-visible surface, not persistence, and a stored value is
write-only from every surface: the store reads it back only as a `secret::Secret` (no `Display`,
`Serialize` or `Deref`; its only exits are a sensitive outgoing header and its own column), the
`/api/auth_providers` reads return just `has_stored_credential`, no control-plane MCP tool can
read, create or modify an auth provider or any credential (`endpoint.list`/`endpoint.get` expose
only the slugs of the providers an endpoint is scoped to, and an `endpoint.plan` error can name a
provider slug and its `bound_origin` — never a credential), a pack carries no auth providers at
all, and a run's definition snapshot holds none either. `script_api_calls` is I1's declarative half.

List-valued columns (`origin_allowlist`, `scopes`, `redirect_uris`) are **`JSONB`, not `TEXT[]`**.
SeaORM's Postgres array support sits behind a feature flag, and the schema is already JSONB-heavy
(`query_fixed`, `body_template`, `projection`, `pagination`, `errors`, `definition_snapshot`), so
one representation for every structured column is the simpler thing to hold in your head. These
lists are always read whole and never queried by element, so the GIN-indexability of a real array
buys nothing here. Switching later needs a migration — the two are wire-incompatible.

`runs` stores a full `definition_snapshot` of what actually executed plus a `definition_digest`.
Because definitions are mutable (see below), that snapshot is the *only* answer to "what did this
tool look like when it ran", so it carries the api_call/script, its params, its projection, the
service minus credentials, and the folded budgets. Each entry in a run's `errors` array carries a stable `kind` (`http_status`, `budget_exceeded`,
and the rest) beside its human-readable message — the same tag a script sees on a failed
`api_many` item, built by one shared function so the two cannot describe the same failure
differently. Without it the log could only be filtered by matching prose.

`run_calls.seq` is the **input** index of a
fan-out, never the completion index — the ordering guarantee that survived I7's retirement.

**`state_entries`** (migration `m0003_runs_state`) is the script state store (design §5, *Stav*): one row
per `(scope, namespace, key)` (`UNIQUE NULLS NOT DISTINCT`, the space being `owner_id IS NULL`) with a `mode` (`value` — JSONB, readable; `hash` — an argon2id PHC
string, write and compare only), a `version` taken from the global `state_entry_version` sequence on every
write, so it never repeats for an address even after a delete or purge (compare-and-swap via
`state_cas`), and an optional `expires_at`. State is partitioned by the scope of the endpoint plan
a script runs on. Every write (`delete` included) holds a per-scope
`pg_advisory_xact_lock`, which makes the `SY_STATE_MAX_KEYS` limit exact and "create only if
absent" (`expected_version = 0`) race-free. Expired rows are invisible to reads and purged by the
retention sweep (`server::retention`). Limits: `SY_STATE_MAX_VALUE_BYTES` (64 KiB),
`SY_STATE_MAX_KEYS` (10 000 per scope), `SY_STATE_MAX_COMPARES` (10 argon2id operations per run: `state_compare` and hash-mode writes); every `state_*` call
also counts against the run's `max_calls`. State is data, not a definition — not versioned, not in
a pack, and not yet visible in the UI (that waits for Fáze 2's roles).

## Replaceable layers and contracts

Each layer below sits behind one interface so its implementation can be swapped without touching
the rest (design §11). The right-hand column is what the code has today; later roadmap phases fill
in the rest behind the same interface, never by widening it.

| Layer | Interface | Today | Replaceable by |
|---|---|---|---|
| execution | `Executor` | `runtime::Executor`, in-process on the server | runner daemon → k8s Job |
| agent | `AgentRuntime` | — (not built yet) | Claude Code first, other CLIs later |
| scripts | host API (`api`, `endpoint`, `agent*`, `state_*`, `event`) | Rune behind `script::bindings` (`api` / `api_many` / `api_try`, `state_*`); the golden probe pins the surface | any other engine |
| authorization | authorization kind | `auth_providers` per service (`http::auth`) | new flows and IdPs |
| inputs | hook, cron, MCP, HTTP API, message channels | MCP (`server::mcp`) and the session-only admin API (`server::api`) | more channels and plugins |

**Contracts that change only deliberately** — each change is a conscious, documented decision,
never a side effect of an implementation swap:

- the core data model (objects, versions, pins, `authz`);
- the claim format in the IdP;
- the HTTP API under `/api/v1`;
- MCP tool names and the script host API.

## Invariants

The invariants I1–I6 and the exact function enforcing each are in the crate-level doc comment in
`src/lib.rs` (I7 is retired, see below). Read it before touching `http/`, `resolve/`, `runtime/`
or `script/`.

**I3's containment boundary is the service's base path, not just its origin.** `http::bind`
prepends `base_url`'s path to the rendered `path_template` (exactly one `/` at the join; a bare or
`/` base path changes nothing), builds the URL as a string, re-parses it, and requires the parsed
path to equal the intended one and to start with the base path. `Url::parse` normalises a
dot-segment — including the percent-encoded `%2e%2e` a template literal may legally contain — so
any attempt to climb out of `/api/v1` shows up as a mismatch and fails the call. A `base_url` with a
query or fragment is refused by `pack::validate` at write time and by `bind` at call time, rather
than silently dropped. (The api2mcp data migration that rewrote older rows went with the
squashed baseline: switchyard starts from an empty database. Packs exported by api2mcp whose
templates spell out the base path get the prefix twice; fix them before importing.)

**I7 is retired** (roadmap Fáze 1). Rune objects have no stable iteration order, and a script may
read the clock and the state store, so a script's output is no longer promised to be reproducible.
What stays unconditional is mechanical: input-order fan-out assembly, whole-batch call reservation,
index-order byte commit — what `run_calls.seq` records — and the `BTreeMap`/`BTreeSet` convention
that keeps schemas, packs and digests byte-stable. Time still enters through two separate doors:
`execution_start()`, frozen for the run and recorded on it, and `now()`, the live wall clock; a
script built only on the former (and no state) replays from its run record.

`plan.md`'s **I8 — versioned, immutable definitions — is deliberately not implemented.** Definitions
are mutable and last-write-wins. This trades the ability to pin a tool version for a much smaller
write path, and pushes the entire audit burden onto the run log.

## Deliberate non-obvious choices

- **`POST /mcp/{endpoint}`**, with bare `/mcp` resolving to the configured default. `endpoint` is a
  first-class entity; a single fixed path would give it no transport.
- **Login and OAuth consent are server-rendered**, not SPA views, so the auth flow does not depend
  on `web/dist` holding a real bundle — which it does not on a fresh clone or in CI.
- **Plans are cached, registries are not.** A client calls `tools/list` on every session start;
  rebuilding a plan each time means re-querying, re-compiling every template and re-generating
  every schema. The cache is keyed on a `meta.definitions_generation` counter.
- **Redirects are followed manually** with `redirect::Policy::none()`, so every hop re-enters the
  same origin check and auth application as hop zero. Because auth is origin-bound, a cross-origin
  redirect cannot carry the first origin's credential.
- **The SSRF hook is a custom `reqwest::dns::Resolve`**, not `ClientBuilder::resolve()` — those
  overrides are applied *on top of* a custom resolver and would bypass the guard. A pre-flight
  literal-IP check is required alongside it, because hyper skips the resolver entirely for IP
  literals. `.no_proxy()` is mandatory: with a proxy configured, the proxy does the resolution.
- **Tokens are stored as sha256 hashes**, not argon2 — a token is 244 bits of randomness, so a fast
  hash is safe and a KDF on every MCP call is not. Passwords are argon2id.
- **Self-service tokens** (`POST/GET /api/tokens`, `DELETE /api/tokens/{id}`) let a signed-in user
  mint their own MCP bearer token — the same lifecycle `switchyard token mint/list/revoke` has always
  had on the CLI, now reachable from the SPA. A token's `endpoints` grant list (`service_token_
  endpoints`) works like a GitHub PAT: empty means every endpoint, non-empty means exactly those.
  The restriction is enforced where an endpoint slug is resolved per MCP request
  (`server::mcp::resolve_plan`), and a slug outside the grant gets the exact `-32001` response a
  nonexistent endpoint would — never a distinct "forbidden", which would leak which endpoints
  exist. `/api/tokens` is session-only like every other route in `server::api`; a service token
  can never mint, list or revoke a token, since a token that could issue tokens would make
  revocation meaningless.
