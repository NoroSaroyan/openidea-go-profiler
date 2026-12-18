package main

import (
	"crypto/sha256"
	"fmt"
	"time"
)

func main() {
	fmt.Println("Sample running")
	var sum [32]byte
	for {
		for range 100000 {
			sum = sha256.Sum256(sum[:])
		}
		time.Sleep(10 * time.Millisecond)
	}
}
