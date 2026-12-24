# switchyard — identita, instance a práva

Část návrhu ([`design.md`](design.md)) o tom, **kdo** co volá a **jakým tokenem**.
Cíl: switchyard volá downstream systémy (API, git, externí MCP) jako konkrétní uživatel,
ne sdíleným tokenem. Downstream systém uplatní práva toho uživatele a audit na obou stranách
ukáže skutečnou osobu.

---

## 1. Definice, instance, běh

| Vrstva | Co to je | Příklad |
|---|---|---|
| **Definice** | *co*, bez auth. Ukládá se, edituje a sdílí, **nikdy neobsahuje token**. | externí aplikace `f13-entra`, služba/API `crm`, repozitář `app`, externí MCP `graph` |
| **Autorizace** | *jak* se prokázat: OBO, token exchange, client credentials, app installation, OAuth, token | `f13-entra:obo`, `f13-entra:app`, `alice:crm-pat` |
| **Instance** | **služba + autorizace** (+ scope), uložená, s vlastními právy | `crm_obo` (crm přes OBO), `crm_app` (crm přes client credentials), `crm_token` |
| **Běh** | konkrétní spuštění s identitou a tokeny mintovanými až teď | `crm_obo.get` volaný Alicí v 10:32 |

```
Externí aplikace (definice)        f13-entra: issuer, client_id, secret/cert
        ▼
Autorizace                         f13-entra:obo          delegovaná, bez uloženého tokenu
                                   f13-entra:app          client credentials
                                   github-app:install     GitHub App installation
                                   alice:crm-pat          osobní token s expirací
        ▼  použije se v
Instance API / MCP / repozitáře    crm_obo  = crm + f13-entra:obo + scope api://crm/.default
                                   crm_app   = crm + f13-entra:app + scope api://crm/.default
                                   graph_app = graph + f13-entra:app + scope Mail.Read (pro agenty)
                                   app_repo_bot = repo + github-app:install
        ▼
Běh                                volání s krátkodobým tokenem
```

- Jedna autorizace slouží libovolnému počtu instancí API, MCP a repozitářů.
- **Každá space věc se schvaluje** (definice, autorizace, instance API/MCP/repozitáře,
  balíček). Nová věc je **draft** a volat jde jen schválená. Úprava schválené věci vytvoří
  **čekající verzi** a **schválená verze běží dál**, dokud se nová neschválí (sekce 7,
  Verze). Hash schválení
  instance pokrývá i celou její definici (origin, path prefix, hlavičky, `owner/name`,
  allowlist tools…). Změna definice tedy vytvoří čekající verze všech instancí nad ní a všech
  balíčků, které je používají. Bez toho by editor definice přesměroval tokeny volajících.
- **Scope / resource patří na instanci API/MCP**, protože OBO token se mintuje pro konkrétní
  cílový resource. Výjimka: osobní token (PAT) má scope zapečený.
- Endpoint, agent i skript odkazují na **instance**, nikdy na definici. Identita je tak vždy
  pevně daná spotřebitelem a nikdy ji nevolí volající ani model.
- Běh při startu **zmrazí snapshot** použitých definic a instancí, nese **iniciátora**
  (uživatel / hook / systémový token) a **delegaci** (odkaz na grant, nikdy token, sekce 4) a
  tokeny **mintuje až při použití**.

### Směr volání a delegace

- **Space → osobní: nikdy.** Space objekty (balíčky, endpointy, hooky, crony) nevolají nic
  z osobního prostoru uživatele.
- **Osobní → space: ano.** Uživatel má tři cesty:
  1. **Vlastní definice** v osobním prostoru.
  2. **Hotový endpoint:** jeho skript nebo osobní endpoint zavolá space endpoint, na který
     má `call`. Platí právo, limity a audit volaného endpointu.
  3. **Space definice s vlastní autorizací:** nad space definicí služby (čitelnou pro každého
     `member`) si založí **osobní instanci** se svou autorizací (např. PAT) a volá ji.
     K tomu žádné právo nepotřebuje, cílová služba uplatní práva jeho tokenu. Osobní instance
     sleduje poslední schválenou verzi space definice.
