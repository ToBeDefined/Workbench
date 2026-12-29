package rpc

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"
)

// ManagedClient is satisfied by both UDS *Client and WSS *WSClient, so the App Store
// is transport-agnostic.
type ManagedClient interface {
	Caller
	CallTimeout(method string, params any, out any, timeout time.Duration) error
	SetHandlers(onStatus func(bool), onPush func(string, json.RawMessage), onOpen func())
	StartLifecycle(ctx context.Context)
	IsConnected() bool
	Close()
}

type WSOptions struct {
	CACertPEM          []byte // optional custom root CA bundle (PEM); system pool used otherwise
	InsecureSkipVerify bool   // explicit opt-in only for self-signed dev endpoints (UI warns clearly)
	HTU                string // default "/ws" for DPoP htu claim
}

// WSClient speaks wb-server's NDJSON JSON-RPC over WebSocket / secure WebSocket with DPoP auth.
type WSClient struct {
	mu      sync.Mutex
	conn    *websocket.Conn
	readyCh chan struct{}
	pending map[string]chan wireResp
	closed  bool

	writeMu sync.Mutex
	seq     atomic.Int64

	url        string
	htu        string
	tlsCfg     *tls.Config
	dpop       *DPoPKey
	scopesMu   sync.RWMutex
	LastScopes []string
	token      string
	tokenMu    sync.RWMutex

	connected atomic.Bool
	onStatus  func(bool)
	onPush    func(string, json.RawMessage)
	onOpen    func()

	closeCh chan struct{}
	once    sync.Once
}

func NewWSClient(rawURL, token string, key *DPoPKey, opts WSOptions) *WSClient {
	if !strings.HasSuffix(rawURL, "/ws") && !strings.Contains(strings.TrimPrefix(rawURL, "wss://"), "/") {
		// keep user's exact URL as provided; append /ws only when bare host:port has no path
		trim := strings.TrimRight(rawURL, "/")
		if strings.HasPrefix(trim, "wss://") && strings.Count(trim, "/") == 2 {
			rawURL = trim + "/ws"
		}
	}
	htu := opts.HTU
	if htu == "" {
		htu = "/ws"
	}
	tlsCfg := &tls.Config{MinVersion: tls.VersionTLS12, InsecureSkipVerify: opts.InsecureSkipVerify}
	if len(opts.CACertPEM) > 0 {
		pool, err := x509.SystemCertPool()
		if err != nil || pool == nil {
			pool = x509.NewCertPool()
		}
		pool.AppendCertsFromPEM(opts.CACertPEM)
		tlsCfg.RootCAs = pool
	}
	return &WSClient{
		url: rawURL, htu: htu, tlsCfg: tlsCfg, dpop: key, token: token,
		pending: make(map[string]chan wireResp), readyCh: make(chan struct{}), closeCh: make(chan struct{}),
	}
}

func (c *WSClient) SetHandlers(onStatus func(bool), onPush func(string, json.RawMessage), onOpen func()) {
	c.mu.Lock()
	c.onStatus = onStatus
	c.onPush = onPush
	c.onOpen = onOpen
	c.mu.Unlock()
}

func (c *WSClient) IsConnected() bool { return c.connected.Load() }

func (c *WSClient) getToken() string {
	c.tokenMu.RLock()
	defer c.tokenMu.RUnlock()
	return c.token
}

func (c *WSClient) SetToken(t string) {
	c.tokenMu.Lock()
	c.token = t
	c.tokenMu.Unlock()
}

func (c *WSClient) Close() {
	c.once.Do(func() {
		close(c.closeCh)
		c.mu.Lock()
		c.closed = true
		conn := c.conn
		c.conn = nil
		c.connected.Store(false)
		c.mu.Unlock()
		if conn != nil {
			_ = conn.Close(websocket.StatusNormalClosure, "client close")
		}
		c.failAllPending(&RPCError{Code: "CLOSED", Message: "client closed"})
	})
}

func (c *WSClient) failAllPending(err error) {
	c.mu.Lock()
	pend := c.pending
	c.pending = make(map[string]chan wireResp)
	c.mu.Unlock()
	for _, ch := range pend {
		if e, ok := err.(*RPCError); ok {
			ch <- wireResp{err: e}
		} else {
			ch <- wireResp{err: &RPCError{Code: "DISCONNECTED", Message: err.Error()}}
		}
	}
}

