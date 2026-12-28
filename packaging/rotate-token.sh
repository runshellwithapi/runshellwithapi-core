#!/usr/bin/env bash
# Replaces the API token, for example after a leak. Running jobs are not affected.
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
    echo "Run as root: sudo bash packaging/rotate-token.sh" >&2
    exit 1
fi

env_file=/etc/runshellwithapi/.env
if ! grep -q '^TOKEN=' "$env_file"; then
    echo "No TOKEN= line in $env_file; nothing changed." >&2
    exit 1
fi

token=$(openssl rand -hex 32)
install -o root -g root -m 0600 /dev/null "$env_file.new"
while IFS= read -r line || [[ -n $line ]]; do
    [[ $line == TOKEN=* ]] && line="TOKEN=$token"
    printf '%s\n' "$line"
done <"$env_file" >"$env_file.new"
mv "$env_file.new" "$env_file"

# The old token keeps working until the running gateway is replaced.
if ! systemctl try-restart runshellwithapi.service; then
    echo "The new token is saved, but the restart failed. The old token may still work." >&2
    echo "Check: systemctl status runshellwithapi" >&2
    exit 1
fi

cat <<MSG
Token replaced. The old one no longer works. Read the new one with:
  sudo grep ^TOKEN= $env_file
MSG
