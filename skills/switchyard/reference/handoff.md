# What only a human can do

The control plane cannot do the steps below, on purpose. Do not look for a workaround: name the
step, the page and the exact values, and ask. Pages are named as the UI's navigation shows them
(lowercase). Most space-side steps need an `admin`; approving needs an `approver` or `admin`.

| Step | Who | UI page | What to ask for |
|---|---|---|---|
| **Approve** a change set | approver/admin | **changes** → the set → approve | Every space write is a draft; drafts connected by references (a script and the endpoint listing it) go as one set. With four eyes off, an approver/admin can also save and approve at once in the UI. |
| Create or rebind an **instance** | the owner (space: editor/admin, a draft to approve) | **instances** → new / edit | Service + authorization (none for a public API) + origin. Deleting one is there too. |
| Create an **authorization** | the owner (space: admin) | **authorizations** | Kind `token` (a stored value with expiry), `app` (client credentials of an **external app**, space only), `delegated`. |
| Set a **scope variable**'s value | the owner (space: admin) | **variables** | The name your command or agent lists in `vars`, its scope. Write-only: nobody reads it back; `var.list` shows only names. |
| Create a **hook** | admin | **hooks** → new | Slug, target script (approved, space), verify preset, secret, limits, enable. Enabling runs the static check (script takes `{}`, nothing reachable is `delegated`). The hook's page shows its URL, deliveries, **replay** and redeliver. |
| Create a **schedule** | admin | **schedules** → new | Slug, target script, `args`, 5-field `cron`, `timezone`, enable. |
| Install / configure / uninstall a **plugin** | admin | **plugins** → the plugin | Its config (e.g. a token); then approve its drafts in **changes**; then set its hook's secret and handler. |
| Mint a **token** | anyone, for themselves | **tokens** | Either **control plane** (reaches the control plane and every endpoint its owner may call) or **endpoints** (restricted to listed endpoints, or all), never both. Space tokens (no person, always expiring) are an admin's. Shown once. |
| Connect an MCP client over OAuth | the user | the client's own login flow; **delegation** lists and revokes connections | Per endpoint (`https://<host>/mcp/{slug}`) or the control plane (`https://<host>/mcp`). |
| Register a **runner** | admin (space) / owner (personal, only when the server sets `SY_PERSONAL_RUNNERS`) | **runners** | Name, labels; the token is shown once with the daemon command. Labels a command or agent will ask for. |
| Edit or acknowledge **agent memory** | `agent.<slug>.write` / admin / owner | **agents** → the agent → memory; **memory** lists unread changes | — |
| Edit **script state** | see rights | **state** | Also possible over MCP (`state.set` …) with the same rights. |
| Continue a **session** agent's chat | `agent.<slug>.write` / admin (space) / owner (personal) | **agents** → the agent → sessions | `agent.test` only starts it. |
| See **broken** definitions and failures | member (own), admin (space) | **errors** | — |

## Possible over MCP after all

- Script state: `state.*` (space partition writes need `admin`).
- Tags: `tag.assign` on anything you may change; tag definitions are `admin`'s.
- Reading agent memory: `agent.memory.list|get`.
- Listing instances and authorizations (metadata), variable names.

## Not possible over MCP (UI / session `/api` only)

- **Runners**: no MCP tool lists runners or their labels. Ask which labels exist; `runner.labels:
  []` runs on any runner of the definition's scope.
- **The Errors page** and **hook deliveries / schedule firings**: UI or the session `/api` only.

## Ordering pitfalls

- Plugin first, then your own objects — a plugin's slug you already took fails the install
  (`409 plugin_conflict`).
- An instance must exist before an endpoint or script can name it; ask for it right after the
  service is created (or approved).
- Deleting: remove the reference, get it approved, then delete the object; an instance before
  its service.
- The UI re-reads its lists when a page is opened or the browser tab regains focus; something
  you created over MCP appears then, without a reload.
