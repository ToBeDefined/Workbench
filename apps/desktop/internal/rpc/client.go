package rpc

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"sync"
	"sync/atomic"
	"time"
)

type Caller interface {
	Call(method string, params any, out any) error
}

type RPCError struct {
	Code       string `json:"code"`
	DomainCode string `json:"domainCode"`
	Message    string `json:"message"`
	ReasonCode string `json:"reasonCode"`
	Retryable  bool   `json:"retryable"`
}

func (e *RPCError) Error() string {
	if e.Message != "" {
		return e.Message
	}
	return e.Code
}

type wireResp struct {
	id     string
	result json.RawMessage
	err    *RPCError
}

type Client struct {
	socketPath string

	mu      sync.Mutex
	conn    net.Conn
	pending map[string]chan wireResp
	closed  bool

	writeMu sync.Mutex
	seq     atomic.Int64

	connected atomic.Bool
	onStatus  func(bool)
	onPush    func(channel string, data json.RawMessage)
	onOpen    func()

	closeCh chan struct{}
	once    sync.Once
}

const maxLineBytes = 64 * 1024 * 1024

func NewClient(socketPath string) *Client {
	return &Client{
		socketPath: socketPath,
		pending:    make(map[string]chan wireResp),
		closeCh:    make(chan struct{}),
	}
}

func (c *Client) SetHandlers(onStatus func(bool), onPush func(string, json.RawMessage), onOpen func()) {
	c.mu.Lock()
	c.onStatus = onStatus
	c.onPush = onPush
	c.onOpen = onOpen
	c.mu.Unlock()
}

func (c *Client) IsConnected() bool { return c.connected.Load() }

func (c *Client) SocketPath() string { return c.socketPath }

func (c *Client) ConnectOnce() error {
	c.mu.Lock()
	if c.conn != nil && c.IsConnected() {
		c.mu.Unlock()
		return nil
	}
	c.mu.Unlock()
	conn, err := net.DialTimeout("unix", c.socketPath, 5*time.Second)
	if err != nil {
		return err
	}
	c.attachConn(conn)
	return nil
}

// StartLifecycle connects immediately, then maintains reconnect loop and re-syncs via onOpen.
func (c *Client) StartLifecycle(ctx context.Context) {
	go func() {
		backoff := 200 * time.Millisecond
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
				select {
				case <-c.closeCh:
					return
				case <-ctx.Done():
					c.Close()
					return
				case <-time.After(300 * time.Millisecond):
					continue
				}
			}
			conn, err := net.DialTimeout("unix", c.socketPath, 3*time.Second)
			if err != nil {
				time.Sleep(backoff)
				backoff = backoff * 2
				if backoff > 3*time.Second {
					backoff = 3 * time.Second
				}
				continue
			}
			backoff = 200 * time.Millisecond
			c.attachConn(conn)
			c.mu.Lock()
			onOpen := c.onOpen
			c.mu.Unlock()
			if onOpen != nil {
				onOpen()
			}
		}
	}()
}

func (c *Client) attachConn(conn net.Conn) {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		_ = conn.Close()
		return
	}
	c.conn = conn
	c.mu.Unlock()
	c.connected.Store(true)
	c.mu.Lock()
	onStatus := c.onStatus
	c.mu.Unlock()
	if onStatus != nil {
		onStatus(true)
	}
	go c.readLoop(conn)
}

func (c *Client) readLoop(conn net.Conn) {
	reader := bufio.NewReaderSize(conn, 64*1024)
	for {
		line, err := readBoundedLine(reader, maxLineBytes)
		if err != nil {
			c.handleDisconnect(conn)
			return
		}
		trim := bytes.TrimSpace(line)
		if len(trim) == 0 {
			continue
		}
		var raw map[string]json.RawMessage
		if json.Unmarshal(trim, &raw) != nil {
			continue
		}

		if idRaw, ok := raw["id"]; ok && (raw["result"] != nil || raw["error"] != nil) {
			var idStr string
			if json.Unmarshal(idRaw, &idStr) != nil {
				continue
			}
			var resp wireResp
			resp.id = idStr
			resp.result = raw["result"]
			if eRaw := raw["error"]; eRaw != nil {
				var re RPCError
				if json.Unmarshal(eRaw, &re) == nil {
					resp.err = &re
				} else {
					resp.err = &RPCError{Code: "REMOTE_ERROR", Message: string(eRaw)}
				}
			}
			c.mu.Lock()
			ch, ok := c.pending[idStr]
			if ok {
				delete(c.pending, idStr)
			}
			c.mu.Unlock()
			if ok {
				ch <- resp
			}
			continue
		}

		typ := ""
		if tRaw, ok := raw["type"]; ok {
			_ = json.Unmarshal(tRaw, &typ)
		}
		if chRaw, ok := raw["channel"]; ok || typ == "push" {
			chName := ""
			if chRaw != nil {
				_ = json.Unmarshal(chRaw, &chName)
			}
			data := raw["data"]
			if data == nil {
				data = json.RawMessage(`{}`)
			}
			c.mu.Lock()
			h := c.onPush
			c.mu.Unlock()
			if h != nil {
				h(chName, data)
			}
		}
	}
}

