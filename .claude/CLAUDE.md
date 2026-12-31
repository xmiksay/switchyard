# switchyard — project brief

**MCP Tool Factory.** Turns curated HTTP API calls into MCP tools. A human defines a service and its
api_calls, binds the service to an authorization as an **instance**, and writes scripts; an
endpoint lists the instances (every method a tool) and scripts it exposes; an agent connects over
MCP and sees only those tools.

The value is **persistence, determinism, narrowing and auditability** — not reach. An agent with a
generic HTTP tool can already call any API; what it cannot do is call a *specific* one the same way
every time, with a bounded blast radius and a record of what happened.

See [`../plan.md`](../plan.md) for the design document and [`../docs/architecture.md`](../docs/architecture.md)
for the module-level map.

**Direction:** this is **switchyard** (renamed from its predecessor in roadmap Phase 0), growing
towards webhooks, runners for commands and Claude Code agents, and IdP permissions. Roadmap Fáze 1
(Rune scripts and the script state store), Fáze 2a (identity, permissions, scopes, encrypted
secrets), Fáze 2b (external apps, authorizations, instances, delegation, `secrets rotate`),
Fáze 2c (versions, drafts, change sets and approval), Fáze 2d (runs as a lifecycle, nested
endpoints, `endpoint()`, the `/api/v1` HTTP API with OpenAPI, space system tokens), Fáze 3
(hooks, schedules, `event()`), Fáze 4 (commands), Fáze 5 (plugins), Fáze 6 (runners), Fáze 7 (agents, skills, setup, `$SY_RESULT`), Fáze H (hardening: space-only
triggers and external apps, save and approve, leader lock, `/healthz` + `/metrics`, one test
binary), Fáze 8 (agent sessions and the chat UI), Fáze 9 (the k8s Job runner), Fáze 10 (the
`agent` replacement: forge plugins 1.1.0, example forge packs), Fáze 11 (whole-code review) and
Fáze 12 (the MCP control plane for commands, agents and skills; sealed scope variables replace
`env_from`) have landed.
Target design: [`../docs/design.md`](../docs/design.md) (+ [`../docs/runners.md`](../docs/runners.md)), [`../docs/identity.md`](../docs/identity.md)
(+ [`../docs/approvals.md`](../docs/approvals.md)), [`../docs/agents.md`](../docs/agents.md) and
[`../docs/plugins.md`](../docs/plugins.md); operations (deployment, backup, key escrow, restore drill):
[`../docs/operations.md`](../docs/operations.md); phases and
decisions: [`../docs/roadmap.md`](../docs/roadmap.md) (finished phases:
[`../docs/roadmap_done.md`](../docs/roadmap_done.md), 0–2 in [`roadmap_done_0-2.md`](../docs/roadmap_done_0-2.md)). The layers and contracts that must stay
replaceable are in [`architecture.md`](../docs/architecture.md#replaceable-layers-and-contracts).
Until a phase lands, this brief and `architecture.md` describe the current code, not the target.

## Build & run

Everything goes through `make` — see `make help`. Never retype the underlying cargo/npm commands.

```
make check        # fast typecheck, no SPA build
make verify       # THE pre-"done" gate: lint + all tests
make run          # server on :8080
make runner       # a runner daemon against it (SY_RUNNER_TOKEN_FILE; `switchyard runner add` first)
make dev          # vite on :5173 proxying /api, /mcp, /oauth, /login to :8080
make db-create    # create the role and database (idempotent)
make migrate      # apply migrations
make seed         # propose examples/demo.pack.yaml as space drafts (approve in the UI: Changes)
make dev-user     # local password admin for SY_PASSWORD_LOGIN=true (dev only)
make image        # container image switchyard:dev (same Dockerfile the release workflow pushes); make image-runner: the static runner (F9); make test-kind: manual k8s test
```

Key rotation: `switchyard secrets status` / `switchyard secrets rotate [--dry-run]` (CLI only; put
the new key first in `SY_SECRET_KEYS`, rotate, check status, drop the old key).

`DATABASE_URL` and `SY_SECRET_KEYS` are required; copy `.env.example` to `.env`. The database is a **Postgres you run
locally** — there is no container for it. `make db-create` sets up the role and database
idempotently; `make db-reset` drops and recreates it.

## Auth, permissions & scopes

**Login is OIDC; permissions are the IdP's claim** (`server::login_oidc`, `server::oidc`). The
account is created by the first sign-in, matched on `(issuer, subject)`, never email. The ID token
(validated `iss`/`aud`/`azp`/`exp`/`nonce`, unsigned-check per OIDC Core §3.1.3.7) carries the claim
named by `SY_OIDC_PERMS_CLAIM`, stored as the **permission snapshot** `users.permissions`. The
refresh token is a sealed **session grant** (`grants`), refreshed lazily on session use after its
access token expired (`server::grant`, row-locked so racing requests make one `/token` call);
`invalid_grant` ends the session, a refresh without an ID token keeps the snapshot, an ID token
without the claim empties it (`[]`, access ends at once), and `SY_PERMS_TTL_HOURS` bounds its age.
**A raw login-IdP access token on `/mcp`** (a JWT, only with `SY_OIDC_ALLOWED_CLIENTS`) is
validated against the JWKS (`credential::jwks`; `iss`, `aud` ∈ `SY_OIDC_AUDIENCES`, `azp`/`appid`,
optional `tid`, access token only), must belong to an existing account, takes its permissions from
its own claim per request (`principal::gate_idp`) and never reaches the control plane.
**Password login is dev/test only** — `SY_PASSWORD_LOGIN=true`, users from `switchyard user add <email> --perms member,admin`, local list, no TTL.

**One gate for every entry point:** `server::principal::load_principal` — exists, not
`disabled_at`, `member` in the snapshot, TTL, and no password account unless `SY_PASSWORD_LOGIN`
is on (off, it is inert: same 401 as disabled) — for sessions, OAuth tokens and service tokens
alike, on every request. `switchyard user disable` deletes sessions, grants and OAuth tokens and
blocks service tokens; `enable` reverses the block.

**Authorization lives in `src/authz` and nowhere else** — pure, unit-tested as a claim × scope
matrix. Claims (`member`, `editor`, `approver`, `admin`, `endpoint.<slug>.call|review`,
`agent.<slug>.call|read|write` (`write`: sending into a session, F8), and F3's `hook.<slug>.review`, `schedule.<slug>.review`)
match **exactly**. Space objects: every `member` reads (drafts
too), `editor` and `admin` write — as drafts only — while external apps, authorizations and
credentials stay `admin`'s; `approver`/`admin` decide change sets; calling a space endpoint takes
`admin`, `approver` or `endpoint.<slug>.call`. Personal objects: the owner only; claims never apply; an `admin` may *read*
another user's metadata and runs, nothing else. A refusal on someone else's object looks exactly
like a missing one (`404` / MCP `-32001`). `server::api::access` applies it to every API route and
the MCP control plane (which writes personal by default, `scope: space` for editor/admin — a
draft). **The control plane** (Fáze 12; bare `/mcp`, `control_plane: true` tokens only) is a thin
adapter over `server::api::*`'s caller functions — rights identical to `/api`; details in
[`architecture.md`](../docs/architecture.md#auth-model).

**Delegation runs on the caller's own token** (`credential::Delegation` on `Caller`): the
session's grant (UI test runs), the **MCP grant** an OAuth token was issued on, or the raw IdP
token presented. Approving an MCP client as an OIDC user runs a separate OIDC round
(`server::mcp_grant`: `prompt=none`, then interactive; one callback URI) storing an `mcp` grant of
that client; its tokens refresh it lazily and die with it (`/api/grants` revokes). A service token
and the CLI have no user assertion: a delegated instance fails `no_user_assertion`, never falls
back to an app identity. An OAuth token issued for `{base}/mcp/{slug}` reaches only that endpoint
(RFC 8707).

**The session cookie works only on `/api/*` (the SPA's admin API).** `Caller`'s extractor reads
only the cookie and refuses `/api/v1/*`; `/mcp*` and `/api/v1/*` authenticate bearer only
(`server::auth::authenticate_bearer`) and never read the cookie. A service token carries its
owner's current permissions ∩ its endpoint grants (`EndpointGrants`, empty = nothing). A **space
system token** (`service_tokens.owner_id NULL`, 2d) has no person: `authz::Subject::SpaceToken`,
exactly its space endpoints, mandatory expiry, never the control plane or a delegation, reads only
the runs it started; an `admin` mints it (`POST /api/tokens {scope: "space"}`, `token mint
--space`) and revokes it at once — it is not versioned.

**Every definition has a scope** — the shared space or one user's personal space (`model::Scope`;
`scope_kind` + nullable `owner_id` on `services`, `external_apps`, `authorizations`, `instances`,
`api_calls`, `scripts`, `endpoints`, `runs`, `state_entries`). Hooks and schedules are
**space-only** (Fáze H): no scope columns. **Slugs are unique per kind across
every scope**; endpoint slugs `agents`, `runs`, `openapi` and the external-app slug `login` are
reserved. **`authz::scope_rules` decides cross-scope references**, enforced by the stores on write
and again by `resolve`: the space never uses anything personal; a personal instance uses only its
owner's authorization (a space service is fine); an authorization uses an external app of its own
scope; endpoint items and script instance manifests stay in their own scope, but a nested endpoint
or a script's `endpoints` entry may go personal → space (`Reference::Endpoint`), never space →
personal. A reference into another user's space answers "not found". Create defaults to `personal` (`scope` in the body; `?scope=` on
lists).

**Instance = service + authorization** (identity §1, §3). An api_call is a *method* of every
instance over its service; the instance, not the api_call, decides the credential. Authorization
kinds: `delegated` (`obo` / `token_exchange` over the built-in `login` app — `SY_OIDC_*`, no secret
in the DB; a user may own one, O2), `app` (`client_credentials` of an external app, minted through
the SSRF-guarded client; external apps and `app` authorizations are **space-only**, Fáze H — DB
`CHECK`s, API `403`), `token` (a sealed value with expiry and revoke). `none` is an instance
with `authorization_id NULL`; `oauth` and `runner_login` are reserved (O4). `resolve::instance_bind`
enforces I5 (the instance's `bound_origin` must be the service's origin). An admin deleting a
space service detaches users' personal instances over it (`service_id` `ON DELETE SET NULL`):
they turn **broken** (`Instance::service_slug == None`, API `broken: true`), plan with no methods
(`EndpointPlan::broken_instances`), a script's call fails `service_deleted`, and their owner
repairs (`PUT` with a service) or deletes them; `validate_write` strips references to them. `runtime::credentials`
turns the authorization into a ready header once per call, before `http::send` (a redirect hop only
re-checks the origin); minted tokens live in the in-memory `credential::TokenCache` (single-flight,
until `exp − 60 s`, purged on logout/revoke/`invalid_grant`).

**Endpoints are explicit item lists** (`endpoint_items`: whole instances, scripts and nested
endpoints; tag expressions are gone, tags are labels). A method above the write ceiling is not a
tool, and a script under that endpoint cannot call it either. **Access is declared** (#52,
[`approvals.md`](../docs/approvals.md#deklarovaný-přístup-52)): api_calls, scripts and commands
carry `access: read|write` (scripts/commands m0018, default `write`; in a version's content and a
pack only when `read`, so old hashes hold), an agent is always `write`. One ceiling rule: a script
or command declared above the endpoint's ceiling is refused (`ResolveError::AboveCeiling`, pack
validation on save/approval), a nested endpoint's tool declared above it is dropped (like a method);
a `read` script naming an agent or a `write` command is refused (`resolve::access`); a run of a `read`
script dispatches no write (`api()`/`command()`/`endpoint()` of a write, any `agent()`/
`agent_send()` → `not_declared`; `EndpointPlan::script_reads_only`, `target_access`), `state_*`
is no write, and a trigger's package plan has no ceiling. `tools/list` carries
`annotations.readOnlyHint` from `EndpointPlan::target_access`. Save and approval refuse only the
problems a change **introduces** (`versioning::check` diffs `versioning::problems` before/after,
`validate_write` diffs the pack messages), so what m0018 broke (a `read` endpoint listing a script
now `write`) is fixed one endpoint at a time; startup logs it (`warn_space_problems`). Two items offering a tool of the
same name collide unless one is aliased (`AliasTarget::Method{instance, method}`, `Script`,
`EndpointTool{endpoint, tool}`). Deleting an instance or script an endpoint lists is refused
(`RESTRICT`), naming the endpoint; deleting an endpoint still nested or called in the space too
(`NO ACTION`), while personal referrers of a space endpoint are detached first.

**Nested endpoints and `endpoint()` (roadmap 2d, [`approvals.md`](../docs/approvals.md#rozhodnutí-2d)).**
`resolve::build_plan` plans nested endpoints and the endpoints scripts call recursively
(`EndpointPlan::nested`, `script_endpoints`; a cycle fails). O2: whoever may call A calls the tools
of space B nested in approved space A (definer rights); a personal endpoint nesting a space one is
gated on its owner's `call` (`PlannedTool::gate`) — `EndpointPlan::visible_tools(who)` is the one
filter for `tools/list`, `tools/call`, `/api/v1` and OpenAPI. A nested tool runs as a parent run
(`target_kind = endpoint`) plus a child run on B (`channel = nested`); O1: an approved space script's
`endpoint()` follows its manifest, a personal script needs its owner's `call`, a draft B1. O3:
`review` on any ancestor's endpoint reads a child run (`runs.review_lineage`).

**Runs (2d).** A run is written when it starts (`status` lifecycle + `outcome`, `parent_run_id`,
`channel`, `deadline_at`) and always ends terminal. The server runs each in a task of
`runtime::RunRegistry` (`AppState::runs`, `AppState::executor()`): watchdog
`SY_RUN_MAX_DURATION`, cancel (`POST /api/runs/{id}/cancel`, `/api/v1/runs/{id}/cancel`: the
initiator or `admin`; a token restricted to some endpoints reads and cancels only runs
through them, or under a run through them — `admin`'s too), SSE events; `server::runs_supervisor` interrupts leftovers at start and
cancels runs with a DB cancel request, a disabled initiator or a revoked space token every 5 s. MCP `tools/call`, the
HTTP API, test runs (`channel = test`) and `switchyard script run` all go through
`Executor::start` + `drive` (`Executor::run` inline). Test runs: missing `args` = `{}`, raw bodies
only with `include_raw` (the UI asks), `status_code`/`response_bytes` always. **Run inputs** (#51, m0019): a command's or agent's
job is recorded in `runs.inputs` as it goes to the runner (`runtime::run_inputs`: rendered
script/prompt, env with every masked variable `***` and script state as `<state>`, setup, files,
an agent's reach as its run token sees it; values the reader knows — `SY_RUN_ID`, `SY_COMMAND`,
`SY_AGENT`, the params' variables — recorded as they are, never probed; other free text is masked
in place; each text field cut at 64 KiB; `marks` names every replaced value by JSON pointer), each setup
step's end added from the runner's `setup` frame (`RunStore::record_setup_step`, a checkout's
`commit` — `git rev-parse HEAD` under git's reftable backend), the step still running when the
lease ended early (cancel, watchdog, lost runner) marked `interrupted` by the server
(`exec::setup_writer`); `GET /api/runs/{id}` returns it as `inputs` (same rights as the run;
`RunStore::get_with_inputs` — plain `RunStore::get` leaves the column out). **Masking has one
rule** (#72, `command::output::is_maskable`, every masker on runner and server): a value is
masked only with at least 8 bytes and no number (`443`, `3.14`); a shorter value or a number is
masked nowhere — output, the agent's transcript (masked as text, line by line),
`structured_output`, run inputs — and saving such a scope variable answers `warnings`.

**Triggers (Fáze 3, [`approvals.md`](../docs/approvals.md#rozhodnutí-3)).** `hooks` and
`schedules` are **not versioned** and **space-only** (`admin`'s, changed at once; Fáze H dropped
personal triggers and the trigger grant) and target an approved space **script** directly: `resolve::build_script_plan` plans it as a package
(`PlanKind::Script` — its manifest and budgets, no write ceiling), runs record `endpoint_slug`
NULL, `caller_kind = hook|schedule`, `caller_id` = the trigger, `trigger_event_id`. All of
`server::triggers::fire` is the one start: a trigger acts as `Subject::SpaceTrigger` (no
rights, no delegation). The static check
(`trigger::check`: a hook's script takes `{}`, a schedule's its `args`, nothing reachable is
`delegated`) refuses save/enable (`422`); `versioning::approve` re-checks every
trigger in its transaction and **stores `problems` instead of refusing** — every fire while
broken is `refused`, no run. `POST /hooks/{slug}` (`server::triggers::intake`) reads no cookie or
bearer: verify over the raw body (`trigger::verify`, `401`), `413`/`415`, dedupe on `(hook, delivery_id)`
and, without a signed timestamp, `(hook, sha256(body))` (O5; kept past retention in `hook_seen_bodies`, cleared by a new secret) → `200 duplicate` (before backpressure), `max_pending` → `503`, else stored then `202`. The dispatcher works the
delivery queue in Postgres (`claim_next`, `FOR UPDATE SKIP LOCKED`, `max_concurrent`) and retries
only before the run's first `write` dispatch anywhere in its tree (`runs.first_write_at`,
`RunLink::mark_write`, fail-closed: an unstored mark refuses the write; `state_*` does not count). The scheduler ticks over `next_run_at`: each due
time recorded once (`started`/`skipped` on overlap/`missed` after an outage, no catch-up). Runs
and deliveries of a space trigger are read by `admin` and the trigger's `review` claim; replay
(`/api/hooks/{slug}/replay`) runs the script's draft for its author, a stored delivery only for
its readers.

**Agents and skills (Fáze 7, [Rozhodnutí 7](../docs/roadmap.md#rozhodnutí-7), [`scripting_agents.md`](../docs/scripting_agents.md)).** Versioned packages (`agent::spec`, the whole definition in the `spec` jsonb, m0009). An agent plans as a package (`resolve::agent`, `PlanKind::Agent`, `ToolTarget::Agent`; endpoints as `nested`, refused if anything reachable is delegated — on save, approval and start); `runtime::agent` checks args/limits (`max_concurrent`, `daily_budget_usd`, `SY_AGENT_USER_DAILY_USD`) before any write, mints a run token (`sy_run_…`, sha256 in `runs.run_token_hash`, valid only while `dispatched`/`running`, only `/mcp/{its endpoints}`) and hands a `JobMain::Agent` to a runner, where `agent::runtime::ClaudeCode` writes `.claude/` + `.mcp.json` and observes stream-json; the value is `structured_output` checked against `output_schema`, cost in `runs.cost_usd`. switchyard never holds a Claude credential (the runner operator logs the CLI in, Q2). Skills on an endpoint are MCP prompts. `agent()` starts a detached run (`RunRegistry::launch_detached`) that is a task root of its own — cancelled, swept and streamed by its own id (`RunStore::root_of`) —, `agent_status()` reads it; agent runs are read only with `agent.<slug>.read`/admin/owner (Fáze 12: a oneshot agent's root test run also by its tester, since `agent.test` may answer `pending`). Commands gained `setup` (checkout with an instance token only in git's env, I5 on the URL), a mandatory `output_schema` (`$SY_RESULT` strict JSON = the value for every caller; exit/stdout only in `runs.exec`) and `state` (`SY_STATE_*` in, `$SY_STATE` out, applied atomically with CAS). Agent tests share `tests/it/agent_support` (fake `tests/fixtures/fake_claude/claude`, scenario from the prompt; `agent_support::session` drives the session agent `chatty`) and `tests/it/exec_support` (dumb-HTTP git).

**Sessions (Fáze 8, [Rozhodnutí 8](../docs/roadmap_done.md#rozhodnutí-8)).** A `mode: session` agent (required `idle_timeout_ms`, `workspace_ttl_ms` default 24 h, no `output_schema`: its value is `{last_text, turns, ended_by, cost_usd}`) runs the CLI with `--input-format stream-json`; a **session** (`agent_sessions`, `agent_messages`, m0010; id = its first run's) spans its runs (`runs.session_id`). `waiting_input` is the session's `phase`, never a `runs.status` (the run stays `running`). `runtime::agent_session` opens or resumes the session in `agent_tool` and converses beside the job: each `turn` frame is recorded once the turn's chat lines are stored (`command_output::consume` flush request — a Stop drops the run's body and any unstored batch) (cost on the session, the run and the message that opened it — the author's daily load), queued messages go in one at a time after a turn (stream `input` = the server's `ChatItem::User`, then an `input` frame to the lease's runner only). `runtime::agent_session_send::send` is the one way a message gets in (UI, `/api/v1/agents/{agent}/sessions/{id}/messages`, Rune `agent_send`): a live session queues (max 10, `429 session_busy`) and nudges the run (`RunRegistry::nudge`); an ended one **continues** — new run, new resolve, digest check (`409 session_definition_changed`), the author's limits, `--resume` on the runner that holds `{workdir}/sessions/{id}` (`Placement::runner`), no setup. The run's end settles the session (`AgentSessionStore::settle`, also swept by the runs supervisor): `ended_by` (`idle`, `exited`, `stop`, `crash`, `budget`, `timeout`, `interrupted`, `session_gone`, …) and `resumable_until`; a message the idle timeout caught (stdin already closed) is queued again and the server **auto-continues** the session for its author when they may still write (`runtime::agent_session_resume`, `AgentSessionStore::claim_queued` — the same row lock as `post`; any other end or refusal leaves it queued). Rights: `authz::can_write_agent_session` (`agent.<slug>.write`/admin/owner) to send and Stop, `authz::can_read_agent_session` to read it (`agent.<slug>.read`, or `write`: the session and its own runs' transcript, not the agent's list or other runs; never a token restricted to some endpoints); a draft's session takes messages only from its starter; `agent_send` only from the script that started it. The runner maps stream-json to `agent::chat::ChatItem` (stream `chat`, every run); the SPA's chat reads `/api/runs/{id}/output?stream=chat,input` (`web/src/lib/chat.ts` folds subagents by `parent_tool_use_id`). Runner protocol is v5 (v3: `input`, `turn`; v4, #51: `setup`; v5, #65: `memory`, `memory_ack`).

**Agent memory (#65, [`agents.md`](../docs/agents.md#paměť)).** One memory per agent, on the
server: Markdown files `<slug>.md` whose line 1 `# …` is the brief (`agent::memory`: format,
`merge`, the server-rendered `MEMORY.md` index in one fence and the format instruction), limits in
`AgentSpec.memory` (default 10 files / 128 KiB, `max_files: 0` = off; absent = not serialized, old
hashes hold). Keyed by (agent slug, layer) with no FK — `tg_agents_forget_memory` (m0031) forgets
an agent's live memory with it. A run gets its memory as of its start in `AgentJob.memory` and
syncs changes up only (`memory` frame → `runtime::agent_memory::MemoryServer`, one ack each, in
order; ack `content` when what was stored differs: a merge, masking). On the runner
`ClaudeCode::prepare` refills `.claude/memory/` and writes a `<!-- switchyard:memory -->` block
into `.claude/CLAUDE.md` (the instruction, the index **inlined in a fence**, no `@` import; other
text kept) and always turns the CLI's auto-memory off (`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` +
`--settings {"autoMemoryEnabled":false}`); `exec::local_memory` watches the directory (inotify via
nix as a wake-up, 1 s polling without, an `O_NOFOLLOW` scan diffed by the pure
`agent::memory::sync::Tracker`), writes acked text back, reports refusals in `.refused` + a stderr
line and sweeps once more before `finish` (`memory` frames never dropped). `MemoryStore::apply` is one
locked transaction: a run's stale write **merges** (H1 last write wins, both bodies between
`<<<<<<< stored` … `>>>>>>> run <id>` markers, flagged `conflict`), a stale delete keeps the file
(in a draft layer over a live file it reads through: the incoming side alone / a tombstone, never
live text in the layer's row),
a run never conflicts with itself (same-run fast-forward — never over a file flagged `conflict`,
where only a put at the current version is clean and the runner moves its base only once a merge
is written back), a merge is exempt from `max_bytes` up to twice it and within the 1 MiB file cap
(past either only the incoming side is kept, flagged, the other in the change's `before`; so a
snapshot stays within `MAX_STORED_BYTES`, which `runner::protocol::MEMORY_FRAME_BYTES` sizes the
frame by), a version-0 base is no file (a delete of nothing acks version 0), a person's save clears the
flag even unchanged (a stale delete's flag has no markers), a write for a deleted agent is refused
`gone`, a person's stale write is
`409 memory_conflict`; content masked by the one masking rule. Every change is logged unread until
someone with `agent.<slug>.write`/admin acknowledges it (once, who and when stored; a person's own
change is stored read by them — a deliberate decision: the writer has seen it; other write holders
still see it in the log). Draft runs use a draft layer like state (`plan.draft.layer`), gone
with every decision, takeover and author deletion (`state_layers::drop_layers`); its changes are
never unread. `?layer=` takes only the agent's own pending version or one whose draft runs wrote
into its memory (`MemoryStore::holds_layer`, else the same `404` as a missing slug's), and shows
the live files under it — and a change's `before` read through to one (`before_live`) — only to
who may read the live memory. A run's consecutive unacknowledged rewrites of one file fold into
one change row (first `before`, last `after`); the tombstone sweep takes the agent's write lock
and a write whose row vanished fails `internal`. The runner retries an `internal` refusal (new `seq`, 3×). Rights
`authz::can_read_agent_memory` (space: admin, `agent.<slug>.read|write`; personal: owner only —
not even admin) / `can_write_agent_memory` (`write`, `403` for a reader). API
`/api/agents/{slug}/memory…` + `/api/memory/unread`, MCP `agent.memory.list|get` (read-only),
Errors `StateKind::AgentMemory` (`memory_conflict`, counted on `agent`).

**Commands and runners (Fáze 4, 6; [`runners.md`](../docs/runners.md),
[`scripting_commands.md`](../docs/scripting_commands.md), [Rozhodnutí 6](../docs/approvals.md#rozhodnutí-6)).**
A `command` is shell lines a **runner** runs as one `/bin/sh -e` script; params reach it **only
as env variables** (never text), plus `env`, the scope variables it names in `vars` (Fáze 12), a
mandatory `runner: {labels}` (in the hash) and limits. Space commands are versioned, personal
ones run only on their owner's runners. **The server spawns no process** (`AppState::commands` =
`exec::RunnerExecutor`; `LocalExecutor` + `__exec` live in the daemon). A command declares
`access` (#52, default `write`); its run marks the first write before the job leaves whatever it
declares.
`command::render` → `Rendered {argv, params_env}` (preview, test, run); runner and server both
mask. Runs: `queued → dispatched → running`, `expired` (no runner within `queue_ttl`),
`interrupted` (runner gone); live output in `run_events` / `RunEvent::Output`. Drafts: only an
approver/admin author runs one (O6). `runners` (m0008) are not versioned (space: `admin`;
personal: owner, `SY_PERSONAL_RUNNERS`), token `sy_runner_…` shown once, sha256, sliding TTL
renewed over the WS (pending until `token_ack`). `GET /runner/connect` (`server::runners`): header
token checked before the upgrade (`trusted`), `hello` with the current protocol (v5, #65: `memory`, `memory_ack`; anything older gets `protocol_unsupported` — runners upgrade with the server), one connection per runner, every
lease frame authorized by `runner::hub::Hub` against (runner, lease). The 5 s sweep
(`server::runners::supervisor`) ends expired leases and untrusted runners; a restart interrupts
runner runs (O2). The daemon is `switchyard-runner daemon` (`runner::daemon`, second `[[bin]]`,
handles `__exec` first, no DB); no `RUN_AS` (O4). An `Executor` without `with_commands` (the CLI)
refuses every command (`exec::NoCommands`).

**Scope variables** (Fáze 12, [Rozhodnutí 12](../docs/roadmap_done.md#rozhodnutí-12); `scope_vars`,
m0016/m0017) replace `env_from`: sealed, write-only, unversioned `NAME = value` per scope, named
in a definition's `vars`, loaded by `runtime::setup::render` (also on a session continuation;
`missing_var` before any write) and masked — [`architecture.md`](../docs/architecture.md) `scope_var`.

**k8s Jobs (Fáze 9, [Rozhodnutí 9](../docs/roadmap_done.md#rozhodnutí-9), [`runners.md`](../docs/runners.md#k8s-job-fáze-9)).** A space command or agent with `runner.image` (in the hash, `skip_serializing_if` so old hashes hold; no labels beside it; personal → `400`; no allowlist — the approval is the consent) runs **only** in a k8s Job of that image, and a definition without one only on daemons (`placement::eligible`). One global pool from the env (`SY_K8S_NAMESPACE` turns it on, `k8s::K8sConfig`; off → `k8s_disabled` at once): `k8s::pool::attach` keeps its system `runners` row (`kind = k8s`, m0011, no token, `ensure_k8s_pool`, name `k8s` reserved) in the hub as a runner of `SY_K8S_CAPACITY`; the hub's frames for it go to the pool's loop, and `k8s::lease` makes each lease a Job (`k8s::spec`: PSA restricted, init container `switchyard-runner install`, then `switchyard-runner job`) plus a Secret owned by it holding a one-shot `sy_job_` token (`k8s::tokens`, sha256 in memory, spent by the pod's `hello` on `/runner/connect`, session held to its lease — `server::runners::session::frames`, `Peer::only`). Start failures end `spawn_failed` `k8s_start_failed: <reason>` / `k8s_start_timeout`; a pod's session ending without `finish` is `runner_lost` at once; the Job is deleted however a run ends, and `k8s::reconcile` deletes the pool's Jobs no lease holds (attach + every 60 s). A session agent on k8s never continues (`resumable_until` NULL). The API is `k8s::api::K8sApi` (`RestK8s` over `reqwest`, no `kube`; tests: `tests/it/k8s_support::FakeK8s`, whose "pod" is `job_mode::run` as a task). `make test-kind` is the manual cluster test (`#[ignore]`, not in CI).

**Plugins (Fáze 5, [`plugins.md`](../docs/plugins.md), [Rozhodnutí 5](../docs/approvals.md#rozhodnutí-5)).**
Built-in only (`plugins/<name>/plugin.yaml`, `rust-embed`, the Dockerfile copies `plugins/`).
`plugin::apply` (install = update = configure; `admin`, or the CLI without secrets; one
transaction, `dry_run` rolls back) refuses any collision (`409 plugin_conflict`), drafts with
`versions.source_plugin_id` (outside the hash, inherited, copied to live rows by `materialize`),
overwrites local edits (O4) but keeps an instance's binding (I5), makes hooks disabled without
target or secret; `plugin::uninstall` tombstones by provenance, an approval sweeps the row.
O2: `verify.challenge`; O3: a `token` in the path (`placement = path_prefix`, only the wire URL).

**The forge agent (Fáze 10, [Rozhodnutí 10](../docs/roadmap_done.md#rozhodnutí-10)) replaces `agent`.**
The `github`/`gitlab` plugins (1.2.0 since #52: normalizers declared `read`) bring only building blocks: comment/list api_calls,
normalizers with an `output_schema` (`newly_assigned`, `newly_labeled`, comment/note text,
branches; `plugin::manifest_check` refuses `commands`, `agents` and `skills` in a manifest) and GitHub's `github-git` instance for checkouts
(GitLab's `gitlab` instance serves both). The agent, its skill and the hook handler are the
example packs `examples/forge/{github,gitlab}-agent.pack.yaml` an admin imports, adapts and
approves; the handler maps events (assignment, label, `@bot` mention; its own bot ignored) to one
session per issue in state `forge`. No push, no author filtering. A checkout URL may carry
`{param}` placeholders in its path only (`setup::url_template`), and an agent's setup instance
need not travel in its pack (the plan checks it). Every script declares an `output_schema`
(m0012, mandatory since Fáze 11 / m0013; `{}` accepts anything): checked on save, enforced on its
value (`output_schema_violation`), an object one is MCP `outputSchema` + `structuredContent`. Tests: `tests/it/forge_support` (+ `gitlab`: fake GitLab
with notes API and dumb-HTTP git; the fake CLI's `mcpjson:` calls a tool with JSON arguments).

**The space changes only by approval** (roadmap 2c, `versioning`, [`approvals.md`](../docs/approvals.md)).
Live tables hold the approved state; a space write (admin API, MCP control plane, `import --space`,
`make seed`) proposes a **pending version** (`versioning::propose`: one per object, edited in place,
author = last editor) and cascades re-pinned versions up to dependent instances, scripts and
endpoints. Pending versions connected by references form a **change set**, decided whole through
`/api/changes` (session only; `approver`/`admin` approve or reject by the set hash the UI showed,
`409` if it moved; an `editor` discards). Approval materializes the set through the ordinary stores
in **one transaction** (`Stores::in_txn`, every space row stamped with its `version_id`; `CHECK`
space ⇒ `version_id`), validates (pack + every space endpoint's plan, `422`) and bumps the generation
once. `SY_APPROVAL_FOUR_EYES` (default off) bars a set's authors. With it off, an
approver/admin session may **save and approve** at once (`?apply=true` → `Caller::apply` →
`api::drafts::propose` → `versioning::propose_and_apply`: propose + `approve::decide_in` in one
transaction, `change_sets.applied_directly`; `409` when the set holds someone else's draft;
`/api/me` `can_apply`). Credentials, client secrets and
expiry are not versioned: approved objects change at once (admin), new ones carry a sealed secret on
the draft (`versions.sealed`). Space views show the pending version with a `pending` block. A test
run over a pending version is a **draft run** (`server::api::draft_run`): author only, plan built
over the set in a rolled-back transaction, dispatch refuses `unapproved_instance` (application
authorization unless the author is approver/admin — O2; never-approved authorization) and
`draft_call_denied` (B1), state goes to the version's draft layer. The CLI never approves; tests
approve with `tests/it/common/versions::approve_all` (`authz::Approver::for_tests`) or
`api_support::approve_all` (the HTTP route).

**Every secret is sealed in the database** (`SY_CRED_*` is gone, O3) through
`secret::SecretBackend` (AES-256-GCM `Keyring`, `SY_SECRET_KEYS` = `kid:base64,…`, first active;
AAD `(table, column, row id)`); every sealed column is in `store::sealed::SEALED_COLUMNS` (tested
equal to the `COMMENT … 'sealed'` ones). I4: the API shows only `has_credential` /
`has_client_secret` / a variable's name; the control plane lists metadata and changes none; only a
signed-in session binds a credential to an origin — there is no CLI for it.

**A pack carries no authorization at all** (format 2): `instances` travel as service + origin and
import as `none` (re-importing never touches an existing binding and refuses to move an
authorized instance — or its service — to another origin, I5), endpoints as `items`, scripts
with their `instances` manifest. A format-1 `callable`, `tag_expr` or `auth_providers` is refused
by `pack::validate`.

**Tags (#53)** are orientation only: a global store (`tags`: unique `slug`, `name`, `description`,
`color`; `/api/tags`, MCP `tag.list|create|update|delete` — members read, `admin` writes, not
versioned; an update merges: an omitted field stays, `null` clears it) and `object_tags (kind, object_key)` — slug, a runner's/token's canonical id, an
installed plugin's name, a scope variable's `space:NAME` / `user:<owner>:NAME` (path key
`space:NAME` / `personal:NAME`, `api::object_tags_key`) — set only by
`PUT /api/object_tags/{kind}/{key}` / MCP `tag.assign` (`api::object_tags::assign_as`; unknown slugs
dropped; at once, never a draft; `authz::can_tag` = the kind's own write rule, someone else's
personal object `404`, a space runner a member sees `403`; the write share-locks the object in
its transaction — one deleted meanwhile is `404`, never orphan tags). Every list/get row of a taggable kind is `object_tags::Tagged` (`tags`
beside the view). Outside definitions, version content, hashes and packs (an old pack's or old
version's `tags` is read and ignored — old hashes hold, [`approvals.md`](../docs/approvals.md#tagy-53));
a deleted object's rows go by a delete trigger (m0020, m0021), a deleted tag's by cascade, a
draft-only definition's when its draft is withdrawn, discarded or rejected
(`TagStore::forget_unbacked` over the objects the draft write or decision touched, one
statement; `store::tag_backing`). A list reads only its rows' tags (`TagStore::of_keys`). The "unchanged content" checks
go through `versioning::content::same_content`, which ignores a pre-#53 version's `tags`.

**Lists (#64)** filter, sort and page on the server under one contract (`api::list_query`,
`api::list_page`; `/api`, `/api/v1`, MCP `*.list`): `q`, `tag` + `tag_mode=any|all`, `scope`,
`version`, the SPA's #53 field facets, `sort`/`order`, `offset`/`limit` (50, ≤ 500) →
`{items, total, offset, limit}`, applied after visibility only — [`lists.md`](../docs/lists.md).
An open-valued facet's values with counts (#80, `api::list_facets`): `GET /api/facets/{list}/{field}`,
`/api/v1/facets/runs/{field}`, MCP `list.facets` — the list's own parameters, its own filter left
out, top 100. The specs are the one source of the SPA's enums: `web/src/api/listMeta.json`, kept
equal by `api::list_meta`'s test (`LIST_META=overwrite make test-unit` regenerates it).
`GET /api/v1/runs` (#79) is `/api/runs`'s query for a bearer (`api::runs_query::visible_runs`,
the same `run_visibility`), its items the v1 run summary; what the caller may not see is `404`
as everywhere in v1, and the list adds the #64 `400` for a malformed query.

**Script state is browsable (#81):** `/api/state` + MCP `state.list|get|set|ttl|delete`
(`api::script_state`; `partition=space|personal|draft:<version>`), rights in
`authz::can_read_state`/`can_write_state` (space: members read, `admin` writes; personal: owner
only, no `admin` read; draft layer: author/`admin` read and write). Edits go through the
script path's locked write (`store::state_admin`) and append a value-free audit row to
`state_changes` (m0024) in the same transaction; a `hash` entry's value is never returned.
A draft layer does not change hands (#84): another editor taking over a pending version empties
its layer in the propose transaction (`VersionStore::update_pending`), and every read and write of
a layer — a draft run's `state_*`/`$SY_STATE` (refused `draft_layer_gone`) and `/api/state` (`404`)
— re-checks the author it was authorized for (`model::DraftLayer`) under the version row's lock
(`state_layers::layer_alive`, refusal `StoreError::DraftLayerGone`). Every decision (approve,
reject, discard, withdraw) drops the layer in its transaction, and deleting a user drops their
drafts' layers (#85).

**The Errors section (#67, #88)** is `GET /api/errors/state|events|count` (`api::errors`): broken **state** computed live and gone once fixed
(endpoints/commands/agents that fail to plan, definitions that break a pack rule — both from `versioning::problems::scan`, the same check an approval runs (`space_problems`); one that also fails to plan is listed for both; a personal scope's snapshot borrows the space services and api_calls its instances use, whose problems stay the space's; a definition the store failed on is skipped, logged at `warn` (kind, slug, no error text) and listed `check_failed` —, and broken instances — cached per scope, the space's on `meta.space_definitions_generation`, a personal scope's on `definitions_generation` (a personal write moves only the latter, `Writes::bump(conn, scope)`), `ErrorStateCache`, single-flight: one build per (scope, generation) that concurrent requests share, an incomplete build (`check_failed`) answered but not kept —,
enabled triggers with `problems` (one query, `ErrorEventStore::broken_triggers`), runners offline, `token_expired`, or `protocol_refused`: `/runner/connect` records a known runner's `hello` refused for its protocol in `runners.refused_protocol`/`refused_at` (m0029) unless the runner is connected (an old daemon beside its upgraded successor) and an accepted `hello` clears them; the message says which side to upgrade, and one at the server's own protocol is only offline) and failure **events**
read from `runs` (`failed`/`timed_out`/`interrupted`/`expired`, not `cancelled`; never a `test`-channel or draft run, nor a run under one, nor a run of a session whose first run is one of those, however it is continued (`store::error_events_sql::NOT_A_TRY`); the cause shown is the run-level `errors[]` entry every failed run records, `Body::run_level_error` — a nested tool's parent names its child's kind —, before any tolerated call error), `schedule_firings` (`refused`/`missed`) and `hook_deliveries`
(`failed`/`refused`) — `store::ErrorEventStore`, the kinds and failed statuses in one place (`store::error_events_kind`), dated by when they failed (a run's `COALESCE(finished_at, created_at)`, a delivery's `COALESCE(finished_at, received_at)`, a firing's `fired_at`), m0025 partial indexes re-keyed on those expressions by m0028 (the failed statuses as literal SQL so generic plans use them), gone with `SY_RETENTION_DAYS`; nothing to acknowledge. Both are #64 lists;
`count` = `{kinds: {<kind>: {state, events}}, state, events}`, one badge per nav kind (`ErrorTarget`: endpoint, script, command, agent, instance, hook, schedule, runner, service, api_call, skill; a run counts on its target, a method on `endpoint`; a firing on its schedule, a delivery on its hook), the totals the lists'; the events list's `target` facet is that kind. The SPA shows each kind's `state + events` as a badge on its nav section, a link to the Errors page filtered to that kind (its broken state when it has any, else its events), and the total on the Errors item (`docs/web.md`). The state cache's key moves only on live changes (approval, personal writes), never on a draft. Whose: `authz::lists_errors` (state: own personal, the space's to `admin`, never another user's), `authz::error_triggers` (firings/deliveries: every one to `admin`, a trigger's to the holder of its `hook.<slug>.review` / `schedule.<slug>.review`, like its runs) and, for runs,
`authz::lists_error_runs` narrowed by `access::run_visibility`. A new kind of broken state (#65) is a `StateKind` plus a source in `errors_state::collect`.

**Sharing is via packs.** Export/import is a CLI pair (`switchyard export --endpoint <slug>`,
`import --space|--user <email|id> <pack>`) and an HTTP pair (`GET /api/endpoints/{slug}/pack`,
`POST /api/packs/import?scope=`) over the same `pack::{export_endpoint,validate,import}`. A pack
slug taken in another scope is a conflict — there is no shadowing.

**Self-service tokens.** A resolved, unrevoked, unexpired token may call tools (no `scopes`).
`/api/tokens` (and `switchyard token mint/list/revoke`) mint/list/revoke a user's own, with
per-endpoint grants (`service_token_endpoints`; empty = every endpoint) or `control_plane`, never both. `GET /api/expiring` (#66) reports what expires within 30 days or has expired (kept for
`SY_RETENTION_DAYS`; runners only while not connected, until revoked; MCP connections only with a
grant; each item's `routine` flag marks what needs no action) — the caller's own items, the space's to an `admin`, never another user's (`authz::lists_expiry`). `restricted` is a real
column — inferring it from "has grants" would *widen* a token whose one granted endpoint is deleted.

**The client skill (#48)**, `GET /skill/switchyard.zip` (public, `server::skill`), zips `skills/switchyard/` + `docs/scripting*.md` at compile time; a test makes it name every control-plane tool and `BINDING_NAMES` entry. In debug `rust-embed` reads `skills/` from disk, but the zip is built once per process: restart the server to see a skill edit (`docs/scripting*.md` are `include_str!`, a recompile).

The admin JSON API is `server::api`, the endpoint HTTP API `server::api::v1` (every refusal the
same `404 {"error":"not_found"}`); the route table is [`architecture.md`](../docs/architecture.md)'s `server` row.

**Releases** are a container image, `ghcr.io/xmiksay/switchyard:X.Y.Z`, pushed by
`.github/workflows/release.yml` on a `vX.Y.Z` tag — only after the `ci.yml` gate passes (reused via
`workflow_call`) and only if the tag equals `Cargo.toml`'s version. Every `master` push runs the same
gate there and publishes `master-<YYYYMMDDHHmmss>` (commit time, UTC) + `sha-<short>` of the server
image, which the test instance https://sy.sc-l.eu follows (production: release tags;
`docs/operations.md` §1). F13 runs it via Argo CD from
the f13 `deploy` repo, which still runs the pre-rename image until it migrates by hand; no
deployment manifests live here.

## Gotchas

- **The SPA is embedded by `rust-embed` from `web/dist`,** which is a *compile-time* dependency.
  `build.rs` writes a placeholder `index.html` before anything else, so a clean clone compiles with
  no Node installed, then builds the real bundle. A failed UI build is a `panic!` in release and a
  warning in debug.
- **`SKIP_UI_BUILD=1` skips the npm step.** Every make target that does not need the bundle sets
  it. Use it whenever you run cargo by hand.
- **The compiler is pinned in `rust-toolchain.toml`** — CI, `make verify` and the image all build
  with it (trybuild's `tests/ui/*.stderr` snapshots change wording between releases). Bumping it
  means `TRYBUILD=overwrite` for those snapshots and nothing else.
- **The image build has no `.git`.** `build.rs` takes the commit from `SY_COMMIT` when set (the
  Dockerfile's `GIT_COMMIT` build arg), else `git rev-parse`, else `unknown`. The image runs as
  UID 10001 on a read-only root FS — the server must never need to write outside `/tmp`. The
  image also carries `switchyard-runner` (runs' working directories `/tmp/sy-runner/{run_id}`);
  tools for commands come from a derived image (`examples/Dockerfile.commands`).
- **`rust-embed` reads from disk in debug builds**, so after `make ui` the new assets are served
  without recompiling.
- **Rune 0.14 traps** (`docs/scripting.md`): a closure whose block has statements returns `()`
  (use a `fn` item), `!(a || b)` writes into `a` (write `!a && !b`), a string passed to a host
  call is moved (`.clone()` it).
- **Scripts are Rune, pinned exactly (`rune = "=0.14.2"`).** Bumping it means re-running the
  golden probe (`src/script/engine_probe.golden`) and the limit tests — `engine::vm_failure`
  classifies the instruction-budget and memory-limit errors by their display text.
- **The script context is `Context::with_config(false)` plus our own modules, never
  `with_default_modules()`** — the latter's `println`/`dbg` write to stdout. A golden probe over
  the script-visible names (host API, stdlib, and the `std::fs`/`std::env`/`std::process`/
  `std::net`/`timestamp()` names that must stay absent) catches an accidental addition. Never add
  the `rune-modules` crate.
- **The host API is `api` / `api_many` / `api_try` (`(instance, method, args)`, roadmap 2b),
  `endpoint(name, tool, args)` (2d: a child run, only endpoints of the script's `endpoints`
  manifest), `command(slug, args)` (F4: a child run, only commands of its `commands` manifest), `agent(name, args)` / `agent_status(id)` (F7: a detached run of its `agents` manifest), `agent_send(id, text)` (F8: only into a session the script started), `event()` (F3: synchronous, the trigger's delivery or firing, `()` otherwise) and `state_get` / `state_set` / `state_delete` / `state_compare` / `state_cas`** — all
  `async`, all returning a Rune `Result` (`api("crm", "get-item", #{..}).await?`). It is a contract
  (architecture: replaceable layers); `bindings::BINDING_NAMES` lists it. The engine itself sits
  behind `script::ScriptEngine` (`RuneEngine`). See [`docs/scripting.md`](../docs/scripting.md) for the full script-callable surface.
- **The VM runs on a blocking thread** (`spawn_blocking` + `Handle::block_on`) and reaches the run
  only through the bridge channel; Rune values are `!Send`, so nothing but JSON and
  `ScriptFailure` crosses back. A CPU loop is stopped by the instruction budget, not the
  wall-clock watchdog (which only fires at an `.await`).
- **Script state is partitioned by the plan's scope** (`state_entries`, `store::StateStore`; the
  space is `owner_id IS NULL`), and a draft run by its version's layer (`StatePartition`). Every
  write takes a per-scope advisory lock; keep it that way, or the key limit and
  `state_cas(.., 0, ..)` stop being race-free.
- **`serde_json` must never enable `preserve_order`.** Output JSON objects are key-sorted
  everywhere (packs, digests, schemas) — the surviving half of the retired I7.
- **Never run `vue-tsc --noEmit` directly against `web/`.** The project is `composite: true`
  (project references), so a bare `--noEmit` invocation can exit `0` while silently checking
  nothing. Always go through `npm run typecheck` (`vue-tsc -b --force`) or `make lint`.
- **Slugs are unique per kind across every scope** (`ux_*_slug`) — a pending space version holds
  its slug too: every store's personal create checks `store::pending_slug` (an api_call against
  pending services' `api_calls`). Authorization starts from `Store::scope_of(slug)`; every other
  lookup still filters by scope (`store::in_scope`) so a reference can never cross scopes.
- **The migrations are a squashed baseline** (`m0001_identity`, `m0002_definitions`,
  `m0003_endpoints`, `m0004_runs_state`, `m0005_versions`, `m0006_triggers`, `m0007_commands`, `m0008_runners`, `m0009_agents`) that the phases may still edit (an existing dev
  database needs `make db-reset`); append-only applies from the first switchyard release.
  Fáze 8 added `m0010_agent_sessions`, Fáze 9 `m0011_k8s`, Fáze 10 `m0012_script_output_schema` and Fáze 11 `m0013_script_output_schema_required` + `m0014_oauth_consent_resource` + `m0015_oauth_consent_per_resource`, Fáze 12 `m0016_scope_vars` + `m0017_vars_replace_env_from`, #52 `m0018_declared_access`, #51 `m0019_run_inputs`, #53 `m0020_tag_store` + `m0021_tag_plugins_vars`, #73 `m0022_oauth_code_family`, #66 `m0023_oauth_tokens_user_family`, #81 `m0024_state_changes`, #67 `m0025_error_indexes`, #85 `m0026_orphan_state_layers`, #76 `m0027_oauth_tokens_family`, #88 `m0028_error_failed_at` + `m0029_runner_refused_protocol`, #80 `m0030_run_visibility_indexes`, #65 `m0031_agent_memory` on top instead of editing it (`make migrate` suffices, but a dev database from before Fáze 11 holds scripts and script versions without a schema — `make db-reset`).
- **`ON DELETE RESTRICT` is SQLSTATE 23001**, which `DbErr::sql_err` does not classify; deletes
  that can hit one go through `store::in_use_err`, so the caller gets a 4xx naming what is in use.
- **Instance writes are `pub(crate)`** (I5); a test creates an authorization-less one with the
  public `InstanceStore::create_without_authorization` (`tests/it/common::instance_for`) or binds an
  authorization through the session API.
- **A space row cannot be written through a store directly** — it needs the version it came from
  (`Writes::stamp`). Tests create space objects with `tests/it/common/versions` (`put` = propose +
  approve) or through the API plus `api_support::approve_all`.
- **A run's body is dropped on cancel or the watchdog** (`runtime::run::drive`): what it already
  did is in the audit sink (`RunLink::audit`) and still recorded, and a call already handed to
  `run_batch` (`RunLink::in_flight`, marked before dispatch, cleared as its outcome reaches the
  sink) becomes a `run_calls` row with error `cancelled`/`timeout` and no status. Children it left
  running are ended with the parent's state (`RunStore::finish_descendants`); their own audit sink
  is dropped with them, so a child's calls are not recorded when its parent stops it. A nested plan is an
  `Arc<EndpointPlan>` inside its parent's (cached with it); a draft classifies nested plans too.
- **A `lease` frame carries credentials:** never log a `ServerFrame`'s parts (`kind()` is loggable;
  its hand-written `Debug` prints kind, lease, a `welcome`'s runner id and an `error`'s code and
  message, #61; `JobMain`/`SetupStep`/`AgentJob` print their `env` values as `***`, #72; the memory types — `MemoryJob`, `MemorySync`, `MemoryAck` — print sizes, never text, #65).

- **Tests:** `TEST_DATABASE_URL` is **required**; integration tests are one binary (`tests/it`)
  over scratch databases cloned from a migrated template; every route needs a row in
  `tests/it/route_table.rs`. The harness, the shared worlds and their fixtures:
  [`../docs/testing.md`](../docs/testing.md).

## Conventions & invariants

The invariants (I1–I6; I7 is retired) and their physical enforcement points are documented in the
crate-level doc comment in `src/lib.rs` — read it before touching `http/`, `resolve/`, `runtime/`
or `script/`.

`plan.md`'s I8 (versioned, immutable definitions) holds for the **shared space** (roadmap 2c,
`versioning`): live tables hold only approved versions, a change is a pending version pinned to its
dependencies' versions, and a run records the version ids it ran on. Personal definitions stay
mutable and last-write-wins; each run's complete definition snapshot is their history.

- **Layering.** `sea_orm` is a dependency of exactly three modules: `entity/`, `migration/`,
  `store/`. Stores return `model::` types — an `entity::Model` must never escape `store/`, or the
  layers above it stop being testable without Postgres.
- **`anyhow` above the model boundary, typed errors below it.** A `String` context can smuggle a
  URL with userinfo into a tool response, so anything model-visible is a `thiserror` enum with
  `Serialize`.
- **No `.unwrap()`/`.expect()`/`panic!`** on a path reachable from I/O, config, network or the DB.
- **400-line cap per file.** Split on a natural seam; never grow a file already over it.
- **Critical parts sit behind a trait** (design §11) so a backend can be swapped or added:
  `secret::SecretBackend` (crypto), `credential::SubjectTokens` (the caller's token), `script::ScriptEngine` (scripts), `exec::JobExecutor` (jobs:
  `RunnerExecutor` on the server, `LocalExecutor` in the daemon), `agent::runtime::AgentRuntime` (`ClaudeCode`), `k8s::api::K8sApi` (`RestK8s`; a fake in tests). One trait
  per real seam with one implementation today — no speculative generic layers. Token acquisition
  (`credential::exchange::OAuthTokenEndpoint`) and IdP token validation (`credential::jwks::JwksValidator`)
  are concrete types (Fáze H): a trait comes back with a second implementation. Vault/OpenBao
  Transit is an optional later `SecretBackend`, not built.
- **Decision labels in comments are qualified** (`tests/it/label_guard.rs`): `R2c/O2`,
  `R6/O2` (that phase's decision record in roadmap/approvals), `§4/B1` (roadmap §4),
  `identity/T0` — never a bare `O2`/`T7`/`B1`/`Q5`, which meant different things per phase.
  Better still: say the reason in words. Invariants `I1`–`I6` stay as they are.
- **`BTreeMap`/`BTreeSet`, never `HashMap`/`HashSet`,** anywhere iteration order can be observed.
- Tests ship with the change: inline `#[cfg(test)]` for pure logic, `tests/` for HTTP/DB flows.
  Integration tests need `TEST_DATABASE_URL` and fail without it.

## Commits

Conventional Commits (`<type>(<scope>): <subject>`), see `.gitmessage`. Never a `Co-Authored-By`
trailer or any Claude attribution.
