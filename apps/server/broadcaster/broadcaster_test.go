package broadcaster

import (
	"database/sql"
	"testing"
	"time"

	"github.com/obsync/server/store"
	_ "github.com/mattn/go-sqlite3"
)

func setupTestEventStore(t *testing.T) *store.EventLogStore {
	t.Helper()
	db, err := sql.Open("sqlite3", ":memory:?_journal_mode=WAL&_foreign_keys=ON")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })

	es, err := store.NewEventLogStore(db)
	if err != nil {
		t.Fatal(err)
	}
	return es
}

func TestSubscribeAndUnsubscribe(t *testing.T) {
	es := setupTestEventStore(t)
	bc := NewVaultBroadcaster("vault1", es)

	if bc.SubscriberCount() != 0 {
		t.Errorf("expected 0 subscribers, got %d", bc.SubscriberCount())
	}

	sub := bc.Subscribe("dev1", "user1", nil)
	if bc.SubscriberCount() != 1 {
		t.Errorf("expected 1 subscriber, got %d", bc.SubscriberCount())
	}

	bc.Unsubscribe("dev1")
	if bc.SubscriberCount() != 0 {
		t.Errorf("expected 0 subscribers after unsubscribe, got %d", bc.SubscriberCount())
	}

	_ = sub
}

func TestPublishSendsToOtherDevices(t *testing.T) {
	es := setupTestEventStore(t)
	bc := NewVaultBroadcaster("vault1", es)

	sub1 := bc.Subscribe("dev1", "user1", nil)
	sub2 := bc.Subscribe("dev2", "user1", nil)

	bc.Publish("upload", "notes/test.md", "v1_abc123", "", "dev1")

	select {
	case msg := <-sub1.Ch:
		t.Errorf("dev1 should not receive own events, got %+v", msg)
	default:
	}

	select {
	case msg := <-sub2.Ch:
		if msg.EventType != "upload" {
			t.Errorf("expected event_type 'upload', got %s", msg.EventType)
		}
		if msg.Path != "notes/test.md" {
			t.Errorf("expected path 'notes/test.md', got %s", msg.Path)
		}
		if msg.Seq == 0 {
			t.Error("expected non-zero seq")
		}
	case <-time.After(time.Second):
		t.Error("timed out waiting for event on dev2")
	}

	_ = sub1
}

func TestPublishSingleDeviceNoEvent(t *testing.T) {
	es := setupTestEventStore(t)
	bc := NewVaultBroadcaster("vault1", es)

	sub := bc.Subscribe("dev1", "user1", nil)
	bc.Publish("upload", "test.md", "v1_abc", "", "dev1")

	select {
	case <-sub.Ch:
		t.Error("single device should not receive own events")
	case <-time.After(100 * time.Millisecond):
	}
}

func TestManagerGetOrCreate(t *testing.T) {
	es := setupTestEventStore(t)
	mgr := NewManager(es)

	bc1 := mgr.GetOrCreate("vault1")
	bc2 := mgr.GetOrCreate("vault1")
	if bc1 != bc2 {
		t.Error("expected same broadcaster instance for same vault")
	}

	bc3 := mgr.GetOrCreate("vault2")
	if bc1 == bc3 {
		t.Error("expected different broadcaster for different vault")
	}
}

func TestManagerCanConnect(t *testing.T) {
	es := setupTestEventStore(t)
	mgr := NewManager(es)

	for i := 0; i < 10; i++ {
		bc := mgr.GetOrCreate("vault1")
		bc.Subscribe("dev"+string(rune('0'+i)), "user1", nil)
	}

	if mgr.CanConnect("vault1") {
		t.Error("should not allow more than 10 connections")
	}
	if !mgr.CanConnect("vault2") {
		t.Error("vault2 should allow connections")
	}
}

func TestReplayToChannel(t *testing.T) {
	es := setupTestEventStore(t)
	bc := NewVaultBroadcaster("vault1", es)

	bc.Publish("upload", "file1.md", "v1_abc", "", "dev1")
	bc.Publish("upload", "file2.md", "v2_def", "", "dev1")
	bc.Publish("delete", "file3.md", "", "", "dev2")

	ch := make(chan EventMessage, 10)
	bc.ReplayToChannel("dev1", 0, ch)
	close(ch)

	var events []EventMessage
	for msg := range ch {
		events = append(events, msg)
	}

	if len(events) != 3 {
		t.Errorf("expected 3 replayed events, got %d", len(events))
	}
}

func TestReplayToChannelWithOffset(t *testing.T) {
	es := setupTestEventStore(t)
	bc := NewVaultBroadcaster("vault1", es)

	bc.Publish("upload", "file1.md", "v1_abc", "", "dev1")
	bc.Publish("upload", "file2.md", "v2_def", "", "dev1")

	ch := make(chan EventMessage, 10)
	bc.ReplayToChannel("dev1", 1, ch)
	close(ch)

	var events []EventMessage
	for msg := range ch {
		events = append(events, msg)
	}

	if len(events) != 1 {
		t.Errorf("expected 1 replayed event after seq=1, got %d", len(events))
	}
}