func readBoundedLine(r *bufio.Reader, max int) ([]byte, error) {
	var buf []byte
	for {
		frag, isPrefix, err := r.ReadLine()
		if err != nil {
			return nil, err
		}
		if len(buf)+len(frag) > max {
			return nil, errors.New("rpc line too large")
		}
		buf = append(buf, frag...)
		if !isPrefix {
			return buf, nil
		}
	}
}

func (c *Client) handleDisconnect(conn net.Conn) {
	c.mu.Lock()
	if c.conn != conn {
		c.mu.Unlock()
		return
	}
	c.conn = nil
	pend := make([]chan wireResp, 0, len(c.pending))
	for k, ch := range c.pending {
		pend = append(pend, ch)
		delete(c.pending, k)
	}
	onStatus := c.onStatus
	c.mu.Unlock()

	_ = conn.Close()
	wasConnected := c.connected.Swap(false)
	if wasConnected && onStatus != nil {
		onStatus(false)
	}
	for _, ch := range pend {
		ch <- wireResp{err: &RPCError{Code: "BRIDGE_EXIT", Message: "连接已断开"}}
	}
}

func (c *Client) Call(method string, params any, out any) error {
	return c.CallTimeout(method, params, out, 60*time.Second)
}

func (c *Client) CallTimeout(method string, params any, out any, timeout time.Duration) error {
	if params == nil {
		params = map[string]any{}
	}
	pBytes, err := json.Marshal(params)
	if err != nil {
		return err
	}

	c.mu.Lock()
	conn := c.conn
	c.mu.Unlock()
	if conn == nil {
		// Fast-path direct dial if lifecycle not started yet
		if err := c.ConnectOnce(); err != nil {
			return &RPCError{Code: "BRIDGE_UNAVAILABLE", Message: fmt.Sprintf("无法连接 Core Server (%s): %v", c.socketPath, err)}
		}
		c.mu.Lock()
		conn = c.conn
		c.mu.Unlock()
		if conn == nil {
			return &RPCError{Code: "BRIDGE_UNAVAILABLE", Message: "未连接到 Server"}
		}
	}

	id := fmt.Sprintf("go-%d", c.seq.Add(1))
	ch := make(chan wireResp, 1)
	c.mu.Lock()
	c.pending[id] = ch
	c.mu.Unlock()

	frame, err := json.Marshal(map[string]any{"id": id, "method": method, "params": json.RawMessage(pBytes)})
	if err != nil {
		return err
	}
	frame = append(frame, '\n')

	c.writeMu.Lock()
	_ = conn.SetWriteDeadline(time.Now().Add(10 * time.Second))
	_, werr := conn.Write(frame)
	_ = conn.SetWriteDeadline(time.Time{})
	c.writeMu.Unlock()
	if werr != nil {
		c.handleDisconnect(conn)
		return &RPCError{Code: "BRIDGE_WRITE_FAILED", Message: werr.Error()}
	}

	select {
	case r := <-ch:
		if r.err != nil {
			return r.err
		}
		if out == nil {
			return nil
		}
		return json.Unmarshal(r.result, out)
	case <-time.After(timeout):
		c.mu.Lock()
		if _, ok := c.pending[id]; ok {
			delete(c.pending, id)
		}
		c.mu.Unlock()
		return &RPCError{Code: "TIMEOUT", Message: fmt.Sprintf("请求 %s 超时", method)}
	case <-c.closeCh:
		return &RPCError{Code: "CANCELLED", Message: "client closed"}
	}
}

func (c *Client) Close() {
	c.once.Do(func() {
		close(c.closeCh)
		c.mu.Lock()
		conn := c.conn
		c.conn = nil
		c.closed = true
		c.mu.Unlock()
		if conn != nil {
			c.connected.Store(false)
			_ = conn.Close()
		}
	})
}
