# switchyard — hotové fáze

Hotové fáze [`roadmap.md`](roadmap.md) se zadáním a kritérii *Hotovo*, jak byly splněné (Fáze 0–2
v [`roadmap_done_0-2.md`](roadmap_done_0-2.md)). Otevřené fáze, rozhodnutí a rizika zůstávají
v roadmapě.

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
  se při uzavření session vrátí do fronty.
- **Auto-continue (0.2.1):** taková zpráva už nečeká na další zprávu. Když run session skončí
  idle timeoutem (`ended_by: idle`), session smí pokračovat a ve frontě je nedoručená zpráva,
  server session sám pokračuje novým runem (stejná cesta jako zpráva do ukončené session:
  nový resolve, kontrola digestu, startovní limity autora, `--resume`) za autora nejstarší
  zprávy (`runtime::agent_session_resume`, volá se po `settle` v `drive` i ve sweepu runs
  supervisoru). Autor se kontroluje, jako by zprávu poslal teď: uživatel přes account gate
  (`load_principal`) a `authz::can_write_agent_session`; skript (`agent_send`) musí pořád
  být tím, kdo session spustil, mít agenta ve schváleném manifestu a jeho spouštěč musí smět
  jednat (uživatel přes gate, hook či schedule existuje a je zapnutý, CLI vždy; space token
  ne). Claim je týž zámek řádku jako u `post` (`AgentSessionStore::claim_queued`): souběžná
  zpráva a auto-continue spustí jeden run, ten doručí všechny čekající zprávy postupně. Když
  autor psát nesmí, kontrola odmítne (definice, limity) nebo session skončila jinak (Stop,
  timeout, budget, revoke), zpráva zůstane ve frontě viditelná a doručí se s další zprávou
  jako dřív. Odpověď na takovou zprávu zůstává `202 continued: false` s `run_id` živého runu;
  který run ji zodpověděl, ukazuje `messages[].run_id`.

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
[`operations.md`](operations.md) §8. Ruční přepnutí z `agent` **odpadlo** (Fáze 12): `agent` už
neběží, hooky se při nasazení zakládají nově.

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

### Fáze 11 — Review (security, KISS, DRY)
Celkové review celého kódu se zaměřením na bezpečnost, jednoduchost (KISS) a duplicity (DRY).
Nálezy se opravují, dokud review není čisté. Běží **lokálně**, nástroje `/security-review`,
`/simplify` a `/code-review`.
**Hotovo:** poslední kolo všech tří nástrojů bez nálezu, který by stál za opravu; odmítnuté
nálezy zapsané s důvodem v PR.
**Hotová:** opravy po kolech review v jedné větvi (`feat/phase-11-review`), odmítnuté nálezy
s důvodem v PR. Jediná změna kontraktu: `output_schema` skriptu je povinné (m0013, `{}` přijme
cokoli; skript bez něj neprojde parserem). Zapamatovaný OAuth souhlas platí jen pro svůj
`resource` (m0014). Dál hlavně bezpečnost (JWKS jen přes TLS, maskování tajemství přidaných
executorem, `<input>` blok neuzavřitelný vstupem, meze regexů), robustnost session agentů
(fronta, settle, pokračování a jeho vrácení), runnerů a k8s poolu, SPA (stránkované čtení
výstupu, `singleFlight` s dočtením) a odstranění duplicit.

### Fáze 12 — MCP control plane: commandy, agenti, skills + proměnné scope
Authoring agent (Claude Code s tokenem `control_plane: true`) přes holé `POST /mcp` definuje, čte,
náhleduje a testuje commandy, agenty a skills se stejnými právy jako `/api`. Žádné nové HTTP
routy kromě `/api/vars`; control plane zůstává tenký adaptér nad `server::api::*`. `env_from`
nahradily zapečetěné **proměnné scope**.
**Hotovo:**
- `command.*` (list/get/create/update/delete/preview/test), `skill.*` (list/get/create/update/
  delete), `agent.*` (list/get/create/update/delete/preview/test) a `var.list`; endpoint items
  `command`/`skill` a manifesty skriptu `commands`/`agents` v descriptorech; INSTRUCTIONS
  (druhy definic, „Running code“, tajemství a prompty).
