#!/bin/sh
# Requires the SDK's installed frontend dependencies and Python 3.11+.
set -eu
cd "$(dirname "$0")/.."
export GO_PROFILER_ROOT="$PWD"
sdk="${OPENIDEA_SOURCE:?Use OpenIDEA v0.1.61}"
test "$(git -C "$sdk" rev-parse HEAD)" = 2ecabf4af72cdefcf5dbc08b31f436fc262ad26e
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git -C "$sdk" archive HEAD src package.json vite.config.ts tsconfig.json tsconfig.node.json | tar -xf - -C "$work"
ln -s "$sdk/node_modules" "$work/node_modules"
cp tests/sdk/dock.test.tsx "$work/src/test/profiler.test.tsx"
"${PYTHON:-python3}" -c 'import json,tomllib; print(json.dumps(tomllib.load(open("plugin.toml","rb"))))' > "$work/profiler-test.json"
cd "$work"
node_modules/.bin/vitest run src/test/profiler.test.tsx
git apply "$GO_PROFILER_ROOT/integrations/openidea-0.1.61-stripe-dot.patch"
PATCHED=1 node_modules/.bin/vitest run src/test/profiler.test.tsx src/workbench/toolwindows/badges.test.tsx
