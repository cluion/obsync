package store

import (
	"log/slog"
	"sync"
	"syscall"
	"time"
)

type DiskStatus struct {
	TotalBytes   uint64 `json:"total_bytes"`
	UsedBytes    uint64 `json:"used_bytes"`
	FreeBytes    uint64 `json:"free_bytes"`
	MinFreeBytes uint64 `json:"min_free_bytes"`
	Status       string `json:"status"` // "ok", "low", "critical"
}

type DiskMonitor struct {
	path    string
	minFree uint64
	mu      sync.RWMutex
	current DiskStatus
	stopCh  chan struct{}
}

func NewDiskMonitor(path string, minFreeMB int) *DiskMonitor {
	minFree := uint64(minFreeMB) * 1024 * 1024
	if minFree == 0 {
		minFree = 1024 * 1024 * 1024 // default 1GB
	}
	return &DiskMonitor{
		path:    path,
		minFree: minFree,
		stopCh:  make(chan struct{}),
	}
}

func (d *DiskMonitor) Start() {
	d.check()
	go func() {
		ticker := time.NewTicker(5 * time.Minute)
		defer ticker.Stop()
		for {
			select {
			case <-ticker.C:
				d.check()
			case <-d.stopCh:
				return
			}
		}
	}()
}

func (d *DiskMonitor) Stop() {
	close(d.stopCh)
}

func (d *DiskMonitor) check() {
	var stat syscall.Statfs_t
	if err := syscall.Statfs(d.path, &stat); err != nil {
		slog.Error("disk check failed", "path", d.path, "error", err)
		return
	}

	total := stat.Blocks * uint64(stat.Bsize)
	free := stat.Bavail * uint64(stat.Bsize)
	used := total - free

	status := "ok"
	if free < d.minFree/2 {
		status = "critical"
	} else if free < d.minFree {
		status = "low"
	}

	d.mu.Lock()
	d.current = DiskStatus{
		TotalBytes:   total,
		UsedBytes:    used,
		FreeBytes:    free,
		MinFreeBytes: d.minFree,
		Status:       status,
	}
	d.mu.Unlock()

	if status != "ok" {
		slog.Warn("disk space low", "free_mb", free/(1024*1024), "status", status)
	}
}

func (d *DiskMonitor) Status() DiskStatus {
	d.mu.RLock()
	defer d.mu.RUnlock()
	return d.current
}

func (d *DiskMonitor) IsLow() bool {
	return d.Status().Status != "ok"
}
