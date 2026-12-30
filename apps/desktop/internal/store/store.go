package store

import (
	"context"
	"encoding/json"
	"reflect"
	"strings"
	"sync"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/rpc"
)

// Sig wraps MyGo's NewSignalFunc with DeepEqual so structs and slices can be signals.
func Sig[T any](v T) *ui.Signal[T] {
	return ui.NewSignalFunc(v, func(a, b T) bool { return reflect.DeepEqual(a, b) })
}

type Store struct {
	caller      rpc.Caller
	callerMu    sync.RWMutex
	managed     rpc.ManagedClient
	bindCancel  context.CancelFunc
	dpopKey     *rpc.DPoPKey
	dpopOnce    sync.Once
	stepUpRetry func()
	LocalSocket string

	Mobile             *MobileUIState
	MR                 *MRUIState
	Code               *CodeUIState
	Settings           *SettingsUIState
	TV                 *TaskViewUI
	DetailTab          *ui.Signal[string]
	OverviewFilter     *ui.Signal[string]
	LaunchMobileOn     *ui.Signal[bool]
	LaunchMobilePlat   *ui.Signal[string]
	LaunchMobileAssert *ui.Signal[string]
	LaunchProtected    *ui.Signal[string]

	poster func(func())

	Connected  *ui.Signal[bool]
	ActiveTab  *ui.Signal[string]
	SelectedID *ui.Signal[string]
	Overview   *ui.Signal[model.Overview]
	Ledger     *ui.Signal[model.Mission]
	Resources  *ui.Signal[model.Resources]
	DiffFiles  *ui.Signal[[]model.DiffFile]
	DiffSelIdx *ui.Signal[int]
	DiffLayout *ui.Signal[string]
	StreamText *ui.Signal[string]
	Gates      *ui.Signal[[]model.Gate]

	// Launch form
	LaunchGoal   *ui.Signal[string]
	LaunchCwd    *ui.Signal[string]
	LaunchVerify *ui.Signal[string]
	LaunchMode   *ui.Signal[string]
	LaunchIso    *ui.Signal[string]
	LaunchAuto   *ui.Signal[string]
	LaunchDriver *ui.Signal[string]
	LaunchAcpCmd *ui.Signal[string]
	LaunchBusy   *ui.Signal[bool]

	// Steer
	SteerText *ui.Signal[string]
	SteerMode *ui.Signal[string]

	// Omni modal
	OmniOpen      *ui.Signal[bool]
	OmniGoal      *ui.Signal[string]
	OmniMode      *ui.Signal[string]
	OmniWarroom   *ui.Signal[bool]
	WarroomOpened *ui.Signal[string] // last taskId for which warroom layout was requested

	PoolPath *ui.Signal[string]

	Notice     *ui.Signal[string]
	NoticeTone *ui.Signal[string]

	mu            sync.Mutex
	debounceTimer *time.Timer
	ledgerTimer   *time.Timer
	onPushEvent   func(ev map[string]any) // test hook
}

func New(caller rpc.Caller) *Store {
	s := &Store{
		caller: caller,
		poster: func(f func()) { f() },

		Connected:  Sig(true),
		ActiveTab:  Sig("attention"),
		SelectedID: Sig(""),
		Overview:   Sig(model.Overview{}),
		Ledger:     Sig(model.Mission{}),
		Resources:  Sig(model.Resources{}),
		DiffFiles:  Sig([]model.DiffFile{}),
		DiffSelIdx: Sig(0),
		DiffLayout: Sig("split"),
		StreamText: Sig(""),
		Gates:      Sig([]model.Gate{}),

		LaunchGoal:   Sig(""),
		LaunchCwd:    Sig(""),
		LaunchVerify: Sig(""),
		LaunchMode:   Sig("autonomy"),
		LaunchIso:    Sig("auto"),
		LaunchAuto:   Sig("A2"),
		LaunchDriver: Sig("omp-rpc"),
		LaunchAcpCmd: Sig(""),
		LaunchBusy:   Sig(false),

		SteerText: Sig(""),
		SteerMode: Sig("auto"),

		OmniOpen:      Sig(false),
		OmniGoal:      Sig(""),
		OmniMode:      Sig("autonomy"),
		OmniWarroom:   Sig(false),
		WarroomOpened: Sig(""),

		PoolPath: Sig(""),

		Notice:     Sig(""),
		NoticeTone: Sig("info"),

		DetailTab:          Sig("session"),
		OverviewFilter:     Sig("all"),
		LaunchMobileOn:     Sig(false),
		LaunchMobilePlat:   Sig("ios"),
		LaunchMobileAssert: Sig(""),
		LaunchProtected:    Sig(""),
	}
	s.caller = caller
	s.Mobile = newMobileUIState()
	s.MR = newMRUIState()
	s.Code = newCodeUIState()
	s.Settings = newSettingsUIState()
	s.TV = newTaskViewUI()
	if uc, ok := caller.(*rpc.Client); ok {
		s.LocalSocket = uc.SocketPath()
	}
	s.LocalSocket = orDefault(s.LocalSocket, defaultLocalSocket())
	return s
}

