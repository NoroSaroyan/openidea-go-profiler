// This file is added to a main package by a go run -overlay mapping.
// The runtime and IDE exchange commands and profiles in private files.
package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"runtime"
	"runtime/metrics"
	"runtime/pprof"
	"time"
)

type oiProfilerRates struct {
	Memory, Block, Mutex int
}

type oiProfilerState struct {
	Time        int64
	Version     string
	Leaks       bool
	Rates       oiProfilerRates
	PID         int
	CPU         float64
	Heap        uint64
	Goroutines  int
	Recording   bool
	RecordingMs int64
	Sequence    int
	Error       string
}

func init() {
	base := os.Getenv("OPENIDEA_GO_PROFILER_SESSION")
	if base == "" {
		return
	}
	if err := os.Unsetenv("OPENIDEA_GO_PROFILER_SESSION"); err != nil {
		return
	}
	rates := oiProfilerRates{524288, 10000, 10}
	if data, err := os.ReadFile(base + ".rates"); err == nil {
		if json.Unmarshal(data, &rates) != nil || rates.Memory < 1 || rates.Block < 1 || rates.Mutex < 1 {
			return
		}
	}
	runtime.MemProfileRate = rates.Memory
	runtime.SetBlockProfileRate(rates.Block)
	runtime.SetMutexProfileFraction(rates.Mutex)
	go oiProfilerLoop(base, rates)
}

func oiProfilerLoop(base string, rates oiProfilerRates) {
	var recording *os.File
	// If the private command or state files fail, the application can keep
	// running. Release the process-wide CPU profiler before the helper exits.
	defer func() {
		if recording != nil {
			if err := oiSnapshot(base, "finish", &recording); err != nil {
				fmt.Fprintln(os.Stderr, "Go Profiler: could not close the interrupted CPU recording.")
			}
		}
	}()
	var started time.Time
	state := oiProfilerState{PID: os.Getpid(), Rates: rates, Version: runtime.Version(), Leaks: pprof.Lookup("goroutineleak") != nil}
	heap := []metrics.Sample{{Name: "/memory/classes/heap/objects:bytes"}}
	prev, cpu := time.Now(), oiCPUSeconds()
	ticker := time.NewTicker(500 * time.Millisecond)
	defer ticker.Stop()
	for range ticker.C {
		if command, err := os.ReadFile(base + ".cmd"); err == nil {
			if err := os.Remove(base + ".cmd"); err != nil {
				return
			}
			state.Sequence++
			state.Error = ""
			if err := oiSnapshot(base, string(command), &recording); err != nil {
				state.Error = err.Error()
			}
			if recording != nil && !state.Recording {
				started = time.Now()
			}
			state.Recording = recording != nil
		}
		now, next := time.Now(), oiCPUSeconds()
		if next >= cpu && now.After(prev) {
			state.CPU = 100 * (next - cpu) / now.Sub(prev).Seconds()
		}
		prev, cpu = now, next
		metrics.Read(heap)
		state.Time = now.UnixMilli()
		state.RecordingMs = 0
		if state.Recording {
			state.RecordingMs = now.Sub(started).Milliseconds()
		}
		state.Heap = heap[0].Value.Uint64()
		state.Goroutines = runtime.NumGoroutine()
		data, err := json.Marshal(state)
		if err != nil || os.WriteFile(base+".tmp", data, 0600) != nil || os.Rename(base+".tmp", base+".state") != nil {
			return
		}
	}
}

func oiSnapshot(base, action string, cpu **os.File) error {
	if action == "goroutinedump" {
		// runtime.Stack with all=true includes wait states and creator sites.
		// Leave room for one extra byte so a truncated dump is never published.
		buf := make([]byte, (2<<20)+1)
		n := runtime.Stack(buf, true)
		if n == len(buf) {
			return errors.New("goroutine dump exceeds 2 MiB; use a binary goroutine profile")
		}
		return os.WriteFile(base+".snapshot", buf[:n], 0600)
	}
	if action == "record" {
		if *cpu != nil {
			return errors.New("CPU recording is already active")
		}
		f, err := os.OpenFile(base+".cpu", os.O_CREATE|os.O_TRUNC|os.O_WRONLY, 0600)
		if err != nil {
			return err
		}
		if err = pprof.StartCPUProfile(f); err != nil {
			return errors.Join(err, f.Close())
		}
		*cpu = f
		return nil
	}
	if action == "finish" {
		if *cpu == nil {
			return errors.New("no active CPU recording")
		}
		pprof.StopCPUProfile()
		f := *cpu
		*cpu = nil
		return f.Close()
	}
	name := action
	if action == "heapgc" {
		runtime.GC()
		name = "heap"
	}
	p := pprof.Lookup(name)
	if p == nil {
		return errors.New("this Go runtime does not provide the requested profile")
	}
	f, err := os.OpenFile(base+".snapshot", os.O_CREATE|os.O_TRUNC|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	return errors.Join(p.WriteTo(f, 0), f.Close())
}
