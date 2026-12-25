# switchyard — runnery

Část [`design.md`](design.md) §7 (cílový stav; první fáze, commandy na serveru, je popsaná
tam). Pořadí v [`roadmap.md`](roadmap.md) (Fáze 6 a 9).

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
