// Package workload provides labeled CPU and allocation samples for the profiler tests.
package workload

import (
	"context"
	"encoding/json"
	"runtime/pprof"
	"testing"
)

func BenchmarkEncode(b *testing.B) {
	record := map[string]string{"city": "Yerevan", "country": "Armenia"}
	pprof.Do(b.Context(), pprof.Labels("operation", "encode"), func(context.Context) {
		for b.Loop() {
			if _, err := json.Marshal(record); err != nil {
				b.Fatal(err)
			}
		}
	})
}
