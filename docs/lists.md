# Lists: filter, sort and paging (#64)

Every list the server answers is filtered, sorted and paged **on the server**, under one
contract for the admin API (`/api/*`), the endpoint API (`/api/v1/*`) and the MCP control
plane's `*.list` tools. The SPA's #53 URL keys are the parameter names, so a list's URL query
can be passed through as is.

Code: `server::api::list_query` (the contract: `ListSpec`, `Facet`, `ListQuery`, `Page`),
`server::api::list_page` (applying it: the `Listed` trait, `apply`, the SQL tag filter),
what each list accepts: `server::api::list_specs` (definitions), `list_specs_ops` (triggers,
runners, tokens, variables), `list_specs_meta` (plugins, tags, MCP grants, change sets),
`runs_query::SPEC`, `script_state_views` and `errors_view`; facet values
`server::api::list_facets` (#80); every list by its `/api` path `server::api::list_index`, the
one table the contract data (`server::api::list_meta`, #80) and facet values read;
`store::TagStore::keys_tagged`, `store::RunStore::{list, count, endpoint_counts}`; MCP:
`server::mcp::control::support::{list_schema, list_args}`, `server::mcp::control::facets`.

## Parameters

| Parameter | Meaning |
|---|---|
| `q` | Case-insensitive text: whitespace-separated terms, **every** term must occur in one of the list's text fields (below). Not on the run log (`400`). |
| `tag` | A tag slug; repeat it (`?tag=a&tag=b`). Taggable lists only (`400` elsewhere). |
| `tag_mode` | `any` (default — carries one of the tags, #53's OR) or `all` (carries every one; a slug the store does not hold then matches nothing). |
| `scope` | `space` \| `personal`. For a definition list a single value narrows `access::visible_scopes` itself, so an admin's `scope=personal` keeps its old meaning: every user's personal objects. |
| `version` | `pending` (a space object with a draft) \| `approved` (a space object without one). A personal object is neither. |
| `kind` and the field facets | Per list, below. |
| `sort` | One of the list's sort fields (unknown → `400`). |
| `order` | `asc` \| `desc`; the default is the list's. |
| `offset` | Rows to skip, default `0`. |
| `limit` | Rows per page, default **50**, capped at **500** (a larger value answers `limit: 500`). `0` returns only the total. |

A key repeats per value; values of one key are alternatives (OR), keys combine (AND). An empty
value (`tag=`) is ignored. A key the list does not take, a value an enum facet does not have, a
non-numeric `offset`/`limit`, an unknown `sort` or `order` is `400 {"error": "…"}` naming what
it expected — like `?status=` on runs always was.

**MCP**: the same names as JSON arguments; `tag` and every facet take a string or an array of
strings (`{"tag": ["a", "b"], "tag_mode": "all", "limit": 10}`); numbers and booleans are read
as their text. Each `*.list` tool's `inputSchema` is generated from the list's contract
(`list_schema`) and documents every key, its enum values and the sort fields. A bad argument is
a tool error (`isError: true`) with the same message.

## Response

```json
{"items": [ … ], "total": 123, "offset": 0, "limit": 50}
```

`items` is one page; `total` counts every row matching the filter that the caller may read
(always exact: a `COUNT(*)` for the run log, #80). Per-value counts of an open-valued facet are
a separate request, [Facet values](#facet-values-80). The same envelope on every paged `/api` list, every `/api/v1` list and every
MCP `*.list` result. **Breaking change (#64):** these lists answered a bare array before
(`GET /api/runs` and `run.list` included).

## Sorting

Every list has a default sort and order and a fixed set of sort fields. Rows that tie on the
sort field are ordered by the row's identity (slug, id, set hash) ascending, so consecutive pages
never overlap or skip. Text compares byte-wise; a time sorts as RFC 3339 UTC; a missing value
sorts first ascending — except script state's `expires_at`, where a key that never expires sorts
after every expiry in both orders ("never" is always last; `Listed::sorts_last`).

## Authorization

Unchanged. A list first composes the rows the caller may read — `access::visible_scopes` for
definitions, `access::run_visibility` for runs, the role check of hooks, schedules, plugins and
changes, the caller's own tokens and grants — and only then filters, counts and pages. The tag
filter's SQL (`keys_tagged`) reads across scopes, but its keys are only intersected with the
visible rows, so neither a page nor `total` can reveal another user's object, however well a tag
or `q` matches it.

## Where it runs

- **SQL**: the run log — filter, `ORDER BY created_at, id`, `OFFSET`/`LIMIT` and a `COUNT(*)`
  under the same `WHERE`, the visibility predicate included (`store::run_list`). Every arm of
  a member's or a space token's visibility predicate has an index (`owner_id`,
  `initiator_user_id`, and m0030's `agent_owner_id` and `initiator_token_id`, #80), so the
  planner ORs them (`BitmapOr`) instead of scanning the table; an `admin`'s total is a count
  of the whole table. The arms of claims (`endpoint.<slug>.review` through
  `review_lineage`, `agent.<slug>.read|write`, trigger reviews) are not indexed, so a member
  holding any of them still scans. The **tag
  filter** of every taggable list (`TagStore::keys_tagged`: `GROUP BY object_key HAVING
  count(DISTINCT slug) >= 1 | n`). A row's `tags` are read for the page's rows only.
- **In memory, after visibility**: text, facets, sort and window of every other list
  (`list_page::apply`). A space list is its approved rows overlaid with pending versions
  (`versioning::objects`), and several lists carry computed fields (an instance's `broken`, a
  trigger's `state`, a runner's `online` from the hub, a token's `expired`, a plugin's catalog
  entry), so no one query holds them; these lists are bounded by what one space holds.

## The lists

Sort fields marked *default* (with the default order).

| List (`/api` route, MCP tool) | `q` searches | Facets (besides `tag`) | Sort fields |
|---|---|---|---|
| services (`/api/services`, `service.list`) | slug, base URL | `scope`, `version` | `scope` *asc*, `slug` |
| api_calls (`/api/api_calls`, `api_call.list`) | slug, service, path template, description | `scope`, `version`, `service`, `method`, `access` (read\|write) | `scope` *asc*, `slug`, `service` |
| instances (`/api/instances`, `instance.list`) | slug, service, authorization, bound origin | `scope`, `version`, `service` (`broken` for a broken one), `authorization` (`none`) | `scope` *asc*, `slug`, `service` |
| authorizations (`/api/authorizations`, `authorization.list`) | slug, app, kind | `scope`, `version`, `kind` (delegated\|app\|token), `status` (active\|expired\|revoked) | `scope` *asc*, `slug`, `kind`, `expires_at` |
| external apps (`/api/external_apps`) | slug, issuer, client id | `scope`, `version`, `client_auth` (secret\|federated) | `scope` *asc*, `slug`, `issuer` |
| scripts (`/api/scripts`, `script.list`) | slug, description, instances | `scope`, `version`, `access` | `scope` *asc*, `slug` |
| commands (`/api/commands`, `command.list`) | slug, description, script lines | `scope`, `version`, `access` | `scope` *asc*, `slug` |
| endpoints (`/api/endpoints`, `endpoint.list`) | slug, instructions | `scope`, `version`, `enabled` (enabled\|disabled), `ceiling` (read\|write) | `scope` *asc*, `slug` |
| agents (`/api/agents`, `agent.list`) | slug, model, description | `scope`, `version`, `mode` (oneshot\|session), `model` | `scope` *asc*, `slug`, `model` |
| skills (`/api/skills`, `skill.list`) | slug, description | `scope`, `version` | `scope` *asc*, `slug` |
| hooks (`/api/hooks`) | slug, script, description | `state` (enabled\|disabled\|broken), `verify` (hmac\|token) | `slug` *asc*, `created_at`, `updated_at` |
| schedules (`/api/schedules`) | slug, script, description, cron | `state`, `timezone` | `slug` *asc*, `next_run_at`, `created_at`, `updated_at` |
| runners (`/api/runners`) | name, hostname, labels | `scope`, `kind` (daemon\|k8s), `state` (online\|offline\|revoked) | `scope` *asc* (then name), `name`, `last_seen_at` |
| tokens (`/api/tokens`) | label, prefix, endpoints | `scope` (picks the panel: `space` = the space tokens, admin; otherwise the caller's own; one value at a time), `state` (live\|expired\|revoked), `reach` (`control plane`\|`tools only`) | `created_at` *desc*, `label`, `expires_at`, `last_used_at` |
| variables (`/api/vars`, `var.list`) | name | `scope` | `scope` *asc* (then name), `name`, `updated_at` |
| plugins (`/api/plugins`) | slug, description | `installed` (`installed`\|`not installed`), `pending` (pending\|none) | `slug` *asc* |
| tags (`/api/tags`, `tag.list`) — no `tag` | slug, name, description | `colour` (own\|default) | `slug` *asc*, `name` |
| MCP grants (`/api/grants`) — no `tag` | client name, grant id | `kind` (`mcp`, the only one), `client` (`unknown client` without a name), `refreshed` (refreshed\|never) | `created_at` *desc*, `last_refreshed_at`, `client` |
| change sets (`/api/changes`) — no `tag` | every entry's slug and kind | `kind` (object kinds; re-pinned dependents left out), `change` (created\|modified\|deleted\|repinned), `author` (a user id or `none`), `plugin` (a plugin slug or `none`); a set matches a value when any entry carries it | `updated_at` (its newest entry) *desc* |
| script state (`/api/state`, `state.list`, #81) — no `tag`; `partition` (`space` when absent \| `personal` \| `draft:<version id>`, one value; an empty or `null` one is refused) picks the rows first | namespace, key | `namespace`, `mode` (value\|hash), `origin` (own\|inherited) | `namespace` *asc* (then key), `key`, `updated_at`, `expires_at` (a key that never expires last, *asc* and *desc* alike), `version` |
| agent memory changes (`/api/agents/{slug}/memory/changes`, #65) — no `tag`; `layer` (a pending version's id, one value) picks a draft layer's log, its author's and admin's | file, both briefs | `kind` (create\|update\|delete\|conflict), `unread` (true\|false) | `at` *desc* (by id: ids grow with time), `file` |
| runs (`/api/runs`, `run.list`, `/api/v1/runs` #79) — no `tag`, no `q` | — | `scope` (`personal` = the caller's own; none for a space token), `endpoint`, `status`, `outcome` | `created_at` *desc* |
| broken state (`/api/errors/state`, #67) — `tag` per object kind | kind, name, code, message | `kind` (endpoint\|command\|agent\|instance\|hook\|schedule\|runner\|script\|service\|api_call\|skill\|agent_memory — one item per conflicting memory file, #65, counted on `agent`), `scope`, `code` (plan_failed\|service_deleted\|trigger_problems\|offline\|token_expired\|pack_rule\|protocol_refused\|check_failed\|memory_conflict), `target` — the badge kind an item counts on, as the events' (`agent_memory` → agent, every other kind itself; a nav badge links here with it) | `kind` *asc* (then name), `name`, `since` |
| failures (`/api/errors/events`, #67) — no `tag`; one `UNION ALL` paged in SQL; a run's `code`/`message` is its run-level `errors[]` entry (no `index`: its own failure, a cancel, the watchdog), else its first item's — a call the script tolerated (`api_try`) is never the cause of a run that failed for its own reason; a session started by a test (or under one) stays a test however it is continued (not listed) | a run's endpoint, target, tool, status and error kinds/messages; a firing's schedule, status, error; a delivery's hook, status, error, event type, delivery id | `kind` (run\|firing\|delivery), `scope`, `status` (failed\|timed_out\|interrupted\|expired\|refused\|missed), `target` — the badge kind an event counts on (endpoint\|script\|command\|agent\|instance\|hook\|schedule\|runner\|service\|api_call\|skill; a run by its `target_kind`, `api_call` and nested `endpoint` → endpoint; a firing → schedule; a delivery → hook; instance, runner, service, api_call and skill match none) | `at` *desc* — when it failed: a run's `finished_at` (else `created_at`), a delivery's `finished_at` (else `received_at`), a firing's `fired_at` (#88) |

A facet over a free value (`service`, `method`, `authorization`, `model`, `timezone`,
`client`, `author`, `plugin`, `namespace`, the run log's `endpoint`) takes any value. A row
without one carries a placeholder, per field: an instance's `authorization`, a change set
entry's `author` and `plugin` are `none`; an instance whose service was deleted (a broken one)
has `service` `broken`; a grant without a client name has `client` `unknown client`. The other
free values are always set (an api_call's `service` and `method`, an agent's `model`, a
schedule's `timezone`, a state key's `namespace`). The run log's `endpoint` is a slug (a
malformed one is `400`); a run without an endpoint (a trigger's, an agent's) matches no value. Script state's `partition` is no facet of a
row: it picks the rows first.

## `/api/v1` (#79)

`GET /api/v1/runs` is the run log for a bearer (an OAuth token, a service token, a space token,
a raw IdP token — never the cookie, never a run token): the same `SPEC`, the same SQL and the
same `access::run_visibility` as `/api/runs` (`api::runs_query::visible_runs`; the route is the thin
adapter `api::v1::runs_list`). A token restricted to some endpoints counts and pages only runs
through them or under a run through them, a space token only the runs it started. An item is
the summary of `/api/v1/runs/{id}` — `run_id`, `endpoint`, `tool`, `status`, `outcome`,
`parent_run_id`, `started_at`, `finished_at`; `value`, `errors` and `children` stay on the
detail. A refusal for something the caller may not see is `404 {"error": "not_found"}`, as
everywhere in `/api/v1`; the list adds the contract's `400 {"error": "…"}` for a malformed
query. `scope=personal` from a caller without a person (a space token) matches nothing. Every endpoint's OpenAPI (`/api/v1/{endpoint}/openapi.json`)
documents the path: its query parameters generated from the `SPEC` (`api::v1::openapi_list`)
and the `RunPage` envelope over `RunSummary`. `GET /api/v1/facets/runs/endpoint` is its
`endpoint` facet's values over the same rows ([Facet values](#facet-values-80)), documented
there too (`/facets/runs/{field}`: the list's filters, without sort and window, answering
`FacetValues`).

## Facet values (#80)

An open-valued facet (a free value, above) offers the values the **whole list** holds, not only
the shown page's:

| Surface | Request |
|---|---|
| `/api` (session) | `GET /api/facets/{list}/{field}?<the list's own parameters>` |
| `/api/v1` (bearer) | `GET /api/v1/facets/runs/{field}?…` — `runs` is the one list `/api/v1` has |
| MCP control plane | `list.facets` `{list, field, …the list's own *.list arguments}` — `agents`, `api_calls`, `instances`, `runs`, `state` |

`{list}` is the list's `/api` path: `agents` (`model`), `api_calls` (`service`, `method`),
`instances` (`service`, `authorization`), `schedules` (`timezone`), `grants` (`client`),
`changes` (`author`, `plugin`), `state` (`namespace`; `partition` picks the partition as on the
list), `runs` (`endpoint`). The other parameters are exactly the list's and validated the same
way; the values are counted over the rows the list would answer — **after its visibility rule
and every other filter** (`q`, `tag`, the other facets) — with the facet's **own** filter left
out, so a filter offers its alternatives; `sort`, `order`, `offset` and `limit` are accepted and
ignored. A row counts once per value it carries (a change set whose entries share an author
counts once). The values are the ones the facet matches, placeholders included (`none`,
`broken`, `unknown client`, above); a run without an endpoint is not counted.

```json
{"field": "model", "values": [{"value": "opus", "count": 12}, {"value": "sonnet", "count": 3}], "truncated": false}
```

The **100** most frequent values, ties by value ascending; `truncated` says more exist. An
unknown `{list}` is `404 {"error": "…"}` (`/api/v1`: `404 {"error": "not_found"}`); a `{field}`
that is not one of the list's open-valued facets (an enum facet's values are in the
[contract data](#the-contract-as-data-80)) or a malformed parameter is the contract's
`400 {"error": "…"}` (MCP: a tool error). In-memory lists count the rows their own caller
function composes, as a count-only query (`ListQuery::count_only`: not sorted, no tags read); the run log groups in SQL under its list's `WHERE`
(`RunStore::endpoint_counts`). Like the lists, a value only another user's personal object
carries never shows, and the `/api` route is session-only (`/api/v1` bearer-only). The SPA reads
an open facet's values in the same load as the page, only when its own request moved (not on
paging or sorting) and again on every refresh, and filters them in its filter bar by what is typed
(never through `q`, which filters rows); on `truncated` it hints that more exist and takes a typed
value as is ([`web.md`](web.md)).

## The contract as data (#80)

`web/src/api/listMeta.json` is every list's contract rendered from the server's `ListSpec`s
(`server::api::list_meta`): per list (by its `/api` path) `tags`, `text`, `facets` (each key's
enum values, `null` for a free value), `open_facets` (the fields of
[Facet values](#facet-values-80)), `sorts`, `default_sort`, `default_order`; plus
`default_limit`, `max_limit` and `facet_top`. Key-sorted, so it diffs stably. The SPA imports
it instead of repeating the enums; there is no runtime route. A unit test
(`list_meta::tests::the_spa_list_meta_matches_the_list_specs`, part of `make test-unit`) fails
when the file and the specs drift; after a deliberate change regenerate it with

```sh
LIST_META=overwrite make test-unit
```

## Not paged

- **`GET /api/expiring`** (#66) is one report whose `counts` and `badge` the navigation needs
  whole; it keeps its shape.
- **Hook deliveries** (`/api/hooks/{slug}/deliveries?limit=`) and **agent sessions**
  (`/api/agents/{slug}/sessions?limit=`) are newest-first histories with a `limit` only, not
  filtered lists; they keep their bare arrays.
- **`GET /api/errors/count`** (#67) is the nav badges,
  `{kinds: {<kind>: {state, events}}, state, events}`: `kinds` holds every badge kind
  (endpoint, script, command, agent, instance, hook, schedule, runner, service, api_call,
  skill — zeros included, key-sorted), a kind's `state` its broken items (the state list's `kind`) and its `events` its
  failures (the events list's `target`); `state` and `events` are each the total of its list
  without parameters. Every item and event counts on exactly one kind, so the kinds add up to
  the totals today — but the totals are the lists' own and stay the reference should a mapping
  ever differ. Grouped counts (`GROUP BY runs.target_kind`), not a query per kind.
- **`GET /api/state/partitions`** (#81) is the partition picker's short list, `{max_keys, partitions}`.
- **`GET /api/agents/{slug}/memory`** (#65) is one agent's memory, at most 100 files (its
  `max_files` cap), whole with its limits, usage and index; **`GET /api/memory/unread`** is the
  nav badge's `{total, conflicts, agents}` for the agents the caller may write.
- **`/api/plugins/presets`**, **`/api/versions/{kind}/{slug}`** (one object's history) and a
  change set's detail are not lists of objects.

A client that needs a whole list (a picker, a cache of every tag) pages with `limit=500` until
`offset + items.length >= total`.