- **Delegovaná instance (OBO / token exchange) jede vždy na tokenu toho, kdo běh spustil.** Platí pro přímé volání
  toolu z UI nebo MCP, pro space balíček zavolaný uživatelem i pro osobní rutinu. Za jiného
  uživatele nevolá nikdo, ani `admin`.
- **Space hook a cron delegaci nemají**, takže delegované instance v nich skončí
  `no_user_assertion`. Statická kontrola to ohlásí už při uložení.
- **Osobní hook a cron** mají dvě cesty, jak dosáhnout na API jako uživatel (sekce 4):
  - **uložený grant:** delegace z refresh tokenu login IdP, který si uživatel výslovně
    povolil pro své triggery,
  - **osobní token:** osobní instance nad stejnou službou (`cyberscore_token` s PAT nebo API
    klíčem), pokud ho služba umí.
- Riziko, že autor space balíčku zneužije delegaci volajícího, kryje přijaté pravidlo
  „schvalovatelé jsou důvěryhodní“.

### Příklad: CyberScore

```
Definice      cyberscore            služba (CyberScore API), schválená ve space
Autorizace    f13-entra:obo         OBO vůči login IdP (Entra F13)
Instance      cyberscore_obo       cyberscore + f13-entra:obo + scope api://cyberscore/.default
Endpoint      /mcp/cyberscore       vystaví api_calls a balíčky nad cyberscore_obo jako tools

uživatel ──přihlášení do MCP přes Entra (T0, aud=switchyard)──► /mcp/cyberscore
              tool "assessments-list" ──► T1 = OBO(T0, cyberscore) ──► CyberScore API
                                          (práva uživatele v CyberScore, audit na obou stranách)

osobní rutina uživatele (skript nad cyberscore_obo) ──► stejně, na jeho tokenu
```

---

## 2. Vstup do systému

| Způsob | Co přinese | Delegace |
|---|---|---|
| OIDC login do UI | session cookie | grant vázaný na session (refresh token login IdP, šifrovaně) |
| MCP přes vlastní AS | OAuth token switchyardu | grant vázaný na MCP grant (refresh token z consentu) |
| MCP / API s tokenem login IdP | JWT od login IdP, `aud` = switchyard | jen ten token, **krátká instance** |
| **systémový token** | token vydaný switchyardem s životností | žádná, jen nedelegované autorizace |
| webhook, cron | podpis hooku / plán | space: žádná; osobní: trigger grant vlastníka, pokud ho povolil |

**Systémový token** (`access_token`, nahrazuje dnešní service token) vydává switchyard
uživateli nebo space. Má životnost, popis a omezení na endpointy. Uživatelský token má
práva ⊆ snapshot vydavatele (průnik při každém použití). **Space token** vydává `admin`
s výslovným seznamem endpointů, bez snapshotu. Slouží automatizacím a dlouhým běhům, kde IdP token nestačí. V DB je jen
sha256, hodnota se ukáže jednou.

Pokud přijde token login IdP přímo, switchyard je resource server: ověří podpis (JWKS),
`iss`, `tid`, `aud`, `exp`, že jde o access token (ne ID token) a že klient (`azp`/`appid`)
je v `SY_OIDC_ALLOWED_CLIENTS`. Uživatele najde podle `(iss, sub)`. Neznámý subjekt → 401,
účet vzniká jen loginem. Kontrola `user disable` platí pro všechny vstupy na jednom místě.
Práva čte přímo z claimu tokenu.
Protected resource metadata (`/.well-known/oauth-protected-resource`) uvádí jako
authorization server vlastní AS i login IdP.

### Delegace přes vlastní OAuth server (návrh k potvrzení)

Switchyard app registrace v IdP vystavuje scope `api://switchyard/access` a je důvěrný klient.

