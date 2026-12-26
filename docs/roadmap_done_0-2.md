# switchyard — hotové fáze 0–2

Fáze 0–2 [`roadmap.md`](roadmap.md) se zadáním a kritérii *Hotovo*, jak byly splněné. Další hotové
fáze jsou v [`roadmap_done.md`](roadmap_done.md).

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
