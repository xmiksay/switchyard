# switchyard — runnery

Část [`design.md`](design.md) §7. Pořadí v [`roadmap.md`](roadmap.md) (Fáze 6, 7 a 9 hotové). Rozhodnutí v [`approvals.md`](approvals.md#rozhodnutí-6) a
[Rozhodnutí 7](roadmap.md#rozhodnutí-7).

**Stav po Fázi 7:** commandy i agenti běží **jen na runnerech**, server žádný proces nespouští
(Rozhodnutí 6/O1). Job = kroky `setup` + hlavní proces (command nebo agent). Binárka
`switchyard-runner` má dva režimy:

- **daemon**: dlouho běží (PC vývojáře, VPS) a sám se připojí odchozím WebSocketem na
  `/runner/connect`, takže funguje i za NATem. Autentizuje se runner tokenem.
- **k8s** (Fáze 9, [Rozhodnutí 9](roadmap_done.md#rozhodnutí-9)): definice s `runner.image` běží
  v k8s Jobu. Server přes k8s API založí Job s `image` z definice; binárku runneru dodá init
  container (`switchyard-runner install`) do sdíleného volume. Job dostane **job token**
  (`sy_job_…`), který se spotřebuje prvním `hello`. Pod (`switchyard-runner job`) provede jeden
  lease a skončí. Pool je jeden, globální, z env (`SY_K8S_*`).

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
  vidí do runů na runneru (proměnné scope ve `vars`, git token checkoutu). Výsledek a `exit_code` hlášené runnerem
  server přijímá.
- **Uživatel OS (O4):** žádné `RUN_AS`. Kód commandu má stejná práva jako daemon, včetně
  čtení token souboru. Daemon proto běží pod **vyhrazeným uživatelem**, který nic jiného
  nevlastní, token soubor má `0600` (daemon odmítne soubor čitelný pro skupinu nebo ostatní),
  a spuštěný jako root jen zaloguje varování. Neschválený kód smí na space runner jen autor
  s rolí approver/admin (O6); jinak běží na vlastním osobním runneru.

## Protokol v5

JSON textové rámce `{"type": …}` přes jeden WebSocket (`GET /runner/connect`, token jen v
hlavičce `Authorization: Bearer`, nikdy v query). Neznámý typ nebo pole = chyba protokolu
a close. Modul `runner::protocol` sdílí server i daemon.

| Směr | Rámec | Obsah |
|---|---|---|
| R→S | `hello` | `{protocol: 5, runner_version, hostname, capacity, leases}` do 10 s po spojení. Jiný `protocol` (1 z Fáze 6, 2 z Fáze 7, 3 z Fáze 8, 4 z issue #51) → `error protocol_unsupported` + close: runnery se aktualizují spolu se serverem (jeden image). |
| S→R | `welcome` | `{runner_id, name, scope, labels, heartbeat_ms, lease_ttl_ms, max_message_bytes, token_expires_at, token_ttl_ms}`. Leasy z `hello`, které server nezná, dostanou `cancel`. |
| R→S | `heartbeat` | `{leases}` každých `heartbeat_ms`. Server prodlouží jen leasy, které drží tento runner; na cizí nebo neznámé pošle `cancel`. |
| S→R | `lease` | `{lease, run_id, name, setup: [checkout {path, url, git_ref, depth?, username?, token_var?, env} \| run {cwd, argv, env, max_duration_ms}], main: command {argv, env, state_file} \| agent {prompt, model, effort?, max_budget_usd, system_prompt?, output_schema, allowed_tools, disallowed_tools, permission_mode, files, mcp, env, session?, memory?}, mask, max_duration_ms, max_output_bytes}`; `session` (F8) = `{session_id, idle_timeout_ms, workspace_ttl_ms, resume?}`; `memory` (v5, #65) = `{files: {<slug>: {version, content}}, index, instruction, max_files, max_bytes}` — paměť agenta k začátku runu (maskovaná), index `MEMORY.md` a instrukce k formátu vyrenderované serverem; chybí = paměť vypnutá. Jediný rámec, ve kterém putuje credential (I4); `mask` jmenuje proměnné (napříč všemi `env`), jejichž hodnoty výstup nesmí ukázat. `max_duration_ms` kryje setup i hlavní proces. Žádný Claude účet (Q2). |
| R→S | `started` | `{lease}`: proces startuje → run `running`. |
| R→S | `setup` | `{lease, report: {step, exit_code, timed_out, duration_ms, commit?}}` (v4, issue #51): krok setupu `step` skončil, hned jak skončil (i neúspěšný). `commit` = obsah `.git/HEAD` po úspěšném `checkout` (pod reftable backendem gitu, kde je `.git/HEAD` jen zástupný, `git rev-parse HEAD`; 40 nebo 64 hex znaků; nic jiného server neuloží). Server ho zapíše do `runs.inputs.setup[step].result`, takže i zrušený run ví, co checkoutoval. Nese jen čísla a id commitu, nic k maskování; nezahazuje se. |
| R→S | `event` | `{lease, seq, stream: stdout \| stderr \| agent \| chat, line}`: jeden řádek, maskovaný runnerem, nejvýš 4 KiB (`agent` = stream-json řádek CLI, `chat` = jeden `ChatItem` společného modelu chatu, vždy celý JSON). Stream `input` zapisuje jen server: od runneru `error bad_frame`. |
| S→R | `input` | `{lease, seq, text}` (F8): jedna zpráva pro stdin session; jde jen runneru, který lease drží. Nenese credential a neloguje se. |
| R→S | `turn` | `{lease, report: {turn, subtype?, is_error, text?, cost_usd?, total_cost_usd?, session_id?, num_turns?}}` (F8): konec turnu session; `cost_usd` je přírůstek kumulativního `total_cost_usd` procesu. |
| R→S | `memory` | `{lease, sync: {seq, file, base, change: {op: "put", content} \| {op: "delete"}}}` (v5, #65): jeden změněný soubor paměti (`file` = slug bez `.md`, `base` = verze, ze které kopie runneru vzešla, `null` = nový soubor). Nezahazuje se. Server odpoví právě jedním `memory_ack`. |
| S→R | `memory_ack` | `{lease, ack: {seq, file, outcome: {status: "stored", version, conflict, content?} \| {status: "deleted", version} \| {status: "refused", reason, message}}}` (v5): odpovědi v pořadí `memory` rámců, jen runneru, který lease drží. `content` přijde, jen když server uložil něco jiného, než přišlo (sloučení při kolizi, maskování, ponechaný soubor po zastaralém smazání) — runner ho zapíše zpět do svého souboru; je to jediný zápis dolů. `reason`: `bad_slug`, `bad_h1`, `not_text`, `too_many_files`, `too_large`, `generated_index`, `layer_gone`, `disabled` (paměť vypnutá — odmítne se každý rámec), `internal`, `gone` (agent mezitím smazán). Rámec `memory` se `seq`, na který server už odpověděl (runner ho poslal znovu po ztraceném acku), dostane tutéž odpověď znovu a nic se neuloží. |
| R→S | `finish` | `{lease, result}`: `exited {exit_code, signal, timed_out, duration_ms, queued_ms, stdout, stderr, result?, state?, agent?}` (maskované a oříznuté; `result` = `$SY_RESULT`, platný JSON maskovaný jako JSON, jen když každý výskyt tajemství leží celý uvnitř řetězce nebo klíče, jinak maskovaný jako text (a pak už JSON být nemusí), `command::output::finish_json`, `state` = `$SY_STATE`, `agent` = co runtime viděl: verze CLI, model, `subtype`, `structured_output`, `total_cost_usd`, …), `setup_failed {step, exit_code, timed_out, message, …}` nebo `spawn_failed {message}`. |
| S→R | `cancel` | `{lease}`: Stop, watchdog serveru, revokace, restart, neznámý lease. Runner zahodí job (zabije skupinu procesů). |
| R→S | `token_refresh`, `token_ack` | obnova tokenu (viz výše). |
| S→R | `token` | `{token, expires_at}`. |
| S→R | `error` | `{code, lease?, message}`: `unknown_lease`, `protocol_unsupported`, `already_connected`, `bad_frame`, `revoked`. |

**Autorizace rámců:** lease je vázaný na **runner**, ne na spojení — po výpadku sítě ho runner
převezme novým spojením. Rámec `started`/`setup`/`event`/`finish` projde, jen když lease drží tento
runner (také `turn` a `memory`); jinak `error unknown_lease` (rámec se zahodí, spojení zůstane, cizí lease se zaloguje).
Tři odmítnutí za minutu spojení zavřou. Rámce k leasu, který server sám ukončil (cancel, ztracený
lease, revokace), server po dobu lease TTL tiše zahazuje a nepočítá je: runner je mohl odeslat,
než `cancel` zpracoval. Heartbeat zapisuje `last_seen_at` nejvýš jednou za šest heartbeatů. Na runner smí být **jedno živé spojení**: druhé dostane
`already_connected` a zaloguje se. Spojení bez rámce déle než lease TTL server zavře — až po
přečtení všeho, co už v socketu čeká (pomalá DB nezahodí `finish`, který runner odeslal). Velikost
rámce nejvýš `64 KiB + 4 MiB + 3 MiB + 30 × SY_COMMAND_MAX_OUTPUT_BYTES` (`files` agenta nejvýš 2 MiB;
paměť: snímek v leasu, jeden `memory` a jeden sloučený `memory_ack`, každý nejvýš 1 MiB).

**Paměť na serveru (v5, #65):** `exec::RunnerExecutor` předá každý `memory` rámec runu
(`LeaseMsg::Memory` → `exec::Job::memory`) a jeho ack pošle zpět (`Hub::send_lease`); run ho
aplikuje (`runtime::agent_memory::MemoryServer::serve`, jeden zápis po druhém v pořadí, jedna
transakce pod advisory zámkem agenta) a konec runu čeká, až se uloží všechno, co přišlo před
`finish`. Rámce přijaté až po skončení leasu (cancel, watchdog, ztracený runner) se zahodí jako
každý pozdní rámec. `Debug` typů paměti tiskne velikosti, nikdy text.

**Paměť na runneru (v5, #65):** daemon i k8s Job (`runner::daemon::jobs`) dají agentovi
s `memory` v leasu `exec::MemoryIo`: watcher executoru (`exec::local_memory`) posílá změny
`.claude/memory/` jako rámce `memory` (fronta daemonu je **nikdy nezahazuje**, jdou všechny před
`finish`) a `memory_ack` z WebSocketu mu předá `jobs::memory_ack` (ack k leasu bez paměti se
zahodí s varováním). Watcher: inotify (`nix`, feature `inotify`) jen jako buzení, jádro je výpis
adresáře s `O_NOFOLLOW` (jen regulární soubory) porovnaný čistým `agent::memory::sync::Tracker`;
bez inotify — vyčerpané `fs.inotify.max_user_instances`/`max_user_watches`, exotický fs — nebo
po ztrátě watche polling každou 1 s. Na soubor nejvýš jedna synchronizace v letu, maskování
tajemstvími runu před odesláním, zápis zpět jen do vlastního souboru a jen dokud obsahuje, co se
poslalo, odmítnutí do `.claude/memory/.refused` a jako maskovaný řádek stderr. Po skončení
procesu průchody a čekání na acky nejvýš 15 s (nikdy za deadline leasu), pak teprve `finish`;
**změna, která je při deadline leasu ještě v letu (nebo neodeslaná), se už neodešle a neuloží**;
odmítnutí `internal` (přechodná chyba serveru) se pošle znovu s novým `seq` po 10 s, nejvýš 3×;
synchronizace bez acku do 10 s jde znovu se stejným `seq` (server odpověď zopakuje). Nic z toho neloguje obsah
paměti. Podrobně [`agents.md`](agents.md#paměť-ve-workspace-claude-code).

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
  runner po připojení dostane `cancel` (lease v `hello` server nezná). Session agenta (F8) pak
  pokračuje zprávou jako nový run s `--resume`. Při vypnutí server pošle `cancel` všem leasům.
- **Session (F8):** pokračování session je přišpendlené k runneru, který drží její workspace
  (`Placement::runner`); jiný runner ho nevezme, ani když je volný.
- **Vstupy runu (issue #51):** než job odejde runneru, server zapíše do `runs.inputs`, co run
  dostal, přesně jak to jde v leasu (`runtime::run_inputs`): command `script` a `env`, agent
  vyrenderovaný `prompt`, `system_prompt`, model, effort, `max_budget_usd`, pravidla nástrojů,
  jména `files`, `reach` (endpoint → jeho nástroje z plánu) a `env`; obojí `setup` kroky. Každá
  proměnná z `mask` (proměnné scope, credential setupu, `SY_RUN_TOKEN`) je `***`, stav skriptu
  commandu (`SY_STATE_*`) jen jménem s hodnotou `<state>`, credential checkoutu jen
  `authenticated: true`. Hodnoty, které čtenář zná doslova — `SY_RUN_ID`, `SY_COMMAND`,
  `SY_AGENT` a proměnné parametrů (v hlavním `env` i v `env` kroku `run`; `input_redacted` je
  ukazuje nemaskované) —, se zapíšou, jak jsou, a s tajemstvími se nesrovnávají: jinak by byly
  sondou („je tajemství podřetězcem mého run id / parametru?"). Proti tajným hodnotám
  runu se maskuje **jen ostatní volný text** — `prompt`, `system_prompt`, `script`, hodnoty
  `env` z definice, URL checkoutu —, nikdy klíče ani strukturní pole (`kind`, `path`, `cwd`,
  `git_ref`, `username`, jména nástrojů a souborů, `reach`); ta mohou nést hodnotu parametru,
  která je známá tak jako tak. Tajemství se nahradí `***` tam, kde je — platí pravidlo
  maskování níže (#72): hodnota pod 8 bajtů nebo číslo se nemaskuje nikde. Každé textové pole se po maskování zkrátí na 64 KiB
  včetně konce `… (truncated)`. Co server nahradil, říká mimo text `marks` (JSON pointer →
  `masked` | `state` | `truncated`; `secret` jen v záznamech z doby před #72), takže hodnota, která značku jen připomíná
  (parametr `<state>`, prompt končící `… (truncated)`), se jako značka nečte; `***` maskované
  uvnitř textu se neoznačuje. Záznam z doby před `marks` ho nemá. Rámec `setup` doplní `result` kroku (s `commit`; krok, který se ani
  nespustil — špatná cesta, ref, spawn —, má `exit_code: null`); krok, který ještě běžel, když lease
  skončil předčasně (zrušení, watchdog, ztracený runner) po `started`, server označí
  `{exit_code: null, interrupted: true}` (UI „interrupted“, ne „not run“; #59); server ho zapisuje mimo smyčku
  leasu, v pořadí, jen první hlášení kroku, který lease uvádí (jiné ignoruje), a výsledek runu
  na zápis čeká nejvýš 5 s. Čte se v `GET /api/runs/{id}` i v `run.get` control
  plane (`inputs`) se stejnými právy jako run.

## Daemon

`switchyard-runner daemon [--server URL] [--token-file PATH]` (`make runner` proti lokálnímu
serveru). Prostředí: `SY_RUNNER_SERVER` (https; http jen loopback; bez `@` (tedy i `user:password@`) —
URL se loguje, start ho odmítne), `SY_RUNNER_TOKEN_FILE`
(výchozí `$XDG_CONFIG_HOME/switchyard-runner/token`), `SY_RUNNER_CAPACITY` (2),
`SY_RUNNER_WORKDIR` (`/tmp/sy-runner`), `SY_RUNNER_MEMORY_BYTES`, `SY_RUNNER_MAX_FILE_BYTES`,
`SY_COMMAND_MAX_DURATION`, `SY_COMMAND_MAX_OUTPUT_BYTES`, a od Fáze 7 `SY_RUNNER_GIT`
(`/usr/bin/git`), `SY_RUNNER_CLAUDE` (`/usr/local/bin/claude`), `SY_RUNNER_CLAUDE_CONFIG_DIR`
a `SY_RUNNER_AGENT_MEMORY_BYTES` (0 = bez `RLIMIT_AS`; Node/V8 si rezervuje velký virtuální
prostor). Žádná DB, žádná konfigurace serveru, **žádný Claude credential**.
Příklad nasazení jako systemd služby pod vyhrazeným uživatelem: `examples/runner-systemd/`.

- Job běží přes `LocalExecutor` a shim `__exec` vlastní binárky (rlimity, `no_new_privs`,
  vlastní skupina procesů, prázdné prostředí, `0700` adresář `{workdir}/{run_id}`, TERM → grace
  → KILL). Při startu smaže z workdiru adresáře pojmenované jako run id.
- **Workspace (F7):** `{workdir}/{run_id}/` (`0700`, smaže se s jobem): `ws/` je cwd setupu i
  hlavního procesu (`SY_WORKSPACE`), `home/` je `HOME` a `TMPDIR` (žádný `~/.gitconfig` ani
  `~/.claude` hostitele), `.sy/result` a `.sy/state` jsou `$SY_RESULT` a `$SY_STATE` (mimo `ws/`).
- **Setup:** každý krok je proces. `checkout` = `git init`, `remote add`, `fetch` jednoho refu
  (protokoly kromě `https` — a `http` na loopback — vypnuté, hooky vypnuté) a `checkout --detach
  FETCH_HEAD`; token instance je jen v `GIT_CONFIG_*` hlavičce `Authorization: Basic` toho
  procesu (nikdy `.git/config`) a maskuje se i v base64. `run` = shellové řádky s parametry
  jako proměnnými. První selhání → `setup_failed`, hlavní proces se nespustí.
- Před každým řádkem skriptu se vypíše `$ <řádek>` na **stdout**, prokládaně s výstupem příkazů
  jako log jobu v GitLabu. Log zůstává v detailu runu; **hodnota** commandu je přísný JSON
  v `$SY_RESULT` (validovaný proti `output_schema`), zápisy stavu řádky `ns/key=<JSON>`
  v `$SY_STATE` (server je provede jen u úspěšného runu).
- **Agent (F7):** runtime `ClaudeCode` zapíše `files` do `ws/.claude/`, `ws/.mcp.json`
  (`sy-<endpoint>` → `{SY_RUNNER_SERVER}/mcp/<endpoint>`, `Authorization: Bearer
  ${SY_RUN_TOKEN}` — token jen v env procesu), paměť agenta (#65: `ws/.claude/memory/` a blok
  v `ws/.claude/CLAUDE.md`) a spustí `claude -p … --output-format stream-json
  --settings '{"autoMemoryEnabled":false}' --setting-sources project --strict-mcp-config --permission-mode … [--allowedTools=<pravidlo> …]
  [--disallowedTools=<pravidlo> …]` (každé pravidlo jako samostatný argument ve tvaru
  `--flag=pravidlo`, takže ho CLI nikdy nepřečte jako další přepínač; pravidlo začínající `-`
  odmítne už uložení, #59). Pravidla nástrojů jsou **jen flagy** (#49): workspace je pro CLI
  nedůvěřovaný adresář a `permissions.allow` z `.claude/settings.json` by ignoroval, proto se
  žádný `settings.json` nepíše (pošle-li ho server starší verze, runner ho tiše přeskočí).
  Naopak `ws/.claude/settings.json`, který zasadil setup krok, repo nebo dřívější run session,
  runtime před každým spuštěním CLI **smaže** (`agent::runtime::claude_ws`, i při `--resume`):
  `--setting-sources project` zůstává kvůli `.claude/agents`, `skills` a `CLAUDE.md`, ale
  `hooks`/`env`/`apiKeyHelper`/permissions toho souboru by platily v procesu s přihlášením
  provozovatele. `settings.local.json` patří ke zdroji `local`, který CLI nedostane; maže se
  jako obrana do hloubky. Není to sandbox pro
  obsah repa: checkout do `.` dál dodá CLI své `.claude/agents`, `skills` a `commands`
  (frontmatter může nést hooky) — repa patří do podadresáře ([`agents.md`](agents.md#setup)).
  Maže se před zápisem `files` i po něm (cesta mimo filtr, třeba přes symlink uvnitř
  workspace, nic nenechá); settings „soubor“, který je adresář, se smaže i s obsahem (přes
  deskriptory, nic v něm se nesleduje), symlink se odlinkuje (cíl nikdy). Maže se jednou za
  `prepare`: agent s nástrojem Write si soubor může
  vytvořit během živé session (načte ho až další run, jehož `prepare` ho zase smaže) — to je
  mimo rozsah, jde o obranu do hloubky (vypnout zdroj `project` nejde bez ztráty skills a
  subagentů — [`agents.md`](agents.md#workspace)). **Nic mimo workspace** (#60): `files`,
  `.mcp.json`, odstranění settings, cílový adresář `checkout` kroku i `cwd` `run` kroku jdou
  přes `exec::ws_fs` — cesta se rozloží komponentu po komponentě od deskriptoru `ws/`, každý
  symlink se přečte (`readlinkat`) a jeho cíl projde stejně, adresáře se otevírají
  `openat(O_DIRECTORY | O_NOFOLLOW)` a soubor jobu vzniká `O_CREAT | O_EXCL | O_NOFOLLOW`.
  Symlink, jehož cíl zůstává ve `ws/` (`.claude -> config/claude`), se použije — absolutní cíl
  pod cestou `ws/` nebo pod tou samou cestou s kanonizovaným pracovním adresářem runneru (kanonizuje
  se jednou při vzniku workspace z konfigurace runneru, ne z obsahu workspace; pod symlinkovaným
  `SY_RUNNER_WORKDIR` vrací `getcwd` procesu kanonickou), prázdný cíl je chyba; symlink ven
  (i samotné `.claude`, i přes řetěz odkazů) skončí `setup_failed: preparing the workspace: …` se jménem odkazu
  (`exec.setup.step` = počet setup kroků, tj. o jedna za posledním: příprava workspace) a nic se nezapíše — také při `--resume` session,
  kde odkaz mohl zasadit agent v dřívějším runu (session pak už nepokračuje). Runner žádný
  symlink nenahrazuje ani nemaže (kromě settings souboru, který je sám odkazem) a kontroluje
  jen tyto své cesty, ne zbytek checkoutu. Odkaz přímo na cestě souboru jobu, jehož cíl zůstává
  ve `ws/`, se tedy také následuje a zapíše se skrz něj: `.mcp.json -> .claude/settings.json`
  zapíše konfiguraci MCP do settings souboru, který runner hned zase odstraní, takže `.mcp.json`
  zůstane viset a run selže; odkaz `SKILL.md` na soubor repozitáře ten soubor přepíše. Výměna odkazu mezi kontrolou a otevřením je vyloučená
  **jen u souborů jobu a odstranění settings** (zapisuje runner sám přes deskriptory: otevření
  pak selže). Git (`checkout`) a proces `run` kroku dostanou rozřešenou cestu jako obyčejný
  řetězec; platí pro ni kontrola těsně před startem procesu, kdy ve `ws/` nic jiného neběží —
  proces spuštěný dřívějším krokem na pozadí by ji vyměnit mohl. `.sy/result` a
  `.sy/state` (`$SY_RESULT`, `$SY_STATE`) leží mimo `ws/` v adresáři runu, který vytváří runner;
  zapisuje je sám command, runner je jen čte. **Upgrade: nejdřív runnery, pak server** — nový server
  se starým runnerem zasazený soubor nepřepíše ani nesmaže
  ([`operations.md`](operations.md#11-přihlášení-claude-cli-na-runneru-49)).
  Stdout čte po řádcích (stream `agent`),
  z posledního `system/init` a `result` sestaví hlášení. **Přihlášení CLI je věc provozovatele**
  (Rozhodnutí 7/Q2): buď `claude login` pro uživatele daemonu a `SY_RUNNER_CLAUDE_CONFIG_DIR`
  na jeho konfigurační adresář, nebo `ANTHROPIC_API_KEY` / `CLAUDE_CODE_OAUTH_TOKEN` v prostředí
  daemonu (jen tyto a proxy proměnné projdou, maskované; z proxy URL i samotné uživatelské
  jméno a heslo tak, jak je přečte parser, jak jsou napsané a dekódované; jméno, heslo či celá
  hodnota pod 8 bajtů nebo číslo se nemaskují vůbec (#72) — heslo proxy kratší než 8 bajtů se
  tak ve výstupu objeví nezamaskované, použijte delší — a jiný zápis escapů, který si program
  vytvoří sám, také ne: `agent::runtime::passthrough`). Bez nich `CLAUDE_CONFIG_DIR` je
  prázdný `home/.claude` a run skončí `runner_not_logged_in`.
- **Konfigurace CLI (#49):** CLI čte globální konfiguraci z `$CLAUDE_CONFIG_DIR/.claude.json`
  (bez proměnné z `~/.claude.json`) a přihlášení z `$CLAUDE_CONFIG_DIR/.credentials.json`;
  runner nastaví `CLAUDE_CONFIG_DIR` = `SY_RUNNER_CLAUDE_CONFIG_DIR`. Přihlas proto CLI jako
  uživatel daemonu **se stejnou proměnnou**:
  `sudo -u switchyard-runner -H env CLAUDE_CONFIG_DIR=/var/lib/switchyard-runner/.claude claude login`
  (cesta z unitu / `env`). `claude login` bez ní zapíše `~/.claude.json` a každý run pak na
  stderr hlásí `Claude configuration file not found at: …/.claude/.claude.json` (a `A backup
  file exists at: …/backups/.claude.json.backup.<ts>`). Oprava: zkopírovat nejnovější
  `$CLAUDE_CONFIG_DIR/backups/.claude.json.backup.<ts>` na `$CLAUDE_CONFIG_DIR/.claude.json`
  (vlastník uživatel daemonu, `0600`), nebo se přihlásit znovu s proměnnou. Kontrola:
  `sudo -u switchyard-runner -H env CLAUDE_CONFIG_DIR=… claude doctor`. Daemon při startu
  (`runner::daemon::claude_check`) varuje v logu: když `SY_RUNNER_CLAUDE` neexistuje, je
  adresář nebo není spustitelný, ale
  `SY_RUNNER_CLAUDE_CONFIG_DIR`, login proměnná nebo `$HOME/.claude.json` říkají, že runner
  má běžet agenty (bez nich mlčí úplně, i s nainstalovaným CLI — runner jen pro commandy); když
  adresář `SY_RUNNER_CLAUDE_CONFIG_DIR` chybí (rada podle druhu loginu; jsou-li v home
  daemonu `~/.claude.json` / `~/.claude/.credentials.json`, navrhne `install -d -m 0700 <dir>`
  a `cp` obou); když soubor nebo
  adresář nejde přečíst (`cannot be read: <druh chyby>`, např. `permission denied` — ne
  „chybí“); když `.claude.json` chybí a není login proměnnou, nebo existuje záloha
  (jmenuje nejnovější podle časového razítka v názvu jako čísla, jinak podle mtime; s loginem
  proměnnou ho CLI vytvoří samo) — a existuje-li
  `$HOME/.claude.json` daemonu, jmenuje `cp` do konfiguračního adresáře; a na Linuxu, když CLI
  nevypadá přihlášené (žádný `.credentials.json` ani
  `ANTHROPIC_API_KEY`/`ANTHROPIC_AUTH_TOKEN`/`CLAUDE_CODE_OAUTH_TOKEN` ani Console API klíč
  `primaryApiKey` v `.claude.json`; na macOS je login v Keychainu) — u credentials kontroluje
  jen existenci, z `.claude.json` jen přítomnost klíče, nic z nich neloguje. Start nikdy neselže; k8s Job (`switchyard-runner job`)
  kontrolu nedělá (login je Secret `SY_K8S_CLAUDE_SECRET`).
- Výstup posílá po řádcích (`event`), maskovaný proti hodnotám z `mask`; server maskuje znovu
  (obrana do hloubky) a ukládá `run_events`. Každé tajemství se hledá ve dvou podobách: jak je
  a jak ho zapíše JSON řetězec (`command::output::forms`) — tajemství s `"`, `\`, novým řádkem
  nebo jiným řídicím znakem (PEM klíč) je v řádku JSON jen escapované. **Maskuje se jen
  hodnota o aspoň 8 bajtech, která není číslo** (`command::output::is_maskable`, #72 — jedno
  pravidlo pro runner i server, pro výstup, přepis agenta, `structured_output` i vstupy runu):
  číslo (celá hodnota je JSON číslo: `443`, `3.14`, `12345678`) a hodnota kratší než 8 bajtů se
  nemaskují nikde — `***` místo `443` by zmrzačilo každé číslo výstupu a uprostřed známého textu
  by krátkou hodnotu stejně prozradilo. Číslo se posuzuje podle přesného textu hodnoty, bez
  mezer okolo: `012345678`, `+1234567` ani ` 12345678` JSON číslo nejsou, a tak se maskují
  (`command::output::unmasked_reason`). Uložení takové proměnné scope projde s varováním
  (`warnings` v odpovědi `PUT /api/vars/{name}`, UI ho ukáže). Stdout agenta (stream `agent`,
  z něj `chat`) se maskuje jako text, řádek po řádku. Co CLI generuje a porovnává se přesně
  (typy událostí a bloků, `is_error`, `session_id`, cena, stav MCP serverů), čte runner ze
  surového řádku, vše zobrazované z maskovaného. `subtype` a `mcp_failed` jdou v reportu
  `agent` maskované, ale `subtype`, který server porovnává (`runner::protocol::COMPARED_SUBTYPES`),
  jde, jak ho CLI napsalo, a jméno MCP serveru switchyardu si ponechá prefix
  `runner::protocol::SY_SERVER_PREFIX` (`sy-***`); server je tam, kde je ukládá nebo cituje,
  maskuje znovu. `structured_output` se maskuje jako JSON (`command::output::masked_value`);
  leží-li tajemství mimo jeho řetězce (přes hranu řetězce, uvnitř čísla), runner ho vynechá
  a run skončí `output_schema_violation`. Řádek se nejdřív maskuje a teprve pak řeže na
  4096 bajtů s `…` (`command::output::mask_line`), takže tajemství přes řez nenechá prefix. Tajemství přes konec řádku se neřeší (celý
  výsledek `finish` se maskuje vcelku).
- Reconnect s exponenciálním backoffem 1–60 s s jitterem; rámce vzniklé bez spojení (`finish`)
  odejdou po dalším `hello`. Fronta drží nejvýš 1024 rámců `event` (další se zahodí a spočítají);
  `started` a `finish` se nezahazují nikdy. SIGTERM: přestane brát leasy a zabije své skupiny procesů; server
  leasy ukončí po TTL.
- Image `ghcr.io/xmiksay/switchyard` obsahuje i `/usr/local/bin/switchyard-runner`; nástroje
  pro commandy přidá odvozený image (`examples/Dockerfile.commands`), git, Node a Claude CLI pro
  agenty `examples/Dockerfile.agents`. Statický image jen s runnerem je
  `ghcr.io/xmiksay/switchyard-runner` (F9, `Dockerfile.runner`), zatím jen x86_64 (musl):
  k8s Joby proto běží jen na amd64 nodech; multi-arch až bude potřeba.
- **Session agenta (F8):** proces dostává zprávy na stdin (`--input-format stream-json`, první
  je `prompt` leasu, další rámce `input`). Po každém `result` runner pošle `turn` a spustí idle
  časovač; nová zpráva ho zruší, jeho vypršení zavře stdin a CLI skončí samo (`idle_closed`).
  Workspace session je `{workdir}/sessions/{session_id}/` a přežije run (cesta je stabilní,
  `--resume` hledá transkript podle cwd): na konci runu se zapíše `.sy/expires_at` (konec +
  `workspace_ttl_ms`) a smaže `.mcp.json`. Pokračování (`resume`) setup nespouští; chybějící
  workspace = `spawn_failed` s prefixem `session_workspace_gone`. Sweep při startu a každých
  10 min maže expirované session i jejich transkript `projects/<cwd>` v
  `SY_RUNNER_CLAUDE_CONFIG_DIR`; čištění workdiru při startu adresář `sessions/` přeskočí.
  Stream `chat` jde i z oneshot runů.
- **Upgrade na protokol v4** (issue #51, rámec `setup`): server a runnery z jednoho image; runner
  v1–v3 se nepřipojí (`protocol_unsupported`), aktualizujte runnery (daemony i
  `SY_K8S_RUNNER_IMAGE` k8s poolu) spolu se serverem.

## k8s Job (Fáze 9)

[Rozhodnutí 9](roadmap_done.md#rozhodnutí-9). Definice s `runner.image` (command i agent, jen
space, bez labelů) běží **jen** v k8s Jobu toho image; definice bez image jen na daemonech.

- **Pool:** jeden, globální, z env (`SY_K8S_NAMESPACE` ho zapne; `SY_K8S_CAPACITY`, `SY_K8S_CPU`,
  `SY_K8S_MEMORY`, `SY_K8S_EPHEMERAL_STORAGE`). Server při startu založí systémový řádek
  `runners` s `kind = k8s` (jméno `k8s`, bez tokenu) a připojí ho do hubu jako runner s kapacitou
  `SY_K8S_CAPACITY`. Seznam runnerů ho ukazuje; přejmenovat ani přelabelovat nejde, revoke ho
  zastaví do smazání, smazaný se při dalším startu založí znovu.
- **Lease → Job:** launcher (`k8s::lease`) vyrobí job token `sy_job_…` (32 B, v paměti jen sha256),
  založí Job `sy-<lease>` a pak Secret `sy-<lease>` s tokenem a `ownerReference` na Job. Do
  připojení podu prodlužuje lease sám a každé 2 s čte pody: fatální důvod (waiting `ErrImagePull`,
  `ImagePullBackOff`, `InvalidImageName`, `ErrImageNeverPull`, `CreateContainerError` —
  `k8s::api::FATAL_WAITING`; pod `Failed`; pod skončený před `hello` →
  `PodExitedBeforeConnecting`) → `spawn_failed` s
  `k8s_start_failed: <důvod>`, bez `hello` do `SY_K8S_START_TIMEOUT_SECS` →
  `k8s_start_timeout`, RBAC `403` → zpráva o RBAC. Joby se mažou po každém konci runu.
- **Pod:** init container (`SY_K8S_RUNNER_IMAGE`) spustí `switchyard-runner install /sy/bin`
  (statická binárka do emptyDir). Hlavní kontejner (image z definice) spustí
  `/sy/bin/switchyard-runner job` s `SY_RUNNER_SERVER` (`SY_K8S_SERVER_URL`, jinak
  `SY_BASE_URL`), `SY_RUNNER_JOB_TOKEN` ze Secretu, `SY_RUNNER_WORKDIR=/work` a `HOME=/tmp`
  (emptyDir). Pod Security `restricted`: uid 10001, `RuntimeDefault` seccomp, drop ALL, read-only
  root, bez SA tokenu a Service links. Agentní Job navíc dostane `envFrom` Secretu
  `SY_K8S_CLAUDE_SECRET` (command nikdy).
- **Disk podu:** emptyDir `work` má `sizeLimit = SY_K8S_EPHEMERAL_STORAGE`, `sy-bin` 128Mi a
  `tmp` 256Mi. Ephemeral-storage hlavního kontejneru (request = limit, tedy limit podu) je jejich
  součet plus 256Mi na logy kontejnerů: `SY_K8S_EPHEMERAL_STORAGE + 640Mi` (zaokrouhleno na Mi,
  výchozí `4736Mi`). Plný `/work` tak skončí chybou `ENOSPC` v příkazu, ne evikcí podu
  (`runner_lost`).
- **Režim `job`:** připojení zkouší do 30 s jen na úrovni sítě (`401` je konečné), `hello` s
  kapacitou 1, právě jeden `lease` přes `LocalExecutor`, po odeslání `finish` zavře a skončí `0`;
  `cancel`, ztráta spojení nebo SIGTERM zabijí skupinu procesů a skončí nenulově. Je
  non-dumpable. `http://` pustí i na `*.svc` / `*.svc.cluster.local` (in-cluster opt-in), jinak
  jako daemon jen `https` nebo loopback.
- **Job session (od protokolu v3; v4 jen přidal `setup`):** `lease` frame má navíc volitelné `image` (daemon
  lease s image odmítne `spawn_failed`). `/runner/connect` s `sy_job_` tokenem: neutracený,
  neprošlý, pool důvěryhodný, jinak `401`. První `hello` token spotřebuje (druhý `hello`
  `already_connected`), `welcome` má `name` = Job, `token_expires_at: null`, `token_ttl_ms: 0`,
  hned po něm přijde lease. Rámce jen k vlastnímu leasu (jinak `unknown_lease`, po třech close),
  `token_refresh`/`token_ack` → `bad_frame`, heartbeat prodlužuje jen vlastní lease. Konec session
  bez `finish` → run hned `interrupted` (`runner_lost`).
- **Session agent:** smí, ale bez pokračování (workspace zanikne s podem): `resumable_until = NULL`,
  další zpráva `409 session_not_resumable`.
- **Úklid:** reconcile při startu a každých 60 s smaže Joby vlastního poolu, jejichž lease hub
  nedrží (cizí pool id nechá). Backstopy: `activeDeadlineSeconds` (start + `max_duration` +
  60 s), `ttlSecondsAfterFinished: 600`, `backoffLimit: 0`.
- **Požadavky na image definice:** `/bin/sh`, běh pod uid 10001 s read-only rootem (zápis jen do
  `/work` a `/tmp`); pro agenty `git` a `claude` v `/usr/local/bin/claude` (nebo env
  `SY_RUNNER_CLAUDE` v image). Doporučený je pin `@sha256:…`: schválení verze je souhlas
  s image.
- Nasazení (namespace, RBAC, NetworkPolicy, Claude Secret): [`operations.md`](operations.md) §7.
