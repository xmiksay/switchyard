# Hooks and schedules

A **hook** (a webhook) and a **schedule** (cron) start an approved **space script** directly.
Both are space-only, not versioned, and only an `admin` creates, changes or deletes them —
in the UI (**hooks**, **schedules**) or `/api/hooks`, `/api/schedules`. **The MCP control plane
has no hook or schedule tool**: you write and test the target script, a human wires the trigger
(see [handoff.md](handoff.md)). The script side — `event()`, idempotence — is in
[scripting_triggers.md](scripting_triggers.md).

## The target script

- An **approved space script** (a draft or a personal script cannot be a target).
- A hook passes **no arguments**: the script must accept `#{}` (every param optional).
  A schedule passes its static `args` object, which must fit the script's params.
- Nothing reachable from it (its `instances` manifest, nested endpoints, `endpoints` manifest)
  may be a **delegated** instance — a trigger has no user to delegate for.
- The check runs on every save; it refuses (`422 {"errors": [...]}` naming the problem) only a
  trigger saved **enabled** — a disabled one saves with its problems. It runs again at every
  approval (a trigger it breaks gets `problems` and shows as broken) and on every fire (a broken
  trigger's fire is `refused`, no run).
- A trigger runs its script as a package: no endpoint and no write ceiling, its own `budgets`.
  Runs record `caller_kind: hook|schedule`, `caller_id` (the trigger), `trigger_event_id`; an
  `endpoint()` child has `channel: script` and `parent_run_id`.

Testing: in `script.test` `event()` is `()`, so only the no-event path runs. Test the event path
with a real delivery or a **replay** (UI: the hook's page, replay; `POST /api/hooks/{slug}/replay`
with `{"delivery": <id>}` of a stored delivery or `{"payload": {headers, body}}`; not over
MCP; replaying a stored delivery needs `admin` or `hook.<slug>.review` — whoever may read the
delivery). A replay is a test run of the script with `delivery_id: "replay:…"`; verification is
skipped. While the script has a **pending version**, a replay always runs that draft and only its
author may replay (anyone else gets `403` until the draft is approved, rejected or discarded);
otherwise it runs the approved script with the replayer's test-run rights.

## Hooks

URL: `https://<host>/hooks/{slug}` (`POST`). The intake reads **no cookie or bearer** — only the
hook's verification. Fields: `slug`, `description`, `script` (target), `verify`, `secret`
(write-only), `limits` (`max_payload_bytes` default 1 MiB, `max_concurrent` 4, `max_pending`
100, `max_attempts` 3, at most 5), `enabled` (default false; needs a secret).

### Verification

Two kinds (`verify.preset`):

- **`hmac`** — `header`, `algorithm` (`sha256` | `sha512`), `encoding` (`hex` | `base64`),
  `prefix`, optional `timestamp {header, window_secs, signed}` (`signed` a template over
  `{timestamp}` and `{body}`). The HMAC is over the raw body (or the filled `signed` template).
- **`token`** — `header`, `prefix`: the header value must equal the secret.

Both take `delivery_header`, `type_header` or `type_pointer` (a JSON pointer into the body),
`headers` (an allowlist kept for `event().headers`; never the signature or token header) and
an optional `challenge` (a URL handshake answered by the intake itself).

There is no server-side default; the UI's new-hook form starts with GitHub's values, and the
built-in plugins ship presets (`GET /api/plugins/presets`):

| Preset | Kind | Signature / token header | Prefix | Delivery id | Type |
|---|---|---|---|---|---|
| `github` | hmac sha256, hex | `x-hub-signature-256` | `sha256=` | `x-github-delivery` | header `x-github-event` |
| `gitlab` | token | `x-gitlab-token` | — | `x-gitlab-event-uuid` | header `x-gitlab-event` |
| `slack` | hmac sha256, hex, signed `v0:{timestamp}:{body}`, `x-slack-request-timestamp` ± 300 s | `x-slack-signature` | `v0=` | — | pointer `/event/type` |
| `telegram` | token | `x-telegram-bot-api-secret-token` | — | — | — |

Signing a test delivery for the GitHub-style preset:

```sh
sig=$(printf '%s' "$body" | openssl dgst -sha256 -hmac "$secret" | sed 's/^.* //')
curl -X POST "https://<host>/hooks/<slug>" -H 'Content-Type: application/json' \
  -H "x-hub-signature-256: sha256=$sig" -H 'x-github-event: issues' \
  -H "x-github-delivery: $(uuidgen)" --data "$body"
```

### Responses

| Status | Body | When |
|---|---|---|
| `202` | `{"status":"accepted","delivery_id":…}` | stored; the dispatcher runs it |
| `200` | `{"status":"duplicate","delivery_id":…}` | already seen (below); no run |
| `200` | the challenge text | a `challenge` handshake (Slack `url_verification`) |
| `400` | `{"error":"invalid_json"}` | a JSON content type with a body that is not JSON |
| `401` | `{"error":"invalid_signature"}` | verification failed (every reason looks the same) |
| `404` | `{"error":"not_found"}` | no such hook, or it is disabled |
| `413` | `{"error":"payload_too_large"}` | over `max_payload_bytes` (and the server's request limit) |
| `415` | `{"error":"unsupported_body"}` | the body is not UTF-8 |
| `503` | `{"error":"too_many_pending"}`, `Retry-After: 60` | `max_pending` deliveries already wait |

Any content type is accepted, but the body is parsed as JSON **only** when `Content-Type` is
`application/json` or `*+json`; any other type (`text/plain`, curl's default
`application/x-www-form-urlencoded`, none) reaches `event().body` as a string, even when it is
valid JSON. Send `-H 'Content-Type: application/json'` when testing with curl.

### Dedupe

- On the **delivery id** (from `delivery_header`; without one, the id is the sha256 of the body).
- And, when the preset has **no signed timestamp** (every `token` hook, `hmac` without
  `timestamp`), on the **sha256 of the body** — even under a new delivery id, and even after the
  delivery itself was purged, until the hook's secret changes. The same GitHub `ping` sent twice
  is one delivery.
- Dedupe answers before the backpressure check. An admin's **redeliver** (the hook's
  deliveries in the UI) re-runs a finished delivery regardless.

### Retries

A delivery whose run fails is retried (up to `max_attempts`, backoff 30 s, 2 min, 10 min, 30 min)
**only before the run's first write**: a `write` api_call, any command, any agent run, `agent()`
or `agent_send()`, anywhere in the run tree — dispatched, not necessarily answered. `state_*` is
not a write, so claim a delivery atomically first:

```rune
let e = match event() { () => return Ok(#{ skipped: "no event" }), e => e };  // script.test
if !state_cas("deliveries", e.delivery_id.clone(), 0, true, #{ ttl: days(7) }).await? {
    return Ok(#{ skipped: "seen" });
}
```

`()` never compares with `==` against a string or a map: match on anything that may be `()`
(an optional param, a JSON `null`, `event()` itself).

A cancelled run or a refused fire is not retried. Delivery statuses: `pending`, `running`,
`succeeded`, `failed`, `refused`.

### Event types

A sender's handshake events reach the script like any other: GitHub sends `ping` when the
webhook is created. Branch on `event().type` and return early for anything you do not handle.

## Schedules

Fields: `slug`, `description`, `script`, `args` (object, default `{}`), `cron` (**5 fields**,
no seconds), `timezone` (IANA, default `UTC`), `enabled`. `GET /api/schedules/preview?cron=&tz=`
shows the next five times. Each due time is recorded once as a **firing**:

- `started` — a run started;
- `skipped` — the previous firing's run is still going (no overlap);
- `missed` — the server was down when it came due (no catch-up; at most one per outage);
- `refused` — the check failed.

An admin can fire one now (`POST /api/schedules/{slug}/run`, the UI's run button).
`event()` in a schedule run is `#{type: "schedule", delivery_id, received_at, scheduled_for,
headers: #{}, body: ()}`.

## Who reads trigger runs

Deliveries, firings and the runs they started: `admin` and the exact claim `hook.<slug>.review`
/ `schedule.<slug>.review`. Failed deliveries and refused/missed firings also show in the
**errors** page.

## Plugin hooks and handlers

A plugin (e.g. `github`) installs its hook **disabled, without target or secret**; an admin sets
the secret, picks your approved handler script and enables it. The plugin brings building blocks,
not the handler — see the GitHub pattern in [scripting_triggers.md](scripting_triggers.md):

```rune
let e = endpoint("github", "github-normalize", #{ event: json_stringify(event())? }).await?;
let kind = match e["type"] { () => "", t => t };
let repo = match e["repo"] { () => "", r => r };
if kind != "issue_comment" || repo != "owner/name" { return Ok(()); }
```

- The handler's `endpoints` manifest must name `github`; writes go through
  `endpoint("github", "github-create-comment", ..)` under that endpoint's own ceiling.
- `github-normalize` returns `type, action, repo, owner, name, number, is_pull, title, sender,
  comment, comment_id, assignees, newly_assigned, labels, newly_labeled, head_ref, base_ref,
  default_branch, url` (a JSON `null` is `()` in Rune). `gitlab-normalize` returns `type,
  action, project, iid, is_merge_request, title, user, note, note_id, assignees, newly_assigned,
  labels, newly_labeled, source_branch, target_branch, default_branch, url`.
- **Loop guard:** when the plugin's token belongs to the same person who writes comments, the
  bot's own comments come back as deliveries with the same `sender`. Filter on content (a
  trigger word, a reply prefix), not on the sender.
- Restrict the handler to the repository it is for.
