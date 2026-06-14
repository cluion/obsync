package middleware

import (
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/golang-jwt/jwt/v5"
)

const testSecret = "test-secret-key-for-jwt-signing"

// signToken builds an HS256 token for the given subject/device with the given
// expiry, signed with the provided secret.
func signToken(t *testing.T, secret, subject, deviceID string, exp time.Time) string {
	t.Helper()
	claims := &Claims{
		RegisteredClaims: jwt.RegisteredClaims{
			Subject:   subject,
			IssuedAt:  jwt.NewNumericDate(time.Now()),
			ExpiresAt: jwt.NewNumericDate(exp),
		},
		DeviceID: deviceID,
	}
	tok := jwt.NewWithClaims(jwt.SigningMethodHS256, claims)
	s, err := tok.SignedString([]byte(secret))
	if err != nil {
		t.Fatalf("failed to sign token: %v", err)
	}
	return s
}

// newProtectedHandler wraps a handler that records the resolved user/device IDs.
func newProtectedHandler(secret string, public []string) (http.Handler, *string, *string) {
	var gotUser, gotDevice string
	inner := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotUser = GetUserID(r)
		gotDevice = GetDeviceID(r)
		w.WriteHeader(http.StatusOK)
	})
	return JWTMiddleware(secret, public)(inner), &gotUser, &gotDevice
}

func doReq(h http.Handler, path, auth string) *httptest.ResponseRecorder {
	req := httptest.NewRequest(http.MethodGet, path, nil)
	if auth != "" {
		req.Header.Set("Authorization", auth)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec
}

func TestJWTMiddleware_ValidToken(t *testing.T) {
	h, gotUser, gotDevice := newProtectedHandler(testSecret, nil)
	tok := signToken(t, testSecret, "user-1", "device-1", time.Now().Add(time.Hour))

	rec := doReq(h, "/api/vault/v1/metadata", "Bearer "+tok)

	if rec.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d", rec.Code)
	}
	if *gotUser != "user-1" {
		t.Fatalf("expected user-1 in context, got %q", *gotUser)
	}
	if *gotDevice != "device-1" {
		t.Fatalf("expected device-1 in context, got %q", *gotDevice)
	}
}

func TestJWTMiddleware_MissingHeader(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	rec := doReq(h, "/api/vault/v1/metadata", "")
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for missing header, got %d", rec.Code)
	}
}

func TestJWTMiddleware_MalformedHeader(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	for _, hdr := range []string{"token-without-bearer", "Basic abc", "Bearer"} {
		rec := doReq(h, "/api/vault/v1/metadata", hdr)
		if rec.Code != http.StatusUnauthorized {
			t.Fatalf("expected 401 for header %q, got %d", hdr, rec.Code)
		}
	}
}

func TestJWTMiddleware_ExpiredToken(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	tok := signToken(t, testSecret, "user-1", "device-1", time.Now().Add(-time.Minute))
	rec := doReq(h, "/api/vault/v1/metadata", "Bearer "+tok)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for expired token, got %d", rec.Code)
	}
}

func TestJWTMiddleware_ForgedSecret(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	tok := signToken(t, "wrong-secret", "user-1", "device-1", time.Now().Add(time.Hour))
	rec := doReq(h, "/api/vault/v1/metadata", "Bearer "+tok)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for forged token, got %d", rec.Code)
	}
}

func TestJWTMiddleware_RejectsNonHMACAlg(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	// Craft an unsigned ("alg":"none") token.
	claims := &Claims{
		RegisteredClaims: jwt.RegisteredClaims{
			Subject:   "user-1",
			ExpiresAt: jwt.NewNumericDate(time.Now().Add(time.Hour)),
		},
		DeviceID: "device-1",
	}
	tok := jwt.NewWithClaims(jwt.SigningMethodNone, claims)
	s, err := tok.SignedString(jwt.UnsafeAllowNoneSignatureType)
	if err != nil {
		t.Fatalf("failed to sign none token: %v", err)
	}
	rec := doReq(h, "/api/vault/v1/metadata", "Bearer "+s)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for alg=none token, got %d", rec.Code)
	}
}

func TestJWTMiddleware_EmptySubject(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	tok := signToken(t, testSecret, "", "device-1", time.Now().Add(time.Hour))
	rec := doReq(h, "/api/vault/v1/metadata", "Bearer "+tok)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("expected 401 for empty subject, got %d", rec.Code)
	}
}

func TestJWTMiddleware_PublicPathBypass(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, []string{"/api/auth/login"})
	rec := doReq(h, "/api/auth/login", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("expected public path to bypass auth, got %d", rec.Code)
	}
}

func TestJWTMiddleware_WebSocketPathBypass(t *testing.T) {
	h, _, _ := newProtectedHandler(testSecret, nil)
	// /ws/ paths authenticate inside the WS handler, not the middleware.
	rec := doReq(h, "/ws/vault/v1", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("expected /ws/ path to bypass middleware auth, got %d", rec.Code)
	}
}
