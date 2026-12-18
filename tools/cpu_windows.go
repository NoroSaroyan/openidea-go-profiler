package main

import "syscall"

func oiCPUSeconds() float64 {
	handle, err := syscall.GetCurrentProcess()
	if err != nil {
		return 0
	}
	var start, end, kernel, user syscall.Filetime
	if err := syscall.GetProcessTimes(handle, &start, &end, &kernel, &user); err != nil {
		return 0
	}
	ticks := func(t syscall.Filetime) uint64 {
		return uint64(t.HighDateTime)<<32 | uint64(t.LowDateTime)
	}
	return float64(ticks(kernel)+ticks(user)) / 1e7
}
