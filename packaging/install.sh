#!/usr/bin/env bash
# Installs or upgrades RunShellWithAPI. Keeps an existing .env and jobs/.
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
    echo "Run as root: sudo bash packaging/install.sh" >&2
    exit 1
fi

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# Next to packaging/ in a release archive, otherwise the local build.
binary=$here/../runshellwithapi
[[ -x $binary ]] || binary=$here/../target/release/runshellwithapi
if [[ ! -x $binary ]]; then
    echo "Build first, as your normal user: cargo build --release" >&2
    exit 1
fi

if ! id runshellwithapi &>/dev/null; then
    useradd --system --user-group --no-create-home --home-dir /nonexistent \
        --shell /usr/sbin/nologin runshellwithapi
fi
if ! id runshellwithapi-job &>/dev/null; then
    useradd --system --user-group --no-create-home --home-dir /var/lib/runshellwithapi-job \
        --shell /usr/sbin/nologin runshellwithapi-job
fi

install -d -o root -g root -m 0755 /etc/runshellwithapi /var/lib/runshellwithapi \
    /var/lib/runshellwithapi/results
install -d -o root -g runshellwithapi-job -m 0750 /etc/runshellwithapi/jobs
install -d -o runshellwithapi-job -g runshellwithapi-job -m 0750 /var/lib/runshellwithapi-job

env_file=/etc/runshellwithapi/.env
if [[ ! -e $env_file ]]; then
    token=$(openssl rand -hex 32)
    install -o root -g root -m 0600 /dev/null "$env_file.new"
    while IFS= read -r line; do
        [[ $line == TOKEN= ]] && line="TOKEN=$token"
        printf '%s\n' "$line"
    done <"$here/env.example" >"$env_file.new"
    mv "$env_file.new" "$env_file"
fi

install -o root -g root -m 0755 "$binary" /usr/local/bin/runshellwithapi
install -o root -g root -m 0644 "$here/runshellwithapi.service" \
    "$here/runshellwithapi-job@.service" /etc/systemd/system/
systemctl daemon-reload

# Last on purpose: the permission should not exist before the job template does.
install -o root -g root -m 0644 "$here/40-runshellwithapi.rules" /etc/polkit-1/rules.d/

cat <<'MSG'
Installed. Next:
  1. Add a script:  /etc/runshellwithapi/jobs/<name>.sh
  2. List its name in JOBS in /etc/runshellwithapi/.env (the token is there too)
  3. Start or restart:
       systemctl enable runshellwithapi
       systemctl restart runshellwithapi
MSG
