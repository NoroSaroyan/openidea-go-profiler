//go:build integration

package main

import (
	"io"
	"os"
	"path/filepath"
	"runtime/pprof"
	"testing"
)

func TestInterruptedRecording(t *testing.T) {
	base := filepath.Join(t.TempDir(), "run")
	if err := os.WriteFile(base+".cmd", []byte("record"), 0600); err != nil {
		t.Fatal(err)
	}
	// Fail the first heartbeat after recording starts, leaving the app alive.
	if err := os.Mkdir(base+".tmp", 0700); err != nil {
		t.Fatal(err)
	}
	oiProfilerLoop(base, oiProfilerRates{})
	if _, err := os.Stat(base + ".cpu"); err != nil {
		t.Fatal(err)
	}
	if err := pprof.StartCPUProfile(io.Discard); err != nil {
		t.Fatalf("helper left CPU recording active: %v", err)
	}
	pprof.StopCPUProfile()
}