func orDefault(v, def string) string {
	if v != "" {
		return v
	}
	return def
}

func (s *Store) getCaller() rpc.Caller {
	s.callerMu.RLock()
	defer s.callerMu.RUnlock()
	return s.caller
}

func (s *Store) callWithTimeout(method string, params any, out any, d time.Duration) error {
	c := s.getCaller()
	if tc, ok := c.(interface {
		CallTimeout(string, any, any, time.Duration) error
	}); ok {
		return tc.CallTimeout(method, params, out, d)
	}
	return c.Call(method, params, out)
}

func (s *Store) getManaged() rpc.ManagedClient {
	s.callerMu.RLock()
	defer s.callerMu.RUnlock()
	return s.managed
}

// SetPoster sets the main-thread dispatcher (e.g. ui.Context.Post). Safe to call once at view mount.
func (s *Store) SetPoster(p func(func())) {
	if p != nil {
		s.mu.Lock()
		s.poster = p
		s.mu.Unlock()
	}
}

func (s *Store) onUI(f func()) {
	s.mu.Lock()
	p := s.poster
	s.mu.Unlock()
	if p != nil {
		p(f)
	} else {
		f()
	}
}

func (s *Store) setNotice(msg, tone string) {
	s.onUI(func() {
		s.Notice.Set(msg)
		s.NoticeTone.Set(tone)
	})
}

// BindClient wires push handlers, status and reconnect refresh on a real rpc.Client (local UDS).
func (s *Store) BindClient(ctx context.Context, c *rpc.Client) {
	s.LocalSocket = orDefault(s.LocalSocket, c.SocketPath())
	s.connectManagedWithCtx(ctx, c)
}

func (s *Store) connectManaged(c rpc.ManagedClient) {
	ctx, cancel := context.WithCancel(context.Background())
	s.callerMu.Lock()
	oldCancel := s.bindCancel
	s.bindCancel = cancel
	s.callerMu.Unlock()
	if oldCancel != nil {
		oldCancel()
	}
	s.connectManagedWithCtx(ctx, c)
}

func (s *Store) connectManagedWithCtx(ctx context.Context, m rpc.ManagedClient) {
	s.callerMu.Lock()
	oldManaged := s.managed
	s.caller = m
	s.managed = m
	s.callerMu.Unlock()

	if oldManaged != nil && oldManaged != m {
		oldManaged.Close()
	}

	m.SetHandlers(
		func(connected bool) {
			if s.getManaged() != m {
				return
			}
			s.onUI(func() { s.Connected.Set(connected) })
		},
		func(ch string, data json.RawMessage) {
			s.handlePush(ch, data)
		},
		func() {
			if s.getManaged() != m {
				return
			}
			s.subscribeStreams()
			s.RefreshOverview()
			s.RefreshLedger()
		},
	)
	m.StartLifecycle(ctx)
	s.RefreshOverview()
	go func() {
		time.Sleep(150 * time.Millisecond)
		s.subscribeStreams()
	}()
}

func (s *Store) subscribeStreams() {
	_ = s.getCaller().Call("bridge.subscribe", map[string]any{
		"channel": "wb_domain_events", "subscriptionId": "wb_domain_events",
		"method": "events.subscribe", "params": map[string]any{"channel": "wb_domain_events"}, "afterSeq": 0,
	}, nil)
	_ = s.getCaller().Call("live.subscribe", map[string]any{"channel": "wb_hub_push", "topic": "*"}, nil)
}

func (s *Store) handlePush(channel string, raw json.RawMessage) {
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		return
	}
	s.onUI(func() {
		if channel == "wb_domain_events" {
			if f := s.onPushEvent; f != nil {
				f(m)
			}
			tid, _ := m["taskId"].(string)
			s.scheduleRefreshNow(tid)
			return
		}
		if channel == "wb_hub_push" {
			topic, _ := m["_topic"].(string)
			if strings.HasPrefix(topic, "task_stream:") {
				tid := strings.TrimPrefix(topic, "task_stream:")
				kind, _ := m["kind"].(string)
				if tid == s.SelectedID.Get() && kind == "text_delta" {
					txt, _ := m["text"].(string)
					if txt != "" {
						s.StreamText.Set(s.StreamText.Get() + txt)
					}
				}
			}
		}
	})
}

