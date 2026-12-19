## 0.9.0-dev.3

On Windows, links in escape-analysis flow steps now open the matching Go file and line when the compiler emits a drive letter in the file URI. Both Windows URI spellings resolve within the project. Network hosts and paths outside the project stay excluded.

[Illustrated usage guide](https://github.com/NoroSaroyan/openidea-go-profiler/blob/v0.9.0-dev.3/docs/usage.md) · [Source for this version](https://github.com/NoroSaroyan/openidea-go-profiler/tree/v0.9.0-dev.3)

## 0.9.0-dev.2

This preview expands the Go Optimization tool window for OpenIDEA 0.1.61.

- Launch a saved Go configuration or main package and switch between concurrent runs. The Run console shortcut selects the matching configuration for review.
- Inspect CPU and heap on a shared timeline. Take heap, allocation and goroutine snapshots while recording CPU. Capture controls stay in place as recording starts and stops.
- Collect multiple profiles from one test or benchmark run. Compare snapshots, filter by label and jump to sampled source lines.
- Review filtered escape decisions at function declarations. Inspect struct padding, preview field reorders and confirm eligible fixes. The plugin checks for source changes again before applying edits.
- Optionally retain recent profiles across restarts or enable the Go profiler skill and 12 MCP tools.

### Upgrading from 0.1.0

Review the new optional grants for editor access, Git scope, save events, profile storage and source edits. Leave **project.write** disabled for read-only layout reports. Launching and analyzing Go code runs local tools with your account's privileges.

[Usage guide and screenshots](https://github.com/NoroSaroyan/openidea-go-profiler/blob/v0.9.0-dev.2/docs/usage.md) · [Source for this version](https://github.com/NoroSaroyan/openidea-go-profiler/tree/v0.9.0-dev.2)

## 0.1.0

Initial signed release with live application profiling, pprof import, snapshot comparison and Go analysis.
