---
name: go-profiler
description: Use OpenIDEA’s Go Profiler tools to measure CPU, allocations, retained heap, contention or goroutines in a Go application and explain its pprof results.
---

Use the Go Profiler tools exposed by OpenIDEA. Their names may have the `norosaroyan_go_profiler__` prefix. Agent access is opt-in. Captures and saved-profile queries require retention and the storage permission. Respect disabled access and the user's choice of workload. Profiles and console output may contain private paths, labels or credentials.

## Find the measurement

- For an existing capture, use `list_profiles` and `profile_summary` with its exact profile ID. For an active process, use `list_profiled_runs` and identify it by package, configuration and session ID. Two instances can have the same name.
- When a launch is requested, use `run_with_profiler` with the project-relative main package and requested arguments. Automatic dotenv loading is off. Check for live stats before recording. Use `get_profiled_run_output` to diagnose startup problems and redact sensitive values.
- Record the initial profile IDs. To measure CPU, start with `start_cpu_recording`, confirm that recording is active, exercise the requested workload and call `stop_cpu_recording`. Leave a pre-existing recording alone unless asked to finish it. For snapshots, use `take_profile`. Choose `heapgc` for live memory after GC, `allocs` for cumulative allocations, `block` for blocking or `mutex` for lock contention.
- These operations queue work. Wait for the session's pending operation to clear, then select the new profile matching the session and capture kind. If the run disappears, stalls or reports an error, report the failure. Avoid repeating a capture while its status is uncertain. Clean up temporary runs you started using `stop_profiled_run` after the profile is available, unless the user wants them left running.

## Interpret the result

Choose a metric from the summary. Compare self and cumulative cost using `profile_top_frames`. Trace the relevant branch with `profile_call_paths` and check `profile_source_lines` against the measured source version. Distinguish retained bytes from allocation volume and contention time from CPU time. The headless reader accepts up to 4 MiB expanded. Open larger results in the tool window when supported.

Report the workload, metric and units, the dominant path and a concrete follow-up measurement. Only claim an improvement when comparable before and after runs support it.
