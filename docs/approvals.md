# switchyard — schvalování a verze

Pokračování [`identity.md`](identity.md) §7 (Práva a schvalování): jak se schvalují space
věci a jak se verzují. Odkaz „identity §7, Verze“ míří sem.

## Schvalování (definer rights)

- Jednotkou schválení je **balíček**: skript, agent nebo command spolu se svými skills,
  **subagenty** (vždy členové, nikdy odkaz na cizí balíček) a setupem. Api_calls patří službě
  a schvalují se s její verzí.
  Mění a schvaluje se celý najednou.
- Manifest balíčku staticky vyjmenuje použité instance (API, MCP, repozitáře), commandy a
  jiné balíčky. Runtime nedovolí nic, co v manifestu není.
- **Hash** pokrývá všechny členy, jejich konfiguraci a hashe odkazovaných instancí a balíčků.
  Draft spouští jen **autor aktuální verze** a jen se svými právy. **Draft používá jen
  schválené verze** instancí, definic a autorizací. Neschválenou instanci smí draft volat
  jen s delegovanou nebo osobní autorizací autora, nikdy s aplikační (`app`, space `token`).
  Tak editor nepošle token aplikace na origin, který sám změnil. **Volání space věcí v draftu
  se autorizuje jako volání autora:** autor musí být `approver`/`admin`, nebo mít `call` na
  endpoint, který danou věc pod svým stropem obsahuje. Schválení nese hash, který
  UI zobrazilo, a server ho porovná s aktuálním.
- **Schvaluje `approver`, výhradně v UI** (session), nikdy přes MCP, token ani CLI. Čtyři oči (schvalovatel ≠ autor změny) jsou volitelné nastavení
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

## Verze

- **Identita:** objekt má stálé **id objektu** (uuid), každá verze má vlastní **id verze**
  (uuid) a čas vytvoření. Všechny verze objektu `cyberscore` sdílejí id objektu. Odkazy mezi
  objekty (piny) míří na id verze, run zaznamenává id verzí, na kterých běžel.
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