1. **Login do UI:** OIDC authorization code se scopes `openid profile email offline_access
   api://switchyard/access`. Switchyard uloží šifrovaně refresh token jako **grant session**.
   Z něj při OBO mintuje access token s `aud=switchyard` a ten vymění za downstream token.
2. **MCP klient přes vlastní AS:** consent obrazovka vyžaduje přihlášení. Při udělení
   souhlasu udělá switchyard **vlastní kolo OIDC** vůči IdP (s `prompt=none`, pokud má
   uživatel v IdP session, jinak interaktivně) a získá **samostatný refresh token**, uložený
   jako **grant MCP**. Nekopíruje refresh token session, protože IdP s rotací refresh tokenů
   by kopie navzájem zneplatnil.
3. **Volání toolu:** OAuth token vlastního AS → MCP grant → čerstvý T0 z jeho refresh tokenu →
   OBO / token exchange pro delegovanou instanci.
4. **Obnova claimu:** při každém obnovení refresh tokenu (session, MCP grant, trigger grant)
   switchyard přečte aktuální role z IdP tokenu a aktualizuje snapshot práv. Běžný uživatel,
   který používá jen MCP a do UI se nepřihlásí, tak práva neztratí.
5. **Konec:** revoke MCP grantu v UI smaže jeho refresh token. Selhání obnovy v IdP (zrušení,
   Conditional Access, expirace) ukončí delegaci (`delegation_expired`) a MCP klient dostane
   401 s výzvou k novému přihlášení.

---

## 3. Externí aplikace a jejich instance

### Externí aplikace (definice)

App registrace v IdP nebo forge. Obsahuje issuer (OIDC discovery) nebo typ forge, `client_id`,
autentizaci klienta (`secret` / `private_key_jwt` / `federated` = k8s workload identity vůči
Entra / GitHub App private key) a povolené toky. Patří space nebo uživateli. **`federated`**
(a cokoli dalšího, co se opírá o identitu procesu serveru) smí mít jen space externí aplikace
a zakládá ji jen `admin`. Druhy: `oidc` (Entra, Keycloak, xmiksay/oauth),
`github`, `gitlab`, `forgejo`, `generic_token` (služba bez OAuth, jen token).

### Toky

| Tok | Pro | Jak |
|---|---|---|
| `obo` | Entra ID | `grant_type=…:jwt-bearer`, `assertion` = uživatelův token pro switchyard, `requested_token_use=on_behalf_of` |
| `token_exchange` | Keycloak, xmiksay/oauth, RFC 8693 | `grant_type=…:token-exchange`, `subject_token` = uživatelův token |
| `client_credentials` | OIDC IdP | app-only token |
| `app_installation` | GitHub App, GitLab app | installation token omezený na repozitáře a práva |
| `authorization_code` | cokoli s OAuth | uživatel klikne „Připojit“ (PKCE), uloží se refresh token |

`obo` a `token_exchange` jdou jen vůči **login IdP**. Validace odmítne app s jiným issuerem
a takovým tokem. Delegované autorizace (`obo`, `token_exchange`) nedrží žádný token,
token mintují jen z delegace běhu.

**OBO a pravidla cílové aplikace.** Switchyard musí znát jen *o co žádá* (resource a scopes,
nebo `/.default`, na instanci API). Switchyard app registrace musí mít na tyto scopes API
permissions a consent, jinak OBO selže (`consent_required`). Pravidla *kdo co smí* switchyard
**nezrcadlí**. Uplatní je Entra při vydání tokenu (Assignment required, Conditional Access,
`roles`/`scp`) a cílové API při volání. U Keycloaku určují token exchange permissions na
cílovém klientovi.

### Autorizace

