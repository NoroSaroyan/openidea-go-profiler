//go:build go1.27 || goexperiment.goroutineleakprofile

// This isolated process exits immediately after capturing one unreachable wait.
package main

import (
	"bytes"
	"encoding/json"
	"log"
	"os"
	"runtime"
	"runtime/pprof"
)

func stranded(ready chan struct{}) {
	wait := make(chan struct{})
	close(ready)
	<-wait
}

func main() {
	runtime.GOMAXPROCS(1)
	var captures []map[string]any
	for _, start := range []bool{false, true} {
		if start {
			ready := make(chan struct{})
			go stranded(ready)
			<-ready
			runtime.Gosched()
		}
		profile := pprof.Lookup("goroutineleak")
		var binary, counts, dump bytes.Buffer
		for i, out := range []*bytes.Buffer{&binary, &counts, &dump} {
			if err := profile.WriteTo(out, i); err != nil {
				log.Fatal(err)
			}
		}
		captures = append(captures, map[string]any{"binary": binary.Bytes(), "dump": dump.String(), "counts": counts.String()})
	}
	if err := json.NewEncoder(os.Stdout).Encode(captures); err != nil {
		log.Fatal(err)
	}
}