func (c *WSClient) StartLifecycle(ctx context.Context) {
	go func() {
		backoff := time.Second
		for {
			select {
			case <-c.closeCh:
				return
			case <-ctx.Done():
				c.Close()
				return
			default:
			}
			if c.IsConnected() {
				time.Sleep(500 * time.Millisecond)
				continue
			}
			if err := c.connectAndAuth(ctx); err == nil {
				backoff = time.Second
				continue
			}
			t := time.NewTimer(backoff)
			select {
			case <-t.C:
			case <-c.closeCh:
				t.Stop()
				return
			case <-ctx.Done():
				t.Stop()
				return
			}
			if backoff < 10*time.Second {
				backoff *= 2
			}
		}
	}()
}

// connectAndAuth dials WSS, performs auth.login with DPoP proof, then reports connected and onOpen.
func (c *WSClient) connectAndAuth(parentCtx context.Context) error {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return errors.New("client closed")
	}
	c.mu.Unlock()

	ctx, cancel := context.WithTimeout(parentCtx, 20*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, c.url, &websocket.DialOptions{
		HTTPClient: &http.Client{Transport: &http.Transport{
			TLSClientConfig: c.tlsCfg,
			Proxy:           nil, // never route loopback/private DPoP sockets through ambient HTTP proxy env
		}},
	})
	if err != nil {
		return err
	}
	conn.SetReadLimit(64 << 20)

	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		_ = conn.Close(websocket.StatusNormalClosure, "closed")
		return errors.New("client closed")
	}
	c.conn = conn
	c.readyCh = make(chan struct{})
	c.mu.Unlock()

	go c.readLoop(conn)
	go c.pingLoop(conn, ctx)

	// Authenticate via first message before marking connection ready
	loginParams := map[string]any{
		"token": c.getToken(),
		"dpop":  c.dpop.Proof("WS", c.htu),
		"htu":   c.htu,
	}
	var loginOut struct {
		Scopes []string `json:"scopes"`
	}
	if err := c.callOnConn(conn, "auth.login", loginParams, &loginOut, 10*time.Second); err != nil {
		_ = conn.Close(websocket.StatusNormalClosure, "auth failed")
		return fmt.Errorf("WSS auth.login failed: %w", err)
	}

	c.mu.Lock()
	if c.conn != conn {
		c.mu.Unlock()
		return errors.New("connection superseded")
	}
	ready := c.readyCh
	c.connected.Store(true)
	c.scopesMu.Lock()
	c.LastScopes = loginOut.Scopes
	c.scopesMu.Unlock()
	onStatus, onOpen := c.onStatus, c.onOpen
	close(ready)
	c.mu.Unlock()

	if onStatus != nil {
		onStatus(true)
	}
	if onOpen != nil {
		onOpen()
	}
	return nil
}

func (c *WSClient) pingLoop(conn *websocket.Conn, connCtx context.Context) {
	t := time.NewTicker(25 * time.Second)
	defer t.Stop()
	for {
		select {
		case <-t.C:
			ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			err := conn.Ping(ctx)
			cancel()
			if err != nil {
				return
			}
		case <-c.closeCh:
			return
		case <-connCtx.Done():
			return
		}
	}
}

func (c *WSClient) readLoop(conn *websocket.Conn) {
	for {
		typ, data, err := conn.Read(context.Background())
		if err != nil {
			c.handleDisconnect(conn)
			return
		}
		if typ != websocket.MessageText {
			continue
		}
		var raw map[string]json.RawMessage
		if err := json.Unmarshal(data, &raw); err != nil {
			continue
		}

		var idVal string
		if idRaw, ok := raw["id"]; ok {
			_ = json.Unmarshal(idRaw, &idVal)
			if idVal == "" {
				var numID json.Number
				if json.Unmarshal(idRaw, &numID) == nil {
					idVal = numID.String()
				}
			}
		}

		if idVal != "" {
			c.mu.Lock()
			ch, ok := c.pending[idVal]
			if ok {
				delete(c.pending, idVal)
			}
			c.mu.Unlock()
			if ok {
				wr := wireResp{id: idVal}
				if errRaw, hasErr := raw["error"]; hasErr && string(errRaw) != "null" {
					var re RPCError
					if json.Unmarshal(errRaw, &re) == nil {
						wr.err = &re
					}
				}
				if resRaw, ok := raw["result"]; ok {
					wr.result = resRaw
				}
				ch <- wr
				continue
			}
		}

		// Push notification
		c.mu.Lock()
		onPush := c.onPush
		c.mu.Unlock()
		if onPush != nil {
			chName := ""
			if chRaw, ok := raw["channel"]; ok {
				_ = json.Unmarshal(chRaw, &chName)
			}
			d := raw["data"]
			if len(d) == 0 {
				d = data
			}
			onPush(chName, d)
		}
	}
}

