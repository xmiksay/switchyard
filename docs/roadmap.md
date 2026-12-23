# switchyard — roadmap

`api2mcp` se mění na **switchyard**: události (webhook, MCP, člověk v UI) směruje Rune skriptem
na akce (API volání, příkaz, AI agent). Commandy a agenti běží na **runnerech** (PC vývojáře
nebo k8s Job). Switchyard nahrazuje `projects/personal/agent`.

Návrh: [`design.md`](design.md), identita a připojení: [`identity.md`](identity.md). Původní návrh api2mcp: [`../plan.md`](../plan.md) (historie).

---

## 1. Rozhodnutí

| Téma | Rozhodnutí |
|---|---|
| Základ | Evoluce `api2mcp` v témže repu. Breaking, bez kompatibility s 0.1. F13 migruje později, ručně. |
| Název | `switchyard`: repo `xmiksay/switchyard`, binárky `switchyard` a `switchyard-runner`, prefix `SY_`, image `ghcr.io/xmiksay/switchyard{,-runner}`. |
| Skriptování | Rune (async). Rhai se odstraní, stávající skripty se přepíšou ručně. |
| Definice | DB je zdroj pravdy, editor v SPA, import/export YAML packů. |
| Prostory | Jeden sdílený space a osobní prostor každého uživatele. Osobní definice vidí space, space nevidí osobní. Osobní stíní space. |
| Credentials | Auth provider ve space i osobní. Osobní má u volání uživatele přednost. |
| Login a práva | Jen OIDC. Permission stringy `<kind>.<slug>.<verb>` přímo z IdP claimu, snapshot při loginu. Na vlastní výtvory má uživatel plné právo. |
| Space hook | Plná práva ve space. |
| Exekuce | Server nic nespouští. Runner daemon (odchozí WS) a k8s Job (image z definice). |
| Nasazení | Server v k8s, 1 replika ve v1. |
| Claude účet | Osobní runner = login vlastníka a smí obsluhovat i space runy (malý tým). Firemní nasazení = token přes `provider_auth`. |
| Bez runneru | Fronta do `queue_ttl`, pak `expired`. |
| Agent runtime | Trait `AgentRuntime`. Ve v1 jen Claude Code, další CLI (entanglement, Codex…) později. |
| Agent definice | system prompt, runtime, model, effort, budget, skills, subagenti, setup kroky (checkouty jako v GH Actions), allowlist nástrojů. |
| Agent režimy | `oneshot` s JSON schema a interaktivní `session` s plochým chatem. |
| Agent ↔ API | Jen přes MCP endpoint s run tokenem. Credentialy agent nikdy nedostane. |
| Restart serveru | Runy na runnerech pokračují. Rune skripty na serveru → `interrupted`. |
| Webhook presety v1 | Generic HMAC, static token, GitHub, GitLab. |
| Definice × instance | Definice nese jen „jak“, nikdy token. Instance (run, připojení) nese identitu a mintuje krátkodobé tokeny až při použití. |
| Externí aplikace | `external_app` (IdP i forge), instance aplikace (`delegated` / `oauth` / `token` / `app`), instance API/MCP/repozitářů = definice + instance aplikace + scope; práva `use`/`call` a schvalování skriptů na hash (definer rights). Toky OBO, token exchange, client credentials, app installation, authorization code. Delegace jen z tokenu v requestu (krátká) nebo z grantu session/MCP. Dlouhé běhy přes nedelegované instance aplikace a systémové tokeny. |
| Repozitáře | Definice nad forge app s identitou `app` / `user`, připojují se k agentovi. Klonuje runner, token obnovuje přes server. |
| Externí MCP | Definice nad externí app, připojuje se přímo k agentovi. I4 pro ně vědomě neplatí. |
| Secrets | Šifrované v DB (AES-GCM, klíče z `SY_SECRET_KEYS`, rotace). |
| Tokeny | Limity na run (`max_budget_usd`, `effort`), model per agent a denní limity z `total_cost_usd`. |

---

## 2. Fáze

Priorita: **hooky, akce a MCP**. Agenti mohou přijít pomalu, kompatibilita s během `agent`
není potřeba (`agent` běží, dokud ho Fáze 8 nenahradí).

