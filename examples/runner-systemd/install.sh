#!/bin/sh
# Instalace switchyard runneru jako systemd služby pod vyhrazeným uživatelem.
#   sudo sh examples/runner-systemd/install.sh /cesta/k/switchyard-runner
# Opakované spuštění je bezpečné: existujícího uživatele, env a token nepřepíše.
set -eu
here=$(dirname "$0")
bin=${1:?usage: install.sh /path/to/switchyard-runner}
home=/var/lib/switchyard-runner

id switchyard-runner >/dev/null 2>&1 || \
  useradd --system --home-dir "$home" --shell /usr/bin/nologin --user-group switchyard-runner

install -m 0755 "$bin" /usr/local/bin/switchyard-runner
install -d -m 0750 -g switchyard-runner /etc/switchyard-runner
[ -f /etc/switchyard-runner/env ] || install -m 0640 -g switchyard-runner "$here/env" /etc/switchyard-runner/env
install -d -m 0700 -o switchyard-runner -g switchyard-runner "$home" "$home/work"
install -m 0644 "$here/switchyard-runner.service" /etc/systemd/system/switchyard-runner.service
systemctl daemon-reload

if [ ! -s "$home/token" ]; then
  echo "Vlož runner token (sy_runner_…) a stiskni Enter:"
  stty -echo; read -r tok; stty echo; echo
  umask 077
  printf '%s\n' "$tok" > "$home/token"
  chown switchyard-runner:switchyard-runner "$home/token"
  chmod 0600 "$home/token"
fi

systemctl enable --now switchyard-runner
systemctl --no-pager status switchyard-runner | head -15
