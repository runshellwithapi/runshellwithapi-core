#!/usr/bin/env bash
# Runs tests/e2e.sh in a throwaway container with its own systemd and polkit.
# Nothing is installed on the host.
#   cargo build --release && sudo bash tests/e2e-docker.sh
# To test a release archive instead of the local build:
#   sudo bash tests/e2e-docker.sh dist/runshellwithapi-x86_64-linux.tar.gz
# Archives also run on other releases, e.g. with E2E_IMAGE=debian:13.
set -euo pipefail

# Same release as the build machine by default, so that glibc matches.
image=${E2E_IMAGE:-ubuntu:26.04}
name=rswa-e2e-$$
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

archive=${1:+$(realpath "$1")}

if [[ -z $archive && ! -x $root/target/release/runshellwithapi ]]; then
    echo "Build first, as your normal user: cargo build --release" >&2
    exit 1
fi
if ! docker info &>/dev/null; then
    echo "Cannot use Docker. Run with sudo." >&2
    exit 1
fi

cleanup() {
    docker rm -f "$name" &>/dev/null || true
    docker rmi "$name" &>/dev/null || true
}
trap cleanup EXIT

docker build -t "$name" - <<DOCKERFILE
FROM $image
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y \
    --no-install-recommends systemd systemd-sysv dbus polkitd curl openssl
DOCKERFILE

# Not --privileged: that would let the container's systemd change the host's
# kernel settings and devices. SYS_ADMIN and the two profiles are what systemd
# needs to mount things; Docker leaves the container's own cgroup read-only, so
# make it writable first. The source tree is mounted read-only.
docker run -d --name "$name" \
    --cgroupns=private --cap-add SYS_ADMIN \
    --security-opt apparmor=unconfined --security-opt seccomp=unconfined \
    --tmpfs /run --tmpfs /run/lock --tmpfs /tmp \
    -e container=docker -v "$root:/src:ro" \
    "$name" /bin/sh -c 'mount -o remount,rw /sys/fs/cgroup && exec /sbin/init' >/dev/null

state=unknown
for _ in {1..60}; do
    # "degraded" is fine: some units cannot work in a container.
    state=$(docker exec "$name" systemctl is-system-running 2>/dev/null || true)
    [[ $state == running || $state == degraded ]] && break
    sleep 1
done
if [[ $state != running && $state != degraded ]]; then
    echo "systemd did not start in the container (state: ${state:-none})" >&2
    docker logs "$name" >&2
    exit 1
fi

package=/src
if [[ -n $archive ]]; then
    echo "Testing $(basename "$archive")"
    package=/opt/package
    docker exec -i "$name" sh -c "mkdir $package && tar -xzf - -C $package --strip-components=1" <"$archive"
fi
if ! docker exec -e RSWA_E2E=1 -e E2E_PACKAGE=$package "$name" bash /src/tests/e2e.sh; then
    echo "--- container log" >&2
    docker exec "$name" journalctl --no-pager -n 80 >&2 || true
    exit 1
fi
