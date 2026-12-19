package workload

type localRecord struct {
	Flag    byte
	Counter int64
	Status  byte
}

func NewRecord() *localRecord {
	return &localRecord{Flag: 1}
}