| Druh | Obsah | Třída | Typické použití |
|---|---|---|---|
| `none` | nic | — | veřejné API bez přihlášení |
| `delegated` | tok `obo` / `token_exchange`, bez tokenu | delegovaná | volání jako uživatel s jeho právy |
| `oauth` | refresh token z `authorization_code` | osobní | uživatel jako on sám (GitHub, Google…) |
| `token` | ručně zadaný token s expirací (PAT, API klíč) | osobní, nebo ve space aplikační | služba bez OAuth |
| `app` | `client_credentials` / `app_installation` | aplikační | identita aplikace, webhooky |
| `runner_login` | existující přihlášení Claude CLI na konkrétním runneru | aplikační | Claude účet agenta ([`agents.md`](agents.md)) |

Osobní autorizace (`oauth`, osobní `token`) používá jen osobní prostor vlastníka.
Space je nikdy nevolá a půjčovat je nejde. Zanikají s `user disable` vlastníka.

**Uživatel nikdy nepoužije space aplikační autorizaci.** Osobní instance smí odkazovat jen na
autorizace téhož vlastníka (nebo `none`). Space aplikační autorizace (`app`, space `token`) se
používají výhradně přes schválené space instance. Validace to vynucuje při uložení.

UI ukazuje expiraci a stav (`active` / `expired` / `revoked`) a upozorní před vypršením.
Zrušení autorizace okamžitě zastaví všechny instance a běhy, které ji používají.

### Výběr tokenu při volání

Instance API/MCP/repozitáře určuje autorizaci a scope, takže se nic nevybírá:

- delegovaná autorizace → token z delegace toho, kdo běh spustil, jinak `no_user_assertion`,
- `oauth` / osobní `token` → token vlastníka (jen v jeho osobním prostoru),
- `app` / space `token` → token aplikace.

Mezi delegovanou a aplikační instancí se **nikdy nepadá automaticky**. Chybějící uživatel je chyba, ne přepnutí
na širší identitu aplikace.

---

## 4. Delegace

- Delegace existuje jen tehdy, když ji přinese vstup (sekce 2). Webhook a systémový token
  delegaci nemají.
- Delegace z **holého tokenu** login IdP trvá do jeho `exp` (~60–90 min). Pak delegovaná
  volání instance selžou s `delegation_expired`. Ostatní (nedelegované autorizace) běží dál.
- Delegace z **grantu** (session, MCP grant) trvá, dokud grant žije. Logout, revoke nebo
  zrušení v IdP ji okamžitě ukončí.
- **Uložený grant pro osobní triggery.** Uživatel může v UI výslovně povolit „moje crony a
  hooky smí jednat mým jménem“. Switchyard pak (šifrovaně) drží jeho refresh token login IdP
  (`offline_access`) jako **trigger grant** oddělený od session a z něj mintuje OBO / token
  exchange pro jeho osobní hooky a crony.
  - Jen osobní triggery a jen vlastník. Space hooky a crony trigger grant nikdy nepoužijí.
  - Platí, dokud grant žije v IdP (u Entra klouzavě, omezuje Conditional Access a sign-in
    frequency). Vypršení → `delegation_expired` a výzva k novému povolení.
  - Odvolání: vypnutí v UI, `user disable`, zrušení v IdP. Vše smaže grant i jeho cache.
  - Run zaznamená, že jel na trigger grantu, ne na interaktivní delegaci.
- Druhá cesta pro dlouhé a neinteraktivní běhy jsou **nedelegované autorizace** (`oauth`,
  `token`, `app`) a systémové tokeny.
- Instance drží odkaz na grant, nikdy token. Run zaznamená použitý tok, app a subjekt
  (`oid`/`sub`).

---

## 5. Repozitáře

Definice: externí aplikace typu forge + `owner/name` + identita:

- `app`: installation/project token aplikace, commity jako bot, funguje i z webhooku,
- `user`: delegace (OBO / token exchange) nebo `oauth` autorizace iniciátora, commity jako
  uživatel. **Agent ji použít nesmí** (agent má jen systémová práva), takže pro agenty je
  repozitář vždy `app`.

Repozitáře se připojují k agentovi (`agent.repositories[]` = instance repozitářů, s volitelným výchozím `ref` a
`path`). Běh = checkout ve workspace runu.

**K dořešení (v1 počítá jen s důvěryhodnými repozitáři):**

