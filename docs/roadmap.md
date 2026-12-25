# switchyard — roadmap

`api2mcp` se mění na **switchyard**: události (webhook, MCP, člověk v UI) směruje Rune skriptem
na akce (API volání, příkaz, AI agent). Commandy a agenti běží na **runnerech** (PC vývojáře
nebo k8s Job). Switchyard nahrazuje `projects/personal/agent`.

Návrh: [`design.md`](design.md), identita a práva: [`identity.md`](identity.md), agenti: [`agents.md`](agents.md), pluginy: [`plugins.md`](plugins.md). Původní návrh api2mcp: [`../plan.md`](../plan.md) (historie).

## Stav

Fáze 0, Fáze 1 (Rune a stav), celá **Fáze 2** (2a identita a práva, 2b autorizace a instance,
2c schvalování a verze, 2d endpointy, HTTP API a runy), **Fáze 3** (hooky a cron) a **Fáze 4**
(commandy na serveru) jsou hotové. Další krok je **Fáze 5**.
Delegace přes vlastní OAuth server ([`identity.md`](identity.md) §2) je potvrzená. Vědomě odložené: formát
pluginu a packu (návrh před Fází 5), protokol runneru, git pro nedůvěryhodné repozitáře, otázky agenta, chat přes
pluginy, stdio MCP, kvóty.

**Databáze se nemigruje.** Přechod na switchyard maže a zakládá DB znovu, žádná migrace dat
z api2mcp.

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
| Login a práva | OIDC (produkce). Heslový login jen pro vývoj a testy, ve výchozím stavu vypnutý (`SY_PASSWORD_LOGIN`, 2a/O1). Claim: `member`, `endpoint.<slug>.call|review` (deterministické věci), `agent.<slug>.call|read|write` (agenti, jen systémová práva), exact match, `editor` (drafty ve space), `approver`, `admin`. Každá space věc se schvaluje, volat jde jen schválená. Osobní prostor bez schvalování. |
| Hook | Bez vlastních práv. Spouští jen schválený balíček, který běží na svém schválení (definer rights). |
| Exekuce | Nejdřív příkazy přímo na serveru (jen schválené space commandy). Později runner daemon (odchozí WS) a k8s Job, pak server nic nespouští. |
| Nasazení | Server v k8s, 1 replika ve v1. |
| Runnery | Space runner registruje `admin` a spouští jen schválené space věci. Osobní runner registruje kdokoli a spouští jen osobní definice vlastníka. Runner a provozovatel jsou důvěryhodní. |
| Claude účet | Autorizace (`token` = API klíč / token předplatného, `runner_login` = existující přihlášení CLI na konkrétním runneru, za které ručí jeho provozovatel; switchyard `claude login` nikdy nevolá), povinná v instanci agenta. Použitelná pro cokoli podle práv. Za podmínky Anthropic ručí provozovatel. Osobní předplatné na k8s se neplánuje. |
| Bez runneru | Fronta do `queue_ttl`, pak `expired`. |
| Agent runtime | Trait `AgentRuntime`. Ve v1 jen Claude Code, další CLI (entanglement, Codex…) později. |
| Agent definice | system prompt, runtime, model, effort, budget, skills, subagenti, setup kroky (checkouty jako v GH Actions), allowlist nástrojů. |
| Agent režimy | `oneshot` s JSON schema a interaktivní `session` s plochým chatem. |
| Agent ↔ API | Jen přes MCP endpoint s run tokenem. Výjimky z I4 (Claude token, token externího MCP, git token) jsou vyjmenované v design §12. |
| Restart serveru | Runy na runnerech pokračují. Rune skripty na serveru → `interrupted`. |
| Cron | Trigger `schedule` vedle hooku, cílem schválený balíček, bez uživatele (jen aplikační instance). Bez dohánění zmeškaných běhů, překrývající se běh se přeskočí. |
| Endpointy | Space objekt s explicitním seznamem toolů a vnořených endpointů, volatelný i ze skriptů vlastní funkcí (`endpoint("<endpoint>", "<tool>", args)`), zveřejněný přes MCP (`/mcp/{endpoint}`) i HTTP API (`/api/v1/{endpoint}/{tool}`, OpenAPI). Endpoint je jednotka přístupu (`endpoint.<slug>.call`, `.review`). HTTP čeká do `wait`, pak vrátí `run_id`. |
| Stav | Key-value DB pro skripty, oddělená per space a uživatel, klíč = namespace + klíč, volný přístup v rámci prostoru, TTL, režimy `value` a `hash` (write/compare), CAS přes verzi. UI: editor čte, approver a admin čtou a upravují. |
| Webhook presety | Jádro: obecné `hmac` (s volitelným timestampem) a `token`. Presety služeb dodávají pluginy. |
| Pluginy | Entita `plugin` s YAML, vzniklé objekty na ni odkazují. Fáze 5, před runnery a agenty, formát se navrhne před fází. Předběžně: verzovaný pack (definice, balíčky, hook preset, konfigurace). Instalace = drafty ke schválení. Jen veřejný webhook. První: GitHub, GitLab, Slack, Telegram. Zdroj: YAML ve složce `plugins/` tohoto repa, zabalené do binárky. Chat přes Slack/Telegram později. |
| Definice × instance | Definice nese jen „co“, nikdy token. Autorizace nese „jak“. Instance = služba + autorizace. Běh nese identitu a mintuje krátkodobé tokeny až při použití. |
| Externí aplikace | `external_app` (IdP i forge), autorizace (`none` / `delegated` / `oauth` / `token` / `app`), instance API/MCP/repozitářů = definice + autorizace + scope; schvalování každé space věci, přístup přes endpointy (definer rights). Toky OBO, token exchange, client credentials, app installation, authorization code. Delegace z tokenu v requestu (krátká), z grantu session/MCP, nebo pro osobní triggery z výslovně povoleného trigger grantu. Dlouhé běhy přes nedelegované autorizace a systémové tokeny. |
| Repozitáře | Definice nad forge app s identitou `app` / `user`, připojují se k agentovi. Klonuje runner, token obnovuje přes server. |
| Externí MCP | Definice nad externí app, připojuje se přímo k agentovi. I4 pro ně vědomě neplatí. |
| Secrets | Šifrované v DB (AES-GCM, klíče z `SY_SECRET_KEYS`, rotace) přes šev `SecretBackend`. **Vault/OpenBao volitelně, později** (kryptografie: Transit encrypt/decrypt a rotace klíče za `SecretBackend`, šifrované hodnoty dál v Postgresu). |
| Vyměnitelné vrstvy | Kritické části sedí za traitem, aby šel backend vyměnit nebo přidat: kryptografie (`SecretBackend`), získání tokenu (`TokenExchanger`), token volajícího (`SubjectTokens`), validace IdP tokenu (`AccessTokenValidator`), skriptovací engine (`ScriptEngine`), později `Executor` a `AgentRuntime`. Jeden trait na skutečný šev, jedna implementace, žádné spekulativní vrstvy ([`design.md`](design.md) §11). |
| Tokeny | Limity na run (`max_budget_usd`, `effort`), model per agent a denní limity z `total_cost_usd`. |

