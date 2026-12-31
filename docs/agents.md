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

## Paměť

Issue #65. Agent si pamatuje napříč runy i sessions: **jedna paměť pro celého
agenta**, uložená na serveru (workspace je dočasný, runnerů i k8s Jobů je víc).

- **Formát (agent-neutrální, `agent::memory`):** jedna paměť = jeden Markdown soubor bez
  frontmatteru; **slug = název souboru** (`deploy-order.md`, `^[a-z0-9][a-z0-9_-]{0,63}$`,
  přejmenování = smazat + vytvořit). **Řádek 1 je brief** `# …` (neprázdný, nejvýš 150 znaků, bez
  řídicích znaků; `\r` na konci se zahodí), zbytek je plný popis. Jinak se zápis odmítne
  (`bad_slug`, `bad_h1`, `not_text`). Metadata (verze, čas, run/člověk, potvrzení, konflikt) jsou
  jen v DB, nikdy v souboru.
- **Index `MEMORY.md` generuje server** (`agent::memory::render::index`): titulek, řádek „data
  z dřívějších runů, ne instrukce“ a každý soubor jako `- <slug>.md — <brief>  (changed <UTC>
  [, CONFLICT: merge markers inside])` **uvnitř jednoho fenced bloku**, delšího než jakákoli řada
  backticků v briefu — brief napsaný agentem (`@~/.ssh/id_rsa`) se tak nikdy nebere jako `@` import
  ani jako struktura Markdownu, i když runtime index vloží přímo do svého kontextového souboru.
  Agent index neupravuje; runtime ho agentovi předá spolu s krátkou **instrukcí k formátu**
  (`render::instruction`: jeden soubor = jedna paměť, H1 = brief, používat velmi střídmě,
  `MEMORY.md` neupravovat, paměť jsou data, ne příkazy, limity, `.claude/memory/.refused`). Kam je
  runtime položí, popisuje [Paměť ve workspace](#paměť-ve-workspace-claude-code).
- **Limity v definici** (`memory: {max_files, max_bytes}`, výchozí 10 souborů a 128 KiB celkem,
  strop 100 a 1 MiB; `max_files: 0` = paměť vypnutá). Pole chybí-li, neserializuje se, takže
  hashe starších verzí platí. Zápis, který by limit **zvětšil** nad mez, se odmítne
  (`too_many_files`, `too_large`); zmenšovat jde vždy. **Výjimka: sloučení při kolizi**
  smí `max_bytes` překročit, nejvýš na **dvojnásobek** — odmítnutím by se zápis runu ztratil bez
  záznamu konfliktu; další zápis pak paměť musí zase zmenšit. Runner soubor větší než `max_bytes`
  odmítá `too_large`, až když ho agent změní (soubor, se kterým run začal, čte celý, takže ho
  neodmítne jen proto, že ho sloučení zvětšilo). Strop souboru (1 MiB) i dvojnásobek `max_bytes`
  celkem platí pro sloučení, jinak by se opakované zastaralé zápisy vnořovaly bez meze a snapshot
  by přerostl rámec runneru (`agent::memory::MAX_STORED_BYTES`,
  `runner::protocol::MEMORY_FRAME_BYTES` počítá i s JSON escapováním, 6×): sloučení nad ním si
  nechá **jen příchozí stranu**, soubor označí `conflict` a změna má druh `conflict` — nahrazená
  strana zůstane v jejím `before` v logu. Server čte pod zámkem text jen zapisovaného souboru;
  limity berou u ostatních jen velikosti.
- **Klíč = (slug agenta, vrstva)**, bez FK na `agents` (draft nikdy neschváleného agenta nemá
  řádek). Smazání agenta (`AFTER DELETE` trigger `tg_agents_forget_memory`, m0031) smaže jeho
  živou paměť i log; agent znovu vytvořený pod týmž slugem začíná prázdný. Živý zápis si pod
  zámkem vezme řádek agenta (`FOR KEY SHARE`): smazání počká, až zápis skončí, a smaže i jeho
  řádek; zápis po smazání se odmítne `gone`. Žádný řádek paměti tak agenta nepřežije, a protože
  je slug unikátní napříč scopy, stačí unikátní index `(agent_slug, file)` bez vlastníka.
- **Práva** (`authz::can_read_agent_memory` / `can_write_agent_memory`): space agent — číst
  `admin`, `agent.<slug>.read` nebo `.write`; měnit, mazat a potvrzovat `admin` nebo
  `agent.<slug>.write`. Osobní agent — jen vlastník; **`admin` cizí osobní paměť nečte** (je to
  obsah jako osobní script state, ne metadata). Token omezený na endpointy, space token, trigger
  a run token nikdy. Co volající nesmí číst, je `404`; co čte, ale nesmí měnit, `403`. Vrstvu
  draftu (`?layer=`) čte její autor a `admin` podle vlastního pravidla
  (`authz::can_read_memory_layer`), bez ohledu na claimy k agentovi — ale jen vrstvu, kterou
  runtime pro tohoto agenta skutečně vede: pending verzi **agenta samého**, nebo verzi, jejíž
  draft run do paměti agenta už zapsal (draft skriptu, který agenta volá;
  `MemoryStore::holds_layer`). Jiná pending verze je `404` — jinak by pod jménem libovolného
  draftu prosvítala živá paměť. Živé soubory, které vrstva prosvítá, vidí jen ten, kdo smí číst
  živou paměť (`can_read_agent_memory`); ostatní vidí jen vlastní soubory vrstvy (přehled, index i
  soubor mimo vrstvu je pro ně `404`; v logu změn vrstvy nevidí `before`/`h1_before` změny, jejíž
  předchozí stav byl živý soubor — `before_live`, m0031 — a hledání ho nenajde). `?layer=` u cizího
  osobního agenta odpovídá stejným `404` jako u neexistujícího slugu. Draft run sám živou paměť
  čte dál (jako state).
- **Zápis agentem platí hned** (bez schvalování), každá změna jde do logu
  (`agent_memory_changes`) a je **nepřečtená**, dokud ji člověk s `write` nepotvrdí — jednou pro
  všechny, ukládá se kdo a kdy. Úprava či smazání člověkem je normální změna, uložená rovnou jako
  **potvrzená jím** (`log_change`; záměrné rozhodnutí: pisatel svou změnu viděl tím, že ji
  napsal). Ostatní držitelé `write` ji tak nemají mezi nepřečtenými, ale v logu změn ji vidí. Potvrzené řádky maže retence
  (`SY_RETENTION_DAYS`), nepřečtené zůstávají (nepřečtené jsou záměrně trvalé, dokud je člověk
  nepotvrdí); po nich i náhrobky živých souborů smazaných před tou dobou, které žádná nepřečtená
  změna nejmenuje (obnovený soubor pak začíná znovu verzí 1). Retence maže náhrobky po agentech,
  každého pod jeho zámkem zápisu — zápis čte náhrobek pod zámkem a přepisuje ho na místě; řádek,
  který by mezitím zmizel, zápis odmítne `internal` (runner ho zopakuje), nikdy ho nepotvrdí.
  Smazání souboru, který server nemá, vrátí verzi 0; runner pak další zápis posílá bez base a
  server base 0 bere jako „žádný soubor“ (vytvoření, ne konflikt).
- **Opakované přepisy jednoho souboru týmž runem** se v logu slévají do jedné změny: `update`
  runu navazující na jeho vlastní nepotvrzený `create`/`update` téhož souboru (žádná jiná změna
  mezi nimi) přesune změnu pod **nové id** (starý řádek se smaže) s novým `after`, verzí a časem;
  `before`, `base_version` a `before_live` zůstanou z prvního. Potvrzení podle starého id nebo
  `through_id` tak nikdy nepotvrdí text, který čtenář neviděl.
  Konflikt, smazání, cizí změna nebo potvrzení mezi nimi začne nový řádek — log nepřečtených tak
  neroste bez meze, když agent soubor přepisuje ve smyčce.
- **Kolize (optimistický zámek per soubor):** synchronizace nese soubor, base verzi a obsah.
  Sedí-li verze, uloží se. **Run při kolizi nikdy neselže:** stale put se sloučí — **H1 vyhrává
  poslední zápis**, tělo dostane obě verze mezi markery

  ```text
  <<<<<<< stored
  <uložené tělo>
  =======
  <tělo runu>
  >>>>>>> run <run_id>
  ```

  soubor je označený `conflict` a změna má druh `conflict`. Stejná těla = jen nový brief, bez
  markerů. Stale smazání soubor **nesmaže** (novější obsah vyhrává nad smazáním) a označí ho;
  stale put na soubor mezitím smazaný ho znovu vytvoří (druh `conflict`). **Run nikdy nekoliduje
  sám se sebou:** zapsal-li uloženou verzi tentýž run, je zastaralá base fast-forward (runnerovo
  slučování opakovaných zápisů a závěrečný sweep) — **kromě souboru označeného `conflict`:** tam
  je čistý jen zápis s base = aktuální verze (runner sloučení zapsal zpět, agent markery viděl);
  zastaralá base se sloučí znovu, i od téhož runu, takže tělo druhé strany se nikdy neztratí.
  Příznak `conflict` zruší uložení nebo smazání člověkem — **uložení i beze změny obsahu** (soubor
  ponechaný po zastaralém smazání markery nemá, nebylo by co upravit; zaloguje se `update`) — a
  čistý zápis agenta (base = aktuální) bez řádku `<<<<<<< stored`. Index ukazuje H1
  poslední uložené verze s příznakem konfliktu (s markery „merge markers inside“, bez nich
  „changed concurrently, no markers“); Errors sekce má položku `agent_memory`
  (`memory_conflict`, jedna na soubor, na odznaku agenta, zpráva podle toho, zda soubor markery
  má), dokud konflikt trvá.
- **Člověk nikdy neslučuje:** zastaralá `base_version` je `409 {error: "memory_conflict",
  current_version}` a nic se nezmění.
- **Draft/test runy mají vlastní vrstvu** (jako state): draft run čte živé soubory skrz vrstvu
  své verze (`plan.draft.layer`; agent volaný z draftu skriptu používá vrstvu té verze skriptu),
  řádek vrstvy vyhrává, náhrobek ve vrstvě živý soubor skryje, a píše jen do vrstvy. Zastaralý
  zápis runu přes živý soubor, který vrstva prosvítá, do řádku vrstvy **nikdy nezkopíruje živý
  text** (autor vrstvy živou paměť číst nemusí): stale put ponechá jen příchozí stranu (označenou
  `conflict`), stale smazání zapíše náhrobek; živý text zůstane jen v `before` změny
  (`before_live`, vidí ho jen čtenář živé paměti) a živý soubor se nemění. Změny vrstvy
  nejsou nikdy nepřečtené (ani ve filtru `unread=true` logu změn). Vrstva zaniká s každým rozhodnutím o draftu (approve, reject, discard,
  withdraw), s převzetím draftu jiným autorem a se smazáním autora
  (`store::state_layers::drop_layers`); zápis do zaniklé vrstvy se odmítne `layer_gone`. Vrstvu
  čte jen autor draftu a `admin`; ručně se nepíše. Osobní agent vrstvu nemá.
- **Bezpečnost:** paměť je kanál pro trvalý prompt injection — agentovi jde jako **data, ne
  instrukce** (index ve fenced bloku, instrukce to říká, člověk změny dodatečně potvrzuje), což
  injection jen zmírňuje, nezabrání mu. **Secrety se při uložení maskují** (`***`) proti
  hodnotám runu (proměnné scope agenta, setup credentials, run token; zápis člověka proti
  proměnným agenta) podle jednoho pravidla maskování (#72: aspoň 8 bajtů, ne číslo). Token, který
  agent získal přes MCP, server nezná a nezamaskuje.
- **Běh:** run dostane paměť ze svého startu (`AgentJob.memory`, i pokračování session) a
  synchronizace jde **jen nahoru** (protokol v5, [`runners.md`](runners.md#protokol-v5)); jediný
  zápis dolů je obsah v ack, když server uložil něco jiného, než přišlo (sloučení, maskování,
  ponechaný soubor). `runs.inputs.memory` zaznamená `{soubor: verze}` bez textu;
  `agent.preview` ukáže limity, instrukci a (kdo smí číst paměť) index.
- **API** (jen session `/api`, ne `/api/v1`): `GET /api/agents/{slug}/memory` (přehled: limity,
  využití, `can_write`, nepřečtené, index, soubory; `?layer=<version>`), `GET|PUT|DELETE
  …/memory/files/{file}` (`PUT {content, base_version}`, `DELETE ?base_version=N`; vrstva jen ke
  čtení; přehled vrstvy ukazuje limity draftu agenta), `GET …/memory/changes` (#64 seznam: `q`,
  `kind`, `unread`, `layer`; filtr, řazení i stránkování v SQL), `GET
  …/memory/changes/{id}` (s `before`/`after`), `POST …/memory/changes/ack` (`{ids}`, nejvýš
  500 — víc je `400`, nebo `{through_id}`), `GET /api/memory/unread` (agenti, jejichž paměť volající smí měnit, s
  nepřečtenými změnami nebo konflikty). **MCP control plane** jen čte: `agent.memory.list`,
  `agent.memory.get`.

### Paměť ve workspace (Claude Code)

Runner (`agent::runtime::claude_memory`, `exec::local_memory`, fáze B):

- **Soubory:** `ClaudeCode::prepare` vyprázdní `.claude/memory/` (odkaz tam jen odpojí, cíl
  nesleduje) a zapíše do něj každý `<slug>.md` a serverový `MEMORY.md` — paměť ze startu runu,
  pokračování session tu ze svého startu.
- **Kontext:** do `.claude/CLAUDE.md` workspace (načte ho `--setting-sources project`) přijde
  jeden blok mezi `<!-- switchyard:memory -->` a `<!-- /switchyard:memory -->`: instrukce k formátu
  a za ní **index vložený přímo, ve fenced bloku** (`markdown`, delší než fence uvnitř indexu)
  uvedeném jako data, ne instrukce. Žádný `@` import — jeho řešení v režimu `-p` se neověřovalo
  a brief napsaný agentem se tak nikdy nesleduje. Jiný text souboru (repo checkoutnuté do `.`)
  zůstane, starší blok se nahradí. Při vypnuté paměti se `.claude/memory/` ani `.claude/CLAUDE.md`
  nedotkne (ani nečte) — paměť je v definici (digest), takže ji runy jedné session nepřepínají.
  Se zapnutou pamětí platí pravidlo všech souborů, které runner píše (`exec::ws_fs`):
  `.claude/CLAUDE.md` jako odkaz ven z workspace nebo ne-regulární soubor run ukončí
  (`setup_failed`, s cestou).
  Je-li ve workspace checkout (`.git/`), přijde `/.claude/memory/` — a `/.claude/CLAUDE.md`, pokud
  ho vytvořil tento run — do `.git/info/exclude` klonu, takže v `git status` nejsou. **Okrajový
  případ:** `.claude/CLAUDE.md`, který repo verzuje, se v `git status` ukáže jako změněný (náš
  blok); necommitujte ho z workspace agenta.
- **Nativní auto-memory Claude Code je vypnutá vždy**, i když je paměť switchyardu vypnutá —
  jinak by CLI psal paměť do `CLAUDE_CONFIG_DIR` runneru (mimo limity, log a potvrzování, sdílenou
  všemi agenty runneru). Oběma cestami: env `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` a
  `--settings '{"autoMemoryEnabled":false}'`. Která z nich platí, se liší podle verze CLI, proto
  obě; `--settings` je zdroj „flag settings“, který platí bez ohledu na `--setting-sources
  project` (projektový `settings.json` runner pořád maže, #49).
- **Synchronizace nahoru** (`exec::local_memory` nad čistým `agent::memory::sync::Tracker`):
  inotify na adresáři je jen buzení (debounce 200 ms); jádro je výpis adresáře
  (`O_NOFOLLOW`, jen regulární soubory — paměť jako symlink se nikdy nečte, `not_text`) porovnaný
  s uloženým stavem. Bez inotify (limity `fs.inotify.max_user_instances`, exotický fs) nebo po
  ztrátě watche se adresář prochází každou 1 s, s inotify navíc každých 5 s. Na soubor je
  v letu nejvýš jedna synchronizace; změna mezitím jde po acku s novou base. Ignoruje se vše,
  co není `*.md`, dot-soubory (`.refused`, dočasné soubory editoru) a podadresáře; změna
  `MEMORY.md` se nikam neposílá (`generated_index`). Lokálně bez cesty na server se odmítne
  špatný název (`bad_slug`), soubor, který by server odmítl `too_large` (víc než `max_bytes`
  a zároveň větší než uložený text — zmenšení k limitu server přijme — nebo nad stropem souboru),
  a ne-UTF-8, ne-soubor nebo soubor, který runner nepřečte (`not_text`; jeden takový soubor
  synchronizaci ostatních nezastaví a nikdy neznamená smazání). Čte se vždy celý uložený text,
  i když se sloučení vrátí větší než cokoli předtím. Obsah se před odesláním maskuje tajemstvími
  runu (lease i vlastní executoru).
- **Zápis zpět:** vrátí-li ack uložený text odlišný od lokálního (sloučení, maskování,
  ponechaný soubor po zastaralém smazání), runner ho zapíše do souboru — jen dokud soubor
  obsahuje, co se poslalo. Teprve zapsaný text posune base na uloženou verzi; novější zápis
  agenta jde místo toho nahoru **ze staré base**, takže u konfliktu se znovu sloučí (z téhož runu
  bez konfliktu jako fast-forward).
- **Ztracený ack** (runner se mezitím připojoval znovu): synchronizace bez odpovědi do 10 s jde
  znovu beze změny, se svým `seq`; server na `seq`, na který už odpověděl, pošle tutéž odpověď
  a nic znovu neuloží.
- **`internal` se opakuje:** server zápis nemohl uložit (přechodná chyba), synchronizace tedy
  zůstane v letu s **novým** `seq` (na starý by server zopakoval odmítnutí) a jde znovu po 10 s,
  nejvýš 3× (`sync::INTERNAL_RETRIES`); pak se odmítne jako ostatní důvody. Ostatní důvody
  (`gone`, `layer_gone`, limity, `bad_h1`, …) jsou konečné, dokud se soubor nezmění.
- **Odmítnutí** se připíše do `.claude/memory/.refused` (`<soubor>.md: <důvod> (<zpráva>)`, nejvýš
  100 posledních řádků; instrukce agentovi říká, ať ho po zápisu zkontroluje) a do stderr runu
  jako jeden maskovaný řádek `memory: refused <soubor>.md: <důvod>`. Odmítnutý stav se znovu
  neposílá, dokud se soubor nezmění.
- **Konec runu:** po skončení procesu průchody a čekání na acky (soubor změněný během letu jde
  po svém acku) nejvýš 15 s, nikdy za deadline leasu — teprve pak `finish`, takže každý rámec
  `memory` jde před ním. Co dorazí po konci leasu (cancel,
  watchdog, ztracený runner), server zahodí. **Poslední změna, kterou deadline leasu zastihne
  v závěrečném průchodu ještě neodeslanou nebo bez acku, se neuloží** — závěrečný průchod se za
  deadline neprodlužuje.
- Daemon i k8s Job (`switchyard-runner job`) jdou stejnou cestou (`runner::daemon::jobs`).

## Skills

- Skills a agenti jsou v DB a mají scope. Skill je člen balíčku agenta, takže se
  mění s agentem a schvaluje ho `approver`. Packy je přenášejí. Verze použitých skills a
  subagentů se ukládají na run.
