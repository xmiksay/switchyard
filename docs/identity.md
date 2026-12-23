# switchyard — identita, připojení a instance

Část návrhu ([`design.md`](design.md)) o tom, **kdo** co volá a **jakým tokenem**.
Cíl: switchyard volá downstream systémy (API, git, externí MCP) jako konkrétní uživatel,
ne sdíleným tokenem. Downstream systém uplatní práva toho uživatele a audit na obou stranách
ukáže skutečnou osobu.

---

## 1. Definice a instance

**Definice** se ukládá, edituje a sdílí. Patří space nebo uživateli a řídí ji práva
`view`/`edit`. **Nikdy neobsahuje token**, jen popisuje, jak se k čemu dostat.

**Instance** je konkrétní použití definice s identitou. Vytvořit ji smí ten, kdo má `call`.

| Definice | Instance | Životnost instance |
|---|---|---|
| externí aplikace | **připojení** (connection): uživatel nebo space připojený k app | trvalá, dokud ji vlastník neodpojí nebo nevyprší |
| skript, příkaz, api_call | run | do konce runu |
| agent | run agenta (workspace, checkouty, připojení k MCP, run token) | do konce runu, resp. session |
| repozitář | checkout v run workspace | do konce runu (+ `workspace_ttl`) |
| externí MCP | záznam v `.mcp.json` runu s krátkodobým tokenem | do konce runu |

Každá běhová instance:

- při startu **zmrazí snapshot** definice, takže pozdější editace ji nezmění,
- nese **iniciátora** (uživatel / hook / systémový token) a **delegaci** (odkaz na grant,
  nikdy token, sekce 4),
- tokeny pro downstream **mintuje až při použití**, krátkodobé, z delegace nebo z připojení.

Příklad řetězce:

```
uživatel ──T0 (Entra, aud=switchyard)──► switchyard MCP
                                         │ tool "agent.reviewer"
                                         ▼
                              instance agenta (delegace = T0)
   ├─ skript: api("crm.get")        → T1 = OBO(T0, crm)          server, jen v paměti
   ├─ repozitář (identita user)     → T2 = OBO / připojení       credential helper, obnova přes server
   ├─ externí MCP (Graph)           → T3 = OBO(T0, graph)        .mcp.json, runner obnovuje
   └─ agent volá switchyard MCP run tokenem R
                                    → R ↦ instance ↦ T0 ↦ OBO pro každé další volání
```

---

## 2. Vstup do systému

| Způsob | Co přinese | Delegace |
|---|---|---|
| OIDC login do UI | session cookie | grant vázaný na session (refresh token login IdP, šifrovaně) |
| MCP přes vlastní AS | OAuth token switchyardu | grant vázaný na MCP grant (refresh token z consentu) |
| MCP / API s tokenem login IdP | JWT od login IdP, `aud` = switchyard | jen ten token, **krátká instance** |
| **systémový token** | token vydaný switchyardem s životností | žádná, jen připojení |
| webhook | podpis hooku | žádná, jen připojení |

**Systémový token** (`access_token`, nahrazuje dnešní service token) vydává switchyard
uživateli nebo space. Má životnost, popis, omezení na endpointy a práva ⊆ právům vydavatele
(snapshot). Slouží automatizacím a dlouhým běhům, kde IdP token nestačí. V DB je jen
sha256, hodnota se ukáže jednou.

Pokud přijde token login IdP přímo, switchyard je resource server: ověří podpis (JWKS),
`iss`, `aud` a `exp`, uživatele najde podle `(iss, sub)` a práva čte přímo z claimu tokenu.
Protected resource metadata (`/.well-known/oauth-protected-resource`) uvádí jako
authorization server vlastní AS i login IdP.

---

## 3. Externí aplikace a připojení

### Externí aplikace (definice)

App registrace v IdP nebo forge. Obsahuje issuer (OIDC discovery) nebo typ forge, `client_id`,
autentizaci klienta (`secret` / `private_key_jwt` / `federated` = k8s workload identity vůči
Entra / GitHub App private key) a povolené toky. Patří space nebo uživateli, práva
`external_apps.<slug>.view|call|edit`. Druhy: `oidc` (Entra, Keycloak, xmiksay/oauth),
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
a takovým tokem. Delegované toky **nevytvářejí připojení**, běží jen z delegace instance.

### Připojení (instance)

Trvalý přístup k externí aplikaci, vlastněný uživatelem nebo space:

| Druh | Obsah | Typické použití |
|---|---|---|
| `token` | token s životností zadaný ručně (PAT, API klíč) | služba bez OAuth, rychlý start |
| `oauth` | refresh token z `authorization_code` | uživatel jako on sám (GitHub, Google…) |
| `app` | konfigurace `client_credentials` / `app_installation` | identita aplikace, typicky pro space a webhooky |

