Profile Go applications, tests and benchmarks in OpenIDEA. Open a pprof file, follow expensive calls to their source, or compare a new run with a baseline.

### Record a CPU profile

1. Open **Tools → Go Optimization** and choose a saved Go configuration or main package.
2. Select **Run with Profiler**, then **Start CPU Recording**. Exercise the part of the application you want to measure.
3. Choose **Stop CPU** to open the result. Select a wide frame in **Flame graph** to zoom, or use **Top** to find expensive functions. The red square stops the application and discards an unfinished recording.

For a saved profile, choose **Import** or drop a binary pprof file onto the tool window. Drop two profiles together to compare them, baseline first.

### Go Leak Detective

Choose **More snapshots → Goroutine dump (wait states)**, then **Capture again** during work and **Capture after drain** when requests finish. Filter stacks **Still above baseline**. Search `#42` for goroutine 42 in the last dump, follow its parent or open the line that started it. Growth alone doesn’t prove a leak. Go’s runtime leak markers appear separately.

Use **Find Action → Go Leak Detective** to paste or drop dumps, including Go test timeouts and `debug=1` counts. You can also compare up to three matching binary goroutine profiles. All-stack captures pause the program and can contain arguments. Text dumps stay out of saved profile history.

### Investigate allocations

Use **Heap with GC** for retained memory and **Allocs** for allocation volume. **Escape analysis** shows compiler decisions and flow paths. **Struct optimization** previews padding and possible field orders. Review the diff and run your tests after applying an edit.

Go 1.24 or newer is required on the project machine for local captures and analysis. Only grant Go execution for trusted code. You can open a saved file without granting access to the project. Storage, agent access and on-save inspections are optional.

[Illustrated guide and troubleshooting](https://github.com/NoroSaroyan/openidea-go-profiler/blob/v1.0.0/docs/usage.md) · [Report a problem](https://github.com/NoroSaroyan/openidea-go-profiler/issues)
