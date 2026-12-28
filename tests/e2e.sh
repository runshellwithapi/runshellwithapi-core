#!/usr/bin/env bash
# Installs on this machine and checks the privilege boundary against the real
# systemd and polkit. Creates users and polkit rules: use a disposable VM.
#   cargo build --release && sudo RSWA_E2E=1 bash tests/e2e.sh
set -uo pipefail

if [[ $EUID -ne 0 || ${RSWA_E2E:-} != 1 ]]; then
    echo "Needs root and RSWA_E2E=1. Use a disposable VM." >&2
    exit 1
fi
if [[ -e /etc/runshellwithapi ]]; then
    echo "/etc/runshellwithapi already exists; refusing to touch it." >&2
    exit 1
fi

# The folder to install from: this checkout, or an unpacked release.
root=${E2E_PACKAGE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
template=/etc/systemd/system/runshellwithapi-job@.service
url=http://127.0.0.1:18080
failures=0
rm -f /run/rswa-pwned /run/rswa-control

version=$(systemctl --version | awk 'NR==1 {print $2}')
echo "systemd $version"
if ((version < 257)); then
    echo "NOTE: before 257 the transient unit checks pass even without the" \
        "polkit.message condition. Also run this on 257 or newer."
fi

check() { # check <description> <expected> <actual>
    if [[ $2 == "$3" ]]; then
        echo "PASS $1"
    else
        echo "FAIL $1: expected [$2], got [$3]"
        failures=$((failures + 1))
    fi
}
refused() { # refused <description> <command...>: the API user must not be able to
    local description=$1 output
    shift
    if output=$(LC_ALL=C runuser -u runshellwithapi -- "$@" 2>&1); then
        check "$description" refused allowed
    elif grep -qiE 'permission denied|access denied|authentication' <<<"$output"; then
        check "$description" refused refused
    else
        # Failing for another reason proves nothing about permissions.
        check "$description" refused "other error: $output"
    fi
}
api() { # api <method> <job>: prints "<http code> <body>"
    curl -s -X "$1" -H "Authorization: Bearer $token" -w '\n%{http_code}' "$url/jobs/$2" |
        { read -r body; read -r code; echo "$code $body"; }
}
field() { grep -oP "\"$1\":\"?\K[^\",}]+" <<<"$2"; }
wait_done() {
    local response
    for _ in {1..50}; do
        response=$(api GET "$1")
        [[ $(field is_running "$response") == false ]] && break
        sleep 0.2
    done
    echo "$(field status "$response") $(field exit_code "$response")"
}

bash "$root/packaging/install.sh" >/dev/null || exit 1
jobs=/etc/runshellwithapi/jobs
echo 'sleep 2' >$jobs/ok.sh
echo 'exit 7' >$jobs/bad.sh
echo '[[ $(id -un) == runshellwithapi-job ]]' >$jobs/whoami.sh
echo 'sleep 6' >$jobs/slow.sh
chown root:runshellwithapi-job $jobs/*.sh
chmod 0640 $jobs/*.sh
sed -i 's/^PORT=.*/PORT=18080/; s/^JOBS=.*/JOBS=ok,bad,whoami,slow/' /etc/runshellwithapi/.env
token=$(sed -n 's/^TOKEN=//p' /etc/runshellwithapi/.env)
systemctl start runshellwithapi
for _ in {1..50}; do curl -sf $url/healthz >/dev/null && break; sleep 0.1; done

echo "== jobs"
check "first POST" 202 "$(api POST ok | cut -d' ' -f1)"
check "second POST while running" 409 "$(api POST ok | cut -d' ' -f1)"
check "successful job" "success 0" "$(wait_done ok)"
check "POST bad" 202 "$(api POST bad | cut -d' ' -f1)"
check "failing job" "failed 7" "$(wait_done bad)"
check "POST whoami" 202 "$(api POST whoami | cut -d' ' -f1)"
check "job runs as runshellwithapi-job" "success 0" "$(wait_done whoami)"
check "POST slow" 202 "$(api POST slow | cut -d' ' -f1)"
systemctl restart runshellwithapi
for _ in {1..50}; do curl -sf $url/healthz >/dev/null && break; sleep 0.1; done
check "job survives gateway restart" running "$(field status "$(api GET slow)")"

old_token=$token
bash "$root/packaging/rotate-token.sh" >/dev/null
check "rotate-token succeeds" 0 $?
for _ in {1..50}; do curl -sf $url/healthz >/dev/null && break; sleep 0.1; done
check "old token is rejected" 401 "$(api GET ok | cut -d' ' -f1)"
token=$(sed -n 's/^TOKEN=//p' /etc/runshellwithapi/.env)
check "token has changed" changed "$([[ $token != "$old_token" ]] && echo changed || echo same)"
check "new token works" 200 "$(api GET ok | cut -d' ' -f1)"
check ".env stays private" "600 root" "$(stat -c '%a %U' /etc/runshellwithapi/.env)"

echo "== what a compromised gateway must not be able to do"
# The one thing it may do. Without this, the refusals could come from a setup
# in which nothing works for this user.
runuser -u runshellwithapi -- systemctl --no-ask-password start --no-block \
    runshellwithapi-job@ok.service
check "control: may start a job" 0 $?
refused "read a job script" cat $jobs/ok.sh
refused "read .env" cat /etc/runshellwithapi/.env
refused "write a result" touch /var/lib/runshellwithapi/results/ok
refused "stop a running job" systemctl --no-ask-password stop runshellwithapi-job@slow.service
refused "restart another unit" systemctl --no-ask-password restart systemd-journald.service
refused "start another unit" systemctl --no-ask-password start systemd-tmpfiles-clean.service

evil=(systemd-run --no-ask-password --unit=runshellwithapi-job@evil.service
    /usr/bin/touch /run/rswa-pwned)
refused "create a transient job" "${evil[@]}"

# Without the template systemd itself no longer objects, so only polkit is left.
wait_done slow >/dev/null
trap 'mv -f /run/rswa-template "$template" 2>/dev/null; systemctl daemon-reload' EXIT
mv "$template" /run/rswa-template
systemctl daemon-reload
refused "create a transient job without the template" "${evil[@]}"
sleep 1
check "no command ran as root" absent "$([[ -e /run/rswa-pwned ]] && echo present || echo absent)"
# Shows the two checks above can fail: root is allowed to do the same thing.
systemd-run --wait --quiet --unit=runshellwithapi-job@control.service \
    /usr/bin/touch /run/rswa-control
check "control: root can create that unit" present \
    "$([[ -e /run/rswa-control ]] && echo present || echo absent)"

echo
if ((failures)); then
    echo "$failures check(s) FAILED"
    exit 1
fi
echo "All checks passed"
