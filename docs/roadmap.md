# switchyard — roadmap

`api2mcp` se mění na **switchyard**: události (webhook, MCP, člověk v UI) směruje Rune skriptem
na akce (API volání, příkaz, AI agent). Commandy a agenti běží na **runnerech** (PC vývojáře
nebo k8s Job). Switchyard nahrazuje `projects/personal/agent`.

Návrh: [`design.md`](design.md), identita a práva: [`identity.md`](identity.md), agenti: [`agents.md`](agents.md). Původní návrh api2mcp: [`../plan.md`](../plan.md) (historie).

## Stav

Návrh je uzavřený (3 kola security review, rozhodnutí v sekci 1). Další krok je **Fáze 0**
(přejmenování) na vlastní větvi z `master` po merge tohoto plánu. Vědomě odložené: formát
packu a pluginu, protokol runneru, git pro nedůvěryhodné repozitáře, otázky agenta, chat přes
pluginy, stdio MCP, kvóty.

---

## 1. Rozhodnutí

**Kdo systém používá:** běžní uživatelé ho prakticky nevidí. Volají hotové tools přes MCP
(nebo je volají jejich hooky a rutiny) a nic nenastavují. Definice, instance, schvalování a
triggery spravují **power useři** (`editor`, `approver`, `admin`). UI se navrhuje pro ně.
Osobní agenti, osobní runnery a osobní napojení na GitHub/GitLab nejsou cílový use case.
Model je ale jednotný a vazby fungují stejně, nic se kvůli tomu nezakazuje ani nepřidává.

