# switchyard — provoz

Jak switchyard nasadit, zálohovat a obnovit. Obraz a jeho build popisuje [`README`](../README.md)
(„Container & release“), moduly [`architecture.md`](architecture.md).

## 1. Nasazení

- **Jediná instance.** Server drží část stavu v paměti (fronta runnerů, běžící runy, hooky
  a plány), proto smí databázi obsluhovat jen jeden proces. Při startu bere **leader lock**
  (`pg_try_advisory_lock` na vlastní session, `db::Leader`). Dokud ho drží jiná instance, čeká,
  každých 5 s to zkusí znovu a **neposlouchá na portu**. Ztráta zámku (spadlé spojení s DB)
  server ukončí stejně jako SIGTERM a orchestrátor ho spustí znovu.
- **k8s:** `replicas: 1`, `strategy: Recreate` (`RollingUpdate` by nová instance čekala na
  zámek staré, dokud ji rollout nezabije). `terminationGracePeriodSeconds` nastavte aspoň na
  30 s (grace commandů je 5 s): SIGTERM dokončí rozběhnuté requesty, runnerům pošle
  `cancel` a runy na runnerech skončí `interrupted`.
- **Proby:** readiness i liveness `GET /healthz` (bez přihlášení: ping DB do 2 s a držený
  leader lock, `200` / `503`). Liveness dejte `initialDelaySeconds` delší než start
  s migracemi. Instance čekající na zámek neposlouchá, takže readiness ji do provozu nepustí.
- **Metriky:** `GET /metrics` (Prometheus text) jen se `SY_METRICS_TOKEN`; scrape posílá
  `Authorization: Bearer <token>`. Bez proměnné vrací `404`.
- **Obraz:** běží jako UID 10001, read-only root FS, zapisuje jen do `/tmp` (emptyDir).

Scrape config:

```yaml
- job_name: switchyard
  metrics_path: /metrics
  authorization:
    type: Bearer
    credentials_file: /etc/prometheus/switchyard-token
  static_configs:
    - targets: ["switchyard.switchyard.svc:8080"]
```

### Instance: testovací https://sy.sc-l.eu, produkční https://switchyard.sc-l.eu

Obě běží na osobním k8s clusteru přes Argo CD a Image Updater:

- **Testovací https://sy.sc-l.eu** sleduje `master`: `release.yml` po zeleném gate publikuje
  `ghcr.io/xmiksay/switchyard:master-<YYYYMMDDHHmmss>` (+ `sha-<short>`) a Image Updater nasadí
  nejnovější `master-…`.
- **Produkční https://switchyard.sc-l.eu** sleduje release tagy `vX.Y.Z` (obraz `X.Y.Z`, Image
  Updater `semver` jen na ně), také přes Argo CD; první release `0.2.0`.
- **Space runner** běží jako služba systemd na vývojářském desktopu
  ([`runners.md`](runners.md), příklad `examples/runner-systemd/`).

Jen server: žádný k8s runner pool (`SY_K8S_*` nenastaveno), commandy a agenti čekají ve frontě
na runner. Obě instance sdílí namespace `switchyard` a nesdílí nic jiného:

| | testovací | produkční |
|---|---|---|
| Application (Helm release, jméno objektů) | `switchyard` | `switchyard-prod` |
| Secret | `switchyard-env` | `switchyard-prod-env` |
| databáze | `switchyard` | `switchyard_prod` |
| OIDC klient (tenant `sourcelab`, oauth.cz) | `switchyard` | `switchyard-prod` |

- **Sourcelab/deploy** (git.sc-l.eu, Argo CD): chart `charts/switchyard` (nesecretní env včetně
  `SY_BASE_URL` a `SY_OIDC_PERMS_CLAIM=roles`, Ingress s HTTP-01 certifikátem, selektory na
  `app.kubernetes.io/instance`), obě Application v `apps/switchyard/switchyard.yaml`, tagy
  v `apps/image-updaters.yaml`.
