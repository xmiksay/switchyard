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
  jen s delegovanou nebo osobní autorizací autora, nikdy s aplikační (`app`, space `token`) —
  s výjimkou O2 níže.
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
  triggeru (`422`), při schválení každé nové verze balíčku ve stromu (schválení projde,
  trigger dostane `problems`, [Rozhodnutí 3](#rozhodnutí-3)) a při každém spuštění. Nemají
  vlastní práva.
- **Tajemství procesu** (proměnné scope ve `vars`, token externího MCP, git token checkoutu)
  dostane jen balíček svého scope: space balíček jen space proměnné a jen schválený (nebo draft
  jeho approver/admin autora), osobní jen proměnné svého vlastníka. Osobní kontext používá space
  instance jen voláním přes server (api_call nebo schválený space balíček). Checkout míří na
  instanci (má scope), nikdy na delegovanou ([Rozhodnutí 12](#rozhodnutí-12)).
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
  v závislých instancích, balíčcích **a endpointech** (2c: nový tool v endpointu tak vždy
  projde schválením). **Sada změn** je tranzitivní uzávěr čekajících verzí
  spočtený při schválení. `approver` ji schválí jedním krokem a celá sada se přepne
  **v jedné transakci**, takže nikdy neběží nová služba se starým balíčkem.
- Sada se schvaluje nebo zamítá celá. Zamítnutí zahodí čekající verze sady, schválené dál
  běží.
- Schvalovací obrazovka vždy ukazuje **diff proti schválené verzi**, včetně změn
  v závislostech (path, origin, tools, prompt…).
- Run si pamatuje id verzí, na kterých běžel. Návrat ke starší verzi je nová čekající verze
  se starým obsahem.
- Osobní prostor verze nemá a změna platí hned.
- **Smazání** space věci je čekající verze (tombstone), platí až schválením (2c).
- **Credential, client secret a expirace** nejsou součást verze ani hashe (2c): u schválené
  autorizace / aplikace je `admin` mění hned, u dosud neschválené jedou s draftem a při
  schválení se zapečetí do živého řádku. Revokace autorizace je okamžitá.
- **Výjimka pro autora s právem schvalovat (2c, O2):** neschválenou instanci s aplikační
  autorizací smí draft volat, je-li autor `approver` nebo `admin` (sadu by si stejně mohl
  schválit), i když instanci ve stejné sadě změnil někdo jiný. Nikdy neschválená autorizace se nepoužije nikdy.

## Rozhodnutí 2c

Implementace schvalování a verzí (roadmap Fáze 2c, cílený návrh nad kódem):

- **Živé tabulky drží jen schválený stav** (T1). Draft je obsah čekající verze (`versions`,
  kanonický JSON bez secrets) s piny (`version_pins`) na verze závislostí; rozhodnutí sad
  audituje `change_sets`. Space řádek vzniká jen schválením (`CHECK` space ⇒ `version_id`),
  osobní prostor verze nemá. Verzují se služba (s api_cally), externí aplikace, autorizace,
  instance, skript (balíček `kind = rune`) a endpoint.
- **Kaskáda:** změna závislosti dá závislým objektům (instance → skript → endpoint) novou
  čekající verzi s novým pinem, takže přidání toolu do endpointu je vždy jeho nová verze ke
  schválení. **Sada změn** = souvislá komponenta čekajících verzí propojených referencemi
  (ze schváleného i čekajícího obsahu), počítá se při čtení a schválení.
- **Smazání** je čekající tombstone. Space službu, na kterou odkazuje space instance (schválená
  i čekající), smazat nejde: draft delete skončí `400` s názvem instance a instanci je nutné
  smazat napřed (2b; **rozhodnuto ve 2c**: služba space instance s sebou nebere). Osobní
  instance se odpojí až při schválení.
- **Schválení** jen session v UI (`approver` / `admin`), nese hash sady, který UI ukázalo
  (jiný → `409`). Sada se materializuje přes běžné store v **jedné transakci**, ověří
  (pack pravidla + plán každého space endpointu; chyba → `422`, nic se nezapíše) a generace
  se zvedne jednou. Zamítnutí a zahození (editor) uzavřou celou sadu.
- **Čtyři oči:** `SY_APPROVAL_FOUR_EYES`, výchozí vypnuto; zapnuté = autor žádné verze sady ji
  nesmí schválit. **Autor = poslední editor** (rozhodnuto ve 2c, B3): skutečná úprava cizí
  čekající verze převezme autorství a dřívější autor pak sadu schválit smí; verze z CLI
  (`author = NULL`) nikoho neblokuje. Uložení beze změny (obsah shodný s čekající verzí) je
  no-op: nevznikne nová verze a nezmění se autor ani `updated_at`, takže si autorství nikdo
  nepřevezme opětovným uložením.
- **Uložit a schválit (Fáze H):** při vypnutých čtyřech očích smí `approver`/`admin` space
  změnu uložit a rovnou schválit (`?apply=true` na zápisové routě, tlačítko „save and approve“,
  u mazání „delete now“; `GET /api/me` → `can_apply`). Návrh a rozhodnutí proběhnou v **jedné
  transakci** stejnou cestou jako běžné schválení (`versioning::propose_and_apply`): verze,
  piny a hash zůstávají, `change_sets` řádek má `decided_by` = autor a `applied_directly =
  true` (historie objektu ho ukazuje). Sada s cizí čekající verzí je `409` (schvaluje se
  v Changes), nevalidní `422`, se zapnutými čtyřmi očima nebo bez práva schvalovat `403` — a nic
  se nezapíše. Jen session; MCP control plane, CLI a `plugin apply` dál jen navrhují.
- **Zápis:** `editor` a `admin` navrhují space drafty (API, MCP control plane, `import
  --space`, `make seed`); autorizace, externí aplikace a credentialy dál jen `admin`.
  Credential, client secret a expirace nejsou součást verze (T7): u schváleného objektu se
  zapíší hned do živého řádku, u neschváleného jedou s draftem zapečetěné
  (`versions.sealed`) a při schválení se přepečetí. Revokace je okamžitá. **Hash verze ani
  sady nekryje `versions.sealed` ani `versions.expires_at`** (rozhodnuto ve 2c): admin smí
  secret či expiraci nové autorizace / aplikace změnit i poté, co schvalovatel sadu viděl,
  a hash zůstane stejný. Credentialy jsou mimo verzi a mění je jen `admin` (T7). CLI nikdy
  neschvaluje; v testech schvaluje pomocník přes `authz::Approver::for_tests`.
- **Draft běh** (test-run nad čekající verzí cíle nebo endpointu) smí jen autor aktuální
  verze. Plán vzniká nad sadou zmaterializovanou do vrácené transakce. Instance, která (nebo
  její služba, autorizace či externí aplikace té autorizace) se liší od schválené, jede jen s `delegated` / `none`, jinak
  `unapproved_instance`; **výjimka O2:** autor s rolí `approver` / `admin` smí i aplikační
  autorizaci (`app`, space `token`). O2 rozhoduje **role spouštějícího, ne autorství**
  (rozhodnuto ve 2c, `server::api::draft_run::classify`): autor kontroluje jen verzi, kterou
  spouští, kdežto plán pokrývá celou sadu. Aplikační credential tak může dojít i na instanci
  (a její origin), kterou ve stejné sadě změnil jiný editor; přijato, protože takový autor by
  sadu stejně mohl schválit. Nikdy neschválená autorizace ani externí aplikace se nepoužije. Schválená
  space instance se volá jako volání autora (B1): `approver` / `admin`, nebo `call` na
  schválený endpoint, který ji pod svým stropem obsahuje, jinak `draft_call_denied`.
- **Stav draft běhu (O1):** vrstva draftu klíčovaná id čekající verze (design §5). Čtení
  propadá do ostrého stavu, zápisy a mazání (tombstone) zůstávají ve vrstvě napříč běhy
  téže verze; vrstva zanikne rozhodnutím o verzi. Limit klíčů platí zvlášť pro vrstvu.
  **Změna autora vrstvu vyprázdní (#84):** čekající verze se upravuje na místě (id = vrstva
  zůstává) a autorem je poslední editor; převezme-li draft jiný editor, vrstva se smaže v téže
  transakci návrhu (`VersionStore::update_pending`), dřív než ji nový autor může číst — jinak by
  četl, co uložily draft běhy předchozího autora (třeba stažené jeho delegovanými credentials).
  Nový autor začíná s prázdnou vrstvou (čtení dál propadá do ostrého stavu); autor, který
  upravuje vlastní draft, i kaskádové přepnutí pinů (autor zůstává) vrstvu ponechají. Smazání
  se nezapisuje do `state_changes` (ten audituje úpravy jednotlivých položek člověkem), stejně
  jako zánik vrstvy rozhodnutím. **Každá** operace nad vrstvou — `state_*` draft běhu, dávka
  `$SY_STATE` draft commandu na jeho konci, čtení i úprava přes `/api/state` — nese autora, pro
  kterého byla autorizována (`DraftLayer`: draft běh autora při startu, `/api/state` autora, jak
  ho viděl), a ověří ho spolu se stavem `pending` pod zámkem řádku verze (`FOR SHARE`,
  `state_layers::layer_alive`). Běh, který ještě běží, když draft převezme jiný editor (nebo když
  se o něm rozhodne), tak do vrstvy nic nezapíše ani z ní nic nepřečte, dokud se okolnosti
  nezmění: skript dostane `draft_layer_gone`, command skončí chybou `draft_layer_gone` a
  nezapíše nic, `/api/state` odpoví `404`. Kontrola je „verze je `pending` a autorem je ten, pro
  koho běh startoval", ne epocha vrstvy: převezme-li draft B a pak zpět A, běh A spuštěný před
  převzetím kontrolou zase projde — vidí ale jen to, co A zapsal od návratu (obě převzetí vrstvu
  vyprázdnila), nic z dat B (#85). Každé rozhodnutí — schválení, zamítnutí, zahození i stažení
  (withdraw: `ON DELETE CASCADE` na verzi) — smaže řádky vrstvy ve své transakci; smazání
  uživatele smaže vrstvy jeho draftů (drafty zůstanou bez autora, `drop_layers_of_author`), jinak
  by je zdědil další návrh bez autora (CLI), který změnu autora nevidí; bere nejdřív zámek
  draftů jako návrh, pak zamkne řádky verzí a položky maže až dalším příkazem (jeho snímek vidí
  i zápis, na který čekal). Co zůstalo z doby před #85, smaže migrace m0026: vrstvy
  rozhodnutých verzí a vrstvy verzí bez autora, do kterých zapsal draft běh (`runs.state_layer`;
  draft běží jen autorovi, takže verze bez autora z CLI — `make seed`, `import --space`,
  plugin — vlastní draft běh nemá a její vrstva zůstane), pokud do ní po startu posledního draft
  běhu nezapsal admin přes `/api/state` (řádek `state_changes`; draft autora převzatý z CLI má
  vrstvu převzetím vyprázdněnou, takže v ní je jen to, co zapsal admin). Vrstva smazaného autora
  psaná jen přes `/api/state`, s běhy smazanými retencí nebo upravená adminem po posledním běhu
  zůstane do rozhodnutí o draftu. Pořadí zámků:
  řádek verze, pak (zápis) advisory zámek prostoru, pak položky; převzetí i rozhodnutí zamknou
  řádek verze (`UPDATE`) před smazáním položek a advisory zámek stavu neberou — cyklus nevznikne
  a zápis čekající na dlouhý návrh nedrží zámek prostoru.
- Run nese `draft`, id verzí, na kterých běžel, a vrstvu stavu.

## Rozhodnutí 2d

Endpointy, HTTP API a runy (roadmap Fáze 2d, cílený návrh nad kódem); **O1–O3 rozhodl uživatel**:

- **O1 – `endpoint()` ze schváleného space skriptu je definer rights.** Manifest `endpoints`
  (`script_endpoints`, I1 rozšířená) je součást schválené verze skriptu s pinem na verzi B,
  takže volající skriptu nepotřebuje `call` na B. Strop, aliasy a limity B platí vždy
  (`unknown_tool` pro původní jméno aliasovaného toolu i pro metodu nad stropem B, nic neodejde).
  Osobní skript nad space B ověří `call` vlastníka na B při každém volání (`endpoint_denied`);
  draft podle B1 (`draft_call_denied`, B ve stejné sadě smí autor).
- **O2 – vnoření ve schváleném space endpointu je definer rights.** Kdo smí volat A, volá i
  tooly vnořeného B přes A, bez vlastního `call` na B; strop B se s A neporovnává (B si nese
  svůj, žádná `422` kvůli stropu). `tools/list`, OpenAPI i `/api/v1` ukazují všechny schválené
  tooly B každému, kdo smí volat A, i space tokenu s `[a]`. **Výjimka proti eskalaci:** osobní
  endpoint vnořující space B ověří `call` vlastníka na B při každém `tools/list` i volání
  (`PlannedTool::gate`, `EndpointPlan::visible_tools`); bez něj tooly B chybí. Draft: B1.
- **O3 – run rodiče A + podřízený run B (strom).** Run rodiče nese vstup a výstup
  (`target_kind = endpoint`), podřízený run (`parent_run_id`, `channel = nested | script`)
  volání. Run čte, kdo má `review` na jeho endpoint **nebo na endpoint kteréhokoli předka**
  (`runs.review_lineage`): log z B teče nahoru do A, reviewer B run rodiče A nevidí.
- **Kaskáda a pořadí:** reference `endpoint → endpoint` a `skript → endpoint` jsou součást
  obsahu verze, takže změna B dá čekající verzi všem endpointům, které ho vnořují, a skriptům,
  které ho volají (a jejich endpointům); sada se přepne v jedné transakci. Kaskáda, zápis
  verzí i materializace jdou v **pořadí závislostí** (`model::graph`), ne podle druhu; cyklus
  (`a → b → a`, `a → skript → a`) odmítne návrh i pack (`422`), žádná verze nevznikne.
- **Smazání vnořeného endpointu:** tombstone space B, který vnořuje nebo volá schválený space
  objekt, skončí `422` (FK `NO ACTION`); osobní položky, aliasy a manifesty nad space B se při
  smazání odpojí (osobní objekt se zúží, nikdy space neblokuje).
- **Sdílený budget `endpoint()`** (rozhodl uživatel): volání `endpoint()` samo stojí jedno
  volání runu skriptu; podřízený run dostane **těsnější** ze zbytku budgetu rodiče (volání,
  bajty, stránky — `BudgetMeter::remaining`) a budgetů toolu B, a po skončení se jeho volání,
  bajty a stránky **připíšou** rodiči (`BudgetMeter::charge`). Celý strom tak nepřekročí limity
  rodiče a metry runu rodiče jsou součty stromu; hodnota se podruhé nepočítá. Wall clock hlídá
  deadline rodiče. Vnořený tool (O2) skládá budgety A a B už v plánu.
- **OAuth token s audience MCP platí i na `/api/v1`** (rozhodl uživatel): token vydaný pro
  `{base}/mcp/{slug}` dosáhne na `/api/v1` téhož endpointu (`resource_grants`), pro
  `{base}/mcp` na všechny, které smí uživatel volat — stejné granty jako na MCP, žádná zvláštní
  audience pro HTTP API.
- **Systémové tokeny nejsou definice:** space token vydává a odvolává `admin` hned, neverzuje se.

## Rozhodnutí 3

Cílený návrh Fáze 3 (hooky a cron) nad kódem 2d; rozhodnutí uživatele mají přednost.

- **Triggery nejsou verzované (T8).** `hook` a `schedule` mění `admin` (space) nebo vlastník
  (osobní) hned, jako space token. Schvaluje se jen to, co spouští: živé tabulky drží jen
  schválený stav, takže neschválený skript produkce nikdy nespustí.
- **O1 — cíl je přímo schválený skript** (hook i cron), ne endpoint + tool. Run jede nad
  syntetickým *plánem balíčku* (`resolve::build_script_plan`, `PlanKind::Script`): skript jako
  jediný tool, jeho manifest (`script_instances`, `script_endpoints`), jeho rozpočty a
  `wall_clock`, **bez stropu** (manifest schváleného skriptu = definer rights).
  `runs.target_kind = script`, `runs.endpoint_slug` NULL, `caller_kind = hook | schedule`,
  `caller_id` = slug triggeru (i u podřízených runů). Triggery jsou od Fáze H jen ve space
  (osobní hooky a crony, `script.<slug>.call` a trigger grant odpadly) a smí jen space skript.
- **Kdo čte runy, doručení a spuštění:** `admin` a nová exact-match práva z IdP
  `hook.<slug>.review` / `schedule.<slug>.review` (run bez iniciátora). `approver` bez review
  nečte. Podřízené runy (`endpoint()`) se řídí pravidlem
  2d: log teče nahoru ke čtenáři kořene.
- **Statická kontrola (T9):** skript existuje a jde naplánovat, hook přijme `{}` (doručení je
  `event()`), cron jeho `args`, a nic, kam skript dosáhne (manifest, tranzitivně každý endpoint z
  `endpoints` manifestu celý), nepoužívá `delegated` autorizaci. Uložení nebo zapnutí, které neprojde, je `422` se všemi
  problémy; vypnutý trigger se uloží s nimi.
- **O2 — schválení, které trigger rozbije, projde.** `versioning::approve` po materializaci
  v téže transakci přepočítá všechny triggery (`trigger::recheck_all`) a uloží jejich
  `problems` (UI „broken“). Trigger se tiše nevypíná: každé spuštění s problémem skončí
  `refused` s důvodem, run nevznikne a delegovaná instance se nikdy nepoužije. Každé spuštění
  kontroluje znovu naživo (uložené `problems` jen zobrazuje a přepíše výsledkem), takže problém
  zmizí při další kontrole (uložení triggeru, další schválení nebo spuštění), pokud už neplatí.
  Chyba čtení definic při spuštění se neukládá (interní chyba,
  doručení hooku se zkusí znovu). Smazání
  cílového skriptu trigger odpojí (`script_id` NULL), je pak broken.
- **O3 — přehrání (S7):** uložené doručení přehraje jen ten, kdo ho smí číst (`admin`,
  `hook.<slug>.review`), a navíc platí pravidla draft běhu (draft
  spouští jen autor jeho čekající verze). Ostatní smí jen vložený payload. Přehrání je
  testovací run (`channel = test`) nad draftem skriptu, je-li čekající, jinak nad schváleným
  skriptem s test-run právy přehrávajícího; ověření se přeskočí, `delivery_id` má prefix
  `replay:` a doručení se nemění.
- **O4 — `state_*` se jako zápis pro retry nepočítá.** Retry hooku jen před prvním dispatchem
  api_callu s `access = write` kdekoli ve stromu runu (`runs.first_write_at`); idempotenci
  stavu řeší skript (`scripting.md`).
- **O5 — dedupe i na tělo, když podpis nekryje timestamp.** Hlavička `delivery_id` (např.
  `X-GitHub-Delivery`) podepsaná není: zachycené doručení by šlo poslat znovu s novým id a spustit
  nový run. Hook bez podepsaného timestampu (`hmac` bez `timestamp`, `token`) proto deduplikuje na
  `(hook, delivery_id)` **i** na `(hook, sha256(body))` — i po retenci doručení, otisk těla
  zůstává v `hook_seen_bodies` (Fáze H; rotace secretu ho maže): stejné tělo
  s novým id je `200 duplicate` bez runu. Oba klíče jsou unikátní indexy
  (`hook_deliveries.body_sha256`, částečný), takže souběžná doručení téhož těla uloží jedno.
  Hook s podepsaným timestampem deduplikuje jen na `delivery_id` — replay omezuje okno (retence
  ≥ okno) a stejné tělo smí legitimně přijít znovu. Cena: odesílatel bez timestampu, který
  posílá opakovaně identické tělo (např. stejný `ping`), dostane jen první. Ruční
  redelivery (`POST /api/hooks/{slug}/deliveries/{id}/redeliver`) znovu zařadí uložené
  doručení a dedupe příjmu neprochází.
- **Odloženo:** `overlap: queue`, `catch_up: last`, sekundové pole cronu, hooky a crony v
  packu / pluginu (F5, sloupec `source_plugin_id` existuje), hooky v MCP control plane a CLI
  (nesou secret, I4), globální rate limit, víc replik.

## Rozhodnutí 4

Cílený návrh Fáze 4 (commandy na serveru) nad kódem F3; rozhodnutí uživatele mají přednost.
Script-facing strana je v [`scripting_commands.md`](scripting_commands.md).

- **Command je balíček** (`ObjectKind::Command`, mezi instancí a skriptem). Hash verze kryje
  argv, parametry (`pattern`, `allow_dash`), `env`, `env_from` (pin na verze instancí) a limity.
  Změna instance v `env_from` kaskáduje novou čekající verzi commandu a dál do skriptů a
  endpointů, které ho používají. Živá tabulka `commands` drží jen schválený stav a server
  spouští jen řádky z ní: neschválený argv v produkci nikdy neběží.
- **Jen space.** Osobní command server odmítne (`422 personal_commands_need_runner`, i v packu
  a ve storu); přijde s runnerem (F6). Osobní skript na space command dosáhne jen přes
  `endpoint()` na endpointu, který command uvádí (platí `call` vlastníka, 2d O1).
- **O1 — vždy zapnuté, bez allowlistu cest.** Kdo command schválí, fakticky dovolí spustit
  program na serveru (uid a síť serveru). Schvalovací obrazovka u commandu ukazuje štítek
  **„spouští proces na serveru“** a diff argv po prvcích. Provozu se doporučuje
  `SY_APPROVAL_FOUR_EYES=true`.
- **O2 — neschválený command** (nový nebo změněný, i command, jehož `env_from` instance, její
  služba, autorizace nebo app je v sadě změn, a draft skriptu, který takový command volá)
  spustí test-runem **jen autor draftu s rolí `approver`/`admin`**; editor má jen náhled argv
  (`POST /api/commands/{slug}/argv` nic nespouští, smí každý `member`). Nikdy neschválená
  autorizace v `env_from` se nepoužije nikdy. Schválený, nezměněný command v draftu běží, jak
  by ho autor spustil v produkci (B1): `approver`/`admin`, nebo `call` na schválený endpoint,
  který command uvádí. Přímý test-run schváleného commandu (`/api/commands/{slug}/test`) smí
  `approver`/`admin`.
- **O3 — každý command je zápis — překonáno** [deklarovaným přístupem (#52)](#deklarovaný-přístup-52):
  command dnes deklaruje `read`/`write` (výchozí `write`) a endpoint se stropem `read` uvede
  command `read`; skript `read` volá jen command `read`. *Původní znění (neplatí):* endpoint se
  stropem `read` command neuvede, skript pod ním ho přes manifest volat smí (definer rights).
  **Platí dál:** run commandu (i `read`) označí první zápis (`runs.first_write_at`, celý strom)
  **před spawnem**, fail-closed: neuložená značka = proces se nespustí. Doručení hooku se po
  commandu nikdy neopakuje — i když command skončil `expired` (konzervativní).
- **`env_from` jen `token` nebo `app`.** `delegated` (token volajícího nemá v procesu co dělat)
  a `none` (není co předat) plán odmítne; kontroluje se při každém draftu (plán každého space
  commandu) i schválení. Pack instance importuje jako `none`, takže command s `env_from` jde
  schválit až s instancí navázanou na autorizaci.
- **Odloženo:** osobní commandy, `runner`, `image` (F6/F9), živý stream výstupu (O5, F6),
  stdin, landlock/bubblewrap/síťová izolace. Commandy v MCP control plane: **hotovo ve F12**
  ([Rozhodnutí 12](#rozhodnutí-12)); tam také `env_from` nahradily proměnné scope — body o
  `env_from` výše jsou historie. Fáze 6 změnila
  command na skript jen pro runnery ([Rozhodnutí 6](#rozhodnutí-6)); argv a `allow_dash` výše
  jsou historie.

## Rozhodnutí 5

Cílený návrh Fáze 5 (pluginy) nad kódem F4; rozhodnutí uživatele mají přednost. Formát a toky
jsou v [`plugins.md`](plugins.md).

- **Plugin nemá výjimku.** Instalace, aktualizace i konfigurace (`plugin::apply`, jen `admin`,
  z CLI autor `None`) navrhne **pending verze** jako každá jiná změna; platí
  `SY_APPROVAL_FOUR_EYES`. Objekty pluginu jsou propojené referencemi, takže obvykle tvoří jednu
  sadu změn. Po instalaci je `editor` upravuje jako drafty a volání řídí `endpoint.<slug>.call`.
- **Původ mimo hash.** `versions.source_plugin_id` se do hashe nepočítá a nová verze ho dědí
  z živé hlavy (úprava editorem plugin neodpojí; náhrobek ho nepředá nováčkovi se stejným
  slugem). Materializace ho propíše do živého řádku (a api_calls služby). Schvalovací obrazovka
  ukazuje štítek „z pluginu github 1.0.0“ a běžný diff.
- **O4 — plugin vlastní své objekty.** Další `apply` přepíše ruční úpravu obsahem manifestu;
  rozdíl vidí schvalovatel a může ho zamítnout. Instance si ale drží autorizaci a origin, které
  navázal člověk (I5): `apply`, které by origin autorizované instance posunulo, je `422`.
- **Kolize** s čímkoli, co nepochází z téhož pluginu (space hlava i pending, osobní objekt,
  api_call jiné služby, hook), je `409 plugin_conflict` se seznamem; nic se nezapíše, ani v
  náhledu. Opakované `apply` téže verze je no-op.
- **Hooky pluginu** nejsou verzované (`admin`, hned): vznikají vypnuté, bez cíle a secretu;
  aktualizace mění jen `verify` (a popis), secret, cíl a `enabled` zůstanou. Hook, který
  manifest už nemá, se smaže.
- **Secret konfigurace** (`token`) jde jen přes session: neschválená autorizace ho nese ve
  `versions.sealed`, schválené se credential vymění hned (T7). CLI secrets nepřijímá.
- **Odinstalace = náhrobky** pro každou space hlavu s tímto původem (nikdy neschválený draft se
  stáhne); hooky se smažou hned. Řádek pluginu má stav `uninstalling`, dokud schválení náhrobků
  neodstraní poslední živý řádek, který na něj ukazuje (`PluginStore::sweep` v transakci
  schválení). Když by space bez objektů pluginu neprošel validací (endpoint uživatele ho
  vnořuje), je to `422` a nic se nestane. Zamítnutí nechá `uninstalling`; nové `apply` vrátí
  `installed`.
- **O1 — jen space.** Osobní instalace je odložená (`ck_plugins_space_only`, sloupce scope
  zůstávají).

## Rozhodnutí 6

Cílený návrh Fáze 6 (runnery) nad kódem F5; rozhodnutí uživatele mají přednost. Protokol a
provoz runnerů v [`runners.md`](runners.md), script-facing strana v
[`scripting_commands.md`](scripting_commands.md).

- **O1 — commandy běží jen na runnerech.** Server od F6 nespouští žádný proces (`serve` nemá
  `LocalExecutor`, `SY_SERVER_COMMANDS` neexistuje; `SY_MAX_COMMANDS`/`SY_COMMAND_WORKDIR` a
  limity procesu přešly do `SY_RUNNER_*` daemonu). Selektor `runner: {labels}` je **povinný**
  u každého commandu (space i osobního, i v packu); bez online runneru run čeká do `queue_ttl`
  → `expired`. Command je **seznam shellových řádků** (`script`, jako job v GitLab CI) spuštěný
  jako jeden `/bin/sh -e` skript přes shim `__exec`; typované parametry jdou **jen jako proměnné
  prostředí** (název parametru = název proměnné, nikdy do textu skriptu). Argv šablona a
  `allow_dash` odpadly; náhled je `POST /api/commands/{slug}/preview` (skript + prostředí,
  credentialy `***`). Git checkout ve F6 není (přijde s `setup` v F7). Echo `$ <řádek>` před
  každým řádkem jde na stdout prokládaně s výstupem, výsledkem commandu je celý stdout log.
- **Runner není verzovaný** (jako hook): mění se hned, space runner `admin`, osobní vlastník.
  Command s `runner` je dál balíček: **labely jsou v hashi verze**, takže změna labelů je nová
  čekající verze. Schvalovací obrazovka u commandu ukazuje štítek **„spouští proces na runneru
  s labely …“**.
- **Osobní commandy** existují (vlastník, bez verzí, jen na jeho osobních runnerech). Scope
  pravidla se nemění: proměnné scope (F12), setup instance a manifesty jen ve vlastním scope,
  takže space tajemství nikdy neodejde na osobní runner.
- **O2 — restart serveru** run na runneru ukončí `interrupted`, runner po připojení dostane
  `cancel`. Pokračování přes restart až s F8.
- **O3 — runner token** má klouzavou platnost `SY_RUNNER_TOKEN_TTL_DAYS` (90) a obnovuje se jen
  přes WebSocket (`token_refresh`/`token`/`token_ack`); offline déle než TTL = nová registrace.
- **O4 — žádné `RUN_AS`.** Jen dokumentace a varování v logu: daemon pod vyhrazeným
  uživatelem, token `0600`, kód commandu má práva daemonu. Space runner spouští jen schválené
  commandy (a drafty approver/admin autora), neschválený kód ostatních běží na jejich osobních
  runnerech.
- **O5 — osobní runnery ve výchozím stavu zapnuté** (`SY_PERSONAL_RUNNERS=true`), vypínač pro
  celý systém.
- **O6 — draft space commandu** smí na space runneru spustit jen autor draftu s rolí
  `approver`/`admin` (pravidlo F4/O2 beze změny), run je označený jako draft. Editor má jen
  náhled.
- **Odloženo:** k8s Job, `image` a jednorázový job token (F9); `stdin`, `waiting_input` (F8);
  obnova tokenů runu přes lease (F7); přegenerování tokenu existujícího runneru (smazat a
  registrovat znovu); více replik serveru; sandbox na runneru; samostatný image runneru (F9).

## Rozhodnutí 7

Fáze 7 (agent oneshot, skills, subagenti, setup, `$SY_RESULT`, stav pro commandy): rozhodnutí
Q1–Q8 jsou v [`roadmap.md`](roadmap.md#rozhodnutí-7). Pro schvalování z nich plyne:

- **Agent a skill jsou balíčky** (`ObjectKind::Agent`, `::Skill`), schvalují se celé: hash kryje
  model, prompty, nástroje, endpointy, skills, subagenty, setup (URL, ref, instance), labely
  runneru, limity a `output_schema`. Změna skillu, endpointu nebo setup instance vyvolá kaskádou
  novou čekající verzi agenta (a skriptů s manifestem `agents`).
- **Schválení plánuje každého space agenta** (`versioning::check`): nic delegovaného ani
  tranzitivně přes endpointy, setup instance `token`/`app` na originu checkoutu (I5) — jinak
  `422` a nic se nezapíše.
- **Command:** `setup`, `output_schema` a `state` (`read`/`write` klíče) jsou v hashi a vidět
  v diffu; stávající commandy mají `output_schema: {}`.
- **Draft agenta** na space runneru spustí jen autor s rolí approver/admin (O6); editor má
  náhled (`/api/agents/{slug}/preview`).
- **`agent_status()` je definer rights (záměrně):** skript s agentem X v manifestu čte libovolný
  run X ve svém scope (i runy jiných uživatelů přes `/api/v1/agents/X`) bez `agent.X.read`; kdo
  smí volat endpoint skriptu a zná id runu, vidí jeho výsledek. Schválením manifestu `agents`
  approver tohle čtení povoluje.
- **S6 přijatý:** `agent.<slug>.call` agenta s Bashem na space runneru je fakticky role
  approvera — doporučení: úzké `allowed_tools` a `SY_APPROVAL_FOUR_EYES=true`.

## Rozhodnutí 12

Fáze 12 (MCP control plane pro commandy, agenty a skills; proměnné scope). Celé zadání
a otázky jsou v [`roadmap_done.md`](roadmap_done.md#rozhodnutí-12). Pro schvalování z nich plyne:

- **`env_from` je zrušený** (v commandu i v `setup.run`). Náhradou jsou **proměnné scope**
  (`scope_vars`): tajné `NAME = hodnota` space (zapisuje `admin`) nebo osobního prostoru
  (vlastník), **neverzované** jako credentialy — změna platí hned, bez schválení. Hodnota je
  zapečetěná a jen pro zápis; žádné API, MCP ani UI ji nevrátí.
- **Definice proměnné jmenuje** (`vars: [NAME]`, jen jména). Jména jsou v hashi a v diffu, takže
  approver vidí, která tajemství balíček dostane. Space balíček čte jen space proměnné, osobní jen
  vlastníkovy; chybějící proměnná run odmítne `missing_var` dřív, než cokoli běží.
- **Proměnná se mění bez schválení** (jako credential instance): kdo smí space proměnnou
  zapsat (`admin`), smí změnit, co schválený command dostane — schválení kryje kód, ne hodnotu.
- **MCP control plane** zapisuje commandy, agenty a skills se stejnými právy jako `/api`
  (space jen jako draft) a test-runuje je stejně (draft jen autor s rolí approver/admin, O6).
  Neschvaluje, nemění instance, autorizace ani hodnoty proměnných (`var.list` jen jména), hooky,
  plány ani import packu. `permission_mode: bypassPermissions` je povolený stejně jako v `/api`.
- **Prompty a skills z MCP** se ukládají doslova; ochranou proti prompt injection je schválení
  (approver vidí celý prompt v diffu) a pevný dosah agenta (`endpoints`, runner), ne filtr obsahu.

## Deklarovaný přístup (#52)

Issue #52 (z produkčního testu: skript `cron-host-info` pod endpointem se stropem `read` spustil
command). Strop platil pro `api()`, ne pro `command()`/`agent()` (definer rights), a skript ani
command nemohl říct, že jen čte.

- **Přístup je deklarace autora, ne odvození.** `access: read | write` mají api_call (jako
  dosud), skript a command (nově, sloupec m0018, výchozí `write`, existující řádky `write`).
  Agent je vždy `write`, deklarovat nejde. Ve space za deklaraci ručí approver, který čte Rune
  nebo shell; `access` je v hashi verze, změna je tedy schvalovaná změna. Analýza AST skriptu
  ani manifestů se nedělá (složitá nebo tak konzervativní, že by jen šuměla; shell analyzovat
  nejde).
- **Hash zůstává.** Obsah verze nese `access` jen když je `read` (chybí = `write`, jako
  `runner.image`), takže žádná schválená verze nemění hash. Pack se chová stejně.
- **Jedno pravidlo stropu pro každý druh toolu.** Endpoint odmítne skript nebo command
  deklarovaný nad svým `write_ceiling`: při uložení a schválení jako validační chyba packu
  (`endpoints.<slug>: script "<x>" is declared "write", above this endpoint's write_ceiling
  "read"`), v plánu jako chyba `above_ceiling` (přejmenováno z `command_above_ceiling`, které
  platilo jen pro commandy). Metoda nad stropem dál jen není tool; stejně **tool vnořeného
  endpointu nad stropem není tool rodiče** (vnořený endpoint přispívá množinou jako instance,
  takže se položka neodmítá, tool se vynechá; alias na takový tool je mrtvé jméno =
  `unknown_alias_target`, jako alias na metodu nad stropem). Endpoint `read`, který vnoří
  endpoint `write`, tak nabízí jen jeho tooly `read`; volání vynechaného toolu je `unknown tool`.
- **Skript `read` nejmenuje nic, co zapisuje:** agenta (pack validace, plán
  `read_script_names_agent`) ani command deklarovaný `write` (pack validace, plán
  `read_script_names_write_command`). Runtime to odmítá znovu (níže) — statická kontrola jen
  odmítne definici, která by jako deklarovaná nikdy neběžela, už při uložení a schválení.
- **Run toolu `read` nedispatchuje nic `write`:** `api()` na metodu `write`, `command()` commandu
  `write`, `endpoint()` na tool `write` a jakékoli `agent()`/`agent_send()` skončí
  `not_declared` — stejný druh jako metoda nad stropem. `agent_status()` a `state_*` nejsou zápis
  (jako u pravidla opakování hooku). Deklarace se tak navzájem drží poctivé.
- **Triggery beze změny:** hook a rozvrh plánují skript jako balíček bez stropu
  (`PlanKind::Script`) a smí spustit skript `write`.
- **Osobní definice** se neschvalují: deklarace je tvrzení vlastníka a váže jen jeho endpointy.
- **MCP:** každý tool má `annotations.readOnlyHint` z deklarace (agent `false`; `invoke` `true`
  jen když jsou `read` všechny tooly endpointu, `list_tools` `true`). `destructiveHint` ne.
  OpenAPI operace nese `x-access`, náhled plánu (`/api/endpoints/{slug}/plan`) `access` u toolu.
- **Konzervativně:** run commandu dál označí první zápis před předáním runneru i u commandu
  `read` (doručení hooku se po commandu neopakuje). Skript volaný přes `endpoint()` dosáhne na
  celý cílový endpoint pod jeho vlastním stropem; run skriptu `read` z něj smí volat jen tool
  `read`.
- **Upgrade: kontrola odmítá jen problémy, které změna přináší.** m0018 udělá každý existující
  skript `write`, takže každý endpoint se stropem `read`, který skript uvádí, po migraci neprojde
  plánem (jeho tooly se neservírují), dokud skript nedostane `access: read` (schválenou změnou)
  nebo endpoint strop `write`. Automaticky se nepovyšuje nic (ani `read` skriptům, ani strop
  endpointům) — obojí by obešlo schválení. Protože kontrola draftu i schválení validuje celý
  space (a osobní uložení celý osobní pack), odmítala by jinak **každou** změnu v rozbitém
  scope, a dva nezávisle rozbité endpointy by nešly opravit po jednom (deadlock). Proto
  `versioning::check` (a `validate_write::validate_change`) porovná problémy před změnou a po
  ní a odmítne jen nové: pravidlo packu má klíč svou zprávu (jmenuje objekt i položku), selhání
  plánu klíč objekt (`endpoint "x"`, `command "x"`, `agent "x"`) — plán končí první chybou, takže
  částečná oprava smí odhalit další chybu téhož objektu, ten ale zůstává neservírovaný, dokud
  plánem neprojde. Nezávislá změna i oprava jednoho ze dvou rozbitých endpointů tak projde, nový
  problém se dál odmítne. Rozbité endpointy vypíše server při startu (`tracing::warn!` „space
  definition does not check“) a ukáže je náhled plánu endpointu (`above_ceiling`); postup je v
  [`operations.md`](operations.md#9-upgrade-na-deklarovaný-přístup-52).
- **Pack formát 2 — zlom pro sdílené packy:** pack z doby před #52 nemá u skriptů ani commandů
  `access` (= `write`), takže jeho endpoint se stropem `read`, který uvádí skript, import
  odmítne (`is declared "write", above this endpoint's write_ceiling "read"`). Před importem
  doplňte `access: read` skriptům, které jen čtou (nebo endpointu `write_ceiling: write`).
  Formát zůstává `version: 2` — mění se jen to, co validace přijme.

## Tagy (#53)

- **Tagy nejsou součást definice.** Sklad tagů (`tags`: `slug`, `name`, `description`,
  `color`) spravuje `admin` a není verzovaný; které tagy objekt nese, drží `object_tags (kind,
  object_key)` mimo verzi, obsah verze, hash, pin i pack. Přetagování platí hned, bez
  schvalování, i u space objektu — smí ho ten, kdo smí objekt měnit (`authz::can_tag`: space
  `editor`/`admin`, u externích aplikací, autorizací, hooků, schedulů, tokenů, pluginů a space
  proměnných jen `admin`, u runnerů `can_manage_runner`; osobní objekt jen vlastník, cizímu se odpoví jako neexistujícímu).
- **Hash starých verzí zůstává.** Před #53 nesl obsah verze api_callu (uvnitř verze služby) a
  skriptu pole `tags` a hash ho pokrýval (`versioning::hash::version_hash` hashuje uložený
  `content` tak, jak je). m0020 obsah verzí **nepřepisuje**: `heads::recompute_one`
  (`src/versioning/heads.rs:148`) přepočítává hash z uloženého obsahu, takže stará schválená
  verze s `tags` dál sedí na svůj uložený hash a nevzniká jí falešná přepinovaná verze. Typy
  obsahu (`PackApiCall`, `PackScript`) pole nemají, serde ho při čtení ignoruje; nová verze se
  zapíše bez něj (test `tags_upgrade::an_approved_version_with_tags_in_its_content_keeps_its_hash`).
  Kontroly „je obsah beze změny" (`versioning::content::same_content`: opětovné uložení,
  `make seed`, `import --space`, přeaplikování pluginu a druh změny `repinned` ve schvalování)
  pole `tags` u api_callu a skriptu **ignorují**, takže stará verze s `tags: []` nevytvoří při
  no-op uložení novou čekající verzi; uložený obsah ani hash se nemění (test
  `tags_upgrade::a_no_op_resave_or_reimport_of_an_aged_version_proposes_nothing`). Novou verzi
  (už bez `tags`) dostane objekt až skutečnou úpravou.
- **Pack tagy nenese.** Starý pack s `tags` (slovník nahoře i u api_callu a skriptu) se přijme
  a pole se zahodí; export ho nikdy nezapíše.
- **Tagy draftu odchází s ním.** Space objekt, který existuje jen jako neschválený draft, jde
  otagovat hned po vytvoření. Když jeho čekající verzi někdo zahodí, zamítne nebo stáhne (smazání
  draftu), nemizí žádný živý řádek a trigger nic nesmaže — proto každý zápis draftu a každé
  rozhodnutí volá `TagStore::forget_unbacked` nad objekty, kterých se týkal (jeden příkaz;
  dotčená služba zametá i api_cally): tagy definice, která není ani živý řádek, ani
  čekající verze (api_call: žádná čekající verze služby ho nedrží), zmizí. Schválený objekt,
  jehož čekající úprava se zahodí, tagy drží dál (jeho živý řádek existuje). Jinak by pozdější
  objekt stejného slugu — i něčí osobní — tagy zdědil.
- **Tagovat jde všechno, co má seznam**, i plugin a proměnnou scope (m0021). Plugin: klíč je jeho
  jméno, jen nainstalovaný (bez řádku `plugins` → `404`), taguje `admin`, tagy čte každý, kdo
  vidí seznam pluginů; odinstalace (smazání řádku) tagy zapomene. Proměnná: v cestě
  `space:NAME` nebo `personal:NAME` (vždy volajícího, jako `/api/vars/{name}?scope=`), uloženo
  `space:NAME` / `user:<uuid vlastníka>:NAME`; taguje ten, kdo proměnnou smí zapsat (space
  `admin`, osobní jen vlastník — cizí nikdo neadresuje, ani `admin`); hodnota se nikdy neukáže.
  Runner a token se ukládají pod kanonickým uuid, ať ho cesta píše jakkoli.
- **Zápis tagů zamyká objekt.** `TagStore::assign` ve své transakci zamkne (`FOR SHARE`) živý
  řádek objektu, případně jeho čekající verzi (`store::tag_backing`); objekt smazaný mezi
  kontrolou práv a zápisem odpoví `404` a nezůstanou po něm osiřelé tagy. Space runner, kterého
  člen vidí, ale nesmí měnit, dostane `403` (ne `404`); cizí osobní objekt dál `404`.
- **Úprava tagu je merge.** `PUT /api/tags/{slug}` i MCP `tag.update`: vynechané pole zůstává,
  explicitní `null` ho vynuluje (`name` zpět na slug, `description` prázdný, `color` výchozí).
- **Přeaplikování pluginu nad starou verzí nic nenavrhne** (test
  `tags_upgrade::a_plugin_reapply_over_an_aged_version_proposes_nothing`): `plugin::plan`
  porovnává přes `same_content`, takže schválená verze s `tags` v obsahu je „beze změny".