- Jak runner získává a obnovuje token (návrh: credential helper přes server).
- Agent s Bashem si token z credential helperu umí vytáhnout (`git credential fill`) a helper
  nezná cílový ref, takže omezení pushe na `sy/*` jím vynutit nejde. Možné řešení: agent má jen
  read token a push dělá runner jako post-krok s pevným refspec.
- Checkout nedůvěryhodného refu (PR z forku) spustí kód útočníka (setup `run`, `.claude/`,
  `CLAUDE.md`, gitattributes filtry, submoduly). Než se povolí cizí repozitáře: validace refu,
  `protocol.ext.allow=never`, bez submodulů, žádné `env_from` u šablonovaných checkoutů a
  filtr autora PR v presetech hooků.
- Cache klonů (bare mirror + worktree) a její izolace mezi runy.

---

## 6. Externí MCP

Definice: URL (HTTP transport), auth přes externí aplikaci (autorizace + scope) a
volitelný allowlist tools. Připojuje se **přímo k agentovi** (`agent.mcp_servers[]`) a v
běhu se zapíše do `.mcp.json` runu.

- Externí MCP agenta používá jen systémovou (aplikační) autorizaci, nikdy OBO uživatele.
- Token v `.mcp.json` je krátkodobý, mintovaný pro běh z autorizace a runner ho obnovuje před vypršením. **Obnova jde jen přes WebSocket runneru**
  (runner token + lease runu) a jen pro instance MCP a repozitářů z manifestu daného runu.
  Instance API se nikdy nemintují ven, jejich tokeny zůstávají v paměti serveru.
- **I4 pro externí MCP neplatí:** token leží ve workspace a agent na něj dosáhne. Zmírnění
  dává krátká životnost a omezený scope. Pokud to nebude stačit, přidá se proxy přes switchyard.
- Allowlist tools: **default nic**, povolené tools se vyjmenují. Stdio MCP servery zatím
  nejsou podporované (`--strict-mcp-config`).
- URL externího MCP jen `https`.

---

## 7. Práva a schvalování

### Práva

Jednotkou přístupu je **endpoint** (design §9). Per-slug práva jsou jen dvě a obě na
endpointu: **volat** jeho tools a **číst** jejich runy. Všechno ostatní pokrývají obecné
role. Platí jen pro space, v osobním prostoru má vlastník všechno a nic neschvaluje.

| Claim | Smí |
|---|---|
| `member` | přihlásit se, číst space definice, mít osobní prostor a osobní runner |
| `endpoint.<slug>.call` | volat všechny tools endpointu (přes MCP, HTTP API i z osobních skriptů a rutin) |
| `endpoint.<slug>.review` | číst všechny runy tools endpointu (vstupy, výstupy, chyby), i cizí, kvůli ladění |
| `agent.<slug>.call` | spustit agenta |
| `agent.<slug>.read` | číst instance a runy agenta (vždy, i iniciátor) |
| `agent.<slug>.write` | komunikovat s běžící instancí agenta (vždy, i iniciátor) |
| `editor` | navrhovat a měnit drafty ve space |
| `approver` | schválit cokoli ve space a volat cokoli |
| `admin` | vše, včetně autorizací a secrets, hooků, cronů, runnerů a pluginů |

- **Vlastní hlavičky a konfigurace:** veřejné a pevné (verze API, `Accept`) patří do služby,
  citlivé (`Authorization`, API klíče, tenant hlavičky, které nemají být vidět) do
  autorizace, která smí nastavit libovolné hlavičky a parametry a je šifrovaná a write-only.
  Hlavičky od volajícího zůstávají typované parametry api_callu s allowlistem jako dnes.
  Samostatná neveřejná sekce zatím není.
- **Endpoint je kolekce deterministických věcí:** celé instance API (všechny jejich
  api_calls, např. `crm_obo`) a jednotlivé skripty a commandy. Agenti jsou
  nedeterminističtí, a proto mají vlastní práva `agent.<slug>.call|read|write`. **Agent je
  autonomní a nemá práva uživatele**, používá jen systémové (aplikační) instance. Jedna IdP role tak pokryje celou kolekci, ne
  jednotlivé api_calls.
