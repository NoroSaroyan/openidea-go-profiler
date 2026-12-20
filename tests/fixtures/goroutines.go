// Capture the same workers before load, during growth and after shutdown.
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"log"
	"os"
	"runtime"
	"runtime/pprof"
	"sync"
)

func worker(ready chan<- struct{}, stop <-chan struct{}, wg *sync.WaitGroup) {
	defer wg.Done()
	pprof.SetGoroutineLabels(pprof.WithLabels(context.Background(), pprof.Labels("pool", "books")))
	ready <- struct{}{}
	<-stop
}

func main() {
	runtime.GOMAXPROCS(1)
	var wg sync.WaitGroup
	ready, stop := make(chan struct{}), make(chan struct{})
	var captures []map[string]any
	for _, added := range []int{1, 2, 0} {
		if added == 0 {
			close(stop)
			wg.Wait()
		}
		for range added {
			wg.Add(1)
			go worker(ready, stop, &wg)
			<-ready
		}
		runtime.Gosched()
		var binary, dump, counts bytes.Buffer
		profile := pprof.Lookup("goroutine")
		if err := profile.WriteTo(&binary, 0); err != nil {
			log.Fatal(err)
		}
		if err := profile.WriteTo(&counts, 1); err != nil {
			log.Fatal(err)
		}
		if err := profile.WriteTo(&dump, 2); err != nil {
			log.Fatal(err)
		}
		captures = append(captures, map[string]any{"binary": binary.Bytes(), "dump": dump.String(), "counts": counts.String()})
	}
	if err := json.NewEncoder(os.Stdout).Encode(captures); err != nil {
		log.Fatal(err)
	}
}
