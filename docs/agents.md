# switchyard — agenti

Část návrhu ([`design.md`](design.md)) o běhu AI agentů: workspace, setup, runtime Claude Code,
účet, rozhraní zpráv a zobrazení session. Identita a práva: [`identity.md`](identity.md).

## Workspace

Každý run agenta dostane vlastní kořenový adresář `{runner_workdir_root}/{run_id}/`, který
**není git repo**:

```
{run_id}/
  .claude/
    agents/<slug>.md          ← subagenti z definice (z DB)
    skills/<slug>/SKILL.md    ← skills z definice + z volání (z DB)
    settings.json             ← generované: permissions z allowed/disallowed_tools
  .mcp.json                   ← switchyard endpoint s run tokenem + externí MCP z definice
  <checkouty ze setup kroků>  ← např. app/, infra/
```

Agent startuje v kořeni, takže skills a subagenti platí nad všemi checkouty a do cizího repa
se nic nezapíše. Session pokračující přes `--resume` použije týž adresář (runner ho drží
do `workspace_ttl` od konce session).

## Setup

`setup[]` funguje podobně jako steps v GitHub Actions a vykoná se před startem agenta.
Repozitáře připojené k agentovi (`agent.repositories`) se checkoutují automaticky. Setup je
potřeba jen pro jiný ref, cestu nebo přídavné kroky:

```yaml
setup:
  - checkout: { repository: app, ref: main, path: app }
  - checkout: { repository: infra, branch: "sy/{run_id}", path: infra }
  - run: { cmd: ["make", "deps"], cwd: app, max_duration: 5m }
```

- Klonování, cache a tokeny repozitářů popisuje [`identity.md`](identity.md#repozitáře).
- Setup `run` kroky dostávají credentialy z `env_from`. Agent je dostat nemá, ale soubory po
  setupu (`.npmrc`, git config) čte. Výjimky z I4 viz sekce 10.
- Selhání setupu → run `failed` s kindem `setup_failed`. Agent se nespustí a žádné tokeny se
  nespotřebují.

## Claude Code runtime

Trait `AgentRuntime` (spawn, mapování eventů na společný model chatu, zápis vstupu). V1
implementuje jen `claude_code`.

`claude -p --output-format stream-json --verbose` s `--model`, `--effort`,
`--max-budget-usd`, `--append-system-prompt` (system_prompt), `--mcp-config .mcp.json
--strict-mcp-config`, `--setting-sources project` (načte se jen vygenerovaný `.claude/`,
nikdy `~/.claude` hostitele). Přesná sada flagů se ověří proti pinnuté verzi CLI.

- **oneshot:** prompt = `prompt_template` + prompt volání (případně `/<skill> …`),
  `--json-schema`, výsledek se navíc validuje na serveru (`schema_violation`).
- **session:** `--input-format stream-json`. Zprávy z UI jdou přes server na stdin runneru.
  `waiting_input` po eventu `result`. Konec: Stop, `idle_timeout`, `max_duration` nebo konec
  procesu. Session se po pádu nikdy neobnovuje sama. „Pokračovat“ vytvoří nový run
  s `--resume` ve stejném workspace, ale s **novým resolve**: znovu ověří schválení a hash,
  a pokud nesedí, odmítne. `.mcp.json` se na konci runu maže a při pokračování generuje
  znovu.
- **Účet:** `account` je autorizace s Claude účtem a je povinný, nic se nedědí ze
  stroje. Druhy:
  - `token`: API klíč nebo token předplatného. Runner ho dostane s runem a nastaví env CLI.
  - `runner_login`: CLI použije přihlášení, které na konkrétním runneru už je. Switchyard
    `claude login` **nikdy nevolá** a přihlášení nespravuje. Za jeho stav ručí provozovatel
    runneru. Token stroj neopustí a instance agenta s tímto účtem se dispatchuje jen na ten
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

- v1: chat v UI a `session_send` ze skriptu. Obojí jde přes HTTP API endpointu
  (`/api/v1/{endpoint}/{agent}/sessions`) se stejnými právy jako jakékoli volání endpointu.
- Později: plugin (Slack, Telegram…) jako další napojení. Systém zajistí, že externí
  identita (Slack user) je svázaná s uživatelem switchyardu, a uplatní stejná pravidla jako
  u UI: session používá jen její iniciátor, do sdílené space session zasahují ti s `call`.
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
- Session používá (čte, píše, pokračuje) **jen její iniciátor**. Výjimka je **sdílená
  session** space agenta, do které smí zasahovat ti, kdo smí agenta volat (`endpoint.<slug>.call` endpointu, který ho obsahuje). Sdílená smí být jen
  session agenta bez delegovaných instancí, jinak by ostatní jednali pod delegací iniciátora. Každá zpráva nese autora a náklady se
  počítají autorovi zprávy. Surové eventy se ukládají jen pro debug a mají retenci
  (`SY_EVENTS_RETENTION`, default 30 dní). Souhrn runu zůstává navždy.
