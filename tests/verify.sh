#!/bin/sh
# Local and CI package verification. Uses an existing disposable SDK checkout.
set -eu
cd "$(dirname "$0")/.."
: "${OPENIDEA_SOURCE:?Set OPENIDEA_SOURCE to an OpenIDEA v0.1.61 checkout}"
cli="$OPENIDEA_SOURCE/target/debug/openidea-plugin"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' plugin.toml)
archive="dist/unsigned/norosaroyan.go-profiler-$version.oiplugin"
test -x "$cli"
test "$(git -C "$OPENIDEA_SOURCE" rev-parse HEAD)" = 2ecabf4af72cdefcf5dbc08b31f436fc262ad26e
test "$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)" = "$version"
mkdir -p dist/unsigned
set -x
cargo fmt --all --check
rustfmt --edition 2024 --check tests/sdk/go_optimizer.rs
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --quiet
test -z "$(gofmt -l tools tests/workload tests/fixtures)"
go vet tests/fixtures/goroutines.go
go vet tests/fixtures/leakprofile/main.go
go vet tools/layout.go
go vet tools/functions.go
go test tools/functions.go tools/functions_test.go
go -C tests/workload test ./...
for file in web/*.js tests/*.cjs; do node --check "$file"; done
node --test tests/*.test.cjs
RUSTFLAGS="--remap-path-prefix=$HOME=/home/builder" cargo build --locked --target wasm32-wasip2 --release
cp target/wasm32-wasip2/release/openidea_go_profiler.wasm dist/plugin.wasm
"$cli" check .
"$cli" pack . --out "$archive"
"$cli" check "$archive"
(cd dist/unsigned && shasum -a 256 "${archive##*/}" > "${archive##*/}.sha256")
node tests/ui.cjs
RUSTUP_TOOLCHAIN=1.98.0 tests/host.sh
