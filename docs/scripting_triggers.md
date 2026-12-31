# Scripting: triggers and `event()`

Part of the [scripting reference](scripting.md) (roadmap Fáze 3).

A hook or schedule (roadmap Fáze 3) starts an approved script directly. `event()` — synchronous,
no `.await` — returns what started it, or `()` outside a trigger run (an MCP call, a test run):

- hook: `#{type, delivery_id, received_at, headers, body}` — `type` from the preset's type header
  or JSON pointer (`()` when neither gives one), `headers` only the allowlist (never the signature or token), `body` the parsed
  JSON or the text; a replay has `delivery_id` `replay:…` and the replay's time as `received_at`; a hook without a signed timestamp never sees
  the same body twice, even past the delivery retention, until its secret changes (a re-send under a new id is a duplicate,
  Rozhodnutí 3/O5), but a manual redelivery runs it again;
- schedule: `#{type: "schedule", delivery_id, received_at, scheduled_for, headers: #{}, body: ()}`.

A hook passes no arguments (the script must accept `#{}`); a schedule passes its static `args`.
A nested endpoint's tool inherits the event; an `endpoint()` call does not (its child sees `()`).
Filtering is the script's job: return early when the delivery does not interest you.

**Retry and idempotence.** A hook delivery whose run fails *before its first write* — the first
dispatch of a `write` api_call, any command (even a `read` one), any agent run, `agent()` or
`agent_send()` anywhere in the run tree, sent or not — is retried (up to the
hook's `max_attempts`); after it, never. `state_*` writes do **not** count (Rozhodnutí 3/O4), so a
retried run sees what an earlier attempt stored. Dedupe on state only after the external call
succeeded, or claim the delivery atomically with `state_cas(ns, event().delivery_id, 0, …)`.

**A plugin's normalizer** (Fáze 5, [`plugins.md`](plugins.md)). A plugin's hook arrives without a
target: the handler is your own approved space script. Since `endpoint()` does not pass the event
on, hand it over as JSON text to the plugin's `<plugin>-normalize` tool (a script param is never an
object) and branch on the small shape it returns:

```rune
let e = endpoint("github", "github-normalize", #{ "event": json_stringify(event())? }).await?;
if e["type"] != "issue_comment" { return (); }
endpoint("github", "github-create-comment", #{ "owner": "o", "repo": "r", "number": e["number"], "body": "seen" }).await?
```

The handler's `endpoints` manifest names the plugin's endpoint (`github`). A verified URL
handshake (`verify.challenge`, Slack) never reaches a script: the intake answers it itself.