---

## 2. Fáze

Priorita: **registrace hooků a cronů, oprávnění, Rune místo Rhai**. Příkazy nejdřív běží
přímo na serveru, runnery a agenti přijdou později. Kompatibilita s během `agent` není
potřeba (`agent` běží, dokud ho poslední fáze nenahradí).

Každá fáze je jeden issue, jedna větev a jedno PR. Musí projít `make verify` a ve stejném PR
aktualizovat `.claude/CLAUDE.md`, `docs/architecture.md`, `README` a `.env.example`.

### Fáze 0 — Přejmenování
Přejmenování **všude**: repo, crate, binárka, prefix env `SY_` (včetně `SY_SEED_*`), image,
cookies (`sy_session`, `sy_oidc_flow`), DB role a databáze v `Makefile` (`make db-create`),
`docs/`, `README`, `.env.example`, testy. Verze `0.2.0`.
**Hotovo:** `make verify` zelené, `rg -i 'api2mcp|a2m_'` najde jen historické zmínky
v `docs/roadmap.md`, `docs/design.md`, `docs/identity.md` a `plan.md`. Hranice a kontrakty
(sekce *Vyměnitelné vrstvy* v `design.md`) se zapíšou do `docs/architecture.md`.

### Fáze 1 — Rune místo Rhai a stav
Modul `script` na Rune, port stdlib, golden test host API, přepis `examples/` a
`docs/scripting.md`. Přenáší se **dnešní signatura** `api(alias, args)`, nová
`api(instance, metoda, args)` přijde s instancemi ve 2b. Stavová DB (`state_*`, design §5). Do Fáze 2 se stav odděluje podle
`owner_id` (space ještě neexistuje), Fáze 2 DB zakládá znovu se scope.
I7 a test `tests/determinism.rs` se ruší (objekty v Rune nemají stabilní pořadí iterace).
**Hotovo:** stávající skriptové testy projdou v Rune ekvivalentu, testy stavu (oddělení
vlastníků, TTL, CAS při souběhu včetně založení, `hash` nejde přečíst, limity), sandbox test
(žádný fs, síť ani env), nekonečná smyčka skončí na instrukčním budgetu, alokace nad
paměťový limit skript ukončí.

