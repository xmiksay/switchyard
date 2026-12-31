# Calling endpoints as a consumer

An endpoint `{slug}` is served two ways, with the same tools, rights and run records:

- **MCP**: `POST https://<host>/mcp/{slug}` (streamable HTTP, JSON-RPC: `initialize`,
  `tools/list`, `tools/call`, `prompts/list`, `prompts/get`).
- **HTTP**: `POST https://<host>/api/v1/{slug}/{tool}` with the arguments as a JSON object;
  `GET https://<host>/api/v1/{slug}/openapi.json` describes the endpoint (OpenAPI 3.1).

Both take a **bearer** only — never the UI's session cookie.

## Credentials

- **Service token** (UI: **tokens**): `Authorization: Bearer <token>`. Either
  - **endpoints**: restricted to the endpoints it lists (or all of them) — the owner's current
    permissions narrowed to those; or
  - **control plane**: the owner's full rights — the control plane *and* every endpoint the owner
    may call. A separate endpoint token is needed only to test the restricted path.
  A token is one or the other, never both.
- **OAuth** (MCP clients that log in themselves): discovery at
  `/.well-known/oauth-protected-resource` and `/.well-known/oauth-authorization-server`
  (dynamic registration, PKCE `S256`). A token issued for resource `https://<host>/mcp/{slug}`
  reaches only that endpoint; one for `https://<host>/mcp` reaches every endpoint and the control
  plane. A `401` carries `WWW-Authenticate: Bearer resource_metadata=…`.
- **Space token** (an admin's, no person): exactly its listed space endpoints, always expiring,
  never the control plane, never delegation.

A **delegated** instance runs on the caller's own login: a service token has none, so such a
tool fails `no_user_assertion` — call it from an OAuth connection or the UI.

## What a refusal looks like

- An endpoint you may not call, or one that does not exist, look the same: MCP JSON-RPC error
  `-32001` (inside an HTTP `200` envelope); `/api/v1` `404 {"error": "not_found"}`.
- An **endpoint-restricted token on bare `/mcp`** (the control plane) gets that same `-32001`
  (`endpoint "mcp" does not exist`), HTTP 200.
- A tool you cannot see (above the ceiling, not granted) is unknown: JSON-RPC `-32602`.

## Tool results

- `tools/list`: every tool with `inputSchema`, `annotations.readOnlyHint` (its declared access),
  and `outputSchema` when its value schema is an object. Two meta tools are always there:
  `list_tools` and `invoke {tool_name, args}` (calls any listed tool by name).
- `tools/call`: the value as text, plus `structuredContent` for an object `outputSchema`. A
  failed run — including an **argument error** (missing required, wrong type, unknown key,
  pattern mismatch) — is `isError: true` with the error, and is recorded as a failed run.
- An optional argument is left out by **omitting** it. For a method or script tool an explicit
  `null` is a type error; a command tool (and an agent's `vars`) treats a `null` optional as
  omitted. A script's own `api()` may pass `()` for an optional method argument — it counts as
  omitted.
- `prompts/list` / `prompts/get`: the endpoint's skills as MCP prompts.

## `/api/v1`

| Route | Does |
|---|---|
| `POST /api/v1/{endpoint}/{tool}?wait=` | Runs the tool. `200 {run_id, status, outcome, value, error}` within the wait (default 30 s), else `202 {run_id, status: "running"}` + `Location: /api/v1/runs/{id}`. A non-object body is `400 invalid_arguments`; a parameter error is a finished failed run (`200`). |
| `GET /api/v1/{endpoint}/openapi.json` | OpenAPI 3.1 of the endpoint's tools. |
| `GET /api/v1/runs` | Every run the bearer may read (its own, those of endpoints it reviews, all of them for `admin`; narrowed by an endpoint-restricted token) under the list contract (`status`, `outcome`, `endpoint`, `scope`, `offset`, `limit`): `{items: [{run_id, endpoint, tool, status, outcome, parent_run_id, started_at, finished_at}], total, offset, limit}`. |
| `GET /api/v1/facets/runs/{field}` | Values of the run list's `endpoint` facet (the only field it serves). |
| `GET /api/v1/runs/{id}` | One run: the summary plus `value`, `errors`, `children`. |
| `GET /api/v1/runs/{id}/events` | Server-sent events: `call`, `child`, `output`, `done`. |
| `POST /api/v1/runs/{id}/cancel` | Stop a run you started (`admin`: any) — `202`. |
| `POST /api/v1/agents/{agent}?wait=` | Start an agent: body `{prompt?, skill?, vars?}` (`vars` = its params). A oneshot answers like a tool; a session agent `202 {session_id, run_id, status}`. `409 agent_busy`, `429 daily_budget_exceeded`, `422 agent_invalid`. Needs `agent.<slug>.call`, `approver` or `admin` (space) or ownership, and a token that is not restricted to endpoints. |
| `GET /api/v1/agents/{agent}/sessions/{id}` | A session's state. |
| `POST /api/v1/agents/{agent}/sessions/{id}/messages` | `{text}` → `202 {message_id, seq, run_id, continued}`; a live session queues it (at most 10: `429 session_busy`), an ended one continues. Needs `admin` or `agent.<slug>.write` (space agent) or ownership (personal), and a token that is not restricted to endpoints. |
| `GET /api/v1/agents/{agent}/sessions/{id}/events` | Server-sent events of the session. |
| `POST /api/v1/agents/{agent}/sessions/{id}/stop` | Stop it (same rights as sending). |

Every refusal on `/api/v1` — unknown endpoint or tool, a missing right, a token not granted —
is the same `404 {"error": "not_found"}`. An endpoint that no longer plans is
`422 {"error": "endpoint_invalid"}`.

## Runs a token reads

A token restricted to some endpoints reads and cancels only runs through them. A space token
reads only the runs it started.
