# switchyard — hotové fáze

Fáze 0–4 [`roadmap.md`](roadmap.md) se zadáním a kritérii *Hotovo*, jak byly splněné. Otevřené
fáze, rozhodnutí a rizika zůstávají v roadmapě.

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
Entita `plugin` (YAML, verze) a instalace do space: z manifestu vzniknou drafty (služby,
instance bez secrets, skripty, endpointy) s `source_plugin_id` a hooky (vypnuté, bez cíle a
secretu), instalující vyplní autorizace a secrets, aktualizace = nové čekající verze,
odinstalace podle `source_plugin_id`. Zdroj `plugins/` v repu, zabalený do binárky. Pluginy
GitHub, GitLab, Slack a Telegram. Cílený návrh formátu: [`plugins.md`](plugins.md).
**Hotovo:** instalace, aktualizace a odinstalace pluginu end-to-end (`tests/plugins_*.rs`:
podepsané doručení → handler → podřízený run normalizace), kolize slugů (`409`, nic nezapsáno,
i v náhledu), secrets nikdy v packu ani v textu DB nebo odpovědi API, vše vzniká jako draft.
**Rozhodnutí 5:** [`approvals.md`](approvals.md#rozhodnutí-5) a [`roadmap.md`](roadmap.md#2-fáze)
(O1 jen space, `admin`; O2 `verify.challenge` po ověření podpisu; O3 token jako předpona cesty,
mimo runy, log a chyby; O4 aktualizace přepíše ruční úpravy).

### Fáze 6 — Runnery
Entita `runner`, registrace (space jen `admin`, osobní kdokoli), WS protokol vázaný na lease,
binárka `switchyard-runner daemon`, dispatch podle labelů, fronta s `queue_ttl`, obnova
tokenů jen přes WS, backend `runner` pro commandy, osobní commandy. Protokol a provoz:
[`runners.md`](runners.md).
**Hotovo:** integrační testy se skutečným daemonem v procesu (`tests/runners_e2e.rs`) a ručním
protokolovým klientem (`tests/runners_protocol.rs`): command proběhne na runneru (lease,
maskovaný živý výstup v `run_events`, runner na runu), ztráta heartbeatu i mrtvý daemon →
`interrupted` (proces neběží), `queue_ttl` → `expired` (špatné labely, jiný scope, cizí osobní
runner), zpráva k cizímu lease → `unknown_lease`, druhé spojení → `already_connected`, cizí
nebo revokovaný token → `401`. F4 testy commandů běží na runneru v procesu.
**Rozhodnutí 6:** [`approvals.md`](approvals.md#rozhodnutí-6) (O1 commandy jen na runnerech
jako skript s parametry v proměnných prostředí, O2 restart → `interrupted` + `cancel`, O3
klouzavá platnost tokenu, O4 bez `RUN_AS`, O5 osobní runnery zapnuté, O6 draft na space
runneru jen approver/admin autor). Echo `$ <řádek>` jde na stdout (výsledek commandu je celý
stdout log včetně echa); workdir je jen prázdný `{workdir}/{run_id}`, `setup` až ve F7.

### Fáze 7 — Agent oneshot, skills, subagenti, setup
Entity `agent` a `skill`, `AgentRuntime` + `ClaudeCode`, workspace (`.claude/`, `.mcp.json`),
`setup` pro commandy i agenty, run token a MCP do agenta, `agent()` / `agent_status()` v Rune,
`POST /api/v1/agents/{agent}`, práva `agent.<slug>.call|read`, agent jen se systémovými
instancemi, skills jako MCP prompty, `total_cost_usd` a limity, `$SY_RESULT` + `output_schema`
a stav pro commandy (`state: {read, write}`), protokol runneru v2.
**Hotovo:** fake `claude` (`tests/fixtures/fake_claude`): úspěch (výsledek = `structured_output`,
`runs.cost_usd`, podřízený run MCP přes run token), `output_schema_violation`, `setup_failed`
(CLI se nespustí, žádná cena), timeout, pád (`agent_failed`), `budget_exceeded`,
`runner_not_logged_in`; žádný `LEAK` hostitelova `~/.claude`. Checkout přes dumb-HTTP git
s tokenem jen v env gitu, I5 při schválení; `$SY_RESULT`/`$SY_STATE` (CAS, `state_conflict`);
run token jen `dispatched|running` a jen `/mcp/{endpointy agenta}`; `404` bez `agent.call`,
run jen s `agent.read`; `agent_busy` a `daily_budget_exceeded` před zápisem; delegovaná
instance přes endpoint → schválení `422`; draft agenta jen approver/admin autor.
**Rozhodnutí 7:** [`roadmap.md`](roadmap.md#rozhodnutí-7).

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

**Hotovo** (splněno, Fáze H):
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
Agent `mode: session` (interaktivní Claude Code, `--input-format stream-json`), entita
**session** přes řetěz runů (`agent_sessions`, `agent_messages`, m0010), protokol runneru v3
(`input`, `turn`, streamy `chat` a `input`), trvalý workspace session na runneru se sweepem,
`agent_send()` a session v `agent_status()`, právo `agent.<slug>.write`, HTTP API session
(`/api/v1/agents/{agent}/sessions/{id}[/messages|/events|/stop]`) a jeho cookie zrcadlo, idle
timeout, Stop, pokračování zprávou (nový run, nový resolve, `--resume`, pin na runner),
společný model chatu (`agent::chat::ChatItem`) a plochý chat v UI se sbalenými subagenty.
**Hotovo:** fake `claude` (`tests/fixtures/fake_claude`, režim session čte stdin): multi-turn
(`waiting_input`, zpráva od držitele `write`, idle → run `succeeded`, `ended_by: idle`,
transkript `chat` + `input` ve správném pořadí, cena rozdělená po autorech zpráv); idle timeout
ukončí run bez zásahu serveru a nastaví `resumable_until`; Stop uprostřed turnu → `cancelled`,
skupina procesů mrtvá, pokračování je nový run s novým run tokenem, `--resume` a týmž
workspace; pád uprostřed turnu → `failed agent_failed`, částečný chat uložený, pokračování
funguje; restart serveru → `interrupted` a pokračování funguje; změněná definice → `409`,
ztracený workspace → `session_gone`, pokračování jen na runneru s workspace; `404` bez práv,
`read` bez `write` (a `write` čte jen svou session), `413`, `429 session_busy`, SSE; `agent_send` jen ze skriptu, který
session spustil (`not_found` jinak, `draft_call_denied` z draftu); runner v2 →
`protocol_unsupported`; Vue testy sbalování podle `parent_tool_use_id` (`web/src/lib/chat.test.ts`).

#### Rozhodnutí 8
- **Pojmenování (Q1):** interaktivní běh agenta je **session** všude — API
  (`/api/v1/agents/{agent}/sessions/{id}/…`), UI i Rune (`agent_send`). Slovo „instance“ zůstává
  službě + autorizaci; `agents.md` se opraví.
- **Výsledek session (Q2):** pevné systémové schéma `{last_text, turns, ended_by, cost_usd}`.
  Session agent `output_schema` nevyplňuje (`null` nebo `{}`); neprázdné schéma `check` odmítne.
  `--json-schema` se session procesu nepředává.
- **Zpráva do ukončené session (Q3):** session automaticky pokračuje — nový run, nový resolve,
  kontrola digestu (`409 session_definition_changed`) a startovní limity za autora zprávy.
  Žádné zvláštní `continue` API ani `agent_continue`.
- **Zpráva během práce (Q4):** jde do fronty (nejvýš 10 nedoručených, jinak `429
  session_busy`). Server doručuje zprávy po jedné, vždy až po konci turnu; cenu turnu nese
  zpráva, která ho otevřela.
- **Rozpočet (Q5):** `max_budget_usd` platí na každý run zvlášť, celkovou útratu hlídají denní
  limity agenta a uživatele.
- **`write` zahrnuje čtení session (po review):** držitel `agent.<slug>.write` čte session, do
  které smí psát — stav, zprávy a přepis jejích vlastních runů (`runs.session_id`; cookie i
  `/api/v1`, výstup runu), takže mu stránka session v SPA funguje. Seznam session agenta ani jeho
  ostatní runy (ani podřízené runy volání nástrojů) mu `write` neotevře; ty dál chtějí `read`
  (`authz::can_read_agent_session`, `RunRef::session`, `RunVisibility::For::agent_writes`).
- **Draft session (po review):** do živé session draftu (test run čekající verze) smí psát jen
  ten, kdo ji spustil (`started_by`); komukoli jinému, i `admin`, odpoví stejné `404` jako
  neexistující session.
- **Surový výstup v UI (po review):** detail runu agenta ukazuje chat a pod ním sbalenou sekci
  „Surový výstup“ se streamy `agent` a `stderr` (ladění).
- **Odchylky od návrhu:** `waiting_input` není hodnota `runs.status`, ale fáze session
  (`agent_sessions.phase`; navenek `status: "waiting_input"`). Id session = id jejího prvního
  runu. Zprávy jdou do procesu přes `Job.input` (rámec `input` protokolu v3), konce turnů zpět
  přes `turn`. Pokračování nemá `parent_run_id` (run ho spojuje přes `runs.session_id`).
- **Další odchylky (implementace):** první run pojmenuje session CLI `--session-id <id
  session>`, takže jde pokračovat i po Stopu před prvním turnem (pak `--resume` posledního id,
  které CLI ohlásilo). `idle_timeout_ms` je 1 s až `max_duration_ms` (ne 10 s: kratší idle drží
  testy rychlé, limit `max_duration` zůstává). Session nemá entity v `src/entity/` (raw SQL jako
  `run_agent`), SPA nemá zvláštní Pinia store (pohled volá API přímo) a řádek subagenta neukazuje
  délku (chat nenese časy). Zpráva, kterou runner dostal právě ve chvíli, kdy idle zavřel stdin,
  se při uzavření session vrátí do fronty a doručí se s další zprávou.

### Fáze 9 — k8s Job runner
Server zakládá Job (image z definice, init container s runnerem, jednorázový token
spotřebovaný prvním `hello`), ServiceAccount a RBAC, úklid Jobů.
**Hotovo:** test proti `kind` clusteru v CI (nebo dokumentovaný ruční test, uvést v PR).
**Hotová** ([Rozhodnutí 9](#rozhodnutí-9)): logika poolu proti `FakeK8s` v `make verify`
(`tests/it/k8s_*`), ruční `make test-kind` (`tests/kind/run.sh`, testy `k8s_kind`).

#### Rozhodnutí 9

- **Image (Q1):** `runner.image` je plná reference image přímo v definici commandu i agenta
  (v hashi verze, `skip_serializing_if` — hash definic bez image se nemění). **Žádný allowlist**:
  kontrolou je schválení verze (čtyři oči). Server kontroluje jen formát reference (save,
  approve, start). Pin `@sha256:` se doporučuje jen v dokumentaci.
- **Image ⇔ k8s (Q7):** definice s `image` běží jen na k8s poolu, bez `image` jen na daemonech
  (`placement::eligible`). Žádný výchozí image. S `image` musí být `runner.labels` prázdné
  (pool labely nemá). Daemon lease s `image` odmítne (`spawn_failed`), obrana do hloubky.
- **Scope (Q3):** k8s jen ve space; osobní command nebo agent s `image` → `422`.
- **Session (Q2 b):** session agent na k8s smí, ale bez pokračování: workspace zanikne s podem,
  takže `resumable_until = NULL` a další zpráva → `409 session_not_resumable`.
- **Připojení podu (Q4):** výchozí `SY_BASE_URL` (https). Opt-in in-cluster
  `http://<svc>.<ns>.svc[.cluster.local]` přes `SY_K8S_SERVER_URL`, jen v režimu
  `switchyard-runner job`; daemon pustí `http` dál jen na loopback.
- **Jeden globální pool z env (Q5 b):** k8s se zapne `SY_K8S_NAMESPACE`; kapacita a zdroje podu
  jsou `SY_K8S_CAPACITY`, `SY_K8S_CPU`, `SY_K8S_MEMORY`, `SY_K8S_EPHEMERAL_STORAGE`. Admin pooly
  neregistruje a UI pro ně není. Vazba na `runs.runner_id`: server při startu založí (a udržuje)
  **jeden systémový řádek `runners` s `kind = k8s`** (space, bez tokenu, bez labelů, jméno `k8s`
  rezervované pro daemony). Hub ho vede jako trvale „připojený“ runner s kapacitou
  `SY_K8S_CAPACITY`; místo WebSocketu jeho rámce dostane launcher (`k8s::pool`), který pro každý
  lease založí Job. Konkrétní Job je v `runs.exec.runner.job`. Řádek nejde přejmenovat ani
  přelabelovat (`422`); revoke ho zastaví (runy `interrupted`, Joby smazané) do jeho smazání,
  `DELETE` ho zastaví a příští start ho založí znovu.
- **Job token:** `sy_job_…`, 32 B, jen v paměti serveru (sha256), jen pro jeden lease, platí do
  `SY_K8S_START_TIMEOUT_SECS` a spotřebuje ho první `hello`. Job session přijímá rámce jen k tomu
  leasu (`unknown_lease`), `token_refresh` je `bad_frame`. Do podu jde přes Secret
  s `ownerReference` na Job.
- **Úklid:** Job se maže po každém konci runu (úspěch, Stop, chyba startu, smrt podu, revoke);
  `reconcile` při startu a každých 60 s smaže Joby vlastního poolu, jejichž lease hub nedrží.
  Backstopy: `activeDeadlineSeconds`, `ttlSecondsAfterFinished`, `backoffLimit: 0`.
- **kind test (Q6 c):** jen ručně (`make test-kind`, testy `#[ignore]`), žádný CI job; výsledek
  ručního běhu se uvede v PR.
- **Bez závislosti na `kube`:** pět volání k8s API přes `reqwest` za traitem `k8s::api::K8sApi`
  (`RestK8s`, v testech `FakeK8s`).
- **Odchylky od cíleného návrhu (implementace):** pool není nový `JobExecutor`, ale runner hubu
  (`k8s::pool`), takže `RunnerExecutor`, fronta, `route`, `send_input` i `release` zůstaly beze
  změny. Validační chyby definic (personal, labely vedle image, formát) jsou `400` jako všechny
  kontroly definic, ne `422`. Image bez allowlistu, takže `/api/me` nese jen `k8s: bool`.
  Reconcile maže Joby, jejichž lease hub nedrží, bez minimálního stáří (lease vzniká v hubu dřív
  než Job). Fatální čekání podu se pozná hned (`ErrImagePull` bez čekání na druhý pokus).

### Fáze 10 — Náhrada `agent`
Plugin GitHub/GitLab: hook → balíček → session agent se setup checkoutem → komentář přes
api_call. Provoz vedle `agent`, přepnutí webhooků a vypnutí `agent`.
**Hotová** ([Rozhodnutí 10](#rozhodnutí-10)): pluginy `github`/`gitlab` 1.1.0, vzorové packy
[`examples/forge/`](../examples/forge/), e2e hook → handler → session → checkout → poznámka přes
api_call nad falešným GitLabem (`tests/it/forge_e2e.rs`), runbook v
[`operations.md`](operations.md) §8. Ruční přepnutí na reálném GitHubu a GitLabu se
**odkládá do nasazení**: služba zatím nasazená není, ověří se při prvním nasazení podle runbooku.

#### Rozhodnutí 10

- **Push (Q1): ne.** Switchyard nestaví žádný push mechanismus (žádný protokol v4, příznak
  `push` na checkoutu, helper ani api_calls na otevření PR/MR kvůli pushi). Co agent s kódem
  udělá, je věc LLM, ne deterministické vrstvy. Protokol runneru zůstává v3.
- **Vlastnictví (Q2):** agenti a skills jsou obecné samostatné definice (runner, model, prompt,
  skills), **ne součást pluginu**. Plugin dodá jen stavební kameny: api_calls, normalizaci
  událostí se `output_schema` a instanci `github-git` pro checkout. Agent, skill a handler jsou
  vzorový pack v `examples/forge/`, který admin naimportuje, upraví a schválí. Manifest pluginu
  s `agents` nebo `skills` je odmítnutý (dřív se tiše zahodily).
- **Spouštění (Q3):** agenta spouští namapovaný hook, ne uživatel. Žádné filtrování autorů
  (`author_association`, členství, forky, seznamy). Co agenta spustí, rozhoduje handler skript
  (které události mapuje). Smí ignorovat události vlastního bota (konstanta, ochrana proti
  smyčce).
- **Co z `agent` odpadne (Q4):** tool approvals v chatu, per-task Postgres, NVM, statistiky
  a GitHub App / label-mode se nestaví ani nepopisují jako náhrada.
- **Výstupní schéma skriptů:** `output_schema` skriptu je volitelné (validuje se na konci runu,
  MCP `outputSchema` a `structuredContent`); skripty pluginů ho mít musí. Fáze 11 ho udělala
  povinným pro všechny skripty (m0013).
- **Checkout libovolného repa:** URL kroku `checkout` smí mít placeholdery `{param}` jen
  v cestě (origin zůstává statický, I5), každý parametr musí mít `pattern` a hodnota projde
  pravidly refu.
- **Setup instance agenta** nemusí být v packu: ověří ji plán (jako endpointy agenta).
- **Odchylky od cíleného návrhu (implementace):** falešný GitLab servíruje git přes dumb HTTP
  (jako testy F7), ne smart HTTP přes `git http-backend`; pro checkout a token to stačí. OpenAPI
  `/api/v1` výstupní schéma skriptů nenese (stejně jako u commandů a agentů dnes). Normalizátory
  nevracejí `author_association`, příznak forku ani stav review (Q3: bez filtrování autorů);
  místo toho `newly_assigned` / `newly_labeled` (co přidala právě tato událost). Handler text
  delší než 16 KiB nezkracuje (Rune nemá bezpečný řez podle znaků), ale pošle agentovi odkaz na
  výpis komentářů. Skripty `slack` a `telegram` dostaly `output_schema` (1.0.1), protože ho
  manifest nově vyžaduje u každého skriptu pluginu.

