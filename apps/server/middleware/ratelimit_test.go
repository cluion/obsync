package middleware

import (
	"net"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

func TestRateLimiter_AllowWithinBurst(t *testing.T) {
	rl := NewRateLimiter(60, 5) // 60/min, burst 5
	for i := 0; i < 5; i++ {
		if !rl.Allow("1.2.3.4") {
			t.Fatalf("request %d within burst should be allowed", i+1)
		}
	}
	if rl.Allow("1.2.3.4") {
		t.Fatal("request beyond burst should be denied")
	}
}

func TestRateLimiter_KeysAreIndependent(t *testing.T) {
	rl := NewRateLimiter(60, 2)
	if !rl.Allow("a") || !rl.Allow("a") {
		t.Fatal("key a should consume its own burst")
	}
	if rl.Allow("a") {
		t.Fatal("key a should be exhausted")
	}
	if !rl.Allow("b") {
		t.Fatal("key b should have a fresh bucket")
	}
}

func TestRateLimiter_RefillsOverTime(t *testing.T) {
	now := time.Unix(0, 0)
	rl := NewRateLimiter(60, 1) // 1 token per second
	rl.SetClock(func() time.Time { return now })

	if !rl.Allow("x") {
		t.Fatal("first request should pass")
	}
	if rl.Allow("x") {
		t.Fatal("second immediate request should be denied")
	}

	now = now.Add(1 * time.Second) // refill ~1 token
	if !rl.Allow("x") {
		t.Fatal("request after refill window should be allowed")
	}
}

func TestRateLimiter_BurstIsCapped(t *testing.T) {
	now := time.Unix(0, 0)
	rl := NewRateLimiter(60, 3)
	rl.SetClock(func() time.Time { return now })

	// Idle for a long time; tokens must not exceed burst.
	now = now.Add(1 * time.Hour)
	for i := 0; i < 3; i++ {
		if !rl.Allow("x") {
			t.Fatalf("request %d should be within capped burst", i+1)
		}
	}
	if rl.Allow("x") {
		t.Fatal("tokens should be capped at burst even after long idle")
	}
}

func TestRateLimitMiddleware_LimitsOnlyConfiguredPaths(t *testing.T) {
	rl := NewRateLimiter(60, 1)
	mw := RateLimitMiddleware(rl, []string{"/api/auth/login"}, nil)
	h := mw(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))

	call := func(path string) int {
		req := httptest.NewRequest(http.MethodPost, path, nil)
		req.RemoteAddr = "9.9.9.9:1111"
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		return rec.Code
	}

	if got := call("/api/auth/login"); got != http.StatusOK {
		t.Fatalf("first login should pass, got %d", got)
	}
	if got := call("/api/auth/login"); got != http.StatusTooManyRequests {
		t.Fatalf("second login should be limited, got %d", got)
	}
	// Non-listed path must never be limited.
	for i := 0; i < 5; i++ {
		if got := call("/api/version"); got != http.StatusOK {
			t.Fatalf("unlisted path should not be limited, got %d", got)
		}
	}
}

func TestRateLimitMiddleware_SetsRetryAfter(t *testing.T) {
	rl := NewRateLimiter(60, 1)
	mw := RateLimitMiddleware(rl, []string{"/api/auth/login"}, nil)
	h := mw(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {}))

	req := httptest.NewRequest(http.MethodPost, "/api/auth/login", nil)
	req.RemoteAddr = "5.5.5.5:2222"
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req) // consume burst
	rec = httptest.NewRecorder()
	h.ServeHTTP(rec, req)

	if rec.Code != http.StatusTooManyRequests {
		t.Fatalf("expected 429, got %d", rec.Code)
	}
	if rec.Header().Get("Retry-After") == "" {
		t.Fatal("429 response should set Retry-After header")
	}
}

