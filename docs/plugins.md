# switchyard — pluginy

Část návrhu ([`design.md`](design.md)). Formát packu a pluginu je zatím otevřený
([`roadmap.md`](roadmap.md), Otevřené otázky).

Plugin je **verzovaný pack** (YAML, stejný formát jako dnes) s manifestem. Nový druh
entity nevzniká, plugin jen balí existující věci:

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
- **Aktualizace** na novou verzi mění hashe, takže dotčené věci jdou znovu do draftu.
- První pluginy: GitHub, GitLab (místo dřívějších vestavěných presetů), Slack, Telegram.
- **Zdroj:** pluginy žijí v tomto repozitáři jako YAML ve složce `plugins/<name>/plugin.yaml`
  a do binárky se zabalí při buildu (jako SPA přes `rust-embed`). UI a CLI
  (`switchyard plugin list|install`) nabízí jen tyto vestavěné. Import odjinud (URL, git,
  registr) zatím není.
- **Později:** chat s agentem přes Slack nebo Telegram jako napojení na rozhraní zpráv session
  ([`agents.md`](agents.md)).
