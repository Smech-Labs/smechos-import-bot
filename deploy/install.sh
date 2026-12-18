#!/bin/bash
# Runs on the CX33 with sudo. Installs the bot but does NOT enable the timer.
set -eu
D=/tmp/smechos-import-deploy
id smechbot >/dev/null 2>&1 || useradd --system --user-group --home-dir /var/lib/smechos-import --no-create-home --shell /usr/sbin/nologin smechbot
install -m 0755 $D/smechos-import-bot /usr/local/bin/smechos-import-bot
install -m 0755 $D/smechos-import-run /usr/local/bin/smechos-import-run
install -d -m 0750 -o root -g smechbot /etc/smechos-import
[ -f /etc/smechos-import/env ] || install -m 0640 -o root -g smechbot $D/env /etc/smechos-import/env
[ -f /etc/smechos-import/packages.txt ] || install -m 0644 $D/packages.txt /etc/smechos-import/packages.txt
install -m 0644 $D/smechos-import.service /etc/systemd/system/smechos-import.service
install -m 0644 $D/smechos-import.timer /etc/systemd/system/smechos-import.timer
systemctl daemon-reload
rm -rf $D
echo "installed:"; ls -l /usr/local/bin/smechos-import-bot /usr/local/bin/smechos-import-run | awk '{print "  "$1, $5, $9}'
systemctl is-enabled smechos-import.timer 2>&1 | sed 's/^/timer: /' || true
/usr/local/bin/smechos-import-bot --help | head -1
df -h / | tail -1
