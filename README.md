# Go Profiler for OpenIDEA

Record a Go program while it runs, find the calls that consume CPU or memory, and jump from the profile to the source. The **Go Optimization** tool window also shows compiler escape decisions and how much space a different struct layout could save.

[Download the latest signed release](https://github.com/NoroSaroyan/openidea-go-profiler/releases/latest) · [Usage guide](docs/usage.md) · [What’s new](CHANGELOG.md) · [Report an issue](https://github.com/NoroSaroyan/openidea-go-profiler/issues)

**New in 1.0.0:** [Go Leak Detective](docs/usage.md#go-leak-detective) compares goroutine stacks before, during and after a workload. Run **Find Action → Go Leak Detective** to inspect a dump, or choose **More snapshots → Goroutine dump (wait states)** in a live run. You can upgrade directly from 0.9.1 with the same optional permissions.

![Go Optimization showing CPU and heap at the same instant, with capture controls and a session profile](images/live-session.png)

## Install

Use **OpenIDEA 0.1.61** or a compatible build with plugin API `^1.24`. Local profiling and analysis need **Go 1.24+** on the project machine’s `PATH`. You can open a saved pprof file without installing Go.

- **Marketplace** — In **Settings → Plugins**, search the marketplace for **Go Profiler** by **NoroSaroyan**. Check the version before installing.
- **Install from disk** — Download the signed `.oiplugin` from [Releases](https://github.com/NoroSaroyan/openidea-go-profiler/releases). In the gear menu under **Settings → Plugins**, choose **Install Plugin from Package File…** and select it. Review the publisher and optional permissions.

Open **Tools → Go Optimization** or click the gauge beside Terminal. For a saved file, choose **Import** or drop a binary pprof file on the tool window. Drop two files together to compare them, baseline first.

## Record your first profile

1. Save your changes. In **Profiling with pprof**, choose a main package or saved Go configuration and select **Run with Profiler**.
2. Select **Start CPU Recording** and exercise a repeatable workload. You can take **Heap with GC**, **Allocs** and **Goroutine** snapshots during the same run.
3. Select **Stop CPU** to open the result. The red square stops the entire app and discards any unfinished recording.
4. In **Flame graph**, click a wide frame to zoom and press **Esc** to move back. Use **Top** to sort by cost and **Lines** to find the corresponding source.
5. Choose **Pin baseline**, repeat the same workload after your change and open **Top** to compare. Use **Save as…** to keep a copy.

### Try it on a small benchmark

Open [tests/workload](tests/workload) as a project. Choose **Benchmarks**, set **Package** to `.`, **Name filter** to `^BenchmarkEncode$` and **Profile** to **Memory**. Select **Start profiling**, choose `alloc_space` and follow the calls below `json.Marshal`. Frame width shows the fraction of total allocated bytes attributed to that path.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/flame-graph.png">
  <img alt="Allocation flame graph from BenchmarkEncode, with JSON encoding and reflection frames" src="images/flame-graph-light.png">
</picture>

## Choose the right tool

| Question | Where to start |
| --- | --- |
| What is using CPU or blocking the app? | [Application, benchmark, test and running-service captures](docs/usage.md#capture-options) |
| Did my workers shut down? | [Go Leak Detective](docs/usage.md#go-leak-detective) compares goroutine counts before, during and after work. Inspect wait states, creation sites and Go’s runtime leak markers when available. |
| What is still in memory? | Compare `inuse_space` after GC with `alloc_space` for total allocation volume. [Read a profile](docs/usage.md#read-and-compare) |
| Why does a value escape to the heap? | [Escape analysis](docs/usage.md#escape-analysis) shows compiler decisions, source locations and flow paths. |
| Can a struct occupy less memory? | [Struct optimization](docs/usage.md#struct-optimization) compares field order, padding and size. Review eligible edits before applying them. |
| Can an OpenIDEA agent help interpret a profile? | [The optional Go profiler skill and MCP tools](docs/usage.md#profiler-mcp-tools) share the same sessions and retained profiles. |

![The sample struct on arm64, showing a possible reduction from 24 to 16 bytes per value](images/struct-results.png)

## Permissions and privacy

Open, compare and export existing profiles without granting plugin capabilities. **Only run Go tools in trusted projects.** The helper uses a temporary build overlay and private files. It opens no HTTP listener. The viewer processes profile data locally. Review source paths, labels, environment values and application output before sharing a capture with anyone, including an agent.

| Optional grant | What it enables |
| --- | --- |
| `process:go` | Runs `go run`, `go test`, `go list` and `go build` with your account’s privileges. This can execute project code and download dependencies. |
| `project.read` | Discovers packages and configurations, reads selected environment files, checks source and opens sampled locations. |
| `net:127.0.0.1` | Fetches profiles from an existing pprof service on the chosen loopback port of the project machine. |
| `editor.read` and `events` | Checks open documents for edits, clears stale annotations and supports opt-in inspections on save. With `events`, closing a project stops its profiled apps. |
| `vcs.read` | Finds tracked changes for the **Uncommitted files** analysis scope. |
| `storage` | Retains inspection preferences and, when enabled, recent profiles across restarts. |
| `project.write` | Allows confirmed struct field reordering. Keep this disabled for read-only analysis. |

## Verify a download

The plugin ID is `norosaroyan.go-profiler`. Signed releases use the [registered publisher key](https://github.com/l0ng-ai/openidea-plugins/blob/main/publishers/norosaroyan.toml). Download the matching `.sha256` file alongside the package and run the following from the download directory.

```sh
shasum -a 256 -c norosaroyan.go-profiler-1.0.0.oiplugin.sha256
openidea-plugin check norosaroyan.go-profiler-1.0.0.oiplugin
```

The checksum verifies the download. OpenIDEA checks the package signature against its marketplace index. See [signing and verification](docs/development.md#sign-a-release) for the publisher workflow.

[Screenshots and troubleshooting](docs/usage.md#troubleshooting) · [Build and test](docs/development.md) · [MIT license](LICENSE) · [Third-party notices](NOTICE)

This community plugin uses the Go toolchain and the OpenIDEA plugin SDK. It is independent of JetBrains.