Každá fáze je jeden issue, jedna větev a jedno PR. Musí projít `make verify` a ve stejném PR
aktualizovat `.claude/CLAUDE.md`, `docs/architecture.md`, `README` a `.env.example`.

### Fáze 0 — Přejmenování
Repo, crate, binárka, prefix `SY_`, image, cookie `sy_session`, dokumentace.
**Hotovo:** `make verify` zelené, `rg -i 'api2mcp|A2M_'` najde jen historii.

### Fáze 1 — Rune místo Rhai
Modul `script` na Rune, port stdlib, golden test host API, přepis `examples/` a
`docs/scripting.md`.
**Hotovo:** stávající skriptové testy projdou v Rune ekvivalentu, sandbox test (žádný fs,
síť ani env), nekonečná smyčka skončí na instrukčním budgetu.

### Fáze 2 — Identita, scope, oprávnění
Jen OIDC, snapshot claimu s TTL, `authz`, `owner_id` → scope, stínění, osobní i space
credentialy, přepínač Space/Moje v SPA. Migrace: stávající data → osobní definice vlastníků.
**Hotovo:** integrační testy matice (scope × verb × wildcard × superadmin), stínění, výběr
credentialu a `tools/list` bez nepovolených toolů.

### Fáze 3 — Webhooky
Entita `hook`, 4 presety, dedupe, 202 + asynchronní skript, retry policy, `event()`.
Zavede základ sjednocených `runs` (stavy `queued`/`running`/terminální, `parent_run_id`,
watchdog `max_duration`), na kterém staví Fáze 4.
**Hotovo:** platný i neplatný podpis pro každý preset, duplicitní doručení, limit payloadu a
retry jen před prvním zápisem.

### Fáze 4 — Runy, runner daemon, commandy
Sjednocené `runs` (lease, stavy `dispatched`/`waiting_input`/`expired`; základní stavy a
`parent_run_id` zavedla už Fáze 3), entita `runner` a registrace tokenem,
WS protokol, binárka `switchyard-runner daemon`, dispatch podle labelů, fronta s
`queue_ttl`, entita `command`, vynucení limitů na runneru.
**Hotovo:** integrační test se skutečným runnerem v procesu: command proběhne, timeout zabije
procesní skupinu, ztráta heartbeatu → `interrupted`, `queue_ttl` → `expired`, výstup se ořízne
a v env jsou jen povolené proměnné.

### Fáze 5 — Agent oneshot, skills, subagenti, setup
Entity `agent` a `skill`, `AgentRuntime` + `claude_code`, generování workspace (`.claude/`,
`.mcp.json`), `setup` kroky (checkout URL a local worktree, run), run token a MCP do agenta,
`agent()` v Rune, oneshot přes MCP, skills jako MCP prompty, `total_cost_usd` a limity.
**Hotovo:** testy s fake `claude` (přehrává nahraný stream-json) pokryjí úspěch, schema
violation, `setup_failed`, timeout, pád a překročení limitu. Test workspace ověří, že se
nenačte `~/.claude` hostitele.

### Fáze 6 — Session a chat UI
`session()`, `session_send()`, stdin přes WS, `waiting_input`, idle timeout, „Pokračovat“ přes
`--resume` ve stejném workspace, plochý chat se sbalenými subagenty, autor zprávy.
**Hotovo:** fake-claude testy multi-turnu, idle timeoutu, Stopu a pádu uprostřed turnu. Vue
testy sbalování podle `parent_tool_use_id`.

### Fáze 7 — k8s Job runner
Server zakládá Job (image z definice, init container s runnerem, jednorázový token),
ServiceAccount a RBAC, úklid Jobů. Helm chart v deploy repu není součástí tohoto repa.
**Hotovo:** integrační test proti `kind` clusteru v CI (nebo dokumentovaný ruční test, pokud
CI cluster nezvládne — uvést v PR).

### Fáze 8 — Náhrada `agent`
Pack GitHub/GitLab: hook → skript → session agent se setup checkoutem → komentář přes
api_call. Provoz vedle `agent`, přepnutí webhooků a vypnutí `agent`.

### Později
Tool approvals v chatu, další agent runtimes, více replik serveru (LISTEN/NOTIFY), GitHub App
a GitLab app tokeny, správa rolí v aplikaci (pokud claim nestačí).

### F13 (api2mcp 0.1.x)

