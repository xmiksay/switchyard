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
| `script` | Rune zdroj, manifest (použité instance API, endpointy, commandy, agenti), budgety. |
| `command` | argv šablona (žádný shell; `argv[0]` literální absolutní normalizovaná cesta, prvek je literál nebo text s `{param}`, hodnota se nikdy nerozdělí, `string_array` jen jako celý prvek, prvek s nepovinným parametrem bez hodnoty vypadne), typované parametry s `pattern` (full match) a `allow_dash` (bez něj hodnota nesmí začínat `-`), statické `env` (není secret, je v diffu), `env_from` (raw credential instance s autorizací `token`/`app`), povinné `max_duration` a `queue_ttl`, `max_output_bytes`; později `runner` selektor a `image` (k8s). Pole `access` není: **každý command je zápis** (F4, Rozhodnutí 4/O3). |
| `agent` | `repositories[]`, `mcp_servers[]` (externí MCP), `runtime` (v1: `claude_code`), `mode` (`oneshot` / `session`), `account` (autorizace s Claude účtem, povinné), `model`, `effort`, `system_prompt`, `prompt_template`, `skills[]`, `subagents[]` (členové balíčku agenta), `allowed_tools`, `disallowed_tools`, `permission_mode`, `setup[]`, `output_schema` (oneshot), `max_budget_usd`, `idle_timeout`, `max_duration`, `queue_ttl`, `runner` selektor, `image` (k8s). |
| `external_app` a jeho instance, `repository`, `mcp_server`, instance API/MCP/repozitářů, `access_token` | Viz [`identity.md`](identity.md). |
| `endpoint` | Explicitní seznam (celé instance API, skripty, commandy, vnořené endpointy), aliasy, rozpočty, strop read/write, který omezuje i api_calls celých instancí; zveřejní se přes MCP i HTTP API (sekce 9). |
| `skill` | `description`, tělo `SKILL.md`, volitelné textové soubory. |
| `hook` | URL, `verify` (preset ověření) a secret (write-only), cílový schválený skript, `max_attempts`, limity payloadu a fronty. Žádný filtr ani vlastní logika. Není verzovaný. |
| `schedule` | Plánovaná úloha (cron): výraz, časová zóna, cílový schválený skript, argumenty. Overlap = skip. Není verzovaný. Sekce 6. |
| `runner` | Registrovaný runner: `kind` (`daemon` / `k8s`), labely, scope (space / osobní), token (sha256), poslední heartbeat. |

---

## 2. Scope a jména

- **Stávající plochy api2mcp zůstávají:** MCP control plane (bare `/mcp`, `control_plane`
  tokeny), pack import/export a `make seed`, testovací běhy
  `POST /api/{api_calls,scripts}/{slug}/test`. Vše, co mění space věci, vytvoří jen
  **čekající verzi** (draft). **Schvaluje se výhradně v UI** (session `approver`a), nikdy přes
  MCP, token ani CLI. Testovací běh je draft běh se všemi jeho pravidly.
- **Rezervované slugy endpointů:** `agents`, `runs`, `openapi`. Správní `/api/*` (SPA) přijímá
  jen session cookie. Veřejné `/api/v1/*` a `/mcp/*` přijímají **jen bearer tokeny**,
  session cookie ne (žádné CSRF).
- Tagy jsou jen štítky pro hledání a filtrování v UI. Na práva ani obsah endpointů vliv
  nemají.
- Každá definice i run má `scope_kind ∈ {space, user}` a `owner_id` (NULL pro space).
- **Slug je unikátní per druh v celém systému** (`api`, `script`, `agent`, `command`,
  `endpoint`, …), napříč space i všemi osobními prostory. **Stínění neexistuje**, každé jméno
  určuje právě jednu věc.
- **Space** nikdy nevolá osobní definice ani instance. **Osobní** prostor smí space věci
  používat (endpointy, na které má `call`, a space definice pro osobní instance).
- Credential se nevybírá podle kontextu. Určuje ho instance API, na kterou se odkazuje
  ([`identity.md`](identity.md) §3). Žádný fallback osobní → space.
