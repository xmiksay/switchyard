# switchyard — runnery

Část [`design.md`](design.md) §7. Pořadí v [`roadmap.md`](roadmap.md) (Fáze 6 hotová, Fáze 9
k8s). Rozhodnutí v [`approvals.md`](approvals.md#rozhodnutí-6).

**Stav po Fázi 6:** commandy běží **jen na runnerech**, server žádný proces nespouští
(Rozhodnutí 6/O1). Binárka `switchyard-runner` má zatím jeden režim:

- **daemon**: dlouho běží (PC vývojáře, VPS) a sám se připojí odchozím WebSocketem na
  `/runner/connect`, takže funguje i za NATem. Autentizuje se runner tokenem.
- **k8s** (Fáze 9): server přes k8s API založí Job s `image` z definice. Binárku runneru dodá
  init container do sdíleného volume. Job dostane **job token** (`sy_job_…`), který se spotřebuje
  prvním `hello`. Provede jeden run a skončí.

## Registrace a důvěra

- **Space runner** registruje jen `admin` (`POST /api/runners {scope: "space"}`, stránka
  Runnery, `switchyard runner add --space`). Spouští jen space commandy: schválené, a draft jen
  pro autora s rolí `approver`/`admin` (O6, stejné pravidlo jako F4).
- **Osobní runner** si zaregistruje kdokoli s `member`. Spouští **jen osobní commandy svého
  vlastníka**. Space command na něj nikdy nejde, ani když ho spustí vlastník, a osobní command
  nikdy na space runner.
- Osobní runnery jsou ve výchozím stavu zapnuté (O5). `SY_PERSONAL_RUNNERS=false` je vypne pro
  celý systém: registrace `422 personal_runners_disabled`, připojení `401`, osobní command končí
  `failed` s `error_kind runners_disabled`, připojené osobní runnery sweep odpojí.
- Labely runneru přiděluje server (při registraci, `PUT /api/runners/{id}`), runner je
  nehlásí. Scope není label, plyne z registrace. Runner není verzovaný, změna platí hned
  (jen pro další dispatch), i pro připojený runner (`Hub::update`) — nemusí se znovu připojit.
- **Token** `sy_runner_…` (32 náhodných bajtů) se ukáže jednou při registraci; v DB je jen
  `sha256` a prefix. Klouzavá platnost `SY_RUNNER_TOKEN_TTL_DAYS` (výchozí 90, O3): připojený
  runner si po polovině životnosti řekne o nový (`token_refresh` → `token`), atomicky ho zapíše
  (dočasný soubor `0600` + `rename`) a potvrdí (`token_ack`). Do potvrzení platí starý i nový;
  runner připojený novým tokenem ho tím potvrdí. Runner offline déle než TTL se registruje znovu.
  Revokace (`POST /api/runners/{id}/revoke`, `DELETE`, `switchyard runner revoke`) spojení hned
  zavře a jeho otevřené leasy skončí `interrupted` (`runner_revoked`, T10); z CLI do 5 s
  (sweep).
- Osobní runner, jehož vlastník neprojde `principal::load_principal` (disable, ztráta
  `member`, TTL práv), se nepřipojí (`401`) a připojený ho sweep odpojí.
- **Přijatá důvěra:** runner, jeho provozovatel a schvalovatelé jsou důvěryhodní. Provozovatel
  vidí do runů na runneru (credentialy z `env_from`). Výsledek a `exit_code` hlášené runnerem
  server přijímá.
- **Uživatel OS (O4):** žádné `RUN_AS`. Kód commandu má stejná práva jako daemon, včetně
  čtení token souboru. Daemon proto běží pod **vyhrazeným uživatelem**, který nic jiného
  nevlastní, token soubor má `0600` (daemon odmítne soubor čitelný pro skupinu nebo ostatní),
  a spuštěný jako root jen zaloguje varování. Neschválený kód smí na space runner jen autor
  s rolí approver/admin (O6); jinak běží na vlastním osobním runneru.

## Protokol v1

JSON textové rámce `{"type": …}` přes jeden WebSocket (`GET /runner/connect`, token jen v
hlavičce `Authorization: Bearer`, nikdy v query). Neznámý typ nebo pole = chyba protokolu
a close. Modul `runner::protocol` sdílí server i daemon.

| Směr | Rámec | Obsah |
|---|---|---|
| R→S | `hello` | `{protocol: 1, runner_version, hostname, capacity, leases}` do 10 s po spojení. Jiný `protocol` → `error protocol_unsupported` + close. |
| S→R | `welcome` | `{runner_id, name, scope, labels, heartbeat_ms, lease_ttl_ms, max_message_bytes, token_expires_at, token_ttl_ms}`. Leasy z `hello`, které server nezná, dostanou `cancel`. |
| R→S | `heartbeat` | `{leases}` každých `heartbeat_ms`. Server prodlouží jen leasy, které drží tento runner; na cizí nebo neznámé pošle `cancel`. |
| S→R | `lease` | `{lease, run_id, command, argv, env, mask, max_duration_ms, max_output_bytes}`. Jediný rámec, ve kterém putuje credential (I4); `mask` jmenuje proměnné, jejichž hodnoty výstup nesmí ukázat. |
| R→S | `started` | `{lease}`: proces startuje → run `running`. |
| R→S | `event` | `{lease, seq, stream, line}`: jeden řádek, maskovaný runnerem, nejvýš 4 KiB. |
| R→S | `finish` | `{lease, result}`: `exited {exit_code, signal, timed_out, duration_ms, queued_ms, stdout, stderr}` (maskované a oříznuté) nebo `spawn_failed {message}`. |
| S→R | `cancel` | `{lease}`: Stop, watchdog serveru, revokace, restart, neznámý lease. Runner zahodí job (zabije skupinu procesů). |
| R→S | `token_refresh`, `token_ack` | obnova tokenu (viz výše). |
| S→R | `token` | `{token, expires_at}`. |
| S→R | `error` | `{code, lease?, message}`: `unknown_lease`, `protocol_unsupported`, `already_connected`, `bad_frame`, `revoked`. |
| — | `stdin` | rezervováno pro F8; ve v1 neznámý typ. |

**Autorizace rámců:** lease je vázaný na **runner**, ne na spojení — po výpadku sítě ho runner
převezme novým spojením. Rámec `started`/`event`/`finish` projde, jen když lease drží tento
runner; jinak `error unknown_lease` (rámec se zahodí, spojení zůstane, cizí lease se zaloguje).
Tři odmítnutí za minutu spojení zavřou. Rámce k leasu, který server sám ukončil (cancel, ztracený
lease, revokace), server po dobu lease TTL tiše zahazuje a nepočítá je: runner je mohl odeslat,
než `cancel` zpracoval. Heartbeat zapisuje `last_seen_at` nejvýš jednou za šest heartbeatů. Na runner smí být **jedno živé spojení**: druhé dostane
`already_connected` a zaloguje se. Spojení bez rámce déle než lease TTL server zavře. Velikost
rámce nejvýš `64 KiB + 12 × SY_COMMAND_MAX_OUTPUT_BYTES`.

## Dispatch, lease a stavy

- Command má povinný selektor `runner: {labels}`. Server ho dá **nejméně vytíženému**
  připojenému runneru téhož scope (osobní: téhož vlastníka), který má všechny labely a volnou
  kapacitu (`capacity` z `hello`); shoda podle jména. Fronta je FIFO v paměti serveru (jedna
  replika). Bez způsobilého runneru run čeká `queued` do `queue_ttl`, pak `expired` (žádný
  fallback na server).
- Stavy: `queued → dispatched` (lease odeslán, `runs.runner_id`, `lease_id`,
  `lease_expires_at`) `→ running` (`started`) `→` terminální. Identita runneru zůstává
  v `runs.exec.runner = {id, name}` i po jeho smazání.
- **Heartbeat** obnovuje `lease_expires_at` o `SY_RUNNER_LEASE_TTL_SECS` (výchozí 30,
  heartbeat `SY_RUNNER_HEARTBEAT_SECS` 10). Prošlý lease sweep (5 s) ukončí `interrupted`
  (`error_kind runner_lost`); outcome žádný.
- **Watchdog serveru** (`queue_ttl + max_duration + grace + lease TTL`) a Stop zahodí run a
  runner dostane `cancel`. Proces na runneru hlídá i jeho vlastní `max_duration`.
- **Restart serveru (O2):** run na runneru skončí `interrupted` (`interrupt_leftovers`) a
  runner po připojení dostane `cancel` (lease v `hello` server nezná). Pokračování přes restart
  přijde s F8. Při vypnutí server pošle `cancel` všem leasům.

## Daemon

`switchyard-runner daemon [--server URL] [--token-file PATH]` (`make runner` proti lokálnímu
serveru). Prostředí: `SY_RUNNER_SERVER` (https; http jen loopback), `SY_RUNNER_TOKEN_FILE`
(výchozí `$XDG_CONFIG_HOME/switchyard-runner/token`), `SY_RUNNER_CAPACITY` (2),
`SY_RUNNER_WORKDIR` (`/tmp/sy-runner`), `SY_RUNNER_MEMORY_BYTES`, `SY_RUNNER_MAX_FILE_BYTES`,
`SY_COMMAND_MAX_DURATION`, `SY_COMMAND_MAX_OUTPUT_BYTES`. Žádná DB, žádná konfigurace serveru.

- Job běží přes `LocalExecutor` a shim `__exec` vlastní binárky (rlimity, `no_new_privs`,
  vlastní skupina procesů, prázdné prostředí, `0700` adresář `{workdir}/{run_id}`, TERM → grace
  → KILL). Při startu smaže z workdiru adresáře pojmenované jako run id.
- **Pracovní adresář je ve F6 jen prázdný `{workdir}/{run_id}`**: runner ho pro každý run
  založí a po doběhnutí smaže, nic do něj nepřipravuje. Git checkout a příprava workdiru přijdou
  ve Fázi 7 jako fáze `setup`, společná pro commandy i agenty.
- Před každým řádkem skriptu se vypíše `$ <řádek>` na **stdout**, prokládaně s výstupem příkazů
  jako log jobu v GitLabu. Výsledek commandu (výsledek MCP toolu, `stdout` z `command()`) je tedy
  celý stdout včetně těchto řádků; echo se maskuje stejně jako ostatní výstup. Zvláštní způsob,
  jak vrátit hodnotu, zatím není (Fáze 7).
- Výstup posílá po řádcích (`event`), maskovaný proti hodnotám z `mask`; server maskuje znovu
  (obrana do hloubky) a ukládá `run_events`. Řádek se nejdřív maskuje a teprve pak řeže na
  4096 bajtů s `…` (`command::output::mask_line`), takže tajemství přes řez nenechá prefix. Tajemství přes konec řádku se neřeší (celý
  výsledek `finish` se maskuje vcelku).
- Reconnect s exponenciálním backoffem 1–60 s s jitterem; rámce vzniklé bez spojení (`finish`)
  odejdou po dalším `hello`. Fronta drží nejvýš 1024 rámců `event` (další se zahodí a spočítají);
  `started` a `finish` se nezahazují nikdy. SIGTERM: přestane brát leasy a zabije své skupiny procesů; server
  leasy ukončí po TTL.
- Image `ghcr.io/xmiksay/switchyard` obsahuje i `/usr/local/bin/switchyard-runner`; nástroje
  pro commandy přidá odvozený image (`examples/Dockerfile.commands`). Samostatný image runneru
  přijde s F9.