- Space tool smí uživatel zavolat odkudkoli (MCP, HTTP API, osobní skript, rutina, hook),
  pokud je v **některém endpointu, na který má `call`**. Jeden mechanismus pro všechny cesty.
- Přidání toolu do endpointu je nová verze endpointu ke schválení. Rozšíření přístupu tak
  nikdy neproběhne tiše.
- Formát je **exact match** bez wildcardů (`endpoint.cyberscore.call`). Slug neobsahuje
  tečku. Hodnoty odpovídají běžným app roles v Entra (`Task.Read`).
- `admin` a `approver` smí volat všechno ve space i bez `endpoint.*.call`.
- Drafty ve space navrhuje a mění jen `editor`. Draft spouští jen jeho autor se svými právy
  a do produkce se dostane až po schválení `approver`em.
- Autorizace (OBO, client credentials, space token…) zakládá `admin`, protože nese secrets.
  Instanci nad ní (služba + autorizace) navrhne `editor`, platí ale až po schválení.
  Zlovolnou instanci (jiný origin) tak nikdo nezavolá, dokud ji neschválí `approver`.
- Auth je součástí instance, takže slug instance ho nese v názvu (`crm_obo`, `crm_app`).
  Endpoint s delegovanými instancemi jde udělit široce, protože OBO nepřidává práva.
  Aplikační instance patří do úzce udělovaných endpointů. Na citlivé operace vzniká
  samostatná instance (`crm_write_app`) a samostatný endpoint.
- Externí MCP a repozitáře se přímo nevolají, používají je agenti. Pokrývá je schválení
  agenta.
- Za jiného uživatele nevolá nikdo, ani `admin`: tokeny uživatelů nikdo nezná a delegace
  patří vždy tomu, kdo běh spustil.
- Runy čte jejich iniciátor, držitel `endpoint.<slug>.review` (runy tools daného endpointu)
  a `admin`. Runy delegovaných volání obsahují data uživatelů, takže `review` je citlivé
  právo. `admin` vidí i do osobních prostorů (metadata a runy, nikdy secrets).
- **`user disable`** okamžitě zablokuje vše: login, session, systémové tokeny, MCP granty,
  uložený trigger grant, osobní hooky a crony a cache jeho tokenů. Běžící runy dostanou
  `cancel`.
- Pokud cílové API kontroluje jen scope a cílová app nemá Assignment required, OBO dá
  přístup každému. Endpointy s takovými delegovanými instancemi se pak udělují úzce stejně
  jako aplikační.

### Schvalování (definer rights)

- Jednotkou schválení je **balíček**: skript, agent nebo command spolu se svými vlastními
  api_calls, skills, **subagenty** (vždy členové, nikdy odkaz na cizí balíček) a setupem.
  Mění a schvaluje se celý najednou.
- Manifest balíčku staticky vyjmenuje použité instance (API, MCP, repozitáře), commandy a
  jiné balíčky. Runtime nedovolí nic, co v manifestu není.
- **Hash** pokrývá všechny členy, jejich konfiguraci a hashe odkazovaných instancí a balíčků.
  Draft spouští jen **autor aktuální verze** a jen se svými právy. **Draft používá jen
  schválené verze** instancí, definic a autorizací. Neschválenou instanci smí draft volat
  jen s delegovanou nebo osobní autorizací autora, nikdy s aplikační (`app`, space `token`).
  Tak editor nepošle token aplikace na origin, který sám změnil. Schválení nese hash, který
  UI zobrazilo, a server ho porovná s aktuálním.
- **Schvaluje `approver`.** Čtyři oči (schvalovatel ≠ autor změny) jsou volitelné nastavení
  space, ve výchozím stavu vypnuté.
