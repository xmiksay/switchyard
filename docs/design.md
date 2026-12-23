# switchyard — návrh

Cílový návrh. Pořadí implementace a rozhodnutí jsou v [`roadmap.md`](roadmap.md).
Současný stav kódu popisuje [`architecture.md`](architecture.md). Ten se aktualizuje s každou
fází.

```
 webhook ─┐                                      ┌─► api_call ──► upstream HTTP (server)
 MCP     ─┼─► switchyard server ── Rune skript ──┼─► command ──┐
 UI      ─┘   (k8s, 1 replika, nic nespouští)    └─► agent   ──┴─► runner (PC daemon | k8s Job)
```

---

## 1. Definice

| Entita | Obsah |
|---|---|
| `service`, `api_call` | Jako v api2mcp, `owner_id` → scope (sekce 2). `auth_provider` se ruší, auth dodává instance API ([`identity.md`](identity.md) §1). |
| `script` | Rune zdroj, deklarované závislosti (api_calls, commands, agents), budgety. |
| `command` | argv šablona (žádný shell), typované parametry (hodnota nesmí začínat `-`, pokud to parametr výslovně nepovolí), `runner` selektor, `image` (k8s), `env` allowlist, `env_from` (credential z autorizace), `max_duration`, limity výstupu. |
| `agent` | `repositories[]`, `mcp_servers[]` (externí MCP), `runtime` (v1: `claude_code`), `mode` (`oneshot` / `session`), `account` (autorizace s Claude účtem, povinné), `model`, `effort`, `system_prompt`, `prompt_template`, `skills[]`, `subagents[]` (členové balíčku agenta), `allowed_tools`, `disallowed_tools`, `permission_mode`, `setup[]`, `output_schema` (oneshot), `max_budget_usd`, `idle_timeout`, `max_duration`, `queue_ttl`, `runner` selektor, `image` (k8s). |
| `external_app` a jeho instance, `repository`, `mcp_server`, instance API/MCP/repozitářů, `access_token` | Viz [`identity.md`](identity.md). |
| `endpoint` | Explicitní seznam toolů, aliasy, rozpočty, strop read/write; zveřejní se přes MCP i HTTP API (sekce 9). |
| `skill` | `description`, tělo `SKILL.md`, volitelné textové soubory. |
| `hook` | Preset ověření a secret (write-only), filtr událostí, cílový balíček, retry policy, limit payloadu. |
| `schedule` | Plánovaná úloha (cron): výraz, časová zóna, cílový balíček, argumenty, overlap policy. Sekce 6. |
| `runner` | Registrovaný runner: `kind` (`daemon` / `k8s`), labely, scope (space / osobní), token (sha256), poslední heartbeat. |

---

## 2. Scope a jména

- Každá definice i run má `scope_kind ∈ {space, user}` a `owner_id` (NULL pro space).
  Slug je unikátní v rámci druhu (`api`, `script`, `agent`, `command`, …) a scope.
- **Space kontext** vidí jen space a **nikdy nevolá osobní** definice ani instance.
  **Osobní kontext** uživatele U vidí nejdřív svoje, pak space. Space věci volá jen ty, na
  které má `call`. **Osobní stíní space.**
- Credential se nevybírá podle kontextu. Určuje ho instance API, na kterou se odkazuje
  ([`identity.md`](identity.md) §3). Žádný fallback osobní → space.
- **Závislosti space definic se rozlišují vždy ve space kontextu, bez stínění.** Stínění platí
  jen pro osobní definice.
- Run zaznamenává verze a scope každé použité definice (viz [`identity.md`](identity.md) §7,
  Verze). Stínění je tak v detailu runu vidět.

---

## 3. Oprávnění

- Zdroj: OIDC claim (`SY_OIDC_PERMS_CLAIM`, default `perms`) = pole stringů. Entra ID / xmiksay
  oauth: app roles. Keycloak: client roles. Při každém loginu se ukládá jako snapshot
  `users.permissions`, který používají MCP OAuth tokeny, systémové tokeny a osobní triggery.
