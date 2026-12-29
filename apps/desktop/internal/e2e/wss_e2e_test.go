package e2e

import (
	"bufio"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha1"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"fmt"
	"math/big"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"wb/desktop/internal/rpc"
)

func computeGoTOTP(secretHex string, counter uint64) string {
	secret, _ := hex.DecodeString(secretHex)
	buf := []byte{0, 0, 0, 0, byte(counter >> 24), byte(counter >> 16), byte(counter >> 8), byte(counter)}
	mac := hmac.New(sha1.New, secret)
	mac.Write(buf)
	sum := mac.Sum(nil)
	o := int(sum[19] & 0x0f)
	bin := (uint32(sum[o])&0x7f)<<24 | uint32(sum[o+1])<<16 | uint32(sum[o+2])<<8 | uint32(sum[o+3])
	v := bin % 1000000
	return fmt.Sprintf("%06d", v)
}

func TestWSSClientRealTLSWithDPoPAndStepUp(t *testing.T) {
	absBin := os.Getenv("WB_SERVER_BIN")
	if absBin == "" {
		cwd, _ := os.Getwd()
		absBin = filepath.Join(cwd, "..", "..", "..", "native", "target", "debug", "wb-server")
	}
	absBin, _ = filepath.Abs(absBin)
	if _, err := os.Stat(absBin); err != nil {
		t.Fatalf("wb-server missing: %v", err)
	}

	// Generate proper non-CA ECDSA P-256 TLS server cert for localhost + 127.0.0.1
	priv, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(12345),
		Subject:      pkix.Name{CommonName: "localhost"},
		NotBefore:    time.Now().Add(-time.Minute),
		NotAfter:     time.Now().Add(time.Hour),
		KeyUsage:     x509.KeyUsageDigitalSignature | x509.KeyUsageKeyEncipherment,
		ExtKeyUsage:  []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
		IsCA:         false,
		DNSNames:     []string{"localhost"},
		IPAddresses:  []net.IP{net.ParseIP("127.0.0.1")},
	}
	certDER, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &priv.PublicKey, priv)
	if err != nil {
		t.Fatal(err)
	}
	keyDER, _ := x509.MarshalPKCS8PrivateKey(priv)
	certPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: certDER})
	keyPEM := pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyDER})

	tmp := t.TempDir()
	certPath := filepath.Join(tmp, "cert.pem")
	keyPath := filepath.Join(tmp, "key.pem")
	os.WriteFile(certPath, certPEM, 0o600)
	os.WriteFile(keyPath, keyPEM, 0o600)
	sockDir, _ := os.MkdirTemp("/tmp", "wbws-")
	defer os.RemoveAll(sockDir)
	sock := filepath.Join(sockDir, "wb.sock")
	totpHex := "00112233445566778899aabbccddeeff00112233"

	cmd := exec.Command(absBin, "serve", "--home", filepath.Join(tmp, "home"), "--socket", sock,
		"--wss-bind", "127.0.0.1:0", "--tls-cert", certPath, "--tls-key", keyPath, "--totp-secret-hex", totpHex)
	stderr, err := cmd.StderrPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()

	wssAddrCh := make(chan string, 1)
	go func() {
		sc := bufio.NewScanner(stderr)
		for sc.Scan() {
			l := sc.Text()
			if strings.HasPrefix(l, "WB_SERVER_READY ") {
				var info struct {
					WSSAddr string `json:"wssAddr"`
				}
				if json.Unmarshal([]byte(strings.TrimPrefix(l, "WB_SERVER_READY ")), &info) == nil {
					wssAddrCh <- info.WSSAddr
					return
				}
			}
		}
	}()
	var wssAddr string
	select {
	case wssAddr = <-wssAddrCh:
	case <-time.After(10 * time.Second):
		t.Fatal("timed out waiting WB_SERVER_READY with wssAddr")
	}
	if wssAddr == "" {
		t.Fatal("wssAddr is empty in ready frame")
	}

	// Create device DPoP key and mint JWK-bound read-only token on local UDS
	key, err := rpc.LoadOrCreateDPoPKey(filepath.Join(tmp, "device-key"))
	if err != nil {
		t.Fatal(err)
	}

	localUDS := rpc.NewClient(sock)
	defer localUDS.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	var localHealth map[string]any
	if err := localUDS.ConnectOnce(); err != nil {
		t.Fatal(err)
	}
	_ = ctx
	if err := localUDS.CallTimeout("system.health", map[string]any{}, &localHealth, 5*time.Second); err != nil {
		t.Fatalf("local UDS health failed: %v", err)
	}
	var mint struct {
		Token string `json:"token"`
	}
	err = localUDS.CallTimeout("auth.createToken", map[string]any{
		"principalId": "go-wss-e2e", "scopes": []string{"task:read"}, "ttlMs": 600_000, "jwk": key.PublicJWK(),
	}, &mint, 5*time.Second)
	if err != nil {
		t.Fatalf("mint failed: %v", err)
	}

	// Plaintext HTTP/WebSocket bytes to the TLS port must not get a 101 upgrade
	pc, err := net.DialTimeout("tcp", wssAddr, 2*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	pc.SetDeadline(time.Now().Add(3 * time.Second))
	_, _ = pc.Write([]byte("GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"))
	pbuf := make([]byte, 256)
	n, rerr := pc.Read(pbuf)
	pc.Close()
	respHead := string(pbuf[:max(0, n)])
	if rerr == nil && strings.Contains(respHead, "101 Switching Protocols") {
		t.Fatalf("plaintext WebSocket upgrade must not succeed against TLS port: %s", respHead)
	}

	ws := rpc.NewWSClient("wss://localhost:"+strings.Split(wssAddr, ":")[1]+"/ws", mint.Token, key, rpc.WSOptions{CACertPEM: certPEM})
	defer ws.Close()
	stCh := make(chan bool, 8)
	ws.SetHandlers(func(ok bool) { stCh <- ok }, nil, nil)
	lctx, lcancel := context.WithCancel(context.Background())
	defer lcancel()
	ws.StartLifecycle(lctx)

	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) && !ws.IsConnected() {
		time.Sleep(50 * time.Millisecond)
	}
	if !ws.IsConnected() {
		select {
		case <-stCh:
		default:
		}
		t.Fatal("WSS client did not connect within 10s")
	}

	// Read succeeds with task:read scope
	var ov map[string]any
	if err := ws.CallTimeout("workbench.overview", map[string]any{}, &ov, 5*time.Second); err != nil {
		t.Fatalf("overview over WSS failed: %v", err)
	}
	// Launch denied with POLICY_DENIED
	err = ws.CallTimeout("workbench.launch", map[string]any{"goal": "should fail"}, nil, 5*time.Second)
	if err == nil || !strings.Contains(err.Error(), "task:submit") {
		t.Fatalf("expected POLICY_DENIED for launch with task:read token, got %v", err)
	}
	// Mint token remotely forbidden
	err = ws.CallTimeout("auth.createToken", map[string]any{"scopes": []string{"*"}}, nil, 5*time.Second)
	if err == nil {
		t.Fatal("remote auth.createToken must be forbidden")
	}

	// Step-up with wrong TOTP fails
	_, err = ws.StepUpAndRelogin("000000")
	if err == nil {
		t.Fatal("wrong TOTP must fail step-up")
	}
	// Re-login with fresh token (since failed step-up did not set token — verify ws still works):
	if err := ws.CallTimeout("workbench.overview", map[string]any{}, &ov, 5*time.Second); err != nil {
		t.Fatalf("session broken after failed step-up: %v", err)
	}

	// Step-up with real TOTP succeeds, elevates current session scopes
	code := computeGoTOTP(totpHex, uint64(time.Now().Unix()/30))
	scopes, err := ws.StepUpAndRelogin(code)
	if err != nil {
		t.Fatalf("valid TOTP step-up failed: %v", err)
	}
	foundElev := false
	for _, s := range scopes {
		if s == "gate:resolve:elevated" {
			foundElev = true
		}
	}
	if !foundElev {
		t.Fatalf("elevated scopes must include gate:resolve:elevated, got %v", scopes)
	}

	// Digest/JWK thumbprint RFC 7638 sanity check (deterministic, base64url 43 chars)
	if len(key.Thumbprint()) != 43 {
		t.Fatalf("unexpected thumbprint format: %s", key.Thumbprint())
	}
}

func max(a, b int) int {
	if a > b {
		return a
	}
	return b
}
