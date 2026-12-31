# The model

switchyard turns curated HTTP API calls into MCP tools. Its value is persistence, determinism,
narrowing and auditability: a tool calls one specific API the same way every time, within a
bounded budget, and every run is recorded.

## Kinds of definition

```
service ──< api_call            (an api_call is one request template of one service)
service + authorization = instance   (a human binds it; its methods = the service's api_calls)
script     — Rune over instances (manifest), endpoints, commands, agents
command    — shell lines a runner runs; params as env variables
agent      — Claude Code on a runner, reaching endpoints over MCP; skills in its workspace
skill      — SKILL.md text + files: an agent's skill, or an MCP prompt of an endpoint
endpoint   — explicit items → tools at /mcp/{slug}
```

- **service** — one upstream origin: `base_url`, `origin_allowlist` (redirect targets),
  `timeout_ms`, `max_concurrency`, `max_response_bytes`, `rate_limit_per_min`,
  `default_headers` (e.g. GitHub needs a `User-Agent`; put `Accept` and `X-GitHub-Api-Version`
  there too). `max_concurrency` and `rate_limit_per_min` hold per service, across all callers.
- **api_call** — method, path template, params (`location`: path, query, header, body…),
  optional **projection** (JSONPath per field, with `cardinality` and optional `coerce`) that
  turns the raw response into the small shape a model needs, `access: read|write`. A non-2xx
  upstream answer reaches the caller as an error (`http_status`, with the upstream's detail).
- **instance** — a service bound to an **authorization**: `delegated` (the caller's own
  identity), `app` (client credentials of an external app, space only), `token` (a stored
  value), or none (no credential — a public API). Only a signed-in human creates or binds one;
  you can list them (`instance.list`, `authorization.list`: metadata only). An instance whose
  space service was deleted is **broken** (`broken: true`) until its owner repairs it.
- **script** — see [scripting.md](scripting.md). Manifests: `instances`, `endpoints`, `commands`,
  `agents`.
- **command**, **agent**, **skill** — see [commands-agents.md](commands-agents.md).
- **endpoint** — `items`: `{"instance": s}` (every method a tool), `{"script": s}`,
  `{"command": s}`, `{"skill": s}` (an MCP prompt), `{"endpoint": s}` (nests another
  endpoint's tools) — an agent is not an item: it starts over `/api/v1/agents/{slug}`, by a
  script's `agent()` or in the UI; `aliases`, `write_ceiling`, budgets, `instructions` (an addendum to
  the endpoint's MCP `initialize` text). Every endpoint's `tools/list` also carries two meta
  tools, `invoke` (`{tool_name, args}`) and `list_tools`. `endpoint.plan` shows the resolved
  tools and reachable origins. Two items offering the same tool name collide unless one is
  aliased.

## Scopes

Every definition lives in the **space** (shared) or one user's **personal** space. Create
defaults to `personal`; `scope: "space"` needs `editor` or `admin` and only proposes a **draft**.
Personal definitions are mutable at once and visible only to their owner (an `admin` reads their
metadata and runs, nothing else).

- **Slugs are unique per kind across every scope** — someone else's personal `foo` blocks your
  `foo` (a pending space draft holds its slug too).
- Reserved: endpoint slugs `agents`, `runs`, `openapi`; external app `login`; runner name `k8s`.
- References stay in their own scope: the space never uses anything personal; a personal
  instance uses only its owner's authorization (a space service is fine); a nested endpoint or a
  script's `endpoints` entry may go personal → space, never space → personal. Another user's
  object answers "not found", exactly like a missing one.
- Hooks, schedules, external apps and `app` authorizations are space-only.

## Access, ceilings and budgets

- An api_call, script or command **declares** `access: read|write` (scripts and commands default
  to `write`); an agent is always a write. The approver checks the claim against the code.
- An endpoint's **`write_ceiling`**: a method above it is not a tool (and a script under that
  endpoint cannot call it either); a nested endpoint's tool above it is dropped; a script or
  command declared above it is **refused** (save and approval fail).
- A **`read` script** may not name agents or `write` commands, and its run dispatches no write:
  a write method, write command or write endpoint tool, `agent()` and `agent_send()` all fail
  `not_declared`. `state_*` is not a write.
- `tools/list` carries `annotations.readOnlyHint` from the declared access.
- **Budgets** (`max_calls`, `max_bytes`, `wall_clock`, `max_pages`, `max_concurrency`) cap one
  run; a script's own budgets fold with its endpoint's by minimum — they only narrow. Each
  `state_*` call and each `endpoint()`/`command()`/`agent()` call counts as one call; an
  `endpoint()` child's calls are charged back to the caller.
- A trigger runs its script as a package: no ceiling, the script's own budgets.

## `output_schema`

Every script, command and oneshot agent has a mandatory `output_schema` (JSON Schema 2020-12,
local `$ref` only; `{}` accepts anything). The value is checked on every run
(`output_schema_violation` otherwise). An **object** schema becomes the tool's MCP
`outputSchema`, and its result carries `structuredContent`. A nullable field needs
`"type": ["integer", "null"]`; `additionalProperties: false` makes typos fail loudly.

## Versions and approval

The space changes only by approval. Every space write — create, update, delete — proposes a
**pending version** (one per object, edited in place; the last editor is its author). Pending
versions connected by references form a **change set**, approved or rejected whole by an
`approver`/`admin` in the UI (**changes**). With four eyes off (`SY_APPROVAL_FOUR_EYES`, the
default), an approver/admin may save and approve in one step in the UI; the MCP control plane
never approves. Space views show a pending version as a `pending` block. A run records the
version ids it ran on.

Deleting is refused while something references the object (database `RESTRICT`): take it out of
the endpoint's `items` or the script's manifest first, get that approved, then delete; an
instance before its service.

## Rights (claims)

Permissions come from the identity provider: `member` (required for anything), `editor` (write
space drafts), `approver` (decide change sets), `admin` (everything space-side, credentials,
triggers, plugins), `endpoint.<slug>.call|review`, `agent.<slug>.call|read|write`,
`hook.<slug>.review`, `schedule.<slug>.review`. Every member reads space definitions (drafts
too). Calling a space endpoint takes `admin`, `approver` or `endpoint.<slug>.call`.

## Plugins

Built-in plugins (`github`, `gitlab`, `slack`, `telegram`) install building blocks into the
space as drafts: services, instances, api_calls, scripts, endpoints, hooks. They reserve their
slugs — `github` brings services and instances `github`, `github-git`, endpoint `github`,
api_calls and scripts `github-*`, hook `github-events`. Your object with one of those slugs makes
the install fail `409 {"error": "plugin_conflict", "conflicts": [{kind, slug, owner}]}`, so check
a plugin's slugs before naming your own objects. An admin installs and configures plugins in the
UI (**plugins**); the drafts are then approved in **changes**.
