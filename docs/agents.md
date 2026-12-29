# switchyard — agenti

Část návrhu ([`design.md`](design.md)) o běhu AI agentů: workspace, setup, runtime Claude Code,
účet, rozhraní zpráv a zobrazení session. Identita a práva: [`identity.md`](identity.md).

**Stav po Fázi 7** ([Rozhodnutí 7](roadmap.md#rozhodnutí-7)): hotový je `oneshot` — workspace
`{run}/ws` s `.claude/{agents,skills}` a `.mcp.json` (run token), setup
(`checkout`, `run`), `ClaudeCode` runtime, výsledek = `structured_output` proti `output_schema`,
cena a limity, `agent()` / `agent_status()`, `/api/v1/agents/{agent}`, skills jako MCP prompty.
**Účet se liší od textu níže:** switchyard Claude credential nedrží ani `runner_login`
nezavádí — CLI přihlásí provozovatel runneru ([`runners.md`](runners.md#daemon)).

**Stav po Fázi 8** ([Rozhodnutí 8](roadmap_done.md#rozhodnutí-8)): hotový je `mode: session` —
interaktivní CLI (`--input-format stream-json`), **session** přes řetěz runů
(`agent_sessions`, `agent_messages`; id session = id prvního runu), zprávy z UI, HTTP API a
`agent_send()`, idle timeout, Stop, pokračování zprávou (nový run, `--resume`, týž workspace na
témže runneru), plochý chat (`agent::chat::ChatItem`, streamy `chat` a `input`). Repozitáře
přijdou ve F10. Kde se text níže liší (retence eventů), platí tento odstavec
a Rozhodnutí 8.

## Workspace

Každý run agenta dostane vlastní kořenový adresář `{runner_workdir_root}/{run_id}/`, který
**není git repo**:

```
{run_id}/
  .claude/
    agents/<slug>.md          ← subagenti z definice (z DB)
    skills/<slug>/SKILL.md    ← skills z definice + z volání (z DB)
  .mcp.json                   ← switchyard endpoint s run tokenem + externí MCP z definice
  <checkouty ze setup kroků>  ← např. app/, infra/
```

**Žádný `.claude/settings.json`** (#49): každý run má čerstvý adresář, kterému CLI nikdy
nedůvěřuje, a `permissions.allow` z projektového souboru proto ignoruje (s varováním na
stderr). Pravidla nástrojů a režim jdou jen jako flagy — `--allowedTools` (`allowed_tools`),
`--disallowedTools` (`disallowed_tools` + vždy `AskUserQuestion`) a `--permission-mode`
(`permission_mode`) — které CLI respektuje bez ohledu na důvěru adresáře. Soubor
`.claude/settings.json` / `settings.local.json`, který do workspace dostal setup krok, repo
nebo dřívější run session, runner před spuštěním CLI smaže (i při pokračování session), aby
se z něj nenačetly `hooks`/`env`/`apiKeyHelper`/permissions; `settings.json`, který pošle
server starší verze, runner nezapíše. Maže je jednou za přípravu runu: soubor, který si
agent s nástrojem Write vytvoří během živé session, smaže až příprava dalšího runu — to je
mimo rozsah, jde o obranu do hloubky. Preview i vstupy runu je ukazují jako pole, ne jako
soubor.

**Soubory jobu nikdy mimo workspace** (#60): `.claude/**`, `.mcp.json`, cílový adresář
`checkout` kroku i `cwd` setup `run` kroku runner rozkládá komponentu po komponentě od
deskriptoru `ws/` (`exec::ws_fs`): každý symlink přečte (`readlinkat`), jeho cíl projde stejně a
adresáře otevírá `openat` s `O_NOFOLLOW` — jádru žádný odkaz sledovat nedá. Symlink, jehož cíl
zůstává **uvnitř** workspace (`.claude -> config/claude`, `.claude/skills -> ../skills`, absolutní
cesta pod `ws/`), se použije normálně: soubory jobu skončí v jeho cíli. Symlink, který vede
**ven** (`..` nad `ws/`, absolutní cesta jinam, i přes řetěz odkazů), run ukončí jako
`setup_failed` se jménem odkazu (`workspace path .claude is a symlink pointing outside the
workspace`) a nic se nezapíše — ani do `CLAUDE_CONFIG_DIR` provozovatele. Týká se to i samotného
`.claude` a pokračování session (`--resume`): odkaz, který agent zasadil v jednom runu, zastaví
další run té session (a ta už nepokračuje). Runner **žádný symlink nemění** — nenahradí ho
adresářem ani nesmaže; jedinou výjimkou je settings soubor, který je sám symlinkem: odlinkuje se
samotný odkaz, cíl nikdy. Kontrolují se jen tyto runnerovy cesty, zbytek checkoutu runner
neprochází. Regulérní soubor tam, kde má být adresář (nebo adresář místo souboru jobu), je chyba
přípravy; regulérní soubor jobu se před zápisem odlinkuje a vytvoří znovu (`O_EXCL`), takže ani
hardlink nic nepřepíše mimo workspace.

**Zbytkové riziko — `settings.json` během živé session:** agent s nástrojem Write si může
`.claude/settings.json` vytvořit sám; zda ho běžící CLI znovu načte, ověřené není. Zdroj
`project` vypnout nejde bez ztráty: `--setting-sources` (`user`, `project`, `local`) je i zdroj,
ze kterého CLI objevuje `.claude/agents`, `skills` a `CLAUDE.md`. Subagenty by šlo předat přes
`--agents <json>`, skills ale jen jako plugin (`--plugin-dir`, jmenný prostor `plugin:skill`,
jiná jména než `/<skill>` v promptu) a `--restricted`/`--bare`/`--safe-mode` mění sadu nástrojů
či vypínají skills. Volání CLI proto zůstává `--setting-sources project`; obranu proti tomu
souboru dává jen smazání při každé přípravě runu (pokračování session ho tedy nenačte) a
`--permission-mode`/`--allowedTools` agenta (bez Write nástroje ho nevytvoří).

Agent startuje v kořeni, takže skills a subagenti platí nad všemi checkouty a do cizího repa
se nic nezapíše. Session pokračující přes `--resume` použije týž adresář (runner ho drží
do `workspace_ttl` od konce session).

## Setup

`setup[]` funguje podobně jako steps v GitHub Actions a vykoná se před startem agenta
(i commandu):

```yaml
params:
  - { name: owner, type: string, required: true, pattern: "^[A-Za-z0-9_.-]{1,100}$" }
  - { name: name,  type: string, required: true, pattern: "^[A-Za-z0-9_.-]{1,100}$" }
  - { name: ref,   type: string, required: true, pattern: "^[A-Za-z0-9._/-]{1,255}$" }
setup:
  - checkout: { url: "https://github.com/{owner}/{name}.git", ref: { param: ref }, path: repo, auth: github-git }
  - run: { script: ["make deps"], cwd: repo, max_duration_ms: 300000 }
```

- `checkout`: `url`, `ref` (statický nebo `{param: x}`), `path`, volitelně `depth`,
  `username` a `auth` (instance `token`/`app`, jejíž origin musí být origin URL, I5).
  Credential jde jen do env procesu gitu, nikdy do `.git/config`.
- **Checkout do podadresáře** (`path: repo`, ne `.`): `--setting-sources project` načítá
  `.claude/` z kořene workspace, tedy u repa checkoutnutého do `.` i jeho `.claude/agents`,
  `skills` a `commands` (frontmatter může nést hooky). Runner smaže jen settings soubory, není
  to sandbox pro obsah repa. U repa v `.` navíc runner před každým runem **smaže z worktree
  trackovaný `.claude/settings.json`** (i `settings.local.json`) — `git status` ho ukáže jako
  smazaný, a kdo z toho checkoutu commituje, smazání commitne. Symlinky repa v `.claude` platí
  pravidla výše: odkaz uvnitř workspace se použije, odkaz ven run zastaví (#60). Nic z toho se
  v podadresáři nestane.
- **Šablona URL (Fáze 10):** `{param}` smí být **jen v cestě** (text před prvním `{` obsahuje
  celý origin a `/`), takže origin je statický a I5 platí už při uložení. Každý placeholder je
  deklarovaný parametr s `pattern` a jeho hodnota musí projít i pravidly refu
  (`[A-Za-z0-9._/-]`, bez `..` a úvodního `-`; vnořené skupiny GitLabu `a/b/c` projdou). Po
  dosazení se URL ověří znovu včetně shody originu, runner ji kontroluje ještě jednou.

- Klonování, cache a tokeny repozitářů popisuje sekce [Repozitáře](#repozitáře).
- Setup `run` kroky i proces agenta dostávají tajemství jen jako **proměnné scope**, které
  definice jmenuje ve `vars` (F12; hodnoty nastavuje člověk v UI, jen pro zápis, výstup je
  maskuje). Soubory po setupu (`.npmrc`, git config) agent čte. Výjimky z I4 viz [`design.md`](design.md) §12.
- Selhání setupu → run `failed` s kindem `setup_failed`. Agent se nespustí a žádné tokeny se
  nespotřebují.

## Claude Code runtime

Trait `AgentRuntime` (spawn, mapování eventů na společný model chatu, zápis vstupu). V1
implementuje jen `claude_code`.

`claude -p --output-format stream-json --verbose` s `--model`, `--effort`,
`--max-budget-usd`, `--append-system-prompt` (system_prompt), `--mcp-config .mcp.json
--strict-mcp-config`, `--setting-sources project` (načte se jen `.claude/` workspace —
agents, skills, `CLAUDE.md`; jeho settings soubory runner předem smaže, viz
[Setup](#setup) — nikdy `~/.claude` hostitele). Přesná sada flagů se ověří proti pinnuté verzi CLI.

- **oneshot:** prompt = `prompt_template` + prompt volání (případně `/<skill> …`),
  `--json-schema`, výsledek se navíc validuje na serveru (`schema_violation`).
- **session:** `-p --input-format stream-json` (první run `--session-id <id session>`), bez
  `--json-schema`; výsledek je pevný `{last_text, turns, ended_by, cost_usd}` a agent
  `output_schema` nemá (Rozhodnutí 8/Q2). Zprávy jdou přes server rámcem `input` na stdin
  procesu, po jedné a vždy až po konci turnu (fronta nejvýš 10, jinak `session_busy`).
  `waiting_input` po eventu `result` je **fáze session**, run zůstává `running`. Konec: Stop,
  `idle_timeout_ms` (runner zavře stdin a CLI skončí samo, run `succeeded`, `ended_by: idle`),
  `max_duration` nebo konec procesu (`crash`). Session se po pádu nikdy neobnovuje sama.
  Výjimka je zpráva, kterou idle timeout zachytil (runner už zavřel stdin): po konci runu se
  vrátí do fronty a server session za jejího autora sám pokračuje, pokud ten pořád smí psát
  (Rozhodnutí 8, auto-continue). Jinak zpráva čeká ve frontě na další zprávu.
  Zpráva do ukončené session ji **pokračuje**: nový run s `--resume` ve stejném workspace
  (`{workdir}/sessions/{id}`) na témže runneru, bez setupu, ale s **novým resolve** — znovu
  ověří schválení a digest, a pokud nesedí, odmítne (`session_definition_changed`). Okno
  pokračování je `workspace_ttl_ms` (výchozí 24 h); pak runner workspace i transkript CLI smaže.
  `.mcp.json` se na konci runu maže a při pokračování generuje znovu.
- **Účet:** `account` je autorizace s Claude účtem a je povinný, nic se nedědí ze
  stroje. Druhy:
  - `token`: API klíč nebo token předplatného. Runner ho dostane s runem a nastaví env CLI.
  - `runner_login`: CLI použije přihlášení, které na konkrétním runneru už je. Switchyard
    `claude login` **nikdy nevolá** a přihlášení nespravuje. Za jeho stav ručí provozovatel
    runneru. Token stroj neopustí a run agenta s tímto účtem se dispatchuje jen na ten
    runner. Pokud CLI přihlášené není, run skončí `failed` s kindem `runner_not_logged_in`.

  Účet jde použít pro cokoli podle běžných práv. Je jedno, zda jde o login, nebo API klíč.
  Space agent používá jen space účet (`token` nebo `runner_login` space runneru), osobní
  agent jen osobní. **Za dodržení podmínek Anthropic ručí provozovatel.** Osobní předplatné na
  k8s Jobu není plánovaná varianta (technicky jde). **Výjimka z I4:** agent token v env vidí.
  Pro `token` proto používat dedikovaný klíč s limitem útraty.
- **Náklady:** `total_cost_usd` z eventu `result` se ukládá na run. Denní limity per agent a
  per uživatel se kontrolují při dispatchi.

## Rozhraní zpráv

Session agenta má jedno obecné rozhraní: **přijmi zprávu** a **odešli zprávu** (text, autor,
čas, vazba na turn). Kdo se na něj napojí, řeší systém, ne agent. Agent ani runner nevědí,
odkud zpráva přišla.

- v1: chat v UI a `agent_send` ze skriptu. Obojí jde přes jednu funkci serveru
  (`runtime::agent_session_send`); UI a HTTP API (`/api/v1/agents/{agent}/sessions/{id}/messages`)
  vyžadují `agent.<slug>.write`, skript smí psát jen do session, kterou sám spustil.
- Později: plugin (Slack, Telegram…) jako další napojení. Systém zajistí, že externí
  identita (Slack user) je svázaná s uživatelem switchyardu, a uplatní stejná pravidla jako
  u UI (`agent.<slug>.read|write`).
- Teď se neimplementuje víc než v1. Jde jen o to, aby UI chat nebyl jediný napevno
  zadrátovaný kanál.
- **Nedořešené: otázky agenta a odpovědi.** Agent se může ptát strukturovaně (např.
  `AskUserQuestion` s volbami) a tohle se do prostého „přijmi/odešli text“ nevejde. Otevřené
  body:
  - jak otázku s volbami reprezentovat v rozhraní a jak ji vykreslí UI nebo plugin,
  - kdo smí odpovědět (iniciátor, kdokoli s `call` u sdílené session),
  - co když nikdo neodpoví (timeout, výchozí volba, `waiting_input` do `idle_timeout`),
  - oneshot režim a běh z hooku nebo cronu, kde nikdo odpovídat nemůže (zakázat nástroj,
    nebo run ukončit s `question_unanswered`).

## Zobrazení

- Plochý chat: zprávy uživatele/webhooku, text asistenta, tool cally jako jednořádkové
  položky rozbalitelné na vstup a výstup.
- Eventy s `parent_tool_use_id` se sbalí do jedné položky subagenta (`▸ Subagent "x" (14 tools)
  ✓ 1m`), rozbalitelné o jednu úroveň.
- Hlavička: stav, délka, turn, zbývající idle a max čas, cena a Stop.
- Do session píše a pokračuje v ní ten, kdo má `agent.<slug>.write` (nebo `admin`), číst ji
  smí `agent.<slug>.read`, `admin` a také držitel `write` — session, do které smí psát (stav,
  zprávy, přepis jejích runů), ne seznam session ani ostatní runy agenta. Obojí platí **i pro
  iniciátora**. Do session draftu (test run čekající verze) píše jen ten, kdo ji spustil. Agent jede jen na
  systémových právech, takže zápis do session nikdy nejedná za konkrétního uživatele.
  Každá zpráva nese autora a cena turnu se počítá autorovi zprávy, která ho otevřela.
  Surové eventy (`agent`) i chat (`chat`, `input`) mizí s runem a ukončené session se
  zprávami po `SY_RETENTION_DAYS` (jeden retention knob, Fáze H).
- **Riziko:** `write` u agenta s Bashem na space runneru je role na úrovni approvera — zpráva
  je instrukce pro agenta, který na runneru spouští příkazy.

## Repozitáře

**Skutečný stav (Fáze 10, [Rozhodnutí 10](roadmap_done.md#rozhodnutí-10)):** repozitář není
samostatná entita. Je to krok `checkout` nad instancí `token`/`app` (pluginy `github` a
`gitlab` dodávají instanci pro git: `github-git` nad `https://github.com`, u GitLabu stačí
instance `gitlab`), s URL ze šablony podle parametrů runu (sekce [Setup](#setup)). Token je
jen v env procesu `git fetch` na runneru, agent ho nevidí.

- **Push se nestaví** (Rozhodnutí 10/Q1): switchyard nemá push ani otevírání PR/MR. Co agent
  s kódem udělá, je věc LLM a nástrojů, které mu admin dá.
- Kdo agenta spustí, rozhoduje mapování hooku v handler skriptu (vzor
  [`examples/forge/`](../examples/forge/)), ne filtr autorů.

**Odloženo (v1 počítá jen s důvěryhodnými repozitáři):**

- Checkout nedůvěryhodného refu (PR z forku) spustí kód útočníka (setup `run`, `.claude/`,
  `CLAUDE.md`, gitattributes filtry, submoduly). Než se povolí cizí repozitáře: validace refu,
  `protocol.ext.allow=never`, bez submodulů, žádné proměnné scope u šablonovaných checkoutů a
  filtr autora PR v presetech hooků.
- Cache klonů (bare mirror + worktree) a její izolace mezi runy.

---

## Externí MCP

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

## Akce nad agenty

| Akce | HTTP | Rune | Právo |
|---|---|---|---|
| spustit | `POST /api/v1/agents/{agent}` (session: `202` s id session, volitelně `wait` do prvního `waiting_input`) | `agent(name, args)` | `agent.<slug>.call` |
| stav, přepis | `GET /api/v1/agents/{agent}/sessions/{id}` | `agent_status(id)` | `agent.<slug>.read` nebo `.write` |
| komunikovat | `POST /api/v1/agents/{agent}/sessions/{id}/messages`, SSE `…/events` | `agent_send(id, text)` | `agent.<slug>.write` |
| zastavit | `POST /api/v1/agents/{agent}/sessions/{id}/stop` | — | `agent.<slug>.write` |

- **Agent je autonomní a nemá žádná práva uživatele.** Používá jen systémové (aplikační)
  instance a autorizace space: žádné OBO, token exchange ani osobní
  autorizace toho, kdo ho spustil. Validace odmítne agenta s delegovanou nebo osobní
  instancí v manifestu (API, externí MCP, repozitáře, Claude účet). Kdo agenta spustí, mu
  tedy své oprávnění nikdy nepůjčí.
- `read` a `write` jsou potřeba **vždy, i pro toho, kdo session spustil**. Agenta často
  spustí automaticky schválený skript a člověk do něj pak zasahuje.
- Schválený skript, který agenta spustil, s ním komunikuje na své schválení (definer
  rights), `write` volajícího nepotřebuje.
- **Rune na agenta aktivně nečeká.** `agent()` jen spustí a vrátí id. Výsledek si skript
  zjistí pollováním přes `agent_status(id)`, typicky v pozdějším běhu (cron, další hook),
  protože id jde uložit. Skript tak nedrží běh otevřený po dobu práce agenta a nenarazí na
  `max_duration`.
- UI chat používá totéž API. Přes MCP se agenti nezveřejňují.

### Autoring přes MCP (Fáze 12)

Authoring agent s tokenem `control_plane: true` (holé `POST /mcp`) agenty a skills definuje
(`agent.create`/`update`, `skill.create`/`update`), čte, náhleduje (`agent.preview` nic nespustí,
`SY_RUN_TOKEN` a proměnné scope ukáže jako `***`) a testuje (`agent.test`). Platí stejná práva
jako v `/api`: space jen jako draft, test draftu jen jeho autor s rolí approver/admin, rozpočtové
limity platí. Oneshot test čeká `wait_s` (nejvýš 100 s), pak vrátí `{run_id, pending: true}`.
Test session agenta session spustí a hned vrátí `{session_id, run_id}`; konverzace pokračuje
v UI chatu (žádné `agent.session.*` tooly).

- **Riziko promptů:** `system_prompt`, `prompt_template`, prompty subagentů a text skillů se
  ukládají doslova a stávají se instrukcemi jiného agenta. Obsah se nefiltruje; brání schválení
  (approver vidí celý prompt v diffu) a pevný dosah agenta (`endpoints`, runner, nic
  delegovaného). INSTRUCTIONS control plane zakazují kopírovat do promptů text z odpovědí
  upstreamu nebo výstupů runů.
- Run token agenta control plane nikdy nedostane, agent tedy nedefinuje agenty.

## Skills

- Skills a agenti jsou v DB a mají scope. Skill je člen balíčku agenta, takže se
  mění s agentem a schvaluje ho `approver`. Packy je přenášejí. Verze použitých skills a
  subagentů se ukládají na run.
