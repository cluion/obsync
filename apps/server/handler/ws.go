package handler

import (
	"context"
	"log/slog"
	"net/http"
	"strconv"
	"time"

	"github.com/golang-jwt/jwt/v5"
	"github.com/obsync/server/broadcaster"
	"github.com/obsync/server/middleware"
	"github.com/obsync/server/store"
	"nhooyr.io/websocket"
	"nhooyr.io/websocket/wsjson"
)

type WSHandler struct {
	manager   *broadcaster.Manager
	jwtSecret string
	authStore *store.AuthStore
}

func NewWSHandler(manager *broadcaster.Manager, jwtSecret string, authStore *store.AuthStore) *WSHandler {
	return &WSHandler{
		manager:   manager,
		jwtSecret: jwtSecret,
		authStore: authStore,
	}
}

func (h *WSHandler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	vaultID := r.PathValue("vault_id")
	if vaultID == "" {
		http.Error(w, "vault_id required", http.StatusBadRequest)
		return
	}

	tokenStr := r.URL.Query().Get("token")
	if tokenStr == "" {
		http.Error(w, "token required", http.StatusUnauthorized)
		return
	}

	claims := &middleware.Claims{}
	token, err := jwt.ParseWithClaims(tokenStr, claims, func(t *jwt.Token) (interface{}, error) {
		return []byte(h.jwtSecret), nil
	})
	if err != nil || !token.Valid {
		http.Error(w, "invalid token", http.StatusUnauthorized)
		return
	}

	userID := claims.Subject
	deviceID := claims.DeviceID
	if userID == "" || deviceID == "" {
		http.Error(w, "invalid token claims", http.StatusUnauthorized)
		return
	}

	if !h.manager.CanConnect(vaultID) {
		http.Error(w, "Maximum connections per vault reached", http.StatusTooManyRequests)
		return
	}

	conn, err := websocket.Accept(w, r, &websocket.AcceptOptions{
		OriginPatterns: []string{"*"},
	})
	if err != nil {
		slog.Error("websocket accept failed", "error", err)
		return
	}

	bc := h.manager.GetOrCreate(vaultID)
	sub := bc.Subscribe(deviceID, userID, conn)
	defer bc.Unsubscribe(deviceID)

	lastSeenSeqStr := r.URL.Query().Get("last_seen_seq")
	if lastSeenSeqStr != "" {
		lastSeenSeq, _ := strconv.ParseInt(lastSeenSeqStr, 10, 64)
		if lastSeenSeq > 0 {
			replayCh := make(chan broadcaster.EventMessage, 200)
			go func() {
				bc.ReplayToChannel(deviceID, lastSeenSeq, replayCh)
				close(replayCh)
			}()
			for msg := range replayCh {
				if err := wsjson.Write(r.Context(), conn, msg); err != nil {
					slog.Debug("replay write failed", "error", err)
					conn.Close(websocket.StatusInternalError, "replay failed")
					return
				}
			}
		}
	}

	ctx, cancel := context.WithCancel(r.Context())
	defer cancel()

	go h.readPump(ctx, conn, cancel)
	h.writePump(ctx, conn, sub)
}

func (h *WSHandler) readPump(ctx context.Context, conn *websocket.Conn, cancel context.CancelFunc) {
	defer cancel()
	conn.SetReadLimit(1 << 20)

	for {
		_, _, err := conn.Read(ctx)
		if err != nil {
			return
		}
	}
}

func (h *WSHandler) writePump(ctx context.Context, conn *websocket.Conn, sub *broadcaster.Subscriber) {
	ticker := time.NewTicker(30 * time.Second)
	defer ticker.Stop()

	for {
		select {
		case <-ctx.Done():
			conn.Close(websocket.StatusNormalClosure, "shutting down")
			return

		case msg, ok := <-sub.Ch:
			if !ok {
				conn.Close(websocket.StatusNormalClosure, "unsubscribed")
				return
			}
			if err := wsjson.Write(ctx, conn, msg); err != nil {
				slog.Debug("write failed", "error", err)
				return
			}

		case <-ticker.C:
			pingCtx, pingCancel := context.WithTimeout(ctx, 15*time.Second)
			err := conn.Ping(pingCtx)
			pingCancel()
			if err != nil {
				slog.Debug("ping failed", "error", err)
				return
			}
		}
	}
}
