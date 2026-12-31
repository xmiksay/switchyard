# Scripting reference

A **script** is a [Rune](https://rune-rs.github.io/) program that composes several `api_call`s
into one model-usable answer, and can keep small pieces of state between runs. This is the
reference for writing one: every script-callable function, grouped by purpose, with its signature
and an example. It is written from `src/script/**`; if the two ever disagree, the code wins.
The function list is pinned by `src/script/engine_probe.golden`, which
`engine::tests::registered_functions_match_the_committed_golden_file` compares against — the test
that tells you if this page and the engine drift apart. Rune is pinned (`rune = "=0.14.2"`).

## What a script is, mechanically

A script is Rune source stored as plain text (`model::ScriptDef::source`) and compiled in Rune's
**script mode**: the whole text is the body of one function, so there is no `fn main` to write
and its last expression is the result. It is exposed as an MCP tool exactly like an `api_call`. It
declares:

- **`params`** — the same `Param` shape an `api_call` uses (name, type, required, default, enum
  values), except every script param's location is `Local`: it becomes a **local variable** of the
  script and never lands in an HTTP request.

  **Every declared param is always defined.** An optional param the caller omitted, with no
  `default`, is `()` (unit). Rune cannot compare `()` to a string or number with `==`, so test for
  "omitted" with a pattern:

  ```rune
  // params: project_id (required), labels (string_array, optional, no default)
  let body = #{ name: "x" };
  match labels { () => (), l => { body.labels = l; } };  // omitted: leave labels untouched
  ```

  A typo is still caught: `labesl` is not a declared param, so it fails compilation. A param name
  must be a plain identifier (`[A-Za-z_][A-Za-z0-9_]*`).

  An MCP caller of the script must **omit** an optional param to leave it out — sending an
  explicit `null` is a type error (`args`), exactly as it is for an api_call's params.
- **`instances`** — the manifest: the instances a script may name in `api(instance, method, ...)`
  (roadmap 2b). A *method* is the slug of an api_call of the instance's service; the instance's
  authorization decides which credential goes out (a stored token, a client-credentials token,
  or — delegated — the caller's own identity). This is I1's declarative half: a script can only
  ever reach the methods of the instances in its manifest, as planned under the endpoint that
  exposes it — a method above that endpoint's write ceiling is not reachable either
  (`EndpointPlan::script_instances`, `PlannedInstance::methods`). Manifest instances need not be
  tools of the endpoint (definer rights), but they are in the script's own scope.
- **`access`** — `read` or `write` (absent: `write`; issue #52): the author's declaration, which
  the approver checks against the Rune and which is in the version hash. An endpoint with a
  `read` write ceiling lists only a `read` script (refused on save and approval otherwise), a
  `read` script may not name `agents` (an agent is always a write) nor a `commands` entry declared
  `write` (both refused on save and approval), and a **run of a `read`
  script dispatches no write**: `api()` of a `write` method, `command()` of a `write` command,
  `endpoint()` to a `write` tool, any `agent()` / `agent_send()` fail `not_declared` — the same
  kind as a method above the endpoint's ceiling. `state_*` is not a write. A hook or schedule
  runs its script as a package with no ceiling, so a trigger may run a `write` script. The MCP
  tool's `annotations.readOnlyHint` is the declaration.
- **`endpoints`** / **`commands`** — the second and third manifests (2d, Fáze 4): what
  `endpoint(name, tool, ...)` and `command(slug, args)` may name (`EndpointPlan::script_endpoints`,
  `script_commands`). A space script names space endpoints; a personal one also its owner's, or
  space ones (checked on the owner's `call` each time). A command is always one of the script's
  own scope (a personal script names its owner's personal commands).
- **`budgets`** — a script's own `max_calls`/`max_bytes`/`wall_clock`/`max_pages`/
  `max_concurrency`, folded with its endpoint's via `Budgets::fold` (element-wise `min`), so a
  script can only *narrow* what its endpoint allows (I6).
- **`output_schema`** (mandatory since Fáze 11; `{}` accepts any value) — a JSON Schema (draft
  2020-12, local `$ref` only, at most 64 KiB; checked on save) the script's value must conform to.
  A value that does not fails the run with `output_schema_violation` (the error and the test run's
  `failure`), whoever called it — MCP, `/api/v1`, a hook, `endpoint()`. An object schema is the
  tool's MCP `outputSchema`, and its result carries `structuredContent`. A script without one
  does not parse (API `422`, pack import and plugin manifests alike).

### Errors are values: `Result` and `?`

Rune has no `try`/`catch`. Everything that can fail for a reason a script may want to handle
returns a Rune `Result`: `Ok(value)` or `Err(error)`. Handle it with `match`, or propagate it with
`?`. A script whose top level ends in `Err(e)` — usually via `?` — fails with kind `runtime` and
`e`'s message; a top-level `Ok(v)` is unwrapped to `v`.

```rune
let item = api("crm", "get-item", #{ id: "3" }).await?;        // propagate: the run fails
let maybe = match api("crm", "get-item", #{ id: "4" }).await { // handle it here
    Ok(v) => v,
    Err(e) => match e.status { 404 => (), _ => return Err(e) },
};
```

A **VM error** — a type error, a missing object field, `panic!`, a limit — cannot be intercepted
by the script at all; it ends the run with its line and column.

### Rune gotchas coming from Rhai

- Host calls are `async`: `api(..)` without `.await` is a future, not a value.
- `()` does not compare with `==` against other types — use `match x { () => .., v => .. }`.
- A block expression used as a statement (`match`, `if`) needs a `;` when the next line starts
  with `[` or `(`, or the parser reads it as an index or a call on the block's value.
- A missing object field is a VM error (`obj.missing`); use `obj.get("k")` for an `Option`.
- A closure whose block body has statements returns `()` (Rune 0.14): `|a| { let x = a; x }` is
  `()`. Use an expression closure (`|o, k| match o { .. }`) or a `fn` item
  (`fn names(list) { let out = []; …; out }`), which the plugin normalizers do.
- `!(a || b)` with a variable `a` writes the result into `a` (Rune 0.14): after
  `if !(mentioned || assigned) { … }` `mentioned` may be `true`. Write `!a && !b`.
- A string passed to a host function (`state_set(ns, key, …)`, `agent_send(id, …)`) is moved;
  using it afterwards fails `Cannot take`. Pass `key.clone()` when you need it again.

## Calling APIs: `api`, `api_many`, `api_try`

These are the **only** functions that reach HTTP, and even they do not do so directly: each
marshals its arguments to JSON, sends them across a channel to the run's task, and awaits the
reply. I1 is enforced on that side, in `runtime::dispatch::resolve` — the same place every other
caller's call is resolved. All three are `async`: write `.await`.

### `api(instance, method, args)` — one call, `Err` on failure

```rune
let item = api("crm", "get-item", #{ id: "3" }).await?;
```

- `instance` — an instance in this script's `instances` manifest.
- `method` — the slug of an api_call of that instance's service.
- `args` — an object (`#{...}`) of the target api_call's own parameters. A `()` value for a param
  the caller may leave out — an **optional** one, or any param with a `default` — means "omitted":
  the key is dropped before validation, so the `default` (if any) applies. That lets a script
  forward its own possibly-omitted params without a cleanup pass:
  `api("crm", "update-item", #{ id: id, labels: labels }).await?`. A `()` for a **required** param is still an
  `args` error, and so is a key the api_call does not declare. The same holds for `api_many` and
  `api_try`. (A direct MCP caller's explicit `null` is still a type error.)
- `Ok(value)` — the api_call's projected value. `Err(error)` — the
  [error object](#the-per-item-result-shape), for a refused call or a failed request.

### `api_many(instance, method, args_list)` — a batch

```rune
let results = api_many("crm", "get-item", [#{ id: "1" }, #{ id: "2" }, #{ id: "3" }]).await?;
```

- `args_list` — an array of argument objects, sent as **one batch** through the shared
  budget/concurrency machinery (`runtime::partial::run_batch`), so the calls share one budget
  reservation and run concurrently under the endpoint's `max_concurrency`.
- `Ok(array)` of exactly `args_list.len()` per-item results, always in **input order** regardless
  of completion order. A failed item is a result with `ok: false`, not an `Err`.
- Capped at 500 items (`script::bridge::MAX_BATCH`); a bigger batch is `Err` with
  `kind: "batch_too_large"` and nothing in it is attempted.

### `api_try(instance, method, args)` — one call, failure inline

```rune
let r = api_try("crm", "get-item", #{ id: "999" }).await?;
if r.ok { r.value } else { r.error.kind }
```

`Ok` of the single per-item result `api_many` would have put at index 0. Use it to branch on a
failure without a `match`.

**`Err` from `api_try`/`api_many`** happens only for a script-authoring bug: an instance or
method that is not declared (`not_declared`), a name that is not an api_call (`not_an_api_call`), an oversized batch,
or arguments that are not JSON-representable (`invalid_argument`).

### The per-item result shape

Every element `api_many` returns, and everything `api_try` returns:

```json
{ "ok": true,  "index": 0, "value": <the projected result> }
{ "ok": false, "index": 1, "error": { "kind": "http_status", "message": "...", "status": 404, "reason": "Not Found", "detail": "..." } }
```

- **`ok`** — whether this item succeeded. **`index`** — its position in the input list.
- **`value`** — present iff `ok`. Reading `.value` on a failed item is a VM error (a missing
  field), which forces checking `ok` first.
- **`error`** — present iff not `ok`: an **object** always carrying `kind`, `message` and `status`
  (plus extra fields for some kinds). `status` is the upstream's HTTP status when a response came
  back, `()` otherwise. `message` is redacted; no credential or URL userinfo reaches it (I4). The
  same object is what `api()` returns as `Err`, what a run's `errors[]` records, and what
  `POST /api/scripts/{slug}/test` returns per call — built in one place (`runtime::error_object`).

  | `kind` | Meaning |
  |---|---|
  | `not_declared` | The instance is not in the manifest, or it has no such method under this endpoint's write ceiling, or the method is a `write` and the script is declared `read` — I1 refusing before HTTP. `Err` from all three functions. |
  | `not_an_api_call` | The name resolves to a script, not an api_call. |
  | `service_deleted` | The manifest instance is broken: an admin deleted the space service under this personal instance (roadmap 2b). Any method; no request is made. The owner repairs or deletes the instance. |
  | `no_user_assertion` | A delegated instance called without a user (a service token, the CLI) — never falls back to an app identity. |
  | `delegation_expired` | The caller's delegation ended (signed out, MCP grant revoked, `invalid_grant`). |
  | `interaction_required` | The IdP wants the user back (MFA, Conditional Access); carries `claims`. |
  | `consent_required` | The IdP has no consent for the scope; carries `app` and `scope`. |
  | `authorization_expired` / `authorization_revoked` / `authorization_missing_credential` | The instance's authorization cannot be used. |
  | `login_not_configured` / `transient` | No login IdP for a delegated flow; a token endpoint failed. |
  | `batch_too_large` | An `api_many` batch over `MAX_BATCH`; nothing attempted. |
  | `invalid_argument` | Arguments that cannot become JSON, or `api_many` given a non-array. |
  | `args` | The arguments failed `schema::bind_args` — a required param missing, a type mismatch, an unknown key, a value outside `enum_values`. |
  | `bind` | The bound arguments could not be assembled into a request (I3's containment check, a header outside the allowlist, ...). |
  | `send` | This request's own transport failure: DNS/SSRF refusal, connection failure, its own timeout, or its own pagination page-cap trip. |
  | `client` | Building the upstream HTTP client for this service failed. |
  | `http_status` | A non-2xx response. Carries `status`, `reason` and a redacted, truncated `detail` of the upstream's error body. |
  | `response_not_json` | The body did not parse as JSON. |
  | `projection` | The declared projection failed against the actual response. |
  | `budget_exceeded` | Never attempted (the batch's call reservation was refused) or excluded by the post-hoc bytes/pages commit. Carries `axis` (`calls`, `bytes`, `wall_clock`, `pages`). |

A run's `errors[]` holds one such object per failed call (with its `index`) and, when the run
itself failed for its own reason, one **run-level** entry `{kind, message}` without `index`:
`kind` is the script's failure kind (`runtime`, …, `output_schema_violation`, `write_not_marked`),
a job's `exec.error_kind`, or `null`; `message` is what the caller saw, cut at 64 KiB
(`… (truncated)`). A run whose one api_call failed records only that item
(`runtime::body::Body::run_level_error`); the Errors section names the run-level entry as the cause.

## Calling endpoints and commands

`endpoint("crm", "fetch-item", #{ id: id }).await?` calls a tool of an endpoint in the script's
`endpoints` manifest (under its ceiling, aliases and limits; from a `read` script only a `read`
tool); `command("dig", #{ name: h })`
runs a runner process of its `commands` manifest; `agent(name, args)` / `agent_status(id)` start
and read a detached agent run, `agent_send(id, text)` writes into a session the script started ([`scripting_endpoint.md`](scripting_endpoint.md),
[`scripting_commands.md`](scripting_commands.md), [`scripting_agents.md`](scripting_agents.md)).

## Triggers: `event()`

`event()` returns the hook delivery or schedule firing that started the run (`()` otherwise); a
hook delivery is retried only before the run's first `write` — `state_*` does not count. See
[`scripting_triggers.md`](scripting_triggers.md) for its shape and idempotence.

## State: `state_get`, `state_set`, `state_delete`, `state_compare`, `state_cas`

A key-value store that keeps values between runs — processed ids, an agent run (or session) id to poll
later, a PIN to verify. An entry is addressed by **namespace + key** and belongs to the **scope**
of the endpoint the script runs on — the shared space, or one user's personal space; a script
cannot name another scope's state, and within one scope every script reads and writes freely. All
five are `async` and return a `Result`.

| Function | `Ok` value |
|---|---|
| `state_get(ns, key)` | `#{value, version}`, or `()` when the key is missing or expired. A `hash` entry is `Err` `hash_not_readable`. |
| `state_set(ns, key, value, opts)` | The entry's new version (an integer). |
| `state_delete(ns, key)` | `true` when a live entry was removed. |
| `state_compare(ns, key, candidate)` | `true` iff `candidate` matches a `hash` entry; `false` when it does not or the key is missing/expired. A `value` entry is `Err` `not_hash`. |
| `state_cas(ns, key, expected_version, value, opts)` | `true` when written. Writes only if the live entry's version equals `expected_version`; **`0` means "create only if the key does not exist"**. |

`opts` is an object, `#{}` for the defaults:

- **`mode`** — `"value"` (default): any JSON-representable value, readable. `"hash"`: the value
  must be a string; only its argon2id hash is stored, and it can only be compared, never read back.
  Use it for passwords and PINs.
- **`ttl`** — whole seconds, or a `Span` (`hours(1)`). An expired entry is invisible to every
  operation (and counts as absent for `state_cas(.., 0, ..)`) until the retention sweep deletes it.

Every write gives the entry a new, larger version, so two runs of the same trigger cannot silently
overwrite each other. Versions are not contiguous: always pass the `version` you read from
`state_get` (or `0` to create), never compute one.

```rune
let seen = state_get("github", "processed").await?;
let (ids, version) = match seen { () => ([], 0), s => (s.value, s.version) };
ids.push(event_id);
if !state_cas("github", "processed", version, ids, #{ttl: days(7)}).await? {
    return Err("lost a race with another run; retry");
}
```

**Limits.** Each `state_*` call counts as one call against the run's `max_calls` budget (I6).
`SY_STATE_MAX_VALUE_BYTES` (default 65536) caps a value's JSON encoding, `SY_STATE_MAX_KEYS`
(default 10000) caps live keys per scope, and `SY_STATE_MAX_COMPARES` (default 10) caps argon2id
operations per run — every `state_compare` and every `"hash"`-mode `state_set` / `state_cas`. Namespaces and keys are 1–256
bytes. A refusal is an `Err` with one of these kinds: `invalid_argument`, `value_too_large`,
`key_limit`, `compare_limit`, `budget_exceeded`, `hash_not_readable`, `not_hash`,
`draft_layer_gone` (a draft run whose draft was decided or taken over by another author since it
started, #84), `state_unavailable` (no database behind the run — unit tests only), `internal`.

State is data, not a definition: it is neither versioned nor part of a pack.

### Browsing and editing state (issue #81)

A person reads and fixes what scripts stored through `/api/state` (the SPA's session) and the MCP
control plane's `state.list` / `state.get` / `state.set` / `state.ttl` / `state.delete`, with the
same rights:

| Partition (`partition=`) | Who reads | Who changes |
|---|---|---|
| `space` (default) | every `member` | `admin` |
| `personal` — the caller's own | its owner | its owner |
| `draft:<version id>` — a pending version's draft layer | the draft's author, `admin` | the draft's author, `admin` |

A draft layer is not readable by every member who reads the draft: a draft run may store what it
fetched with its author's delegated credentials. A draft written from the CLI (no author) is
`admin`'s alone; other members' draft layers are not listed in the partitions either. A draft
layer does not change hands with its draft (#84): when another editor edits a pending version in
place and so becomes its author, the layer is emptied in the same transaction (not audited in
`state_changes`, like a layer that dies with its decision) — the new author's draft runs start
from an empty layer reading through to the space. The author editing their own draft again, or a
cascade re-pinning it, keeps the layer. A draft run still going when its draft is taken over (or
decided) loses the layer: its `state_*` calls fail with `Err(#{kind: "draft_layer_gone", ..})`,
reads included, and a draft command's `$SY_STATE` is not applied (its run fails
`draft_layer_gone`) — nothing it fetched reaches the new author. The check is "the draft is still
pending and its author is still the one the run started for", not a layer epoch: if A's run is
still going when B takes the draft over and A then takes it back, the run passes the check again
— but B's takeover and A's return each emptied the layer, so it sees only what A wrote since,
never anything of B's (#85). Every decision — approve, reject, discard, withdraw — deletes the
layer's rows in the decision's own transaction, and deleting a user deletes the layers of the
drafts they authored (the drafts stay, authorless).
Nobody names another user's personal partition — an `admin` does not read it either; a partition
the caller may not read (or a version that is not pending) is `404` (MCP: a "not found" tool
error). Reading a space partition a caller may not change is `403` on a write.

| Route | Does |
|---|---|
| `GET /api/state/partitions` | `{max_keys, partitions: [{partition, kind: space\|personal\|draft, keys, writable, version_id?, object_kind?, slug?, author?}]}` — draft layers listed: every pending version holding layer rows, plus every pending script, command, agent and endpoint (what a draft run takes its layer from — listed with `keys: 0` before its first write), of those only the ones the caller may read (its own drafts; `admin`: all). Takes no query parameter (any is `400`). Not paged. |
| `GET /api/state?partition=…` | One partition's keys under the [list contract](lists.md): `{items: [{namespace, key, mode, version, expires_at, updated_at, inherited}], total, offset, limit}` — never a value. `inherited`: a draft layer's read-through entry of the space. |
| `GET /api/state/entry?partition=…&namespace=…&key=…` | One entry: the row above plus `partition`, `writable` (the caller may change its partition) and, for a `value` entry only, `value`. |
| `PUT /api/state/entry?…` | Body `{"value": <JSON>}` or `{"hash": "<plaintext>"}` (stored as argon2id), optional `ttl_ms` (absent: keep the entry's expiry, read under the write's lock; `null`: none; else 1 ms – 100 years) and `expected_version` (compare-and-swap; `0`: only if absent). Answers the entry. |
| `PATCH /api/state/entry?…` | Body `{"ttl_ms": <ms> \| null}` — **required** (absent: `422`; `null` removes the expiry) —, optional `expected_version` (`≥ 1`, the entry's version; `0` is for a set only: `422`): re-times the entry, keeping its value (a `hash` entry its hash). |
| `DELETE /api/state/entry?…[&expected_version=N]` | `204`; `expected_version` (query parameter, optional, `≥ 1`: the entry's version) makes it a compare-and-delete (`0` is for a set only: `422`); in a draft layer the key is hidden from the layer only; a key the partition does not see is `404` and changes nothing, whatever `expected_version` says. |

A **`hash` entry never shows its value** — not in a list, a read, a write's answer, an error or the
audit; it can only be replaced or deleted. Writes are checked like a script's (`422`: name
lengths, `SY_STATE_MAX_VALUE_BYTES`, the TTL range, `SY_STATE_MAX_KEYS`, a negative
`expected_version`, a re-time's or delete's `expected_version` of `0` — only a set creates, so only
`PUT` / `state.set` take `0`); a stale `expected_version` is `409` (`PUT`, `PATCH`, `DELETE` alike).
A `hash` of the wrong JSON type is refused with a fixed message that never repeats the input.
Every state route refuses an unknown query parameter with `400` and an unknown body field with
`422` (MCP: an "invalid arguments" tool error; `state.list` answers the list contract's own
`unknown list parameter` error, as every `*.list` does), as the [list contract](lists.md) does — a
misspelled `partition` never falls back to the space. Neither does a blank one: an absent
`partition` is the space, but `partition=` (empty) is `400` and MCP `"partition": ""` or `null` an
"invalid arguments" tool error, on every route and tool. The MCP tools take the HTTP route's
arguments — the address (`partition`, `namespace`, `key`) plus its body's fields. MCP
`state.ttl` is `PATCH` (`ttl_ms` required) — the way to re-time a `hash` entry without knowing its
value; `state.delete` takes `expected_version` too. Every human write gives the entry a new version through the same
locked path a script's `state_set` takes, so a running script's `state_cas` with the version it
read before fails. In a draft layer, a write or re-time of an entry read through from the space
copies it into the layer — the space's state never changes, and the copy is a new key of the
layer under `SY_STATE_MAX_KEYS` (for a draft run's `state_set` too). A draft layer whose version
is approved, rejected or discarded is gone: reads and edits answer `404`, an edit racing the
decision included — and so is a read or edit racing a change of the draft's author: the author it
was authorized against is re-checked under the version row's lock.

**Audit.** Every human change is a row of `state_changes`, written in the change's own
transaction: who (`actor_id`), when, the partition, namespace, key, operation (`set`, `delete`,
`ttl`), mode and new version — never the value. A script's own writes are not in it (its run is
its record). Rows older than `SY_RETENTION_DAYS` are purged.

## Time: `execution_start()` vs. `now()`

```rune
let cutoff = execution_start() - days(7);   // the same for the whole run, and on replay
let stamp  = now();                          // the live wall clock
```

- **`execution_start()`** is one `Timestamp`, captured at the start of the run (`BudgetMeter::new`)
  and recorded on the run, so a script built on it is reproducible from its audit record.
- **`now()`** is the real, moving clock. Use it only when you need the current instant.

Neither function is named `timestamp()`; `Timestamp::unix_seconds()` is spelled that way for the
same reason. The golden probe keeps `timestamp()` absent.

## The `Timestamp` and `Span` types

`Timestamp` wraps a UTC instant, `Span` a duration. A `Timestamp` returned from a script becomes an
RFC 3339 string; a `Span` becomes whole milliseconds.

| Function | Returns | Notes |
|---|---|---|
| `parse_timestamp(s)` | `Result<Timestamp, String>` | RFC 3339. |
| `parse_date(s, fmt)` | `Result<Timestamp, String>` | `strftime` format; tries date+time, offset date+time, then date at midnight UTC. |
| `is_valid_timestamp(s)` / `is_valid_date(s, fmt)` | `bool` | Validate without a `Result`. |
| `execution_start()` / `now()` | `Timestamp` | See above. |
| `days(n)` / `hours(n)` / `minutes(n)` / `seconds(n)` / `millis(n)` | `Span` | Out of range is a VM error. |

`Timestamp` methods: `.to_rfc3339()`, `.format(fmt)` (`Result` — an invalid format string is
`Err`, never a panic), `.year()`, `.month()`, `.day()`, `.hour()`, `.minute()`, `.second()`,
`.weekday()` (`"Mon"`...), `.unix_seconds()`, `.is_between(start, end)` (inclusive).
`Span` methods: `.whole_days()`, `.whole_hours()`, `.whole_minutes()`, `.whole_seconds()`,
`.whole_millis()`.

Operators: `==`, `!=`, `<`, `<=`, `>`, `>=` between two `Timestamp`s or two `Span`s;
`Timestamp ± Span -> Timestamp`, `Timestamp - Timestamp -> Span`, `Span ± Span -> Span`.
Overflow is a VM error, never wrapping.

```rune
let age = now() - parse_timestamp(item.created_at)?;
if age.whole_days() > 30 { "stale" } else { "fresh" }
```

## JSON and YAML

| Function | Returns |
|---|---|
| `json_parse(s)` | `Result<value, String>`; the error names line and column |
| `json_stringify(v)` / `json_stringify_pretty(v)` | `Result<String, String>` |
| `yaml_parse(s)` | `Result<value, String>`; names line and column when the parser reports one |
| `yaml_stringify(v)` | `Result<String, String>` |

All of them, and every other script boundary, go through one conversion (`script::marshal`): a
fixed nesting depth (64), a size cap on every value leaving the VM (estimated output no larger
than the 32 MiB memory limit — Rune arrays and objects are shared references, so a script can
alias one value into a DAG that is small in the VM but exponential as JSON; a stdlib call or
`api()`/`state_*` argument over it is refused, a return value over it terminates the run), integers above `i64::MAX` as Rune's `u64` rather than a rounded float,
and a named refusal for anything JSON cannot express (bytes, functions, user-defined structs).
Rune objects are hash maps: key order inside a script is not preserved, and output objects are
key-sorted.

## Regular expressions

| Function | Returns | Notes |
|---|---|---|
| `regex_is_match(pattern, text)` | `Result<bool, String>` | |
| `regex_find(pattern, text)` | `Result<String or (), String>` | `()` on no match. |
| `regex_captures(pattern, text)` | `Result<object or (), String>` | Keys `"0"`, `"1"`, ... plus named groups. |
| `regex_replace(pattern, text, replacement)` | `Result<String, String>` | First match. |
| `regex_replace_all(pattern, text, replacement)` | `Result<String, String>` | Every match. |
| `regex_split(pattern, text)` | `Result<array, String>` | |

The `regex` crate is linear-time (no backtracking). Compiled patterns are cached for the run (at
most 64). An invalid pattern, or one compiling past 1 MiB, is `Err` with the parser's message.

```rune
match regex_captures("(?P<year>\\d{4})-(?P<month>\\d{2})", item.date)? {
    () => "no date",
    m => `${m.year}/${m.month}`,
}
```

## Number and text helpers

| Function | Notes |
|---|---|
| `parse_int_or(s, fallback)` / `parse_float_or(s, fallback)` | Never fail — `fallback` on a bad parse. |
| `round_to(x, places)` | |
| `clamp(x, lo, hi)` | Integers or floats; `lo > hi` is swapped, not a panic. |
| `format_thousands(x)` | `1234567` → `"1,234,567"`. |
| `format_precision(x, places)` | Fixed decimal places. |
| `pad_start(s, width, fill)` / `pad_end(s, width, fill)` | `fill`'s first character. |
| `safe_slice(s, start, end)` | By character, never byte offset; out-of-range indices clamp. |

## What Rune itself gives you

Rune's default modules — strings, vectors, objects, `Option`/`Result`, iterators, integer and float
methods, `format!`, template strings (`` `${x}` ``), `std::future::join` — minus anything that
writes to stdout: `print`, `println!` and `dbg` exist but go to `tracing` at `DEBUG`, never into a
model's context or a run's audit body. See the [Rune book](https://rune-rs.github.io/book/).

## Budgets and limits

Budgets are enforced by the runtime, never the script (I6):

- **`max_calls`** — checked whole-batch, all-or-nothing, before any request in a batch; each
  `state_*` call counts as one. An `api_many` asking for more than remains gets every item back as
  `budget_exceeded`/`axis: "calls"`.
- **`max_bytes`/`max_pages`** — checked after a batch, against its totals, committed in input-index
  order; an excluded item's request did go out and is in the audit trail, but the script sees
  `budget_exceeded`.
- **`wall_clock`** — one slow request among others is an ordinary `send` error. Once the run's
  deadline has passed, the next host call (any `api*` or `state_*`) **terminates** the script, and
  a watchdog around the VM terminates a script that is waiting on the host when the deadline
  passes. A loop that never awaits is stopped by the instruction budget instead.
- **Instructions** — 10,000,000 Rune VM instructions per run (`engine::MAX_INSTRUCTIONS`): a
  runaway loop terminates deterministically.
- **Memory** — 32 MiB allocated by the VM at once (`engine::MAX_MEMORY_BYTES`): a runaway
  allocation terminates.

A termination is kind `terminated`; no script code runs after it.

## What's deliberately absent, and why

| Absent | Why |
|---|---|
| Filesystem, network, processes, environment, randomness | Rune's default modules have none; the `rune-modules` crate that adds them is not a dependency. The golden probe and `tests/it/script/sandbox_tests.rs` check `std::fs`, `std::net`, `std::process`, `std::env` do not resolve. |
| `mod foo;` loading a file | Compilation uses a no-op source loader. |
| `eval` | Rune has none. |
| `timestamp()` | Time enters only through `execution_start()`/`now()`, visibly. |
| HTTP beyond `api`/`api_many`/`api_try`/`endpoint` | I1: those are the only path to `runtime::dispatch` (`endpoint` through a child run on an endpoint of the manifest), and only to the methods of the manifest's instances under this endpoint's write ceiling. A credential never enters the VM: the instance's authorization is applied after the call leaves it. |
| Database access beyond `state_*` | Only its scope's `state_entries`, through the bridge. |

## A complete example

`examples/demo.pack.yaml`'s `item-summary`, composing two methods of the `demo` instance in its
manifest (`instances: [demo]`):

```rune
let listing = api("demo", "list-items", #{}).await?;
let items = listing["items"];
if items.len() == 0 {
    #{ "count": 0, "first": () }
} else {
    let first_id = items[0]["id"];
    let detail = api("demo", "get-item", #{ "id": first_id }).await?;
    #{ "count": items.len(), "first": detail }
}
```

```bash
switchyard script run item-summary --endpoint demo
```

## Debugging a failing script

A compile error, a VM error, a top-level `Err`, a termination, or a panic all come back as one
shape: a `kind` (`compile`/`runtime`/`terminated`/`panic`), a `message`, and — when the position
is known — a `line`, `column` (in characters) and a source snippet with a `^` caret. A top-level
`Err` has no position (it is a value, not a location); `.unwrap()` instead of `?` gives you the
line. `switchyard script run` prints this to stderr; `POST /api/scripts/{slug}/test` returns it as
`failure`.

The same response's `calls` lists every `api`/`api_many`/`api_try` item the script made, in input
order, **even when the script then failed**, with `status_code`, `response_bytes`, the redacted
`raw` body and `error`. An item refused before any request (bad arguments, `max_calls`) is listed
with only its `error`. A `not_declared`/`batch_too_large` refusal is not a call and is not listed.
`state_*` operations are not listed as calls either.