// scheduleRefresh coalesces bursty push notifications; safe to call from any goroutine.
func (s *Store) scheduleRefresh(taskID string) {
	s.onUI(func() { s.scheduleRefreshNow(taskID) })
}

// scheduleRefreshNow runs on the UI thread; timer callbacks re-enter via onUI.
func (s *Store) scheduleRefreshNow(taskID string) {
	if s.debounceTimer == nil {
		s.debounceTimer = time.AfterFunc(220*time.Millisecond, func() {
			s.onUI(func() {
				s.debounceTimer = nil
				s.RefreshOverview()
			})
		})
	}
	if taskID != "" && taskID == s.SelectedID.Get() {
		if s.ledgerTimer != nil {
			s.ledgerTimer.Stop()
		}
		s.ledgerTimer = time.AfterFunc(250*time.Millisecond, func() {
			s.onUI(func() {
				s.ledgerTimer = nil
				s.RefreshLedger()
			})
		})
	}
}

func (s *Store) SetTab(tab string) {
	switch tab {
	case "detail":
		tab = "task"
	case "overview", "attention":
		tab = "board"
	}
	s.onUI(func() {
		s.ActiveTab.Set(tab)
		switch tab {
		case "task":
			s.RefreshOverview()
			if tid := s.SelectedID.Get(); tid != "" {
				s.RefreshLedger()
				s.LoadDiffFor(tid)
				s.LoadMobileRunsFor(tid)
			}
		case "board":
			s.RefreshOverview()
		case "pool":
			s.RefreshResources()
			s.RefreshMobileDevices()
		case "gates":
			s.RefreshGates()
		case "mr":
			s.InitMRDefaults()
		case "code":
			if s.Code.Root.Get() == "" {
				s.OpenCodeRoot("")
			} else {
				s.LoadCodeTree(s.Code.Subdir.Get())
			}
		case "settings":
			s.PrepareDPoPKeyForUI()
			s.LoadGitLabSettings()
		}
	})
}

func (s *Store) RefreshOverview() {
	go func() {
		var ov model.Overview
		if err := s.getCaller().Call("workbench.overview", map[string]any{"limit": 100}, &ov); err != nil {
			s.setNotice("连接 Server 失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.Overview.Set(ov)
			s.Connected.Set(true)
			if s.SelectedID.Get() == "" && s.ActiveTab.Get() == "task" && len(ov.Missions) > 0 {
				pick := ov.Missions[0].ID
				for _, m := range ov.Missions {
					if m.Status == "waiting_gate" || m.Status == "running" || m.Status == "repairing" || m.Status == "verifying" {
						pick = m.ID
						break
					}
				}
				s.SelectTask(pick)
			}
		})
	}()
}

func (s *Store) RefreshGates() {
	go func() {
		var res struct {
			Gates []model.Gate `json:"gates"`
		}
		if err := s.getCaller().Call("gate.list", map[string]any{"limit": 200}, &res); err == nil {
			s.onUI(func() { s.Gates.Set(res.Gates) })
		}
	}()
}

func (s *Store) RefreshLedger() {
	s.onUI(func() {
		tid := s.SelectedID.Get()
		if tid == "" {
			return
		}
		go func() {
			var m model.Mission
			if err := s.getCaller().Call("workbench.mission", map[string]any{"taskId": tid}, &m); err != nil {
				return
			}
			s.onUI(func() {
				if s.SelectedID.Get() != tid {
					return
				}
				s.Ledger.Set(m)
			})
			s.LoadTaskTimeline(tid)
		}()
	})
}

func (s *Store) RefreshResources() {
	go func() {
		var r model.Resources
		if err := s.getCaller().Call("workbench.resources", map[string]any{}, &r); err == nil {
			s.onUI(func() { s.Resources.Set(r) })
		}
	}()
}

func (s *Store) SelectTask(taskID string) {
	s.onUI(func() {
		s.SelectedID.Set(taskID)
		s.ActiveTab.Set("task")
		s.DetailTab.Set("session")
		s.StreamText.Set("")
	})
	s.RefreshLedger()
	s.LoadTaskTimeline(taskID)
	s.LoadDiffFor(taskID)
	s.LoadMobileRunsFor(taskID)
	s.RefreshGates()
}

