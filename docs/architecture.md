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
| Release | `Dockerfile` (Node → Rust → `debian:bookworm-slim`), pushed to GHCR by `release.yml`: `X.Y.Z` on a `vX.Y.Z` tag, `master-<YYYYMMDDHHmmss>` + `sha-<short>` on every master push |

## The central idea

There is a **compile step** between "rows in Postgres" and "execution": `resolve::EndpointPlan`.

```
rows (or an imported YAML pack)
        │
        ▼
   resolve::build_plan ───► every statically checkable invariant is decided HERE
        │                    I1 instance manifests  I2 reachable origins
        │                    I3 template compile    I5 instance↔origin binding
        │                    I6 budget folding      scope rules (again)
        ▼
  EndpointPlan (immutable, cached, generation-guarded)
        │
        ├──► server::mcp     tools/list, tools/call, invoke      ─┐ visible_tools(caller)
        ├──► server::api::v1 POST /api/v1/{endpoint}/{tool}, OpenAPI ┘
        ├──► script          Rune, api() / api_many() / api_try() / endpoint() / state_*()
        └──► cli             switchyard call / script run
                 │
                 ▼
            runtime::RunRegistry (a task per run: watchdog, cancel, events)
                 │
                 ▼
            runtime::Executor ──► credentials (mint once) ──► http:: bind → guard → auth → send → body → project
                 │        └──► child run (a nested endpoint's tool, endpoint()) on the nested plan
                 ▼
            runs (started → terminal; parent_run_id tree) + run_calls (snapshot, redacted I/O)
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
| `config` | Resolved process config. `from_env` → `from_lookup` seam so parsing is testable without touching the process environment. A URL setting that is logged as it is (`SY_BASE_URL`, `SY_OIDC_ISSUER`, a runner's server, `SY_K8S_SERVER_URL`, `SY_K8S_API_URL`) is a `LoggedUrl`, which only `LoggedUrl::new` makes and which refuses any `@` (no credential to print); `redact_db_url` for `DATABASE_URL`. |
| `db` | Connection; `connect_session` (one backend that is never recycled, for session advisory locks); migrations under a Postgres advisory lock on such a session; `Leader` — the leader lock (`pg_try_advisory_lock`, Fáze H): `serve` waits for it before migrating or binding, the runs supervisor checks it every 5 s (`pg_locks` for its own backend) and a lost lock shuts the server down (as SIGTERM does), so only one instance ever serves a database. |
| `observe` | Tracing setup and the request span. Records no headers, ever. |
| `model` | Domain types. No `sea_orm`, no clock, no I/O. `model::string_map`: a definition's `env` / a skill's `files` refuse a non-string value by key (`env.VERSION must be a string — quote it: "2"`), never coerce it. |
| `schema` | Generates the MCP `inputSchema` from the typed param list, and binds caller arguments against that list — never against the generated schema. |
| `http` | The upstream client. Where I2, I3 and I4 are physically enforced. |
| `secret` | `Secret`: a redacting `Debug` (`Secret(<redacted>)`), no `Display`/`Serialize`; `Deserialize` from a plain string so an input body holds a credential as a `Secret` (#61 — the raw request buffer is not zeroed; never in a pack or control-plane type, `tests/it/secret_guard.rs`); `pub(crate)` exits only into a sensitive `HeaderValue`, a token-request form, a process's environment, a hash or signature, and the OIDC flow cookie's PKCE verifier (`serialize_into_flow_cookie`); `SecretBackend` (the crypto seam) seals every stored secret — `Keyring` (AES-256-GCM, AAD per row) is the only implementation. |
| `credential` | Token acquisition without axum or the store: `exchange::OAuthTokenEndpoint` (OBO, RFC 8693, client credentials; concrete), `SubjectTokens` (the caller's T0, a trait), `jwks::JwksValidator` (raw login-IdP tokens; concrete), the in-memory single-flight `TokenCache`, `Delegation` and the typed `DelegationError`. |
| `authz` | Pure authorization: the permission claim parser (`Perms`), `Principal` (`Subject`: CLI, user, space token, space trigger, a space agent's run token — F7), `check(caller, endpoint, tool, verb)`, `owner_may_call` (a personal object reaching a space endpoint, 2d), `can_read`/`can_write`/`can_test_run`/`can_read_run`, `scope_rules` (which scope may reference which), and `drafts` (2c: `Approver`, `can_approve`/`can_discard`/`can_write_credentials`/`can_run_draft`, `draft_call` (B1), `may_run_unapproved_application` (O2), `may_run_unapproved_command` / `may_test_command` (F4, Rozhodnutí 4/O2)), `triggers` (F3: `can_manage_trigger`, `can_read_trigger`, `may_start_script`), `tags` (#53: `can_manage_tags` — `admin`; `can_tag` — the kind's own write rule, `TagRule`) and `agents` (F7: `can_start_agent` — admin, approver, `agent.<slug>.call`, a personal agent's owner, never a token restricted to endpoints; `can_read_agent_run` — admin, `agent.<slug>.read` (space agents only), the owner; never the initiator alone — which `can_read_run` applies to a run of an agent's tree, the pure twin of `store::run::visibility_cond`; F8: `can_write_agent_session` — admin, `agent.<slug>.write`, a personal agent's owner (an admin never writes into another's), never a restricted token; `can_read_agent_session` — a reader or a writer of the session: `write` reads the session and its own runs (`RunRef::session`, `runs.session_id`), never the agent's list or other runs).; `memory` (#65): `can_read_agent_memory` (space: admin, `agent.<slug>.read|write`; personal: the owner, never an admin; never a restricted token), `can_write_agent_memory` (`can_write_agent_session`'s rule, `403` for a reader), `can_read_memory_layer` (the draft's author, admin). |
| `project` | Declarative JSONPath projection. |
| `command` | Commands, the pure half (Fáze 4, reshaped in Fáze 6): `check` (every static rule of a definition: a bounded non-empty `script`, params named like variables that shadow nothing reserved, env names, patterns, the runner selector's labels, limits), `render` (arguments → the shell's argv `/bin/sh -e -c <script>` with each line echoed to stdout as `$ line`, interleaved with the output like a CI log, and the params as environment variables — never script text; `pattern`, NUL, a newline in an array item) and `output` (bounded capture, masking and the cut in original positions — no secret prefix survives; `mask_line` for one live line (mask first, then cut to 4 KiB with `…`), `mask_text` for a spawn-failure message, `finish_json` for a command's `$SY_RESULT` and `masked_json`/`masked_value` for an agent's `structured_output` — JSON masking only when every secret lies inside a string, else text masking or a left-out value; `is_maskable`, #72: the one rule every masker follows — a value is masked only with at least 8 bytes and no number). `setup` (F7) holds the setup steps' static rules (`check`: https/loopback-http URL without credentials, a workspace-relative path that never touches `.claude`/`.mcp.json`/`.sy`/`.git`, a static ref or a param with a `pattern`, run steps' script/env/limits; F10 `setup::url_template`: `{param}` placeholders only in a checkout URL's path, each a declared param with a `pattern`, filled in by `render` and checked again — value a valid ref path, origin unchanged) and `render` (steps → the lease's protocol steps with the run's params and credentials, the variables to mask). |
| `exec` | Running a job behind the seam `JobExecutor` (one method `execute`; the queue is the backend's, a cancel is a drop). A `Job` (F7) is its setup steps (`checkout`, `run`) and a main process (`JobMain::Command` | `Agent`), in a `Workspace` `{run}/{ws,home,.sy}` removed with it (its `write_file`/`create_dir`/`dir`/`remove_files` resolve a path component by component from the `ws/` fd — `exec::ws_fs`, the one "stays in the workspace" check, #60: a symlink inside `ws/` is used, one out of it is an error naming it, no symlink is ever replaced; an agent's `prepare` error is `setup_failed` after the last step); `exec::checkout` runs git with every transport but https off, hooks off and the token only as a `GIT_CONFIG_*` header of that process, and reads the commit it left from `.git/HEAD` (`Job::setup_reports`, #51); a command's `$SY_RESULT` / `$SY_STATE` are `.sy/` files read back after it; an agent's main goes through `agent::runtime::AgentRuntime` and its stdout is observed line by line (stream `agent`, and since F8 its `ChatItem`s as stream `chat`). F8: a session agent's process reads its messages on a stdin pipe (`exec::process`), `exec::local_session::Conversation` writes them (`Job::session`: `SessionIo {input, turns}`), reports each turn and closes stdin after the idle timeout; its `Workspace::session` `{workdir}/sessions/{id}` outlives the run (`.sy/expires_at`, `local_session::sweep`); `Placement::runner` pins a continuation. #65: `Job::memory` (`MemoryIo`, unbounded syncs out / acks in); on the daemon `exec::local_memory` watches the agent's memory directory (`Prepared::memory_dir`) while the process runs — inotify (nix) only as a wake-up, 1 s polling without it, a `Workspace::scan_dir` listing (`O_NOFOLLOW`, regular files only; `ws_fs::read`, also `Workspace::read_file`) diffed by `agent::memory::sync::Tracker`, acks written back, refusals to `.refused` + a stderr line, an unanswered sync re-sent after 10 s with its own `seq` (the server's `MemoryServer` replays that seq's ack), a final sweep (≤ 15 s for acks, within the lease deadline) before the job ends. `RunnerExecutor` (`exec::runner`, the server's only backend since Fáze 6/O1): the hub's FIFO queue with `queue_ttl` → `expired`, `RunStore::lease` (`queued → dispatched`), the `lease` frame, `started`/`setup`/`event`/`finish` from the runner (`setup` → `RunStore::record_setup_step` through `exec::setup_writer`, #51: off the lease loop, the first report of each listed step only, flushed before the outcome for at most 5 s; a lease ending early — dropped, or its runner lost — after `started` marks the step then running `interrupted`, #59), a lost lease → `ExecOutcome::Interrupted`, a drop → `cancel` (`LeaseGuard`). `LocalExecutor` (the runner daemon's): capacity slots, the binary's `__exec` shim (`exec::shim`: rlimits, `no_new_privs`, descriptors above 2 close-on-exec, `execve` — no `unsafe`), its own process group, a cleared environment, `{SY_RUNNER_WORKDIR}/{run_id}` (`0700`; `exec::process` spawns each process), SIGTERM → grace → SIGKILL, `exec::reader` (bounded capture that drains the rest, plus a line tap for live output). `RunnerExecutor` refuses a job with an image at once while no k8s pool is configured (`k8s_disabled`, F9). `NoCommands`: the CLI's backend. `CommandConfig` holds `SY_RUNNER_CAPACITY`/`_WORKDIR`/`_MEMORY_BYTES`/`_MAX_FILE_BYTES`/`_GIT`/`_AGENT_MEMORY_BYTES` and the `SY_COMMAND_MAX_*` ceilings. |
| `k8s` | The k8s Job runner (Fáze 9, [Rozhodnutí 9](roadmap_done.md#rozhodnutí-9)): one global pool from the environment (`config::K8sConfig`, `SY_K8S_*`). `pool` keeps its system `runners` row (`kind = k8s`, `RunnerStore::ensure_k8s_pool`) in the hub as a runner of capacity `SY_K8S_CAPACITY` that takes exactly the jobs with an image; the hub's frames for it go to the pool's loop, not a socket. `lease` turns each lease into a Job: a one-shot `sy_job_` token (`tokens`, sha256 in memory, spent by the pod's `hello`), the Job and then its token Secret (`spec`: Pod Security `restricted`, an init container installing the static runner, owner reference), start watching (renews the lease, polls the pods: `k8s_start_failed: <reason>` / `k8s_start_timeout`), forwarding `cancel`/`input`, `runner_lost` when the pod's session ends, the Job deleted however it ends. `reconcile` deletes the pool's Jobs no lease holds (at attach, every 60 s). `api::K8sApi` (five calls) with `rest::RestK8s` over `reqwest`. Start failures and `sweep="k8s"` are counted for `/metrics`. |
| `agent` | Agents (F7): `spec` (`AgentSpec`/`SkillSpec`, one serde shape for pack, API, version content and the `spec` column), `check` (every static rule), `prompt` (`{{param}}` template + `<input>` + `/<skill>`; the workspace files `.claude/agents|skills` — no `settings.json` (#49: an untrusted workspace ignores its `permissions.allow`), the tool rules are only the CLI flags `--allowedTools` / `--disallowedTools` / `--permission-mode`, `AskUserQuestion` always denied), `config` (`SY_AGENT_*`) and `runtime` — the daemon's `AgentRuntime` seam with its one implementation `ClaudeCode` (argv with `--setting-sources project` — any planted `.claude/settings{,.local}.json` removed before every start and a server-sent one skipped (`runtime::claude_ws` through `Workspace::remove_files` — settings only, no sandbox for repo content; every job file and `.mcp.json` goes through `Workspace::write_file`; both `exec::ws_fs`: a symlink inside the workspace is followed, one out of it — `.claude` itself too, also on a session's `--resume` — fails the run `setup_failed`, #60); `.mcp.json` with `${SY_RUN_TOKEN}`, `CLAUDE_CONFIG_DIR` never the host's; the daemon's passed-through login and proxy variables and what of them is masked, a proxy URL's password included: `runtime::passthrough`) and the tolerant stream-json observer (`runtime::stream`: each `result` a `TurnReport` with its cost delta; each line is masked as text, `runtime::stream_chat` maps events (types from the raw line, text from the masked one) to the common chat model `agent::chat::ChatItem`, F8; a session's argv: `--input-format stream-json`, `--session-id` / `--resume`, no `--json-schema`).; `memory` (#65, pure and agent-neutral: the format — `valid_file`, `parse` of the `# brief` line —, `MemoryLimits` of `AgentSpec.memory`, `merge` of two runs' concurrent writes, `render::index` of `MEMORY.md` in one fence and `render::instruction`; `sync::Tracker` the runner's pure up-only sync state — what to send, write back or report refused); `runtime::claude_memory` (#65) puts it into the workspace: `.claude/memory/` refilled per run, a `<!-- switchyard:memory -->` block in `.claude/CLAUDE.md` with the instruction and the index inlined in a fence (no `@` import), and the CLI's own auto-memory off (`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` + `--settings {"autoMemoryEnabled":false}`). |
| `resolve` | Rows → validated `EndpointPlan` (generic over the connection, so a draft plans inside a rolled-back transaction). The invariant chokepoint. Plans nested endpoints and the endpoints scripts call recursively (`EndpointPlan::nested`, `script_endpoints`; a cycle fails the plan), names their tools (`ToolTarget::Nested`, aliases `endpoint_tool`) and gates a personal endpoint's space tools on its owner's `call` (`PlannedTool::gate`, `visible_tools`). `resolve::draft` classifies a draft plan's instances and endpoints (`DraftPlanInfo`) and records the version ids a plan was built from. `build_script_plan` (F3) plans one script as a package of its own (`PlanKind::Script`: its manifest, its budgets, no ceiling) — what a trigger runs. `resolve::command` (F4) plans commands: an item of an endpoint (`ToolTarget::Command`, `EndpointPlan::commands`; one declared above the ceiling fails the plan, `AboveCeiling` — scripts alike, #52), every setup instance (a `token` or `app` authorization only; its `vars` are names, loaded at run time), and each command of a script's `commands` manifest as a package of its own (`PlanKind::Command`, `EndpointPlan::command_plans`) — what `command()` and a command's test run run on (`build_package_plan`). `resolve::setup` (F7) plans setup instances (`token`/`app`, the checkout URL on the instance's origin — I5); `resolve::agent` plans an agent as a package (`PlanKind::Agent`, `ToolTarget::Agent`, its endpoints as `nested`, refused if anything they reach is delegated) and each agent of a script's `agents` manifest (`agent_plans`); a `skill` item becomes `EndpointPlan::prompts`. `EndpointPlan::target_access` (#52) is a tool's declared access (an agent's always `write`; through nesting) — `readOnlyHint`, OpenAPI `x-access`, the plan view's `access` and the run-time check of a `read` script (`script_reads_only`) all read it. `resolve::slice` (Fáze H) is the one canonical pack slice of a plan's definitions (pack shapes plus each instance's service, origin and authorization shape): `resolve::digest` hashes it into `EndpointPlan::digest`, `runtime::snapshot` records a tool's part of it as `runs.definition_snapshot`. |
| `trigger` | Fáze 3, no server: `verify` (hmac/token over the raw body, constant time), `delivery` (delivery id, body fingerprint, event type, header allowlist, `event()` shapes), `cron` (5 fields in an IANA zone, `croner` + `chrono-tz`), `check` (a trigger's static check over its script's package plan: arguments, transitive delegated reach) and `recheck` (the same against the database; every trigger re-checked inside an approval). |
| `versioning` | Versions of space objects (2c): canonical `content` per kind, `hash`, change-set `graph`, `draft::propose` (pending versions + cascade), `materialize` (versions → live tables through the stores), `approve`/`reject`/`discard`, `preview::draft_plans`/`draft_package`, `problems` (the space's pack-rule and plan failures, keyed; `check` refuses only the ones a change introduces, #52, and the server logs them at startup); an approval re-checks every trigger and stores its `problems` (F3). Cascade, version writes and materialization follow dependency order (`model::graph`, 2d: endpoints nest endpoints, scripts call them); a cycle is refused. |
| `runner` | Runners (Fáze 6, 7, [`runners.md`](runners.md)): `protocol` (v5 frames, pure serde, shared by both sides; F8: `input`, `turn`, streams `chat`/`input`; #51: `setup` — a setup step's end with a checkout's `commit`; #65: `protocol::memory` — the lease's `agent.memory`, `memory` up and `memory_ack` down, `Debug` without text; `protocol::job` the lease's setup + main and `finish`'s result/state/agent report/`setup_failed`), `placement::eligible` (scope × labels × a pinned runner × image ⇔ the k8s pool, F9), `hub::Hub` (`hub/lease_io.rs`: routing and `send_input` / `send_lease` (a memory ack) only to the lease's runner; connections, the FIFO queue, leases bound to the runner, leases the server ended remembered for a lease TTL so their late frames are dropped quietly — `std::sync::Mutex`, no DB), `config` (`SY_PERSONAL_RUNNERS`, `SY_RUNNER_HEARTBEAT_SECS`, `SY_RUNNER_LEASE_TTL_SECS`, `SY_RUNNER_TOKEN_TTL_DAYS`) and `daemon` (the `switchyard-runner daemon` library: `tokio-tungstenite` client, backoff, heartbeat, jobs through `LocalExecutor`, one frame queue that outlives a connection with live `event` frames capped at 1024 (`daemon::queue`; `started`/`setup`/`finish`/`memory` never dropped; `daemon::jobs::memory_ack` hands a `memory_ack` to the lease's watcher), atomic token file; `daemon::claude_check` the startup warnings about the agent CLI's config and login, existence only, #49; `daemon::conn` the WebSocket plumbing it shares with `daemon::job_mode`, the k8s Job's one-shot `switchyard-runner job`, F9), `install` (`switchyard-runner install <dir>`, the Job's init container). |
| `runtime` | `run` (a run's start → body under the watchdog and a cancel → finish; `RunSpec`), `registry` (`RunRegistry`: the server's runs in flight, cancel, `RunEvents` for SSE), `child` (child runs: a nested tool, `endpoint()`), budgets, `credentials` (an instance's authorization → a ready header, minted per call; `Minter` holds the cache and token endpoints), dispatch, fan-out, partial failure, the tagged `{kind, message, status}` error object (`error_object`) every failed call is described by, the audit record (`recorder`), and the calls in flight a stopped run still records (`inflight`). A run carries its trigger's event (`RunSpec::trigger`, F3) and marks its first `write` dispatch on itself and every ancestor (`RunLink::mark_write`, `runs.first_write_at`). `body` holds what a tool does; `command` (F4, F6) runs a command: render the script and params, load the scope variables it names (`setup::render` → `VarStore::values`, `missing_var` before anything is written) and the setup credentials (`RunCredentials::raw_for`), mark the write before the job leaves, hand it to `exec` (a runner), `running` on `started` (`RunStore::begin_running`) or `expired`/`interrupted`, mask and cut the output, record `runs.exec` (`backend: runner`, the runner); `run_inputs` (#51) records the job as it leaves in `runs.inputs` — rendered script/prompt, env with every masked variable `***` and script state (`SY_STATE_*`) as `<state>`, setup, files, an agent's reach (the tools its run token sees, `EndpointPlan::visible_tools`); values the reader knows (`SY_RUN_ID`, `SY_COMMAND`, `SY_AGENT`, the params' variables) are recorded as they are; other free text (prompt, system prompt, scripts, definition env values, checkout URL) is masked in place as `***` against the run's secrets (only a maskable one, `command::output::is_maskable`), never keys or structural fields; each text field cut at 64 KiB with `… (truncated)`; `marks` (JSON pointer → `masked`/`state`/`truncated`; `secret` in records from before #72) says out of band what was replaced; `command_output` stores live lines in `run_events` and publishes `RunEvent::Output`; `script_command` is `command()` from a script — a child run of the command's package. F7: `job_result` (a job's end → the run: `setup_failed`, a command's `$SY_RESULT` as strict JSON checked against `output_schema` — the value every caller gets; exit code and log only in `runs.exec`), `command_state` (declared state keys read into the lease, `$SY_STATE` applied atomically with CAS), `setup` (setup credentials), `agent` (an agent run: args, limits before any write, run token, the job), `agent_result` (structured output checked against `output_schema`, cost, error kinds) and `script_agent` (`agent()` — a detached run launched from a task of its own — and `agent_status()`). F8: `agent_session` (a session agent's run: open or resume its session, converse — record each turn, deliver queued messages one at a time, write them as stream `input` —, its fixed value), `agent_session_send` (the one way a message gets in: queue and nudge the run through `RunRegistry::nudge`, or continue an ended session as a new run after a new resolve, a digest check and the author's limits), `agent_session_resume` (auto-continue: a message the idle timeout caught is answered by a continuation the server starts for its author — re-checked through the injected `AccountGate` and `authz`, claimed under the session's row lock — after `settle`) and `script_agent_send` (`agent_send()`; a session's `agent_status()` fields)., `agent_memory` (#65: `memory_job` — the memory a run starts with, live or its draft layer —, `MemoryServer::serve` — the run's `memory` frames applied in order, one ack each, every frame before `finish` stored before the run ends). |
| `script` | `ScriptEngine` (the engine seam; `RuneEngine` the only one). Rune: sandboxed engine (instruction budget, memory limit, wall-clock watchdog), the host API (`api`/`api_many`/`api_try(instance, method, args)`, `endpoint(name, tool, args)`, `command(slug, args)`, `agent(name, args)`, `agent_status(id)`, `agent_send(id, text)`, `event()`, `state_*`), the bridge from the VM's blocking thread to the run's task, the date/JSON/YAML/regex/text standard library. See [`docs/scripting.md`](scripting.md) for the full script-callable reference. |
| `store` | Per-aggregate façades over the database, including `StateStore` for the script state store (with draft layers; `state_admin`: a person's listing and audited edits, #81), `VersionStore` (versions, pins, change sets) `SealedStore` (the sealed-column registry behind `secrets status|rotate`), `VarStore` (F12: scope variables, opened only for a run's process) and `TagStore` (#53: the tag store and `object_tags` — `assign` drops unknown slugs and share-locks the object it tags (`tag_backing`: its live row or pending version), `of_keys` feeds a list's `tags` for a page's rows only, `keys_tagged` is a list's tag filter, #64). The definition stores and `Stores<C>` are generic over `Conn` (a pool or a `TxConn`) so an approval writes through them in one transaction. `MemoryStore` (#65: `memory` the overlay reads, `memory_write` one locked write — the agent row key-share-locked (a deleted agent refuses `gone`), merge (exempt from the byte limits), same-run fast-forward except over a flagged conflict, limits, masking, a person never merging —, `memory_changes` the log paged in SQL, ack, unread counts, conflicts, retention of acknowledged changes and old tombstones; `state_layers::draft_alive` / `drop_layers` cover memory layers too). |
| `entity`, `migration` | SeaORM entities and in-crate migrations. |
| `plugin` | Fáze 5 ([`plugins.md`](plugins.md)): `manifest` (format and every-problem validation), `catalog` (the built-in `plugins/*/plugin.yaml`, `rust-embed`), `apply` (install / update / configure in one transaction: conflicts → `409`, drafts with provenance through `versioning::propose_in`, a `token` config → a sealed authorization, hooks disabled without target or secret; a dry run rolls back), `uninstall` (tombstones by provenance, hooks deleted, the row swept after approval) and `status` (objects, missing config). `manifest_check` (F10): the kinds a plugin never carries — commands, agents, skills (refused, no longer dropped silently). |
| `pack` | Portable YAML export/import (format 2) — instances travel without an authorization, endpoints as item lists (nested endpoints of the same scope travel with them, a space one stays a slug), scripts with their instance, endpoint and command manifests, commands (F4; `vars` only as names, never a value); a pack carries no authorization, external app, credential or tag (#53: an old pack's `tags` are accepted and ignored). Import writes scripts and endpoints in dependency order. Scripts and commands carry `access` only when `read` (#52): a pre-#52 pack whose `read` endpoint lists a script no longer imports until the script says `access: read` — a breaking change for shared packs, the format stays 2 ([`approvals.md`](approvals.md#deklarovaný-přístup-52)). |
| `server` | Login (OIDC, `server::grant` refresh and `GrantSubjectTokens`; dev password form), the MCP grant round at consent (`server::mcp_grant`), triggers (`server::triggers`: `POST /hooks/{slug}` intake — no cookie, no bearer, the signature authenticates: `202` accepted / `200` duplicate / `401` / `413` / `415` / `503` + `Retry-After`; the dispatcher over the delivery queue; the scheduler; `fire`, the one way either starts a run), the account gate (`server::principal`), the run token (`sy_run_…`, F7: resolved only while its agent run is `dispatched`/`running`, only on `/mcp/{endpoint}` of the endpoints the run was planned with (`definition_snapshot.endpoints`, so a draft's and never a later edit's) — never `/api/v1` or the control plane; a tool call is a child of the agent run, bounded by its `deadline_at`), the MCP control plane (bare `/mcp`, `server::mcp::control`: services, api_calls, scripts, endpoints, commands, skills and agents with `*.preview`/`*.test`, read-only instances, authorizations and runs, the tag store `tag.list|create|update|delete` and `tag.assign` (#53, `mcp::control::tags`), `var.list` and script state `state.list|get|set|ttl|delete` (#81, `mcp::control::script_state`), `list.facets` (#80, `mcp::control::facets`)), MCP data plane (skills of an endpoint as `prompts/list` / `prompts/get`, F7; a command's, agent's or (F10) script's object `output_schema` as `outputSchema` + `structuredContent`), OAuth 2.1 AS, the endpoint HTTP API (`server::api::v1`: `POST /api/v1/{endpoint}/{tool}?wait=`, `GET /api/v1/runs` (#79: the runs the bearer may read under the #64 list contract — `api::runs_query::visible_runs`, the same SQL and `access::run_visibility` as `/api/runs`, items the summary of `/api/v1/runs/{id}`; `404` for what it may not see, the contract's `400` for a malformed query, documented with its envelope in the endpoint OpenAPI), `GET /api/v1/facets/runs/{field}` (#80: its `endpoint` facet's values, `api::list_facets`), `GET /api/v1/runs/{id}[/events]`, `POST /api/v1/runs/{id}/cancel`, `GET /api/v1/{endpoint}/openapi.json`, `POST /api/v1/agents/{agent}?wait=` (F7: `404` for anything unknown or not allowed, `409 agent_busy`, `429 daily_budget_exceeded`, all before a run exists), F8 `GET /api/v1/agents/{agent}/sessions/{id}`, `POST …/messages` (`413`, `429 session_busy`, `409 session_not_resumable|session_definition_changed`), `GET …/events`, `POST …/stop`; bearer only), the runs supervisor (`server::runs_supervisor`: leftovers `interrupted` at start, DB cancel requests, disabled initiators and revoked space tokens swept every 5 s — over task roots, where an agent run (even one a script's `agent()` started) is a root of its own (`RunStore::root_of`), plus `server::runners::supervisor`: expired leases → `interrupted`, untrusted runners disconnected), `GET /skill/switchyard.zip` (#48, `server::skill`: public, no credential — the client skill, `skills/switchyard/` plus `docs/scripting*.md` embedded at compile time, `{{version}}` filled from `CARGO_PKG_VERSION`, zipped once per process into a deterministic STORE-only archive rooted at `switchyard/` by `server::skill::zip`; the control plane's `initialize` instructions link it), `GET /healthz` (no credential: DB ping and leader lock, `200`/`503`) and `GET /metrics` (`server::health`: Prometheus text — build, leader, active runs by status, pending deliveries, connected runners, runner queue, `switchyard_sweep_errors_total` from `observe::sweep_error`, with the k8s pool `switchyard_k8s_jobs` and `switchyard_k8s_start_failures_total{reason}`; only with `SY_METRICS_TOKEN`, else `404`), the runner WebSocket (`server::runners`: `GET /runner/connect`, token in the header checked before the upgrade, one session per runner; a k8s Job's `sy_job_` token checked against the pool's tokens and spent by its `hello`, its session held to its one lease — `session::frames`, `Peer::only`), the read-write admin JSON API (CRUD over every definition plus `POST /api/{api_calls,scripts}/{slug}/test`, `/api/commands[/{slug}[/preview|/test]]` (space drafts and personal commands; the preview runs nothing; a test run goes to a runner — approver/admin, a draft only for its approver/admin author, a personal one for its owner), `/api/runners[/{id}[/revoke]]` (F6), `/api/vars[/{name}?scope=]` (F12: scope variables — names only, a write-only sealed value; space `admin`, personal its owner), `/api/state[/partitions|/entry]?partition=space|personal|draft:<version>` (#81: script state — list under the #64 contract, read, set, re-time, delete; `api::script_state`), `/api/skills[/{slug}]` and `/api/agents[/{slug}[/preview|/test]]` (F7, same rules as commands), `/api/agents/{slug}/sessions[/{id}[/messages|/stop]]` (F8, the cookie mirror over `api::agent_sessions_core`), `/api/agents/{slug}/memory[/files/{file}|/changes[/{id}|/ack]]` + `GET /api/memory/unread` (#65, `api::agent_memory`: an agent's memory — `?layer=` a draft's, read-only; a person's write never merges, `409 memory_conflict`, `422 <refusal>`), `GET /api/runs/{id}/output[?stream=]` (live output), `GET /api/endpoints/{slug}/plan`, `GET /api/endpoints/{slug}/pack`, `POST /api/packs/import`, `/api/{external_apps,authorizations,instances,grants}`, `/api/tokens[?scope=space]`, `GET /api/expiring` (#66, `api::expiring`: the expiry report — service and space tokens (`ServiceTokenStore::expiring`: unrevoked, with an expiry, filtered in SQL, no endpoint grants loaded), authorization credentials (metadata only, `AuthorizationStore::expiring`: nothing unsealed; the live row's kind and expiry, a never-approved space draft by the draft's), tokens of runners not connected to the hub (`Hub::status`; a connected runner renews its own) and MCP clients' OAuth connections (their newest live family's end, `OauthStore::connections`, over `ix_oauth_tokens_user_family`, m0023; only those with an MCP grant — a grantless one, from dev password login, has nothing the UI could revoke) expired or expiring within 30 days, bucketed `expired`/`week`/`month` with `counts` per bucket and `badge {week, month}` for the nav (cumulative; `month` leaves out `routine` items), each item flagged `routine` when there is nothing to act on — an MCP client in `month`, since a live family always ends within 30 days (the server's rule alone; the SPA reads the flag); an expired item stays for `SY_RETENTION_DAYS` after it expired (`0`: for good; applied once, in `ExpiryReport::new` — the stores load expired rows unbounded) — retention purges none of these rows except an MCP grant and its tokens ~1 h after its last token stopped being usable — revoked, expired, or its family past the 30-day absolute lifetime (`SessionStore::purge_idle_mcp`) and, grant or not, an OAuth token family whole once none of its tokens was usable for `SY_RETENTION_DAYS` (`OauthStore::purge_dead_families`, #76, in batches of whole families — by then the report has dropped it too) —, an expired runner until it is revoked or deleted; whose is `authz::lists_expiry`: the caller's own personal items, the space's to an `admin`, never another user's — metadata only, no revoked or non-expiring item), `GET /api/errors/{state,events,count}` (#67, `api::errors`: the Errors section — **state**, computed live and gone once fixed (`api::errors_state`): endpoints, commands and agents that fail to plan and definitions that break a pack rule (`pack_rule`, listed under the object `pack::ValidationError::subject` names — service, api_call, instance, script, command, skill, agent or endpoint; one that also fails to plan is listed for both; a space service or api_call a personal scope's instances borrow into its snapshot is the space's, never listed as personal) — both from `versioning::problems::scan`, the check an approval runs (#88) —, a definition the store failed on while it was checked skipped (`warn`, kind and slug only) and listed `check_failed`, and broken instances, per scope cached per generation — the space's `meta.space_definitions_generation`, a personal scope's `meta.definitions_generation`, so a personal write (`Writes::bump(conn, scope)`) never evicts the space's entry (#88) — (`ErrorStateCache`, `api::errors_state_cache`, `AppState::error_state`; single-flight per (scope, generation), a build with a `check_failed` item answered but not kept: the first request puts a `tokio::sync::OnceCell` in the map and builds into it outside the map's lock, concurrent ones await that build, a failed build leaves it empty for the next; planned one object at a time; the generation moves only on a live change — an approval's materialization or a personal write, never a pending space draft — so saving a draft re-plans nothing, and a slow build of an older generation never replaces a newer entry), enabled space hooks and schedules with stored `problems` (one query for both, `ErrorEventStore::broken_triggers`; a disabled one never fires — plugins install hooks disabled), runners not connected to the hub, `token_expired` when their token expired (pointing to the expiry report), or `protocol_refused` when their last `hello` was refused for its protocol (`runners.refused_protocol`/`refused_at`, m0029, recorded by `/runner/connect` for a known runner that is not connected — a repeat at the same protocol writes nothing, so `refused_at` is the first refusal — and cleared by an accepted `hello`, #88; the message names the side to upgrade, and a refusal at the server's own protocol is only offline) (a disabled k8s pool's row left out); **events**, read from the tables that record them and gone with them by `SY_RETENTION_DAYS` (`store::ErrorEventStore`: runs `failed`/`timed_out`/`interrupted`/`expired` — not `cancelled`, never a `test`-channel or draft run nor a run under one (excluded in SQL, matching `ix_runs_failed`'s predicate; nor a run of a session whose first run (the session's id) is one of those — `agent.test`'s, or one a test script's `agent()` started — however it is continued, the continuation keeping its sender's channel; a draft's session never continues) —; a run's cause is its run-level `errors[]` entry (`{kind, message}`, no `index`, `message` cut at 64 KiB, recorded for every failed run by `runtime::body::Body::run_level_error`: a script's failure kind or `output_schema_violation`/`write_not_marked`, a job's `exec.error_kind`, a cancel, the watchdog; a single api_call's own failure stays its item) before its first item error (`api::errors_cause::first_error`) —, firings `refused`/`missed`, deliveries `failed`/`refused` (the kinds and statuses in one place, `store::error_events_kind`); dated by when they failed — a run `COALESCE(finished_at, created_at)`, a delivery `COALESCE(finished_at, received_at)`, a firing `fired_at` (#88); filtered and counted per table in SQL over m0025's partial indexes (the runs and deliveries ones re-keyed on those expressions by m0028) (the fixed failed-status sets as literal SQL, so a generic prepared plan still proves the index predicate; a `status` facet narrows on top), a page one `UNION ALL` of the tables' keys ordered, offset and limited in Postgres, then its rows read by id — one page in memory however deep the offset; a failed hook or schedule run is listed both as its delivery/firing and as its run, and a failed nested child run sits beside its parent — `parent_run_id` tells them apart; `partial` outcomes are not listed; firings and deliveries are shown to `admin` and, per trigger, to the holder of its `hook.<slug>.review` / `schedule.<slug>.review` (`authz::error_triggers`, #88), filtered in SQL by the permitted slugs); both lists take the #64 contract (state with tags per kind, `api::errors_tags`), `count` is the nav badges `{kinds: {<kind>: {state, events}}, state, events}` — every badge kind (`store::ErrorTarget`: endpoint, script, command, agent, instance, hook, schedule, runner, service, api_call, skill) with zeros, a run counted on its `target_kind` (a method, `api_call`, and a nested endpoint's tool on `endpoint`; a script however started on its script), a firing on its schedule, a delivery on its hook, by grouped counts; `state`/`events` each the unfiltered list's total; the events list's `target` facet filters by the same kind — which refreshes on a write or when the tab comes back, with no polling; whose is `authz::lists_errors` (the caller's own personal items, the space's to an `admin`, never another user's) and, for runs, `authz::lists_error_runs` (the space's and the caller's own) narrowed by `access::run_visibility`), `/api/runs[/{id}[/cancel]]` (a run's detail carries `inputs`, #51; every list route — runs too — takes the #64 list contract, [`lists.md`](lists.md)), `GET /api/facets/{list}/{field}` (#80, `api::list_facets`: an open-valued facet's values with counts under the list's own parameters), `/api/changes[/{version}/{approve,reject,discard}]` (and `?apply=true` on any space write: save and approve at once without four eyes, `versioning::propose_and_apply`, `change_sets.applied_directly`), `/api/versions/{kind}/{slug}`, `/api/hooks[/{slug}[/secret|/deliveries[/{id}[/redeliver]]|/replay]]`, `/api/schedules[/preview|/{slug}[/firings|/run]]` (space-only, `admin` writes), `/api/plugins[/presets|/{slug}[/apply?dry_run=]]` (F5: members read, `admin` applies and uninstalls, `409 plugin_conflict`), `/api/tags[/{slug}]` (#53: the tag store — members read, `admin` writes at once, `409` on a taken slug; an update merges) and `PUT /api/object_tags/{kind}/{key}` (#53, `api::object_tags`: an object's tags, at once, by the object's own write rule; every listed kind, plugins and scope variables included)), embedded SPA. `/api/me` carries `can_apply`, `k8s` and `personal_runners` for the SPA's presentation rules. The admin API's (not `/api/v1`'s) extractor rejections — a body that does not deserialize, a bad path or query — answer `{"error": …}` like every other refusal (`api::rejection`), so a form shows serde's message. |
| `cli` | Local-process entry points, including everything an agent must never be able to do (`secrets status|rotate`, `plugin list|install` among them). |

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
| write | `editor`, `admin` — a draft only; external apps, authorizations, credentials: `admin` | owner | nobody |
| approve / reject a change set | `approver`, `admin` — session (UI) only | — | — |
| call an endpoint | `admin`, `approver`, `endpoint.<slug>.call`, a space token naming it | owner | nobody |
| review its runs | `admin`, `endpoint.<slug>.review` (also the child runs under them, O3) | owner | `admin` |
| manage a hook / schedule (F3, not versioned) | `admin` | owner | nobody |
| read its deliveries / firings / runs | `admin`, `hook.<slug>.review` / `schedule.<slug>.review` | owner | `admin` |
| cancel a run | its initiator (a user or a space token), `admin` | its initiator | `admin` |
| mint a space token | `admin` (session) | — | — |
| test-run | approved: `approver`, `admin`; a pending version: its author only (a draft run) | owner | nobody |

Claims match exactly (`endpoint.<slug>.call`, no wildcards; a near miss grants nothing). A refusal
on another user's object answers exactly like a missing one (`404`, MCP `-32001`); a space write by
a member is `403`. Runs are visible to their initiator, the owner of a personal run, `admin`, and —
for space runs — the holder of `review` on its endpoint or on any ancestor run's endpoint
(`runs.review_lineage`, O3); a space token sees only the runs it started. Nested endpoints (2d,
O2): whoever may call A calls the tools of a space B nested in approved space A, without a `call`
on B; a personal endpoint nesting a space one is gated on its owner's `call` (`PlannedTool::gate`),
filtered in one place, `EndpointPlan::visible_tools`, for `tools/list`, `tools/call`, `/api/v1` and
OpenAPI alike.

| Kind | Resolved from | Can reach |
|---|---|---|
| `Session` | the `sy_session` cookie, via `Caller`'s `FromRequestParts` impl | `/api/*` (the SPA's admin API) only — refused on `/api/v1/*` |
| `Oauth` | an OAuth 2.1 access token (`server::auth::authenticate_bearer`) | `/mcp*`, `/api/v1/*` — with the granting user's permissions; one bound by RFC 8707 `resource` to `/mcp/{slug}` reaches only that endpoint, never the control plane |
| `ServiceToken` | a bearer minted by `switchyard token mint` or `POST /api/tokens` | `/mcp*`, `/api/v1/*` — the owner's current permissions ∩ the token's endpoint grants, or (`control_plane: true`, never with grants — `422`; a legacy row with both stays restricted and is refused bare `/mcp`) the owner's full rights on everything; a **space token** (`--space`, `scope: space`, admin only: no owner, mandatory expiry) exactly its space endpoints, never the control plane, no delegation |
| `Cli` | running the `switchyard` binary directly | everything; a process that can run it already has full DB and key access |

| `IdpToken` | a raw access token of the login IdP (a JWT), validated against its JWKS — only with `SY_OIDC_ALLOWED_CLIENTS` set | `/mcp/{slug}`, `/api/v1/*` — the token's own claim, per request; never the control plane |

**Delegation** (identity §2, §4; roadmap 2b). A caller carries a `credential::Delegation`: a
session's grant (a test run from the UI), the MCP grant its OAuth token was issued on, or the raw
IdP token it presented — never anyone else's, and never a token from a grant, only a reference. A
service token and the CLI carry none, so a delegated instance fails `no_user_assertion` rather than
falling back to an app identity. Approving an MCP client as an OIDC user runs a separate OIDC round
(`prompt=none`, then interactive) that stores an `mcp` grant of that client; its OAuth tokens
point at it (`grant_id`), refresh it lazily (re-reading the claim) and die with it. A token issued
for `{base}/mcp/{slug}` (RFC 8707 `resource`) reaches only that endpoint (not the control plane),
and its consent screen describes only an endpoint the user may call; consents are remembered per
resource (`oauth_consents.resource`, m0014; unique per resource, m0015). Downstream tokens live in memory,
keyed (grant or raw token, subject, app, scope), until `exp − 60 s` (expired ones dropped on the
next insert); logout, revoke and `invalid_grant` purge them; a lookup checks the grant live.

**Triggers** (roadmap Fáze 3, [`approvals.md`](approvals.md#rozhodnutí-3)). A hook or schedule
starts an approved script as a package (no endpoint: `runs.endpoint_slug` NULL, `caller_kind`
`hook`/`schedule`). Triggers belong to the space alone (Fáze H: no scope columns, no personal
triggers, no trigger grant) and act as `Subject::SpaceTrigger` — no rights, no delegation. The
static check (no delegated instance reachable, arguments fit) refuses enabling (`422`); an approval that
breaks a trigger goes through and stores its `problems`, and every fire while broken is
`refused`. A hook delivery is retried only before its run's first `write`.

The cookie/bearer split is structural (design §2): `Caller`'s extractor never inspects
`Authorization`, and the bearer paths never read the cookie (`/api/v1/*` included). Tokens and
session cookies are 256-bit CSPRNG output stored as sha256; passwords get argon2id.

**The MCP control plane** (bare `/mcp`) writes the caller's personal space by default; `scope:
space` (`editor`/`admin`) proposes a draft, and nothing on it decides a change set. Its commands,
skills and agents (Fáze 12, `server::mcp::control::*`) call the `/api` handlers' own functions
(`*_visible`, `*_as`, `preview_as`, `test_as`), so the rights are identical; `*.test` waits
`wait_s` (≤ 100 s, `test_run::run_test_bounded`), then answers `{run_id, pending: true}` — a
session agent's at once `{session_id, run_id}`. `var.list` lists names; no tool writes a value.

**Versions and approval** (roadmap 2c, [`approvals.md`](approvals.md)). Live tables hold only the
approved state; a space change is a pending version (`versioning::propose`, at most one per
object, edited in place) that cascades re-pinned versions up to dependent instances, scripts and
endpoints. Connected pending versions form a change set, approved or rejected as a whole by the
hash the UI showed (`409` when it moved); approval materializes the set through the ordinary
stores in one transaction, validates the space (pack rules + a plan per space endpoint; `422`,
nothing written), and bumps the generation once. `SY_APPROVAL_FOUR_EYES` keeps a set's authors
from approving it. A test run over a pending version is a **draft run**: only the current
version's author, a plan built over the set inside a rolled-back transaction, and
`runtime::dispatch` refuses an unapproved instance (it, its service, its authorization or that
authorization's external app differs from the approved state) on an application authorization
(`unapproved_instance`; an approver/admin author may, O2), a never-approved authorization or
external app, and an
approved space instance the author could not call through an approved endpoint
(`draft_call_denied`, B1) — before anything is minted or sent.

## Data model

Definitions, each in one scope, plus identity, grants, tokens and audit.

| Entity | Holds |
|---|---|
| `service` | Base URL, origin allowlist, rate limit, default headers, timeouts, concurrency. A path on the base URL (`https://host/api/v1`) is a prefix every api_call's `path_template` is appended to; a query string or fragment is rejected at write time. |
| `api_call` | One operation of a service: method, path template, typed params, projection, read/write class, idempotency. |
| `external_app` | An OIDC client registration — **space-only** (Fáze H, `ck_external_apps_space_only`), and so are `app` (and reserved `oauth`) authorizations over one (`ck_authorizations_space_kinds`); a personal one is `403` (issuer, `client_id`, client auth `secret` or `federated`; `client_secret` sealed). `login` is reserved: the built-in app synthesised from `SY_OIDC_*`. Forge kinds and `private_key_jwt` are reserved values. |
| `authorization` | How a token is obtained: `delegated` (`obo` / `token_exchange` over `login`, holds nothing), `app` (`client_credentials` of an external app), `token` (a sealed value with expiry and `revoked_at`). `oauth` and `runner_login` are reserved. Header name and `{token}` template; a `token` may place it as a path prefix instead (`placement = path_prefix`, `/bot{token}`, F5/O3 — only the wire URL carries it). |
| `instance` | A service + an authorization (`NULL` = `none`) + requested scopes/audience + the human-set `bound_origin` (I5). Its *methods* are its service's api_calls. |
| `script` | A Rune composition, its `instances` manifest (`script_instances`), its `endpoints` manifest (`script_endpoints`, 2d), its `commands` manifest (`script_commands`, F4), its budgets, its mandatory `output_schema` (F10 m0012, mandatory since F11 m0013; `{}` accepts any value; a value that does not conform fails the run `output_schema_violation`, `runtime::body`), its declared `access` (#52, m0018: `read`|`write`, default `write`; a `read` script dispatches no write — `runtime::dispatch`, `child`, `script_command`, `script_agent`). |
| `command` (F4, F6, F7) | Shell lines a runner runs as a tool, space (versioned, `ObjectKind::Command`) or personal: `script` (`jsonb` lines), `runner_labels` (mandatory selector), `runner_image` (F9, m0011: a k8s Job's image, space only; an agent keeps it in `spec.runner.image`), `command_params` (with `pattern`; values become variables), static `env`, `vars` (F12, m0017: the scope variables' names), mandatory `max_duration_ms` / `queue_ttl_ms`, `max_output_bytes`; `setup` (`jsonb` steps, their instances in `command_setup_instances` for `RESTRICT`), the mandatory `output_schema` and `state` (`{read, write}` keys), `access` (#52, m0018: `read`|`write`, default `write`). |
| `skill`, `agent` (F7, m0009) | Versioned packages (`ObjectKind::Skill`, `::Agent`) whose whole definition is `spec` (`agent::spec`); an agent's skills, endpoints and setup instances are kept in `agent_skills` / `agent_endpoints` / `agent_setup_instances` for `RESTRICT`, a script's `agent()` manifest in `script_agents`. `runs` gain `cost_usd`, `agent_slug` and `agent_owner_id` (an agent run and its subtree; a personal agent's owner reads its tree, `agent.<slug>.read` only a space agent's) and `run_token_hash` (cleared when the run ends); `run_events.stream` gains `agent`. F8 (m0010): `agent_sessions` (id = the first run's; `phase` starting/working/waiting_input/ended, `ended_by`, `turns`, `cost_usd`, `cli_session_id`, `runner_id`, `definition_digest`, `started_by_script`, `resumable_until`), `agent_messages` (`seq`, author, `delivered_at`, `answered_turn`, `cost_usd`), `runs.session_id`, streams `chat` and `input`. |
| `agent memory` (#65, m0031) | `agent_memory_files` — one row per (agent slug, draft layer, file): masked `content` and its `h1` (`NULL` = a tombstone keeping the version), `version`, `conflict`, who wrote it; no FK to `agents` (a never-approved draft has none), `tg_agents_forget_memory` deletes an agent's live rows with it. `agent_memory_changes` — the log (kind `create|update|delete|conflict`, both sides masked, base version, the run or person, `acknowledged_by/at`, `before_live`: a layer's `before` read through to the live file, hidden from a layer-only reader; a run's consecutive unacknowledged rewrites of a file fold into one row); a layer's rows go with the layer, acknowledged live rows with `SY_RETENTION_DAYS`. Routes `server::api::agent_memory` (`/api/agents/{slug}/memory…`, `/api/memory/unread`), MCP `agent.memory.list|get`, Errors `StateKind::AgentMemory`. |
| `runner` (F6) | A registered runner (`m0008`): name, scope, `labels`, `token_hash` (sha256) + prefix, sliding `token_expires_at`, `pending_token_hash` until acked, `revoked_at`, `last_hello`; `kind` `daemon` or, once, `k8s` — the k8s pool's system row, space, no token (m0011, F9). Not versioned. A run's lease is `runs.runner_id` / `lease_id` / `lease_expires_at`; live output is `run_events` (masked lines); what the job was given is `runs.inputs` (#51, m0019; each setup step's `result` with a checkout's `commit` added from the runner's `setup` frame). |
| `endpoint` | What an agent sees: an explicit list of `endpoint_items` (whole instances, scripts, nested endpoints — 2d, `nested_endpoint_id`; commands — F4, `command_id`, under a `read` ceiling only one declared `read` (#52); skills — F7, `skill_id`, MCP prompts, never tools), aliases (a method, a script, a nested endpoint's tool or a command), budgets, a read/write ceiling that filters methods and nested endpoints' tools and refuses a script or command declared above it (#52). |
| `plugin` (F5) | An installed built-in plugin, space only (`ck_plugins_space_only`): `version`, the `manifest` YAML, non-secret `params`, `status` (`installed` / `uninstalling`). Provenance is `versions.source_plugin_id` (outside the hash, inherited), copied to the live rows' `source_plugin_id` (`RESTRICT`) on materialization; hooks carry it directly. |
| `scope_var` (F12) | A secret `NAME = value` of the space or one user's personal space (`scope_vars`, m0016): unique per scope (`NULLS NOT DISTINCT`), `value` sealed (AAD `scope_vars\0value\0<id>`), `updated_by`/`updated_at`; not versioned (space: `admin`; personal: owner). A command, an agent or a setup `run` step names the ones its process gets in `vars`; only that definition's own scope is read. A value under 8 bytes or a number is saved with a `warnings` entry: run output never masks it (#72). |
| `hook` (F3) | `POST /hooks/{slug}`: the target script (`script_id`, `SET NULL` on delete → broken), `verify` (jsonb preset document), sealed `secret` (AAD `hooks\0secret\0<id>`), limits (`max_payload_bytes`, `max_concurrent`, `max_pending`, `max_attempts`), `enabled`, stored `problems`, `source_plugin_id`; `verify.challenge` answers a verified URL handshake (F5/O2). Not versioned. `hook_deliveries`: the dispatcher's queue and history (`UNIQUE (hook_id, delivery_id)` = dedupe, plus the partial `UNIQUE (hook_id, body_sha256)` for a hook whose signature covers no timestamp — Rozhodnutí 3/O5; only allowlisted headers). `hook_seen_bodies (hook_id, body_sha256, first_seen)`: a purged delivery's body fingerprint, so retention does not reopen replay (Fáze H); a new secret clears it. |
| `tag` (#53, m0020, m0021) | The tag store (`tags`: unique `slug`, `name`, `description`, `color` `#rrggbb` or `NULL` = the UI's default) and `object_tags (kind, object_key, tag_id)`: which tags an object carries, keyed by its slug (a runner's and a token's by its canonical id, an installed plugin's by its name, a scope variable's `space:NAME` / `user:<owner>:NAME` — `model::var_key`; the path key `space:NAME` / `personal:NAME` is resolved by `api::object_tags_key`) with no foreign key to the object — a row trigger on each taggable table (`sy_forget_tags_by_slug|id`, `sy_forget_tags_of_var`) forgets a deleted object's rows, a deleted tag cascades, and a draft-only definition whose draft is withdrawn, discarded or rejected (or an api_call no pending service holds) is forgotten by `TagStore::forget_unbacked` — one statement over the objects the draft write or decision touched (a touched service sweeps api_calls too). `assign` serializes per object on an advisory lock and share-locks what backs the object (`store::tag_backing`), so an object deleted meanwhile answers `404` instead of keeping orphan tags. A tag update (`PUT /api/tags/{slug}`, MCP `tag.update`) merges: an omitted field stays, `null` clears it. Not versioned, outside every definition, version content, hash and pack; `versioning::content::same_content` ignores a pre-#53 content's `tags` wherever a write is skipped as unchanged. |
| `schedule` (F3) | Cron (5 fields) + IANA zone, target script, static `args`, `next_run_at` (set exactly while enabled), `problems`. `schedule_firings`: each due time once (`started` / `skipped` / `missed` / `refused` / `manual`). The API's firing and delivery rows add their run's `run_status` / `run_outcome` (`RunStore::states`, one query per page; `null` without a run). |

Tags are labels for orientation in the UI; they select nothing. Deleting an instance or script an
endpoint lists, an authorization an instance uses, or an external app an authorization uses is
refused (`RESTRICT`), naming the user — an endpoint never changes silently. Deleting a space
service never waits on users' personal instances over it: they are detached
(`instances.service_id` `ON DELETE SET NULL`) and **broken** — no methods, `resolve` keeps them in
`EndpointPlan::broken_instances`, a script's call fails `service_deleted`, the API reads
`broken: true` and their owner repairs or deletes them. Space instances never detach
(`ck_instances_space_service`); `ServiceStore::delete` deletes them with the service.

**Scope** (design §2): every definition and every `run` and `state_entries` row carries
`scope_kind` (`space` | `user`) and a nullable `owner_id`, kept consistent by a `CHECK`. Slugs are
`UNIQUE` per kind **across every scope** — no shadowing, and a pending space version holds its
slug against personal creates (`store::pending_slug`); endpoint slugs `agents`, `runs`, `openapi`
are reserved. `authz::scope_rules` decides references, enforced by the stores on write and again by
`resolve` over the rows it loads: the space never uses anything personal; a personal instance uses
only its owner's authorization (a space service is fine); an authorization uses an external app of
its own scope; endpoint items and script manifests stay in their own scope. A reference into another
user's personal space answers "not found". A space row is written only by approving its version:
every live definition row carries `version_id` and `CHECK ((scope_kind = 'user') = (version_id IS
NULL))`. `versions` (content, hash, status `pending|approved|superseded|rejected|discarded`,
tombstone, author, a sealed secret of a not-yet-approved object, `source_plugin_id`), `version_pins` and the audit
`change_sets` (with `applied_directly` for a save-and-approve, Fáze H) come from `m0005_versions`.

Identity: `users` (an OIDC identity *or* a dev password — `ck_users_one_login` —, the permission
snapshot, `disabled_at`), `grants` (sealed IdP refresh tokens: `session`, `mcp` — one per OAuth
client; the Fáze 3 `trigger` grant is gone since Fáze H), `sessions` (hashed cookies, bound to their grant; the hourly retention
sweep deletes an expired session together with its grant, `session` grants left with no session
after an hour, an `mcp` grant an hour after its last usable OAuth token (revoked, expired, or its family past the 30-day absolute lifetime), and an OAuth token family whole `SY_RETENTION_DAYS` after its last usable token — never row by row, so a family in use keeps its first row (the absolute lifetime) and its revoked rows (reuse detection); `ix_oauth_tokens_family`, m0027), `service_tokens` +
`service_token_endpoints`, and the OAuth AS's `oauth_*` tables (codes, tokens and remembered
consents point at their MCP grant). Single-use redemption, the family lock, the lock order, expiry at statement time, the absolute family lifetime refused before the burn (nothing minted, the family revoked), no grace window for a refresh retry, and client binding: [`identity.md`](identity.md#delegace-přes-vlastní-oauth-server) and `store::oauth_redeem`'s module doc. The schema is a squashed baseline (`m0001_identity`,
`m0002_definitions`, `m0003_endpoints`, `m0004_runs_state`, `m0005_versions`); Fáze 2 recreates the database, and
the sub-phases may edit the baseline until the first switchyard release.

**Secrets are sealed** (identity §8) through the `secret::SecretBackend` seam — today the local
`Keyring`: AES-256-GCM, keys from `SY_SECRET_KEYS` (`kid:base64,…`, the first active), stored as
`{kid, nonce, ct}` JSONB with AAD `(table, column, row id)` so a ciphertext cannot move rows. The
sealed columns (`authorizations.credential`, `external_apps.client_secret`, `grants.refresh_token`,
`hooks.secret`, `scope_vars.value`, `versions.sealed`) are `COMMENT … 'sealed'` and listed in
`store::sealed::SEALED_COLUMNS` (tested equal); `switchyard secrets status|rotate` counts and
rewraps them. No credential comes from the environment (`SY_CRED_*` is gone, 2b O3) except the login
IdP's client secret. A Vault/OpenBao Transit backend is optional later (`vault:` kids never clash).

I4 forbids a credential reaching a model-visible surface, not persistence, and a stored value is
write-only from every surface: the store reads it back only as a `secret::Secret` (no `Display`,
`Serialize` or `Deref`; its exits are a sensitive outgoing header, a token-request form and its own
column), the API reports `has_credential` / `has_client_secret`, the MCP control plane only lists
instance, authorization and scope variable metadata (`instance.list`, `authorization.list`,
`var.list`) and changes none of them, a pack carries no authorization, and a run's definition
snapshot records an instance only by its authorization's slug and kind. `script_instances` (and,
for `endpoint()`, `script_endpoints`) is I1's declarative half.

List-valued columns (`origin_allowlist`, `scopes`, `redirect_uris`) are **`JSONB`, not `TEXT[]`**:
SeaORM's Postgres arrays sit behind a feature flag, the schema is already JSONB-heavy, and these
lists are always read whole, never queried by element, so a real array's GIN index buys nothing.
Switching later needs a migration — the two are wire-incompatible.

`runs` (2d) is written when a run **starts**: `status` is its lifecycle (`running` →
`succeeded | failed | timed_out | cancelled | interrupted`; a command's run starts `queued`, goes
`dispatched` on a runner's lease and `running` with a new `deadline_at` once its process starts, or
ends `expired` / `interrupted`), `outcome` the finer result (`ok | partial | error | denied | budget_exceeded |
timeout`), `parent_run_id` the tree (a nested endpoint's tool: a parent run with `target_kind =
endpoint` and a child run with `channel = nested`; `endpoint()`: a child with `channel = script`),
`channel` (`mcp | http | test | cli | nested | script`), `initiator_token_id` (a space token),
`review_lineage` (the ancestors' space endpoints), `deadline_at` (the watchdog,
`SY_RUN_MAX_DURATION`) and `cancel_requested_at`; only terminal runs are swept by retention.
It stores a full `definition_snapshot` of what actually executed plus a `definition_digest`,
and (2c) `draft`, the `versions` (`"<kind>:<slug>"` → version id) of the space objects it ran on
and a draft run's `state_layer`. A personal definition is mutable, so the snapshot stays the
complete record; it carries the api_call/script, its params, its projection, the
service minus credentials, the instance (its authorization's slug and kind), and the folded
budgets. `runs.delegation`/`delegation_subject` record whose identity a delegated call used (the
subject, never a token), and each `run_calls` row its instance and authorization kind
(`delegated/obo`, `app/client_credentials`, `token`, `none`). Each entry in a run's `errors` array carries a stable `kind` (`http_status`, `budget_exceeded`,
and the rest) beside its human-readable message — the same tag a script sees on a failed
`api_many` item, built by one shared function so the two cannot describe the same failure
differently. Without it the log could only be filtered by matching prose.

`run_calls.seq` is the **input** index of a
fan-out, never the completion index — the ordering guarantee that survived I7's retirement.

**`state_entries`** (migration `m0004_runs_state`) is the script state store (design §5, *Stav*): one row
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
a pack. A **draft layer** (`layer`, a pending version id, 2c) lets a
draft run read through to the space's state while its writes and deletions (`tombstone` rows) stay
in the layer, across runs of the same version, until the version is decided — or until another
editor takes the draft over (#84): `VersionStore::update_pending` updates (so locks) the version
row and then empties the layer when the author changes, in the propose transaction. A layered
`StatePartition` carries a `DraftLayer` — the version and the author the operation was
authorized for (a draft run's `DraftPlanInfo::layer`, fixed when it starts) — and every read and
write of it (`StateStore::get`/`get_many`/`compare`/`list`/`row` through `StateStore::read` —
one statement, so a command's `state.read` (`get_many`) is one snapshot across its keys —, every
write, `apply_batch`) first runs `state_layers::layer_alive`: `FOR SHARE` on the version row,
still `pending` and still that author, else `StoreError::DraftLayerGone` — a script sees
`draft_layer_gone`, a draft command's `$SY_STATE` fails `draft_layer_gone` and writes nothing,
`/api/state` answers `404`. A `hash` write checks it (and a `cas` its guard) before the KDF too
(`StateStore::before_hashing`, unlocked — the write's locked check stays authoritative), so a
dead layer costs no argon2. Every decision drops the layer
in its transaction (`VersionStore::close` for approve/reject/discard, the `ON DELETE CASCADE` of
a withdrawn version), and `UserStore::delete` drops the layers of the user's pending versions
(`state_layers::drop_layers_of_author`) before `ON DELETE SET NULL` makes them authorless —
under the drafts lock, taken first (`version::lock_drafts`), then the versions' row locks, then
the delete as a statement of its own, whose snapshot sees an entry committed while it waited.
m0026 deleted, once, what decided drafts and deleted authors' drafts had left before #85: the
layers of versions no longer pending, and of authorless pending ones a draft run wrote to
(`runs.state_layer`) — a CLI proposal's authorless layer, which an `admin` edits, stays.
`update_pending` compares the new author with the one `versioning::Heads` read under the drafts
lock (`Head::stored_author`); heads read without that lock (`versioning::read`,
`load_set`) never reach it. No layer epoch: a run whose author takes the draft back after
another's takeover passes the check again and sees only its author's own writes since.
Lock order: that row lock, then the per-scope advisory lock, then the entries; a decision or a
takeover locks the row by its `UPDATE` (`FOR NO KEY UPDATE`, compatible with the entries'
foreign-key `FOR KEY SHARE`) before deleting the entries and never takes the advisory lock.

**People browse and edit state** (issue #81) through `/api/state` and the control plane's
`state.list|get|set|ttl|delete` (`server::api::script_state`, `script_state_views`, `script_state_args`,
`script_state_partitions`; `store::state_admin`, `state_layers`). A partition is named `space`, `personal` (the
caller's own) or `draft:<version id>`; `authz::can_read_state` / `can_write_state` decide it (space:
members read, `admin` writes; personal: the owner only, no `admin` read; a draft layer: the
draft's author and `admin` read and write — a draft run may store what it fetched with its
author's delegated credentials), a refused one answers like a missing one and is not listed. A `hash`
entry's value is never returned. Each edit goes through the script path's locked write
(`StateStore::write` / `delete_with`: the per-scope lock, the key limit, a fresh version a stale
`state_cas` loses to; a write that copies a read-through entry into a draft layer is a new key of
the layer) and appends its audit row to **`state_changes`** (m0024) in the same
transaction. An edit of a draft layer re-checks under the lock that its version is still pending
and still has the author it was authorized against (the partition's `DraftLayer`;
`state_layers::layer_alive`, `FOR SHARE` on the `versions` row, so the decision's
`VersionStore::close` or a new author's `update_pending` either waits for the edit and deletes
the layer with it, or makes the edit see the version decided or taken over and answer `404`); a person's delete of a key the layer does not see
writes no tombstone. `PUT` without `ttl_ms` keeps the expiry read under the same lock
(`StateTtl::Keep`); `PATCH` (MCP `state.ttl`) requires `ttl_ms`; `expected_version` on `PUT`,
`PATCH` and `DELETE` (a query parameter there) is checked under the lock (`409`); one check
(`script_state_args::check_expected`) lets only `PUT` take `0` (only if absent). The MCP tools
take the same argument types (`script_state_args`: the address plus the HTTP body), and a blank
`partition` is refused, never read as the space. An entry answers with `writable`. The audit row:
actor, partition (`scope_kind`, `owner_id`, `layer`), namespace, key, `op`
(`set`|`delete`|`ttl`), mode and new version, never the value; no foreign keys (the record outlives
the user and the version), purged after `SY_RETENTION_DAYS` (its own retention step).

## Replaceable layers and contracts

Each layer below sits behind one interface so its implementation can be swapped without touching
the rest (design §11). The right-hand column is what the code has today; later roadmap phases fill
in the rest behind the same interface, never by widening it.

| Layer | Interface | Today | Replaceable by |
|---|---|---|---|
| job execution | `exec::JobExecutor` (`execute(job, started)`; queue in the backend; cancel = drop); the k8s API behind `k8s::api::K8sApi` | `exec::RunnerExecutor` (server → runner, F6; the k8s pool is a runner of its hub whose leases become Jobs, `k8s::pool`, F9), `exec::LocalExecutor` (the daemon's and the Job's setup steps and main process via the `__exec` shim); `k8s::rest::RestK8s` | other clusters' job APIs |
| agent | `agent::runtime::AgentRuntime` (`prepare`, `observe` → turn + chat items, `input_line`, `report`; in the daemon) | `ClaudeCode` | other CLIs (Codex, …) |
| scripts | `script::ScriptEngine` + host API (`api`, `endpoint`, `command`, `agent*`, `state_*`, `event`) | `RuneEngine` behind `script::bindings` (`api` / `api_many` / `api_try(instance, method, args)`, `endpoint(name, tool, args)`, `command(slug, args)`, `agent(name, args)`, `agent_status(id)`, `agent_send(id, text)`, `state_*`); the golden probe pins the surface | any other engine |
| crypto | `secret::SecretBackend` | the local keyring (AES-256-GCM, `SY_SECRET_KEYS`) | Vault/OpenBao Transit (optional, later) |
| token acquisition | concrete `credential::exchange::OAuthTokenEndpoint` (Fáze H: a trait returns with a second source) | the OAuth token endpoint (OBO, RFC 8693, client credentials) | GitHub App installation tokens, more flows |
| the caller's token | `credential::SubjectTokens` | session and MCP grants (`server::grant::GrantSubjectTokens`) | other grant sources |
| IdP token validation | concrete `credential::jwks::JwksValidator` (Fáze H) | the login IdP's JWKS | other IdPs |
| authorization | authorization kind | `delegated`, `app`, `token` (`runtime::credentials`) | `oauth`, `runner_login`, `app_installation` |
| inputs | hook, cron, MCP, HTTP API, message channels | MCP (`server::mcp`), the endpoint HTTP API (`server::api::v1`), the session-only admin API (`server::api`), hooks and schedules (`server::triggers`, concrete in-process tasks — no trait) | more channels and plugins |

The principle (design §11): a critical part sits behind one trait per real seam, with one
implementation today — no speculative generic layers.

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

`plan.md`'s **I8 — versioned, immutable definitions — holds for the shared space** (roadmap 2c):
an approved version never changes, a change is a pending version pinned to its dependencies'
versions, and a run records the versions it ran on. A personal space has no versions — its
definitions are mutable and last-write-wins, and the run's snapshot is their record.

## Deliberate non-obvious choices

- **`POST /mcp/{endpoint}`**, with bare `/mcp` resolving to the configured default. `endpoint` is a
  first-class entity; a single fixed path would give it no transport.
- **Login and OAuth consent are server-rendered**, not SPA views, so the auth flow does not depend
  on `web/dist` holding a real bundle — which it does not on a fresh clone or in CI.
- **The CSP is `default-src 'self'`** with no `'unsafe-inline'`: the auth pages link
  `/static/auth.css`, and the SPA shell alone adds a per-response `style-src` nonce for
  CodeMirror's `<style>` (#59, [`web.md`](web.md)).
- **Every list filters, sorts and pages on the server** (#64): one contract for `/api`, `/api/v1` and MCP `*.list` (`q`, `tag` + `tag_mode`, `scope`, `version`, field facets, `sort`/`order`, `offset`/`limit` ≤ 500) answering `{items, total, offset, limit}` — `api::list_query` / `api::list_page`, applied only to rows the caller may read; runs in SQL, the space-overlaid lists in memory, tags in SQL everywhere; per-list facets and sort fields, exemptions (`/api/expiring`, deliveries, sessions) — [`lists.md`](lists.md). An open-valued facet's values across the whole list, with counts, after visibility and the other filters (#80): `GET /api/facets/{list}/{field}`, `GET /api/v1/facets/runs/{field}`, MCP `list.facets` — `api::list_facets`; every list's contract rendered as `web/src/api/listMeta.json` for the SPA, a unit test keeping the two equal (`api::list_meta` over the one table of lists `api::list_index`, `LIST_META=overwrite`). **The SPA** (`web/`): how its lists stay fresh, how it shows and edits data, and its tags and list filters (#53) — [`web.md`](web.md).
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
