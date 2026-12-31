# Working over the MCP control plane

The control plane is bare `POST https://<host>/mcp`, reachable only with a token minted as
**control plane** (UI: **tokens**) or an OAuth connection made for `https://<host>/mcp`. It
writes exactly what the `/api` admin API writes, with your rights — personal at once, space only
as a draft. It never approves, never shows or sets a credential or a variable's value, and has
no tool that creates or changes instances, hooks, schedules, plugins, tokens or runners
(instances are listable: `instance.list`).

## The loop

1. **Look first.** `service.list`, `instance.list`, `endpoint.list`, … — a slug is unique across
   every scope, and plugins reserve theirs. `var.list` shows which scope variables exist.
2. **Create** the service, api_calls, scripts, commands, skills, agents, endpoint (`*.create`;
   `scope: "space"` for a shared draft). Read the input schema of each `*.create` tool.
3. **Put it on an endpoint.** `script.test` and `api_call.test` take a required `endpoint`: an
   endpoint whose items list the script (or an instance of the api_call's service). There is no
   test without one — even a hook handler goes on some endpoint to be testable. `endpoint.plan`
   shows what the endpoint resolves to.
4. **Test** (below). A definition never test-run is not done.
5. **Hand off** what only a human can do — an instance binding, approval, a hook, a token, a
   variable's value ([handoff.md](handoff.md)).
6. **Call** it as a consumer over `/mcp/{slug}` or `/api/v1` ([calling.md](calling.md)).

## Tools

| Kind | Tools |
|---|---|
| services | `service.list`, `service.get`, `service.create`, `service.update`, `service.delete` |
| api_calls | `api_call.list`, `api_call.get`, `api_call.create`, `api_call.update`, `api_call.delete`, `api_call.test` |
| scripts | `script.list`, `script.get`, `script.create`, `script.update`, `script.delete`, `script.test` |
| commands | `command.list`, `command.get`, `command.create`, `command.update`, `command.delete`, `command.preview`, `command.test` |
| skills | `skill.list`, `skill.get`, `skill.create`, `skill.update`, `skill.delete` |
| agents | `agent.list`, `agent.get`, `agent.create`, `agent.update`, `agent.delete`, `agent.preview`, `agent.test` |
| agent memory | `agent.memory.list`, `agent.memory.get` (read-only) |
| endpoints | `endpoint.list`, `endpoint.get`, `endpoint.create`, `endpoint.update`, `endpoint.delete`, `endpoint.plan` |
| read-only metadata | `instance.list`, `authorization.list`, `var.list` |
| runs | `run.list`, `run.get` |
| lists | `list.facets` (the values a list's facet takes) |
| tags | `tag.list`, `tag.create`, `tag.update`, `tag.delete`, `tag.assign` |
| script state | `state.list`, `state.get`, `state.set`, `state.ttl`, `state.delete` |

A tool's own failure (refused, invalid, not found) is `isError: true` with the API's JSON error
as text; a run that ran and failed is a normal result with its `status`/`failure`. An unknown
tool is JSON-RPC `-32602`. A space `*.delete` answers `{"deleted": true, "pending": true}`
(a draft deletion).

## Testing

- **`api_call.test {slug, endpoint, args?, include_raw?}`** →
  `{run_id, status, outcome, projected, raw, status_code, response_bytes, error}`; `raw` (the
  upstream body) only with `include_raw: true`.
- **`script.test {slug, endpoint, args?, include_raw?}`** →
  `{run_id, status, outcome, value, calls, failure}`; `calls[]` lists every `api*` item
  (`status_code`, `response_bytes`, `raw` with `include_raw`, `error`), even when the script
  failed; `failure` is `{kind, message, line, column, snippet}`.
- **`command.test {slug, args?, wait_s?}`** and **`agent.test`** need no endpoint; see
  [commands-agents.md](commands-agents.md). They wait up to `wait_s` (default 60, at most 100),
  else answer `{run_id, pending: true}` — read the end with `run.get`.
- A test run is `channel: test`. Missing `args` are `{}`. `event()` is `()` in a test run.
- Testing an approved **space** script, api_call or endpoint takes `approver` or `admin`;
  testing your own **draft** takes being its author.

### Draft runs

A test over a pending space version is a **draft run**: only the draft's author may run it; the
plan is built over the whole change set. It refuses what is not approved where a credential is
at stake (`unapproved_instance` for an application authorization unless the author is approver/
admin; a never-approved authorization), and `draft_call_denied` when it reaches an approved
endpoint its author could not call. A space command's or agent's draft runs only for an
approver/admin author, on real runners (an agent test costs real money).

A draft run's script state is the draft's **own layer**, reading through to the space: what it
writes never touches the space. The layer is emptied when the draft is approved, rejected,
discarded or withdrawn, and when another editor takes the draft over — so state starts from the
space's again after approval.

## Script state

`state.list|get|set|ttl|delete` (and `/api/state`) browse and edit what scripts stored, by
`partition`: `space` (default; members read, `admin` writes), `personal` (yours only), or
`draft:<version id>` (the draft's author and `admin`). A `hash` entry's value is never shown.
`state.set` takes `value` or `hash`, `ttl_ms`, `expected_version` (`0`: only if absent); a stale
version is refused. Every human edit is audited (without the value). See
[scripting.md](scripting.md#browsing-and-editing-state-issue-81). State is shared per scope: an
agent's call to a script uses that endpoint's live state, the same a hook run uses.

## Runs

`run.list` (filters `scope`, `endpoint`, `status`, `outcome`; sorted by `created_at`) and
`run.get {id, include_raw?}`. A list row: `id, scope, endpoint_slug, tool_name, target_kind,
target_slug, status, outcome, parent_run_id, channel, calls_made, bytes_in, pages_fetched,
created_at, finished_at`. The detail adds `caller_kind`, `caller_id`, `trigger_event_id`,
`errors`, `calls`, `children`, `exec`, `inputs` (what a command or agent was handed, secrets as
`***`), `versions`, `definition_snapshot`, and more.

- `status`: `queued`, `dispatched`, `running`, `succeeded`, `failed`, `timed_out`, `cancelled`,
  `interrupted`, `expired`. `outcome`: `ok`, `partial`, `error`, `denied`, `budget_exceeded`,
  `timeout`.
- `channel`: `mcp`, `http`, `test`, `cli`, `nested`, `script`, `hook`, `schedule`.
  `caller_kind`: `session`, `oauth`, `idp_token`, `service_token`, `cli`, `hook`, `schedule`,
  `run_token`. `target_kind`: `api_call`, `script`, `endpoint`, `command`, `agent`.
- Trigger runs show up too (`channel: hook`, `caller_kind: hook`, `caller_id`,
  `trigger_event_id`); their `endpoint()` children have `channel: script` and `parent_run_id`.
- **A tool argument error** (a missing required param, a wrong type, an unknown key, a command
  `pattern` mismatch) is refused before anything is dispatched but is still a **recorded failed
  run**; MCP answers `isError: true`, a command fails `invalid_args`.

## Lists

Every `*.list` (and `/api`, `/api/v1` list) answers one page, `{items, total, offset, limit}`,
and takes `q` (text terms, all must match), `tag` (string or array) + `tag_mode` (`any` |
`all`), `scope` (`space` | `personal`), `version` (`pending` | `approved`), per-list facets,
`sort` + `order` (`asc` | `desc`), `offset`, `limit` (default 50, at most 500). An unknown
argument is refused (`unknown list parameter`), never ignored. `list.facets {list, field}`
answers a facet's values. The run log takes no `q` and no `tag`.

## Tags

Tags are labels for orientation only — no effect on what is exposed or allowed, outside
versions and packs. `tag.list` for every member; `tag.create|update|delete` for `admin`.
`tag.assign {kind, key, tags}` replaces an object's whole tag set at once (never a draft),
for whoever may change that object; unknown tag slugs are dropped. `key` is the slug (a runner
or token: its id; a plugin: its name; a variable: `space:NAME` / `personal:NAME`).

## Errors page

Broken state (endpoints, commands, agents that fail to plan, broken instances, triggers with
problems, runners offline) and recent failure events (failed runs — never test or draft runs —,
refused/missed schedule firings, failed/refused hook deliveries) are on the UI's **errors** page
(`/api/errors/state|events|count`, session only). There is no MCP tool for it: use `run.list`
with `status=failed` and `endpoint.plan`.
