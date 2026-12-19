package workload

var Global *int

func Keep(p *int)                      { Global = p }
func Make()                            { x := 1; Keep(&x) }
func Clone(r localRecord) *localRecord { return &r }