- **Běh:** volajícímu stačí právo na endpoint (nebo agenta), přes který balíček volá. Aplikační instance jedou na schválení, delegované
  na delegaci volajícího.
- **Skládání:** balíček A volá schválený balíček B. Své instance si nese B sám.
- Skills z volání (`agent(slug, #{skill})`) jen ty vyjmenované v manifestu agenta.
- Space hook a cron spravuje `admin` (nemají vlastní hash, admin je důvěryhodný) a smí
  spouštět **jen schválené** balíčky bez delegovaných instancí. Kontrola je **tranzitivní**
  přes celý strom manifestů (balíček → vnořený balíček → agent). Probíhá při uložení
  triggeru i při schválení každé nové verze balíčku ve stromu. Nemají vlastní práva.
- **Surové credentialy** (`env_from`, token externího MCP, git token) dostane jen schválený
  space balíček na serveru nebo space runneru. Osobní kontext používá space instance jen
  voláním přes server (api_call nebo schválený space balíček). `env_from` míří na instanci
  (má scope), nikdy na delegovanou.
- **Ztráta role schvalovatele** schválení nezneplatní, schvalovatel slouží pro audit. UI má
  report „schválení od lidí, kteří už roli nemají“ s hromadnou revokací.

### Verze

- Každá space věc má **historii verzí**. Schválená verze je neměnná. Úprava vytvoří čekající
  verzi vedle ní a produkce (hooky, crony, MCP) dál běží na schválené.
- **Piny:** každá verze pinuje konkrétní verze svých závislostí. Schválená verze tak běží
  vždy s tou kombinací, se kterou byla schválena.
- **Nejvýš jedna čekající verze** na objekt. Další úpravy ji mění, nevzniká druhá.
- Změna závislosti (např. služby) vytvoří, nebo u existujících čekajících verzí přepíše, pin
  v závislých instancích a balíčcích. **Sada změn** je tranzitivní uzávěr čekajících verzí
  spočtený při schválení. `approver` ji schválí jedním krokem a celá sada se přepne
  **v jedné transakci**, takže nikdy neběží nová služba se starým balíčkem.
- Sada se schvaluje nebo zamítá celá. Zamítnutí zahodí čekající verze sady, schválené dál
  běží.
- Schvalovací obrazovka vždy ukazuje **diff proti schválené verzi**, včetně změn
  v závislostech (path, origin, tools, prompt…).
- Run si pamatuje id verzí, na kterých běžel. Návrat ke starší verzi je nová čekající verze
  se starým obsahem.
- Osobní prostor verze nemá a změna platí hned.

---

## 8. Secrets

- Downstream tokeny se cachují **jen v paměti** per (grant, subjekt, app, scope) do
  `exp − 60 s` a nikdy se neukládají. Platnost delegace se ověří před lookupem. Zrušení grantu
  (logout, revoke) smaže jeho záznamy, takže hook ani systémový token nikdy netrefí delegovaný
  token z cache. Výjimkou je `.mcp.json` runu (sekce 6).
- Všechny secrets (tokeny autorizací, client secrets, klíče, refresh tokeny grantů) jsou v DB
  šifrované AES-256-GCM. Klíče jsou v `SY_SECRET_KEYS` (`kid:key,…`, první aktivní), sloupec
  obsahuje `{kid, nonce, ct}` a AAD je (tabulka, sloupec, id řádku), takže šifrovaný secret
  nejde přesunout do jiného řádku. `switchyard secrets rotate` přešifruje vše na aktivní klíč.
  Migrace zašifruje existující plaintext.

## 9. Chyby, které musí UI ukázat srozumitelně

- `interaction_required` / claims challenge (Conditional Access, MFA) z OBO → odkaz na nový
  login se zadanými claims.
- Chybějící admin consent na downstream scope → chyba s názvem scope a app pro admina IdP.
- `delegation_expired`, `no_user_assertion`, `no_connection`, autorizace `expired`/`revoked`
  → co chybí a odkaz na nápravu (login, připojit účet, obnovit token).
