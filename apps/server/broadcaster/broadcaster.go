package broadcaster

import (
	"log/slog"
	"sync"
	"time"

	"github.com/obsync/server/store"
	"nhooyr.io/websocket"
)

type EventMessage struct {
	Seq       int64  `json:"seq"`
	EventType string `json:"event_type"`
	Path      string `json:"path"`
	Rev       string `json:"rev,omitempty"`
	OldPath   string `json:"old_path,omitempty"`
	DeviceID  string `json:"device_id"`
	CreatedAt int64  `json:"created_at"`
}

type Subscriber struct {
	DeviceID string
	UserID   string
	Ch       chan EventMessage
	Conn     *websocket.Conn
}

type VaultBroadcaster struct {
	vaultID     string
	mu          sync.RWMutex
	subscribers map[string]*Subscriber
	eventStore  *store.EventLogStore
	maxBuffer   int
}

func NewVaultBroadcaster(vaultID string, eventStore *store.EventLogStore) *VaultBroadcaster {
	return &VaultBroadcaster{
		vaultID:     vaultID,
		subscribers: make(map[string]*Subscriber),
		eventStore:  eventStore,
		maxBuffer:   100,
	}
}

func (b *VaultBroadcaster) Subscribe(deviceID, userID string, conn *websocket.Conn) *Subscriber {
	sub := &Subscriber{
		DeviceID: deviceID,
		UserID:   userID,
		Ch:       make(chan EventMessage, b.maxBuffer),
		Conn:     conn,
	}

	b.mu.Lock()
	b.subscribers[deviceID] = sub
	b.mu.Unlock()

	slog.Info("subscriber added", "vault", b.vaultID, "device", deviceID)
	return sub
}

func (b *VaultBroadcaster) Unsubscribe(deviceID string) {
	b.mu.Lock()
	sub, ok := b.subscribers[deviceID]
	if ok {
		delete(b.subscribers, deviceID)
	}
	b.mu.Unlock()

	if ok && sub != nil {
		close(sub.Ch)
		slog.Info("subscriber removed", "vault", b.vaultID, "device", deviceID)
	}
}

func (b *VaultBroadcaster) Publish(eventType, path, rev, oldPath, deviceID string) {
	now := time.Now().Unix()

	seq, err := b.eventStore.Insert(nil, b.vaultID, eventType, path, rev, oldPath, deviceID, now)
	if err != nil {
		slog.Error("failed to insert event log", "error", err)
		return
	}

	msg := EventMessage{
		Seq:       seq,
		EventType: eventType,
		Path:      path,
		Rev:       rev,
		OldPath:   oldPath,
		DeviceID:  deviceID,
		CreatedAt: now,
	}

	b.mu.RLock()
	subscribers := make([]*Subscriber, 0, len(b.subscribers))
	for _, sub := range b.subscribers {
		if sub.DeviceID != deviceID {
			subscribers = append(subscribers, sub)
		}
	}
	b.mu.RUnlock()

	for _, sub := range subscribers {
		select {
		case sub.Ch <- msg:
		default:
			slog.Warn("slow client, disconnecting", "vault", b.vaultID, "device", sub.DeviceID)
			go func(s *Subscriber) {
				s.Conn.Close(websocket.StatusPolicyViolation, "slow client")
			}(sub)
		}
	}
}

func (b *VaultBroadcaster) ReplayToChannel(deviceID string, afterSeq int64, ch chan<- EventMessage) {
	events, err := b.eventStore.ListSince(b.vaultID, afterSeq, 1000)
	if err != nil {
		slog.Error("failed to replay events", "error", err)
		return
	}

	for _, event := range events {
		msg := EventMessage{
			Seq:       event.Seq,
			EventType: event.EventType,
			Path:      event.Path,
			Rev:       event.Rev,
			OldPath:   event.OldPath,
			DeviceID:  event.DeviceID,
			CreatedAt: event.CreatedAt,
		}
		ch <- msg
	}
}

func (b *VaultBroadcaster) SubscriberCount() int {
	b.mu.RLock()
	defer b.mu.RUnlock()
	return len(b.subscribers)
}

type Manager struct {
	mu           sync.Mutex
	broadcasters map[string]*VaultBroadcaster
	eventStore   *store.EventLogStore
	maxPerVault  int
}

func NewManager(eventStore *store.EventLogStore) *Manager {
	return &Manager{
		broadcasters: make(map[string]*VaultBroadcaster),
		eventStore:   eventStore,
		maxPerVault:  10,
	}
}

func (m *Manager) GetOrCreate(vaultID string) *VaultBroadcaster {
	m.mu.Lock()
	defer m.mu.Unlock()

	if b, ok := m.broadcasters[vaultID]; ok {
		return b
	}

	b := NewVaultBroadcaster(vaultID, m.eventStore)
	m.broadcasters[vaultID] = b
	return b
}

func (m *Manager) ConnectionCount(vaultID string) int {
	m.mu.Lock()
	b, ok := m.broadcasters[vaultID]
	m.mu.Unlock()

	if !ok {
		return 0
	}
	return b.SubscriberCount()
}

func (m *Manager) CanConnect(vaultID string) bool {
	return m.ConnectionCount(vaultID) < m.maxPerVault
}
