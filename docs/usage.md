# Using Go Profiler

[Install and permissions](../README.md#install) · [Capture options](#capture-options) · [Compare profiles](#read-and-compare) · [Go Leak Detective](#go-leak-detective) · [Escape analysis](#escape-analysis) · [Struct optimization](#struct-optimization) · [Troubleshooting](#troubleshooting)

Open **Tools → Go Optimization**. The **Tools** tab is the starting point for profiling, compiler analysis and struct layout. To inspect an existing binary pprof file, choose **Import**. This works without project or process permissions.

![Configuration selector, currently running process and recent profiles](../images/tools.png)

## Run an application

1. Save your changes. In **Tools → Profiling with pprof**, choose a saved Go configuration or a main package. The profiler checks `main.go` files and indexed `main` symbols without running Go. The Go gutter action prepares a main package, test or benchmark. Review the selected configuration and filter before starting.
2. Expand **Settings** to add program arguments or refresh the list. Use quotes to group words, for example `-name "test server"`. If the package is missing, choose **Enter a main package…** and enter its directory, such as `./cmd/server`.
3. Click **Run with Profiler**. The tab shows CPU above Heap Memory. A CPU reading of 100% means one fully used core. Heap shows current and peak allocated bytes in the visible five minutes, including objects awaiting collection. Hover over the charts or focus them and use the arrow keys to inspect both readings at the same instant.
4. Click **Start CPU Recording**, exercise the app, then click **Stop CPU**. **Heap with GC**, **Allocs** and **Goroutine** can capture snapshots during recording. **More snapshots** lists every available kind and replaces the shortcuts in narrow windows. Each capture opens in its own tab.
5. Expand **Output** to read the console and sampling settings. **Live charts** and **Session profiles** also collapse independently. Closing an application tab leaves the app running. Reopen it from **Tools → Running processes**. A reloaded tool window restores the last 64 KiB of output and the elapsed CPU recording time for each live process. Use the application picker to switch between concurrent runs.
6. Finish a CPU recording before using the red square to stop the application. Stopping the app discards an unfinished recording. **Rerun with Profiler** reuses the launch request for an ended run in this window.

If two windows share a project, both can show live metrics. A snapshot opens in the window that requested it. If that view closes or reloads during capture, allow up to 50 seconds for the request to expire. The next poll discards the unread result.

With the optional `events` permission, closing the last window for a project stops its profiled apps and clears unread captures. Saved profiles remain available when you reopen the project. If you decline `events`, stop your runs before closing or switching projects.

![Linked CPU and heap readings, snapshot controls and the session profile list](../images/live-session.png)

A green circle on the main toolbar gauge and session tab marks a running app. OpenIDEA 0.1.61 paints the dock marker in its badge text color. **REC** takes precedence there during CPU recording. The Run console shortcut selects a matching saved configuration by ID for review. It does not attach to an existing process.

### Configurations and environment

The chooser reads saved Go configurations from `.openidea/run.local.toml` and `.openidea/run.toml`. To reuse a GoLand configuration, use OpenIDEA's **Find Action → Import Run Configurations from JetBrains (.run, .idea)**, save the imported configuration, then select **Settings → Refresh configurations** in the profiler. Choose the saved configuration by name to use its arguments and environment.

The app inherits OpenIDEA's process environment. The profiler adds variables in this order, with later sources taking precedence among additions:

1. `.env` in the selected Go module, falling back to the project root if the module has none. Turn off **Settings → Automatically load .env if present** to skip this step.
2. Environment files listed in the saved configuration, in order. Relative paths start at the project root. Files must be inside the project.
3. Explicit variables from the saved configuration.

OpenIDEA's plugin API rejects attempts to replace inherited variables, set loader variables or clear the inherited environment. If a name conflicts, remove the duplicate or disable automatic `.env` loading as appropriate. The profiler can add up to 63 variables, each with a value of at most 4 KiB. Settings shows counts. Application output can still contain secrets.

The profiler runs the whole package from its module directory, including nested modules. It appends any additional arguments to the saved program arguments. The supported Go build options are `-tags`, `-race`, `-trimpath`, `-mod` and `-buildvcs=false`. File-only targets, a different working directory, prerequisite tasks, redirection and unsupported tool arguments require a different configuration. Shell expansion and interactive stdin are unavailable.

### How capture works

The plugin supports up to eight concurrent processes with `go run -overlay`. The overlay adds a profiling goroutine at build time. It exchanges commands and data through private files, leaves the project's Go files untouched and starts no HTTP listener. The application itself still runs normally, including any listeners and side effects it has. Use a trusted development workload.

The helper samples about twice per second. Each process keeps a rolling five-minute chart history in the open view. Choose **Recent profiles → Settings** to change the memory interval (524,288 bytes), average block interval (10,000 ns) and mutex sampling fraction (1 in 10) for new runs and corresponding test captures. Smaller values increase overhead. The live view displays startup settings. The application can override them. Enable parallel runs in a saved configuration to run the same one twice. Instrumentation affects performance, allocations, goroutine counts and deadlock detection. Use a benchmark to confirm an improvement.

## Capture options

| From | How | Available profiles |
| --- | --- | --- |
| Application | Launch a main package and take repeated snapshots in the same process. | CPU, heap with or without a forced GC, allocations, goroutines, block, mutex, thread creation, goroutine leaks when supported |
| Benchmarks | Select one package, e.g. `.` or `./internal/store`. Use a Go regular expression like `^BenchmarkEncode$` to narrow the run. | CPU, memory, block, mutex |
| Tests | Select one package and optionally filter with an expression like `^TestLookup$`. | CPU, memory, block, mutex |
| Running service | Enter the port of an existing [net/http/pprof](https://pkg.go.dev/net/http/pprof) endpoint on `127.0.0.1`. CPU captures last 1–30 seconds. | Same profile types as Application, subject to runtime support |
| Saved profile | Choose **Import** in Tools, **Open…** in a profile tab or drop a binary pprof file into the window. | Gzip-compressed or raw `profile.proto` |

### Record a test or benchmark

For a quick trial, open [tests/workload](../tests/workload) as a trusted project. Choose `go build example.org/workload/cmd/sample` and click **Run with Profiler**. For a benchmark, select **Benchmarks** in the same list, set **Package** to `.` and **Profile** to **Memory**, then click **Start profiling**. Choose `alloc_space` to see the bytes allocated while encoding JSON.

To collect both CPU and allocation samples from the example in one run, set **Profile** to **CPU** and **Name filter** to `^BenchmarkEncode$`. Expand **Capture more profiles in the same run**, check **Memory** and select **Start profiling**. Each result gets its own tab. Extra sampling can change the measurements.

![BenchmarkEncode configured for CPU and memory profiling in one run](../images/benchmark.png)

For tests and benchmarks, save your changes first. Go reads files from disk. The profiler resolves the owning module, runs `go test -json` once with caching disabled and requires a completed test or benchmark measurement. Choose **Capture more profiles in the same run** to collect several kinds at once. **Test output** retains the last 64 KiB in the current view. An empty or skipped workload produces no result tab. Named Go test configurations can reuse their package, test filter, supported flags and explicit environment. Test binary arguments and automatic dotenv loading for tests are disabled. Cancel from the OpenIDEA task in the status bar. The test binary has a two-minute timeout, with a three-minute limit including compilation.

### Connect to a running service

Choose **Running service**, set the port and profile type, then select **Start profiling**. The service must already expose `/debug/pprof/`. For CPU, choose a duration between 1 and 30 seconds.

Service capture uses the project machine's loopback interface. For a remote workspace, that means the remote machine. Keep profiling endpoints private. The service must enable block and mutex sampling to produce useful contention profiles. **Heap after GC** requests garbage collection and can affect latency. The optional `goroutineleak` profile requires a runtime that provides it.

## Read and compare

Start with the metric above the graph. CPU time helps locate busy code. For memory profiles, `alloc_space` counts bytes allocated over time and `inuse_space` counts bytes still in use at sampling. The `_objects` variants count objects instead of bytes. A high allocation rate alone does not establish a leak.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/flame-graph.png">
  <img alt="Go Optimization showing an allocation flame graph for a JSON benchmark" src="../images/flame-graph-light.png">
</picture>

- **Flame graph** shows the fraction of the selected metric below each frame. Select a frame to zoom and press **Esc** to move up one level. Invert the graph, switch colors, step through search matches or export PNG. Shift-click reverses the click-for-source preference. Clipboard export depends on the webview.
- **Top** includes self and cumulative percentages and a running sum of visible self costs in the current sort order. *Self* is cost directly in a function. *Total* includes descendants and counts a recursive function once per sample. Click a heading to sort, or a function to open its call graph.
- **Graph** opens on immediate callers and callees. Switch to **Merged graph** or **Call tree** to follow multiple levels. Adjust node count and cost thresholds, drag to pan, zoom and Shift-click for source. A merged edge counts once per sample. A path can include repeated calls.
- **Tree** shows both the share of all samples and the share of each parent. Expand a caller to follow individual paths. Search by name, or select a string label recorded by `pprof.Do` to isolate a workload.
- **Lines** lists sampled source lines by self or total cost. Select **In editor** to annotate up to 1,000 hot lines across saved project files. Inline labels depend on the current metric. Source revisions are unverified. Ambiguous trimmed paths are refused. Click a source link to open the corresponding Go file in the project. Make sure the project matches the build you measured.
- To **compare**, choose **Pin baseline** and capture or open the second profile, or drop two profiles together, baseline first. **Top** shows changes in self cost and share of the total, including functions that disappeared. A rise from 10% to 13% is **+3 pp**. Use **Changes only** to hide unchanged rows. Match the workload, profile kind and duration when interpreting raw differences. The viewer matches sample names and units. It refuses to compare block and mutex delays when the filenames identify different kinds. Renamed captures can be ambiguous.

### Save or remove a capture

**Tools → Recent profiles** keeps up to 20 results or 32 MiB. Closing a tab leaves the result in recents. Removing a recent item leaves open tabs alone. To save captures and validated imports across restarts, enable **Keep recent profiles across restarts** and grant storage. Copies are private to the plugin and indexed by project. The SDK has a shared 64 MiB limit including encoding and other projects. If storage fills, export the result using **Save as…**. Hiding a profile in a session or in recents leaves its stored bytes until eviction or **Clear saved copies**. Clearing deletes this project's retained copies, leaving original files and open tabs alone. With a tab focused, use the arrow keys to switch tabs or **Delete** to close one. Use **Save as…** to keep a profile after you close or move the view. Profiles can contain source paths and application labels. Review them before sharing.

## Go Leak Detective

**Growth alone doesn’t prove a leak.** A worker pool can grow under load and shrink again. Compare the same build and capture format before, during and after a repeatable workload.

1. In a live run, choose **More snapshots → Goroutine dump (wait states)**. For a service, choose **Running service**, its port and the same dump option. This requests `/debug/pprof/goroutine?debug=2` on the project machine.
2. Start the workload and choose **Capture again**. Select a growing stack to see its waits and the line that created the workers. For a `chan receive` wait, check who closes the channel and whether cancellation can release the receiver.
3. Stop sending work. Once requests finish, choose **Capture after drain**. A worker count of **1 → 3 → 0** appears under **Back to baseline**. For **1 → 3 → 3**, inspect the **+2** row under **Still above baseline**. This filter requires growth during work as well as a final count above baseline. Repeat to see if the count keeps climbing.

All-stack captures pause the program and can include arguments, paths and labels. The live helper briefly writes the dump to its private snapshot file; the plugin clears it after reading. Text dumps bypass profile history and profiler MCP tools. **Edit dumps → Clear dumps** removes them from the viewer. Start a new set when changing sessions, ports or builds.

### Open existing captures

- **Text:** Open **Find Action → Go Leak Detective**. Paste, import or drop up to three complete captures, earliest first, up to 2 MiB of UTF-8 text each. Choose **Inspect dump** or **Compare dumps** (Ctrl/Cmd+Enter). For a third paste, select **Check again after work drains**. Use `debug=2`, `runtime.Stack` or a plain or JSON `go test` timeout from one package for wait states, reported minutes and creation sites. `debug=1` gives counts without wait reasons. Keep each box to a single dump.
- **Binary pprof:** Drop one to three matching goroutine profiles, or take a **Goroutine** snapshot and **Pin baseline**. Open the next snapshot in **Go Leak Detective**. To compare three snapshots, choose **Pin during work**, then capture again after shutdown. The label picker includes labels from earlier captures; an absent label contributes zero. Check the order if profile timestamps disagree. Binary pprof omits wait states.
- **Runtime leak detection:** **Goroutine leaks (runs GC)** requires a runtime with `goroutineleak`: Go 1.27+, or Go 1.26 built with `GOEXPERIMENT=goroutineleakprofile`. It runs a leak-detection GC and can affect latency. Its binary and `debug=1` outputs contain only goroutines marked by Go. `debug=2` includes all goroutines; **Marked by Go** selects stacks with an explicit runtime marker in the final dump. A zero count can still miss a worker blocked on a reachable channel.

### Interpret a comparison

**Growth** is the final count minus the first count. Select a column heading to sort. Groups use the ordered functions, files, lines and creation site when present. Wait states, arguments, offsets, labels and goroutine IDs do not split a group. IDs identify examples in each dump; counts cannot establish which individual goroutines survived. Different lines or unavailable frames can split or combine groups.

If several stacks share a creation site, the detail pane shows their combined counts. **Show all … stacks** helps distinguish workers changing wait sites from a growing worker pool. Search frames, files and states with **/**. Press **Enter** in search to reach the list, use **↑/↓** or **Page Up/Down** to move, **Enter** to inspect a stack, and **Esc** to return.

For a full dump, search `#42` or `goroutine 42` to inspect that goroutine in the **last dump**. Its wait state appears above the group totals. **Show parent** follows the creator ID within the same dump. If the parent already exited or its stack was omitted, use the **Created by** source link. **Back to child stack** restores your search and filters. **Wait ≥1 min** shows stacks with at least one reported wait of a minute or longer in the last dump. Go can omit durations.

Go Leak Detective recognizes Go’s deadlock and test timeout messages. A direct send or receive on a nil channel will block forever. Check where the channel should have been initialized. An empty `select {}` may be intentional in a long-running process. A deadline expiring or the runtime reporting a deadlock is separate from Go explicitly marking a goroutine as leaked.

Source links require **project.read**. The plugin resolves absolute project paths and unique module paths, then checks the saved source, line and enclosing Go declaration. It can reject unsaved files, ambiguous modules and unsupported compiler symbols. Captures omit source revisions, so verify the checkout even when a link works.

## Escape analysis

Open **Tools → Escape analysis**. Select **File** or **Run package**, then choose the compiler decisions you want to see. Start with **Escape to Heap**, **Moved to Heap** and **Leak Param**. Use **Can Inline**, **Inlining Call** and **Other** to investigate optimization decisions. The fields suggest project files and package directories. Enter a project-relative path manually if it is missing. Use `.` for the project root.

![Escape analysis settings](../images/escape-analysis.png)

- **Environment Variables for the Go Process** accepts `NAME=value` entries separated by semicolons or newlines. Optionally load the module or project `.env` and the selected matching configuration's environment. Explicit entries take precedence. OpenIDEA rejects overrides of inherited variables. Values are kept in the current view for reruns, never written to plugin preferences.
- **Run Escape Analysis** builds the saved package using the compiler's `-m=2` log and structured `-json=0` events, then discards the binary. Structured events supply source positions for escape flows. The text log covers other decisions and missing or oversized event files. Use **Categories** to combine filters after a run.
- **In editor** summarizes the filtered decisions by line. Hover over a function name at its declaration to see its filtered compiler decisions. The plugin checks the file against the content read when the source map was built. It skips mismatched files and rejects stale source jumps. Rerun after changing dependencies or editing during a build.
- File scope filters the package results so sibling declarations stay available. Tests are excluded. The tree groups compiler decisions by package, file, function and category. Select a decision to highlight its source, then follow individual flow steps. **Console output** shows the compiler text with normalized project paths.
- Use **Run again** for a new timestamped tab. The last six analysis tabs keep their own filters and searches. Verify runtime cost with a heap profile or a benchmark before optimizing.

In the sample project, analyze package `.` and expand **record.go → NewRecord → Escape to Heap**. The flow points to the returned pointer in [record.go](../tests/workload/record.go). A compiler decision alone does not tell you how often the path runs.

![Compiler decisions grouped by function with a linked flow](../images/escape-results.png)

## Struct optimization

Open **Tools → Struct optimization** and choose a scope. **Whole project** inspects the root and discovered nested modules. **Uncommitted files** uses OpenIDEA’s Git diff against HEAD, including staged files and tracked changes. Stage new files to include them. **File** checks one saved file in its package. **Custom scope** checks a package with or without its subpackages in the same module. **Inspect injected code** also considers self-contained Go raw strings marked with `// language=Go` on the preceding line. Snippets are parsed only.

![Struct analysis scopes and inspection settings](../images/struct-optimization.png)

Click **Analyze** and select a struct. The bars show field sizes and striped padding, drawn to the same scale. The table shows potential savings per value. **All structs** includes layouts with no suggested reduction. Expand skipped items to see build errors and unmeasured declarations. **Exclude paths** accepts comma-separated project-relative file and directory names. Alternate architecture sizes use the host build's source selection and are estimates for review only.

In the sample, `localRecord` uses 24 bytes on arm64. Moving `Counter` before the two byte fields reduces the suggested size to 16 bytes. The arithmetic is per value. Use a benchmark to measure the effect on your application.

![Measured struct sizes and suggested field order](../images/struct-results.png)

- **Apply selected** asks for confirmation before writing up to 100 selected fixes. Only the latest layout report can write. The plugin shows the old and new field order and verifies package membership, saved contents and editor text after confirmation. A save can invalidate a preview.
- **If a batch stops partway through**, earlier files stay changed. The error lists those files and where the batch stopped. Review their diffs and revert individual changes you don’t want. Fix the issue, choose **Run again** and review the remaining suggestions before applying them. Batch writes are separate from editor Undo.
- **Enable struct inspections for this project** runs Go tooling on save after confirmation. **Inspection settings** controls the minimum padding in bytes. Warnings require padding above that threshold and a measured size reduction. Open **Show Context Actions** (⌥Enter or Alt+Enter) on an eligible declaration to review and confirm a cached editor quick fix. Save again if the cache expired.
- The analyzer uses `go list` and `go/types` on the Go host architecture. It checks named package-level non-generic structs in non-cgo packages. It only reorders consecutive, single-field lines. Generated code, comments on fields, grouped or embedded fields, blanks, marked snippets and detected positional literals in the same package stay preview-only. The plugin also withholds edits for exported library types, detected aliases and derived types, tests or excluded files referencing the type, and detected layout-sensitive packages. These conservative checks cannot identify all external serialization or layout contracts. Review positional literals, serialization order, reflection, alignment and unsafe access before applying. Review the diff and run your tests afterward.

The interaction references are GoLand’s [escape analysis](https://www.jetbrains.com/help/go/escape-analysis.html) and [struct optimization](https://www.jetbrains.com/help/go/struct-optimization.html). This independent plugin uses the Go toolchain and the OpenIDEA plugin SDK.

## Profile size and format limits

The viewer accepts up to 16 MiB per file, 48 MiB after decompression, and limits very deep or complex stacks. It expects nonnegative integer samples. Compare original profiles instead of loading a precomputed signed diff. Text reports, execution traces, core dumps and external binary symbolization are unsupported. For an empty CPU profile, run a longer workload. For a heap profile, try another sample type. `inuse_space` measures live memory and `alloc_space` measures cumulative allocations.

## Profiler MCP tools

The bundled `go-profiler` skill guides OpenIDEA agents through selecting a workload, recording and interpreting a profile. The package declares 12 tools under the `norosaroyan_go_profiler__` prefix. Tool access defaults to off. Enable **Enable profiler MCP tools** in the project settings only when the agent can be trusted with application output and source paths. Capture and profile queries also require profile retention and the storage grant. OpenIDEA asks for confirmation on process and capture changes.

- Use `run_with_profiler` with a project-relative main package. Automatic dotenv loading is disabled. Read `list_profiled_runs` for session IDs and readiness, then `get_profiled_run_output` for recent output. Only agent-launched runs can be ended with `stop_profiled_run`.
- Use `take_profile`, `start_cpu_recording` and `stop_cpu_recording` with a session ID. These queue a request. Poll the session list and `list_profiles` for completion.
- Pass a profile ID to `profile_summary`, `profile_top_frames`, `profile_call_paths` or `profile_source_lines`. Specify a metric name and a limit of 1–100 when needed. The headless reader caps expanded input at 4 MiB and uses symbols already recorded in the profile.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| The marketplace still offers an older version | Choose **Settings → Plugins → gear → Rescan Plugins**. If 1.0.0 is missing, use the [signed package](https://github.com/NoroSaroyan/openidea-go-profiler/releases/latest) and confirm compatibility with API `^1.24`. |
| A downloaded package appears unsigned | Check the version and checksum. Refresh the marketplace index and confirm it includes the [publisher key](https://github.com/l0ng-ai/openidea-plugins/blob/main/publishers/norosaroyan.toml). Stop if the signature or publisher cannot be verified. Local builds omit the signature unless explicitly signed. |
| No package appears | Save the file, check **project.read**, and refresh the configurations. Enter a directory such as `./cmd/api` if discovery missed it. Confirm `go version` works on the project machine. |
| The app exits immediately | Expand **Output**. Check build errors, environment files, arguments and occupied ports. For short-lived work, profile a test or benchmark. |
| **No runtime updates** | The application may still be running. Check **Output** and free disk space. If updates don’t resume, stop the application and start a new run. An interrupted recording may be lost. |
| A run or profile is empty | Check the package and name filter. Try `go test -list . .` in that package, run a longer workload or choose another metric. |
| The service request fails | Check the port, the loopback grant, the service’s pprof handlers and whether another CPU profile is active. |
| Clicking source fails | Verify the checkout matches the build. Save modified files and rerun analysis. Trimmed paths that match multiple files need an untrimmed profile. |
| **Apply selected** is disabled | Select an eligible suggestion in the latest report. Check **project.write** and rerun after saving changes. Review skipped reasons before editing by hand. |

For a reproducible problem, [open an issue](https://github.com/NoroSaroyan/openidea-go-profiler/issues) with the OS, OpenIDEA, plugin and Go versions, a small example and the steps you took. Redact logs, configuration values and project paths.

Screenshots show this plugin in its UI test harness. The benchmark profiles and compiler output come from [the sample Go module](../tests/workload). The harness simulates IDE replies and live chart readings.
