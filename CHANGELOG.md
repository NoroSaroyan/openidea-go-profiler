## 1.0.0

You can upgrade directly from 0.9.1. Go Leak Detective uses the existing optional permissions.

- **Go Leak Detective** compares goroutine counts before, during and after work. Filter growing or cleared stacks, inspect all waits from one creation site and distinguish explicit Go runtime leak markers from ordinary growth.
- Search for a goroutine by ID, follow its parent in the same dump, and return to the child stack. Filter long waits and stacks still above baseline after drain. See separate guidance for nil channels, empty selects, locks and condition variables.
- Capture wait states from a live application or local pprof service. Text dumps stay out of saved profile history. **Find Action → Go Leak Detective** opens pasted or dropped `debug=1` counts, `debug=2` stacks and plain or JSON Go test timeouts.
- When two windows share a project, live snapshots go to the window that requested them. Each window picks up missed console output and stops showing runs that ended in the other window. A delayed capture can no longer replace a newer request or refill a cleared form.
- Binary imports and service responses are checked before saving, including all parts of a gzip stream. Concurrent imports keep files with the same name separate. Clearing saved copies cancels unfinished imports for that project.
- Compare up to three binary goroutine profiles, including labels that disappear after shutdown. Sort and search the results with the keyboard.
- Stack links check saved Go declarations, including generic receivers in nested modules. Profiler gutter actions now check test and benchmark signatures and ignore declarations inside comments or strings.
- If a batch of struct edits stops partway through, the report shows how many changes succeeded and requires a fresh analysis before retrying.
- Struct padding warnings clear when you edit the file or confirm a fix. In the default bottom dock, both live charts and the Leak Detective input controls fit without scrolling.
- Failed launches clear their session data. If the helper can’t publish updates, it releases the CPU profiler. The IDE and MCP tools stop reporting an active recording when updates stall.
- With the existing `events` permission, closing a project stops its profiled apps, clears unread captures and expires pending imports and struct edits. Runs in other projects stay active.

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
