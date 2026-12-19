#!/bin/sh
# Usage from the project root: scripts/sign-release.sh path/to/community-index.json
set -eu
: "${OPENIDEA_SIGNING_KEY:?Set this to the existing publisher key file}"
test "$#" = 1 && test -s "$1" || { echo "Provide a trusted marketplace index file" >&2; exit 1; }
test -f "$OPENIDEA_SIGNING_KEY" || { echo "Publisher key file missing" >&2; exit 1; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' plugin.toml)
test -n "$version" && test "$version" = "$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)"
file="norosaroyan.go-profiler-$version.oiplugin"
dest="dist/signed/$version"
test ! -e "$dest" || { echo "$dest already exists, refusing to overwrite a release" >&2; exit 1; }
mkdir -p dist/signed
tmp=$(mktemp -d dist/signed/.verify.XXXXXX)
trap 'rm -rf "$tmp"' EXIT
cp "$1" "$tmp/index.json"
RUSTFLAGS="--remap-path-prefix=$HOME=/home/builder" cargo build --locked --target wasm32-wasip2 --release
cp target/wasm32-wasip2/release/openidea_go_profiler.wasm dist/plugin.wasm
openidea-plugin pack . --key "$OPENIDEA_SIGNING_KEY" --publisher norosaroyan --out "$tmp/$file"
openidea-plugin check "$tmp/$file"
# Supplying no key to index requires the registry to already trust this signer.
openidea-plugin index "$tmp" --out "$tmp/index.json"
(cd "$tmp" && shasum -a 256 "$file" > "$file.sha256")
mv "$tmp" "$dest"
echo "$dest/$file"
