package e2e

import (
	"bufio"
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/rpc"
	"wb/desktop/internal/store"
	"wb/desktop/internal/views"
)

const fakeOmpScript = `#!/usr/bin/env python3
import sys, json, os
args = sys.argv[1:]
cwd = "."
if "--cwd" in args: cwd = args[args.index("--cwd")+1]
cfg_p = os.path.join(cwd, ".fake-plan.json")
cfg = json.load(open(cfg_p)) if os.path.exists(cfg_p) else {"mode": "ok"}
mode = cfg.get("mode", "ok")
calls_p = os.path.join(cwd, ".fake-calls")
def get_n():
    try: return int(open(calls_p).read().strip())
    except Exception: return 0
def inc():
    n = get_n() + 1
    open(calls_p, "w").write(str(n))
    return n
def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()
send({"type":"ready"})
awaiting = None
for raw in sys.stdin:
    try: m = json.loads(raw)
    except Exception: continue
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type":"response","id":mid,"success":True,"data":{"protocolVersion":2}})
    elif t == "get_state":
        send({"type":"response","id":mid,"success":True,"data":{"isSettled":True,"isStreaming":False,"hasPendingAsyncWork":False,"queuedMessageCount":0}})
    elif t == "steer":
        send({"type":"response","id":mid,"success":True})
        open(os.path.join(cwd, ".steered.txt"), "w").write(str(m.get("message","")))
    elif t == "prompt":
        send({"type":"response","id":mid,"success":True})
        n = inc()
        if mode == "lie_then_fix" and n == 1:
            open(os.path.join(cwd, "result.txt"), "w").write("21\n")
            txt = "首轮自报已完成（结果错误）"
        else:
            open(os.path.join(cwd, "result.txt"), "w").write("42\n")
            txt = "已修复 result=42"
        send({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":txt}],"usage":{"totalTokens":50}}})
        send({"type":"prompt_result","id":mid,"status":"completed","sessionSettled":True})
    elif t == "abort":
        send({"type":"response","id":mid,"success":True})
        send({"type":"prompt_result","id":"ab","status":"aborted","sessionSettled":True})
`

func startRustServer(t *testing.T) (socketPath string, repoDir string) {
	t.Helper()
	absBin := os.Getenv("WB_SERVER_BIN")
	if absBin == "" {
		cwd, _ := os.Getwd()
		// cwd is apps/desktop/internal/e2e -> repo root is 3 levels up
		absBin = filepath.Join(cwd, "..", "..", "..", ".workbench-local", "rust-target", "debug", "wb-server")
	}
	absBin, _ = filepath.Abs(absBin)
	if _, err := os.Stat(absBin); err != nil {
		t.Fatalf("wb-server binary not found at %s (run scripts/verify.sh which builds Rust first): %v", absBin, err)
	}

	tmp := t.TempDir()
	home := filepath.Join(tmp, "home")
	repoDir = filepath.Join(tmp, "repo")
	os.MkdirAll(home, 0o700)
	os.MkdirAll(repoDir, 0o755)

	fakePath := filepath.Join(tmp, "fake-omp.py")
	os.WriteFile(fakePath, []byte(fakeOmpScript), 0o755)

	runGit(repoDir, "init", "-q")
	runGit(repoDir, "config", "user.email", "t@t.com")
	runGit(repoDir, "config", "user.name", "T")
	os.WriteFile(filepath.Join(repoDir, "result.txt"), []byte("0\n"), 0o644)
	os.WriteFile(filepath.Join(repoDir, "guard.spec"), []byte("ORIGINAL\n"), 0o644)
	os.WriteFile(filepath.Join(repoDir, "verify.sh"), []byte("#!/bin/sh\ntest \"$(cat result.txt)\" = \"42\"\n"), 0o755)
	runGit(repoDir, "add", ".")
	runGit(repoDir, "commit", "-qm", "init")

	sockDir, err := os.MkdirTemp("/tmp", "wbgo-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(sockDir) })
	socketPath = filepath.Join(sockDir, "wb.sock")
	cmd := exec.Command(absBin, "serve", "--home", home, "--socket", socketPath, "--omp-bin", fakePath)
	stderr, err := cmd.StderrPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
	})

	readyCh := make(chan bool, 1)
	errLines := make(chan []string, 1)
	go func() {
		sc := bufio.NewScanner(stderr)
		var lines []string
		for sc.Scan() {
			lines = append(lines, sc.Text())
			if strings.Contains(sc.Text(), "WB_SERVER_READY") {
				readyCh <- true
				return
			}
		}
		errLines <- lines
	}()
	ready := false
	select {
	case ready = <-readyCh:
	case lines := <-errLines:
		t.Fatalf("wb-server exited before ready; stderr: %v", lines)
	case <-time.After(15 * time.Second):
		t.Fatal("wb-server did not emit WB_SERVER_READY within 15s")
	}
	if !ready {
		t.Fatal("wb-server not ready")
	}
	return socketPath, repoDir
}

