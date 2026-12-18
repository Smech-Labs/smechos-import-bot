#!/bin/bash
# Runs on the CX33 with sudo, in a directory holding the build context (Dockerfile, smechos-import-bot,
# deploy/). Builds the image and installs the unit. Does NOT enable the timer.
set -eu
D=${1:-/tmp/smechos-import-build}
cd "$D"
id smechbot >/dev/null 2>&1 || useradd --system --user-group --home-dir /var/lib/smechos-import --no-create-home --shell /usr/sbin/nologin smechbot
install -d -m 0750 -o smechbot -g smechbot /var/lib/smechos-import
install -d -m 0750 -o root -g smechbot /etc/smechos-import
[ -f /etc/smechos-import/env ] || install -m 0640 -o root -g smechbot deploy/env /etc/smechos-import/env
[ -f /etc/smechos-import/packages.txt ] || install -m 0644 deploy/packages.txt /etc/smechos-import/packages.txt
VER=$(./smechos-import-bot --help | head -1 | awk '{print $2}')
docker build -q -t "smechos-import-bot:$VER" -t smechos-import-bot:latest .
sed "s/@UIDGID@/$(id -u smechbot):$(id -g smechbot)/" deploy/smechos-import.service > /etc/systemd/system/smechos-import.service
install -m 0644 deploy/smechos-import.timer /etc/systemd/system/smechos-import.timer
systemctl daemon-reload
# The native copies are replaced by the image.
rm -f /usr/local/bin/smechos-import-bot /usr/local/bin/smechos-import-run
echo "image: $(docker images smechos-import-bot:latest --format '{{.Repository}}:{{.Tag}} {{.Size}}')"
echo "timer: $(systemctl is-enabled smechos-import.timer 2>&1)"