- Hodnoty claimu (podrobně [`identity.md`](identity.md) §7):

  | Claim | Smí |
  |---|---|
  | `member` | přihlásit se, číst space definice, mít osobní prostor a runner |
  | `<druh>.<slug>.call` | volat konkrétní API (instanci), skript, agenta nebo command |
  | `<druh>.<slug>.review` | číst runy dané věci (ladění) |
  | `editor` | navrhovat a měnit drafty ve space |
  | `approver` | schválit a volat cokoli ve space |
  | `admin` | vše, včetně autorizací a secrets, hooků, cronů, runnerů a pluginů |

  Per-slug jsou jen práva volat (`call`) a číst runy (`review`), ostatní pokrývají obecné role.

  Např. `api.crm_obo.call`, `script.report_weekly.call`. Exact match, bez wildcardů. `admin` a `approver`
  volají všechno i bez nich. Auth nese
  slug instance (`crm_obo`). Bez `member` se
  uživatel nepřihlásí. Space nikdy nevolá osobní objekty, osobní smí volat space. Delegovaná
  instance jede vždy na tokenu toho, kdo běh spustil, za jiného nevolá nikdo
  ([`identity.md`](identity.md) §1).
- Na vše ve svém osobním prostoru má uživatel plné právo bez schvalování.
- Jediný kontrolní bod `authz::check(caller, kind, slug, verb)` s `verb ∈ {call, review}`, ostatní akce kontrolují roli.
  `resolve` vyřadí neschválené a nepovolené věci před sestavením planu, takže `tools/list`
  je nikdy neukáže.
- **Runy** čte jejich iniciátor, `<druh>.<slug>.review` a `admin`. `session_send` funguje jen do session ve stejném
  stromu runu.
- Snapshot má TTL (`SY_PERMS_TTL`, default 7 dní bez loginu → prázdná práva) a jde zneplatnit
  přes `switchyard user disable`.

| Volající | Práva |
|---|---|
| `Session` (OIDC cookie) | snapshot |
| `Oauth` (MCP klient) | snapshot vlastníka tokenu |
| `IdpToken` (access token login IdP přímo) | claim tokenu; jen klienti z `SY_OIDC_ALLOWED_CLIENTS` |
| `AccessToken` (systémový token, [`identity.md`](identity.md)) | uživatelský: snapshot vydavatele ∩ endpointy; space: výslovný seznam `*.call` práv |
| `Hook(space)`, `Schedule(space)` | žádná vlastní práva: spustí jen schválený cílový balíček, který běží na svém schválení |
| `Hook(user U)`, `Schedule(user U)` | jako U (co smí U volat ze space, smí i jeho triggery); delegace jen z trigger grantu U |
| `RunToken` (`sy_run_…`, MCP z běžícího agenta) | manifest agenta ∩ endpoint; delegované instance na delegaci iniciátora |
| `Cli` | vše |

---

## 4. Runy

Jedna tabulka `runs` pro všechny druhy. `parent_run_id` tvoří strom hook → skript →
command/agent → pokračování session. UI ho ukazuje jako odsazený seznam.

Stavy: `queued → dispatched → running ⇄ waiting_input → succeeded | failed | timed_out |
cancelled | interrupted | expired`.

Každý run vždy skončí v terminálním stavu:

- **Povinné limity.** `max_duration` musí mít každý skript, command i agent, `queue_ttl`
  každý command i agent. Bez nich nejde definici uložit.
- **Lease.** Runner drží lease na run a obnovuje ho heartbeatem. Když lease vyprší (runner
  zmizel), run přejde na `interrupted`. Když run ve frontě přeleze `queue_ttl`, přejde na
  `expired`.
- **Vynucení na runneru.** Runner zabíjí procesní skupinu (`setsid`, `SIGTERM`, po grace
  `SIGKILL`) při `max_duration` nebo `idle_timeout`, na Stop ze serveru a při vlastním
  ukončení.
