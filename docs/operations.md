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

### Nasazení https://sy.sc-l.eu

Živá instance na osobním k8s clusteru sleduje `master`: `release.yml` po zeleném gate publikuje
`ghcr.io/xmiksay/switchyard:master-<YYYYMMDDHHmmss>` (+ `sha-<short>`) a Argo CD Image Updater
nasadí nejnovější `master-…`. Jen server: žádný k8s runner pool (`SY_K8S_*` nenastaveno), commandy
a agenti čekají ve frontě na runner.

- **Sourcelab/deploy** (git.sc-l.eu, Argo CD): chart `charts/switchyard` (nesecretní env včetně
  `SY_BASE_URL` a `SY_OIDC_PERMS_CLAIM=roles`, Ingress s HTTP-01 certifikátem), Application
  `apps/switchyard/switchyard.yaml` (namespace `switchyard`), tagy v `apps/image-updaters.yaml`.
- **Sourcelab/ansible** (git.sc-l.eu): role `switchyard` (`make services SERVICE=switchyard`) —
  namespace a Secret `switchyard-env` (`DATABASE_URL`, `SY_SECRET_KEYS`, `SY_OIDC_ISSUER`,
  `SY_OIDC_CLIENT_ID`, `SY_OIDC_CLIENT_SECRET`) z vaultů; databáze a role `switchyard` na db VPS
  (`make dbhosts`); OIDC klient `switchyard` v tenantu `sourcelab` na oauth.cz (role `oauth`).
  Oprávnění jsou app role klienta v claimu `roles`.
- Escrow `SY_SECRET_KEYS` (§3): klíč je ve vaultu ansible repa (`secrets/services.vault.yml`).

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
  `SY_K8S_API_URL`/`_TOKEN_FILE`/`_CA_FILE`.
- **Jediná instance:** Joby spravuje leader. Restart ukončí runy na podech `interrupted` a
  reconcile nového leadera smaže jejich Joby (do 60 s).
- **Ruční test** (Rozhodnutí 9, není v CI): `make test-kind` (potřebuje `kind`, `kubectl`,
  `docker`, `TEST_DATABASE_URL`) založí cluster `sy-test`, nahraje `switchyard-runner:dev`,
  aplikuje manifesty a spustí `k8s_kind` testy; na konci ověří, že nezůstal Job ani Secret.

## 8. Přechod z `agent` (Fáze 10)

Náhradu tvoří plugin `github` nebo `gitlab` (stavební kameny) a vzorový pack
[`examples/forge/`](../examples/forge/) (agent `forge-*-coder`, skill `forge-reply`, handler
`forge-*-handler`; [Rozhodnutí 10](roadmap_done.md#rozhodnutí-10)). Agent odpovídá komentářem,
nepushuje.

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
4. **Souběh s `agent`:** oba webhooky mohou na repu běžet zároveň, pokud se jejich spouštěče
   neprotínají — switchyard s jiným botem nebo labelem (`TRIGGER_LABEL`) než `agent`. Ověřit na
   testovacím issue (přiřazení botovi, zmínka `@bot`), že přijde komentář a session je v UI
   (Agents → session).
5. **Přepnutí:** v handleru nastavit spouštěče, které dřív obsluhoval `agent` (přiřazení,
   label, zmínka), smazat webhook `agent` na repech, vypnout jeho automatickou registraci
   webhooků (`PUBLIC_BASE_URL` v jeho env) a zastavit a zakázat jeho systemd unit. Jeho DB se
   nemigruje.
6. **Návrat zpět:** vypnout hook switchyardu (`enabled: false`), znovu zapnout unit `agent` s
   `PUBLIC_BASE_URL` (webhooky si zaregistruje), případně ručně vrátit jeho webhook.

**Přijaté riziko:** agent smí komentovat kdekoli, kam token dosáhne. Proto token jen na
vybraná repa. Co agenta spustí, rozhoduje mapování v handleru, ne autor události; vlastní bot je
ignorován (ochrana proti smyčce), dedupe hooku řeší opakované doručení.
