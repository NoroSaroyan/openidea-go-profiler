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
openidea-plugin pack . --out dist/unsigned/norosaroyan.go-profiler-0.9.0-dev.3.oiplugin
```

This creates an unsigned local package. With the pinned host checkout, host CLI, Node module path and toolchains ready, `tests/verify.sh` runs the Rust, Wasm, UI and packaged-host gates. Run `node --test tests/*.test.cjs` for runtime checks and `node tests/cross-build.cjs` for the cross-build checks. Set `PROFILER_STRESS_SECONDS=120` for repeated recording cycles. The tests exercise discovery and environment handling in the SDK mock host, run an instrumented Go app, check both analyzers and compare benchmark totals with `go tool pprof -raw`. To test the chooser, tabs, profile viewer and analysis reports using real Go output with OpenIDEA’s iframe bridge and simulated host responses, use a local Chrome installation and a checkout of [OpenIDEA v0.1.61](https://github.com/l0ng-ai/openidea/tree/v0.1.61):

```sh
npm install --ignore-scripts --prefix target/ui playwright-core@1.66.1
NODE_PATH="$PWD/target/ui/node_modules" OPENIDEA_SOURCE=/path/to/openidea node tests/ui.cjs
```

For the packaged integration test, use a writable local checkout of OpenIDEA at v0.1.61 and its Rust toolchain. The script combines the upstream host fixture with the plugin test in a temporary Rust test file, removed on exit. It installs the unsigned archive into a disposable host, imports a GoLand run configuration, captures real profiles, verifies Git and nested-module scopes, exercises the on-save inspection and editor action, and checks cancelled and confirmed writes.

```sh
OPENIDEA_SOURCE=/path/to/openidea tests/host.sh
```

Set `GO_PROFILER_PREVIOUS_ARCHIVE` to the absolute path of a previous local build to include an upgrade check. Host tests also exercise skill discovery, revocation, disable, reload, process cleanup and uninstall.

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
release="$PWD/dist/signed/0.9.0-dev.3"
GO_PROFILER_MARKET_INDEX="$release/index.json" \
GO_PROFILER_ARCHIVE="$release/norosaroyan.go-profiler-0.9.0-dev.3.oiplugin" \
GO_PROFILER_PREVIOUS_ARCHIVE=/path/to/norosaroyan.go-profiler-0.1.0.oiplugin \
RUSTUP_TOOLCHAIN=1.98.0 tests/host.sh
```

Attach the verified package and checksum to the release. Download the public asset, compare its bytes, then add a version entry to the [registry](https://github.com/l0ng-ai/openidea-plugins#publishing-a-plugin). Never edit a signed archive. See [OpenIDEA’s signing guide](https://openidea.sh/en/plugins/publishing/packaging) for key rotation.

## Dock integration

The [OpenIDEA badge API](https://github.com/l0ng-ai/openidea/blob/v0.1.61/docs/en/plugins/guides/views.mdx#stripe-badges-api-121) accepts short text. For a theme-colored green circle on the dock, the source checkout includes `integrations/openidea-0.1.61-stripe-dot.patch`. It renders a single filled-circle marker from any plugin as a running indicator. This optional change requires rebuilding OpenIDEA. Installing the profiler package leaves the IDE unchanged.

With the SDK frontend dependencies installed and Python 3.11+, run `OPENIDEA_SOURCE=/path/to/openidea tests/dock.sh` for the stock and patched dock tests in a temporary directory. On macOS, unpack the plugin and run `swift tests/sdk/webkit.swift /path/to/openidea /path/to/unpacked-plugin /path/to/output-directory` to exercise the packaged page with simulated messages in WKWebView.

[MIT license](../LICENSE) · [Third-party notices](../NOTICE)
