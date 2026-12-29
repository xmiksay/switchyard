# switchyard — pluginy

Část návrhu ([`design.md`](design.md)). **Pluginy jsou Fáze 5** (hotová, [`roadmap_done.md`](roadmap_done.md)),
rozhodnutí: [`approvals.md`](approvals.md#rozhodnutí-5).

Plugin je **vestavěný, verzovaný manifest**: metadata, konfigurace instalujícího, presety hooků,
hooky a běžný **pack formátu 2**. Instalace z něj navrhne drafty, které se schvalují jako cokoli
jiného. Plugin nemá žádnou výjimku.

## Zdroj

Pluginy žijí v tomto repozitáři jako `plugins/<name>/plugin.yaml` a do binárky se zabalí přes
`rust-embed` (`plugin::catalog`, v debug buildu se čtou z disku, jako SPA). UI, API a CLI
nabízí jen tyto vestavěné. Import odjinud (URL, git, registr) zatím není. Každý vestavěný plugin
validuje `make test` (`plugin::catalog` testy a `tests/it/plugins_builtin.rs`).

## Formát

```yaml
plugin: github                    # = jméno složky; prefix všech slugů
version: 1.0.0                    # X.Y.Z, porovnává se jen na rovnost
description: GitHub REST API, webhooky a normalizace událostí.
setup: |                          # prostý text, UI ho zobrazí na stránce pluginu
  1. Vytvoř fine-grained PAT a vlož ho jako "token"…
config:                           # co vyplní instalující
  token:
    kind: token                   # space autorizace `github-token` (kind token)
    header_name: Authorization    # nebo `placement: path_prefix` + `value_template: /bot{token}`
    value_template: "Bearer {token}"
    instances: [github]           # instance, které ji dostanou
    description: Fine-grained personal access token
  base_url:                       # (GitLab) ne-secret parametr
    kind: base_url
    service: gitlab               # přepíše base_url a origin_allowlist služby
    default: https://gitlab.com
hook_presets:                     # pojmenované šablony dokumentu `hooks.verify`
  github:
    preset: hmac
    header: x-hub-signature-256
    algorithm: sha256
    encoding: hex
    prefix: "sha256="
    delivery_header: x-github-delivery
    type_header: x-github-event
    # challenge: {type: url_verification, type_pointer: /type, pointer: /challenge}  (Slack)
hooks:
  github-events:
    preset: github                # (+ volitelně `headers: [...]` navíc)
    description: Události z repozitářů → skript zvolený adminem
pack:                             # pack formátu 2 (pack::validate), bez `commands`, `agents`, `skills`
  version: 2
  services: {github: {base_url: https://api.github.com, …}}
  instances: {github: {service: github}}
  api_calls: {github-get-issue: {…}, github-create-comment: {…}}
  scripts:
    github-normalize:             # event() jako JSON text → stabilní tvar
      source: |
        let e = json_parse(event)?;
        …
      params: [{name: event, location: local, type: string, required: true, position: 0}]
  endpoints:
    github: {items: [{instance: github}, {script: github-normalize}], write_ceiling: write}
```

**Validace** (`plugin::manifest::validate`, všechny problémy najednou):

- `plugin` = složka a je to validní slug; `version` je `X.Y.Z`.
- Každý slug (služby, api_calls, instance, skripty, endpointy, hooky) je `<plugin>` nebo
  `<plugin>-…`; autorizace z configu je `<plugin>-<klíč>`.
- `pack` projde `pack::validate`, každý parametr jde převést (skript nemá parametr typu
  `object`, proto normalizátor bere událost jako JSON text) a pack nemá `commands`, `agents`
  ani `skills` (Fáze 10: agenti a skills jsou samostatné definice admina; plugin k nim dodá
  vzorový pack mimo manifest, dřív se tiše zahodily). Kontroly packu jsou v
  `plugin::manifest_check`.
- Každý preset projde `Verify::normalize`, každý hook jmenuje existující preset.
- `config` zná jen `token` (instance z packu, každá nejvýš v jednom; `path_prefix` začíná `/` a
  má `{token}` jednou) a `base_url` (služba z packu, `http(s)` origin bez credentials a query).
- Backstop: žádný řetězec manifestu nevypadá jako credential (`looks_like_credential`).

**Preset = jen šablona.** Hook z pluginu dostane kopii presetu (a případné `headers`) do
`hooks.verify`. Formulář hooku nabízí presety všech vestavěných pluginů („načíst preset“) i bez
instalace (`GET /api/plugins/presets`).

## Toky

**Instalace, aktualizace a konfigurace** jsou jedna idempotentní operace
`plugin::apply(stores, author, manifest, yaml, {params, secrets}, dry_run)` v **jedné
transakci** pod zámkem draftů (`versioning::propose_in`):

1. **Kolize:** každý slug pluginu (podle druhu), api_call a hook, který drží něco jiného než tento
   plugin (space hlava i pending, osobní objekt, jiný plugin), → `409 plugin_conflict`
   `[{kind, slug, owner: space|personal|plugin X}]`. Nic se nezapíše, ani v náhledu.
2. **Řádek pluginu** (`plugins`: verze, manifest, ne-secret `params`, `status = installed`).
   Parametr, který vstup neuvede, si drží uloženou hodnotu; prázdný se vrátí k výchozí.
3. **Drafty** (`DraftChange::Upsert{plugin: Some(id)}`): služba s api_calls přesně podle
   manifestu (O4: lokální úpravy se přepíší), instance si drží autorizaci a origin, které navázal
   člověk (I5 — posun originu autorizované instance je `422`), skripty, endpointy. Nezměněné se
   přeskočí, takže aktualizace draftuje jen změněné (a kaskádou přepíchnuté závislé).
4. **Objekty, které nová verze nemá**, dostanou náhrobek.
5. **`token` se secretem:** neschválená autorizace vznikne jako draft se secretem ve
   `versions.sealed` a instance z `instances` ji dostanou; schválené se credential vymění hned.
   Bez secretu (CLI) zůstane instance `none` a report hlásí `missing: [token]`.
6. **Hooky** (neverzované): chybějící vznikne **vypnutý, bez cíle a bez secretu**; existující
   dostane jen nový `verify` (a popis); který v manifestu není, se smaže.
7. **Report:** pro každý objekt, api_call a hook `created | updated | unchanged | deleted`.

`dry_run` udělá všechno a transakci zahodí, takže náhled je přesně to, co by `apply` udělalo.

**Zapnutí hooku** jde běžným hooks API: `admin` nastaví (nebo v prohlížeči vygeneruje) secret,
vybere cílový **schválený** space skript a hook zapne. Handler volá normalizaci pluginu:

```rune
let e = endpoint("github", "github-normalize", #{ "event": json_stringify(event())? }).await?;
if e["type"] != "issue_comment" { return (); }
```

**Odinstalace** (`DELETE /api/plugins/{slug}`, `admin`, jedna transakce): náhrobek každé space
hlavy s tímto `source_plugin_id` (nikdy neschválený draft se stáhne), hooky se smažou hned,
`status = uninstalling`. Řádek pluginu zmizí, jakmile na něj neukazuje žádný živý řádek
(`PluginStore::sweep` na konci odinstalace a v transakci schválení). Endpoint uživatele, který
objekt pluginu potřebuje, odinstalaci zablokuje (`422`, nic se nestane). Zamítnutí nechá objekty
živé a stav `uninstalling`; nové `apply` vrátí `installed`. Plugin odebraný z binárky zůstane v
seznamu z DB a jde odinstalovat (podle původu, ne podle manifestu).

## Původ (`source_plugin_id`)

`versions.source_plugin_id` je původ verze: mimo hash, dědí ho další verze objektu (úprava
editorem plugin neodpojí), materializace ho propíše do živého řádku (a api_calls služby).
Živé tabulky mají `source_plugin_id … ON DELETE RESTRICT`, verze `SET NULL` (historie nedrží
odinstalovaný plugin). Hook pluginu nese `source_plugin_id` přímo.

## Práva

Seznam, detail a presety čte každý `member`; `apply` a odinstalaci smí jen `admin`
(`authz::can_manage_plugins`, ostatním `404`). Secrets jen přes session (I4); API vrací jen
`has_value`. CLI (`switchyard plugin list|install [--dry-run] [--param k=v]`) instaluje jako
drafty bez autora a secrets nebere. Odinstalace jen v UI a API.

## Vestavěné pluginy

| Plugin | api_calls | Skripty | Hook + preset | Config |
|---|---|---|---|---|
| **github** 1.2.0 | `github-get-issue`, `github-list-pulls`, `github-get-pull`, `github-list-comments` (read), `github-create-comment` (write); instance `github-git` (služba `https://github.com`, bez api_calls, týž token) pro checkout | `github-normalize` (`access: read`) → `#{type, action, repo, owner, name, number, is_pull, title, sender, comment, comment_id, assignees, newly_assigned, labels, newly_labeled, head_ref, base_ref, default_branch, url}` | `github-events`: `hmac` sha256 hex, `x-hub-signature-256`, `sha256=`, `x-github-delivery`, `x-github-event` | `token` (PAT) |
| **gitlab** 1.2.0 | `gitlab-get-issue`, `gitlab-get-merge-request`, `gitlab-list-issue-notes`, `gitlab-list-mr-notes` (read), `gitlab-create-issue-note`, `gitlab-create-mr-note` (write); `{project}` = id nebo `group/repo`; checkout přes instanci `gitlab` (`username: oauth2`) | `gitlab-normalize` (`access: read`) → `#{type, action, project, iid, is_merge_request, title, user, note, note_id, assignees, newly_assigned, labels, newly_labeled, source_branch, target_branch, default_branch, url}` | `gitlab-events`: `token` v `x-gitlab-token`, `x-gitlab-event-uuid`, `x-gitlab-event` | `token` (`PRIVATE-TOKEN`), `base_url` |
| **slack** 1.1.0 | `slack-post-message` (write), `slack-conversations-history` (read) | `slack-notify(channel, text, thread?)` (`ok:false` → `Err`), `slack-normalize` (`access: read`) → `#{type, user, channel, text, thread, ts}` | `slack-events`: `hmac` `v0=` s timestampem (300 s), `type_pointer: /event/type`, `challenge` (O2) | `token` (bot) |
| **telegram** 1.1.0 | `telegram-send-message` (write), `telegram-get-me` (read) | `telegram-notify(chat_id, text)`, `telegram-normalize` (`access: read`) → `#{chat_id, from, text, message_id}` | `telegram-updates`: `token` v `x-telegram-bot-api-secret-token` | `token` jako předpona cesty `/bot{token}` (O3) |

Každý skript pluginu má `output_schema` (Fáze 10; od Fáze 11 povinné pro každý skript): handler staví
na tvaru normalizace a nesoulad je chyba runu (`output_schema_violation`), ne tichá změna.
Chybějící hodnoty jsou `null`, seznamy prázdné. `newly_assigned` / `newly_labeled` jsou
přiřazení a labely, které přidala právě tato událost (GitHub `assigned`/`labeled`, GitLab
`changes`). Agent, skill a handler pro náhradu `agent` jsou vzorové packy
[`examples/forge/`](../examples/forge/), ne součást pluginu (Rozhodnutí 10).

Každý plugin má endpoint se jménem pluginu (strop `write`). Telegram webhook se registruje
ručně (`setWebhook` se `secret_token` = secret hooku), takže secret nikdy neprojde runem.

## Odloženo

Osobní instalace (O1), import odjinud, crony a commandy v manifestu, autorizace `app`/`oauth`
v konfiguraci (GitHub App, „Připojit účet“), Rune zdroj v samostatných souborech, hooky v obecném
packu a v MCP control plane, chat se session agentem přes Slack nebo Telegram
([`agents.md`](agents.md)).