- **Sourcelab/ansible** (git.sc-l.eu): role `switchyard` (`make services SERVICE=switchyard`) —
  namespace a pro každou instanci Secret (`DATABASE_URL`, `SY_SECRET_KEYS`, `SY_OIDC_ISSUER`,
  `SY_OIDC_CLIENT_ID`, `SY_OIDC_CLIENT_SECRET`) z vaultů; databáze a role na db VPS
  (`make postgres`); OIDC klienti v tenantu `sourcelab` na oauth.cz (role `oauth`).
  Oprávnění jsou app role klienta v claimu `roles`.
- Escrow `SY_SECRET_KEYS` (§3): klíč je ve vaultu ansible repa (`secrets/services.vault.yml`).

**Migrace m0017 (Fáze 12)** odstraní `env_from` z obsahu uložených verzí commandů a agentů, ale
nepřepočítá jejich `versions.hash` ani piny. Databáze, která takovou verzi drží (testovací
instance z doby před Fází 12), dostane při příštím change setu, který se dotkne sousedního
objektu, u schváleného commandu či agenta falešnou přepinovanou pending verzi (a piny bez
instancí, na které ukazoval jen `env_from`). Po nasazení proto databázi buď znovu založte
(`make db-reset` / nová DB), nebo takové pending verze jednou schvalte. Nová databáze se to
netýká.

## 2. Záloha databáze

- Denně `pg_dump -Fc "$DATABASE_URL" > switchyard-$(date +%F).dump`, nebo PITR, pokud ho
  provozovatel Postgresu nabízí. Ponechte aspoň 14 denních záloh.
- Záloha obsahuje všechny definice, verze, runy, stav skriptů, runner tokeny (jen sha256)
  a **secrets jen zapečetěné** (`{kid, nonce, ct}`: credentials autorizací, client secrets
  externích aplikací, refresh tokeny grantů, secrets hooků, `versions.sealed`). Bez klíčů ze
  `SY_SECRET_KEYS` je z nich nikdo nepřečte, ani vy.

## 3. Escrow `SY_SECRET_KEYS`

- Kopii `SY_SECRET_KEYS` držte **mimo cluster**: ve správci hesel týmu nebo offline (tištěná
  kopie v trezoru). Záloha databáze bez klíče je k ničemu.
- **Rotace:** nový klíč dejte na první místo v `SY_SECRET_KEYS` (starý nechte za ním), restart,
  `switchyard secrets rotate` (přešifruje vše na aktivní klíč), `switchyard secrets status`
  (žádná hodnota pod starým `kid`).
- **Starý klíč smí zmizet z escrow až tehdy, kdy už neexistuje žádná záloha zašifrovaná pod
  ním** (tedy po uplynutí retence záloh od rotace). Z `SY_SECRET_KEYS` běžící instance ho
  odeberte hned po `secrets status`.

## 4. Restore drill (čtvrtletně)

1. Založte prázdnou databázi a obnovte do ní zálohu: `pg_restore -d "$NEW_URL" switchyard.dump`.
2. Spusťte switchyard proti nové DB se **stejnými** `SY_SECRET_KEYS` (z escrow).
3. `switchyard secrets status`: žádný neznámý `kid`.
4. Přihlaste se, projděte seznam definic a Changes, spusťte testovací běh jednoho api_callu
   a připojte runner. Runner tokeny jsou v DB (sha256), takže po restore platí.
5. Runy, které v okamžiku zálohy běžely, skončí `interrupted` (server je při startu ukončí).
6. Zapište datum, délku a nálezy drillu.

## 5. Ztráta klíče

Bez klíče nejdou otevřít zapečetěné hodnoty pod jeho `kid`. Všechno ostatní funguje. Znovu
zadat je potřeba:

- credentials autorizací `token` a client secrets externích aplikací (admin v UI),
- secrets hooků (`PUT /api/hooks/{slug}/secret`; pak i u odesílatele webhooku),
- granty session a MCP: uživatelé se přihlásí znovu, MCP klienti projdou OAuth znovu,
- secrets ve čekajících draftech (`versions.sealed`): draft uložte znovu.