### Fáze 2 — Oprávnění, autorizace, instance, schvalování
Rozdělená do čtyř PR, každé s vlastním `make verify`. **Před každou podfází se udělá krátký
cílený návrh nad skutečným kódem** a teprve pak se staví. Detaily (zrnitost verzí, mazání,
mapování control plane na role, vrstva stavu draftu) se rozhodnou tam. **Přechod** (skončil
s 2c): dokud nebylo schvalování, zapisoval do space jen `admin`. Podfáze se nevydávají samostatně.

- **2a – Identita a práva:** jen OIDC (login s `offline_access` a scope switchyardu), claim
  (`member`, `endpoint.<slug>.call|review`, `agent.<slug>.call|read|write`, `editor`,
  `approver`, `admin`), snapshot obnovovaný z refresh tokenu grantu, `user disable`, `authz`,
  scope (space / osobní), slugy unikátní per druh v celém systému, rezervované slugy,
  šifrování secrets (AES-GCM s AAD, `SY_SECRET_KEYS`), session cookie jen na `/api/*` (SPA).
  **Hotovo:** matice claimů × scope (exact match), mock IdP v testech (nahradí heslové loginy
  v integračních testech), obnova claimu z grantu session, `user disable`, claim nikdy
  nedá přístup k osobnímu objektu jiného uživatele, session cookie na `/mcp/*` a `/api/v1/*`
  odmítnuta.
  **Rozhodnutí 2a** (otevřené body cíleného návrhu):
  - **O1 – heslový login:** zůstává jen jako volba pro vývoj a testy, ve výchozím stavu vypnutá
    (`SY_PASSWORD_LOGIN=true` ji zapne). Heslové uživatele a jejich práva (lokální seznam se
    stejnými stringy jako claim) zakládá jen CLI (`switchyard user add <email> --perms
    member,admin`, `make dev-user`). Produkční login je OIDC. Skutečný IdP se testuje ručně proti
    instanci oauth.cz, CI používá mock IdP. Jednotná brána (`member`, `disabled_at`) platí i pro
    heslové uživatele; jejich seznam je lokální a autoritativní, TTL na něj neplatí. S vypnutým
    `SY_PASSWORD_LOGIN` je heslový účet zcela neaktivní: brána (`principal::gate`) ho odmítne
    stejným 401 jako zablokovaný účet pro session, OAuth token i service token.
  - **O2 – zdroj práv:** validovaný ID token (`iss`, `aud`/`azp`, `exp`, `nonce` při loginu).
    Refresh bez `id_token` se počítá jako neúspěšná obnova práv: snapshot zůstává a běží TTL.
    ID token bez claimu `SY_OIDC_PERMS_CLAIM` znamená prázdná práva: snapshot se přepíše na `[]`
    a uživatel okamžitě ztrácí přístup.
  - **O3 – kadence obnovy:** líně při použití session, když vypršel `access_expires_at` grantu.
    Bez sweeperu na pozadí.
  - **O4 – holý token login IdP na `/mcp`:** odloženo do 2b (spolu s OBO).
  - **O5 – `user disable` je vratný:** `disable` smaže sessions, granty a OAuth tokeny a service
    tokeny jen blokuje; `enable` vrátí login i service tokeny.
  - **O6 – MCP control plane:** zapisuje do osobního prostoru, `admin` smí parametrem `scope`
    i do space.