| Téma | Rozhodnutí |
|---|---|
| Základ | Evoluce `api2mcp` v témže repu. Breaking, bez kompatibility s 0.1. F13 migruje později, ručně. |
| Název | `switchyard`: repo `xmiksay/switchyard`, binárky `switchyard` a `switchyard-runner`, prefix `SY_`, image `ghcr.io/xmiksay/switchyard{,-runner}`. |
| Skriptování | Rune (async). Rhai se odstraní, stávající skripty se přepíšou ručně. |
| Definice | DB je zdroj pravdy, editor v SPA. Space věci mají historii verzí: schválená běží dál, úprava je čekající verze, sada změn se přepíná atomicky, schvalování s diffem. Formát packu a protokol runneru se navrhnou až po základním modelu. |
| Prostory | Jeden sdílený space a osobní prostor každého uživatele. Osobní definice vidí space, space nevidí osobní. Slug je unikátní per druh v celém systému, stínění neexistuje. |
| Credentials | Jen přes autorizace. Space nikdy nevolá osobní instance, osobní prostor smí volat space instance (s `call`). |
| Login a práva | Jen OIDC. Claim: `member`, `endpoint.<slug>.call|review` (deterministické věci), `agent.<slug>.call|read|write` (agenti, jen systémová práva), exact match, `editor` (drafty ve space), `approver`, `admin`. Každá space věc se schvaluje, volat jde jen schválená. Osobní prostor bez schvalování. |
| Hook | Bez vlastních práv. Spouští jen schválený balíček, který běží na svém schválení (definer rights). |
| Exekuce | Nejdřív příkazy přímo na serveru (jen schválené space commandy). Později runner daemon (odchozí WS) a k8s Job, pak server nic nespouští. |
| Nasazení | Server v k8s, 1 replika ve v1. |
| Runnery | Space runner registruje `admin` a spouští jen schválené space věci. Osobní runner registruje kdokoli a spouští jen osobní definice vlastníka. Runner a provozovatel jsou důvěryhodní. |
| Claude účet | Autorizace (`token` = API klíč / token předplatného, `runner_login` = existující přihlášení CLI na konkrétním runneru, za které ručí jeho provozovatel; switchyard `claude login` nikdy nevolá), povinná v instanci agenta. Použitelná pro cokoli podle práv. Za podmínky Anthropic ručí provozovatel. Osobní předplatné na k8s se neplánuje. |
| Bez runneru | Fronta do `queue_ttl`, pak `expired`. |
| Agent runtime | Trait `AgentRuntime`. Ve v1 jen Claude Code, další CLI (entanglement, Codex…) později. |
| Agent definice | system prompt, runtime, model, effort, budget, skills, subagenti, setup kroky (checkouty jako v GH Actions), allowlist nástrojů. |
| Agent režimy | `oneshot` s JSON schema a interaktivní `session` s plochým chatem. |
| Agent ↔ API | Jen přes MCP endpoint s run tokenem. Výjimky z I4 (Claude token, token externího MCP, git token) jsou vyjmenované v design §11. |
| Restart serveru | Runy na runnerech pokračují. Rune skripty na serveru → `interrupted`. |
| Cron | Trigger `schedule` vedle hooku, cílem schválený balíček, bez uživatele (jen aplikační instance). Bez dohánění zmeškaných běhů, překrývající se běh se přeskočí. |
| Endpointy | Space objekt s explicitním seznamem toolů a vnořených endpointů, volatelný i ze skriptů vlastní funkcí (`endpoint("<endpoint>", "<tool>", args)`), zveřejněný přes MCP (`/mcp/{endpoint}`) i HTTP API (`/api/v1/{endpoint}/{tool}`, OpenAPI). Endpoint je jednotka přístupu (`endpoint.<slug>.call`, `.review`). HTTP čeká do `wait`, pak vrátí `run_id`. |
| Stav | Key-value DB pro skripty, oddělená per space a uživatel, klíč = namespace + klíč, volný přístup v rámci prostoru, TTL, režimy `value` a `hash` (write/compare), CAS přes verzi. UI: editor čte, approver a admin čtou a upravují. |
| Webhook presety | Jádro: obecné `hmac` (s volitelným timestampem) a `token`. Presety služeb dodávají pluginy. |
| Pluginy | Verzovaný pack (definice, balíčky, hook preset, konfigurace). Instalace = drafty ke schválení. Jen veřejný webhook. První: GitHub, GitLab, Slack, Telegram. Zdroj: YAML ve složce `plugins/` tohoto repa, zabalené do binárky. Chat přes Slack/Telegram později. |
| Definice × instance | Definice nese jen „jak“, nikdy token. Instance (run, připojení) nese identitu a mintuje krátkodobé tokeny až při použití. |
| Externí aplikace | `external_app` (IdP i forge), autorizace (`delegated` / `oauth` / `token` / `app`), instance API/MCP/repozitářů = definice + autorizace + scope; schvalování každé space věci, `call` na schválené instance a balíčky (definer rights). Toky OBO, token exchange, client credentials, app installation, authorization code. Delegace z tokenu v requestu (krátká), z grantu session/MCP, nebo pro osobní triggery z výslovně povoleného trigger grantu. Dlouhé běhy přes nedelegované autorizace a systémové tokeny. |
| Repozitáře | Definice nad forge app s identitou `app` / `user`, připojují se k agentovi. Klonuje runner, token obnovuje přes server. |
| Externí MCP | Definice nad externí app, připojuje se přímo k agentovi. I4 pro ně vědomě neplatí. |
| Secrets | Šifrované v DB (AES-GCM, klíče z `SY_SECRET_KEYS`, rotace). |
| Tokeny | Limity na run (`max_budget_usd`, `effort`), model per agent a denní limity z `total_cost_usd`. |

---

## 2. Fáze

Priorita: **registrace hooků a cronů, oprávnění, Rune místo Rhai**. Příkazy nejdřív běží
přímo na serveru, runnery a agenti přijdou později. Kompatibilita s během `agent` není
potřeba (`agent` běží, dokud ho poslední fáze nenahradí).

Každá fáze je jeden issue, jedna větev a jedno PR. Musí projít `make verify` a ve stejném PR
aktualizovat `.claude/CLAUDE.md`, `docs/architecture.md`, `README` a `.env.example`.

### Fáze 0 — Přejmenování
Repo, crate, binárka, prefix `SY_`, image, cookie `sy_session`, dokumentace.
**Hotovo:** `make verify` zelené, `rg -i 'api2mcp|A2M_'` najde jen historii.

### Fáze 1 — Rune místo Rhai
Modul `script` na Rune, port stdlib, golden test host API, přepis `examples/` a
`docs/scripting.md`.
Stavová DB (`state_*`, režimy `value` a `hash`, TTL, CAS).
**Hotovo:** stávající skriptové testy projdou v Rune ekvivalentu, testy stavu (oddělení
prostorů, TTL, CAS při souběhu, `hash` nejde přečíst), sandbox test (žádný fs,
síť ani env), nekonečná smyčka skončí na instrukčním budgetu.

