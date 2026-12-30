package store

import (
	"encoding/json"
	"errors"
	"sync"
	"testing"
	"time"

	"wb/desktop/internal/rpc"
)

type mockCall struct {
	method string
	params map[string]any
}

type mockCaller struct {
	mu    sync.Mutex
	calls []mockCall
}

func (m *mockCaller) Call(method string, params any, out any) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	pm := map[string]any{}
	if b, err := json.Marshal(params); err == nil {
		_ = json.Unmarshal(b, &pm)
	}
	m.calls = append(m.calls, mockCall{method: method, params: pm})
	switch method {
	case "workbench.launch":
		if out != nil {
			b, _ := json.Marshal(map[string]any{"taskId": "task_mock_1", "mode": pm["mode"], "status": "running", "started": true})
			_ = json.Unmarshal(b, out)
		}
	case "prompt.submit":
		if out != nil {
			b, _ := json.Marshal(map[string]any{"status": "queued"})
			_ = json.Unmarshal(b, out)
		}
	case "workbench.mission", "workbench.overview", "workbench.resources":
		if out != nil {
			b, _ := json.Marshal(map[string]any{})
			_ = json.Unmarshal(b, out)
		}
	}
	return nil
}

func (m *mockCaller) find(method string) *mockCall {
	m.mu.Lock()
	defer m.mu.Unlock()
	for i := len(m.calls) - 1; i >= 0; i-- {
		if m.calls[i].method == method {
			return &m.calls[i]
		}
	}
	return nil
}

func (m *mockCaller) count(method string) int {
	m.mu.Lock()
	defer m.mu.Unlock()
	n := 0
	for _, c := range m.calls {
		if c.method == method {
			n++
		}
	}
	return n
}

// uiPump mirrors MyGo's main-thread Context.Post: callbacks are queued by worker
// goroutines and executed strictly on the test goroutine when drained.
type uiPump struct {
	mu     sync.Mutex
	q      []func()
	closed bool
}

func (p *uiPump) post(f func()) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return
	}
	p.q = append(p.q, f)
}

func (p *uiPump) drain() {
	for {
		p.mu.Lock()
		if len(p.q) == 0 || p.closed {
			p.mu.Unlock()
			return
		}
		f := p.q[0]
		p.q[0] = nil
		p.q = p.q[1:]
		p.mu.Unlock()
		f()
	}
}

func (p *uiPump) close() {
	p.mu.Lock()
	p.closed = true
	p.q = nil
	p.mu.Unlock()
}

var unitPumps struct {
	sync.Mutex
	list []*uiPump
}

func drainUnitPumps() {
	unitPumps.Lock()
	list := append([]*uiPump(nil), unitPumps.list...)
	unitPumps.Unlock()
	for _, p := range list {
		p.drain()
	}
}

func newUnitStore(t *testing.T, caller rpc.Caller) *Store {
	t.Helper()
	s := New(caller)
	p := &uiPump{}
	s.SetPoster(p.post)
	unitPumps.Lock()
	unitPumps.list = append(unitPumps.list, p)
	unitPumps.Unlock()
	t.Cleanup(func() {
		p.close()
		unitPumps.Lock()
		for i, q := range unitPumps.list {
			if q == p {
				unitPumps.list = append(unitPumps.list[:i], unitPumps.list[i+1:]...)
				break
			}
		}
		unitPumps.Unlock()
	})
	return s
}

func waitUntil(t *testing.T, timeout time.Duration, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		drainUnitPumps()
		if cond() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	drainUnitPumps()
	t.Fatal("condition not met before timeout")
}

func TestLaunchDefaultsToAutonomyAndSplitsVerifyCommands(t *testing.T) {
	mc := &mockCaller{}
	s := newUnitStore(t, mc)
	s.LaunchGoal.Set("  修复优惠券并发抵扣  ")
	s.LaunchVerify.Set("go test ./...\npnpm test; ./gradlew test\n")
	s.LaunchIso.Set("pool")
	s.LaunchAuto.Set("A3")
	s.LaunchCwd.Set("/tmp/repo")

	s.LaunchFromForm()
	waitUntil(t, 2*time.Second, func() bool {
		return s.ActiveTab.Get() == "task" && s.DetailTab.Get() == "session" && s.SelectedID.Get() == "task_mock_1" && !s.TV.ComposerOpen.Get()
	})

	c := mc.find("workbench.launch")
	if c == nil {
		t.Fatal("workbench.launch not called")
	}
	if c.params["mode"] != "autonomy" {
		t.Fatalf("expected autonomy mode, got %v", c.params["mode"])
	}
	if c.params["isolationMode"] != "pool" || c.params["autonomyProfile"] != "A3" {
		t.Fatalf("contract fields wrong: %v", c.params)
	}
	if c.params["goal"] != "修复优惠券并发抵扣" {
		t.Fatalf("goal not trimmed: %v", c.params["goal"])
	}
	vc, ok := c.params["verifyCommands"].([]any)
	if !ok || len(vc) != 3 {
		t.Fatalf("verifyCommands expected 3 items, got %#v", c.params["verifyCommands"])
	}
	if s.LaunchGoal.Get() != "" {
		t.Fatal("launch goal not cleared")
	}
}