- **Restart serveru** runy nepřeruší: runner se znovu připojí a pokračuje. Rune skripty běží
  na serveru, takže ty se při startu označí `interrupted`.

---

## 5. Rune

- Sandbox bez fs, sítě, procesů a env. Ven vede jen host API. Instrukční budget, wall clock
  hlídá watchdog, počet volání a bajty (I6) jako dnes.

| Host API | |
|---|---|
| `api`, `api_many`, `api_try` | jako dnes |
| `command(slug, args)` | `#{exit_code, stdout, stderr, duration_ms}` |
| `agent(slug, #{prompt?, skill?, vars})` | oneshot, JSON validovaný proti `output_schema` |
| `session(slug, #{prompt?, skill?, vars})` / `session_send(id, text)` | interaktivní session, nečeká |
| `event()` | payload a hlavičky webhooku |
| `now()`, `execution_start()`, json/yaml/regex/text/date | stdlib |

- I7 se ruší, zůstává jen pořadí výsledků fan-outu (`run_calls.seq`).
- Host API je za vlastní tenkou vrstvou, aby šel Rune vyměnit.

---

## 6. Triggery: webhooky a cron

### Webhooky

`POST /hooks/{slug}` (space), `POST /hooks/~{user}/{slug}` (osobní). Postup: ověření →
dedupe (`hook_deliveries (hook_id, delivery_id)` UNIQUE, id z presetu, vždy se sha256 těla) →
uložení → **202** → asynchronní skript. Jádro má jen dva obecné presety: `hmac` (header,
algoritmus, prefix, volitelný podepsaný timestamp s oknem) a `token` (jen hlavička, ne query, aby secret nekončil v logu ingressu).
Presety konkrétních služeb (GitHub, GitLab, Slack, Telegram…) dodávají pluginy (sekce 10).
Hook bez secretu nejde uložit. **Přehrát doručení:** uložené doručení (nebo vložený
payload) jde spustit proti draftu cílového balíčku, jen autorem draftu a s jeho právy.
Tak se hook otestuje end-to-end před schválením. Secret je write-only (UI ani API ho nevrátí). Retry jen při
selhání před prvním krokem se zápisem (api_call `write`, command, agent). Jinak `failed` a
ruční spuštění.

### Plánované úlohy (cron)

`schedule` spouští balíček podle cron výrazu (`0 7 * * 1-5`, časová zóna v definici).
Space schedule zakládá a mění `admin` a cílem je jen schválený space balíček. Osobní schedule
má každý `member` nad svými balíčky.

- Space cron nemá delegaci, cíl s delegovanou instancí (i tranzitivně) ohlásí statická
  kontrola při uložení.
  Osobní cron jede na trigger grantu vlastníka, pokud ho povolil ([`identity.md`](identity.md)
  §4), jinak platí stejná kontrola.
- **Overlap:** pokud předchozí run ještě běží, nový se přeskočí (`skipped`, viditelné v
  historii). Volitelně `overlap: queue`.
- **Výpadek:** zmeškané běhy se nedohánějí. Po startu se naplánuje jen nejbližší další.
  Volitelně `catch_up: last` spustí jeden zmeškaný.
- Scheduler běží v serveru (1 replika). Termíny drží v Postgresu (`next_run_at`), takže
  restart nic neztratí ani nezdvojí.
- Argumenty jsou statické v definici, šablona může použít jen `{schedule.fired_at}`.

---

## 7. Runnery

**První fáze:** commandy běží přímo na serveru (backend `server` za traitem `Executor`) a
jen schválené space commandy. Proces commandu má prázdné env, ale běží pod stejným uid jako
server, takže by mohl číst jeho prostředí přes `/proc`. To je přijaté, protože schvalovatelé
jsou důvěryhodní. Nástroje pro commandy (`curl`, `dig`, vlastní skripty) dodá **odvozený
image** (`FROM ghcr.io/xmiksay/switchyard`), který si provozovatel sestaví sám. Ten se později
stane základem image runneru. S runnery přibude backend `runner` a server pak nic nespouští.