- **2b – Autorizace a instance:** externí aplikace, autorizace (`none`, `delegated` OBO /
  token exchange, `app` client credentials, `token`), instance = služba + autorizace,
  `auth_provider` se ruší, `secrets rotate`, delegace přes vlastní OAuth server (identity §2).
  Endpoint = **explicitní seznam** instancí, skriptů a commandů (tag výrazy končí), skripty
  volají `api(instance, metoda, args)` s manifestem instancí.
  Ve schématu už tabulka `plugins` (YAML) a sloupec `source_plugin_id` u objektů, zatím
  bez logiky ([`plugins.md`](plugins.md)).
  **Hotovo:** OBO a token exchange proti mock IdP, osobní instance nad space autorizací
  odmítnuta, šifrování a rotace, „space nikdy nevolá osobní“.
  **Rozhodnutí 2b** (otevřené body cíleného návrhu):
  - **O1 – klient delegovaných toků:** OBO a token exchange jedou přes vestavěnou externí
    aplikaci `login` sestavenou z `SY_OIDC_*` (rezervovaný slug, žádný secret v DB). `delegated`
    autorizace se na jinou aplikaci neodkazuje.
  - **O2 – osobní `delegated` autorizace:** ano. Běžný uživatel si ji založí nad `login` a použije
    ve své osobní instanci (i nad space službou); OBO jede na jeho vlastním tokenu.
  - **O3 – credential z env:** zrušen (`SY_CRED_*` je pryč). Všechny secrets jsou jen zapečetěné
    v DB a `secrets rotate` pokryje všechny.
  - **O4 – druh `oauth`:** ve 2b jen rezervovaný ve schématu (stejně jako `runner_login`);
    tok „Připojit účet“ přijde s prvním pluginem, který ho potřebuje.
  - **O5 – životnost MCP grantu:** bez vlastního stropu. Absolutní TTL OAuth rodiny tokenů
    (30 dní); retention smaže grant hodinu po zániku jeho posledního tokenu.
  - **Vault/OpenBao:** volitelná budoucí komponenta, ve 2b neimplementovaná; jen šev
    `SecretBackend` s lokálním keyringem jako jedinou implementací.
  - **Smazání space služby s cizími osobními instancemi:** odpojit a označit jako rozbité.
    Služba se smaže, osobní instance (`service_id` → `NULL`) a jejich položky v osobních
    endpointech zůstanou; volání skončí `service_deleted`, API/UI ukáže `broken`, vlastník
    instanci opraví nebo smaže. Žádný člen tak smazání neblokuje. Space instance a api_calls nad
    službou smazání dál odmítnou (validace), space instance se nikdy neodpojí
    ([`identity.md`](identity.md) §1).