func splitVerify(text string) []string {
	parts := strings.FieldsFunc(text, func(r rune) bool { return r == '\n' || r == ';' || r == '\r' })
	out := make([]string, 0, len(parts))
	for _, p := range parts {
		t := strings.TrimSpace(p)
		if t != "" {
			out = append(out, t)
		}
	}
	return out
}

func (s *Store) resolveDriverKind() string {
	dk := s.LaunchDriver.Get()
	if dk == "" {
		dk = "omp-rpc"
	}
	if acpCmd := strings.TrimSpace(s.LaunchAcpCmd.Get()); acpCmd != "" {
		return "acp:" + acpCmd
	}
	return dk
}

func (s *Store) buildLaunchParams(goal, mode, cwd, iso, prof string) map[string]any {
	if mode == "" || mode == "auto" {
		mode = "autonomy"
	}
	p := map[string]any{
		"goal": goal, "mode": mode,
		"driverKind": s.resolveDriverKind(), "isolationMode": iso, "autonomyProfile": prof,
		"idempotencyKey": "mygo-" + time.Now().Format("20060102150405.000"),
	}
	if cwd != "" {
		p["cwd"] = cwd
	}
	vc := splitVerify(s.LaunchVerify.Get())
	if len(vc) > 0 {
		p["verifyCommands"] = vc
	}
	if pr := strings.TrimSpace(s.LaunchProtected.Get()); pr != "" {
		p["protectedPaths"] = splitVerify(pr)
	}
	if s.LaunchMobileOn.Get() {
		plat := s.LaunchMobilePlat.Get()
		if plat == "" {
			plat = "ios"
		}
		p["mobile"] = map[string]any{
			"platform": plat,
			"steps":    buildMobileStepsFromText(s.LaunchMobileAssert.Get(), ""),
		}
	}
	return p
}

func (s *Store) LaunchFromForm() {
	goal := strings.TrimSpace(s.LaunchGoal.Get())
	if goal == "" {
		s.setNotice("请先输入任务目标（Goal）", "bad")
		return
	}
	if s.LaunchBusy.Get() {
		return
	}
	iso := s.LaunchIso.Get()
	if iso == "" {
		iso = "auto"
	}
	prof := s.LaunchAuto.Get()
	if prof == "" {
		prof = "A2"
	}
	params := s.buildLaunchParams(goal, s.LaunchMode.Get(), strings.TrimSpace(s.LaunchCwd.Get()), iso, prof)

	s.LaunchBusy.Set(true)
	go func() {
		defer s.onUI(func() { s.LaunchBusy.Set(false) })
		var res model.LaunchResult
		if err := s.getCaller().Call("workbench.launch", params, &res); err != nil {
			s.setNotice("发起失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.SelectedID.Set(res.TaskID)
			s.ActiveTab.Set("task")
			s.DetailTab.Set("session")
			if s.TV != nil {
				s.TV.ComposerOpen.Set(false)
			}
			s.LaunchGoal.Set("")
			s.Notice.Set("任务已启动：" + res.TaskID + "（进入 Super-agent 自主验收闭环）")
			s.NoticeTone.Set("ok")
		})
		s.RefreshLedger()
		s.RefreshOverview()
	}()
}

func (s *Store) LaunchOmni() {
	goal := strings.TrimSpace(s.OmniGoal.Get())
	if goal == "" {
		s.setNotice("Omni：请填写任务目标后再发起", "bad")
		return
	}
	mode := s.OmniMode.Get()
	if mode == "" {
		mode = "autonomy"
	}
	cwd := strings.TrimSpace(s.LaunchCwd.Get())
	iso := s.LaunchIso.Get()
	if iso == "" {
		iso = "auto"
	}
	params := s.buildLaunchParams(goal, mode, cwd, iso, "A2")
	wantWarroom := s.OmniWarroom.Get()

	go func() {
		var res model.LaunchResult
		if err := s.getCaller().Call("workbench.launch", params, &res); err != nil {
			s.setNotice("Omni 发起失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.OmniOpen.Set(false)
			s.OmniGoal.Set("")
			s.SelectedID.Set(res.TaskID)
			s.ActiveTab.Set("task")
			s.Notice.Set("Omni 已派发 Super-agent 任务 " + res.TaskID)
			s.NoticeTone.Set("ok")
			if wantWarroom {
				s.WarroomOpened.Set(res.TaskID)
				s.Notice.Set("已派发 " + res.TaskID + "；可在终端执行 wb omni-warroom " + res.TaskID + " 一键开 Tern 作战室")
			}
		})
		s.RefreshLedger()
		s.RefreshOverview()
	}()
}

func (s *Store) OpenOmni() {
	s.onUI(func() { s.OmniOpen.Set(true) })
}

