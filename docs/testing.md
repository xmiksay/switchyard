# switchyard — tests

How the test suite is laid out and which shared worlds exist. `make test-unit` runs the crate's
unit tests (no database), `make test-int [TEST=<module>]` the integration tests, `make test-ui`
the SPA's; `make verify` runs all of them after the linters.

## Layout

- **Tests:** `Config::for_tests()` (with `password_login: true`, unlike production),
  `Stores::for_tests(db)` and `Keyring::for_tests()` (a public key, `secret::TEST_SECRET_KEYS`). Test users are local password users with an explicit perms
  list (`ScratchDb::create_user_with`); the OIDC flow runs against `tests/it/oidc_support/idp.rs`
  (+ `idp_grants.rs`: RS256 access tokens, `/jwks`, `/authorize`, OBO / token exchange / client
  credentials); `tests/it/delegation_support` drives the OAuth dance and delegated test runs.
  `TEST_DATABASE_URL` (e.g. `postgres://switchyard:switchyard@localhost:5432/switchyard`) is
  **required**: `make test-int` refuses to start without it and `ScratchDb::create` fails. The
  harness needs **Postgres 14 or newer** (the owner session sets `idle_session_timeout`; CI runs
  18).
  Integration tests are **one binary**, `tests/it` (`main.rs` declares every module; shared
  helpers are `crate::common`, `crate::fixture`, `crate::*_support`), plus `tests/compile_fail.rs`
  (trybuild) and `tests/http_upstream.rs` (sets the process-global `HTTP_PROXY`). `make test-int
  TEST=<module>` runs one module. Each scratch database is a copy of a migrated template
  `switchyard_tpl_<hash of src/migration>` (`tests/it/common/template.rs`).
