# Scripting: `agent(name, args)`, `agent_status(id)` and `agent_send(id, text)`

Part of [`scripting.md`](scripting.md) (roadmap Fáze 7, 8, [Rozhodnutí 7](roadmap.md#rozhodnutí-7),
[Rozhodnutí 8](roadmap_done.md#rozhodnutí-8);
agents in [`agents.md`](agents.md), runners in [`runners.md`](runners.md)).

```rune
// A hook: start a review and return at once — the agent works on, detached.
let id = agent("pr-reviewer", #{ prompt: event().body.pull_request.body, vars: #{ number: 7 } }).await?;
state_set("reviews", "pr-7", id, #{}).await?;

// Later (a schedule): read it without waiting.
let s = agent_status(id).await?;
if s.status == "succeeded" { /* s.result is the agent's output, checked against its schema */ }
```

An agent (and a skill) can also be defined, previewed and test-run over the MCP control plane
(`agent.create`, `agent.preview`, `agent.test`, `skill.create`; [`agents.md`](agents.md)). The
preview shows the rendered prompt, the workspace files (subagents and skills — no
`.claude/settings.json` since #49), `permission_mode`, `allowed_tools` and `disallowed_tools`
(the CLI gets those three as flags only).

## `agent(name, #{prompt?, skill?, vars?})`

Starts one run of the agent `name`, which must be in the script's **`agents` manifest**
(`script_agents`, I1 extended) and in the script's own scope, and returns its run id
(`String`) **at once** — `agent()` never waits, so a script never hits its own `max_duration`.
The run is **detached**: its `parent_run_id` is the script's run (for the tree), but stopping the
script never stops it, and its own Stop, watchdog and limits apply.

- `prompt` — free text for the agent, given to it as `<input>…</input>` after the prompt template
  (data, not instructions); `skill` — one of the agent's skills, the prompt then starts with
  `/<skill>`; `vars` — the agent's typed params (its prompt template's `{{param}}` and the
  variables of its setup `run` steps). Not to be confused with the agent definition's own
  `vars` (Fáze 12): the names of the secret scope variables its process receives — a missing
  one fails the run `missing_var` before it starts.
- One call of the script's budget. Starting an agent is a **write**: a hook delivery is not
  retried after it. The agent's own limits are checked first, before anything is written, so a
  delivery refused `agent_busy` / `daily_budget_exceeded` is retried.
- An approved space script is definer rights: whoever triggered it, the agent runs as the
  approved agent. A draft run never starts an agent (`draft_call_denied`).

`Err(#{kind, message})`: `not_declared`, `invalid_args`, `draft_call_denied`, `agent_busy`,
`daily_budget_exceeded`, `invalid_definition` (its `max_budget_usd` is above
`SY_AGENT_MAX_BUDGET_USD`), `budget_exceeded` (the script's call budget), `write_not_marked`,
`unsupported` (a process without a run registry — the CLI).

## `agent_status(id)`

Reads a run of one of the manifest's agents in the script's scope, without blocking:
`Ok(#{run_id, status, outcome, result, error, cost_usd})` — `status` the run's lifecycle
(`queued`, `dispatched`, `running`, `succeeded`, `failed`, `timed_out`, …), `result` the agent's
structured output checked against its `output_schema` (the same value every caller gets),
`error` `#{kind, message}` when it failed (`output_schema_violation`, `agent_failed`,
`budget_exceeded`, `max_turns`, `setup_failed`, `runner_not_logged_in`, `mcp_unavailable`,
`timeout`, `expired`, …), `cost_usd` what the CLI reported. Any other id is `Err(not_found)`.

For a **session** agent's run (Fáze 8) the map adds `session_id`, `current_run_id`, `phase`
(`starting`, `working`, `waiting_input`, `ended`), `turns`, `last_text`, `ended_by` and
`resumable_until`; `status` is `"waiting_input"` while the session's run waits for a message.
A session's `result` is fixed: `#{last_text, turns, ended_by, cost_usd}` (Rozhodnutí 8/Q2).

**Definer rights, deliberately.** `agent_status()` reads with the script's rights, not the
caller's: a script with agent X in its manifest reads *any* run of X in its scope — including runs
other users started through `/api/v1/agents/X` — and reading does not require `agent.X.read`.
Whoever may call the script's endpoint and knows a run id sees that run's result. This is an
intended choice ([Rozhodnutí 7](roadmap.md#rozhodnutí-7)), not a gap: keep agents whose results
must stay private out of manifests of widely callable scripts.

## `agent_send(session_id, text)` (Fáze 8)

```rune
// A hook on a new PR comment: hand it to the review session this script started.
let id = match state_get("reviews", "pr-7").await? { () => return Ok(()), s => s.value };
agent_send(id, event().body.comment.body).await?;
```

Writes `text` into a session of a **session** agent (`mode: session`) — only one this same
script started with `agent()` (`agent_sessions.started_by_script`), of an agent of its `agents`
manifest, in its scope; any other id is `Err(not_found)`. The text reaches the agent wrapped as
data (`<input>…</input>`). `Ok(#{message_id, run_id})`:

- a **live** session queues it; the agent gets it after its current turn (at most ten wait:
  `session_busy`);
- an **ended** one continues: a new run over a new resolve of the agent, refused
  `session_definition_changed` when its approved definition is no longer the one the session
  started with, under the start-time limits of the script's caller, resuming the CLI's session on
  the runner holding its workspace (`session_not_resumable` once that is gone or for a draft's
  session).

One call of the script's budget; a **write** (a hook is not retried after it). A draft run never
sends (`draft_call_denied`).

`Err(#{kind, message})`: `not_found`, `draft_call_denied`, `message_too_large` (over 32 KiB with
its wrapping), `session_busy`, `session_not_resumable`, `session_definition_changed`,
`agent_busy`, `daily_budget_exceeded`, `budget_exceeded`, `write_not_marked`, `unsupported`.