## 6. Metriky a alerty

| Metrika | Alert |
|---|---|
| `switchyard_leader` | `== 0` déle než 1 min (nebo chybějící scrape): žádná instance neobsluhuje |
| `switchyard_sweep_errors_total{sweep}` | `increase(...[15m]) > 0`: smyčka (retence, runy, runnery, hooky, plány, `k8s` reconcile) selhává |
| `switchyard_hook_deliveries_pending` | blízko `max_pending` hooku: dispatcher nestíhá nebo cíl padá |
| `switchyard_runner_queue` | roste a `switchyard_runners_connected == 0`: chybí runner |
| `switchyard_runs_active{status}` | dlouhodobě vysoké `queued`: málo kapacity runnerů |
| `switchyard_build_info` | informativní (verze a commit) |
| `switchyard_k8s_start_failures_total{reason}` | `increase(...[15m]) > 0`: Joby nestartují (`forbidden` = RBAC, `pod` = image nebo pod, `timeout`, `api`) |
| `switchyard_k8s_jobs` | trvale na `SY_K8S_CAPACITY` a roste `switchyard_runner_queue`: málo kapacity poolu |

## 7. k8s Job runner (Fáze 9)

Definice s `runner.image` běží v k8s Jobu ([`runners.md`](runners.md#k8s-job-fáze-9)). Manifesty
v [`examples/k8s/`](../examples/k8s/):

- **Namespace** (`namespace.yaml`): Joby běží ve **vyhrazeném** `switchyard-jobs` s Pod Security
  `restricted`. Kdo smí v namespace zakládat pody, přečte tam každý Secret: nedávejte do něj nic
  jiného než Joby, jejich token Secrets a Claude Secret.
- **RBAC** (`rbac.yaml`): Role v `switchyard-jobs` pro SA `switchyard` serveru — `batch/jobs`
  `create, delete, get, list`; `secrets` jen `create`; `pods` `get, list`. Žádné `watch`,
  `pods/exec`, `pods/log`, čtení Secrets ani ClusterRole. Pod serveru potřebuje svůj SA token
  (`automountServiceAccountToken: true`); server ho čte při každém volání (rotace). SA podů
  `switchyard-job` nemá žádný binding ani token.
- **NetworkPolicy** (`networkpolicy.yaml`): do podů nic; z nich DNS, server (WebSocket a MCP
  agenta) a 443 ven mimo privátní rozsahy a `169.254.0.0/16`. Upravte labely serveru a CIDR
  clusteru.
- **Claude** (`claude-secret.example.yaml`): Secret s `ANTHROPIC_API_KEY` nebo
  `CLAUDE_CODE_OAUTH_TOKEN` založí provozovatel `kubectl create secret`, jméno do
  `SY_K8S_CLAUDE_SECRET`. switchyard ho nečte, jen ho jmenuje v agentních Jobech.
- **Env serveru:** `SY_K8S_NAMESPACE=switchyard-jobs` (zapíná pool), `SY_K8S_CAPACITY`,
  `SY_K8S_CPU`/`_MEMORY`/`_EPHEMERAL_STORAGE`, `SY_K8S_START_TIMEOUT_SECS`,
  `SY_K8S_RUNNER_IMAGE` (výchozí `ghcr.io/xmiksay/switchyard-runner:<verze serveru>`),
  `SY_K8S_SERVER_URL` (výchozí `SY_BASE_URL`; opt-in `http://switchyard.switchyard.svc:8080`, pak
  leasy s credentials tečou clusterem nešifrovaně a chrání je NetworkPolicy),
  `SY_K8S_IMAGE_PULL_SECRETS`, `SY_K8S_JOB_SERVICE_ACCOUNT`, mimo cluster
  `SY_K8S_API_URL`/`_TOKEN_FILE`/`_CA_FILE`. URL v `SY_BASE_URL`, `SY_OIDC_ISSUER`,
  `SY_RUNNER_SERVER`, `SY_K8S_SERVER_URL` a `SY_K8S_API_URL` nesmí obsahovat `@` (tedy ani `user:password@`; logují
  se) — start ji odmítne.
- **Jediná instance:** Joby spravuje leader. Restart ukončí runy na podech `interrupted` a
  reconcile nového leadera smaže jejich Joby (do 60 s).
- **Ruční test** (Rozhodnutí 9, není v CI): `make test-kind` (potřebuje `kind`, `kubectl`,
  `docker`, `TEST_DATABASE_URL`) založí cluster `sy-test`, nahraje `switchyard-runner:dev`,
  aplikuje manifesty a spustí `k8s_kind` testy; na konci ověří, že nezůstal Job ani Secret.

## 8. Forge agent (Fáze 10)

Forge agenta tvoří plugin `github` nebo `gitlab` (stavební kameny) a vzorový pack
[`examples/forge/`](../examples/forge/) (agent `forge-*-coder`, skill `forge-reply`, handler
`forge-*-handler`; [Rozhodnutí 10](roadmap_done.md#rozhodnutí-10)). Agent odpovídá komentářem,
nepushuje. **Z `agent` se nic nemigruje ani nepřepíná:** `agent` už neběží, hooky a webhooky
se zakládají nově.

1. **Instalace:** Pluginy → `github` / `gitlab` (u GitLabu `base_url`), token (GitHub:
   fine-grained PAT jen na vybraná repa, Issues + Pull requests read/write, Contents read;
   GitLab: `api` + `read_repository`), schválit v Changes. Runner s labelem z agenta (výchozí
   `claude`) s přihlášeným Claude CLI ([`runners.md`](runners.md)).
2. **Import vzoru:** `switchyard import --space examples/forge/<forge>-agent.pack.yaml` (nebo
   import packu v UI). Před schválením upravit v handleru `BOT` (účet, za který switchyard
   komentuje) a `TRIGGER_LABEL`, u agenta runner, model, rozpočty, prompt; u GitLabu origin URL
   checkoutu na vlastní GitLab (musí být origin instance `gitlab`). Schválit.
3. **Hook:** `github-events` / `gitlab-events` → cíl handler, `limits.max_concurrent: 1`, secret,
   zapnout. Ve forge přidat webhook na URL hooku se secretem (GitHub: Issues, Issue comments,
   Pull requests, Pull request reviews; GitLab: issues, comments, merge requests).
4. **Ověření:** na testovacím issue (přiřazení botovi, zmínka `@bot`) přijde komentář a session
   je v UI (Agents → session). Vypnutí: hook `enabled: false`.

**Přijaté riziko:** agent smí komentovat kdekoli, kam token dosáhne. Proto token jen na
vybraná repa. Co agenta spustí, rozhoduje mapování v handleru, ne autor události; vlastní bot je
ignorován (ochrana proti smyčce), dedupe hooku řeší opakované doručení.

## 9. Upgrade na deklarovaný přístup (#52)

Migrace m0018 dá každému existujícímu skriptu i commandu `access: write` (nic se nepovyšuje
samo — `read` je tvrzení autora, které schvaluje approver). Endpoint se stropem `read`, který
uvádí skript (nebo command), proto po upgradu **neprojde plánem a jeho tooly se neservírují**,
dokud se neopraví. Ostatní změny to neblokuje: uložení i schválení odmítá jen problémy, které
změna přináší ([Rozhodnutí #52](approvals.md#deklarovaný-přístup-52)), takže rozbité endpointy
jde opravovat po jednom.

1. **Najít rozbité endpointy:** server je při startu vypíše do logu (`WARN … space definition
   does not check; fix it in a change set`, jedna řádka na problém, např. `endpoint "x": endpoint
   "x" lists script "y", which is declared write; …`). V UI je ukáže náhled plánu endpointu
   (Endpoints → endpoint → plán, chyba `above_ceiling`); přes API `GET
   /api/endpoints/{slug}/plan`.
2. **Opravit každý:** skript, který jen čte, dostane `access: read` (approver ověří zdroj — skript
   `read` nesmí volat metodu, command ani tool `write` ani agenta; runtime to odmítne
   `not_declared`), nebo endpoint dostane `write_ceiling: write`, pokud má opravdu zapisovat.
   Schválit v Changes. Osobní endpointy opravuje jejich vlastník stejně (bez schválení).
3. **Ověřit:** po restartu už log žádné `space definition does not check` nemá.

Endpoint se stropem `read`, který vnořuje jiný endpoint, už jeho tooly `write` neukazuje; má-li
na takový tool alias, neprojde plánem (`UnknownAliasTarget`), dokud se alias neodstraní nebo
se strop nezvýší na `write`.

Sdílené packy z doby před #52 se stejného důvodu neimportují, dokud jejich skripty pod endpointy
`read` nedostanou `access: read` (pack formát zůstává 2).

## 10. Upgrade na protokol runneru v4 (#51)

Run commandu a agenta ukazuje své vstupy (`GET /api/runs/{id}` → `inputs`: vyrenderovaný prompt
nebo skript, prostředí s tajemstvími jako `***`, setup s checkoutovaným commitem, dosah agenta).
Commit hlásí runner novým rámcem `setup`, proto se protokol runneru zvedl na **v4**
([`runners.md`](runners.md#protokol-v5); od #65 v5, viz sekce 18).

1. **Runnery upgradovat spolu se serverem.** Runner postavený před touto změnou (protokol v3) se k serveru v4
   nepřipojí (`protocol_unsupported` v logu runneru, server ho nevidí jako připojený); jeho
   commandy a agenti čekají ve frontě, dokud nepřijde runner v4, nebo skončí `expired`. Daemony
   na PC a VPS aktualizovat na stejnou verzi jako server; k8s pool bere runner z
   `SY_K8S_RUNNER_IMAGE` (výchozí `ghcr.io/xmiksay/switchyard-runner:<verze serveru>`, tedy sám
   sedí) — přepsaný pin zvednout taky.
2. **Migrace m0019** přidá sloupec `runs.inputs` (bez dat). Runy z doby před upgradem mají
   `inputs: null`; jejich definice zůstává v `definition_snapshot`.

## 11. Přihlášení Claude CLI na runneru (#49)

**Upgrade na verzi s #49: nejdřív daemony runnerů, pak server** — důvod
v posledním odstavci této sekce.

Agent běží jako `claude` na runneru; přihlášení je věc provozovatele ([`runners.md`](runners.md#daemon)).
Daemon dá CLI `CLAUDE_CONFIG_DIR` = `SY_RUNNER_CLAUDE_CONFIG_DIR` a CLI v něm hledá
`.claude.json` (konfigurace) a `.credentials.json` (přihlášení).

1. **Přihlásit se stejnou proměnnou**, jako uživatel daemonu (cesta z unitu / `env`):
   `sudo -u switchyard-runner -H env CLAUDE_CONFIG_DIR=/var/lib/switchyard-runner/.claude claude login`.
   Bez `CLAUDE_CONFIG_DIR` zapíše CLI `~/.claude.json`, který run nikdy nečte.
2. **Ověřit:** `sudo -u switchyard-runner -H env CLAUDE_CONFIG_DIR=… claude doctor`; soubor
   `$CLAUDE_CONFIG_DIR/.claude.json` musí existovat (s přihlášením přes proměnnou ho CLI
   vytvoří až první run). Po restartu daemonu nesmí log obsahovat varování `runner: …` o CLI
   (`agent CLI …`, `SY_RUNNER_CLAUDE … not found` / `… is not executable` / `… is a directory,
   not the CLI` / `… cannot be read: <druh chyby>` — vše `… — agent runs will fail`,
   `SY_RUNNER_CLAUDE_CONFIG_DIR … is not a directory`, `… cannot be read: <druh chyby>`; startovní kontrola jen existence souborů a proměnných `ANTHROPIC_API_KEY` /
   `ANTHROPIC_AUTH_TOKEN` / `CLAUDE_CODE_OAUTH_TOKEN`, `.credentials.json` jen na Linuxu —
   na macOS je login v Keychainu; start neblokuje).
3. **Chybějící `.claude.json`** (stderr runu: `Claude configuration file not found at:
   <home>/.claude/.claude.json`, `A backup file exists at: <home>/.claude/backups/.claude.json.backup.<ts>`):
   jako uživatel daemonu zkopírovat nejnovější zálohu
   (`ls $CLAUDE_CONFIG_DIR/backups/.claude.json.backup.* | sort | tail -1` — nejnovější podle
   časové značky v názvu, stejně jako ji jmenuje varování daemonu) na
   `$CLAUDE_CONFIG_DIR/.claude.json` (`0600`), nebo se přihlásit znovu podle bodu 1. Proběhl-li
   login bez proměnné, stačí zkopírovat `~/.claude.json` (a `~/.claude/.credentials.json`)
   uživatele daemonu do `$CLAUDE_CONFIG_DIR` — varování daemonu přesný `cp` jmenuje. Run sám
   projde i bez něj, jen každý hlásí varování.

Od #49 workspace agenta nemá `.claude/settings.json`: pravidla nástrojů jdou jen jako flagy
CLI (`--allowedTools`, `--disallowedTools`, `--permission-mode`), takže zmizí i varování
`Ignoring … permissions.allow entries from .claude/settings.json: this workspace has not been
trusted`. Runner navíc před každým spuštěním CLI **smaže** `ws/.claude/settings.json`
(zasazený setup krokem, repem nebo dřívějším runem session), protože `--setting-sources
project` by jeho `hooks`/`env`/`apiKeyHelper`/permissions načetl do procesu s přihlášením
provozovatele; `settings.local.json` (zdroj `local`, který CLI nedostane) maže jako obranu do
hloubky. Platí to i pro pokračování session (`--resume`): starý workspace
`{workdir}/sessions/{id}/ws` ze starší verze ještě `settings.json` od serveru má a nová verze
runneru ho při pokračování smaže. Je-li `ws/.claude` symlink, runner ho nemění: odkaz uvnitř
workspace použije, odkaz ven run ukončí `setup_failed` (#60, [`agents.md`](agents.md#workspace)). Není to sandbox pro repo checkoutnuté do kořene
workspace (jeho `.claude/agents`, `skills`, `commands` CLI načte dál) — checkoutovat do
podadresáře ([`agents.md`](agents.md#setup)).

**Pořadí upgradu: nejdřív všechny runnery, pak server.** Protokol se nemění, ale smíšené
verze nejsou rovnocenné. **Starý server + nový runner** je v pořádku: server dál posílá
`.claude/settings.json` v `files`, runner ho nezapíše (jeho pravidla nesou flagy), zasazený
soubor smaže a run proběhne. **Nový server + starý runner** ochranu ztrácí: starý runner
zapisoval serverový `settings.json` až po setupu, a tím zasazený soubor přepsal; nový server
žádný nepošle a starý runner nic nemaže, takže `ws/.claude/settings.json` zasazený setup
krokem nebo checkoutem do `.` zůstane a CLI ho načte i s `hooks`/`env`/`apiKeyHelper` v procesu
s přihlášením provozovatele (pokračující session navíc čtou svůj starý `settings.json`).
Server proto nasaď až ve chvíli, kdy všechny daemony běží v této verzi (k8s Joby berou runner
z `SY_K8S_RUNNER_IMAGE`, výchozí verze serveru; je-li nastavený napevno, zvednout ho předem).

## 12. Upgrade na sklad tagů (#53)

**Migrace m0020 přesune každý existující název tagu do globálního skladu tagů** (`tags`), který
čte každý `member` (`GET /api/tags`, MCP `tag.list`) — **i názvy tagů, které nesl jen něčí osobní
api_call nebo skript**. Před #53 byl tag jen řetězec u objektu; po upgradu je jeho slug, jméno a
popis viditelný všem. Pokud osobní tagy mohly nést něco citlivého (jméno zákazníka, interní
kódové označení), projdi po upgradu sklad (Tags v UI) a takový tag přejmenuj nebo smaž (`admin`;
smazání nic neblokuje, objekty ho prostě přestanou nést).

Migrace m0021 jen rozšíří tagování o pluginy a proměnné scope (bez dat). Obsah dřívějších verzí
api_callů a skriptů se nepřepisuje (`tags: []` v nich zůstane, hash sedí); porovnání „je obsah
beze změny" pole ignoruje, takže opětovné uložení, `make seed`, `import --space` ani přeaplikování
pluginu po upgradu nevytvoří novou čekající verzi ([Tagy (#53)](approvals.md#tagy-53)).

## 13. Upgrade OAuth tokenového endpointu (#73)

**`POST /oauth/token` nově vyžaduje `client_id` u obou grantů** (`authorization_code` i
`refresh_token`) a odmítne cizí: chybějící je `400 invalid_request`, cizí `400 invalid_grant`.
Všichni klienti jsou veřejní (DCR, `token_endpoint_auth_method: none`) a MCP klienti `client_id`
posílají podle specifikace; klient, který ho vynechával, se musí přihlásit znovu. Migrace m0022
jen přidá `oauth_codes.family_id` (bez dat): kód i refresh token se vyměňují právě jednou, opakované
předložení použitého kódu zneplatní tokeny, které z něj vznikly.

## 14. Upgrade na sekci Errors (#67)

**Migrace m0025 staví obyčejné (ne `CONCURRENTLY`) částečné indexy nad `runs`,
`schedule_firings` a `hook_deliveries`**: po dobu stavby indexu jsou zápisy do té tabulky
zablokované. Na malé databázi je to okamžik; na velké tabulce `runs` počítej s krátkou pauzou
zápisů běhů během upgradu (spouštěj ho mimo špičku, nebo předtím promaž staré běhy retencí).

**Migrace m0028 (#88) přestaví indexy `ix_runs_failed` a `ix_hook_deliveries_failed`** na
výraz „kdy selhal“ (`COALESCE(finished_at, …)`) — opět obyčejně, ne `CONCURRENTLY`, takže platí
totéž co pro m0025: krátká pauza zápisů do `runs` a `hook_deliveries`, velkou databázi
upgraduj mimo špičku. Migrace m0029 jen přidá dva nullable sloupce do `runners`.

## 15. Upgrade na mazání vrstev stavu draftů (#85)

**Migrace m0026 vrstvy stavu draftů uklidí jen jednou**: smaže řádky vrstev verzí, které už
nečekají, a vrstev verzí bez autora, do kterých zapsal draft běh (smazaný autor) a do kterých
po startu posledního draft běhu nezapsal přes `/api/state` nikdo, kdo ještě existuje (žádný
novější řádek `state_changes` existujícího uživatele; vlastní zápisy smazaného autora vrstvu
nedrží). Vrstva draftu bez autora z CLI (`make seed`, `import --space`, plugin) zůstane;
zůstane i vrstva draftu, který po draft běhu autora převzal návrh z CLI a do jehož (převzetím
vyprázdněné) vrstvy pak zapsal admin. Zůstane také vrstva smazaného autora, do které psal jen
přes `/api/state`, jejíž draft běhy už smazala retence, nebo do které po posledním běhu zapsal
admin (autorovy položky pak zůstanou vedle adminových) — ta zmizí s rozhodnutím o draftu.
Migrace běží jednou a pro každou čekající verzi bez autora může projít `runs` (sloupec
`runs.state_layer` nemá index) — na velké tabulce `runs` počítej s delším startem.

Během rolling deploye zápis do rozhodnuté vrstvy odmítá už i stará verze z `master`; mezera je
jinde: starý pod, který smaže uživatele až po doběhnutí m0026, vrstvy jeho draftů nesmaže
(neumí to) a ty zůstanou až do rozhodnutí o draftu. Mazání uživatelů během deploye odlož.

## 16. Upgrade na zpevnění OAuth tokenů (#76)

**Migrace m0027 staví index `ix_oauth_tokens_family` obyčejně, ne `CONCURRENTLY`**: po dobu
stavby jsou zápisy do `oauth_tokens` zablokované (výměny kódů a refresh tokenů počkají). Na
malé tabulce je to okamžik; velkou tabulku upgraduj mimo špičku.

**První průchod retence po upgradu smaže historické mrtvé rodiny tokenů** — všechny, jejichž
žádný token nebyl použitelný déle než `SY_RETENTION_DAYS` (dřív se nemazaly vůbec). Maže po
dávkách celých rodin (`OauthStore::purge_dead_families`), takže velký backlog nedrží jednu
dlouhou transakci, jen první průchod potrvá déle. Hned po upgradu také skončí MCP granty, jejichž
rodina je za absolutní životností 30 dní, i když klient přestal obnovovat a refresh řádek by
ještě platil; klient se přihlásí znovu.

## 17. Upgrade na indexy viditelnosti běhů (#80)

**Migrace m0030 staví dva částečné indexy nad `runs` obyčejně, ne `CONCURRENTLY`**
(`ix_runs_agent_owner_created_at`, `ix_runs_initiator_token_created_at`): po dobu stavby jsou
zápisy běhů zablokované, platí totéž co pro m0025 — na velké tabulce `runs` krátká pauza,
upgraduj mimo špičku. Indexy drží jen řádky s `agent_owner_id` / `initiator_token_id`, takže
stavba čte celou tabulku, ale zapisuje málo. Díky nim seznam běhů a jeho `total` pro člena
i space token čtou indexy místo celé tabulky — pro člena jen bez claimů, které viditelnost
rozšiřují (`endpoint.<slug>.review`, `agent.<slug>.read|write`, review triggerů): ty indexy
nemají a takový člen dál čte celou tabulku; `total` zůstává přesný `COUNT(*)`.

**Admin (`RunVisibility::All`) m0030 nepomůže**: jeho viditelnost nemá žádný predikát, takže
`total` seznamu běhů (přesný `COUNT(*)`) i hodnoty facetu `endpoint`
(`GET /api/facets/runs/endpoint`, `list.facets`; `RunStore::endpoint_counts`, `GROUP BY
endpoint_slug` pod týmž `WHERE`) čtou celou tabulku `runs` — bez dalších filtrů úměrně jejímu
počtu řádků, který drží `SY_RETENTION_DAYS`. SPA si hodnoty facetu načítá s každou změnou
filtru a s každým obnovením, ne při stránkování ani řazení.

## 18. Upgrade na paměť agentů (#65)

**Protokol runneru se zvedl na v5** (rámce `memory` a `memory_ack`, paměť v leasu agenta;
[`runners.md`](runners.md#protokol-v5)). Runnery upgradovat spolu se serverem jako u v4
(sekce 10): daemon v4 se k serveru v5 nepřipojí (`protocol_unsupported`, v Errors sekci
`protocol_refused` s radou „upgrade the runner“) a jeho commandy a agenti čekají ve frontě nebo
skončí `expired`; k8s pool bere runner z `SY_K8S_RUNNER_IMAGE` (výchozí verze serveru, přepsaný pin
zvednout).

**Migrace m0031** přidá tabulky `agent_memory_files` a `agent_memory_changes` a trigger
`tg_agents_forget_memory` na `agents` (smazání agenta smaže jeho živou paměť) — bez přenosu dat,
žádný existující řádek se nemění. Paměť je u každého agenta zapnutá s výchozími limity (10
souborů, 128 KiB); vypíná ji `memory: {max_files: 0}` v definici (u space agenta schválená
změna). Potvrzené změny paměti maže retence po `SY_RETENTION_DAYS`, nepřečtené zůstávají, dokud
je někdo s `agent.<slug>.write` (nebo `admin`) nepotvrdí.