- Run zaznamenává verze a scope každé použité definice (viz [`approvals.md`](approvals.md#verze)).

---

## 3. Oprávnění

- Zdroj: OIDC claim (`SY_OIDC_PERMS_CLAIM`, default `perms`) = pole stringů. Entra ID / xmiksay
  oauth: app roles. Keycloak: client roles. Při každém loginu a každém obnovení
  refresh tokenu grantu (session, MCP, trigger grant, [`identity.md`](identity.md) §2) se ukládá jako snapshot
  `users.permissions`, který používají MCP OAuth tokeny, systémové tokeny a osobní triggery.
- Hodnoty claimu (podrobně [`identity.md`](identity.md) §7):

  | Claim | Smí |
  |---|---|
  | `member` | přihlásit se, číst space definice, mít osobní prostor a runner |
  | `endpoint.<slug>.call` | volat všechny tools endpointu |
  | `endpoint.<slug>.review` | číst runy tools endpointu (ladění) |
  | `agent.<slug>.call` | spustit agenta |
  | `agent.<slug>.read` | číst instance a runy agenta |
  | `agent.<slug>.write` | komunikovat s běžící instancí agenta |
  | `editor` | navrhovat a měnit drafty ve space |
  | `approver` | schválit a volat cokoli ve space (runy čte jen s výslovným `review`) |
  | `admin` | vše, včetně autorizací a secrets, hooků, cronů, runnerů a pluginů |

  Jednotkou přístupu je endpoint (sekce 9). Exact match, bez wildcardů. `admin` a `approver`
  volají všechno i bez endpoint práv. Bez `member` se uživatel nepřihlásí. Space nikdy
  nevolá osobní objekty, osobní smí volat space tools z endpointů, na které má `call`.
  Delegovaná instance jede vždy na tokenu toho, kdo běh spustil, za jiného nevolá nikdo
  ([`identity.md`](identity.md) §1).
- Na vše ve svém osobním prostoru má uživatel plné právo bez schvalování. **Claimy platí jen
  pro space objekty.** Osobní objekt (endpoint, agent, skript) volá výhradně jeho vlastník,
  i kdyby v IdP existovala role se stejným slugem.
- Jediný kontrolní bod `authz::check(caller, endpoint, tool, verb)` s `verb ∈ {call, review}`
  vždy pro **konkrétní endpoint**, po uplatnění jeho stropu a aliasů. Žádná cesta „tool je
  v některém endpointu“. Ve schváleném space skriptu platí manifest (definer rights), ne
  volající. Ostatní akce kontrolují roli.
  `resolve` vyřadí neschválené a nepovolené věci před sestavením planu, takže `tools/list`
  je nikdy neukáže.
- **Runy** čte jejich iniciátor, `endpoint.<slug>.review` / `agent.<slug>.read` a `admin`.
  `approver` jen s výslovným `review`.
  Do běžící instance agenta píše jen držitel `agent.<slug>.write` (sekce 9, Agenti).
- Snapshot má TTL (`SY_PERMS_TTL`, default 7 dní bez loginu i bez obnovy grantu → prázdná práva) a jde zneplatnit
  přes `switchyard user disable`.

| Volající | Práva |
|---|---|
| `Session` (OIDC cookie) | snapshot |
| `Oauth` (MCP klient) | snapshot vlastníka tokenu |
| `IdpToken` (access token login IdP přímo) | claim tokenu; jen klienti z `SY_OIDC_ALLOWED_CLIENTS` |
| `AccessToken` (systémový token, [`identity.md`](identity.md)) | uživatelský: snapshot vydavatele ∩ endpointy; space: výslovný seznam endpointů |
| `Hook(space)`, `Schedule(space)` | `SpaceTrigger`: žádná vlastní práva, spustí jen schválený cílový skript, který běží na svém schválení; runy čte `admin` a `hook|schedule.<slug>.review` |
| `Hook(user U)`, `Schedule(user U)` | jako U přes bránu při každém spuštění (space skript jen s `script.<slug>.call`); delegace jen z trigger grantu U |
| `RunToken` (`sy_run_…`, MCP z běžícího agenta) | manifest agenta ∩ endpoint; jen systémové (aplikační) instance, žádná práva uživatele |
| `Cli` | vše kromě schvalování |

---

## 4. Runy

Jedna tabulka `runs` pro všechny druhy. `parent_run_id` tvoří strom hook → skript →
command/agent → pokračování session. UI ho ukazuje jako odsazený seznam.

Stavy: `queued → dispatched → running ⇄ waiting_input → succeeded | failed | timed_out |
cancelled | interrupted | expired`.

Každý run vždy skončí v terminálním stavu:

- **Povinné limity.** `max_duration` a `queue_ttl` musí mít každý command a agent. Bez nich
  nejde definici uložit. Skript povinný limit nemá: chrání ho globální strop
  `SY_RUN_MAX_DURATION` (Rozhodnutí 4/O4).
- **Lease.** Runner drží lease na run a obnovuje ho heartbeatem. Když lease vyprší (runner
  zmizel), run přejde na `interrupted`. Když run ve frontě přeleze `queue_ttl`, přejde na
  `expired`.
- **Vynucení na runneru.** Runner zabíjí procesní skupinu (`setsid`, `SIGTERM`, po grace
  `SIGKILL`) při `max_duration` nebo `idle_timeout`, na Stop ze serveru a při vlastním
  ukončení.
- **Restart serveru** runy nepřeruší: runner se znovu připojí a pokračuje. Rune skripty běží
  na serveru, takže ty se při startu označí `interrupted`.

**Stav ve 2d:** run vzniká při startu (`running`) a končí terminálním stavem; `status` je
životní cyklus, `outcome` jemný výsledek (`ok | partial | error | denied | budget_exceeded |
timeout`; `ok` / `partial` → `succeeded`, `error` / `denied` / `budget_exceeded` → `failed`,
`timeout` → `timed_out`). `dispatched` a `waiting_input` přijdou s runnery a agenty. Každý run
běží v úloze registru serveru (přežije odpojení klienta); watchdog `max_duration` =
`min(wall_clock, SY_RUN_MAX_DURATION)` (výchozí 300 s), podřízený run navíc nepřežije deadline
rodiče.

**Stav ve F4:** run commandu vzniká `queued`; když dostane slot (`SY_MAX_COMMANDS`), přejde na
`running` s novým `deadline_at`, jinak po `queue_ttl` skončí `expired` bez `outcome`. Jeho okno
je `queue_ttl + min(max_duration, SY_COMMAND_MAX_DURATION) + grace`, ne `SY_RUN_MAX_DURATION`.
Exit 0 → `ok`, jiný exit nebo signál → `error` (výstup je hodnota i tak), přes `max_duration` →
`timed_out`/`timeout`. Co proces udělal (argv, exit, signál, `killed_by`, bajty, `truncated`,
fronta) je v `runs.exec`, nikdy ne secret. Stop (`POST /api/runs/{id}/cancel`,
`/api/v1/runs/{id}/cancel`) smí iniciátor a `admin`; supervisor serveru po 5 s ruší runy se
žádostí o cancel z jiného procesu a runy zablokovaných iniciátorů (`user disable`).

---

## 5. Rune

- Sandbox bez fs, sítě, procesů a env. Ven vede jen host API. Instrukční budget, wall clock
  hlídá watchdog, počet volání a bajty (I6) jako dnes.

| Host API | |
|---|---|
| `api(instance, metoda, args)`, `api_many`, `api_try` | volání metody (api_call) instance API, např. `api("cyberscore", "tasklist", args)` |
| `endpoint(name, tool, args)` | volání toolu přes endpoint, např. `endpoint("cyberscore", "tasklist", args)`: platí jeho právo, strop, aliasy, limity a audit |
| `command(slug, args)` | podřízený run commandu z manifestu `commands` (jen space skript; stojí 1 volání rozpočtu). `Ok(#{exit_code, signal, stdout, stderr, duration_ms, truncated: #{stdout, stderr}, run_id})` pro každý doběhnutý proces (i exit ≠ 0), jinak `Err(#{kind, message, run_id?})`: `not_declared`, `invalid_args` (+ `param`), `draft_call_denied`, `credential`, `write_not_marked`, `expired`, `timeout` (s výstupem dosud), `spawn_failed`, `budget_exceeded`. Viz [`scripting_commands.md`](scripting_commands.md) |
| `agent(name, #{prompt?, skill?, vars})` | spustí agenta (vlastního nebo space) a **nečeká**. Vrátí id instance (string, jde uložit a použít v jiném běhu). Právo `agent.<slug>.call` |
| `agent_status(id)` | neblokující dotaz: stav (`queued`/`running`/`waiting_input`/terminální), poslední odpověď, u oneshot výsledek validovaný proti `output_schema`. Právo `agent.<slug>.read` |
| `agent_send(id, text)` | pošle zprávu do běžící instance, nečeká. Právo `agent.<slug>.write` |
| `state_get` / `state_set` / `state_delete` / `state_compare` / `state_cas` | stavová DB (sekce 5, Stav) |
| `event()` | doručení webhooku: `#{type, delivery_id, received_at, headers, body}`; `headers` jen allowlist presetu (nikdy secret), `body` zparsovaný JSON nebo text. U cronu `#{type: "schedule", delivery_id, received_at, scheduled_for, headers: #{}, body: ()}`, mimo trigger `()`; vnořený tool ho dědí, `endpoint()` ne |
| `now()`, `execution_start()`, json/yaml/regex/text/date | stdlib |

- I7 se ruší, zůstává jen pořadí výsledků fan-outu (`run_calls.seq`).

### Stav

Key-value databáze, kam si skripty ukládají proměnné mezi běhy (zpracovaná id, id instancí
agentů pro polling, hesla k ověření…).

- **Oddělení:** space a každý uživatel mají vlastní úložiště. Klíč = základní klíč
  (namespace) + klíč. Space skript nesáhne do osobního úložiště a osobní skript do space
  úložiště. **V rámci prostoru je přístup volný**, každý schválený skript prostoru čte a
  píše cokoli v jeho úložišti.
- **Draft a stav:** každá verze má vlastní id verze (objekt má stálé id, viz
  [`approvals.md`](approvals.md#verze)). Draft běh space skriptu čte
  produkční stav, ale **zapisuje do vrstvy svého draftu** (klíčované id verze). Vrstva
  zaniká se schválením nebo zahozením verze. Neschválený kód tak nikdy nepřepíše stav, ze
  kterého čtou schválené běhy. **Rozhodnuto ve 2c (O1):** vrstva přežívá mezi test-runy téže
  čekající verze; mazání ve vrstvě je tombstone, limit klíčů platí pro vrstvu zvlášť a osobní
  test-run (osobní prostor verze nemá) píše do ostrého osobního stavu.
- **Režimy:**
  - `value`: JSON hodnota, čtení i zápis,
  - `hash`: uloží se jen hash (argon2id), jde jen zapsat a porovnat (`state_compare` → bool),
    nikdy přečíst. Pro hesla a PINy.
- **TTL** na záznamu (`expires_at`), expirované záznamy maže úklid na pozadí a čtení je
  ignoruje.
- **Souběh:** každý záznam má verzi. `state_cas(ns, key, expected_version, value)` zapíše jen
  při shodě verze, takže dva běhy stejného hooku si stav nepřepíšou.
- **Rune:**
  - `state_set(ns, key, value, #{ttl?, mode?})` → nová verze (číslo),
  - `state_get(ns, key)` → `#{value, version}`, chybějící nebo expirovaný klíč `()`, záznam
    v režimu `hash` chyba `hash_not_readable`,
  - `state_delete(ns, key)`,
  - `state_compare(ns, key, candidate)` → bool, chybějící nebo expirovaný klíč `false`,
  - `state_cas(ns, key, expected_version, value, #{ttl?, mode?})` → bool;
    `expected_version = 0` znamená „založ, jen pokud klíč neexistuje“.
- **Limity:** `SY_STATE_MAX_VALUE_BYTES` (výchozí 64 KiB), `SY_STATE_MAX_KEYS` na prostor
  (výchozí 10 000). Každá operace `state_*` se počítá do rozpočtu volání (I6),
  `state_compare` a zápis v režimu `hash` (argon2id) navíc do `SY_STATE_MAX_COMPARES` na run
  (výchozí 10).
- **UI:** space stav vidí `editor`, `approver` a `admin`. `approver` a `admin` ho mohou ručně
  upravovat a mazat (např. oprava stavu po chybě). Hodnoty `hash` nikdo nevidí, jen že
  existují, a ručně je jde jen přepsat novou hodnotou. Osobní stav vidí a spravuje jeho
  vlastník.
- Stav není verzovaný ani schvalovaný, je to data, ne definice.
- Host API je za vlastní tenkou vrstvou, aby šel Rune vyměnit.

---

## 6. Triggery: webhooky a cron

### Webhooky

**Hook je přímo zpracovaný skriptem.** Hook jen ověří podpis, deduplikuje a doručení předá
cílovému skriptu. Filtrování (typ události, repozitář, akce) i veškerou další logiku dělá
skript, který prostě skončí, když ho doručení nezajímá. `delivery_id`: hlavička určená
presetem (u obecného presetu konfigurovatelná), jinak sha256 těla.

`POST /hooks/{slug}` (space i osobní, slug je globálně unikátní). Postup: ověření →
dedupe (`hook_deliveries (hook_id, delivery_id)` UNIQUE; bez podepsaného timestampu i
`(hook_id, body_sha256)`, [`approvals.md`](approvals.md#rozhodnutí-3) O5) →
uložení → **202** → asynchronní skript. Jádro má jen dva obecné presety: `hmac` (header,
algoritmus, prefix, volitelný podepsaný timestamp s oknem) a `token` (jen hlavička, ne query, aby secret nekončil v logu ingressu).
Presety konkrétních služeb (GitHub, GitLab, Slack, Telegram…) budou dodávat pluginy
([`plugins.md`](plugins.md)), zatím se nastavují ručně nad `hmac` a `token`.
Zapnutý hook bez secretu nejde uložit. **Přehrát doručení:** uložené doručení (jen jeho
čtenář) nebo vložený payload jde spustit proti draftu cílového skriptu, jen autorem draftu
([`approvals.md`](approvals.md#rozhodnutí-3), O3). Secret je write-only. Retry jen při selhání
před prvním zápisem (api_call `write`, později command, agent; `state_*` ne) kdekoli ve stromu
runu, `max_attempts`, backoff 30 s → 30 min; jinak `failed` a ruční redelivery. Limity:
`max_payload_bytes` (`413`), `max_pending` (`503` + `Retry-After`), `max_concurrent`. Fronta
doručení je v Postgresu, restart nic neztratí.

### Plánované úlohy (cron)

`schedule` spouští skript podle cron výrazu (5 polí, `0 7 * * 1-5`, IANA časová zóna v
definici). Space schedule zakládá a mění `admin` a cílem je jen schválený space skript. Osobní
schedule má každý `member` nad svými skripty (space skript s `script.<slug>.call`).

- Space cron nemá delegaci, cíl s delegovanou instancí (i tranzitivně) ohlásí statická
  kontrola při uložení.
  Osobní cron jede na trigger grantu vlastníka, pokud ho povolil ([`identity.md`](identity.md)
  §4), jinak platí stejná kontrola.
- **Overlap:** běží-li předchozí run, nový se přeskočí (`skipped`), i u „spustit teď“.
- **Výpadek:** nedohání se; termín starší než 60 s je jednou `missed`, další až v budoucnu.
  (`overlap: queue` a `catch_up: last` jsou odložené.)
- Scheduler v serveru (1 replika), termíny v Postgresu (`next_run_at`); spuštění se zapíše
  jednou (`UNIQUE (schedule_id, scheduled_for)`) v transakci, která termín posune. Pád před
  startem runu označí spuštění `refused` (nejvýš jednou, vědomě).
- Argumenty jsou statické v definici a projdou schématem skriptu; čas spuštění je v `event()`.

---

## 7. Runnery

**První fáze (F4, hotová):** commandy běží přímo na serveru (`exec::LocalExecutor` za traitem
`exec::CommandExecutor`) a jen schválené space commandy, vždy zapnuté a bez allowlistu cest
(Rozhodnutí 4/O1). Server spawnuje svou vlastní binárku jako shim `switchyard __exec`: ten
nastaví rlimity (`CORE=0`, `NOFILE=1024`, `FSIZE`, `AS`, `CPU`), `no_new_privs` a `execve`
programu podle absolutní cesty (bez `unsafe` v crate). Proces běží ve vlastní procesní
skupině s prázdným env (jen `PATH`, `HOME`/`TMPDIR` = pracovní adresář, `LANG` + `env` a
`env_from` definice), `cwd` `{SY_COMMAND_WORKDIR}/{run_id}` (`0700`, smazaný po běhu i při
startu serveru), stdin `/dev/null`. Při `max_duration`, Stopu, watchdogu i shutdownu dostane
skupina `SIGTERM` a po grace `SIGKILL`. Výstup se drží omezený (zbytek se drénuje), maskuje
proti `env_from` a ořízne v původních pozicích, takže secret neprojde ani prefixem. Server je
`PR_SET_DUMPABLE=0`, takže jeho `/proc/<pid>/{environ,mem}` proces se stejným uid nepřečte.
Zbývá síť a uid serveru: **schválení commandu = spuštění kódu na serveru**, doporučené
`SY_APPROVAL_FOUR_EYES=true`. Nástroje pro commandy (`curl`, `dig`, vlastní skripty) dodá **odvozený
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

Workspace, setup, Claude Code runtime, účet, rozhraní zpráv a zobrazení session:
[`agents.md`](agents.md).

---

## 9. Endpointy (MCP a HTTP API)

Endpoint zveřejní vybrané věci pod jednou adresou přes **dvě rozhraní**:

| Rozhraní | Cesta | Pro |
|---|---|---|
| MCP | `POST /mcp/{endpoint}` (`tools/list`, `tools/call`, `prompts/*`) | AI klienty (Claude, agenti) |
| HTTP API | `POST /api/v1/{endpoint}/{tool}` s JSON argumenty | systémy bez MCP (interní aplikace, CI) |
| Popis | `GET /api/v1/{endpoint}/openapi.json` | generování klientů |

- Endpoint existuje ve space (s verzemi a schvalováním) i v osobním prostoru (bez
  schvalování). Osobní endpoint smí obsahovat vlastní věci a space endpointy, na které má
  vlastník `call`. Obsahuje **explicitní seznam** toolů
  (instance API, skripty, commandy), aliasy názvů, rozpočty a strop
  read/write. Seznam je součást hashe, takže je vždy přesně vidět, co je venku.
- Skills ze seznamu se přes MCP zveřejní jako `prompts`.
- **Endpoint obsahuje jen deterministické věci** (API, skripty, commandy). Agent není
  deterministický, a proto má vlastní práva a vlastní API (sekce Agenti níže).
- **Skládání endpointů:** endpoint může obsahovat jiný endpoint, celý jako kolekci (jeho tooly
  pod jeho stropem a aliasy, alias rodiče je smí přejmenovat). Volání toolu z vnořeného
  endpointu jde pod jeho limity a auditem: run rodiče předá volání podřízenému runu na
  vnořeném endpointu. **Právo (rozhodnutí 2d, O2):** vnoření ve schváleném space endpointu je
  definer rights, kdo smí volat A, volá i tooly B přes A bez vlastního `call` na B; strop B se
  s A neporovnává. Osobní endpoint nad space endpointem ověří `call` vlastníka při každém
  `tools/list` i volání. Cykly validace odmítne. Space endpoint nesmí obsahovat osobní endpoint.
- **Volání ze skriptu:** skript volá buď instanci API (`api("cyberscore", "tasklist", args)`),
  nebo endpoint (`endpoint("cyberscore", "tasklist", args)`) z manifestu `endpoints`. U
  endpointu platí jeho strop, aliasy, limity a audit (podřízený run); právo podle O1:
  schválený space skript definer rights, osobní skript `call` vlastníka, draft B1.
- **Jméno toolu** v endpointu je jméno metody (api_call), skriptu nebo commandu. Kolize mezi
  instancemi validace odmítne, dokud ji neřeší alias.
- **Endpoint je jednotka přístupu.** `endpoint.<slug>.call` dovolí volat všechny jeho tools,
  `endpoint.<slug>.review` číst runy, které **vznikly přes tento endpoint** (run si endpoint
  pamatuje), i jejich podřízené runy na vnořených endpointech (O3: log teče nahoru; reviewer
  vnořeného endpointu run rodiče nevidí). Volající bez práva dostane stejnou odpověď jako
  na neexistující endpoint. Obsah endpointu tvoří celé instance API (všechny jejich
  api_calls) a jednotlivé skripty a commandy.
- **Autentizace** je u obou rozhraní stejná: session, OAuth token vlastního AS, access token
  login IdP (OBO pro delegované instance) a systémový token omezený na endpointy.
- Schémata pro MCP `inputSchema` i OpenAPI vznikají z jednoho zdroje (typované parametry),
  takže se nerozjedou.
- **Dlouhé běhy přes HTTP:** volání čeká do `wait` (výchozí 30 s, max. omezený serverem).
  Pokud běh skončí, vrátí výsledek. Jinak vrátí `202` s `run_id` a výsledek jde přes
  `GET /api/v1/runs/{id}` nebo SSE stream `GET /api/v1/runs/{id}/events` (`call`, `child`,
  `done`; ve 2d z paměti serveru, hotový run pošle hned `done`). Run čte jen jeho iniciátor,
  `review` a `admin`. Dokončený run vrací `200` s jakýmkoli výsledkem; `4xx` jen dřív, než run
  vznikne (`400` argumenty nejsou objekt, `404` endpoint, tool nebo právo — vždy stejně).
- MCP volání dlouhých běhů používá standardní progress notifikace MCP (odloženo za 2d: běhy na
  serveru jsou krátké, smysl dají s agenty).
- Agent dostane přes `.mcp.json` endpoint ze své definice s run tokenem. Token platí jen po
  dobu runu a jeho práva jsou manifest agenta ∩ endpoint, jen systémové instance.

Akce nad agenty (spustit, stav, komunikovat) a skills: [`agents.md`](agents.md#akce-nad-agenty).

## 10. Pluginy

Plugin jako verzovaný pack, instalace, konfigurace a zdroj: [`plugins.md`](plugins.md).

## 11. Vyměnitelné vrstvy

**Princip:** kritické části systému sedí za traitem, aby šel backend vyměnit nebo přidat. Jeden
trait na skutečný šev a dnes jedna implementace; žádné spekulativní obecné vrstvy navíc.

| Vrstva | Rozhraní (trait / kontrakt) | Dnes | Později |
|---|---|---|---|
| exekuce commandů | `exec::CommandExecutor` (jedna metoda `execute`, fronta v backendu, cancel = drop) | `LocalExecutor` (server) | runner daemon → k8s Job; setup kroky agenta |
| agent | `AgentRuntime` | — (Fáze 7) | Claude Code → další CLI |
| skripty | `script::ScriptEngine` = spustitelný balíček (vstup + host API → výsledek); host API (`api`, `endpoint`, `command`, `agent*`, `state_*`, `event`) | `RuneEngine` | deklarativní YAML pravidla (`on`/`when`/`steps`, viz [`roadmap.md`](roadmap.md) Později), jiný engine |
| kryptografie | `secret::SecretBackend` | lokální keyring (AES-256-GCM, `SY_SECRET_KEYS`) | Vault/OpenBao Transit (volitelně; šifrované hodnoty dál v Postgresu) |
| získání tokenu | `credential::TokenExchanger` (token endpoint) | OAuth token endpoint: OBO, RFC 8693, client credentials | GitHub App installation, další toky |
| token volajícího | `credential::SubjectTokens` | session a MCP granty (`server::grant`) | trigger grant (Fáze 3) |
| validace IdP tokenu | `credential::jwks::AccessTokenValidator` | JWKS login IdP | další IdP |
| autorizace | druh autorizace (`delegated`, `app`, `token`) | jeden kód v `runtime::credentials` | `oauth`, `runner_login`, `app_installation` |
| vstupy | hook, cron, MCP, HTTP API, rozhraní zpráv | MCP, admin API | další kanály a pluginy |

**Kontrakty, které se mění jen vědomě:** datový model jádra (objekty, verze, piny, `authz`),
formát claimů v IdP, HTTP API `/api/v1`, jména MCP toolů a host API skriptů.

## 12. Invarianty

I1 (skript volá jen deklarované definice), I2, I3 (rozšířeno na argv), I5 a I6 (rozšířeno
o `max_duration` a `max_budget_usd`) platí. I4 platí s vědomými výjimkami: Claude `token`
v env agenta, token externího MCP v `.mcp.json`, git token z credential helperu a soubory
po setupu a `env_from` commandu (raw credential `token`/`app` instance jde do env procesu, F4).
Výstup commandů chrání maskování `env_from` (i přes hranici ořezu) a do `runs.*` se credential
nedostane. I3 platí pro argv: hodnota parametru je vždy celý prvek (nebo jeho část), nikdy se
nerozdělí ani nestane přepínačem bez `allow_dash`.
Veřejné `service` default headers nesmí obsahovat citlivé názvy (`Authorization`, `*-Key`, `*-Token`,
`Cookie`). Credential a citlivé vlastní hlavičky patří do autorizace
([`identity.md`](identity.md) §7).
I7 je zrušený, zůstává jen pořadí fan-outu. I8 (verzované definice) se zavádí pro space
věci: schválená verze je neměnná a úpravy vznikají jako čekající verze.

---

Identita, externí aplikace, repozitáře, externí MCP a rozlišení definice/instance:
[`identity.md`](identity.md).
