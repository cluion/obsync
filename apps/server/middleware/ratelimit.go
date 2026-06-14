package middleware

import (
	"encoding/json"
	"fmt"
	"math"
	"net"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"
)

// RateLimiter is an in-memory token-bucket limiter keyed by an arbitrary
// string (typically the client IP). It is safe for concurrent use.
//
// Each key gets its own bucket that refills at `rate` tokens per second up to a
// maximum of `burst` tokens. A request is allowed when at least one token is
// available; otherwise it is denied. Idle buckets are reclaimed periodically to
// bound memory use.
type RateLimiter struct {
	mu      sync.Mutex
	buckets map[string]*tokenBucket

	rate  float64 // tokens per second
	burst float64 // maximum tokens

	now func() time.Time
}

type tokenBucket struct {
	tokens   float64
	lastSeen time.Time
}

// staleAfter controls when an idle bucket becomes eligible for cleanup.
const staleAfter = 10 * time.Minute

// NewRateLimiter creates a limiter allowing `ratePerMinute` requests per key
// over time, with a burst capacity of `burst` requests.
func NewRateLimiter(ratePerMinute float64, burst int) *RateLimiter {
	if burst < 1 {
		burst = 1
	}
	return &RateLimiter{
		buckets: make(map[string]*tokenBucket),
		rate:    ratePerMinute / 60.0,
		burst:   float64(burst),
		now:     time.Now,
	}
}

// SetClock overrides the time source. Intended for tests.
func (rl *RateLimiter) SetClock(fn func() time.Time) {
	rl.mu.Lock()
	defer rl.mu.Unlock()
	rl.now = fn
}

// Allow reports whether a request for the given key may proceed, consuming one
// token when it does.
func (rl *RateLimiter) Allow(key string) bool {
	rl.mu.Lock()
	defer rl.mu.Unlock()

	now := rl.now()
	b, ok := rl.buckets[key]
	if !ok {
		// New bucket starts full, then immediately spends one token.
		rl.buckets[key] = &tokenBucket{tokens: rl.burst - 1, lastSeen: now}
		return true
	}

	// Refill based on elapsed time, capped at burst.
	elapsed := now.Sub(b.lastSeen).Seconds()
	if elapsed > 0 {
		b.tokens = math.Min(rl.burst, b.tokens+elapsed*rl.rate)
	}
	b.lastSeen = now

	if b.tokens >= 1 {
		b.tokens -= 1
		return true
	}
	return false
}

// cleanup removes buckets idle for longer than staleAfter.
func (rl *RateLimiter) cleanup() {
	rl.mu.Lock()
	defer rl.mu.Unlock()
	cutoff := rl.now().Add(-staleAfter)
	for key, b := range rl.buckets {
		if b.lastSeen.Before(cutoff) {
			delete(rl.buckets, key)
		}
	}
}

// retryAfterSeconds returns how long (rounded up) until one token is available.
func (rl *RateLimiter) retryAfterSeconds() int {
	if rl.rate <= 0 {
		return 60
	}
	return int(math.Ceil(1.0 / rl.rate))
}

// RateLimitMiddleware limits requests whose exact path is in `paths`, keyed by
// client IP. Requests to any other path pass through untouched.
//
// trustedProxies is the set of networks whose forwarding headers may be
// trusted; pass nil to ignore all forwarding headers (see ClientIP).
func RateLimitMiddleware(rl *RateLimiter, paths []string, trustedProxies []*net.IPNet) func(http.Handler) http.Handler {
	limited := make(map[string]bool, len(paths))
	for _, p := range paths {
		limited[p] = true
	}

	retryAfter := strconv.Itoa(rl.retryAfterSeconds())

	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if !limited[r.URL.Path] {
				next.ServeHTTP(w, r)
				return
			}

			if !rl.Allow(ClientIP(r, trustedProxies)) {
				w.Header().Set("Content-Type", "application/json")
				w.Header().Set("Retry-After", retryAfter)
				w.WriteHeader(http.StatusTooManyRequests)
				json.NewEncoder(w).Encode(map[string]string{
					"error": "too many requests, please slow down",
				})
				return
			}

			next.ServeHTTP(w, r)
		})
	}
}

// ParseTrustedProxies converts CIDR strings (e.g. "127.0.0.1/32", "10.0.0.0/8")
// or bare IPs into networks. A bare IP is treated as a single-host network.
func ParseTrustedProxies(entries []string) ([]*net.IPNet, error) {
	var nets []*net.IPNet
	for _, e := range entries {
		e = strings.TrimSpace(e)
		if e == "" {
			continue
		}
		if _, ipNet, err := net.ParseCIDR(e); err == nil {
			nets = append(nets, ipNet)
			continue
		}
		ip := net.ParseIP(e)
		if ip == nil {
			return nil, fmt.Errorf("invalid trusted proxy entry: %q", e)
		}
		bits := 32
		if ip.To4() == nil {
			bits = 128
		}
		nets = append(nets, &net.IPNet{IP: ip, Mask: net.CIDRMask(bits, bits)})
	}
	return nets, nil
}

// ClientIP returns the IP used to key rate limiting. Forwarding headers
// (X-Real-IP, X-Forwarded-For) are honored ONLY when the immediate peer
// (r.RemoteAddr) falls within trustedProxies; otherwise the connection's
// RemoteAddr is authoritative. This prevents unauthenticated clients from
// spoofing these headers to evade per-IP limits.
//
// When trusted, X-Real-IP wins (our reverse-proxy config sets it to the real
// peer); failing that, the rightmost X-Forwarded-For entry is used, since the
// proxy appends the observed peer there and the client cannot forge it.
func ClientIP(r *http.Request, trustedProxies []*net.IPNet) string {
	peer := remoteIP(r)

	if !ipInNets(peer, trustedProxies) {
		return peer
	}

	if ip := strings.TrimSpace(r.Header.Get("X-Real-IP")); ip != "" {
		return ip
	}
	if xff := r.Header.Get("X-Forwarded-For"); xff != "" {
		parts := strings.Split(xff, ",")
		if last := strings.TrimSpace(parts[len(parts)-1]); last != "" {
			return last
		}
	}
	return peer
}

// remoteIP returns the host portion of r.RemoteAddr (without port).
func remoteIP(r *http.Request) string {
	if host, _, err := net.SplitHostPort(r.RemoteAddr); err == nil {
		return host
	}
	return r.RemoteAddr
}

func ipInNets(ipStr string, nets []*net.IPNet) bool {
	ip := net.ParseIP(ipStr)
	if ip == nil {
		return false
	}
	for _, n := range nets {
		if n.Contains(ip) {
			return true
		}
	}
	return false
}
