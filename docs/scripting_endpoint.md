# Scripting: `endpoint(name, tool, args)`

Part of [`scripting.md`](scripting.md) (roadmap 2d).

```rune
let fetched = endpoint("crm", "fetch-item", #{ id: id }).await?;
```

Calls one tool of a whole endpoint (roadmap 2d) — another team's approved package, for one. The
endpoint must be in the script's **`endpoints` manifest** (`script_endpoints`, I1 extended),
exactly as `api()` needs `instances`. The tool is named as **that endpoint** exposes it: its
aliases apply (the method behind an alias is not reachable under its own name) and so does its
write ceiling (a method above it is no tool there). The call is a **child run** of the script's
run (`channel = script`, `parent_run_id`), with its own audit and never past the calling run's
deadline. `args` of `()` mean `#{}`.

**The budget is shared** (roadmap "Rozhodnutí 2d"): `endpoint()` itself takes **one call** of the
calling run (so a loop of `endpoint()` calls ends on `max_calls` even when the child makes no
upstream call); the child then runs within the **tighter** of what is left of the calling run's
calls, bytes and pages and the tool's own budgets on that endpoint; when it ends, its upstream
calls, response bytes and pages are **charged back** to the calling run. The whole tree therefore
never exceeds the calling run's limits — `runs.calls_made` / `bytes_in` / `pages_fetched` of the
calling run are the totals of the tree. The returned value is not counted again (its bytes came
from upstream responses already counted). A child that runs out stops like any run (a script's
`?` on the refused call fails it: `run_failed`, the message names the budget).

Who may call it (decision O1): an **approved space script** calls by its manifest — definer
rights, the caller of the script needs no `call` on the endpoint; a **personal script** reaching a
space endpoint needs its owner's `call` there, checked on every call; a **draft** may call an
approved endpoint only as its author could (B1).

`Ok(value)` is the tool's value; `Err(e)` is a tagged object:

| `kind` | Meaning |
|---|---|
| `not_declared` | The endpoint is not in the script's `endpoints`. |
| `unknown_tool` | The endpoint has no tool of that name (an aliased original, a method above its ceiling, a typo). Nothing was sent. |
| `endpoint_denied` | A personal script's owner may not call that space endpoint. |
| `draft_call_denied` | A draft's author may not call that approved endpoint (B1). |
| `budget_exceeded` | The calling run's call budget is spent before the call, or the child's charge-back overran it (only when something else ran concurrently on the same run). |
| `run_failed` | The child run ran and did not succeed: also `run_id`, `run_status`, `outcome`. |