**Cílový stav:** commandy i agenti běží na runnerech, jedna binárka `switchyard-runner` má
dva režimy:

- **daemon**: dlouho běží (PC vývojáře, VPS) a sám se připojí odchozím WebSocketem na
  `/runner/connect`, takže funguje i za NATem. Autentizuje se runner tokenem.
- **k8s**: server přes k8s API založí Job s `image` z definice. Binárku runneru dodá init
  container do sdíleného volume. Job dostane **job token** (`sy_job_…`, jiný než MCP run
  token agenta), který se spotřebuje prvním `hello`. Provede jeden run a skončí.

Dispatch: definice má `runner` selektor (labely, např. `claude`, `kubectl`). Server vybere
online daemon s odpovídajícími labely ve scope definice, jinak založí k8s Job, pokud to
definice dovoluje (`image` je vyplněné), jinak run čeká ve frontě do `queue_ttl`.

- **Space runner** registruje jen `admin`. Spouští jen schválené space věci. `image` k8s
  Jobu jen z allowlistu space.
- **Osobní runner** si zaregistruje kdokoli s `member`. Spouští **jen osobní definice svého
  vlastníka**: vlastní setup, rutiny a login. Space balíčky na něj nikdy nejdou, ani když je
  spustí vlastník.
- Osobní runnery jde pro celý space vypnout (`SY_PERSONAL_RUNNERS=false`). Osobní commandy a
  agenti pak nejsou dostupné.
- Labely runneru přiděluje server při registraci, runner je nehlásí sám. Scope (space /
  osobní) není label, plyne z registrace. Runner token má expiraci a jde revokovat v UI.
- **Přijatá důvěra:** runner, jeho provozovatel a schvalovatelé jsou důvěryhodní. Provozovatel
  vidí do runů na runneru (credentialy z `env_from`, tokeny v `.mcp.json`). Výsledek,
  `exit_code` a cenu hlášené runnerem server přijímá.
- **Identita runneru ≠ identita agenta:** daemon spouští commandy a agenty pod jiným uid,
  než pod kterým má svou konfiguraci a runner token (požadavek v dokumentaci runneru).
  Na jeden runner token smí být jedno živé spojení, druhé `hello` se odmítne a zaloguje.
- Runner dostává jen data potřebná pro run: definici, parametry, credentialy z `env_from`
  (jen commandy a setup kroky) a **run-scoped MCP token** pro agenta. Do DB ani k secrets
  serveru se nedostane.
- Výstup (stdout, stderr, stream-json eventy) streamuje runner na server po řádcích. Server
  ukládá `run_events` a přeposílá je do UI přes `/ws`.
- Protokol: JSON zprávy přes WebSocket (`hello`, `lease`, `heartbeat`, `event`, `stdin`,
  `cancel`, `finish`, `token_refresh`) s verzí protokolu v `hello`. Nekompatibilní runner se
  odmítne. **Každá zpráva se autorizuje proti dvojici (runner, lease)**, zprávu k cizímu
  runu server odmítne.
- Runner maskuje hodnoty z `env_from` ve streamovaném výstupu (jako GitHub Actions).

---

## 8. Agent

### Workspace

Každý run agenta dostane vlastní kořenový adresář `{runner_workdir_root}/{run_id}/`, který
**není git repo**:

```
{run_id}/
  .claude/
    agents/<slug>.md          ← subagenti z definice (z DB)
    skills/<slug>/SKILL.md    ← skills z definice + z volání (z DB)
    settings.json             ← generované: permissions z allowed/disallowed_tools
  .mcp.json                   ← switchyard endpoint s run tokenem + externí MCP z definice
  <checkouty ze setup kroků>  ← např. app/, infra/
```

Agent startuje v kořeni, takže skills a subagenti platí nad všemi checkouty a do cizího repa
se nic nezapíše. Session pokračující přes `--resume` použije týž adresář (runner ho drží
do `workspace_ttl` od konce session).