func runGit(cwd string, args ...string) {
	cmd := exec.Command("git", args...)
	cmd.Dir = cwd
	out, err := cmd.CombinedOutput()
	if err != nil {
		panic("git failed: " + string(out))
	}
}

// advanceUntil pumps virtual frames while giving real goroutines wall time to complete RPCs.
func advanceUntil(tst *ui.Tester, timeout time.Duration, cond func() bool) bool {
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		tst.Advance(50 * time.Millisecond)
		tst.Frame()
		if cond() {
			return true
		}
		time.Sleep(15 * time.Millisecond)
	}
	return cond()
}

func TestMyGoAppEndToEndAgainstRealRustServer(t *testing.T) {
	socketPath, repoDir := startRustServer(t)
	// Give the initial git commit clean; then agent modifies result.txt -> real repo.diff non-empty

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	client := rpc.NewClient(socketPath)
	st := store.New(client)

	var capturedCtx *ui.Context
	origView := func() {
		if capturedCtx == nil {
			capturedCtx = ui.Current()
		}
		views.Shell(st)()
	}

	tst := ui.NewTester(origView, 1440, 960)
	defer tst.Close()
	if capturedCtx == nil {
		t.Fatal("ui.Current context not captured during mount")
	}
	st.SetPoster(func(f func()) { capturedCtx.Post(f) })
	st.BindClient(ctx, client)
	ok := advanceUntil(tst, 8*time.Second, func() bool { return st.Connected.Get() })
	if !ok {
		t.Fatal("store did not become connected")
	}

	// Initial view is Attention Inbox
	tst.Advance(50 * time.Millisecond)
	if _, found := tst.Find("待你处理"); !found {
		t.Fatal("Attention title not found on initial render")
	}

	// Navigate to Launch via real button click on nav label
	if err := tst.Click("新建任务"); err != nil {
		t.Fatalf("click 新建任务 failed: %v", err)
	}
	if !advanceUntil(tst, 2*time.Second, func() bool { return st.ActiveTab.Get() == "launch" }) {
		t.Fatal("ActiveTab did not become launch after nav click")
	}
	tst.Advance(50 * time.Millisecond)

	// Type Chinese goal into real TextArea and verify command into verify area
	goalPlaceholder := "输入任务目标：背景、约束、验收标准…（支持中文输入法与 Cmd+Enter 发起）"
	if err := tst.Focus(goalPlaceholder); err != nil {
		t.Fatalf("focus goal input failed: %v", err)
	}
	tst.Type("把 result 修复为 42 并通过独立验收")
	tst.Advance(30 * time.Millisecond)
	if !strings.Contains(st.LaunchGoal.Get(), "42") {
		t.Fatalf("goal input did not update signal: %q", st.LaunchGoal.Get())
	}
	// Configure fake agent scenario: turn 1 lies (writes 21), turn 2 repairs (writes 42)
	if err := os.WriteFile(filepath.Join(repoDir, ".fake-plan.json"), []byte(`{"mode":"lie_then_fix"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	// Set verify command through poster (same as typing)
	st.LaunchVerify.Set("./verify.sh")
	st.LaunchCwd.Set(repoDir)
	st.LaunchIso.Set("in-place")

	if err := tst.Click("开始执行任务"); err != nil {
		t.Fatalf("click launch failed: %v", err)
	}
	// Agent turn 1 will self-report lie ("自报已完成") while result=21 -> verification rejects -> turn 2 repairs -> done
	ok = advanceUntil(tst, 25*time.Second, func() bool {
		return st.Ledger.Get().Task.Status == "done"
	})
	if !ok {
		t.Fatalf("Super-agent closed loop did not reach done in App ledger: status=%s hypotheses=%+v",
			st.Ledger.Get().Task.Status, st.Ledger.Get().Hypotheses)
	}
	tst.Advance(50 * time.Millisecond)
	tst.Frame()

	if st.Ledger.Get().Task.Attempt < 2 {
		t.Fatalf("expected >=2 attempts (lie then self repair), got %d", st.Ledger.Get().Task.Attempt)
	}
	// UI must show done badge text & hypothesis ledger section
	if _, found := tst.Find("已完成"); !found {
		t.Fatal("UI did not render 已完成 status badge after verified completion")
	}
	if _, found := tst.Find("假设账本（防重走死路）· " + itoaTest(len(st.Ledger.Get().Hypotheses)) + " 条"); !found {
		// fallback find partial via AccessAll labels
		foundAny := false
		for _, a := range tst.AccessAll() {
			if strings.Contains(a.Name, "假设账本") {
				foundAny = true
			}
		}
		if !foundAny {
			t.Fatal("UI did not render hypothesis ledger section")
		}
	}

	// Steer interaction: click steer pill then type & send
	if err := tst.Click("立即插话 steer"); err != nil {
		t.Fatalf("click steer pill: %v", err)
	}
	tst.Advance(30 * time.Millisecond)
	if st.SteerMode.Get() != "steer" {
		t.Fatal("steer pill click did not set mode")
	}
	st.SteerText.Set("补充：保持对外接口不变")
	if err := tst.Click("发送插话"); err != nil {
		t.Fatalf("click 发送插话: %v", err)
	}
	if !advanceUntil(tst, 8*time.Second, func() bool { return strings.Contains(st.Notice.Get(), "插话已送达") }) {
		t.Fatalf("steer notice not received: %q", st.Notice.Get())
	}

	// Diff view renders native DiffView with real git diff from repo
	if err := tst.Click("查看代码 Diff"); err != nil {
		t.Fatalf("click 查看代码 Diff: %v", err)
	}
	if !advanceUntil(tst, 8*time.Second, func() bool { return len(st.DiffFiles.Get()) > 0 && st.ActiveTab.Get() == "diff" }) {
		t.Fatalf("diff files not loaded: %d", len(st.DiffFiles.Get()))
	}
	tst.Advance(60 * time.Millisecond)
	tst.Frame()
	if _, found := tst.Find("result.txt  (+1 / -1)"); !found {
		// check any label containing result.txt
		foundAny := false
		for _, a := range tst.AccessAll() {
			if strings.Contains(a.Name, "result.txt") {
				foundAny = true
			}
		}
		if !foundAny {
			t.Fatal("Diff view did not render changed file result.txt")
		}
	}

	// Omni modal opens via topbar click and dispatches new task
	if err := tst.Click("Omni 快速发起"); err != nil {
		t.Fatalf("click Omni: %v", err)
	}
	if !advanceUntil(tst, 3*time.Second, func() bool { return st.OmniOpen.Get() }) {
		t.Fatal("OmniOpen did not become true")
	}
	tst.Advance(60 * time.Millisecond)
	st.OmniGoal.Set("第二个 Omni 派发的任务目标")
	tst.Advance(30 * time.Millisecond)
	if err := tst.Click("开始执行"); err != nil {
		t.Fatalf("click Omni 开始执行: %v", err)
	}
	if !advanceUntil(tst, 8*time.Second, func() bool { return !st.OmniOpen.Get() && st.SelectedID.Get() != "" }) {
		t.Fatal("Omni modal did not close after launch")
	}

	// Verify zero WebView references across all Go source files in apps/desktop
	assertNoWebViewSymbols(t)
}

func assertNoWebViewSymbols(t *testing.T) {
	root, _ := os.Getwd()
	// e2e package dir is internal/e2e -> module root ../..
	moduleRoot := filepath.Join(root, "..", "..")
	_ = filepath.WalkDir(moduleRoot, func(path string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return nil
		}
		if !strings.HasSuffix(path, ".go") || strings.HasSuffix(path, "_test.go") {
			return nil
		}
		b, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		txt := string(b)
		needles := []string{"ui." + "WebView", "mygo/" + "webview", "ui/" + "webview", "WK" + "WebView"}
		for _, bad := range needles {
			if strings.Contains(txt, bad) {
				t.Errorf("FORBIDDEN WebView reference %q found in %s", bad, path)
			}
		}
		return nil
	})
}

func itoaTest(n int) string {
	b, _ := json.Marshal(n)
	return string(b)
}
