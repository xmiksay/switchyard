---
name: switchyard
description: How to work with a switchyard server (an MCP tool factory) — defining services, api_calls, scripts (Rune), commands, agents, skills and endpoints over its MCP control plane, testing them, handing approval and credentials to a human, wiring hooks and schedules, and calling its endpoints over /mcp/{slug} or /api/v1. Use whenever you talk to a switchyard server or its control-plane MCP tools (service.create, script.test, endpoint.plan, ...).
---

# switchyard

Written for **switchyard {{version}}**; it ships with the server (`GET /skill/switchyard.zip`),
so re-download it after an upgrade and replace the old copy whole (the first `unzip` checks the
download, so a failed one leaves the old copy in place):

```sh
unzip -tq switchyard.zip && rm -rf ~/.claude/skills/switchyard && unzip -q -d ~/.claude/skills/ switchyard.zip
```

Where this text and the server disagree, the server wins.

switchyard turns curated HTTP API calls into MCP tools: a human defines a **service** and its
**api_calls**, binds the service to an authorization as an **instance**, and **scripts**,
**commands** and **agents** build on instances; an **endpoint** lists items and serves them as
tools at `/mcp/{slug}`. You build definitions over the **control plane** (bare `/mcp`); a human
approves the shared space, binds credentials and wires triggers.

## Rules that save a round trip

- **Space writes are drafts.** `scope: "space"` proposes a pending version; an approver approves
  the change set in the UI (**changes**). Nothing over MCP approves. Personal definitions apply
  at once.
- **Slugs are unique per kind across every scope**, plugins reserve theirs (`github`, `github-*`,
  …); reserved endpoint slugs: `agents`, `runs`, `openapi`.
- **No credentials over MCP.** You cannot create an instance, an authorization, a hook, a
  schedule, a token or a variable's value — ask, naming the UI page ([handoff](reference/handoff.md)).
- **Test before done.** `script.test` / `api_call.test` need an `endpoint` that lists the item;
  `command.test` / `agent.test` do not. A space draft test runs only for its author, with its own
  state layer (emptied when the draft is decided).
- **`output_schema` is mandatory** (`{}` accepts anything) on scripts, commands and oneshot
  agents; an object schema becomes MCP `outputSchema` + `structuredContent`.
- **Declare `access: read`** where true — an endpoint's `write_ceiling` refuses anything declared
  above it; a `read` script dispatches no write.
- **Deleting is refused while referenced**: remove the reference, get it approved, then delete.

## Rune in one screen

```rune
// params are locals; an omitted optional param is () (so is a JSON null inside a value)
let limit = match limit { () => 20, n => n };
let item = api("crm", "get-item", #{ id: id }).await?;          // instance, method, args
let seen = state_get("ns", `item-${id}`).await?;                 // #{value, version} or ()
let version = match seen { () => 0, s => s.version };
if !state_cas("ns", `item-${id}`, version, item.id, #{ ttl: days(1) }).await? {
    return Err("lost a race; retry");                            // 0 = create only
}
#{ id: item.id, name: item.name }                                // the last expression is the value
```

- Template strings are `` `${a}/${b}` ``. `Ok(v)` and `return Ok(v)` both work; `?` propagates.
- `()` never compares with `==` to a string, number or map: `match x { () => .., v => .. }`.
- A string passed to a host call is **moved**: `key.clone()` to use it again.
- A closure whose body has statements returns `()` — use a `fn` item.
- `!(a || b)` writes into `a` — write `!a && !b`.
- `event()` is the hook delivery or schedule firing (a hook replay carries one too), `()` in
  `script.test` or an MCP tool call.

## References

| File | Read it for |
|---|---|
| [reference/model.md](reference/model.md) | Kinds, scopes, access and ceilings, budgets, versions and approval, plugins |
| [reference/workflow.md](reference/workflow.md) | Every control-plane tool, testing and draft runs, runs, lists, tags, state, errors |
| [reference/handoff.md](reference/handoff.md) | What only a human can do, and on which UI page |
| [reference/calling.md](reference/calling.md) | Calling endpoints: tokens, OAuth, `/mcp/{slug}`, `/api/v1`, refusals |
| [reference/triggers.md](reference/triggers.md) | Hooks (verify presets, responses, dedupe, retries) and schedules |
| [reference/commands-agents.md](reference/commands-agents.md) | Commands on runners, setup, agents, sessions, memory, skills |
| [reference/scripting.md](reference/scripting.md) | The Rune reference: every host function, state, errors, stdlib |
| [reference/scripting_endpoint.md](reference/scripting_endpoint.md) | `endpoint()` |
| [reference/scripting_commands.md](reference/scripting_commands.md) | `command()` and the command definition in full |
| [reference/scripting_agents.md](reference/scripting_agents.md) | `agent()`, `agent_status()`, `agent_send()` |
| [reference/scripting_triggers.md](reference/scripting_triggers.md) | `event()` and idempotence |