### Setup

`setup[]` funguje podobně jako steps v GitHub Actions a vykoná se před startem agenta.
Repozitáře připojené k agentovi (`agent.repositories`) se checkoutují automaticky. Setup je
potřeba jen pro jiný ref, cestu nebo přídavné kroky:

```yaml
setup:
  - checkout: { repository: app, ref: main, path: app }
  - checkout: { repository: infra, branch: "sy/{run_id}", path: infra }
  - run: { cmd: ["make", "deps"], cwd: app, max_duration: 5m }
```

- Klonování, cache a tokeny repozitářů popisuje [`identity.md`](identity.md#repozitáře).
- Setup `run` kroky dostávají credentialy z `env_from`. Agent je dostat nemá, ale soubory po
  setupu (`.npmrc`, git config) čte. Výjimky z I4 viz sekce 10.
- Selhání setupu → run `failed` s kindem `setup_failed`. Agent se nespustí a žádné tokeny se
  nespotřebují.

### Claude Code runtime

Trait `AgentRuntime` (spawn, mapování eventů na společný model chatu, zápis vstupu). V1
implementuje jen `claude_code`.

`claude -p --output-format stream-json --verbose` s `--model`, `--effort`,
`--max-budget-usd`, `--append-system-prompt` (system_prompt), `--mcp-config .mcp.json
--strict-mcp-config`, `--setting-sources project` (načte se jen vygenerovaný `.claude/`,
nikdy `~/.claude` hostitele). Přesná sada flagů se ověří proti pinnuté verzi CLI.

- **oneshot:** prompt = `prompt_template` + prompt volání (případně `/<skill> …`),
  `--json-schema`, výsledek se navíc validuje na serveru (`schema_violation`).
- **session:** `--input-format stream-json`. Zprávy z UI jdou přes server na stdin runneru.
  `waiting_input` po eventu `result`. Konec: Stop, `idle_timeout`, `max_duration` nebo konec
  procesu. Session se po pádu nikdy neobnovuje sama. „Pokračovat“ vytvoří nový run
  s `--resume` ve stejném workspace, ale s **novým resolve**: znovu ověří schválení a hash,
  a pokud nesedí, odmítne. `.mcp.json` se na konci runu maže a při pokračování generuje
  znovu.
- **Účet:** `account` je autorizace s Claude účtem a je povinný, nic se nedědí ze
  stroje. Druhy:
  - `token`: API klíč nebo token předplatného. Runner ho dostane s runem a nastaví env CLI.
  - `runner_login`: CLI použije přihlášení, které na konkrétním runneru už je. Switchyard
    `claude login` **nikdy nevolá** a přihlášení nespravuje. Za jeho stav ručí provozovatel
    runneru. Token stroj neopustí a instance agenta s tímto účtem se dispatchuje jen na ten
    runner. Pokud CLI přihlášené není, run skončí `failed` s kindem `runner_not_logged_in`.

  Účet jde použít pro cokoli podle běžných práv. Je jedno, zda jde o login, nebo API klíč.
  Space agent používá jen space účet (`token` nebo `runner_login` space runneru), osobní
  agent jen osobní. **Za dodržení podmínek Anthropic ručí provozovatel.** Osobní předplatné na
  k8s Jobu není plánovaná varianta (technicky jde). **Výjimka z I4:** agent token v env vidí.
  Pro `token` proto používat dedikovaný klíč s limitem útraty.
- **Náklady:** `total_cost_usd` z eventu `result` se ukládá na run. Denní limity per agent a
  per uživatel se kontrolují při dispatchi.

### Rozhraní zpráv

Session agenta má jedno obecné rozhraní: **přijmi zprávu** a **odešli zprávu** (text, autor,
čas, vazba na turn). Kdo se na něj napojí, řeší systém, ne agent. Agent ani runner nevědí,
odkud zpráva přišla.

- v1: chat v UI a `session_send` ze skriptu.
- Později: plugin (Slack, Telegram…) jako další napojení. Systém zajistí, že externí
  identita (Slack user) je svázaná s uživatelem switchyardu, a uplatní stejná pravidla jako
  u UI: session používá jen její iniciátor, do sdílené space session zasahují ti s `call`.
- Teď se neimplementuje víc než v1. Jde jen o to, aby UI chat nebyl jediný napevno
  zadrátovaný kanál.
- **Nedořešené: otázky agenta a odpovědi.** Agent se může ptát strukturovaně (např.
  `AskUserQuestion` s volbami) a tohle se do prostého „přijmi/odešli text“ nevejde. Otevřené
  body:
  - jak otázku s volbami reprezentovat v rozhraní a jak ji vykreslí UI nebo plugin,
  - kdo smí odpovědět (iniciátor, kdokoli s `call` u sdílené session),
  - co když nikdo neodpoví (timeout, výchozí volba, `waiting_input` do `idle_timeout`),
  - oneshot režim a běh z hooku nebo cronu, kde nikdo odpovídat nemůže (zakázat nástroj,
    nebo run ukončit s `question_unanswered`).

### Zobrazení

- Plochý chat: zprávy uživatele/webhooku, text asistenta, tool cally jako jednořádkové
  položky rozbalitelné na vstup a výstup.
- Eventy s `parent_tool_use_id` se sbalí do jedné položky subagenta (`▸ Subagent "x" (14 tools)
  ✓ 1m`), rozbalitelné o jednu úroveň.
- Hlavička: stav, délka, turn, zbývající idle a max čas, cena a Stop.
- Session používá (čte, píše, pokračuje) **jen její iniciátor**. Výjimka je **sdílená
  session** space agenta, do které smí zasahovat ti s `agent.<slug>.call`. Sdílená smí být jen
  session agenta bez delegovaných instancí, jinak by ostatní jednali pod delegací iniciátora. Každá zpráva nese autora a náklady se
  počítají autorovi zprávy. Surové eventy se ukládají jen pro debug a mají retenci
  (`SY_EVENTS_RETENTION`, default 30 dní). Souhrn runu zůstává navždy.

---

## 9. Endpointy (MCP a HTTP API)

Endpoint zveřejní vybrané věci pod jednou adresou přes **dvě rozhraní**:

| Rozhraní | Cesta | Pro |
|---|---|---|
| MCP | `POST /mcp/{endpoint}` (`tools/list`, `tools/call`, `prompts/*`) | AI klienty (Claude, agenti) |
| HTTP API | `POST /api/v1/{endpoint}/{tool}` s JSON argumenty | systémy bez MCP (interní aplikace, CI) |
| Popis | `GET /api/v1/{endpoint}/openapi.json` | generování klientů |

- Endpoint je space objekt s verzemi a schvalováním. Obsahuje **explicitní seznam** toolů
  (instance API, skripty, agenti v režimu oneshot, commandy), aliasy názvů, rozpočty a strop
  read/write. Seznam je součást hashe, takže je vždy přesně vidět, co je venku.
- Skills ze seznamu se přes MCP zveřejní jako `prompts`. Session agenti se nezveřejňují
  (MCP ani HTTP nemají kanál pro dlouhou konverzaci).
- **Práva zůstávají na toolech.** Endpoint vlastní právo nemá. `tools/list` i OpenAPI
  ukážou jen tools, na které má volající `.call` (nebo je `approver`/`admin`). Nepovolený
  tool dostane stejnou odpověď jako neexistující.
- **Autentizace** je u obou rozhraní stejná: session, OAuth token vlastního AS, access token
  login IdP (OBO pro delegované instance) a systémový token omezený na endpointy.
- Schémata pro MCP `inputSchema` i OpenAPI vznikají z jednoho zdroje (typované parametry),
  takže se nerozjedou.
- **Dlouhé běhy přes HTTP:** volání čeká do `wait` (výchozí 30 s, max. omezený serverem).
  Pokud běh skončí, vrátí výsledek. Jinak vrátí `202` s `run_id` a výsledek jde přes
  `GET /api/v1/runs/{id}` nebo SSE stream `GET /api/v1/runs/{id}/events`. Run čte jen
  jeho iniciátor, `review` a `admin`.
- MCP volání dlouhých běhů používá standardní progress notifikace MCP.
- Agent dostane přes `.mcp.json` endpoint ze své definice s run tokenem. Token platí jen po
  dobu runu a jeho práva jsou manifest agenta ∩ endpoint. Delegované instance jedou na
  delegaci iniciátora.

### Skills

- Skills a agenti jsou v DB, mají scope a stínění. Skill je člen balíčku agenta, takže se
  mění s agentem a schvaluje ho `approver`. Packy je přenášejí. Verze použitých skills a
  subagentů se ukládají na run.

## 10. Pluginy

Plugin je **verzovaný pack** (YAML, stejný formát jako dnes) s manifestem. Nový druh
entity nevzniká, plugin jen balí existující věci:

```yaml
plugin: slack
version: 1.2.0
config:                              # vyplní instalující
  bot_token: { kind: app_instance, app: slack, type: token }
  signing_secret: { kind: hook_secret }
definitions:
  service: slack                     # https://slack.com/api
  api_calls: [chat_post_message, conversations_history]
  hook_preset: slack                 # parametrizace obecného `hmac` (v0 + timestamp)
packages:
  notify:                            # notify(channel, text)
  on_message:                        # Slack event → #{user, channel, text, thread}
```

- **Výstup** (poslat zprávu) je balíček pluginu, který ostatní balíčky volají jako jakýkoli
  jiný schválený balíček.
- **Vstup** jde přes hook s presetem z pluginu → normalizační balíček → balíček uživatele.
  Jen veřejný webhook, žádný polling.
- **Instalace** je import packu do space nebo do osobního prostoru. Všechny věci vzniknou
  jako **draft** a schvalují se jako cokoli jiného. Plugin nemá žádnou výjimku. Instalace do
  space smí `admin` (pluginy nesou hooky a autorizace). Kolize s existující věcí, která
  nepochází z téhož pluginu, je chyba. Hook a cron z packu založí jen `admin`.
- **Konfigurace:** instalující vyplní autorizace a secret hooku. Secrets nikdy nejsou
  součástí packu.
- **Aktualizace** na novou verzi mění hashe, takže dotčené věci jdou znovu do draftu.
- První pluginy: GitHub, GitLab (místo dřívějších vestavěných presetů), Slack, Telegram.
- **Zdroj:** pluginy žijí v tomto repozitáři jako YAML ve složce `plugins/<name>/plugin.yaml`
  a do binárky se zabalí při buildu (jako SPA přes `rust-embed`). UI a CLI
  (`switchyard plugin list|install`) nabízí jen tyto vestavěné. Import odjinud (URL, git,
  registr) zatím není.
- **Později:** chat s agentem přes Slack nebo Telegram jako napojení na rozhraní zpráv session
  (sekce 8).

## 11. Invarianty

I1 (skript volá jen deklarované definice), I2, I3 (rozšířeno na argv), I5 a I6 (rozšířeno
o `max_duration` a `max_budget_usd`) platí. I4 platí s vědomými výjimkami: Claude `token`
v env agenta, token externího MCP v `.mcp.json`, git token z credential helperu a soubory
po setupu. Výstup commandů chrání maskování `env_from`.
`service` default headers nesmí obsahovat citlivé názvy (`Authorization`, `*-Key`, `*-Token`,
`Cookie`), credential patří do autorizace.
I7 je zrušený, zůstává jen pořadí fan-outu. I8 (verzované definice) se zavádí pro space
věci: schválená verze je neměnná a úpravy vznikají jako čekající verze.

---

Identita, externí aplikace, repozitáře, externí MCP a rozlišení definice/instance:
[`identity.md`](identity.md).