- **Test databases clean up after themselves** (#34; `src/store/test_support/scratch.rs` and
  `scratch_owner.rs`, shared by the crate's unit tests and `tests/it/common` through `#[path]`).
  A scratch database is named `switchyard_test_<owner>_<uuid>` (`switchyard_store_test_…` for
  the unit tests), `<owner>` the process's random key (8 lowercase hex digits, the uuid 32, a
  template's fingerprint 16 — a name of any other shape or case is never the harness's and no
  sweep touches it; `scratch::is_lower_hex` is the one check): before it creates anything, a test
  process takes the session advisory lock `(owner class, owner)` on the `postgres` database and
  holds it until it exits, on one raw connection (never a pool, which would reconnect without
  the lock) with `statement_timeout`, `lock_timeout`, `idle_session_timeout` and
  `idle_in_transaction_session_timeout` off. A watchdog checks the lock every second and
  **aborts the test process** if the session no longer holds it, the connection is gone (a
  terminated backend, a reset socket) or a check hangs for 60 s (a half-open socket; generous so
  a loaded machine's slow reply never aborts a healthy run); any other failed check is logged and
  retried: another
  run's sweep could otherwise drop its live databases. A `scratch::Guard` owns each database from right after its `CREATE DATABASE`, so
  a failed connect or migration drops it too; `ScratchDb::teardown()` is the preferred end, and
  `Drop` (also while a panicking test unwinds) drops it on a thread with its own runtime — after
  waiting up to 200 ms for the test's pool to close, which it usually cannot (its sockets belong
  to the runtime blocked in `Drop`), so each test that skips `teardown()` costs about 200 ms. What a
  killed run left behind is swept, on a background thread, once the next process creates its
  first scratch database: a database is dropped only when its owner lock can be taken — its
  process is gone — **and** no client is connected to it (then without `FORCE`), so a concurrent
  run (`make test`'s lib tests and `it`, another checkout) is not touched. The one exception is a
  live run whose owner session is lost: a sweep may then drop a database it is not connected to
  at that moment, and that run aborts within about a second. Likewise a process holds its
  template's use lock shared, and a stale template (another fingerprint) is dropped only when
  nobody holds it. The stale-template sweep runs inside the process's first `template::name()`
  under the global template build lock, so another process building or finding its template
  waits for it to finish — also another checkout's template, deliberately: it is cheap to rebuild, and
  that checkout's next run does so. Only templates carrying the comment
  `switchyard-test-template:v2` are ever swept: a template built before that marker may be cloned
  by older code that takes no use lock. Older code may clone a marked template of its own
  fingerprint as well, so **no stale template is swept while any legacy scratch database exists**
  (`switchyard_test_<32 hex>`, no owner: what such a run creates and leaves behind; the unit
  tests' `switchyard_store_test_<32 hex>` does not count, as that code never cloned a template);
  the run logs a note instead. Run `make test-db-clean` once after #34 lands, when no test run is
  active. What remains open is an older-code run that has no scratch database at the moment of a
  sweep — before its first clone, or between two clones once the previous one was dropped: its
  template may be swept, and its next clone fails (that run errors; no data is lost). A drop that
  fails after the template was unmarked (`IS_TEMPLATE false`; a clone in flight blocks it) marks
  it a template again. The harness's notes and warnings go
  straight to stderr (`scratch::note`), not through `eprintln!`, which test capture would hide.
  Unmarked templates and names without an
  owner (before #34, `api2mcp_*`) are left to `make test-db-clean`,
  which drops every test database including a live run's — run it only when no test run is
  active. Advisory locks are per session, so `TEST_DATABASE_URL` must reach Postgres directly
  (or through a session-mode pooler), never a transaction-mode pooler.
- **Measured (Fáze H, warm build, same machine, `CARGO_BUILD_JOBS=4`):** `make test-int` took
  572 s on master before the merge into one binary (103 test binaries) and 155 s after it
  (`it` 433 tests + `http_upstream` + `compile_fail`).

## Shared worlds

- **F5 tests share `tests/it/plugin_support`** (the test-only plugin `tests/fixtures/plugins/example`,
  applied outside the catalog). A normalizer takes the event as JSON text (no `object` params).
- **Command tests share `tests/it/command_support`** (2d world + `tok-inst`, commands `echo-tok` /
  `fail` / `sleepy` on label `test`, endpoint `cmds`, script `uses-cmd`): `world_runner` serves the
  router on a loopback port (lease TTL 1 s) and runs the **real** daemon as a task (shim
  `CARGO_BIN_EXE_switchyard`); `command_support::raw` drives the protocol by hand; tests call
  `server::runners::supervisor::sweep` inline.
- **k8s tests share `tests/it/k8s_support`** (F9): the command world without a daemon, served
  with the k8s pool over `FakeK8s` (no cluster: its "pod" is `runner::daemon::job_mode::run` as a
  task with the token from the Secret; knobs `never_starts`, `fail_create`, `pod_dies_after`;
  every call recorded) and commands on endpoint `boxes`. `k8s_kind` runs against a real `kind`
  cluster only through `make test-kind` (`#[ignore]`, not in CI).
- **Forge tests share `tests/it/forge_support`** (F10): a built-in plugin installed with a token,
  an example pack from `examples/forge/` imported and approved, its hook enabled
  (`max_concurrent: 1`) and deliveries processed inline (`handled`); `forge_support::gitlab` is a
  fake GitLab on loopback (the notes API, recorded with the `PRIVATE-TOKEN` it got, and the
  dumb-HTTP repository `grp/app` behind `oauth2:<token>`) plus the pack adapted to the `test`
  runner and the fake CLI, which calls `mcpjson:<endpoint>/<tool>/<base64 JSON>` from a session
  message and dumps its env to `env-dump.txt`.
- **Agent memory tests (#65) share `tests/it/memory_support`** (a minimal agent spec, writes through
  `MemoryStore` as a run or a person, row counts); the runner side (`agent_memory_e2e`,
  `k8s_agents`) drives the fake CLI's memory verbs from the prompt or a session message:
  `memwrite:<file>/<base64 content>` (through a temporary file and a rename), `memdel:<file>`,
  `memwait:<ms>`, `memwrite-index`, `memshow:<file>` and `memrefused` (prints `.refused`); its
  stderr names the memory directory, `MEMORY.md` and `.claude/CLAUDE.md` (one-lined, `|` for a
  newline) and `CLAUDE_CODE_DISABLE_AUTO_MEMORY`. A stopped session run keeps only its live
  stderr lines (`agent_support::stream_lines(.., "stderr")`), not `exec.stderr`.
- **Every route has a row in `tests/it/route_table.rs`** (method, path, and why it is public if
  it is): `route_authz` checks the table equals the `.route("…")` paths under `src/server` and
  walks it as an anonymous caller (`401`, `WWW-Authenticate` on bearer surfaces), a service token
  on `/api` (`401`) and a member on another member's objects (`404`).
- **F3 tests share `tests/it/trigger_support`** (the 2d world plus endpoint `w` and scripts `echo`,
  `read-fail`, `write-fail`, `child-write-fail`, `slow`, `needs-n`); `dispatcher::drain` and
  `scheduler::tick(state, now)` drive the loops inline, without the background tasks.
- **2d tests share `tests/it/nested_support`** (a space with endpoints `a` nesting `b`, script `via-b`
  calling `endpoint("b", ..)`, a slow upstream) — `world(&[("SY_RUN_MAX_DURATION", "1")])` overrides
  config.