- **2c – Balíčky, schvalování, verze:** manifest, hash, draft (jen schválené závislosti),
  čekající verze s piny, sady změn přepínané v jedné transakci, diff, `approver`.
  **Hotovo:** produkce dál na schválené verzi, atomické přepnutí sady, draft nikdy nepoužije
  neschválenou instanci s aplikační autorizací, volání space věcí v draftu se autorizuje
  jako volání autora (editor bez práva nezavolá schválenou aplikační instanci).
  **Balíček má sloupec `kind`** (např. `language`, `CHECK IN ('rune')`), aby šla později přidat
  deklarativní YAML pravidla bez změny schématu a API (viz Později).
  **Rozhodnutí 2c** (cílený návrh nad kódem; podrobně [`approvals.md`](approvals.md#rozhodnutí-2c)):
  živé tabulky drží jen schválený stav a draft je obsah čekající verze s piny; kaskáda do
  instancí, skriptů i endpointů; sada změn = souvislá komponenta čekajících verzí, schválená
  v jedné transakci (hash z UI, `409` / `422`); `editor` navrhuje drafty, `approver` schvaluje
  jen v UI, čtyři oči `SY_APPROVAL_FOUR_EYES` (výchozí vypnuto); credentialy mimo verzi.
  Draft běh smí jen autor; neschválená instance jen s `delegated` / `none`, aplikační
  autorizace jen pro autora `approver` / `admin` (**O2**); volání schválených space věcí
  jako autor (B1).
  **Rozhodnuté otázky z review 2c:** (1) smazání space služby, na kterou odkazuje space
  instance, zůstává odmítnuté (`400` s názvem instance), nic se nekaskáduje; (2) čtyři oči
  drží „autor = poslední editor“, uložení beze změny je no-op (autor ani `updated_at` se
  nezmění, nová verze nevznikne); (3) hash nekryje `versions.sealed` / `expires_at` (T7,
  credentialy mimo verzi, jen `admin`); (4) O2 stačí role spouštějícího `approver` / `admin`,
  aplikační credential tak může dojít i na instanci, kterou ve stejné sadě změnil jiný
  editor. **O1:** testovací běh píše do vrstvy draftu klíčované id verze (čtení
  propadá do ostrého stavu, vrstva zaniká rozhodnutím o verzi).
- **2d – Endpointy, HTTP API, runy:** sjednocené `runs` (stavy `queued` / `running` /
  terminální, `parent_run_id`, watchdog `max_duration`, endpoint, přes který run vznikl),
  vnořené endpointy, MCP, HTTP API (`wait` → `202` + `run_id`, SSE),
  OpenAPI, systémové tokeny.
  **Hotovo:** `tools/list` a OpenAPI bez neschválených a nepovolených toolů, strop a aliasy
  endpointu i při volání ze skriptu, `wait` → `202`, `review` jen pro runy daného endpointu.
  **Rozhodnutí 2d:** [`approvals.md`](approvals.md#rozhodnutí-2d) (O1 `endpoint()`, O2 vnoření
  = definer rights, osobní nad space ověří `call` vlastníka; O3 strom runů, log teče nahoru;
  `endpoint()` sdílí budget rodiče — jedno volání za `endpoint()`, dítě v těsnějším ze zbytku
  rodiče a budgetu B, spotřeba dítěte se připíše rodiči; OAuth token s audience MCP platí na
  `/api/v1` se stejnými granty endpointů).

### Fáze 3 — Hooky a cron
Entita `hook` (presety `hmac` s timestampem a `token`, dedupe, 202 + asynchronní balíček,
retry jen před prvním zápisem, `event()`), entita `schedule` (cron, overlap, bez dohánění),
trigger grant pro osobní triggery, registrace a správa v UI, přehrání doručení proti draftu.
**Hotovo:** platný i neplatný podpis pro každý preset, replay a duplicitní doručení, limit
payloadu, cron přes restart (nic se neztratí ani nezdvojí), overlap a statická kontrola, že
trigger nevede k delegované instanci.
**Rozhodnutí 3:** [`approvals.md`](approvals.md#rozhodnutí-3) (O1 cíl = schválený skript bez
stropu, runy čte `admin` a `hook|schedule.<slug>.review`, osobní trigger smí space skript s
`script.<slug>.call`; O2 rozbitý trigger dostane `problems`, schválení projde; O3 uložené
doručení přehraje jen jeho čtenář; O4 `state_*` není zápis pro retry; O5 hook bez podepsaného
timestampu deduplikuje i na sha256 těla, ne jen na nepodepsané `delivery_id`).

### Fáze 4 — Příkazy na serveru
Entita `command`, backend `server` za traitem `CommandExecutor` (později přibude `runner`): argv bez
shellu, `argv[0]` je absolutní cesta, typované parametry (hodnota nesmí začínat `-`, pokud to parametr výslovně nepovolí). Env je
prázdné: command dostane jen statické hodnoty ze své definice a `env_from`, nic z env serveru.
`cwd` je dočasný adresář runu (`/tmp/sy/{run_id}`, po běhu smazaný). Strop souběžných commandů
na serveru (`SY_MAX_COMMANDS`, výchozí 4; nad strop čeká run ve frontě do `queue_ttl`,
pak `expired`). Maskování `env_from` ve výstupu, procesní skupina
a kill při `max_duration`. Na serveru běží jen **schválené space commandy**. Nástroje dodá
odvozený image (`FROM switchyard`), základ budoucího image runneru.
**Hotovo:** testy timeoutu (zabití celé skupiny), ořezu a maskování výstupu, prázdného env,
stropu souběhu.
**Rozhodnutí 4:** [`approvals.md`](approvals.md#rozhodnutí-4) a
[`scripting_commands.md`](scripting_commands.md).

- **O1 – commandy jsou vždy zapnuté, bez allowlistu cest.** Žádné `SY_COMMAND_ALLOWED_PATHS`
  ani vypínač. `argv[0]` je dál literální absolutní normalizovaná cesta bez `PATH` lookupu a
  platí celý hardening (shim `switchyard __exec`, prázdné env, rlimity, procesní skupina
  s TERM → KILL, `PR_SET_DUMPABLE=0` serveru, úklid pracovních adresářů). **Schválit command
  znamená spustit kód na serveru** se sítí a uid serveru; provozu se doporučuje
  `SY_APPROVAL_FOUR_EYES=true`.
- **O2 – neschválený command** (i draft skriptu, který ho volá, a command se změněnou
  `env_from` instancí) spustí test-runem jen autor draftu s rolí `approver`/`admin`. Editor má
  jen náhled argv (`POST /api/commands/{slug}/argv`, nic nespouští). Schválený command
  test-runuje `approver`/`admin`.
- **O3 – každý command je zápis.** Pole `access` neexistuje. Run commandu vždy označí první
  zápis před spawnem (hook se po něm neopakuje) a endpoint se stropem `read` command neuvede
  (`422`/`400` při uložení). Skript pod takovým endpointem ho přes manifest `commands` volat
  smí (definer rights, jako `api()`).
- **O4 – povinné `max_duration`** mají jen commandy (a agenti ve F7). Skripty dál chrání
  globální `SY_RUN_MAX_DURATION`. Design §4 je opravený.
- **O5 – výstup až po doběhnutí.** Živý stream přijde ve F6 s `run_events`.
- **Technicky:** šev `exec::CommandExecutor` (jedna metoda `execute`, fronta patří backendu,
  cancel = drop future), dnes `LocalExecutor`. Run commandu jde `queued → running` (s novým
  `deadline_at`) nebo `expired`, vlastní okno `queue_ttl + max_duration + grace` místo
  `SY_RUN_MAX_DURATION`, co proces udělal je v `runs.exec`. Osobní commandy server odmítne
  (`422 personal_commands_need_runner`) – přijdou s runnerem. `env_from` smí jen instance
  s autorizací `token` nebo `app` (kontroluje se plánem při každém draftu i schválení).

### Fáze 5 — Pluginy
Entita `plugin` (YAML, verze) a instalace do space nebo osobního prostoru: z manifestu vzniknou
drafty (služby, instance bez secrets, hooky, skripty, endpointy) s `source_plugin_id`,
instalující vyplní autorizace a secrets, aktualizace = nové čekající verze, odinstalace podle
`source_plugin_id`. Zdroj `plugins/` v repu. První pluginy: GitHub, GitLab (presety hooků).
Před fází cílený návrh formátu pluginu a packu ([`plugins.md`](plugins.md)).
**Hotovo:** instalace, aktualizace a odinstalace pluginu end-to-end, kolize slugů, secrets
nikdy v packu, vše vzniká jako draft.

### Fáze 6 — Runnery
Entita `runner`, registrace (space jen `admin`, osobní kdokoli), WS protokol vázaný na lease,
binárka `switchyard-runner daemon`, dispatch podle labelů, fronta s `queue_ttl`, obnova
tokenů jen přes WS, backend `runner` pro commandy, osobní commandy.
**Hotovo:** integrační test se skutečným runnerem v procesu: command proběhne, ztráta
heartbeatu → `interrupted`, `queue_ttl` → `expired`, zpráva k cizímu lease se odmítne.

### Fáze 7 — Agent oneshot, skills, subagenti, setup
Entity `agent` a `skill`, `AgentRuntime` + `claude_code`, workspace (`.claude/`, `.mcp.json`),
`setup`, run token a MCP do agenta, `agent()` v Rune, HTTP API agentů (`/api/v1/agents/{agent}`),
práva `agent.<slug>.call|read`, agent jen se systémovými instancemi, skills jako MCP
prompty, Claude účet, `total_cost_usd` a limity.
**Hotovo:** fake `claude` (nahraný stream-json): úspěch, schema violation, `setup_failed`,
timeout, pád, překročení limitu; workspace nenačte `~/.claude` hostitele.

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
  `state_compare`) se neřeší. *B6 je od F4 zavřený `PR_SET_DUMPABLE=0`.*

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
8. **Rozsah.** Fáze 0–10 jsou dohromady víc práce než celý dosavadní api2mcp. První nová
   hodnota (webhooky) přichází ve Fázi 3, po Rune a právech.

---

## Otevřené otázky

Otázky k Fázi 3 jsou uzavřené ([`approvals.md`](approvals.md#rozhodnutí-3)): 1 → O3, 2 →
retence `SY_TRIGGER_RETENTION_DAYS` + `max_pending` / `max_concurrent` per hook, 3 → O2,
4 → O4, 5 → `type_header`, jinak `type_pointer`.