- Handlery `/api` jsou jednořádky nad sdílenými funkcemi (`list_visible`, `get_visible`,
  `create_as`, `update_as`, `delete_as`, `preview_as`, `test_as`), takže práva jsou totožná.
- Test čeká `wait_s` (výchozí 60, nejvýš 100 s pod 120 s timeoutem routeru), pak
  `{run_id, pending: true}`; run běží dál a čte se přes `run.get`.
- Proměnné scope: tabulka `scope_vars` (m0016, `value` v `SEALED_COLUMNS`), `/api/vars` (jen
  session), stránka Variables v UI; `vars` v commandu (m0017 `commands.vars`), agentu a setup
  `run` kroku; `missing_var` před během; maskování runnerem i serverem. m0017 smazal
  `command_env_from` a `env_from` z uložených setup kroků i verzí; `versions.hash` a piny
  nepřepočítává, takže DB s takovou verzí potřebuje `make db-reset` nebo jednorázové
  schválení falešné přepinované verze ([`operations.md`](operations.md) §1).
- Testy: `tests/it/mcp_control_plane_commands.rs`, `mcp_control_plane_agents.rs`,
  `vars_api.rs`, migrace m0017, `route_table`/`route_authz` s `/api/vars`; run token na holém
  `/mcp` odmítnut, žádná odpověď toolu nenese `sy_run_`.
**Hotová** ([Rozhodnutí 12](#rozhodnutí-12)).

#### Rozhodnutí 12

- **Q1 `env_from` → zrušen všude** (command, `setup.run`, API, UI, pack, docs, testy). Náhradou
  jsou proměnné scope jako CI/CD variables (GitLab variables, GitHub secrets): osobní (vlastník)
  a space (`admin`) `NAME = hodnota`, hodnota vždy tajná (zapečetěná, jen pro zápis, po uložení
  jde jen přepsat nebo smazat), **neverzované**, jména `[A-Z_][A-Z0-9_]*` mimo rezervovaná,
  unikátní per scope, s `updated_at`/`updated_by`. Definice je jmenuje ve `vars` (jen jména,
  v hashi a diffu), jméno nesmí kolidovat s `env` ani parametrem. Space definice čte jen space
  proměnné, osobní jen vlastníkovy. Hodnota opouští server jen v `lease` framu. `env` zůstává,
  `setup.checkout.auth` také. Bez environment scopes, protected/file proměnných a dědění.
- **MCP a proměnné:** jen `var.list` (jména a scope); zápis hodnot přes MCP ne.
- **Q2 draft test runy z MCP: jako `/api`** (O6: autor draftu s rolí approver/admin), sdílené
  `test_as`.
- **Q3/Q4 agenti z MCP:** `agent.test` pro oneshot ano (rozpočtové limity platí); pro session
  agenta session spustí a vrátí `{session_id, run_id}` bez čekání, pokračuje se v UI. Žádné
  `agent.session.*` tooly. Oneshot test, který do `wait_s` neskončí, vrátí `{run_id, pending:
  true}`; ten test run (`channel = test`, ne session) proto čte i jeho iniciátor bez
  `agent.<slug>.read` (`authz::can_read_run`, `store::run::visibility_cond`) — jinak by výsledek
  viděl jen při včasném konci. Podřízené runy agenta dál jen `read`/admin/vlastník.
- **Control-plane token bez grantů:** token je buď `control_plane: true` (plná práva vlastníka,
  takže `run.get` přečte i run svého `*.test`), nebo omezený na endpointy — vydání obojího
  odmítne API (`422`), store i CLI; starší řádek s obojím se na control plane nedostane
  (`ServiceTokenRecord::reaches_control_plane`), migrace netřeba.
- **Q5 rozsah:** jen commandy, agenti, skills a `var.list`. Hooky, plány a import packu ne.
- **Q6 `permission_mode: bypassPermissions` z MCP: povolen** (jako v `/api`), žádný guard
  v adaptéru.
- **Implementace:** `RunStep.vars` a `AgentSpec.vars` jsou `skip_serializing_if` prázdné, takže
  hashe definic bez proměnných se nemění. Pokračování session načte proměnné agenta znovu (bez
  setupu). Neschválená setup instance commandu teď dělá draft commandu „neschváleným“ (dřív to
  dělala `env_from` instance), stejně jako u agenta. Export packu commandu nese i jeho setup
  instance (validace packu je vyžaduje).

