#!/usr/bin/env bash
# Builds the files to upload to a GitHub release, into dist/.
#   bash packaging/build-release.sh
# Needs rustup and python3. Run as your normal user.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
root=$PWD
archs=(x86_64 aarch64)

if [[ -n $(git status --porcelain) ]]; then
    echo "Uncommitted changes. Commit first, so the release matches a commit." >&2
    exit 1
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

targets=()
for arch in "${archs[@]}"; do targets+=("$arch-unknown-linux-musl"); done
rustup target add "${targets[@]}"

# Static, so that one file runs on any distribution. rust-lld ships with Rust
# and links both architectures. The remaps keep local paths out of the binary.
flags="-C linker=rust-lld -C link-self-contained=yes -C strip=symbols"
flags+=" --remap-path-prefix=$HOME=/build --remap-path-prefix=$root=/src"

cargo test --locked --quiet &
tests=$!
RUSTFLAGS=$flags cargo build --release --locked "${targets[@]/#/--target=}"
wait "$tests"

rm -rf dist
mkdir dist
python3 packaging/third-party-licenses.py >dist/THIRD-PARTY-LICENSES
for arch in "${archs[@]}"; do
    binary=target/$arch-unknown-linux-musl/release/runshellwithapi
    if grep -qaF -e "$HOME" "$binary"; then
        echo "$binary contains the path $HOME; not packaging it." >&2
        exit 1
    fi
    name=runshellwithapi-$arch-linux
    mkdir -p "dist/$name/packaging"
    install -m 0755 "$binary" "dist/$name/runshellwithapi"
    install -m 0644 LICENSE README.md README.ko.md dist/THIRD-PARTY-LICENSES "dist/$name/"
    install -m 0644 packaging/{install,uninstall,rotate-token}.sh packaging/env.example \
        packaging/40-runshellwithapi.rules packaging/*.service "dist/$name/packaging/"
    # Neutral owner and commit time: no local user name, same input same file.
    tar -C dist --sort=name --owner=0 --group=0 --numeric-owner --mode=go-w \
        --mtime="@$(git log -1 --format=%ct)" -cf - "$name" | gzip -n >"dist/$name.tar.gz"
    rm -r "dist/${name:?}"
done
rm dist/THIRD-PARTY-LICENSES
(cd dist && sha256sum ./*.tar.gz | sed 's|\./||' >SHA256SUMS)

cat <<MSG

Built v$version from commit $(git rev-parse --short HEAD). Upload every file in dist/:
$(ls dist | sed 's/^/  /')
MSG
