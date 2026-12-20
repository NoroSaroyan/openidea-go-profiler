# Building and testing Go Profiler

Use Rust 1.95 or newer, [the OpenIDEA plugin CLI](https://openidea.sh/en/plugins/quickstart) for v0.1.61, Go 1.24+ and Node.js 22+. The SDK tag and Cargo lockfile pin the component dependencies. The web files are shipped as written.

```sh
rustup target add wasm32-wasip2
cargo test --locked
node --test tests/*.test.cjs
RUSTFLAGS="--remap-path-prefix=$HOME=/home/builder" cargo build --locked --target wasm32-wasip2 --release
mkdir -p dist/unsigned
cp target/wasm32-wasip2/release/openidea_go_profiler.wasm dist/plugin.wasm
openidea-plugin check .
openidea-plugin pack . --out dist/unsigned/norosaroyan.go-profiler-1.0.0.oiplugin
openidea-plugin check dist/unsigned/norosaroyan.go-profiler-1.0.0.oiplugin
```

This creates an unsigned local package. With the pinned host checkout, host CLI, Node module path and toolchains ready, `tests/verify.sh` runs the Rust, Wasm, UI and packaged-host gates. Run `node --test tests/*.test.cjs` for runtime checks and `node tests/cross-build.cjs` for the cross-build checks. Set `PROFILER_STRESS_SECONDS=120` for repeated recording cycles. The tests exercise discovery and environment handling in the SDK mock host, run an instrumented Go app, check both analyzers and compare benchmark totals with `go tool pprof -raw`.

Run `node --test tests/leaks.test.cjs tests/live.test.cjs` for Go Leak Detective. The fixtures compare [worker growth and shutdown](../tests/fixtures/goroutines.go) in binary, `debug=1` and `debug=2` captures, exercise the live overlay and parse a real runtime deadlock and plain and JSON test timeouts. On Go 1.26 the [isolated leak fixture](../tests/fixtures/leakprofile/main.go) enables `GOEXPERIMENT=goroutineleakprofile` for that child process. On Go 1.27+ it uses the standard runtime. Older toolchains skip that one check.

To test the chooser, tabs, profile viewer and analysis reports using real Go output with OpenIDEA’s iframe bridge and simulated host responses, use a local Chrome installation and a checkout of [OpenIDEA v0.1.61](https://github.com/l0ng-ai/openidea/tree/v0.1.61):

```sh
npm install --ignore-scripts --prefix target/ui playwright-core@1.66.1
NODE_PATH="$PWD/target/ui/node_modules" OPENIDEA_SOURCE=/path/to/openidea node tests/ui.cjs
```

For automated accessibility checks on Go Leak Detective, install `axe-core` alongside `playwright-core` and set `GO_PROFILER_AXE=1`. The checks run on the rendered inputs and results in both themes and on a narrow screen.

For the packaged integration test, use a writable local checkout of OpenIDEA at v0.1.61 and its Rust toolchain. The script combines the upstream host fixture with the plugin test in a temporary Rust test file, removed on exit. It installs the unsigned archive into a disposable host, imports a GoLand run configuration, captures real profiles, verifies Git and nested-module scopes, exercises the on-save inspection and editor action, and checks cancelled and confirmed writes.

```sh
OPENIDEA_SOURCE=/path/to/openidea tests/host.sh
```

Set `GO_PROFILER_PREVIOUS_ARCHIVE` to the absolute path of the 0.9.1 package to test the direct upgrade to 1.0.0. The host checks a saved profile byte for byte after upgrading, rolling back, reinstalling and restarting. It closes one project with an unread dump while another app keeps running, then verifies a clean reopen. It also checks manual stop with `events` declined, workspace Undo and Redo, edits during confirmation, recovery after a partial batch write, skill discovery, revocation, disable, reload, process cleanup and uninstall.

Use a disposable host for the unsigned build: OpenIDEA 0.1.61 compares only the numeric version, so a later signed 1.0.0 may not appear as an update. The SDK can overwrite private session files but cannot remove them. Empty files may remain until uninstall.

## Sign a release

The publisher signs the package with its existing Ed25519 key. The public half is listed in the [community registry](https://github.com/l0ng-ai/openidea-plugins/blob/main/publishers/norosaroyan.toml). Keep the private key outside the checkout. Creating a replacement with `keygen` would change the publisher identity that existing installations trust.

For maintainers, build from the intended source revision with the pinned CLI on `PATH`. Set `OPENIDEA_SIGNING_KEY` to the path of the existing private key file. The script builds the Wasm component, signs the package, checks it, then verifies it against the publisher keys in a fresh copy of the community index. Use a trusted index downloaded independently of the package.

```sh
mkdir -p dist
curl --fail --location --proto '=https' --proto-redir '=https' \
  https://github.com/l0ng-ai/openidea-plugins/releases/download/index/index.json \
  -o dist/community-index.json
OPENIDEA_SIGNING_KEY=/path/to/private-key-file scripts/sign-release.sh dist/community-index.json
```

The versioned directory under `dist/signed/` contains the signed archive, its SHA-256 file and a local test index. The development build stays under `dist/unsigned/`. To test trusted installation and an upgrade, set the SDK paths as above and supply a previous signed release from the same publisher.

```sh
release="$PWD/dist/signed/1.0.0"
GO_PROFILER_MARKET_INDEX="$release/index.json" \
GO_PROFILER_ARCHIVE="$release/norosaroyan.go-profiler-1.0.0.oiplugin" \
GO_PROFILER_PREVIOUS_ARCHIVE=/path/to/norosaroyan.go-profiler-0.9.1.oiplugin \
RUSTUP_TOOLCHAIN=1.98.0 tests/host.sh
```

Attach the verified package and checksum to the release. Download the public asset, compare its bytes, then add a version entry to the [registry](https://github.com/l0ng-ai/openidea-plugins#publishing-a-plugin). Never edit a signed archive. See [OpenIDEA’s signing guide](https://openidea.sh/en/plugins/publishing/packaging) for key rotation.

## Dock integration

The [OpenIDEA badge API](https://github.com/l0ng-ai/openidea/blob/v0.1.61/docs/en/plugins/guides/views.mdx#stripe-badges-api-121) accepts short text. For a theme-colored green circle on the dock, the source checkout includes `integrations/openidea-0.1.61-stripe-dot.patch`. It renders a single filled-circle marker from any plugin as a running indicator. This optional change requires rebuilding OpenIDEA. Installing the profiler package leaves the IDE unchanged.

With the SDK frontend dependencies installed and Python 3.11+, run `OPENIDEA_SOURCE=/path/to/openidea tests/dock.sh` for the stock and patched dock tests in a temporary directory. On macOS, unpack the plugin and run `swift tests/sdk/webkit.swift /path/to/openidea /path/to/unpacked-plugin /path/to/output-directory` to exercise the packaged page with simulated messages in WKWebView.

[MIT license](../LICENSE) · [Third-party notices](../NOTICE)
