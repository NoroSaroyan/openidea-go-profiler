## 0.9.1

This release expands the Go Optimization tool window for OpenIDEA 0.1.61.

- Launch a saved Go configuration or main package and switch between concurrent runs. The Run console shortcut selects the matching configuration for review.
- Inspect CPU and heap on a shared timeline. Take heap, allocation and goroutine snapshots while recording CPU. Capture controls stay in place as recording starts and stops.
- Collect multiple profiles from one test or benchmark run. Benchmark captures now open even when Go sends the result in two messages. Compare snapshots, filter by label and jump to sampled source lines.
- Review filtered escape decisions at function declarations. Inspect struct padding, preview field reorders and confirm eligible fixes. The plugin checks for source changes again before applying edits.
- On Windows, jump from escape-analysis flow steps to the matching file and line with either drive-letter URI format. Links stay within the project.
- Optionally retain recent profiles across restarts or enable the Go profiler skill and 12 MCP tools.

### Upgrading from 0.1.0

Review the new optional grants for editor access, Git scope, save events, profile storage and source edits. Leave **project.write** disabled for read-only layout reports. Launching and analyzing Go code runs local tools with your account's privileges.

[Usage guide and screenshots](https://github.com/NoroSaroyan/openidea-go-profiler/blob/v0.9.1/docs/usage.md) · [Source for this version](https://github.com/NoroSaroyan/openidea-go-profiler/tree/v0.9.1)

## 0.1.0

Initial signed release with live application profiling, pprof import, snapshot comparison and Go analysis.