### Fáze 2 — Oprávnění, autorizace, instance, schvalování
Jen OIDC, claim (`member`, `endpoint.<slug>.call|review`, `editor`, `approver`, `admin`) se snapshotem a TTL,
`authz`, `owner_id` → scope, slug unikátní per druh v celém systému. Externí aplikace, autorizace (OBO, token exchange,
client credentials, token), instance = služba + autorizace, `auth_provider` se ruší.
Endpointy s explicitním seznamem toolů, HTTP API
(`/api/v1/{endpoint}/{tool}`, `wait` → `run_id`, OpenAPI). Balíčky, schvalování a hash, verze (schválená běží dál, čekající verze, sady změn s atomickým
přepnutím, kaskáda, diff). Šifrování secrets. Systémové tokeny. Přepínač
Space/Moje v SPA. Migrace: stávající data → osobní definice vlastníků, stávající auth
providery → autorizace `token` a instance.
**Hotovo:** integrační testy matice claimů × scope (exact match), schvalování
a čekající verze po změně závislosti (produkce dál na schválené, atomické přepnutí sady), unikátnost slugů, OBO proti mock IdP, „space nikdy nevolá osobní
objekty“, delegované instance na tokenu volajícího a `tools/list` bez neschválených a nepovolených toolů.

### Fáze 3 — Hooky, cron, pluginy
Sjednocené `runs` (stavy `queued`/`running`/terminální, `parent_run_id`, watchdog
`max_duration`). Entita `hook` (presety `hmac` s timestampem a `token`, dedupe, 202 +
asynchronní balíček, retry jen před prvním zápisem, `event()`), entita `schedule` (cron,
overlap, bez dohánění), pluginy z `plugins/` (GitHub, GitLab), registrace a správa v UI,
přehrání doručení proti draftu.
**Hotovo:** platný i neplatný podpis pro každý preset, replay a duplicitní doručení, limit
payloadu, cron přes restart (nic se neztratí ani nezdvojí), overlap a statická kontrola
`requires: user`.

### Fáze 4 — Příkazy na serveru
Entita `command`, backend `server` za traitem `Executor` (později přibude `runner`): argv bez
shellu, typované parametry (hodnota nesmí začínat `-`), prázdné env kromě allowlistu a
`env_from`, maskování `env_from` ve výstupu, procesní skupina a kill při `max_duration`.
Na serveru běží jen **schválené space commandy**. Nástroje dodá odvozený image
(`FROM switchyard`), základ budoucího image runneru. Osobní commandy přijdou s runnery.
**Hotovo:** testy timeoutu (zabití celé skupiny), ořezu a maskování výstupu, prázdného env.

### Fáze 5 — Runnery
Entita `runner`, registrace (space jen `admin`, osobní kdokoli), WS protokol vázaný na lease,
binárka `switchyard-runner daemon`, dispatch podle labelů, fronta s `queue_ttl`, obnova
tokenů jen přes WS, backend `runner` pro commandy, osobní commandy.
**Hotovo:** integrační test se skutečným runnerem v procesu: command proběhne, ztráta
heartbeatu → `interrupted`, `queue_ttl` → `expired`, zpráva k cizímu lease se odmítne.

### Fáze 6 — Agent oneshot, skills, subagenti, setup
Entity `agent` a `skill`, `AgentRuntime` + `claude_code`, workspace (`.claude/`, `.mcp.json`),
`setup`, run token a MCP do agenta, `agent()` v Rune, HTTP API agentů (`/api/v1/agents/{agent}`),
práva `agent.<slug>.call|read`, agent jen se systémovými instancemi, skills jako MCP
prompty, Claude účet, `total_cost_usd` a limity.
**Hotovo:** fake `claude` (nahraný stream-json): úspěch, schema violation, `setup_failed`,
timeout, pád, překročení limitu; workspace nenačte `~/.claude` hostitele.

