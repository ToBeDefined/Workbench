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
	"wb/desktop/internal/app"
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
awaiting_ui = None
prompt_pid = None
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
def write_result(v):
    open(os.path.join(cwd, "result.txt"), "w").write(v)
def finish_turn(pid, status="completed"):
    send({"type":"prompt_result","id":pid,"status":status,"sessionSettled":True})
def after_permission(pid):
    write_result("42\n")
    send({"type":"agent_start"})
    send({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"已按许可完成实现，result=42"}],"usage":{"totalTokens":60}}})
    finish_turn(pid)
send({"type":"ready","sessionId":"fake-native-session"})
for raw in sys.stdin:
    try: m = json.loads(raw)
    except Exception: continue
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type":"response","id":mid,"success":True,"data":{"protocolVersion":2}})
    elif t == "get_state":
        send({"type":"response","id":mid,"success":True,"data":{"isSettled":True,"isStreaming":False,"hasPendingAsyncWork":False,"queuedMessageCount":0}})
    elif t == "extension_ui_response":
        if awaiting_ui is not None:
            open(os.path.join(cwd, ".perm-response.json"), "w").write(json.dumps(m))
            pid = awaiting_ui
            awaiting_ui = None
            after_permission(pid)
    elif t == "steer":
        send({"type":"response","id":mid,"success":True})
        open(os.path.join(cwd, ".steered.txt"), "w").write(str(m.get("message","")))
    elif t == "prompt":
        prompt_pid = mid
        send({"type":"response","id":mid,"success":True})
        n = inc()
        if mode == "lie_then_fix" and n == 1:
            write_result("21\n")
            txt = "首轮自报已完成（结果错误）"
            send({"type":"agent_start"})
            send({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":txt}],"usage":{"totalTokens":50}}})
            finish_turn(mid)
        elif mode == "permission":
            ptitle = cfg.get("permissionTitle", "允许执行 git push origin main？")
            pcmd = cfg.get("permissionCommand", "git push origin main")
            awaiting_ui = mid
            send({"type":"agent_start"})
            send({"type":"extension_ui_request", "id": f"uireq_{n}", "method": "select", "title": ptitle, "message": pcmd, "command": pcmd, "options": ["允许一次", "本任务允许", "拒绝"]})
        elif mode == "stream_burst":
            import time
            send({"type":"agent_start"})
            for k in range(320):
                send({"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","delta":f"片段{k} "}})
                if k % 20 == 0:
                    send({"type":"tool_execution_start","toolCallId":f"tc_{n}_{k}","toolName":"bash","args":{"command":"go test ./..."}})
                    send({"type":"tool_execution_end","toolCallId":f"tc_{n}_{k}","toolName":"bash","isError":False,"result":"ok"})
                time.sleep(0.008)
            write_result("42\n")
            send({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"并发风暴完成 result=42"}],"usage":{"totalTokens":500}}})
            finish_turn(mid)
        else:
            write_result("42\n")
            txt = "已修复 result=42"
            send({"type":"agent_start"})
            send({"type":"tool_execution_start","toolCallId":"tc_lie","toolName":"bash","args":{"command":"go test ./..."}})
            send({"type":"tool_execution_end","toolCallId":"tc_lie","toolName":"bash","isError":n==1,"result":"ok"})
            send({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":txt}],"usage":{"totalTokens":50}}})
            finish_turn(mid)
    elif t == "abort":
        send({"type":"response","id":mid,"success":True})
        awaiting_ui = None
        send({"type":"prompt_result","id":prompt_pid or "ab","status":"aborted","sessionSettled":True})
`

func startRustServer(t *testing.T) (socketPath string, repoDir string) {
	t.Helper()
	absBin := os.Getenv("WB_SERVER_BIN")
	if absBin == "" {
		cwd, _ := os.Getwd()
		root := filepath.Clean(filepath.Join(cwd, "..", "..", "..", ".."))
		for _, cand := range []string{
			filepath.Join(root, "native", "target", "debug", "wb-server"),
			filepath.Join(root, ".workbench-local", "rust-target", "debug", "wb-server"),
		} {
			if _, err := os.Stat(cand); err == nil {
				absBin = cand
				break
			}
		}
	}
	absBin, _ = filepath.Abs(absBin)
	if _, err := os.Stat(absBin); err != nil {
		t.Fatalf("wb-server binary not found at %s (set WB_SERVER_BIN or build Rust first): %v", absBin, err)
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
	select {
	case <-readyCh:
	case lines := <-errLines:
		t.Fatalf("wb-server exited before ready; stderr: %v", lines)
	case <-time.After(15 * time.Second):
		t.Fatal("wb-server did not emit WB_SERVER_READY within 15s")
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

func mountTaskFirstApp(t *testing.T, socketPath string) (*store.Store, *ui.Tester) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)

	client := rpc.NewClient(socketPath)
	t.Cleanup(func() { client.Close() })
	st := store.New(client)

	tst := ui.NewTester(app.Mount(st, func() {
		st.BindClient(ctx, client)
	}, func() {
		views.Shell(st)()
	}), 1440, 960)
	t.Cleanup(func() { tst.Close() })
	if !advanceUntil(tst, 8*time.Second, func() bool { return st.Connected.Get() }) {
		t.Fatal("store did not become connected")
	}
	tst.Advance(50 * time.Millisecond)
	tst.Frame()
	return st, tst
}

func openComposerAndLaunch(t *testing.T, tst *ui.Tester, st *store.Store, repoDir, goal string) string {
	t.Helper()
	if err := tst.Click("新建任务"); err != nil {
		t.Fatalf("click sidebar 新建任务 failed: %v", err)
	}
	if !advanceUntil(tst, 3*time.Second, func() bool { return st.TV.ComposerOpen.Get() }) {
		t.Fatal("composer modal did not open")
	}
	// Let the spring entrance settle before pointer targeting.
	tst.Advance(500 * time.Millisecond)
	tst.Frame()

	goalPlaceholder := "输入任务目标：背景、约束、验收标准…（支持中文输入法与 Cmd+Enter 发起）"
	if err := tst.Focus(goalPlaceholder); err != nil {
		t.Fatalf("focus goal input failed: %v", err)
	}
	tst.Type(goal)
	tst.Advance(30 * time.Millisecond)
	if !strings.Contains(st.LaunchGoal.Get(), goal) {
		t.Fatalf("goal input did not update signal: %q", st.LaunchGoal.Get())
	}
	st.LaunchVerify.Set("./verify.sh")
	st.LaunchCwd.Set(repoDir)
	st.LaunchIso.Set("in-place")
	st.LaunchAuto.Set("A2")
	st.LaunchMode.Set("autonomy")

	if err := tst.Click("开始执行任务"); err != nil {
		t.Fatalf("click 开始执行任务 failed: %v", err)
	}
	if !advanceUntil(tst, 8*time.Second, func() bool {
		return !st.TV.ComposerOpen.Get() && st.SelectedID.Get() != "" && st.ActiveTab.Get() == "task"
	}) {
		t.Fatalf("did not enter task workspace after launch (open=%v selected=%q tab=%s)",
			st.TV.ComposerOpen.Get(), st.SelectedID.Get(), st.ActiveTab.Get())
	}
	tid := st.SelectedID.Get()
	if st.DetailTab.Get() != "session" {
		t.Fatalf("expected DetailTab=session after launch, got %s", st.DetailTab.Get())
	}
	return tid
}

func TestMyGoAppEndToEndAgainstRealRustServer(t *testing.T) {
	socketPath, repoDir := startRustServer(t)
	st, tst := mountTaskFirstApp(t, socketPath)

	// 1. Initial view is the task board (task-first sidebar + single board header).
	if _, found := tst.Find("任务看板"); !found {
		t.Fatal("任务看板 not found on initial render")
	}
	if _, found := tst.Find("全部任务看板"); !found {
		t.Fatal("sidebar 全部任务看板 nav item not found")
	}

	// 2. Launch lie_then_fix task from modal composer -> lands inside TaskWorkspace (session tab).
	if err := os.WriteFile(filepath.Join(repoDir, ".fake-plan.json"), []byte(`{"mode":"lie_then_fix"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	tid := openComposerAndLaunch(t, tst, st, repoDir, "把 result 修复为 42 并通过独立验收")

	ok := advanceUntil(tst, 25*time.Second, func() bool {
		return st.Ledger.Get().Task.Status == "done" && st.Ledger.Get().Task.ID == tid
	})
	if !ok {
		t.Fatalf("Super-agent closed loop did not reach done: status=%s hypotheses=%+v",
			st.Ledger.Get().Task.Status, st.Ledger.Get().Hypotheses)
	}
	if st.Ledger.Get().Task.Attempt < 2 {
		t.Fatalf("expected >=2 attempts (lie then self repair), got %d", st.Ledger.Get().Task.Attempt)
	}

	// 3. Session tab shows real tail timeline events (agent replies + verification/done events).
	if !advanceUntil(tst, 8*time.Second, func() bool {
		st.LoadTaskTimeline(tid)
		for _, it := range st.TV.Timeline.Get() {
			if it.Kind == "agent" && strings.Contains(it.Text, "42") {
				return true
			}
		}
		return false
	}) {
		t.Fatalf("timeline did not load real agent messages via tail=true: %+v", st.TV.Timeline.Get())
	}
	if _, found := tst.Find("已完成"); !found {
		t.Fatal("UI did not render 已完成 status badge after verified completion")
	}
	if _, found := tst.Find("发送插话"); !found {
		t.Fatal("pinned steer bar 发送插话 not rendered on session tab")
	}

	// 4. Hypothesis ledger lives inside the task's 计划与上下文 tab (not a global page).
	st.SetDetailTab("context")
	st.TV.CtxSubTab.Set("hypotheses")
	tst.Advance(60 * time.Millisecond)
	tst.Frame()
	if _, found := tst.Find("假设账本"); !found {
		t.Fatal("假设账本 not found inside task context tab")
	}
	// Capsule preview works from inside task context tab via real RPC.
	if err := tst.Click("Harness 胶囊交接"); err != nil {
		t.Fatalf("click Harness 胶囊交接 pill: %v", err)
	}
	if err := tst.Click("预览胶囊"); err != nil {
		t.Fatalf("click 预览胶囊: %v", err)
	}
	if !advanceUntil(tst, 8*time.Second, func() bool { return st.TV.CapsuleMD.Get() != "" }) {
		t.Fatalf("capsule preview RPC did not populate CapsuleMD (notice=%s)", st.Notice.Get())
	}

	// 5. Diff lives inside task's 代码变更 tab; switching away from context via real tab click.
	if err := tst.Click("代码变更"); err != nil {
		t.Fatalf("click 代码变更 underline tab: %v", err)
	}
	if !advanceUntil(tst, 8*time.Second, func() bool {
		return st.DetailTab.Get() == "changes" && len(st.DiffFiles.Get()) > 0
	}) {
		t.Fatalf("task changes tab did not load diff files: tab=%s n=%d", st.DetailTab.Get(), len(st.DiffFiles.Get()))
	}
	tst.Advance(60 * time.Millisecond)
	tst.Frame()
	foundFile := false
	for _, a := range tst.AccessAll() {
		if strings.Contains(a.Name, "result.txt") {
			foundFile = true
		}
	}
	if !foundFile {
		t.Fatal("task ChangesTab did not render changed file result.txt")
	}

	// 6. Steer back on 对话与插话 (bar is pinned inside task, no global page jump).
	st.SetDetailTab("session")
	tst.Advance(60 * time.Millisecond)
	tst.Frame()
	if err := tst.Click("立即插话 steer"); err != nil {
		t.Fatalf("click steer pill: %v", err)
	}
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

	// 7. Bottom utility dock opens tools (资源); sidebar task row brings you straight back to that task.
	if err := tst.Click("资源"); err != nil {
		t.Fatalf("click dock 资源: %v", err)
	}
	if !advanceUntil(tst, 3*time.Second, func() bool { return st.ActiveTab.Get() == "pool" }) {
		t.Fatal("bottom dock 资源 did not switch ActiveTab to pool")
	}
	// Task row label is truncated title; click via sidebar row label.
	rowLabel := ""
	for _, sum := range st.Overview.Get().Missions {
		if sum.ID == tid {
			rowLabel = truncRunes(sum.Title, 40)
		}
	}
	if rowLabel == "" {
		t.Fatal("launched task not found in sidebar overview missions")
	}
	if err := tst.Click(rowLabel); err != nil {
		t.Fatalf("click sidebar task row %q: %v", rowLabel, err)
	}
	if !advanceUntil(tst, 3*time.Second, func() bool {
		return st.ActiveTab.Get() == "task" && st.SelectedID.Get() == tid && st.DetailTab.Get() == "session"
	}) {
		t.Fatal("clicking sidebar task row did not return to that task's session workspace")
	}

	assertNoWebViewSymbols(t)
}

func TestTaskInlineGateBannerEndToEnd(t *testing.T) {
	socketPath, repoDir := startRustServer(t)
	st, tst := mountTaskFirstApp(t, socketPath)

	if err := os.WriteFile(filepath.Join(repoDir, ".fake-plan.json"),
		[]byte(`{"mode":"permission","permissionTitle":"允许执行 git push origin main？","permissionCommand":"git push origin main"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	tid := openComposerAndLaunch(t, tst, st, repoDir, "推送结算分支到远端并完成任务")

	if !advanceUntil(tst, 20*time.Second, func() bool {
		m := st.Ledger.Get()
		return m.Task.ID == tid && len(m.OpenGates) > 0 && m.Task.Status == "waiting_gate"
	}) {
		t.Fatalf("expected open gate & waiting_gate status, got status=%s openGates=%d",
			st.Ledger.Get().Task.Status, len(st.Ledger.Get().OpenGates))
	}
	approveLabel := ""
	approveID := ""
	for _, ch := range st.Ledger.Get().OpenGates[0].Choices {
		if ch.ID != "reject_once" && ch.ID != "reject" && ch.ID != "abort" && ch.ID != "cancel" {
			approveLabel = ch.Label
			approveID = ch.ID
			break
		}
	}
	if approveLabel == "" {
		t.Fatalf("gate has no approve choice: %+v", st.Ledger.Get().OpenGates[0].Choices)
	}

	// Inline banner renders on default session tab.
	tst.Advance(60 * time.Millisecond)
	tst.Frame()
	if _, found := tst.Find(approveLabel); !found {
		t.Fatalf("inline gate banner approve button %q not visible on session tab", approveLabel)
	}

	// Switch to 代码变更 sub-tab: Gate banner MUST stay pinned above the sub-tab content.
	if err := tst.Click("代码变更"); err != nil {
		t.Fatalf("click 代码变更 tab while gated: %v", err)
	}
	tst.Advance(80 * time.Millisecond)
	tst.Frame()
	if st.DetailTab.Get() != "changes" {
		t.Fatalf("DetailTab did not switch to changes, got %s", st.DetailTab.Get())
	}
	if _, found := tst.Find(approveLabel); !found {
		t.Fatal("inline gate banner disappeared when switching to 代码变更 tab — must stay pinned above tabs")
	}

	// Approve directly from inside the changes tab; fake omp then finishes turn with result=42.
	if err := tst.Click(approveLabel); err != nil {
		t.Fatalf("click %q on changes tab: %v", approveLabel, err)
	}
	t.Logf("approved gate via inline banner choice id=%s label=%q", approveID, approveLabel)
	if !advanceUntil(tst, 20*time.Second, func() bool {
		return st.Ledger.Get().Task.Status == "done" && len(st.Ledger.Get().OpenGates) == 0
	}) {
		t.Fatalf("task did not reach done after inline gate approval: status=%s openGates=%d notice=%s",
			st.Ledger.Get().Task.Status, len(st.Ledger.Get().OpenGates), st.Notice.Get())
	}
	if _, err := os.Stat(filepath.Join(repoDir, ".perm-response.json")); err != nil {
		t.Fatalf("fake omp never received extension_ui_response after gate approval: %v", err)
	}
	assertNoWebViewSymbols(t)
}

func TestInteractiveTypingDuringPushStorm(t *testing.T) {
	socketPath, repoDir := startRustServer(t)
	st, tst := mountTaskFirstApp(t, socketPath)

	if err := os.WriteFile(filepath.Join(repoDir, ".fake-plan.json"), []byte(`{"mode":"stream_burst"}`), 0o644); err != nil {
		t.Fatal(err)
	}
	tid := openComposerAndLaunch(t, tst, st, repoDir, "在高频流式推送下保持界面与输入稳定")

	steerPh := "给这个任务补充指令、纠正方向或追加要求…"
	searchPh := "搜索任务、目标或目录…"

	// Storm window overlaps 320 text_delta pushes, 32 tool start/end pairs (context.events
	// writes + debounce timers) and domain refresh broadcasts while we type, click tabs,
	// and open/close the composer modal — the exact pattern that used to panic off-thread.
	deadline := time.Now().Add(4 * time.Second)
	step := 0
	for time.Now().Before(deadline) {
		step++
		steps := step
		switch steps % 12 {
		case 0:
			_ = tst.Focus(steerPh)
			tst.Type("补充")
		case 1:
			tst.Type("并发约束")
		case 2:
			st.SetDetailTab("changes")
		case 3:
			st.SetDetailTab("verify")
		case 4:
			st.SetDetailTab("context")
		case 5:
			st.SetDetailTab("session")
		case 6:
			_ = tst.Focus(searchPh)
			tst.Type("修复")
		case 7:
			st.TV.TaskSearch.Set("")
			st.TV.ComposerOpen.Set(true)
		case 8:
			st.TV.ComposerOpen.Set(false)
		default:
			st.SetDetailTab("session")
		}
		tst.Advance(30 * time.Millisecond)
		tst.Frame()
		time.Sleep(12 * time.Millisecond)
	}

	st.TV.ComposerOpen.Set(false)
	st.TV.TaskSearch.Set("")
	st.SetDetailTab("session")
	st.SteerText.Set("")
	st.LoadTaskTimeline(tid)

	advanceUntil(tst, 8*time.Second, func() bool { return st.Ledger.Get().Task.Status == "done" })
	tst.Advance(60 * time.Millisecond)
	tst.Frame()

	if _, found := tst.Find("发送插话"); !found {
		t.Fatal("UI is not intact after push storm + typing: 发送插话 button missing")
	}
	if st.Connected.Get() != true {
		t.Fatal("lost connection during push storm")
	}
	// Real persisted timeline should include tool events and agent message via tail=true.
	if !advanceUntil(tst, 5*time.Second, func() bool {
		items := st.TV.Timeline.Get()
		hasTool, hasAgent := false, false
		for _, it := range items {
			if it.Kind == "tool" {
				hasTool = true
			}
			if it.Kind == "agent" && strings.Contains(it.Text, "result=42") {
				hasAgent = true
			}
		}
		return hasTool && hasAgent
	}) {
		t.Fatalf("timeline missing tool/agent items after storm: n=%d", len(st.TV.Timeline.Get()))
	}
	assertNoWebViewSymbols(t)
}

func truncRunes(s string, n int) string {
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n]) + "…"
}

func assertNoWebViewSymbols(t *testing.T) {
	root, _ := os.Getwd()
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