UI ukazuje expiraci a stav (`active` / `expired` / `revoked`) a upozorní před vypršením.
Odpojení připojení okamžitě zastaví všechny instance, které ho používají.

### Výběr credentialu při volání

Auth provider služby (`kind: external_app`) určuje app, tok a scope. Při volání:

1. delegovaný tok (`obo`, `token_exchange`) → z delegace instance, jinak `no_user_assertion`,
2. jinak připojení: osobní připojení iniciátora, pak připojení space (osobní stíní space),
3. jinak `no_connection`.

---

## 4. Delegace

- Delegace existuje jen tehdy, když ji přinese vstup (sekce 2). Webhook a systémový token
  delegaci nemají.
- Delegace z **holého tokenu** login IdP trvá do jeho `exp` (~60–90 min). Pak delegovaná
  volání instance selžou s `delegation_expired`. Ostatní (připojení) běží dál.
- Delegace z **grantu** (session, MCP grant) trvá, dokud grant žije. Logout, revoke nebo
  zrušení v IdP ji okamžitě ukončí.
- **Dlouhé běhy se neřeší delegací**, ale připojeními (`oauth`, `app`, `token`) a systémovými
  tokeny. Definice agenta nebo skriptu, která počítá s dlouhým během, má používat připojení.
- Instance drží odkaz na grant, nikdy token. Run zaznamená použitý tok, app a subjekt
  (`oid`/`sub`).

---

## 5. Repozitáře

Definice: externí aplikace typu forge + `owner/name` + identita:

- `app`: installation/project token aplikace, commity jako bot, funguje i z webhooku,
- `user`: delegace (OBO / token exchange, pokud forge sedí na login IdP) nebo `oauth`
  připojení iniciátora, commity jako uživatel.

Repozitáře se připojují k agentovi (`agent.repositories[]`, s volitelným výchozím `ref` a
`path`). Instance = checkout ve workspace runu.

Návrh k potvrzení:

- **Token na runneru:** runner ve workspace nastaví `credential.helper` na
  `switchyard-runner credential`. Git si o token řekne při každém fetch/push a runner ho
  získá od serveru přes WS: krátkodobý a omezený na daný repozitář. Klíč app zůstává na
  serveru a agent token nevidí.
- **Co smí agent:** vazba agent ↔ repozitář má `access: read | push_prefix | push`, default
  `read`. `push_prefix` dovolí push jen do `sy/<run>/*` (vynucuje credential helper).
  Chráněné větve hlídá forge.
- **Cache:** runner drží bare mirror `{cache}/<repo>.git` a každý run si z něj udělá
  worktree. k8s Job volitelně s PVC.

---

## 6. Externí MCP

Definice: URL (HTTP transport), auth přes externí aplikaci (tok + scope, nebo připojení) a
volitelný allowlist tools. Připojuje se **přímo k agentovi** (`agent.mcp_servers[]`) a v
instanci se zapíše do `.mcp.json` runu.

- Token v `.mcp.json` je krátkodobý, mintovaný pro instanci (OBO z delegace nebo z
  připojení) a runner ho obnovuje přes server před vypršením.
- **I4 pro externí MCP neplatí:** token leží ve workspace a agent na něj dosáhne. Zmírnění
  dává krátká životnost a omezený scope. Pokud to nebude stačit, přidá se proxy přes switchyard.
- Ještě otevřené: allowlist tools (default vše / default nic) a stdio MCP servery na runneru.

---

## 7. Secrets

- Downstream tokeny se cachují **jen v paměti** per (subjekt, app, scope) do `exp − 60 s`
  a nikdy se neukládají. Výjimkou je `.mcp.json` runu (sekce 6).
- Všechny secrets (tokeny připojení, client secrets, klíče, refresh tokeny grantů) jsou v DB
  šifrované AES-256-GCM. Klíče jsou v `SY_SECRET_KEYS` (`kid:key,…`, první aktivní), sloupec
  obsahuje `{kid, nonce, ct}`. `switchyard secrets rotate` přešifruje vše na aktivní klíč.
  Migrace zašifruje existující plaintext.

## 8. Chyby, které musí UI ukázat srozumitelně

- `interaction_required` / claims challenge (Conditional Access, MFA) z OBO → odkaz na nový
  login se zadanými claims.
- Chybějící admin consent na downstream scope → chyba s názvem scope a app pro admina IdP.
- `delegation_expired`, `no_user_assertion`, `no_connection`, připojení `expired`/`revoked`
  → co chybí a odkaz na nápravu (login, připojit účet, obnovit token).
