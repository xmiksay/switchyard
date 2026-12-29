# The SPA (`web/`)

Design decisions of the Vue admin UI that are not obvious from its code. The server-side map is
[`architecture.md`](architecture.md); the UI is served from `web/dist` by `rust-embed`.

- **SPA lists are stale-while-revalidate, never cached for the page's life** (#47): objects appear
  over MCP in another client while the tab stays open. Every cached Pinia value
  (`stores/cachedValue`: the lists of `stores/cachedList` — definitions, tags, tokens — and each
  endpoint plan) re-reads on each view's mount (the `RouterView` is keyed by path, so every
  navigation), on every successful write, Changes decision and plugin apply
  (`lib/freshness::invalidateLists`), and when the tab comes back (`focus` / `visibilitychange`,
  coalesced; a value read less than `MIN_RETURN_AGE_MS` ago, a failed read too, is skipped — that
  bounds the fan-out and a failing backend). A background refresh shows the cached value meanwhile,
  never flips a shown error to a spinner, keeps the value on a transient failure, shares one request
  in flight, re-reads after an invalidation that arrived during it and never applies a read that
  predates a local write. A plan the server now refuses (`422`) drops its old tools and shows why; a
  `404`, or its endpoint leaving the list, retires it. Views that read the API directly
  (`composables/useLatestLoad`: the latest load wins, a quiet one never overtakes a load the user
  started) re-read on mount and on return (`useRefreshOnReturn`). Return refreshes are background
  reads (`api::inBackground`): a `401` there fails quietly instead of redirecting to `/login`.
- **The SPA shows structured data as YAML and edits code in CodeMirror** (#50).
  `components/code/DataViewer` renders every JSON value (a run's args, value and snapshot, schemas,
  plans, test results, the change-set diff) as YAML by default — `lib/yaml`, an own emitter:
  key-sorted like the server's JSON, multi-line strings as literal block scalars, every string a
  YAML 1.1/1.2 reader could take for something else quoted — with a JSON toggle remembered per
  browser (`composables/useDataFormat`, `localStorage` guarded) and copy as JSON. A run's
  stdout/stderr and an agent's final text (parsed when it is JSON) show as text
  (`components/code/ExecView`), a non-JSON upstream body as text (`BodyViewer`). Highlighting is
  highlight.js core with Rust (for Rune), bash, YAML, JSON and Markdown, loaded lazily
  (`lib/highlight`); purely presentational — masking stays the server's. Code and structured
  fields are `components/code/CodeEditor`: CodeMirror 6 in lazy chunks (`lib/editor/codemirror`,
  one chunk per grammar), a plain textarea until it loads and under vitest. A structured field
  takes YAML or JSON (`lib/structured::parseStructured`, JSON first, then YAML 1.2 core) and the
  API always gets JSON; the `yaml` parser loads with the field (or the editor chunk), so a route
  that only shows data never carries it. A replayed delivery's headers keep each scalar's written
  text (`lib/replayHeaders`), since the server takes strings.
- **A command's or agent's run shows what it was given** (#51): `components/runs/RunInputsPanel`
  renders the run's `inputs` (`GET /api/runs/{id}`; nothing when it is `null` — scripts, api_calls,
  endpoints and runs from before m0019) — an agent's rendered prompt, system prompt (collapsed),
  model, reach (endpoint → tools), tool rules and written files; a command's rendered script; for
  both the params (an agent's `input_redacted.vars`, a command's whole input), the environment
  (`NameValueTable`: values exactly as recorded, a masked one stays `***`) and the setup
  (`RunSetupSteps`: each step's exit code, duration and a checkout's commit; "failed to start" for
  `exit_code: null` without a timeout; without a result "pending" — the first one "running…" —
  while the run is live, "not run" once it ended). The server's markers show as muted badges
  (`InputMarker`), taken from the record's `marks` (RFC 6901 pointer → `masked` | `state` |
  `secret` | `truncated`; `lib/runInputs::markedText`, `pointer`) and never from the text, so a
  value that only reads like a marker (a param `<state>`) stays plain: "masked" beside a `***`
  environment value, "hidden: contains a secret", "truncated" (the kept part shown, its
  `… (truncated)` stripped) and "script state". Params, `SY_RUN_ID`, `SY_COMMAND` and `SY_AGENT`
  are recorded raw and never marked. Only a record without `marks` (from before them) falls back
  to comparing the text (no "masked" badge; `<state>` only in an environment). The prompt
  highlights each param where it was substituted — only when the run's own template (`definition_snapshot.agent.spec`) re-rendered
  with its recorded `vars` and skill reproduces the prompt's start exactly; an override, a
  continued session, a masked value or a truncation shows it plain. The transcript stays the chat
  panel over `?stream=chat`.
- **An agent's detail shows its definition and tests it through a typed form** (#51).
  `components/agents/AgentDefinition` shows the prompt template and system prompt as written with
  `{{param}}` placeholders highlighted (`TemplateText`), the tool rules, permission mode,
  model/effort, subagents and the param table (`AgentParamsTable`). `AgentTestPanel` takes the
  param values in `components/form/ParamValuesForm` — one typed field per param (enum → select
  holding the member's JSON, not its index, so a reordered `enum_values` keeps the value; boolean
  → select of not set / true / false, an unset optional one not sent; number → number input taking
  plain decimals only, an integer only within ±2^53; a list one item per line), prefilled with
  defaults and checked client-side by `lib/paramForm`: a missing required value or a wrong type is
  an error that disables preview and run; a `pattern` mismatch (full match, every list item) is
  only a warning and the value is still sent, since JavaScript's `\d`/`\w`/`\b` are ASCII where
  Rust's `regex` is Unicode — the server decides. `lib/paramForm` also renders the prompt preview
  like `agent::prompt::render`. The skill is a select of the agent's own skills plus "none". The UI calls these values **params** — the detail's "scope
  variables" row is the definition's `vars` (secret names); only the API body keeps `vars`.
- **A table row that leads somewhere is a link** (`DataTable`'s `rowTo`): `role="link"`, Enter or
  Space opens it, Ctrl/⌘/Shift-click and a middle click open a new tab.
