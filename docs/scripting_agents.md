# Scripting: `agent(name, args)` and `agent_status(id)`

Part of [`scripting.md`](scripting.md) (roadmap Fáze 7, [Rozhodnutí 7](roadmap.md#rozhodnutí-7);
agents in [`agents.md`](agents.md), runners in [`runners.md`](runners.md)).

```rune
// A hook: start a review and return at once — the agent works on, detached.
let id = agent("pr-reviewer", #{ prompt: event().body.pull_request.body, vars: #{ number: 7 } }).await?;
state_set("reviews", "pr-7", id, #{}).await?;

// Later (a schedule): read it without waiting.
let s = agent_status(id).await?;
if s.status == "succeeded" { /* s.result is the agent's output, checked against its schema */ }
```

## `agent(name, #{prompt?, skill?, vars?})`

Starts one run of the agent `name`, which must be in the script's **`agents` manifest**
(`script_agents`, I1 extended) and in the script's own scope, and returns its run id
(`String`) **at once** — `agent()` never waits, so a script never hits its own `max_duration`.
The run is **detached**: its `parent_run_id` is the script's run (for the tree), but stopping the
script never stops it, and its own Stop, watchdog and limits apply.

- `prompt` — free text for the agent, given to it as `<input>…</input>` after the prompt template
  (data, not instructions); `skill` — one of the agent's skills, the prompt then starts with
  `/<skill>`; `vars` — the agent's typed params (its prompt template's `{{param}}` and the
  variables of its setup `run` steps).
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

**Definer rights, deliberately.** `agent_status()` reads with the script's rights, not the
caller's: a script with agent X in its manifest reads *any* run of X in its scope — including runs
other users started through `/api/v1/agents/X` — and reading does not require `agent.X.read`.
Whoever may call the script's endpoint and knows a run id sees that run's result. This is an
intended choice ([Rozhodnutí 7](roadmap.md#rozhodnutí-7)), not a gap: keep agents whose results
must stay private out of manifests of widely callable scripts.
