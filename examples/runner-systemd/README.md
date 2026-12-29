# Runner jako systemd služba (příklad)

Daemon `switchyard-runner` pod vyhrazeným uživatelem OS (`docs/runners.md`, O4): kód
commandů má práva daemonu, uživatel proto nic jiného nevlastní a token má `0600`.

1. **Binárka** stejné verze jako server — statická z release image:
   ```sh
   c=$(docker create ghcr.io/xmiksay/switchyard-runner:X.Y.Z)
   docker cp "$c":/switchyard-runner ./switchyard-runner && docker rm "$c"
   ```
2. **Registrace:** v UI stránka Runnery (space runner jen `admin`, osobní kdokoli s `member`).
   Token `sy_runner_…` se ukáže jednou.
3. **Instalace:** uprav `env` (`SY_RUNNER_SERVER`) a spusť
   `sudo sh examples/runner-systemd/install.sh ./switchyard-runner` — založí uživatele
   `switchyard-runner` (home `/var/lib/switchyard-runner`, shell `nologin`), nainstaluje
   binárku, `/etc/switchyard-runner/env`, unit a token (zeptá se skrytým vstupem).
4. **Claude Code** (jen pro agenty): odkomentuj `SY_RUNNER_CLAUDE_CONFIG_DIR` v
   `/etc/switchyard-runner/env` a přihlas CLI jako uživatel runneru **se stejným
   `CLAUDE_CONFIG_DIR`** (runner ho CLI nastaví, bez něj `claude login` zapíše
   `~/.claude.json` mimo tento adresář a každý run varuje, že konfigurace chybí):
   ```sh
   sudo -u switchyard-runner -H env CLAUDE_CONFIG_DIR=/var/lib/switchyard-runner/.claude claude login
   sudo -u switchyard-runner -H env CLAUDE_CONFIG_DIR=/var/lib/switchyard-runner/.claude claude doctor
   ```
   Musí vzniknout `/var/lib/switchyard-runner/.claude/.claude.json`. Chybí-li (hláška
   `Claude configuration file not found at: …`), zkopíruj na jeho místo nejnovější
   `/var/lib/switchyard-runner/.claude/backups/.claude.json.backup.<ts>` (jako uživatel
   runneru; nejnovější = největší `<ts>`, `ls … | sort | tail -1`), nebo — proběhl-li login
   bez proměnné — `/var/lib/switchyard-runner/.claude.json`, nebo se přihlas znovu. Místo loginu lze nastavit `CLAUDE_CODE_OAUTH_TOKEN` /
   `ANTHROPIC_API_KEY`. Pak `sudo systemctl restart switchyard-runner`.
5. **Kontrola:** `journalctl -u switchyard-runner -f` ukáže `runner: connected`; varování
   `runner: …` o CLI při startu (`agent CLI …`, `SY_RUNNER_CLAUDE … not found`,
   `SY_RUNNER_CLAUDE_CONFIG_DIR … is not a directory`, `… cannot be read: permission denied`)
   znamená chybějící nebo nečitelné CLI, konfiguraci nebo přihlášení
   (`docs/runners.md`, Daemon).

Jiný home (např. jiný disk): změň cestu v `install.sh` (`home=`), v `env` a v unitu
(`WorkingDirectory`, `ReadWritePaths`). Update: nová binárka do `/usr/local/bin` a restart.
Ladění: `sudo -u switchyard-runner -s /bin/bash`.