func TestRateLimitMiddleware_PerClientIP_BehindTrustedProxy(t *testing.T) {
	rl := NewRateLimiter(60, 1)
	trusted, _ := ParseTrustedProxies([]string{"10.0.0.1/32"})
	mw := RateLimitMiddleware(rl, []string{"/api/auth/login"}, trusted)
	h := mw(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {}))

	call := func(xff string) int {
		req := httptest.NewRequest(http.MethodPost, "/api/auth/login", nil)
		req.RemoteAddr = "10.0.0.1:80" // the trusted proxy
		req.Header.Set("X-Forwarded-For", xff)
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		return rec.Code
	}

	if got := call("1.1.1.1"); got != http.StatusOK {
		t.Fatalf("client 1 first request should pass, got %d", got)
	}
	if got := call("1.1.1.1"); got != http.StatusTooManyRequests {
		t.Fatalf("client 1 second request should be limited, got %d", got)
	}
	if got := call("2.2.2.2"); got != http.StatusOK {
		t.Fatalf("client 2 should have its own bucket, got %d", got)
	}
}

// Spoofed forwarding headers from an untrusted peer must be ignored, so an
// attacker cannot evade the limit by rotating fake X-Forwarded-For values.
func TestRateLimitMiddleware_IgnoresSpoofedHeadersFromUntrustedPeer(t *testing.T) {
	rl := NewRateLimiter(60, 1)
	mw := RateLimitMiddleware(rl, []string{"/api/auth/login"}, nil) // no trusted proxies
	h := mw(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {}))

	call := func(spoofed string) int {
		req := httptest.NewRequest(http.MethodPost, "/api/auth/login", nil)
		req.RemoteAddr = "203.0.113.7:5555" // same real attacker peer every time
		req.Header.Set("X-Forwarded-For", spoofed)
		req.Header.Set("X-Real-IP", spoofed)
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		return rec.Code
	}

	if got := call("1.1.1.1"); got != http.StatusOK {
		t.Fatalf("first attempt should pass, got %d", got)
	}
	// Rotating spoofed IPs must NOT grant fresh buckets — peer is keyed instead.
	if got := call("2.2.2.2"); got != http.StatusTooManyRequests {
		t.Fatalf("spoofed header should not reset the limit, got %d", got)
	}
}

func TestClientIP(t *testing.T) {
	trusted, _ := ParseTrustedProxies([]string{"10.0.0.0/8"})
	tests := []struct {
		name       string
		remoteAddr string
		xRealIP    string
		xff        string
		trusted    []*net.IPNet
		want       string
	}{
		{"untrusted peer ignores headers", "203.0.113.5:5678", "9.8.7.6", "5.5.5.5", nil, "203.0.113.5"},
		{"trusted peer no headers", "10.1.2.3:5678", "", "", trusted, "10.1.2.3"},
		{"trusted peer x-real-ip wins", "10.1.2.3:5678", "9.8.7.6", "5.5.5.5", trusted, "9.8.7.6"},
		{"trusted peer rightmost xff", "10.1.2.3:5678", "", "1.1.1.1, 2.2.2.2", trusted, "2.2.2.2"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			req := httptest.NewRequest(http.MethodGet, "/", nil)
			req.RemoteAddr = tt.remoteAddr
			if tt.xRealIP != "" {
				req.Header.Set("X-Real-IP", tt.xRealIP)
			}
			if tt.xff != "" {
				req.Header.Set("X-Forwarded-For", tt.xff)
			}
			if got := ClientIP(req, tt.trusted); got != tt.want {
				t.Fatalf("ClientIP = %q, want %q", got, tt.want)
			}
		})
	}
}

func TestParseTrustedProxies(t *testing.T) {
	nets, err := ParseTrustedProxies([]string{"127.0.0.1", "10.0.0.0/8", "::1", " "})
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if len(nets) != 3 {
		t.Fatalf("expected 3 networks (blank skipped), got %d", len(nets))
	}
	if _, err := ParseTrustedProxies([]string{"not-an-ip"}); err == nil {
		t.Fatal("expected error for invalid entry")
	}
}
