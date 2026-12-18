# Go Profiler for OpenIDEA

Run a Go application in OpenIDEA, watch its CPU and heap usage, and capture profiles while it runs. Follow hot paths to source lines, compare two runs, or ask the compiler which values escape to the heap.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/flame-graph.png">
  <img alt="Go Optimization showing an allocation flame graph for a JSON benchmark" src="images/flame-graph-light.png">
</picture>

## Install

Requires OpenIDEA **0.1.61** or a compatible later release (plugin API `^1.24`). For application, benchmark, test and analysis modes, have Go 1.24+ on the project machine's `PATH`. Import and HTTP capture work without a local Go installation.

1. Download the signed `.oiplugin` from [Releases](https://github.com/NoroSaroyan/openidea-go-profiler/releases/latest).
2. In **Settings → Plugins**, open the gear menu, choose **Install Plugin from Package File…** and select the download. Enable only the permissions you need.
3. Click the **Go Optimization** gauge in the lower-left tool window bar, beside **Terminal**. The profiler opens in the bottom dock. You can also use **Tools → Go Optimization** or right-click a Go file.

The gauge also appears in the main toolbar for Go projects and in the Go Run console. It opens the profiler without launching code or attaching to a process. The dock button shows **RUN** during a live session and **REC** during CPU recording when tool window badges are enabled. OpenIDEA respects your saved window placement. All views follow the IDE's light or dark theme, including while you switch themes.

Publisher: `norosaroyan` · Plugin: `norosaroyan.go-profiler`

Ed25519 public key: `dVo6cuIpma1jgj8vf6wzeGdWCKHJWeQi6OJBKvx44YQ=`

## Run an application

1. Save your changes. Select **Application**, enter a main package such as `./cmd/server` and click **Run with profiler**. Arguments after the package go directly to the program. Use quotes to group words, for example `-name "test server"`. There is no shell expansion or interactive stdin.
2. Watch the process output, CPU, heap and goroutine count. CPU is process time divided by wall time: 100% is one fully used core. Heap includes objects awaiting collection.
3. Click **Record CPU**, exercise the app, then click **Finish CPU**. You can also take a snapshot during recording. Select the process name to return to the console and charts.
4. Click **Stop** to end the application. Finish a CPU recording first if you want to keep it. An unfinished recording is lost when the process exits.

![CPU, heap and goroutine measurements from the sample application](images/live-session.png)

The plugin launches one app at a time with `go run -overlay`. The overlay adds a profiling goroutine at build time. It exchanges commands and data through private files, leaves the project's Go files untouched and starts no HTTP listener. The application itself still runs normally, including any listeners and side effects it has. Use a trusted development workload.

The helper samples metrics about twice per second, sets block sampling to one event per millisecond of blocked time on average and mutex sampling to one in ten contention events. The app can change these rates. Instrumentation affects performance, allocations, goroutine counts and deadlock detection. Use a benchmark to confirm an improvement.

## Capture options

| From | How | Available profiles |
| --- | --- | --- |
| Application | Launch a main package and take repeated snapshots in the same process. | CPU, heap with or without a forced GC, allocations, goroutines, block, mutex, thread creation, goroutine leaks when supported |
| Benchmarks | Select one package, e.g. `.` or `./internal/store`. Use a Go regular expression like `^BenchmarkEncode$` to narrow the run. | CPU, memory, block, mutex |
| Tests | Select one package and optionally filter with an expression like `^TestLookup$`. | CPU, memory, block, mutex |
| Running service | Enter the port of an existing [net/http/pprof](https://pkg.go.dev/net/http/pprof) endpoint on `127.0.0.1`. CPU captures last 1–30 seconds. | Same profile types as Application, subject to runtime support |
| Saved profile | Choose **Open profile…** or drop a binary pprof file into the window. | Gzip-compressed or raw `profile.proto` |

For a quick trial, open `tests/workload` as a trusted project. Use **Application** with `./cmd/sample`, or **Benchmarks → Memory** with `.` and **Start profiling**. Choose `alloc_space` to see the bytes allocated while encoding JSON.

For tests and benchmarks, save your changes first. Go reads files from disk. Each capture runs `go test` once with caching disabled and one profiling flag. Cancel from the OpenIDEA task in the status bar. The test binary has a two-minute timeout, with a three-minute limit including compilation.

Service capture uses the project machine's loopback interface. For a remote workspace, that means the remote machine. Keep profiling endpoints private. The service must enable block and mutex sampling to produce useful contention profiles. **Heap after GC** requests garbage collection and can affect latency. The optional `goroutineleak` profile requires a runtime that provides it.

## Read and compare

- **Flame graph:** width shows the fraction of the metric below a frame. Hover for costs, select a frame to zoom and press **Esc** to move up one level.
- **Top:** *Self* is cost directly in a function. *Total* includes descendants and counts a recursive function once per sample. Click a heading to sort, or a function to open its call graph.
- **Graph:** follow a function's immediate callers and callees. Each edge shows the cost of samples that traversed it, counting each sample once.
- **Tree:** expand a caller to see which paths account for its cost. Search by name, or select a string label recorded by `pprof.Do` to isolate a workload.
- **Lines:** find the sampled source lines with the highest self or total cost. Click a source link to open the corresponding Go file in the project. Make sure the project matches the build you measured.
- **Compare:** choose **Pin baseline** and capture or open the second profile, or drop two profiles together, baseline first. **Top** shows changes in self cost and share of the total, including functions that disappeared. A rise from 10% to 13% is **+3 pp**. Use **Changes only** to hide unchanged rows. Match the workload, profile kind and duration when interpreting raw differences. The viewer matches sample names and units; block and mutex profiles can both report `delay`.

The clock menu keeps up to eight recent profiles (32 MiB of original files) in the current view's memory. **Save as…** keeps the original profile after you close or move the view. Profiles can contain source paths and application labels. Review them before sharing.

## Analyze a package

Select **Analyze**, enter a package, choose a report and click **Analyze package**. Both reports use saved files and exclude tests.

- **Escape analysis** runs `go build -gcflags=-m` and groups compiler messages into heap escapes, inlining and all decisions. Check the actual workload in a profile before optimizing a reported escape.
- **Struct layout** uses `go list` and `go/types` for the Go architecture running the helper. It shows size, padding and a possible smaller field order. The preview covers named, package-level, non-generic structs in packages without cgo. It never rewrites fields. Check positional literals, serialization, alignment and unsafe access before changing the layout.

### Limits

The viewer accepts up to 16 MiB per file, 48 MiB after decompression, and limits very deep or complex stacks. It expects nonnegative integer samples. Compare original profiles instead of loading a precomputed signed diff. Text reports, execution traces, core dumps and external binary symbolization are unsupported. For an empty CPU profile, run a longer workload. For a heap profile, try another sample type: `inuse_space` measures live memory and `alloc_space` measures cumulative allocations.

## Permissions

All three are optional. Opening, comparing and saving profiles via the IDE dialogs work without them. The viewer runs locally with no analytics or uploads.

| Capability | Purpose |
| --- | --- |
| `process:go` | Runs `go run`, `go test`, `go build` and `go list` for the selected mode. **Only grant this for trusted code.** Applications, tests and build tools run with your account's privileges. Go may download dependencies. The plugin writes helpers and temporary capture data in its private directory. It clears captured bytes after reading them; a crash or interruption may leave files there. |
| `net:127.0.0.1` | Requests `/debug/pprof/` profiles from the chosen port on the project machine. |
| `project.read` | Required with `process:go` for **Application** to scope the session to its project and check for overlay conflicts. Also resolves the selected package and source paths, including module paths from `go.mod` for `-trimpath` builds. |

Manage grants in **Settings → Plugins → Go Profiler**.

## Build and test

Use Rust 1.95 or newer, [the OpenIDEA plugin CLI](https://openidea.sh/en/plugins/quickstart) for v0.1.61, Go 1.24+ and Node.js 22+. The SDK tag and Cargo lockfile pin the component dependencies. The web files are shipped as written.

```sh
rustup target add wasm32-wasip2
cargo test --locked
node --test tests/*.test.cjs
RUSTFLAGS="--remap-path-prefix=$HOME=/home/builder" cargo build --locked --target wasm32-wasip2 --release
mkdir -p dist
cp target/wasm32-wasip2/release/openidea_go_profiler.wasm dist/plugin.wasm
openidea-plugin check .
openidea-plugin pack .
```

The tests exercise the SDK mock host, run an instrumented Go app, check both analyzers and compare benchmark totals with `go tool pprof -raw`. To run the optional browser smoke test with a local Chrome installation and a checkout of [OpenIDEA v0.1.61](https://github.com/l0ng-ai/openidea/tree/v0.1.61):

```sh
npm install --ignore-scripts --prefix target/ui playwright-core@1.66.1
NODE_PATH="$PWD/target/ui/node_modules" OPENIDEA_SOURCE=/path/to/openidea node tests/ui.cjs
```

[MIT license](LICENSE) · [Third-party notices](NOTICE)