func TestEmptyGoalRejectedWithoutRPC(t *testing.T) {
	mc := &mockCaller{}
	s := newUnitStore(t, mc)
	s.LaunchFromForm()
	drainUnitPumps()
	if mc.count("workbench.launch") != 0 {
		t.Fatal("empty goal must not call RPC")
	}
	if s.Notice.Get() == "" {
		t.Fatal("notice expected on empty goal")
	}
}

func TestSteerModesAndGateDigestForwarded(t *testing.T) {
	mc := &mockCaller{}
	s := newUnitStore(t, mc)
	s.SelectedID.Set("task_steer")
	s.SteerText.Set("只改订单层，不要动公共接口")
	s.SteerMode.Set("steer")
	s.SubmitSteer()
	waitUntil(t, 2*time.Second, func() bool { return s.SteerText.Get() == "" })
	c := mc.find("prompt.submit")
	if c == nil || c.params["mode"] != "steer" || c.params["taskId"] != "task_steer" {
		t.Fatalf("prompt.submit params wrong: %+v", c)
	}

	s.ResolveGate("gate_1", "allow_once", "sha256:abc123digest", 7)
	waitUntil(t, 2*time.Second, func() bool { return mc.find("gate.resolve") != nil })
	g := mc.find("gate.resolve")
	if g.params["actionDigest"] != "sha256:abc123digest" || g.params["expectedRevision"].(float64) != 7 {
		t.Fatalf("gate.resolve TOCTOU params not forwarded: %v", g.params)
	}
}

func TestDebounceCoalescesBursts(t *testing.T) {
	mc := &mockCaller{}
	s := newUnitStore(t, mc)
	for i := 0; i < 50; i++ {
		s.scheduleRefresh("task_x")
		time.Sleep(2 * time.Millisecond)
	}
	time.Sleep(500 * time.Millisecond)
	drainUnitPumps()
	time.Sleep(30 * time.Millisecond)
	if n := mc.count("workbench.overview"); n > 2 {
		t.Fatalf("debounce expected <=2 overview refreshes for burst, got %d", n)
	}
}

type errCaller struct{}

func (errCaller) Call(string, any, any) error { return errors.New("offline") }

func TestOfflineLaunchSetsErrorNotice(t *testing.T) {
	s := newUnitStore(t, errCaller{})
	s.LaunchGoal.Set("测试离线失败")
	s.LaunchFromForm()
	waitUntil(t, 2*time.Second, func() bool { return s.NoticeTone.Get() == "bad" })
	if s.Notice.Get() == "" {
		t.Fatal("notice expected")
	}
}

func TestLaunchDriverSelectionIncludesCustomAcpCommand(t *testing.T) {
	s := newUnitStore(t, nil)
	if got := s.resolveDriverKind(); got != "omp-rpc" {
		t.Fatalf("default driver must be omp-rpc, got %q", got)
	}
	s.LaunchDriver.Set("acp-v1")
	if got := s.resolveDriverKind(); got != "acp-v1" {
		t.Fatalf("expected acp-v1, got %q", got)
	}
	s.LaunchAcpCmd.Set("  /opt/agents/my-acp --fast  ")
	if got := s.resolveDriverKind(); got != "acp:/opt/agents/my-acp --fast" {
		t.Fatalf("expected custom acp driverKind, got %q", got)
	}
	p := s.buildLaunchParams("goal", "autonomy", "", "auto", "A2")
	if p["driverKind"] != "acp:/opt/agents/my-acp --fast" {
		t.Fatalf("buildLaunchParams driverKind mismatch: %v", p["driverKind"])
	}
}
