# The SPA (`web/`)

Design decisions of the Vue admin UI that are not obvious from its code. The server-side map is
[`architecture.md`](architecture.md); the UI is served from `web/dist` by `rust-embed`.

- **SPA lists are stale-while-revalidate, never cached for the page's life** (#47): objects appear
  over MCP in another client while the tab stays open. Every cached Pinia value
  (`stores/cachedValue`: the lists of `stores/cachedList` — definitions and tags, read whole for
  forms and pickers — and each endpoint plan; a list view's own page is `useListFilter`'s, below) re-reads on each view's mount (the `RouterView` is keyed by path, so every
  navigation), on every successful write, Changes decision, plugin apply and token mint/revoke
  (`lib/freshness::invalidateLists`; a value registered as following only `expiry` writes — the
  expiry report — refreshes only when the write says `{expiry: true}`, #77), and when the tab comes back (`focus` / `visibilitychange`,
  coalesced; a value read less than `MIN_RETURN_AGE_MS` ago, a failed read too, is skipped — that
  bounds the fan-out and a failing backend). **Only a value a mounted view holds refreshes in the
  background** (#59): a fetch from a component's setup or the synchronous part of a lifecycle hook
  (its effect scope) holds the value until that component unmounts. **A fetch after an `await`, in
  a watch callback or an event handler has no scope** (Vue carries none across async boundaries):
  call `composables/useHeldReads()` in setup and wrap such a read in what it returns (it runs the
  read in the view's scope, and skips it once the view unmounted) — `useToolExposure`'s plan reads
  do. In dev, a fetch that leaves its value held by nobody warns in the console; a retry button's
  fetch of a value its view already holds is fine. An invalidation of a value nobody holds only marks it
  stale; the next mount's fetch (or `ensure`, the tag chips') reads it, so leaving a page that
  loaded every endpoint plan does not make each later write re-read them all. A background refresh
  shows the cached value meanwhile, never flips a shown error to a spinner, keeps the value on a
  transient failure, shares one request in flight, re-reads after an invalidation that arrived during it and never applies a read that
  predates a local write; a detail read (`patch`) that lands while a list read is in flight is
  applied again over that read's answer, which may predate it. A space delete without
  save-and-approve only proposes a tombstone: the store keeps the object (and an endpoint's plan),
  and the refresh shows it pending `deleted`. A plan the server now refuses (`422`) drops its old
  tools and shows why; a `404`, or its endpoint leaving the list, retires it. Views that read the
  API directly (`composables/useLatestLoad`: the latest load wins, a quiet one never overtakes a
  load the user started) re-read on mount and on return — `composables/useViewLoad` is that whole
  block (`useRefreshOnReturn` underneath). **Background reads are marked per request**
  (`api::ReadOpts { background }`, passed down from `cachedValue` and `useLatestLoad`'s quiet
  load): every invalidation and return refresh is one, and a `401` there fails quietly instead of
  redirecting to `/login`; a view's read that joined a quiet read ended by a `401` is asked again
  as the view's own, which redirects.
- **The SPA shows structured data as YAML and edits code in CodeMirror** (#50).
  `components/code/DataViewer` renders every JSON value (a run's args, value and snapshot, schemas,
  plans, test results, the change-set diff) as YAML by default — `lib/yaml`, an own emitter:
  key-sorted like the server's JSON, multi-line strings as literal block scalars, every string a
  YAML 1.1/1.2 reader could take for something else quoted — with a JSON toggle remembered per
  browser (`composables/useDataFormat`, `localStorage` guarded) and copy as JSON. A run's
  stdout/stderr and an agent's final text (parsed when it is JSON) show as text
  (`components/code/ExecView`), a non-JSON upstream body as text (`BodyViewer`). Read-only code
  and text go through `components/code/CodeBlock` (highlighted, copyable, collapsible): a run's
  streamed output (`RunOutputPanel`, the live output and an agent's raw `agent` + `stderr` streams)
  as one block per run of a stream's lines (at most `BLOCK_LINES`, so a poll that extends the live
  block re-highlights a bounded block, not the whole transcript), in order, labelled with the
  stream and shown as JSON when every line is a JSON object or array (`lib/runOutput`); a chat tool's or subagent's output
  (`ChatToolRow`, `ChatSubagentRow`) as formatted JSON when it parses to an object or array, else
  as written (`lib/chat::toolOutputView`, a cut preview stays text). The change-set diff
  (`lib/lineDiff`) takes a final newline as the last line's end — no empty row for a created or
  deleted entry, only a final newline one side lacks shows — and splits on `\n` alone, so a CR
  stays in its line and is drawn `␍` (like a tab `→` and a trailing space `·`): a CRLF ↔ LF change
  shows as changed lines. Highlighting is
  highlight.js core with Rust (for Rune), bash, YAML, JSON and Markdown, loaded lazily
  (`lib/highlight`); purely presentational — masking stays the server's. Code and structured
  fields are `components/code/CodeEditor`: CodeMirror 6 in lazy chunks (`lib/editor/codemirror`,
  one chunk per grammar), a plain textarea until it loads and under vitest. A structured field
  takes YAML or JSON (`lib/structured::parseStructured`, JSON first, then YAML 1.2 core) and the
  API always gets JSON; the `yaml` parser loads with the field (or the editor chunk), so a route
  that only shows data never carries it. A replayed delivery's headers keep each scalar's written
  text (`lib/replayHeaders`), since the server takes strings. A command's script editor
  (`components/form/CommandScriptField`) takes one line per item; a line ending in `\` or holding
  a heredoc (`<<EOF`, `<<-'EOF'`, not the here-string `<<<`) gets an inline warning
  (`lib/commandScript::splitItemWarnings`) — the runner runs and echoes each item on its own, so
  the next line never continues it. It is a warning, not a refusal (`cmd \` alone is valid shell);
  a script that already holds a multi-line item is edited as a list instead. A script test's
  failure with a position (`ScriptFailure.line`/`column`, a 1-based character column) offers
  "show in editor" to the script's author: the edit form opens with the failure handed over
  once (`lib/editor/marks::handOverMark`/`takeHandedMark`, a module-level one-shot — not
  `history.state`, which would show the old failure again on a reload or back/forward after the
  fix was saved) and shows it as a CodeMirror diagnostic on that line (`CodeEditor`'s `marks`,
  `EditorHandle::setMarks`), scrolled into view; a successful save clears it.
- **The CSP allows no inline style but a per-response nonce** (#59). Every response carries
  `default-src 'self'; base-uri 'self'; frame-ancestors 'none'` (`server::router::CSP`), so no
  inline `<style>`/`<script>` runs. Only the SPA shell (`server::embed::serve_index`, `no-store`,
  `/index.html` too) adds `style-src 'self' 'nonce-…'` with a fresh nonce per response and
  injects it as `<meta name="csp-nonce">` after `<head>`. CodeMirror injects its styles as one
  `<style>` element (style-mod); `lib/editor/codemirror` reads the meta and sets
  `EditorView.cspNonce`, which covers every theme the view mounts (base, ours, lint, tooltips).
  Without it the editor's layout CSS is blocked and the gutter renders above the text — vite dev
  sends no CSP, so only the built server shows it. Nothing else may need an inline `<style>`;
  Vue's `:style` bindings go through the CSSOM, which the CSP does not restrict, while a
  `style="…"` attribute in markup stays blocked (`style-src` nonces do not cover attributes).
  Checks: `tests/it/spa_csp.rs` (the header's nonce is the meta's) and
  `lib/editor/codemirror.test.ts`, which applies the CSP's style gate in jsdom by hand (drops
  every `<style>` without the nonce; no `setAttribute("style")` may happen) and asserts the editor,
  scroller and gutters still compute `display: flex` — and that they do not once the sheet loses
  its nonce. jsdom does no layout, so actual geometry needs a real browser; this is the practical
  limit without one.
- **A command's or agent's run shows what it was given** (#51): `components/runs/RunInputsPanel`
  renders the run's `inputs` (`GET /api/runs/{id}`; nothing when it is `null` — scripts, api_calls,
  endpoints and runs from before m0019) — an agent's rendered prompt, system prompt (collapsed),
  model, reach (endpoint → tools), tool rules and written files; a command's rendered script; for
  both the params (an agent's `input_redacted.vars`, a command's whole input), the environment
  (`NameValueTable`: values exactly as recorded, a masked one stays `***`) and the setup
  (`RunSetupSteps`: each step's exit code, duration and a checkout's commit; "interrupted" for the
  step the server marked running when the run was stopped; "failed to start" for
  `exit_code: null` without a timeout; without a result "pending" — the first one "running…" —
  while the run is live, "not run" once it ended). The server's markers show as muted badges
  (`InputMarker`), taken from the record's `marks` (RFC 6901 pointer → `masked` | `state` |
  `truncated`, and `secret` in records from before #72; `lib/runInputs::markedText`, `pointer`) and never from the text, so a
  value that only reads like a marker (a param `<state>`) stays plain: "masked" beside a `***`
  environment value, "hidden: contains a secret" (an old record), "truncated" (the kept part shown, its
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
  defaults and checked client-side by `lib/paramForm` — values go as typed (the server takes a
  string verbatim): only an empty field is no value, a blank one is a value, and a list keeps each
  non-empty line untrimmed; a number's surrounding blanks are ignored. A missing required value or a wrong type is
  an error that disables preview and run; a `pattern` mismatch (full match, every list item) is
  only a warning and the value is still sent, since JavaScript's `\d`/`\w`/`\b` are ASCII where
  Rust's `regex` is Unicode — the server decides. `lib/paramForm` also renders the prompt preview
  like `agent::prompt::render`. The agent form's **runtime** is a select of `lib/agents::AGENT_RUNTIMES`
  — today only Claude Code (`claude_code`, also what an absent `runtime` means; `agent::check`
  refuses anything else) — and the detail shows it beside the mode. The skill is a select of the agent's own skills plus "none". The UI calls these values **params** — the detail's "scope
  variables" row is the definition's `vars` (secret names); only the API body keeps `vars`.
- **A table row that leads somewhere opens like a link** (`DataTable`'s `rowTo`): the focused row
  opens on Enter or Space, Ctrl/⌘/Shift-click and a middle click open a new tab. The row keeps its
  own role and no `aria-label` (either would hide its cells from a screen reader); its first cell
  holds a real, visually hidden link (`rowLabel`, out of the tab order) for assistive technology.
- **Tags are labels from one admin-managed store** (#53). `stores/tags` caches `GET /api/tags`
  (`{slug, name, description, color}`) for the Tags page (`views/TagsView`, nav "tags": members
  read, `admin` creates, edits and deletes — at once, not versioned), the chips and the pickers.
  `components/tags/TagChip` draws one tag on its own background; the user picks only that colour
  and the text is black or white, whichever has the higher WCAG contrast ratio against it
  (`lib/tagColor::readableText` — relative luminance, at least 4.5:1 for any background), so a
  chip reads the same on any page theme. A tag without a colour takes the theme's `--color-tag` /
  `--color-tag-ink` pair. `TagChips` shows an object's tags and hides a slug the store does not
  hold. `TagPicker` picks existing tags only (filter by slug or name, arrows + Enter); typing never
  creates one. Tags are not part of a definition: every form (`components/tags/TagsField` +
  `composables/useFormTags`) saves them with `PUT /api/object_tags/{kind}/{key}` *after* the
  definition's own save and only when they changed (a failure says the definition itself was
  saved). When the tags fail right after a *create*, the form still moves to the new object's edit
  route (`useFormTags::finish`) — a second create would answer `409` — and shows the error there
  with the unsaved tags restored (a one-shot handoff by path, taken in the next form's setup, so a
  failed load or a navigation elsewhere leaves nothing for a later visit). Every list row and every detail view also offers `TagEditor` — chips plus an inline
  "edit" that applies at once, no draft, even on a space object (runners and tokens, which have no
  form, are tagged only there). The control shows only where `lib/scope::canTag` allows — a space
  object: `editor`/`admin` (`admin` alone for external apps, authorizations, hooks, schedules,
  space tokens, space runners, plugins and space variables); a personal one: its owner (a
  personal runner only while `/api/me`'s `personal_runners` is on) — and the server enforces it
  anyway. **Plugins** are tagged by name (`kind` `plugin`), on the Plugins page
  and the plugin's page, and only while installed (the editor shows only on an installed one; the
  server answers `404` otherwise); their rows carry `tags` (`[]` when not installed).
  **Variables** (`kind` `var`) are tagged by `lib/vars::varTagKey` — `space:NAME` or
  `personal:NAME` (always the caller's own: a personal variable row has no owner, so `canTag`
  allows it for anyone signed in) — on the Variables page; a value is never shown. A save whose
  response carries `warnings` (#72: a value under 8 bytes or a number, which run output never
  masks) shows them in a note above the list.
- **Every list is filtered, sorted and paged by the server, its state in the URL** (#53, #64;
  the contract is [`lists.md`](lists.md)). `composables/useListFilter` (a page read
  `(params, opts) → Page`, the facets, an optional `prefix`, `freeText: false` for a list without
  `q`) and `components/filters/ListFilters` (the filter bar, the server's `total`, prev/next; it also owns the list's states: a spinner
  and an error until the first page, its `empty` slot when the unfiltered list has no row, "nothing
  matches" when the filter leaves none) are the one implementation; the pure half is
  `lib/listFilter` (URL ↔ state ↔ request), `lib/filterTokens` (state ↔ the bar's tokens, what it
  offers) and the shared facets `lib/facets`. Each list view
  reads its page through its API module's `page` (`api/pages::listing`: `{items, total, offset,
  limit}`). **URL contract** (#53's, unchanged; old links keep working): `q` is the search text;
  each facet's key repeats per selected value (`?tag=crm&tag=mail&scope=space`); `tag_mode=all`
  makes the selected tags all required (an any/all toggle once two are picked; `any`, the default,
  is left out); `offset` and `limit` page (left out at 0 and 50); a second filtered list on one
  page namespaces its keys (`prefix`, the space tokens' `space_q`, `space_tag`, `space_offset`, …)
  and its request strips the prefix; keys a list does not own are kept, and only the keys a list
  takes are sent (the server answers anything else `400`); a malformed value reads as the default.
  A token picked, edited or removed, "clear" and a page button are a `router.push` (back undoes it),
  typing is a `router.replace` whose request waits `TYPING_DEBOUNCE_MS` for the typing to pause —
  on any page: a new search drops the offset (back to the first page) and still waits
  (`lib/listFilter::onlyTextChanged`, #80); any other filter change also goes back to the first
  page. The lists sort by the server's default (no column sorts). **The contract is data** (#80):
  every facet enum, sort field, default sort/order and the default/max page size come from
  `api/listMeta.json` (generated by a server test from its `ListSpec`s, never edited by hand —
  [`lists.md`](lists.md#the-contract-as-data-80)) through `lib/listMeta` (`listEnum`, `listSort`)
  and `lib/facets::listFacet(list, key)`; the SPA repeats none of them (the events list's `target`
  offers its enum without the kinds that never fail an event, `lib/errors::EVENT_TARGETS`). A facet offers an enum's values, the
  tag store's tags, or — **open-valued** (the contract's `open_facets` — a `null` enum alone may be a picker, state's `partition`: model, time zone, client,
  author, plugin, namespace, an api_call's service and method, an instance's service and
  authorization) — the values the facet route counts across the **whole list**
  (`GET /api/facets/{list}/{field}`, the list API's `facet`, `useListFilter`'s `facetRead`), most
  frequent first and each with its count, plus the selected ones; never only the shown page's.
  **When they are read:** in the same load as the page (so after the typing debounce, latest load
  wins, `background` on a refresh), each open facet only when its own request moved
  (`lib/listFilter::facetParams`: the list's parameters without the facet's own filter, the
  offset, limit and sort, which the server ignores) — so paging, sorting or picking the facet's
  own value asks nothing — and every one again on a write or the tab's return. A failed facet
  read never fails the page: when its request moved it drops the old values (they counted other
  filters; the facet offers only the selected ones and is asked again next load), a failed
  refresh of the same request keeps them. **The filter bar** (`components/filters/FilterBar`,
  #80; state and keys `composables/useFilterBar`, the pure half `lib/filterTokens`) is every
  list's one filter UI, GitLab-style — no chips, no facet panel, whatever the list's size. One box:
  free text is `q` (a list without `q`, the run log, takes none); a word that starts a facet key
  offers the list's keys (its facets, plus `tag_mode` once a tag is picked), `key:` the key's
  values in a WAI-ARIA combobox (`role="combobox"`, `aria-expanded`, `aria-controls`,
  `aria-activedescendant`; `listbox`/`option`) — an enum's from the contract, the tag store's
  tags, an open facet's the facet route's (read as above, never per keystroke) filtered here by
  what is typed (value or label, case-insensitive). An open facet also offers the typed text itself
  ("use …", last, so Enter takes the first matching value; a facet the server parses as a slug —
  the run log's `endpoint` — only when the text is one), so a value beyond the answered 100 is
  still a filter; `truncated` shows "More values
  exist than shown — type the full value and pick “use …”" (typing only narrows the answered values). The value is not checked here (a malformed one, say a run log `endpoint`
  that is no slug, gets the list's `400` in the error line, and the token is removed like any
  other). A picked value is a **token** — one per selected value, `tag_mode: all` while the tags
  are all required — so tokens ↔ the URL keys round-trip and the bar adds no parameter. Keys:
  arrows move (a key list starts on no option, so Enter in free text picks nothing; a value list on
  the first), Enter picks (a key completes to `key:`, a value becomes a token, the free text before
  it stays the search), Escape closes the list, Backspace in an empty box removes the last token;
  a token is two buttons — its label edits it (click, or Enter/Space when focused; Backspace or
  Delete there removes it) and `×` removes it. **Editing** puts `key:value` in the box with the
  value selected and offers every value of the key, the current one active; picking one (or
  another key's value, the key retyped) replaces the token in place, Escape or leaving the box
  ends the edit unchanged and gives the box its free text back. **Freshness** is #47's: a paged list re-reads on mount, on every
  change of its own query, on every `invalidateLists` (registered while mounted,
  `lib/freshness::addListRefresh`; a write while a read is in flight reads again once it lands —
  `useLatestLoad::reload`) and when the tab comes back unless its last read settled (a failed
  one too) less than `MIN_RETURN_AGE_MS` ago (#80: the same rule as the cached values,
  `useLatestLoad::returned`; the page, filter and sort stay); refreshes are `background` reads and the
  latest load wins, so an older read never overwrites the page of a newer query. Lists of kinds
  that are not taggable page the same way: **Delegation** (`views/McpClientsView`, `kind=mcp`
  fixed: `client` — `unknown client` without a name —, `refreshed`) and **Changes**
  (`views/ChangesView`: `kind` — re-pinned dependents left out —, `change`, `author` — "you" or a
  short user id, `none` —, `plugin`, `none`; a set matches a value when any entry carries it;
  `lib/changes::changeSetFacets`). **Caches and pickers** that need every row
  (`stores/cachedList`: definitions and tags, so forms, pickers, detail views and the tag facet)
  page through with `limit=500` until `offset + items.length >= total` (`api/pages::readAll`, each
  API module's `list`); a list view's page is a separate read. Only the **Expiring** page filters
  client-side (`useLocalFilter`, same URL keys, no paging): `/api/expiring` is one report whose
  counts the navigation needs whole.
- **Expiring items have one page and two nav badges, nothing else** (#66, #77). `stores/expiring`
  caches `GET /api/expiring` (one `cachedValue`); `components/NavSidebar` fetches it in setup and
  holds it for the app's life, so the badges need no fetch of their own and show the server's
  `badge` as is: "< 7 days" (`error` tone) = `badge.week` (expired + within 7 days), "< 30 days"
  (`partial`) = `badge.month` (that plus within 30 days, except `routine` items), each hidden at
  zero. **It re-reads only after a write that may move it** (#77): it is registered as a list that
  follows `expiry` writes (`registerList(…, "expiry")`), so a definition or tag write leaves it
  alone, while these say `invalidateLists("write", {expiry: true})` — `stores/tokens` (mint,
  revoke), `stores/authorizations` (every write — a space draft is listed — and `revoke`),
  `stores/runners` (register, revoke, delete), `stores/grants` (an MCP grant's revoke), a Changes
  decision and any save-and-apply (`?apply=true` in `createResourceStore`: the set may hold an
  authorization draft), a plugin's apply (every one, even with nothing drafted: a secret for a live object sets its
  credential and expiry at once while the object reports `unchanged`) and uninstall (they draft
  authorizations); the tab's
  return refreshes it like every list, and the page's mount re-reads it. `views/ExpiringView` (nav
  "expiring") lists what the server sends — no client-side visibility rule — filtered by `due`
  (bucket), `kind` and `scope`: runners only while not connected (a connected one renews its own
  token; the row offers "reconnect or re-register", an expired one "re-register"), and an expired
  item until retention would remove it (`SY_RETENTION_DAYS` after it expired; `0` = for good) — an
  expired runner until it is revoked or deleted. Each row shows the expiry relative to the server's
  clock and as a date, highlighted by bucket. That clock is the report's `now` plus the time since
  the report arrived (the store's `receivedAt`, so a report the nav read long ago, or a mount whose
  re-read fails, still gives the server's current time; `composables/useServerClock`, ticking every
  30 s while the page is mounted — no polling, reads stay #47's), and each row is moved on from it
  (`lib/expiring::itemAt`: its bucket by the server's rule, `bucketAt`, and the server's `routine`
  kept only while the row stays in the bucket the server judged), so an open page moves rows on as
  they expire (the nav badges keep the report's badge until the next read). A row is keyed by kind,
  id and grant (`rowKey`: one MCP client may have several grants). Each row links to its kind's own
  page to renew (tokens, the authorization's edit form — a draft also `/changes` —, runners,
  delegation) and revokes through **its kind's own store** after `ConfirmButton`
  (`stores/expiring::revoke` → `tokens`/`authorizations`/`runners`/`grants`, so that store's state
  stays consistent — the authorization list takes the revoke's answer; none for a draft or a
  client without a grant, `lib/expiring::canRevoke`). An MCP client is reported only with its grant (a grantless dev-login connection is not listed). The
  server alone decides what is **routine** (the item's `routine` flag: an MCP client in `month`,
  whose connection lives at most 30 days and renews on each sign-in): it is listed, but not counted
  in the "< 30 days" badge, and its row stays neutral; every MCP client row says it renews on
  sign-in.
- **Errors is one nav entry with two pages, a badge per section, nothing to dismiss** (#67).
  `views/ErrorsView` (nav "errors", `/errors` → `/errors/state`) holds the tabs **state**
  (`views/ErrorsStateView`, `GET /api/errors/state`: what is broken now — each row links to its
  object's page, `lib/errors::stateLink` (a skill to its edit form, a runner to the runners list);
  facets `tag`, `kind` (all eleven badge kinds plus `agent_memory`, #65 — a memory file merged from
  concurrent runs, counted on the agents badge and linked to the agent's `#memory` section; kinds
  read in words, `lib/errors::stateKindLabel`), `target` (the badge kind an item counts on — an
  `agent_memory` item on `agent`), `scope`, `code` (`lib/errors::CODE_LABELS`, #88
  added `pack_rule`, `protocol_refused` — `since` is the refusal — and `check_failed`, a transient
  store failure in neutral-warning tone like `offline`); sort `kind`/`name`/`since`) and **events** (`views/ErrorsEventsView`, `GET /api/errors/events`: what failed, `at` the failure time — a run
  links to itself, a firing to its schedule, a delivery to its hook, each also to its run; facets
  `kind`, `target` (the kind a badge counts the event on — `lib/errors::EVENT_TARGETS`, without
  instance, runner, service, api_call and skill, which only break: a method's runs count on their
  endpoint), `scope`, `status`; newest or oldest first), both
  `useListFilter` lists with the sort in the URL (`composables/useListSort`,
  `components/filters/ListSort`; the State page's key list uses the same pair, #88).
  `stores/errors` caches `GET /api/errors/count`; the nav holds it like the expiry report, so its
  badges refresh on every write and the tab's return, and opening the section re-reads it — no
  polling. **Each section whose objects can break or fail** — services, instances, api calls,
  scripts, commands, agents, skills, endpoints, hooks, schedules, runners (`NavItem.errors`) — **has its own badge**: that kind's
  `state + events` (`stores/errors::kindBadges`), error tone, hidden at zero, titled "N broken, M
  failed". The badge is a link of its own, laid over the row beside the section's link (an `<a>`
  cannot hold another), so the label still opens the section and the badge opens the Errors page
  filtered to what it counts (`lib/errors::badgeLink`): `/errors/state?target=<kind>` when the kind has
  broken state (`target`, not `kind`: the agents badge counts memory conflicts too) (it stays until repaired and explains the failures it causes), else
  `/errors/events?target=<kind>`. Its `aria-label` names count and section ("N errors in
  scripts", `lib/errors::badgeLabel`) and it shows a focus outline. A run's detail lists its
  `errors[]` (`components/RunErrorList`): the failed items, then the run's own failure (no index);
  a run the server ended outside its body (a lost or revoked runner) records one bare run-level
  object instead, read as a one-row list (`lib/runErrors::runErrorList`, #88).
  The **Errors item keeps the total** badge
  (`state + events`, the tabs' counts, not a link of its own): the sections are spread over three
  nav groups, so one number says at a glance that anything is wrong. The server decides whose
  items are listed.
- **The run log is a #64 list like the others** (`views/RunsView`: `useListFilter` with
  `freeText: false` — it takes no `q` — and `ListFilters`): its bar offers `status` (the
  contract's enum) and `endpoint` (the endpoints the log holds, a deleted one's too: the facet
  route under the other filters, with counts); `?status=&endpoint=&offset=` in the URL as before
  (a status outside the enum is the list's `400`, no longer read as the default). Freshness, paging
  and the return rule are the paged lists'. `stores/runs` holds only the open run.
- **Script state is browsed per partition and edited at the version it was read** (#81,
  [`scripting.md`](scripting.md#browsing-and-editing-state-issue-81)). `views/StateView` (nav
  "state") picks a partition from `GET /api/state/partitions` — space, "personal (yours)", and each
  of the caller's own draft layers (an `admin`'s: every one; another user's is a plain `404`, so a
  listed draft layer is always writable) labelled by the object it drafts and its author
  (`lib/state::partitionLabel`) — kept in the URL as `?partition=` (left out for `space`; picking another one drops the filter, since
  namespaces differ). `components/state/StateKeyList` (keyed by partition) is a #64 list: `q`, the
  `namespace` facet (open: the facet route over the partition, #80), `mode`, and `origin` in a draft layer, plus a
  sort bar (`components/filters/ListSort` + `composables/useListSort` over
  `lib/state::STATE_SORT` — the Errors lists' pair; `sort`, `order` in the URL, a sort change goes
  back to the first page); an inherited key is marked. A row opens `views/StateEntryView`
  (`/state/entry?partition=&namespace=&key=` — free text, so never path segments): metadata, the
  value in `DataViewer` (a `value` entry only; a `hash` entry shows that it is never shown) and,
  only where the partition is `writable`, `components/state/StateEntryEdit` — the value in
  `CodeEditor` (YAML or JSON), or "replace secret" (a password field, cleared once sent) for a
  `hash` entry, the TTL (no expiry / an amount of a unit, `PATCH`) and delete (`ConfirmButton`).
  Every edit — value, secret, TTL and delete (a query parameter on `DELETE`) — sends
  `expected_version` = the version the page loaded; a `409` shows "changed meanwhile — reload"
  instead of the server's text and keeps the entry shown, and reload resets the forms. "add key"
  (`StateNewKeyForm`) sends `expected_version: 0`, so an existing key is refused, not overwritten.
  Valid JSON is sent as typed (`value_json`, so `8.0` stays a float); YAML as its parsed value. An
  integer beyond 2^53 (a script's `u64` id) is shown and edited as exact JSON text — read with its source
  (`api.withSource` in `api/client.ts`, cut and indented by `lib/rawJson`) and sent back verbatim
  (`RawJson`), never a JS `number` — while YAML holding one, or JSON outside `i64..=u64`, is refused
  (`lib/state::valueContent`). A TTL that rounds below 1 ms is refused "at least 1 millisecond".
- **An agent's memory is a section of its page, edited at the version it was read** (#65,
  [`agents.md`](agents.md)). `components/agents/memory/AgentMemoryPanel` is the agent page's
  `DetailSection id="memory"` (`/agents/:slug#memory` — the Errors and Memory pages link there; the
  router does not scroll, so `AgentDetailView` scrolls to the hash once the page has rendered). It
  reads `GET /api/agents/{slug}/memory` (`useViewLoad`: on mount and on return) and shows usage
  against the limits, the files (brief, version, size, changed at and by — a run links to its run,
  a person is "you" or a short id: the API names no one —, a conflict pill), the index a run
  starting now gets (collapsed) and the change log. A `404` (the caller may not read it: a space
  agent's takes `agent.<slug>.read|write` or `admin`, a personal one's its owner — never another
  user's `admin`) says so instead of an error; `max_files: 0` says memory is off. Edit, delete,
  "new memory" and acknowledge follow the answer's `can_write` (presentation only). A file opens
  below the table (`AgentMemoryFile`): its text, a merged one's marker lines and its two halves
  drawn apart (`MemoryContent`, `lib/memory::conflictLines`) — a writer resolves it by editing the
  halves into one and saving, which clears the flag. Every save sends `base_version` = the version
  it read (`null` creates) and a delete `?base_version=`; a stale one (`409 memory_conflict`,
  `lib/memory::staleVersion`) changes nothing: the file is read again and the stored text and
  yours shown as a line diff (`components/code/LineDiff`, the change-set diff's renderer), to
  "take stored and edit on" (its text, at its version) or "save mine over it" (yours, at the
  stored version; "recreate" once deleted meanwhile). A `422` shows the refusal's message; the
  format rules (`lib/memory::fileError`, `contentError`) are mirrored only as inline hints — the
  server decides. `AgentMemoryChanges` is the #64 list `GET …/memory/changes` (search over file and
  briefs, facets `kind` and `unread`, its query under `mem_` in the agent page's URL; no sort bar —
  `useListSort` has no prefix, newest first is the default); a writer with unread changes opens it
  filtered to `unread` unless the URL already filters it. A row's time opens its before/after diff
  (`GET …/changes/{id}`, `MemoryChangeDiff`). A writer acknowledges the selected unread rows
  (`{ids}`) or "all unread" — every unread change up to the newest unread one listed (`{through_id}`
  = the loaded rows' highest unread id, older pages included; never read again on click, so a
  change logged since the list loaded stays unread; disabled with none listed, while the list loads,
  and under any filter but `unread=true` — a kind or a search would hide unread changes it
  acknowledges for everyone; its title says to clear filters, selected rows still go by id); who and when shows per row
  (acknowledgement is global, not per person). Every memory write calls `invalidateLists`, so the
  log, the Errors badges and the unread badge refresh. **The unread badge**: `stores/memoryUnread`
  caches `GET /api/memory/unread` (only agents the caller may write), held by the nav like the
  Errors counts — refreshed on every write and the tab's return, no polling: the agents row shows
  `total + conflicts` (a merged file stays a conflict after its change is acknowledged, until
  saved) in read tone beside its errors badge (both laid over the row in one flex box), linking
  to `views/MemoryView` (`/memory`, also a nav item under activity): the agents with unread
  changes or conflicts, each opening its memory section. Draft layers (`?layer=`) are not shown in
  the UI (the API and MCP read them). The agent form sends `memory: {max_files, max_bytes}` only
  for a field set off its default (10 / 131072, the placeholders; `lib/memory::memoryLimitsOf`),
  and the loaded value unchanged when untouched, so an old hash holds.
- **A write body is built field by field where the server refuses unknown fields**
  (`deny_unknown_fields`: instances, authorizations, external apps, variables, plugin apply): a
  form never spreads a fetched view (with its `slug`, `scope`, `tags`, `broken`, …) into the body —
  `lib/instances::toInstanceBody` for instances.
- **The switchyard skill** (#48): **Delegation** and **Access Tokens** both show
  `components/SkillDownload` — a plain `<a download>` to the public `/skill/switchyard.zip` (not
  through the API client) with its install line; the zip is built by this server, so it matches its version.