func (c *WSClient) handleDisconnect(conn *websocket.Conn) {
	c.mu.Lock()
	if c.conn != conn {
		c.mu.Unlock()
		return
	}
	c.conn = nil
	wasConn := c.connected.Load()
	c.connected.Store(false)
	onStatus := c.onStatus
	c.mu.Unlock()

	_ = conn.Close(websocket.StatusNormalClosure, "disconnected")
	c.failAllPending(errors.New("WSS connection closed"))
	if wasConn && onStatus != nil {
		onStatus(false)
	}
}

func (c *WSClient) writeFrame(conn *websocket.Conn, payload []byte) error {
	c.writeMu.Lock()
	defer c.writeMu.Unlock()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	return conn.Write(ctx, websocket.MessageText, payload)
}

func (c *WSClient) callOnConn(conn *websocket.Conn, method string, params any, out any, timeout time.Duration) error {
	id := fmt.Sprintf("ws-%d", c.seq.Add(1))
	ch := make(chan wireResp, 1)
	c.mu.Lock()
	c.pending[id] = ch
	c.mu.Unlock()
	cleanup := func() { c.mu.Lock(); delete(c.pending, id); c.mu.Unlock() }

	frame, err := json.Marshal(map[string]any{"id": id, "method": method, "params": params})
	if err != nil {
		cleanup()
		return err
	}
	if err := c.writeFrame(conn, frame); err != nil {
		cleanup()
		return err
	}

	t := time.NewTimer(timeout)
	defer t.Stop()
	select {
	case wr := <-ch:
		if wr.err != nil {
			return wr.err
		}
		if out != nil && len(wr.result) > 0 {
			if err := json.Unmarshal(wr.result, out); err != nil {
				return err
			}
		}
		return nil
	case <-t.C:
		cleanup()
		return &RPCError{Code: "TIMEOUT", Message: method + " request timed out"}
	case <-c.closeCh:
		cleanup()
		return errors.New("client closed")
	}
}

func (c *WSClient) Call(method string, params any, out any) error {
	return c.CallTimeout(method, params, out, 30*time.Second)
}

func (c *WSClient) CallTimeout(method string, params any, out any, timeout time.Duration) error {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return errors.New("client closed")
	}
	conn := c.conn
	ready := c.readyCh
	c.mu.Unlock()

	if conn == nil || !c.IsConnected() {
		t := time.NewTimer(minDuration(timeout, 4*time.Second))
		select {
		case <-ready:
			t.Stop()
		case <-t.C:
			return &RPCError{Code: "BRIDGE_UNAVAILABLE", Message: "WSS 尚未连接或未完成鉴权"}
		case <-c.closeCh:
			t.Stop()
			return errors.New("client closed")
		}
		c.mu.Lock()
		conn = c.conn
		c.mu.Unlock()
	}
	if conn == nil {
		return errors.New("WSS connection nil")
	}
	return c.callOnConn(conn, method, params, out, timeout)
}

// StepUpAndRelogin exchanges a TOTP code for a 5-minute elevated token bound to this device's DPoP JWK,
// then re-authenticates the current WS session with it (updating server-side scopes in place).
func (c *WSClient) StepUpAndRelogin(totpCode string, extraScopes ...string) ([]string, error) {
	var stOut struct {
		Token string `json:"token"`
	}
	jwkAny := any(c.dpop.PublicJWK())
	if err := c.CallTimeout("auth.stepUp", map[string]any{"totpCode": totpCode, "jwk": jwkAny}, &stOut, 15*time.Second); err != nil {
		return nil, err
	}
	if stOut.Token == "" {
		return nil, errors.New("auth.stepUp returned empty token")
	}
	c.SetToken(stOut.Token)

	c.mu.Lock()
	conn := c.conn
	c.mu.Unlock()
	if conn == nil {
		return nil, errors.New("WSS not connected for step-up re-login")
	}

	var lr struct {
		Scopes []string `json:"scopes"`
	}
	err := c.callOnConn(conn, "auth.login", map[string]any{
		"token": stOut.Token, "dpop": c.dpop.Proof("WS", c.htu), "htu": c.htu,
	}, &lr, 10*time.Second)
	if err == nil {
		c.scopesMu.Lock()
		c.LastScopes = lr.Scopes
		c.scopesMu.Unlock()
	}
	return lr.Scopes, err
}

func (c *WSClient) Scopes() []string { return c.CurrentScopes() }

func minDuration(a, b time.Duration) time.Duration {
	if a < b {
		return a
	}
	return b
}

func (c *WSClient) CurrentScopes() []string {
	c.scopesMu.RLock()
	defer c.scopesMu.RUnlock()
	return append([]string(nil), c.LastScopes...)
}

var _ ManagedClient = (*WSClient)(nil)
var _ ManagedClient = (*Client)(nil)
