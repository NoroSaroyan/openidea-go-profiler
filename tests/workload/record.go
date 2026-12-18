package workload

type Record struct {
	Flag    byte
	Counter int64
	Status  byte
}

func NewRecord() *Record {
	return &Record{Flag: 1}
}
