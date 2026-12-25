# switchyard — pluginy

Část návrhu ([`design.md`](design.md)). **Pluginy jsou Fáze 5** (před runnery a agenty,
[`roadmap.md`](roadmap.md)). Formát se navrhne těsně před fází, zatím není uzavřený.

Co platí už teď, aby se pozdější implementace nemusela vracet:

- Existuje entita **`plugin`**, která drží svůj YAML (manifest a verzi).
- Každý objekt vzniklý instalací pluginu (služba, instance, hook, balíček…) na plugin
  **odkazuje** (`source_plugin_id`). Odinstalace a aktualizace tak ví, co plugin vytvořil.
- Objekty bez pluginu mají odkaz prázdný.

Předběžná představa: plugin je **verzovaný pack** (YAML) s manifestem, který balí existující
věci:

```yaml
plugin: slack
version: 1.2.0
config:                              # vyplní instalující
  bot_token: { kind: app_instance, app: slack, type: token }
  signing_secret: { kind: hook_secret }
definitions:
  service: slack                     # https://slack.com/api
  api_calls: [chat_post_message, conversations_history]
  hook_preset: slack                 # parametrizace obecného `hmac` (v0 + timestamp)
packages:
  notify:                            # notify(channel, text)
  on_message:                        # Slack event → #{user, channel, text, thread}
```

- **Výstup** (poslat zprávu) je balíček pluginu, který ostatní balíčky volají jako jakýkoli
  jiný schválený balíček.
- **Vstup** jde přes hook s presetem z pluginu → normalizační balíček → balíček uživatele.
  Jen veřejný webhook, žádný polling.
- **Instalace** je import packu do space nebo do osobního prostoru. Všechny věci vzniknou
  jako **draft** a schvalují se jako cokoli jiného. Plugin nemá žádnou výjimku. Instalace do
  space smí `admin` (pluginy nesou hooky a autorizace). Kolize s existující věcí, která
  nepochází z téhož pluginu, je chyba. Hook a cron z packu založí jen `admin`.
- **Konfigurace:** instalující vyplní autorizace a secret hooku. Secrets nikdy nejsou
  součástí packu.
- **Preset hooku (od F3):** preset pluginu je jen pojmenovaná šablona dokumentu `hooks.verify`
  (`{preset: hmac|token, header, algorithm, encoding, prefix, timestamp?, delivery_header,
  type_header | type_pointer, headers}`), kterou instalace zkopíruje do hooku a nastaví
  `source_plugin_id`. Hook z pluginu vzniká **vypnutý a bez secretu**; zapne ho `admin` po
  vyplnění secretu a schválení cílového skriptu. Schéma ani intake se kvůli pluginům nemění.
- **Aktualizace** na novou verzi mění hashe, takže dotčené věci jdou znovu do draftu.
- První pluginy: GitHub, GitLab (místo dřívějších vestavěných presetů), Slack, Telegram.
- **Zdroj:** pluginy žijí v tomto repozitáři jako YAML ve složce `plugins/<name>/plugin.yaml`
  a do binárky se zabalí při buildu (jako SPA přes `rust-embed`). UI a CLI
  (`switchyard plugin list|install`) nabízí jen tyto vestavěné. Import odjinud (URL, git,
  registr) zatím není.
- **Později:** chat s agentem přes Slack nebo Telegram jako napojení na rozhraní zpráv session
  ([`agents.md`](agents.md)).