func (s *Store) CloseOmni() {
	s.onUI(func() { s.OmniOpen.Set(false) })
}

func (s *Store) SubmitSteer() {
	tid := s.SelectedID.Get()
	text := strings.TrimSpace(s.SteerText.Get())
	if tid == "" || text == "" {
		s.setNotice("插话前请先选择任务并填写内容", "warn")
		return
	}
	mode := s.SteerMode.Get()
	if mode == "" {
		mode = "auto"
	}
	go func() {
		var res map[string]any
		if err := s.getCaller().Call("prompt.submit", map[string]any{"taskId": tid, "text": text, "mode": mode}, &res); err != nil {
			s.setNotice("插话失败: "+err.Error(), "bad")
			return
		}
		st, _ := res["status"].(string)
		s.onUI(func() {
			s.SteerText.Set("")
			s.Notice.Set("插话已送达 Core 仲裁（" + st + "）")
			s.NoticeTone.Set("ok")
		})
		s.RefreshLedger()
	}()
}

func (s *Store) ResolveGate(gateID, choice, digest string, revision int64) {
	p := map[string]any{"gateId": gateID, "choice": choice}
	if digest != "" {
		p["actionDigest"] = digest
	}
	if revision > 0 {
		p["expectedRevision"] = revision
	}
	go func() {
		var res map[string]any
		if err := s.getCaller().Call("gate.resolve", p, &res); err != nil {
			msg := err.Error()
			if strings.Contains(msg, "step_up_required") || strings.Contains(msg, "step-up") {
				s.setStepUpPending(func() { s.ResolveGate(gateID, choice, digest, revision) })
				s.setNotice("远程高危门禁需 TOTP 二次提权，请在弹窗中输入 6 位验证码", "warn")
				return
			}
			s.setNotice("门禁裁决失败: "+msg, "bad")
			return
		}
		s.setNotice("门禁已批准/裁决（"+choice+"）", "ok")
		s.RefreshOverview()
		s.RefreshLedger()
		s.RefreshGates()
	}()
}

func (s *Store) CancelTask(taskID string) {
	if taskID == "" {
		return
	}
	go func() {
		if err := s.getCaller().Call("task.cancel", map[string]any{"taskId": taskID}, nil); err != nil {
			s.setNotice("取消失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("已请求取消任务", "info")
		s.RefreshOverview()
		s.RefreshLedger()
	}()
}

func (s *Store) SwitchHarness(target string) {
	tid := s.SelectedID.Get()
	if tid == "" {
		return
	}
	go func() {
		var res map[string]any
		if err := s.getCaller().Call("thread.switchDriver", map[string]any{"taskId": tid, "targetDriverKind": target}, &res); err != nil {
			s.setNotice("Harness 切换失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("已切换到 "+target+" 并交接上下文胶囊", "ok")
		s.RefreshLedger()
	}()
}

func (s *Store) LoadDiff() {
	s.onUI(func() { s.LoadDiffFor(s.SelectedID.Get()) })
}

func (s *Store) LoadDiffFor(taskID string) {
	s.onUI(func() {
		p := map[string]any{}
		if taskID != "" {
			p["taskId"] = taskID
		} else if c := strings.TrimSpace(s.LaunchCwd.Get()); c != "" {
			p["cwd"] = c
		} else {
			return
		}
		go s.fetchDiff(p)
	})
}

func (s *Store) fetchDiff(p map[string]any) {
	var res struct {
		Files []model.DiffFile `json:"files"`
	}
	if err := s.getCaller().Call("repo.diff", p, &res); err != nil {
		s.setNotice("加载 Diff 失败: "+err.Error(), "bad")
		return
	}
	s.onUI(func() {
		s.DiffFiles.Set(res.Files)
		if s.DiffSelIdx.Get() >= len(res.Files) {
			s.DiffSelIdx.Set(0)
		}
	})
}

func (s *Store) OpenDiffForTask(taskID string) {
	s.onUI(func() {
		if taskID != "" {
			s.SelectedID.Set(taskID)
		}
		s.ActiveTab.Set("diff")
		s.LoadDiffFor(taskID)
	})
}

func (s *Store) ImportPool() {
	p := strings.TrimSpace(s.PoolPath.Get())
	if p == "" {
		s.setNotice("请输入要导入的本地目录路径（如 /Users/you/Git/FutuClient1）", "warn")
		return
	}
	go func() {
		if err := s.getCaller().Call("pool.import", map[string]any{"paths": []string{p}}, nil); err != nil {
			s.setNotice("导入目录池失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("已导入目录池槽位", "ok")
		s.RefreshResources()
	}()
}
