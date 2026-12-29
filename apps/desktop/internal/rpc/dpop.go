package rpc

import (
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"time"
)

// DPoPKey holds the client's persistent Ed25519 keypair for DPoP sender-constrained auth.
type DPoPKey struct {
	priv ed25519.PrivateKey
}

// LoadOrCreateDPoPKey loads or generates a 0600-protected Ed25519 seed file under dir.
func LoadOrCreateDPoPKey(dir string) (*DPoPKey, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	p := filepath.Join(dir, "desktop-dpop.key")
	if raw, err := os.ReadFile(p); err == nil {
		if len(raw) == 32 {
			return &DPoPKey{priv: ed25519.NewKeyFromSeed(raw)}, nil
		}
		if len(raw) == 64 {
			return &DPoPKey{priv: ed25519.PrivateKey(raw)}, nil
		}
	}
	_, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	f, err := os.OpenFile(p, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0o600)
	if err != nil {
		return nil, err
	}
	_, werr := f.Write(priv.Seed())
	f.Close()
	_ = os.Chmod(p, 0o600)
	if werr != nil {
		return nil, werr
	}
	return &DPoPKey{priv: priv}, nil
}

func (k *DPoPKey) PublicJWK() map[string]string {
	pub := k.priv.Public().(ed25519.PublicKey)
	return map[string]string{
		"kty": "OKP",
		"crv": "Ed25519",
		"x":   base64.RawURLEncoding.EncodeToString(pub),
	}
}

func (k *DPoPKey) JWKJSON() string {
	b, _ := json.Marshal(k.PublicJWK())
	return string(b)
}

// Thumbprint computes RFC 7638 JWK thumbprint (SHA-256 over {"crv","kty","x"} canonical JSON, base64url).
func (k *DPoPKey) Thumbprint() string {
	// Go's encoding/json sorts map keys alphabetically: crv, kty, x — exact RFC 7638 required order.
	b, _ := json.Marshal(k.PublicJWK())
	sum := sha256.Sum256(b)
	return base64.RawURLEncoding.EncodeToString(sum[:])
}

func (k *DPoPKey) Proof(htm, htu string) string {
	jtiBytes := make([]byte, 16)
	_, _ = rand.Read(jtiBytes)
	hdr := struct {
		Alg string            `json:"alg"`
		Typ string            `json:"typ"`
		JWK map[string]string `json:"jwk"`
	}{Alg: "EdDSA", Typ: "dpop+jwt", JWK: k.PublicJWK()}
	pay := struct {
		JTI string `json:"jti"`
		HTM string `json:"htm"`
		HTU string `json:"htu"`
		IAT int64  `json:"iat"`
	}{JTI: hex.EncodeToString(jtiBytes), HTM: htm, HTU: htu, IAT: time.Now().Unix()}
	hb, _ := json.Marshal(hdr)
	pb, _ := json.Marshal(pay)
	enc := base64.RawURLEncoding
	signing := enc.EncodeToString(hb) + "." + enc.EncodeToString(pb)
	sig := ed25519.Sign(k.priv, []byte(signing))
	return signing + "." + enc.EncodeToString(sig)
}

func (k *DPoPKey) String() string {
	return fmt.Sprintf("DPoPKey(jkt=%s)", k.Thumbprint())
}