### Fáze 7 — Session a chat UI
`agent_send()`, `agent_status()` (polling, Rune nečeká), právo `agent.<slug>.write`, HTTP API instancí
(`/instances/{id}/messages`, SSE), stdin přes WS, `waiting_input`, idle timeout, „Pokračovat“ jako
nový run s novým resolve, plochý chat se sbalenými subagenty.
**Hotovo:** fake-claude testy multi-turnu, idle timeoutu, Stopu a pádu uprostřed turnu. Vue
testy sbalování podle `parent_tool_use_id`.

### Fáze 8 — k8s Job runner
Server zakládá Job (image z allowlistu, init container s runnerem, jednorázový token
spotřebovaný prvním `hello`), ServiceAccount a RBAC, úklid Jobů.
**Hotovo:** test proti `kind` clusteru v CI (nebo dokumentovaný ruční test, uvést v PR).

### Fáze 9 — Náhrada `agent`
Plugin GitHub/GitLab: hook → balíček → session agent se setup checkoutem → komentář přes
api_call. Provoz vedle `agent`, přepnutí webhooků a vypnutí `agent`.

### Později
Otázky agenta a odpovědi (`AskUserQuestion`, [`agents.md`](agents.md)), napojení pluginů (Slack, Telegram)
na rozhraní zpráv session agenta, tool approvals v chatu, další agent runtimes, více replik
serveru (LISTEN/NOTIFY), git mechanika pro nedůvěryhodné repozitáře ([`identity.md`](identity.md)
§5), správa rolí v aplikaci (pokud claim nestačí).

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
závislosti, hook bez vlastních práv, run token = manifest ∩ endpoint, session jen pro
iniciátora, runnery podle autora a iniciátora, allowlist tools externího MCP.

Přijato po review:

- **Schvalovatelé jsou důvěryhodní.** `approver` má fakticky práva
  provozovatele serveru nebo runneru (spuštění kódu) a space balíček s delegovanou instancí jede
  na delegaci toho, kdo ho zavolá. Za jiného uživatele ale nevolá nikdo.
- **Osobní triggery** (hook, cron, skript) smí volat vše, co smí volat jejich vlastník ze
  space. Osobní hook (i s uloženým grantem) nemá žádné povinné zabezpečení navíc: jedná
  jménem uživatele a riziko nese on.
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

Otevřené nálezy z review (medium/low), k zapracování v příslušné fázi:

- **Webhooky:** dedupe klíč vždy se sha256 těla, `hmac` s podepsaným timestampem a oknem,
  retence dedupe ≥ okno, hlavičky do `event()` a úložiště jen přes allowlist (secret hooku
  nesmí do skriptu ani logu), porovnání v konstantním čase.
- **OAuth / MCP:** token vázaný na endpoint (RFC 8707), consent ukazuje hostitele redirect URI
  a delegované downstreamy, přijímat jen access tokeny login IdP (ne ID token; `scp`, `iss`,
  `tid`), max. životnost grantu, smazání refresh tokenu při logoutu.
- **Runner:** server vynucuje `max_duration` i vlastním watchdogem a na runu je uložená
  identita runneru.
- **Náklady a DoS:** `max_concurrent` na agentovi a hooku, rezervace `max_budget_usd` proti
  dennímu limitu při dispatchi, rate limit hooku, paměťový limit Rune.
- **SSRF:** všechna odchozí spojení serveru (OIDC discovery, JWKS, token endpointy, forge)
  přes guardovaný klient, in-cluster IdP jen explicitním allowlistem.
- **Revokace:** obnova claimu z refresh tokenu, při
  revokaci vyprázdnit cache tokenů a poslat `cancel` běžícím runům, zdokumentovat zbytkovou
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
   v commandu nebo agentovi.
5. **Formát stream-json** se mění mezi verzemi CLI. Tolerantní parser, fixtures z reálné verze
   a verze CLI uložená na každém runu.
6. **Entra ID app roles:** počet rolí na aplikaci je omezený. Při velkém počtu instancí a
   balíčků je potřeba to ověřit.
7. **Rune:** malá komunita. Přesný pin verze a host API za tenkou vrstvou. Přepis z Rhai stojí
   čas bez nové funkce.
8. **Rozsah.** Fáze 0–8 jsou dohromady víc práce než celý dosavadní api2mcp. První nová
   hodnota (webhooky) přichází ve Fázi 3, po Rune a právech.
