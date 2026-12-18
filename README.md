# Go Profiler for OpenIDEA

Find where a Go workload spends time or allocates memory. Capture a test, a benchmark or a running service, explore the stacks and compare the result with a baseline in one tool window.

![Go Profiler showing an allocation flame graph for a JSON benchmark](images/flame-graph.png)

## Install

Requires OpenIDEA **0.1.61** or a compatible later release (plugin API `^1.24`).

1. Download the signed `.oiplugin` from [Releases](https://github.com/NoroSaroyan/openidea-go-profiler/releases/latest).
2. In **Settings → Plugins**, open the gear menu, choose **Install Plugin from Package File…** and select the download. Enable only the permissions you need.
3. Choose **Tools → Open Go Profiler**, or right-click a Go file and choose **Open Go Profiler**.

Publisher: `norosaroyan` · Plugin: `norosaroyan.go-profiler`

Ed25519 public key: `dVo6cuIpma1jgj8vf6wzeGdWCKHJWeQi6OJBKvx44YQ=`

## Capture a profile

| From | How | Available profiles |
| --- | --- | --- |
| Benchmarks | Select one package, e.g. `.` or `./internal/store`. Use a Go regular expression like `^BenchmarkEncode$` to narrow the run. | CPU, memory, block, mutex |
| Tests | Select one package and optionally filter with an expression like `^TestLookup$`. | CPU, memory, block, mutex |
| Running service | Enter the port of an existing [net/http/pprof](https://pkg.go.dev/net/http/pprof) endpoint on `127.0.0.1`. CPU captures last 1–30 seconds. | CPU, heap, allocations, goroutines, block, mutex, thread creation |
| Saved profile | Choose **Open profile…** or drop a binary pprof file into the window. | Gzip-compressed or raw `profile.proto` |

For a quick trial, open `tests/workload` as a trusted project with Go 1.24 or newer. Select **Benchmarks → Memory**, leave the package at `.` and click **Start profiling**. Choose `alloc_space` to see the bytes allocated while encoding JSON.

For tests and benchmarks, save your changes first. Go reads files from disk. Each capture runs `go test` once with caching disabled and one profiling flag. Cancel from the OpenIDEA task in the status bar. The test binary has a two-minute timeout, with a three-minute limit including compilation.

Service capture uses the project machine's loopback interface. For a remote workspace, that means the remote machine. Keep profiling endpoints private. The service must enable block and mutex sampling to produce useful contention profiles. This release doesn't inject hooks into application builds or start a profiling server.

## Read and compare

- **Flame graph:** widths show the proportion of the selected metric below each frame. Select a frame to zoom, then use its file and line link to open project source. Colors separate frames.
- **Functions:** *Self* is cost directly in a function. *Total* includes descendants and counts a recursive function once per sample. Click a heading to sort. Source links point to a sampled line; files must match the open project.
- **Call tree:** expand a caller to see which paths account for its cost. Search by function name, or select a string label recorded by `pprof.Do` to isolate a workload.
- **Compare:** choose **Pin baseline** and capture or open the second profile, or drop two profiles together, baseline first. The Functions table shows changes in self cost and in share of the total (percentage points), including functions that disappeared. A rise from 10% to 13% is **+3 pp**. Match the workload, profile kind and duration when interpreting raw differences. The viewer matches sample names and units; block and mutex profiles can both report `delay`.

Use **Save as…** to keep the original profile before closing or moving the view. The current profile and baseline live in the page's memory. Profiles can contain source paths and application labels. Review them before sharing.

### Limits

The viewer accepts up to 16 MiB per file, 48 MiB after decompression, and limits very deep or complex stacks. It expects nonnegative integer samples. Compare the original profiles instead of loading a precomputed signed diff. Text reports, execution traces and external binary symbolization are unsupported. For an empty CPU profile, run a longer workload. For a heap profile, try another sample type: `inuse_space` measures live memory and `alloc_space` measures cumulative allocations.

## Permissions

All three are optional. Opening, comparing and saving profiles via the IDE dialogs work without them. The viewer runs locally with no analytics or uploads.

| Capability | Purpose |
| --- | --- |
| `process:go` | Starts `go test` with separate arguments for the selected package, filter and profiling flags. **Only grant this for trusted code.** Tests execute with your account's privileges and the Go tool may download dependencies. The profile goes into the plugin's private directory and is cleared after the command returns. An interrupted IDE process can leave a file there. |
| `net:127.0.0.1` | Requests `/debug/pprof/` profiles from the chosen port on the project machine. |
| `project.read` | Resolves the selected package and source paths, including Go module paths from `go.mod` for `-trimpath` builds. |

Manage grants in **Settings → Plugins → Go Profiler**.

## Build and test

Use Rust 1.95 or newer, [the OpenIDEA plugin CLI](https://openidea.sh/en/plugins/quickstart) for v0.1.61, Go 1.24+ and Node.js 22+. The SDK tag and Cargo lockfile pin the component dependencies. The web files are shipped as written.

```sh
rustup target add wasm32-wasip2
cargo test --locked
node --test tests/profile.test.cjs
RUSTFLAGS="--remap-path-prefix=$HOME=/home/builder" cargo build --locked --target wasm32-wasip2 --release
mkdir -p dist
cp target/wasm32-wasip2/release/openidea_go_profiler.wasm dist/plugin.wasm
openidea-plugin check .
openidea-plugin pack .
```

The tests exercise the SDK mock host, run a real Go benchmark and compare profile totals with `go tool pprof -raw`. To run the optional browser smoke test with a local Chrome installation and a checkout of [OpenIDEA v0.1.61](https://github.com/l0ng-ai/openidea/tree/v0.1.61):

```sh
npm install --ignore-scripts --prefix target/ui playwright-core@1.66.1
NODE_PATH="$PWD/target/ui/node_modules" OPENIDEA_SOURCE=/path/to/openidea node tests/ui.cjs
```

[MIT license](LICENSE) · [Third-party notices](NOTICE)
