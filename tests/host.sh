#!/bin/sh
# Use the upstream integration fixture without editing its tracked tests.
set -eu
export GO_PROFILER_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$GO_PROFILER_ROOT/plugin.toml")
export GO_PROFILER_ARCHIVE="${GO_PROFILER_ARCHIVE:-$GO_PROFILER_ROOT/dist/unsigned/norosaroyan.go-profiler-$version.oiplugin}"
cd "${OPENIDEA_SOURCE:?Set OPENIDEA_SOURCE to an OpenIDEA v0.1.61 checkout}"
test_file=$(mktemp crates/ide-host/tests/go_optimizer_XXXXXX)
test_name=$(basename "$test_file")
work=$(mktemp -d)
trap 'rm -f "$test_file" "$test_file.rs" "$work/heap.pprof"; rmdir "$work"' EXIT
export GO_HEAP_FILE="$work/heap.pprof"
go -C "$GO_PROFILER_ROOT/tests/workload" test -o /dev/null -memprofile="$GO_HEAP_FILE" .
git show HEAD:crates/ide-host/tests/plugins.rs > "$test_file"
cat "$GO_PROFILER_ROOT/tests/sdk/go_optimizer.rs" >> "$test_file"
mv "$test_file" "$test_file.rs"
PROFILER_PARENT=inherited cargo test --locked -p ide-host --test "$test_name" go_profiler_release_test --quiet -- --nocapture
