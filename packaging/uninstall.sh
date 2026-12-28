#!/usr/bin/env bash
# Removes RunShellWithAPI but keeps configuration, job scripts, results and users.
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
    echo "Run as root: sudo bash packaging/uninstall.sh" >&2
    exit 1
fi

# First on purpose: without the job template, a leftover permission to start
# units by that name is far more dangerous.
rm -f /etc/polkit-1/rules.d/40-runshellwithapi.rules

if [[ -e /etc/systemd/system/runshellwithapi.service ]]; then
    systemctl disable --now runshellwithapi.service
fi
rm -f /etc/systemd/system/runshellwithapi.service \
    /etc/systemd/system/runshellwithapi-job@.service \
    /usr/local/bin/runshellwithapi
systemctl daemon-reload

cat <<'MSG'
Removed. Kept, delete them yourself if you no longer need them:
  /etc/runshellwithapi  /var/lib/runshellwithapi  /var/lib/runshellwithapi-job
  users runshellwithapi and runshellwithapi-job
MSG
