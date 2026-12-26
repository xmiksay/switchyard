# switchyard — roadmap

`api2mcp` se mění na **switchyard**: události (webhook, MCP, člověk v UI) směruje Rune skriptem
na akce (API volání, příkaz, AI agent). Commandy a agenti běží na **runnerech** (PC vývojáře
nebo k8s Job). Switchyard nahrazuje `projects/personal/agent`.

Návrh: [`design.md`](design.md), identita a práva: [`identity.md`](identity.md), agenti: [`agents.md`](agents.md), pluginy: [`plugins.md`](plugins.md). Původní návrh api2mcp: [`../plan.md`](../plan.md) (historie).

## Stav

Fáze 0, Fáze 1 (Rune a stav), celá **Fáze 2** (2a identita a práva, 2b autorizace a instance,
2c schvalování a verze, 2d endpointy, HTTP API a runy), **Fáze 3** (hooky a cron), **Fáze 4**
(commandy), **Fáze 5** (pluginy GitHub, GitLab, Slack, Telegram), **Fáze 6** (runnery;
commandy od ní běží jen na runnerech) a **Fáze 7** (agent oneshot, skills, subagenti, setup,
`$SY_RESULT`; [Rozhodnutí 7](#rozhodnutí-7)) jsou hotové. Další krok je **Fáze H**
(hardening, [Rozhodnutí H](#rozhodnutí-h)), po ní **Fáze 8**. Po Fázi 10 přijde **Fáze 11**
(review celého kódu).
Delegace přes vlastní OAuth server ([`identity.md`](identity.md) §2) je potvrzená. Vědomě odložené: git pro nedůvěryhodné repozitáře, otázky agenta, chat přes
pluginy, stdio MCP, kvóty.

**Databáze se nemigruje.** Přechod na switchyard maže a zakládá DB znovu, žádná migrace dat
z api2mcp.

---

## 1. Rozhodnutí

**Kdo systém používá:** běžní uživatelé ho prakticky nevidí. Volají hotové tools přes MCP
(nebo je volají jejich hooky a rutiny) a nic nenastavují. Definice, instance, schvalování a
triggery spravují **power useři** (`editor`, `approver`, `admin`). UI se navrhuje pro ně.
Osobní agenti, osobní runnery a osobní napojení na GitHub/GitLab nejsou cílový use case.
Osobní prostor je proto od Fáze H zúžený: hooky, plány (cron), externí aplikace a autorizace
`app` jsou jen ve space; osobní zůstávají služby, instance, skripty, endpointy, commandy,
agenti, skills a runnery.

| Téma | Rozhodnutí |
|---|---|
| Základ | Evoluce `api2mcp` v témže repu. Breaking, bez kompatibility s 0.1. F13 migruje později, ručně. |
| Název | `switchyard`: repo `xmiksay/switchyard`, binárky `switchyard` a `switchyard-runner`, prefix `SY_`, image `ghcr.io/xmiksay/switchyard{,-runner}`. |
| Skriptování | Rune (async). Rhai se odstraní, stávající skripty se přepíšou ručně. |
| Definice | DB je zdroj pravdy, editor v SPA. Space věci mají historii verzí: schválená běží dál, úprava je čekající verze, sada změn se přepíná atomicky, schvalování s diffem. Formát packu a protokol runneru se navrhnou až po základním modelu. |
| Prostory | Jeden sdílený space a osobní prostor každého uživatele. Osobní definice vidí space, space nevidí osobní. Hooky, plány, externí aplikace a autorizace `app` jsou jen ve space (Fáze H). Slug je unikátní per druh v celém systému, stínění neexistuje. |
| Credentials | Jen přes autorizace. Space nikdy nevolá osobní instance, osobní prostor smí volat space instance (s `call`). |
| Login a práva | OIDC (produkce). Heslový login jen pro vývoj a testy, ve výchozím stavu vypnutý (`SY_PASSWORD_LOGIN`, 2a/O1). Claim: `member`, `endpoint.<slug>.call|review` (deterministické věci), `agent.<slug>.call|read|write` (agenti, jen systémová práva), `hook|schedule.<slug>.review`, exact match, `editor` (drafty ve space), `approver`, `admin`. Každá space věc se schvaluje, volat jde jen schválená. Osobní prostor bez schvalování. |
| Hook | Bez vlastních práv. Spouští jen schválený balíček, který běží na svém schválení (definer rights). |
| Exekuce | Od Fáze 6 server nic nespouští: commandy běží jen na runnerech (daemon s odchozím WS, později k8s Job). Fáze 4 je spouštěla na serveru. |
| Nasazení | Server v k8s, 1 replika ve v1 (`strategy: Recreate`); jedinou instanci hlídá leader lock v Postgresu (Fáze H, [`operations.md`](operations.md)). |
| Runnery | Space runner registruje `admin` a spouští jen schválené space věci. Osobní runner registruje kdokoli a spouští jen osobní definice vlastníka. Runner a provozovatel jsou důvěryhodní. |
| Claude účet | Autorizace (`token` = API klíč / token předplatného, `runner_login` = existující přihlášení CLI na konkrétním runneru, za které ručí jeho provozovatel; switchyard `claude login` nikdy nevolá), povinná v instanci agenta. Použitelná pro cokoli podle práv. Za podmínky Anthropic ručí provozovatel. Osobní předplatné na k8s se neplánuje. |
| Bez runneru | Fronta do `queue_ttl`, pak `expired`. |
| Agent runtime | Trait `AgentRuntime`. Ve v1 jen Claude Code, další CLI (entanglement, Codex…) později. |
| Agent definice | system prompt, runtime, model, effort, budget, skills, subagenti, setup kroky (checkouty jako v GH Actions), allowlist nástrojů. |
| Agent režimy | `oneshot` s JSON schema a interaktivní `session` s plochým chatem. |
| Agent ↔ API | Jen přes MCP endpoint s run tokenem. Výjimky z I4 (Claude token, token externího MCP, git token) jsou vyjmenované v design §12. |
| Restart serveru | Rune skripty na serveru → `interrupted`. Runy na runnerech ve F6 také `interrupted` a runner dostane `cancel` (Rozhodnutí 6/O2); pokračování přes restart až s F8. |
| Cron | Trigger `schedule` vedle hooku, cílem schválený balíček, bez uživatele (jen aplikační instance). Bez dohánění zmeškaných běhů, překrývající se běh se přeskočí. |
| Endpointy | Space objekt s explicitním seznamem toolů a vnořených endpointů, volatelný i ze skriptů vlastní funkcí (`endpoint("<endpoint>", "<tool>", args)`), zveřejněný přes MCP (`/mcp/{endpoint}`) i HTTP API (`/api/v1/{endpoint}/{tool}`, OpenAPI). Endpoint je jednotka přístupu (`endpoint.<slug>.call`, `.review`). HTTP čeká do `wait`, pak vrátí `run_id`. |
| Stav | Key-value DB pro skripty, oddělená per space a uživatel, klíč = namespace + klíč, volný přístup v rámci prostoru, TTL, režimy `value` a `hash` (write/compare), CAS přes verzi. UI: editor čte, approver a admin čtou a upravují. |
| Webhook presety | Jádro: obecné `hmac` (s volitelným timestampem) a `token`. Presety služeb dodávají pluginy. |
| Pluginy | Entita `plugin` (jen space, `admin`), vzniklé objekty na ni odkazují (`source_plugin_id`). Manifest = konfigurace, presety a hooky nad packem formátu 2 ([`plugins.md`](plugins.md)). Instalace = drafty ke schválení. Jen veřejný webhook. Hotové: GitHub, GitLab, Slack, Telegram. Zdroj: YAML ve složce `plugins/` tohoto repa, zabalené do binárky. Chat přes Slack/Telegram později. |
| Definice × instance | Definice nese jen „co“, nikdy token. Autorizace nese „jak“. Instance = služba + autorizace. Běh nese identitu a mintuje krátkodobé tokeny až při použití. |
| Externí aplikace | `external_app` (IdP i forge), autorizace (`none` / `delegated` / `oauth` / `token` / `app`), instance API/MCP/repozitářů = definice + autorizace + scope; schvalování každé space věci, přístup přes endpointy (definer rights). Toky OBO, token exchange, client credentials, app installation, authorization code. Delegace z tokenu v requestu (krátká) nebo z grantu session/MCP. Externí aplikace a autorizace `app` jsou jen ve space (Fáze H). Dlouhé běhy přes nedelegované autorizace a systémové tokeny. |
| Repozitáře | Definice nad forge app s identitou `app` / `user`, připojují se k agentovi. Klonuje runner, token obnovuje přes server. |
| Externí MCP | Definice nad externí app, připojuje se přímo k agentovi. I4 pro ně vědomě neplatí. |
| Secrets | Šifrované v DB (AES-GCM, klíče z `SY_SECRET_KEYS`, rotace) přes šev `SecretBackend`. **Vault/OpenBao volitelně, později** (kryptografie: Transit encrypt/decrypt a rotace klíče za `SecretBackend`, šifrované hodnoty dál v Postgresu). |
| Vyměnitelné vrstvy | Kritické části sedí za traitem, aby šel backend vyměnit nebo přidat: kryptografie (`SecretBackend`, místo pro Vault/OpenBao), token volajícího (`SubjectTokens`), skriptovací engine (`ScriptEngine`), exekuce (`JobExecutor`) a `AgentRuntime`. Získání tokenu (`OAuthTokenEndpoint`) a validace IdP tokenu (`JwksValidator`) jsou od Fáze H konkrétní typy, trait se vrátí s druhou implementací. Jeden trait na skutečný šev, žádné spekulativní vrstvy ([`design.md`](design.md) §11). |
| Tokeny | Limity na run (`max_budget_usd`, `effort`), model per agent a denní limity z `total_cost_usd`. |

---

## 2. Fáze

Priorita: **registrace hooků a cronů, oprávnění, Rune místo Rhai**. Příkazy nejdřív běží
přímo na serveru, runnery a agenti přijdou později. Kompatibilita s během `agent` není
potřeba (`agent` běží, dokud ho poslední fáze nenahradí).

Každá fáze je jeden issue, jedna větev a jedno PR. Musí projít `make verify` a ve stejném PR
aktualizovat `.claude/CLAUDE.md`, `docs/architecture.md`, `README` a `.env.example`.

Hotové fáze 0–6 (zadání a splněná kritéria) jsou v [`roadmap_done.md`](roadmap_done.md).

**Rozhodnutí 5** (pluginy, podrobně [`approvals.md`](approvals.md#rozhodnutí-5) a
[`plugins.md`](plugins.md)): **O1** jen instalace do space, instaluje `admin` (osobní odložená);
**O2** obecné rozšíření příjmu hooků — `verify.challenge` odpoví na URL handshake `200` s
hodnotou challenge až po ověření podpisu, bez uložení a runu; **O3** autorizace `token` smí dát
credential jako předponu cesty (`/bot{token}`), do runů, logu ani chyb se nedostane; **O4**
aktualizace pluginu přepíše ruční úpravy jeho objektů (diff ve schvalování). Technicky: původ ve
`versions.source_plugin_id` mimo hash, `apply` jako jedna transakce (`propose_in`), hooky pluginu
bez cíle, normalizace jako tool pluginu volaný `endpoint()` s událostí jako JSON textem.

**Rozhodnutí 6** (runnery, podrobně [`approvals.md`](approvals.md#rozhodnutí-6) a
[`runners.md`](runners.md)): **O1** commandy běží jen na runnerech (povinné `runner: {labels}`),
command je seznam shellových řádků spuštěný jako jeden `/bin/sh -e` skript a parametry jdou jen
jako proměnné prostředí; **O2** restart serveru run na runneru ukončí `interrupted` a runner
dostane `cancel`; **O3** klouzavá platnost runner tokenu (90 dní) s obnovou přes WS; **O4** bez
`RUN_AS`, jen dokumentace a varování; **O5** osobní runnery ve výchozím stavu zapnuté; **O6**
draft space commandu na space runneru jen pro approver/admin autora. Technicky: lease jako
sloupce `runs`, fronta v paměti serveru, stav `dispatched`, živý výstup v `run_events`.
Echo `$ <řádek>` před každým řádkem skriptu jde na **stdout** prokládaně s výstupem (jako log
GitLabu), takže výsledek commandu je celý stdout včetně echa; zvláštní návrat hodnoty až ve F7.

### Fáze 7 — Agent oneshot, skills, subagenti, setup
Entity `agent` a `skill`, `AgentRuntime` + `claude_code`, workspace (`.claude/`, `.mcp.json`),
`setup`, run token a MCP do agenta, `agent()` v Rune, HTTP API agentů (`/api/v1/agents/{agent}`),
práva `agent.<slug>.call|read`, agent jen se systémovými instancemi, skills jako MCP
prompty, Claude účet, `total_cost_usd` a limity.
- `setup` (git checkout + příprava workdiru) platí pro **commandy i agenty**; ve F6 runner
  zakládá jen prázdný `{workdir}/{run_id}`.
- Navrhnout zvláštní příkaz pro návrat výsledné hodnoty commandu (např. soubor `$SY_RESULT` jako
  `$GITHUB_OUTPUT`, nebo helper `sy-return`); do té doby je výsledkem celý stdout log.

**Hotovo:** fake `claude` (nahraný stream-json): úspěch, schema violation, `setup_failed`,
timeout, pád, překročení limitu; workspace nenačte `~/.claude` hostitele. **Hotová**
([Rozhodnutí 7](#rozhodnutí-7)).

#### Rozhodnutí 7

- **Výsledek (Q6, Q7):** command i agent mají `params` a povinné `output_schema` (plné JSON Schema
  draft 2020-12, bez vzdálených `$ref`, crate `jsonschema`). Command vrací hodnotu přísným JSON
  v souboru `$SY_RESULT` (runner ho čte z `{run}/.sy/`, maskuje a ořezává); agent svým
  `structured_output` (totéž schéma jde do `--json-schema`). Hodnota zvalidovaná proti schématu
  je výsledkem pro **všechny** volající: MCP (`outputSchema` + `structuredContent` u objektového
  schématu, JSON text v `content`), `/api/v1`, Rune `command()` a `agent_status()`. Exit kód,
  stdout (s echem) a stderr jsou jen v detailu runu (`runs.exec`, `run_events`). Nesplnění
  schématu, nevalidní nebo příliš velký `$SY_RESULT` = `failed` `output_schema_violation`,
  nenulový exit = `exit`. Stávající commandy mají `output_schema: {}` a bez `$SY_RESULT` hodnotu
  `null`. `command()` vrací `Ok(hodnota)` jen pro úspěch, jinak `Err` s `exit_code`/`stdout`.
- **Stav pro commandy:** `state: {read, write}` (klíče `ns/key`, v hashi). Hodnoty `read` přijdou
  v leasu jako `SY_STATE_<NS>_<KEY>` (velká písmena, ostatní znaky `_`; JSON text; chybějící
  klíč = proměnná nenastavená; `hash` klíč nejde číst a run skončí `state`), `check` odmítne dva
  klíče se stejnou proměnnou (s params/env kolidovat nemůžou, ty `SY_` nesmí). Zápisy řádky
  `ns/key=<JSON>` (`ns/key=` maže, poslední řádek vyhrává) v `$SY_STATE`; server je provede jen
  u úspěšného runu, v jedné transakci pod zámkem scope, s CAS proti verzi přečtené při leasu
  u klíčů v `read` i `write` (`state_conflict`), nedeklarovaný klíč / nevalidní JSON
  = `state_invalid`, nic se nezapíše. Draft píše do vrstvy své verze.
- **Setup:** `setup[]` (`checkout`, `run`) mají commandy i agenti, běží na runneru ve `{run}/ws`
  (`home/` je `HOME`, `.sy/` mimo workspace). `checkout`: `https` (nebo `http` na loopback),
  ref statický nebo param s `pattern` (runner ho znovu ověří), `auth` = instance `token`/`app`
  vlastního scope, jejíž origin je origin URL (I5, při každém plánu, uložení i schválení). Token
  je jen v `GIT_CONFIG_*` hlavičce procesu `git` (nikdy `.git/config`), protokoly kromě `https`
  vypnuté, hooky vypnuté. Selhání kroku = `setup_failed`, hlavní proces se nespustí.
- **Protokol runneru v2:** `lease {name, setup, main: command|agent, mask, …}`, `finish` nese
  `result`, `state`, `agent` a `setup_failed`, stream `agent`; v1 `hello` = `protocol_unsupported`.
- **Claude účet (Q2):** switchyard přihlášení Claude CLI neřeší. Provozovatel runneru CLI
  přihlásí (`SY_RUNNER_CLAUDE_CONFIG_DIR`, nebo `ANTHROPIC_API_KEY`/`CLAUDE_CODE_OAUTH_TOKEN`
  v prostředí daemonu — jen tyto proměnné projdou, maskované). Bez přihlášení run skončí
  `runner_not_logged_in` s jasnou hláškou. Žádný `runner_login`, žádný Claude token v leasu.
- **Agent:** verzovaný balíček (`spec` celý v jsonb), jen `oneshot`. Workspace: `.claude/agents`,
  `.claude/skills`, `.claude/settings.json` (`AskUserQuestion` vždy zakázaný), `.mcp.json` se
  `sy-<endpoint>` a `Bearer ${SY_RUN_TOKEN}` (token jen v env), `--setting-sources project`,
  `CLAUDE_CONFIG_DIR` nikdy hostitelův. Agent nemá práva uživatele: nic delegovaného ani
  tranzitivně (plán, schválení, každý start), space agent nic osobního.
- **Skill (Q3):** samostatný verzovaný objekt; agent ho má v `.claude/skills`, endpoint ho
  nabízí jako MCP prompt (položka `skill`).
- **Run token:** `sy_run_…`, sha256 v `runs.run_token_hash`, platí jen `dispatched|running`,
  jen `/mcp/{endpoint z agenta}` — endpointy z definice, se kterou run běží
  (`definition_snapshot`), ne z živého agenta; volání toolů jsou podřízené runy agenta (`caller_kind
  run_token`) a nepřežijí jeho `deadline_at`. Token omezený na endpointy agenta nespustí.
- **Práva:** start space agenta = `admin`, `approver`, `agent.<slug>.call` (nebo skript s
  manifestem `agents`); čtení runu a stromu pod ním = `admin`, `agent.<slug>.read`, vlastník
  osobního — iniciátor sám ne. Draft na space runneru jen autor approver/admin (O6).
- **Limity (Q8):** `max_concurrent` a `daily_budget_usd` agenta, volitelně
  `SY_AGENT_USER_DAILY_USD` na iniciátora; `max_budget_usd` ≤ `SY_AGENT_MAX_BUDGET_USD`. Vše před
  zápisem (hook se po `agent_busy` opakuje, po startu agenta ne). `runs.cost_usd` z
  `total_cost_usd`.
- **`agent()` a `agent_status()` (Q1) v F7:** `agent()` spustí odpojený run a hned vrátí id
  (stojí 1 volání, je to zápis), `agent_status()` neblokující čtení runu agenta z manifestu.
- **`agent_status()` je definer rights (záměrně):** skript s agentem X v manifestu přečte
  libovolný run X ve svém scope, i run, který jiný uživatel spustil přes `/api/v1/agents/X`;
  čtení nevyžaduje `agent.X.read`. Kdo smí volat endpoint skriptu a zná id runu, vidí jeho
  výsledek — rozhodnutí uživatele, ne opomenutí.
- **Odloženo:** externí MCP servery (Q4), `mode: session`, pokračování přes restart,
  `AskUserQuestion`, `runner_login`.
- **Odchylky od cíleného návrhu:** agent a skill mají celou definici v `spec` (jsonb) místo
  sloupců a `agent_params`; skript smí jen agenty vlastního scope; `agent()` z draftového runu je
  `draft_call_denied`; draft agent vidí schválené (ne draftové) endpointy.

### Fáze H — Hardening
Zpevnění po F7, před F8: zúžení osobního scope, zkratka schválení bez čtyř očí, provozní
slabá místa a úklid zbytečné abstrakce. Žádná nová funkce pro koncové uživatele.
- **Osobní scope:** osobní zůstávají služby, instance, autorizace `token`/`delegated`, skripty,
  endpointy, commandy, agenti, skills a runnery. **Jen space:** hooky, plány (cron), externí
  aplikace a autorizace `app` (a rezervovaná `oauth`). Trigger grant odpadá úplně, trigger
  jedná vždy jako space (`Subject::SpaceTrigger`).
- **„Uložit a schválit“:** při `SY_APPROVAL_FOUR_EYES=false` smí approver/admin svou změnu
  space objektu navrhnout a schválit v jedné transakci (`?apply=true`, jen v UI/session).
- **Provoz:** leader lock (jediná instance), migrační zámek na jedné session, SIGTERM,
  `/healthz`, `/metrics`, server-side limit živého výstupu, otisky těl hooků po retenci,
  provozní dokument [`operations.md`](operations.md).
- **Testy:** `TEST_DATABASE_URL` povinné, scratch DB ze šablony, integrační testy v jedné
  binárce (`tests/it`), test celé tabulky rout.
- **Úklid:** jeden Pack slice pro digest i snapshot runu, `DispatchError::kind`, konkrétní
  `OAuthTokenEndpoint` a `JwksValidator` místo traitů, jeden retention knob, schémata control
  plane přes `schemars` (go/no-go), kvalifikované popisky rozhodnutí v kódu.

**Hotovo:**
1. `make verify` je zelené; `make test-int` bez `TEST_DATABASE_URL` skončí nenulovým kódem
   s jasnou hláškou.
2. Integrační testy běží ze 3 binárek, každá scratch DB vzniká z migrované šablony, čas
   `make test-int` je změřený před a po (v PR).
3. V kódu ani DB není trigger grant, `GrantKind::Trigger` ani `script.<slug>.call`;
   `grants.kind` a `runs.delegation` nepřijmou `trigger`; hooky a plány nemají scope; osobní
   externí app nebo osobní `app` autorizace selže na CHECK a API vrátí `403`.
4. Při vypnutých čtyřech očích approver uloží space objekt s `?apply=true` a ten je živý
   v jedné transakci (`change_sets.applied_directly = true`, verze a piny zaznamenané); se
   zapnutými čtyřmi očima `403`, s cizí verzí v sadě `409`, s nevalidní sadou `422` a nic se
   nezapíše.
5. Druhá instance `serve` proti stejné DB nebinduje, dokud první drží leader lock; ztráta
   zámku server ukončí; SIGTERM provede graceful shutdown s `cancel_all`; migrační zámek je
   po migraci uvolněný (`pg_locks`).
6. `/healthz` bez auth vrací `200`/`503`; `/metrics` jen s `SY_METRICS_TOKEN`.
7. Tělo hooku bez podepsaného timestampu je i po retenci `duplicate`.
8. Server neuloží víc než `max_output_bytes` na stream do `run_events` a označí
   `exec.truncated.events`.
9. Test tabulky rout pokrývá všechny routy a selže na nové routě bez řádku.
10. `docs/operations.md` existuje.
11. `digest.rs` + `snapshot.rs` ≤ 300 ř., `error_object_leaves.rs` ≤ 90 ř., žádné holé
    O/B/T/Q popisky v kódu (guard test), `TokenExchanger` a `AccessTokenValidator` nejsou
    traity, jeden retention knob, schemars hotové nebo zapsané jako no-go.

#### Rozhodnutí H

- **Zúžený osobní scope:** hooky, plány, externí aplikace a autorizace `app` jsou jen space
  (`admin`). Osobní runnery, commandy, agenti, skripty, endpointy, instance a služby zůstávají
  (osobní command/agent má kde běžet). Trigger grant a osobní triggery jsou pryč; baseline
  migrací se upravuje na místě (nic není nasazené, `make db-reset`).
- **Zkratka schválení:** jen při `SY_APPROVAL_FOUR_EYES=false`, jen approver/admin, jen sada,
  jejíž verze jsou všechny volajícího (jinak `409`), jen přes session API (`?apply=true`);
  MCP control plane, CLI a `plugin apply` dál jen navrhují. Audit: `change_sets.applied_directly`.
- **Jediná instance:** session `pg_try_advisory_lock` (leader) před bindem portu, hlídaný
  každých 5 s; ztráta = ukončení a restart. Nasazení `replicas: 1`, `strategy: Recreate`.
- **Replay hooků:** štíhlý trvalý otisk `(hook, sha256 těla, datum)` v `hook_seen_bodies`
  přežije retenci doručení; rotace secretu hooku otisky maže.
- **`/metrics` bez závislosti:** ruční Prometheus text exposition (pár gauge a counter).
- **Testy:** sloučené do `tests/it` (zvlášť jen trybuild a `http_upstream`, který mění
  proces-globální proxy); `make test-int TEST=<modul>` filtruje modul.
- **`SecretBackend` zůstává traitem** (místo pro Vault/OpenBao); **režim stavu `hash`
  a `state_compare` zůstávají**.
- **`schemars` pro schémata control plane: no-go.** Pack typy by potřebovaly víc než pět
  `#[schemars(...)]` výjimek: dvě `flatten` + `skip_serializing` pole v1 klíčů (skript,
  endpoint), dvě `serde_norway::with::singleton_map_recursive` (položky a aliasy endpointu),
  ruční popis `location` (řetězec nebo `{"body": …}`) a hlavně ~90 popisů psaných pro model
  (`server::mcp::control`), které se od vývojářských doc-komentářů pack typů liší. Ruční
  `json!` schémata zůstávají; sdílené fragmenty jsou v `server::mcp::control::schema`.

### Fáze 8 — Session a chat UI
`agent_send()`, `agent_status()` (polling, Rune nečeká), právo `agent.<slug>.write`, HTTP API instancí
(`/instances/{id}/messages`, SSE), stdin přes WS, `waiting_input`, idle timeout, „Pokračovat“ jako
nový run s novým resolve, plochý chat se sbalenými subagenty.
**Hotovo:** fake-claude testy multi-turnu, idle timeoutu, Stopu a pádu uprostřed turnu. Vue
testy sbalování podle `parent_tool_use_id`.

### Fáze 9 — k8s Job runner
Server zakládá Job (image z allowlistu, init container s runnerem, jednorázový token
spotřebovaný prvním `hello`), ServiceAccount a RBAC, úklid Jobů.
**Hotovo:** test proti `kind` clusteru v CI (nebo dokumentovaný ruční test, uvést v PR).

### Fáze 10 — Náhrada `agent`
Plugin GitHub/GitLab: hook → balíček → session agent se setup checkoutem → komentář přes
api_call. Provoz vedle `agent`, přepnutí webhooků a vypnutí `agent`.

### Fáze 11 — Review (security, KISS, DRY)
Celkové review celého kódu se zaměřením na bezpečnost, jednoduchost (KISS) a duplicity (DRY).
Nálezy se opravují, dokud review není čisté. Běží **lokálně** (žádné cloud ultra review),
agenti klidně na modelu Fable, nástroje `/security-review`, `/simplify` a `/code-review`.
**Hotovo:** poslední kolo všech tří nástrojů bez nálezu, který by stál za opravu; odmítnuté
nálezy zapsané s důvodem v PR.

### Později
Otázky agenta a odpovědi (`AskUserQuestion`, [`agents.md`](agents.md)), napojení pluginů (Slack, Telegram)
na rozhraní zpráv session agenta, tool approvals v chatu, další agent runtimes, více replik
serveru (LISTEN/NOTIFY), git mechanika pro nedůvěryhodné repozitáře ([`agents.md`](agents.md#repozitáře)), správa rolí v aplikaci (pokud claim nestačí).

**No-code napojení (dlouhodobý cíl, bez fáze):** spojení skládaná z deklarativních YAML pravidel
(`on` / `when` / `steps` volající `api` / `endpoint` / `state_*`) jako druhá implementace
spustitelného balíčku vedle Rune ([`design.md`](design.md) §11). Stejné host API, stejná práva;
schválení, hash i verze shodné (balíček = obsah + `kind`). Výhodou je statická validace.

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

Vyřešené v návrhu: izolace secrets serveru (runnery), I4 u agenta (jen MCP, s vědomými výjimkami), běh v k8s
(server nic nespouští), náklady (limity a cena na run), zahlcení (fronta), retry s vedlejšími
efekty (retry jen před zápisem), únik konfigurace hostitele
(`--setting-sources project`).

Security review (Fable, PR #20) — zapracované nápravy: vazba instance ↔ origin, jeden model
credentialů (bez `auth_provider` a fallbacku), schvalování po balíčcích s hashem přes
závislosti, hook bez vlastních práv, run token = manifest ∩ endpoint, práva agenta
`read`/`write`, runnery podle autora a iniciátora, allowlist tools externího MCP.

Přijato po review:

- **Schvalovatelé jsou důvěryhodní.** `approver` má fakticky práva
  provozovatele serveru nebo runneru (spuštění kódu) a space balíček s delegovanou instancí jede
  na delegaci toho, kdo ho zavolá. Za jiného uživatele ale nevolá nikdo.
- **Přístupy řídí IdP.** Každý nový endpoint (`endpoint.<slug>.call`) znamená app roli v IdP.
  Nový tool v existujícím endpointu změnu v IdP nepotřebuje, jen schválení endpointu.
  Switchyard přístupy sám nepřiděluje.
- **Slugy jsou znovupoužitelné.** Nová věc se starým slugem zdědí práva z IdP, zachytí ji
  ale schválení.
- **Odchod uživatele** řeší smazání uživatele. Pro rychlé zablokování je `user disable`
  (sekce identity).
- **Admin vidí do osobních prostorů** (metadata, runy, ne secrets). Kvóty per uživatel zatím
  nejsou.

- **Runner a jeho provozovatel jsou důvěryhodní.** Výsledky, `exit_code` a cenu hlášené
  runnerem server přijímá.
- **Runy na jednom space runneru nejsou izolované** (stejný OS uživatel, sdílená cache).
  Větší nasazení řeší oddělenými pody (k8s Job per run).
- **Server je důvěryhodný celek.** Tagy jsou jen štítky pro hledání, obsah endpointu je
  explicitní seznam a je součástí schválení.

- **Command na serveru** běží pod uid serveru (Rozhodnutí 4/O1: bez allowlistu cest, schválení
  commandu = spuštění kódu na serveru; doporučeno `SY_APPROVAL_FOUR_EYES=true`). `/proc`
  serveru zavírá `PR_SET_DUMPABLE=0` (`environ`, `mem`, `ptrace` patří rootovi; prázdné env
  commandu samo nestačí). Zbývá síť serveru (SSRF guard na commandy neplatí; proti `curl {url}`
  jen `pattern` parametru a NetworkPolicy podu), ServiceAccount token podu
  (`automountServiceAccountToken: false` do F9) a proces, který z procesní skupiny uteče přes
  vlastní `setsid`. Plnou izolaci dá až k8s Job (F9).

- **Drafty sdílí editoři.** Dokud čekající verze není schválená, mohou ji upravovat všichni
  editoři a kaskáda může měnit piny v cizím draftu (B3). Editoři jsou pro drafty důvěryhodní.
  Autorem verze je její poslední editor; kaskádou vzniklá verze má autora změny, která ji
  vyvolala, a pro čtyři oči se počítá jako autor. Uložení beze změny autorství nepřevezme.
- **Odebrání role v IdP** se projeví při příští obnově grantu nebo po `SY_PERMS_TTL`. Okamžité
  zablokování řeší `user disable` (B4).
- **Hypotetické nálezy B6–B8** (`/proc` serveru, replay bez timestampu, hádání
  `state_compare`) se neřeší. *B6 je od F4 zavřený `PR_SET_DUMPABLE=0`, B7 od Fáze H
  (otisky těl v `hook_seen_bodies` přežijí retenci doručení).*

Otevřené nálezy z review (medium/low), k zapracování v příslušné fázi:

- **S6:** `agent.<slug>.call|write` agenta s Bashem na sdíleném space runneru je fakticky
  role na úrovni approvera.
- **S7:** přehrání uloženého doručení dává autorovi draftu cizí payloady. *Vyřešeno (F3, O3):*
  uložené doručení přehraje jen ten, kdo ho smí číst; ostatní jen vložený payload.
- **S8:** globálně unikátní slug prozradí existenci cizích osobních objektů a dovolí squatting.

- **Webhooky:** dedupe klíč = `delivery_id` z hlavičky presetu, jinak sha256 těla (bez podepsaného
  timestampu vždy i sha256 těla, Rozhodnutí 3/O5), `hmac` s podepsaným timestampem a oknem,
  retence dedupe ≥ okno, hlavičky do `event()` a úložiště jen přes allowlist (secret hooku
  nesmí do skriptu ani logu), porovnání v konstantním čase.
- **OAuth / MCP:** token vázaný na endpoint (RFC 8707), consent ukazuje hostitele redirect URI
  a delegované downstreamy, přijímat jen access tokeny login IdP (ne ID token; `scp`, `iss`,
  `tid`), max. životnost grantu, smazání refresh tokenu při logoutu.
- **Runner:** server vynucuje `max_duration` i vlastním watchdogem a na runu je uložená
  identita runneru (splněno ve F6: watchdog → `cancel`, `runs.runner_id` + `exec.runner`).
- **Náklady a DoS:** `max_concurrent` na agentovi a hooku, rezervace `max_budget_usd` proti
  dennímu limitu při dispatchi, rate limit hooku, paměťový limit Rune.
- **SSRF:** všechna odchozí spojení serveru (OIDC discovery, JWKS, token endpointy, forge)
  přes guardovaný klient, in-cluster IdP jen explicitním allowlistem.
- **Revokace:** obnova claimu z refresh tokenu, při
  revokaci vyprázdnit cache tokenů a poslat `cancel` běžícím runům (runnerům od F6), zdokumentovat zbytkovou
  životnost downstream tokenů.
- **Secrets:** AES-GCM s AAD (tabulka, sloupec, id řádku), token k8s Jobu přes Secret
  s `ownerReference`, credentialy až přes WS.
- **Audit:** tabulka schválení (kdo, hash, kdy), změn instancí a práv a mintování tokenů.

Otevřená a přijatá rizika:

1. **Prompt injection.** Text z webhooku (PR, issue) jde do agenta s nástroji na space
   runneru, s instancemi a tokeny schváleného balíčku.
   Zmírnění: payload se předává jako označená data (ne jako instrukce), agenti spouštění
   z hooku mají úzký `allowed_tools` a jen schválené instance. v1 počítá jen s důvěryhodnými
   repozitáři.
   **Zbytkové riziko je reálné** a týká se hlavně veřejných repozitářů.
2. **Claude účet.** Switchyard nehlídá, zda je použití účtu v souladu s podmínkami Anthropic
   (např. předplatné použité pro hooky ostatních). Odpovědnost nese provozovatel.
3. **Runner na PC = práva vývojáře.** Agent může cokoli, co může uživatel PC, v mezích
   permission mode Claude Code. Bez sandboxu (bubblewrap) to v1 nevynucuje.
4. **Jedna replika serveru.** Restart podu přeruší Rune skripty a na chvíli i streamy
   (runner se znovu připojí). Dlouhé skripty by proto měly být tenké a dlouhou práci nechat
   v commandu nebo agentovi. Druhou instanci proti stejné DB nepustí leader lock (Fáze H):
   čeká, dokud první neskončí, a ztráta zámku první instanci ukončí.
5. **Formát stream-json** se mění mezi verzemi CLI. Tolerantní parser, fixtures z reálné verze
   a verze CLI uložená na každém runu.
6. **Entra ID app roles:** počet rolí na aplikaci je omezený. Při velkém počtu instancí a
   balíčků je potřeba to ověřit.
7. **Rune:** malá komunita. Přesný pin verze a host API za tenkou vrstvou. Přepis z Rhai stojí
   čas bez nové funkce.
8. **Rozsah.** Fáze 0–10 jsou dohromady víc práce než celý dosavadní api2mcp. První nová
   hodnota (webhooky) přichází ve Fázi 3, po Rune a právech.

---

## Otevřené otázky

Otázky k Fázi 3 jsou uzavřené ([`approvals.md`](approvals.md#rozhodnutí-3)): 1 → O3, 2 →
retence (od Fáze H společná `SY_RETENTION_DAYS`) + `max_pending` / `max_concurrent` per hook, 3 → O2,
4 → O4, 5 → `type_header`, jinak `type_pointer`.

Otázky k Fázi 5 jsou uzavřené ([Rozhodnutí 5](#2-fáze), O1–O4), k Fázi 6 také
([Rozhodnutí 6](approvals.md#rozhodnutí-6), O1–O6), k Fázi 7 také ([Rozhodnutí 7](#rozhodnutí-7),
Q1–Q8 a stav pro commandy).
