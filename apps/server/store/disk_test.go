package store

import (
	"testing"
	"time"
)

func TestNewDiskMonitor(t *testing.T) {
	dir := t.TempDir()
	dm := NewDiskMonitor(dir, 1024) // 1GB min
	if dm == nil {
		t.Fatal("expected non-nil monitor")
	}
}

func TestNewDiskMonitor_DefaultMinFree(t *testing.T) {
	dir := t.TempDir()
	dm := NewDiskMonitor(dir, 0) // zero should default to 1GB
	if dm == nil {
		t.Fatal("expected non-nil monitor")
	}
	if dm.minFree != 1024*1024*1024 {
		t.Errorf("expected default 1GB min, got %d", dm.minFree)
	}
}

func TestDiskMonitor_Status(t *testing.T) {
	dir := t.TempDir()
	dm := NewDiskMonitor(dir, 1024)
	dm.check()

	status := dm.Status()
	if status.TotalBytes == 0 {
		t.Error("expected non-zero total bytes")
	}
	if status.FreeBytes == 0 {
		t.Error("expected non-zero free bytes")
	}
	t.Logf("Disk status: total=%d free=%d status=%s", status.TotalBytes, status.FreeBytes, status.Status)
}

func TestDiskMonitor_StatusOK(t *testing.T) {
	dir := t.TempDir()
	// Use a very small threshold so status is always "ok".
	dm := NewDiskMonitor(dir, 1)
	dm.check()

	status := dm.Status()
	if status.Status != "ok" {
		t.Errorf("expected status ok with tiny threshold, got %s", status.Status)
	}
}

func TestDiskMonitor_IsLow(t *testing.T) {
	dir := t.TempDir()
	// 1MB threshold -- should always be ok on test systems.
	dm := NewDiskMonitor(dir, 1)
	dm.check()

	if dm.IsLow() {
		t.Error("expected IsLow=false with tiny threshold")
	}
}

func TestDiskMonitor_StartStop(t *testing.T) {
	dir := t.TempDir()
	dm := NewDiskMonitor(dir, 1024)
	dm.Start()
	time.Sleep(100 * time.Millisecond)
	dm.Stop()
	// Should not panic.
}

func TestDiskMonitor_MultipleChecks(t *testing.T) {
	dir := t.TempDir()
	dm := NewDiskMonitor(dir, 1)

	dm.check()
	status1 := dm.Status()
	dm.check()
	status2 := dm.Status()

	if status1.TotalBytes != status2.TotalBytes {
		t.Error("expected consistent total bytes across checks")
	}
}