F13 nasazuje `ghcr.io/xmiksay/api2mcp` a Image Updater povoluje jen tagy `^0\.1\.\d+$`.
Switchyard publikuje `ghcr.io/xmiksay/switchyard` od `0.2.0`, takže F13 nic nezasáhne.
Hotfixy 0.1.x se tu dělat nebudou: F13 buď převezme fork stávající verze (od tagu `v0.1.0`
nebo aktuálního `master` před Fází 0), nebo přejde na switchyard. `f13/deploy` beze změny.

---

## 3. Výhodnost

Nejbližší nástroje: **Windmill** (skripty, flows, webhooky, workery, SSO, MCP), **n8n**,
**StackStorm/Rundeck**. Windmill pokrývá zhruba 70 % rozsahu včetně modelu workerů.
Switchyard ho v šíři neporazí. Má smysl, jen pokud je důležité tohle:

1. **Claude Code jako běžná akce**: připravený workspace (checkouty, skills, subagenti),
   interaktivní session s chatem a oneshot se schematem. Jinde je „AI krok“ jen volání LLM API.
2. **Kurátorované MCP s invarianty**: agent dosáhne jen na vybrané API a credential nikdy
   neuvidí.
3. **Jeden model práv z IdP** pro UI, MCP, webhooky i runnery. Skills a agenti sdílení v týmu.
4. **Delegovaná identita (OBO / token exchange)**: API se volá jako konkrétní uživatel
   s jeho právy v downstream systému a auditem na obou stranách. Pro firmu s Entra ID je to
   hlavní argument, protože nevznikají sdílené servisní tokeny s plnými právy.
5. **Runner na PC vývojáře** s jeho repy a jeho Claude účtem. Vývojáři nepotřebují sdílenou
   infrastrukturu, a přesto mají společné definice.

Pokud tyto body nejsou podstatné, levnější cesta je Windmill + vlastní Claude Code worker.

## 4. Slepá místa a rizika

Vyřešené v návrhu: izolace secrets serveru (runnery), I4 u agenta (jen MCP), běh v k8s
(server nic nespouští), náklady (limity a cena na run), zahlcení (fronta), retry s vedlejšími
efekty (retry jen před zápisem), zastaralá práva (TTL), únik konfigurace hostitele
(`--setting-sources project`).

Otevřená a přijatá rizika:

1. **Prompt injection.** Text z webhooku (PR, issue) jde do agenta s nástroji na PC
   vývojáře, pod jeho uživatelem a s jeho git credentials. Space hook má plná práva.
   Zmírnění: payload se předává jako označená data (ne jako instrukce), agenti spouštění
   z hooku mají úzký `allowed_tools`, osobní runner jde omezit na runy vlastníka (label).
   **Zbytkové riziko je reálné** a týká se hlavně veřejných repozitářů.
2. **Claude předplatné pro space runy.** Osobní runner obsluhuje i runy spuštěné někým jiným
   ve space. Přijato pro malý tým. Pro firmu `provider_auth` s tokenem. Podmínky Anthropic je
   potřeba ověřit při firemním nasazení.
3. **Runner na PC = práva vývojáře.** Agent může cokoli, co může uživatel PC, v mezích
   permission mode Claude Code. Bez sandboxu (bubblewrap) to v1 nevynucuje.
4. **Jedna replika serveru.** Restart podu přeruší Rune skripty a na chvíli i streamy
   (runner se znovu připojí). Dlouhé skripty by proto měly být tenké a dlouhou práci nechat
   v commandu nebo agentovi.
5. **Stínění.** Nová osobní definice tiše změní chování existujících osobních skriptů.
   Zmírnění: scope v run snapshotu a v detailu runu.
6. **Formát stream-json** se mění mezi verzemi CLI. Tolerantní parser, fixtures z reálné verze
   a verze CLI uložená na každém runu.
7. **Entra ID app roles:** hodnoty s `*` a jejich počet je potřeba ověřit. Pokud narazí,
   používat wildcard role místo per-slug.
8. **Rune:** malá komunita. Přesný pin verze a host API za tenkou vrstvou. Přepis z Rhai stojí
   čas bez nové funkce.
9. **Rozsah.** Fáze 0–8 jsou dohromady víc práce než celý dosavadní api2mcp. První nová
   hodnota (webhooky) přichází ve Fázi 3, po Rune a právech.
