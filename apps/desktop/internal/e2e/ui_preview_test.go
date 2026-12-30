package e2e

import (
	"bytes"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/views"
)

type previewCaller struct{}

func (previewCaller) Call(method string, params any, out any) error { return nil }

func makeMockPhonePNG() []byte {
	img := image.NewRGBA(image.Rect(0, 0, 390, 844))
	// iOS-ish background
	for y := 0; y < 844; y++ {
		for x := 0; x < 390; x++ {
			img.Set(x, y, color.RGBA{244, 246, 250, 255})
		}
	}
	fill := func(x0, y0, x1, y1 int, c color.RGBA) {
		for y := y0; y < y1 && y < 844; y++ {
			for x := x0; x < x1 && x < 390; x++ {
				if x >= 0 && y >= 0 {
					img.Set(x, y, c)
				}
			}
		}
	}
	fill(0, 0, 390, 54, color.RGBA{255, 255, 255, 255})     // status bar
	fill(20, 70, 370, 120, color.RGBA{20, 22, 28, 255})     // nav bar
	fill(16, 138, 374, 270, color.RGBA{255, 255, 255, 255}) // card
	fill(32, 156, 210, 168, color.RGBA{60, 70, 90, 255})
	fill(32, 180, 330, 192, color.RGBA{160, 168, 180, 255})
	fill(32, 204, 290, 214, color.RGBA{160, 168, 180, 255})
	fill(16, 286, 374, 360, color.RGBA{79, 209, 181, 255}) // primary button mint
	fill(140, 318, 250, 330, color.RGBA{10, 50, 40, 255})
	for i := 0; i < 4; i++ {
		y := 380 + i*82
		fill(16, y, 374, y+70, color.RGBA{255, 255, 255, 255})
		fill(32, y+26, 180, y+40, color.RGBA{80, 90, 110, 255})
	}
	var buf bytes.Buffer
	_ = png.Encode(&buf, img)
	return buf.Bytes()
}

func TestRenderOffscreenPreviews(t *testing.T) {
	outDir := os.Getenv("WB_UI_PREVIEW_DIR")
	if outDir == "" {
		t.Skip("set WB_UI_PREVIEW_DIR to render offscreen UI screenshots")
	}
	os.MkdirAll(outDir, 0o755)

	st := store.New(previewCaller{})
	st.Settings.DPoPJWK.Set(`{"crv":"Ed25519","kty":"OKP","x":"8vK9m2PqR7tL4wN6yB1cX3zV5bN8mQ2wE4rT6yU0iO"}`)
	st.Settings.DPoPThumbprint.Set("p7rT9xK2mQ8wN4vB6cL1yH5dF0gJ3sA9zX2cV5bN8mQ")
	st.Settings.MintStatus.Set("已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框），可直接连接远程服务器。")
	st.Settings.EndpointText.Set("本地 UDS · ~/.workbench/wb.sock")
	st.Notice.Set("任务已同步 · 全部后端能力由 Rust wb-server 提供")

	tid1 := "task_a1208bc911"
	tid2 := "task_9f3a1c20e8"
	tid3 := "task_4b82d991f0"
	gate1 := model.Gate{
		ID: "gate_1", TaskID: &tid2, Kind: "permission", Status: "open", Title: "允许执行 git push origin main？",
		Summary: "推送到远端仓库属于外部可见动作，需要人工裁决", RiskClass: "high", ActionDigest: "sha256:8f2c91ab04d3e6",
		Choices: []model.GateChoice{{ID: "allow_once", Label: "批准一次"}, {ID: "reject_once", Label: "拒绝"}}, Revision: 1,
	}

	ov := model.Overview{Stats: model.OverviewStats{ActiveTasks: 2, OpenGates: 1, DoneTasks: 4, FailedTasks: 1}}
	ov.OpenGates = []model.Gate{gate1}
	ov.Missions = []model.TaskSummary{
		{ID: tid2, Title: "修复结算页并发扣减与订单幂等单测", Objective: "修复订单并发扣减", Status: "waiting_gate", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/FutuClient2"},
		{ID: tid3, Title: "KMP 卡片滑动偶发 AutoLayout 约束冲突定位", Objective: "定位滑动约束冲突", Status: "stagnated", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 3, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/FutuClient1"},
		{ID: tid1, Title: "接入 GitLab Draft MR 自动汇总变更摘要与风险标注", Objective: "在 GitLab 模块新增 MR 描述自动生成，附带完整 Rust 单元测试", Status: "repairing", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
		{ID: "task_c77e01ab23", Title: "Android 列表 Paging3 预加载偏移修正", Objective: "修正偏移", Status: "verifying", DriverKind: "acp-v1", Mode: "autonomy", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/AndroidClient"},
		{ID: "task_1f44de88c2", Title: "重构搜索 Filter DSL 解析器并补模糊匹配用例", Objective: "重构 DSL", Status: "done", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
		{ID: "task_9900aa12bb", Title: "清理遗留桥接层废弃环境变量", Objective: "清理", Status: "done", DriverKind: "omp-rpc", Mode: "session", Attempt: 1, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
		{ID: "task_77aa01bc22", Title: "统一桌面端快捷键与窗口标题命名", Objective: "统一命名", Status: "done", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 1, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
		{ID: "task_55ee20cc11", Title: "修正 CLI doctor 输出字段命名不一致", Objective: "修正字段", Status: "failed", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 4, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
	}
	st.Overview.Set(ov)
	st.Gates.Set([]model.Gate{gate1})

	missionFor := func(status string) model.Mission {
		return model.Mission{
			Mode: "autonomy",
			Task: model.TaskRecord{
				ID: tid1, Title: "接入 GitLab Draft MR 自动汇总变更摘要与风险标注",
				Objective: "在 wb-server 的 GitLab 模块新增 MR 描述自动生成，包含变更文件统计与潜在风险点提示，附带完整 Rust 单元测试。",
				Status:    status, DriverKind: "omp-rpc", AutonomyProfile: "A2", EffectiveCWD: "/Users/tbd/Git/Workbench", IsolationMode: "worktree",
				VerifyCommands: []string{"cargo test -p wb-server gitlab"}, ProtectedPaths: []string{"verify.sh"},
				Attempt: 2, MaxAttempts: 4,
			},
			SteerQueue: model.SteerQueue{QueuedCount: 1, TurnInFlight: true},
			Plan: []model.PlanStep{
				{Title: "梳理 gitlab.rs 请求与响应结构", Status: "done"},
				{Title: "实现 MR 描述生成与模板渲染", Status: "done"},
				{Title: "修复 patch 多行上下文截断边界", Status: "running"},
				{Title: "补全单元测试并通过独立验收", Status: "pending"},
			},
			Verifications: []model.Verification{
				{Attempt: 2, Status: "passed", TreeHash: "a91bc34d09e8123f", Verification: model.VerificationInner{Status: "passed", Summary: "cargo test 48 个测试全部通过"}},
				{Attempt: 1, Status: "failed", TreeHash: "71c0d298af3341b2", Verification: model.VerificationInner{Status: "failed", Summary: "patch_expand 多 hunk 偏移断言失败"}},
			},
			Hypotheses: []model.Hypothesis{
				{Statement: "第 2 轮 patch 展开采用累积偏移可修复多 hunk 错位", Status: "supported", Evidence: "已通过 18 组多行注释与空行边界单测，以及 Core cargo test 全量验收。"},
				{Statement: "第 1 轮直接使用原始 hunk 起始行号偏移计算可行", Status: "rejected", Evidence: "Core 独立验收失败：第 2 段 hunk 因前文净增行数未累积导致偏移 3 行（line 42 != 39）。"},
				{Statement: "直接使用 git diff 原始输出拼接即可满足交付", Status: "proposed", Evidence: "Agent 首轮提出的实现思路，待 Core 独立验收验证。"},
			},
			Decisions: []model.Decision{
				{Title: "改用累积偏移替代原始 hunk 行号", Rationale: "unified diff 各 hunk 之间行号存在净增减，必须累积前序块差值。"},
			},
		}
	}
	st.Ledger.Set(missionFor("repairing"))
	st.TV.Timeline.Set([]model.TimelineItem{
		{Kind: "agent", Title: "Agent", Text: "已完成 `gitlab.rs` 中的 `expand_patch` 初版与 MR 描述模板：\n- 支持按文件统计增删行数\n- 自动提取风险关键词（权限、并发、支付）\n\n现在运行本地测试验证边界条件。"},
		{Kind: "tool", Title: "bash", Text: "cargo test -p wb-server gitlab  ·  exit 1"},
		{Kind: "tool_err", Title: "bash 测试报错", Text: "thread expand_patch_multi_hunk panicked: assertion failed (42 != 39)", Tone: "bad", Icon: "alert"},
		{Kind: "user", Title: "你补充的指令", Text: "注意：多个 hunk 之间的偏移要按前面的净增行数累积，不要只用单 hunk 头行号。"},
		{Kind: "agent", Title: "Agent", Text: "收到。已改为按前序 hunk 净增行数做**累积偏移**，并补充了 3 个多 hunk 连续块测试用例，正在重跑验证。"},
	})

	shotPNG := makeMockPhonePNG()
	st.Mobile.Runs.Set([]model.MobileRun{{
		ID: "mob_1", TaskID: tid1, Platform: "ios", DeviceID: "iPhone 17 Pro · B7A4", Status: "passed",
		Summary: "移动端验证通过：7 个步骤全部成功，2 张截图证据",
		Steps: []model.MobileStepResult{
			{Action: "build", Label: "xcodebuild build", Status: "passed"},
			{Action: "install", Label: "Trade.app", Status: "passed"},
			{Action: "launch", Label: "com.trade.app", Status: "passed"},
			{Action: "tap_text", Label: "立即结算", Status: "passed"},
			{Action: "assert_text", Label: "扣减成功", Status: "passed"},
		},
		Screenshots: []string{"/artifacts/mob_1/after1.png", "/artifacts/mob_1/after2.png"},
	}})
	st.Mobile.ShotPath.Set("/artifacts/mob_1/after1.png")
	if bm, err := ui.DecodeBitmapScaled(shotPNG, 1200); err == nil {
		st.Mobile.ShotBitmap.Set(bm)
	}

	st.DiffFiles.Set([]model.DiffFile{
		{Path: "native/crates/wb-server/src/gitlab.rs", Status: "modified", Additions: 18, Deletions: 6,
			OldContent: "pub fn expand_patch(patch: &str) -> (String, String) {\n    let mut old = String::new();\n    for line in patch.lines() {\n        if line.starts_with('+') { old.push_str(line); }\n    }\n    (old, String::new())\n}",
			NewContent: "pub fn expand_patch(patch: &str) -> (String, String, usize, usize) {\n    let mut old = String::new();\n    let mut adds = 0usize;\n    for line in patch.lines() {\n        if line.starts_with('+') {\n            adds += 1;\n        } else {\n            old.push_str(line);\n        }\n    }\n    (old, String::new(), adds, 0)\n}"},
		{Path: "apps/desktop/internal/views/detail.go", Status: "modified", Additions: 24, Deletions: 4,
			OldContent: "func DetailView(st *store.Store) {\n}\n", NewContent: "func TaskWorkspace(st *store.Store) {\n    renderTaskTopBar(st)\n}\n"},
		{Path: "contracts/wb-server-schemas.json", Status: "added", Additions: 42, Deletions: 0,
			OldContent: "", NewContent: "{ \"mobileVerifySpec\": {} }\n"},
	})
	st.MR.ProjectID.Set("42")
	st.MR.DraftSource.Set("feat/mr-summary")
	st.MR.DraftTarget.Set("main")
	st.MR.DraftTitle.Set("接入 MR 变更摘要自动生成")
	st.MR.Config.Set(model.GitLabConfig{BaseURL: "https://gitlab.internal.example.com", HasToken: true, TokenSource: "secrets_file_0600"})

	st.Resources.Set(model.Resources{
		PoolSlots: []model.PoolSlot{
			{ID: "slot_01", RootPath: "/Users/tbd/Git/FutuClient1", Label: "FutuClient1", State: "leased", HolderTask: &tid3},
			{ID: "slot_02", RootPath: "/Users/tbd/Git/FutuClient2", Label: "FutuClient2", State: "leased", HolderTask: &tid2},
			{ID: "slot_03", RootPath: "/Users/tbd/Git/FutuClient3", Label: "FutuClient3", State: "idle"},
		},
	})
	st.Mobile.Devices.Set([]model.MobileDevice{
		{Name: "iPhone 17 Pro", Platform: "ios", Runtime: "iOS 26.3", State: "shutdown", LeaseState: "free"},
		{Name: "iPhone 18 Pro Max", Platform: "ios", Runtime: "iOS 27.3", State: "booted", LeaseState: "free"},
		{Name: "Pixel_10_Pro_XL", Platform: "android", AvdName: "Pixel_10_Pro_XL", Runtime: "AVD", State: "shutdown", LeaseState: "free"},
	})

	st.LaunchCwd.Set("/Users/tbd/Git/FutuClient2")
	st.LaunchGoal.Set("修复自选列表滑动卡顿，补充并发单测并在 iOS 模拟器上验证无卡顿无崩溃。")

	var captured *ui.Context
	tst := ui.NewTester(func() {
		if captured == nil {
			captured = ui.Current()
		}
		views.Shell(st)()
	}, 1440, 920)
	defer tst.Close()
	st.SetPoster(func(f func()) { captured.Post(f) })
	st.Connected.Set(true)
	st.SelectedID.Set(tid1)
	st.ActiveTab.Set("task")
	st.DetailTab.Set("session")

	render := func(name string) {
		tst.Advance(700 * time.Millisecond)
		tst.Frame()
		tst.Advance(250 * time.Millisecond)
		tst.Frame()
		img := tst.Image()
		f, err := os.Create(filepath.Join(outDir, name+".png"))
		if err != nil {
			t.Fatal(err)
		}
		defer f.Close()
		if err := png.Encode(f, img); err != nil {
			t.Fatal(err)
		}
	}

	type shot struct {
		file string
		fn   func()
	}
	screens := []shot{
		{"01_task_session", func() {}},
		{"02_task_gate", func() {
			m := missionFor("waiting_gate")
			m.Task.Title = "修复结算页并发扣减与订单幂等单测"
			m.OpenGates = []model.Gate{gate1}
			st.Ledger.Set(m)
		}},
		{"03_task_changes", func() {
			st.Ledger.Set(missionFor("running"))
			st.DetailTab.Set("changes")
		}},
		{"04_task_verify", func() { st.DetailTab.Set("verify") }},
		{"05_task_context", func() {
			st.Ledger.Set(missionFor("done"))
			st.DetailTab.Set("context")
			st.TV.CtxSubTab.Set("hypotheses")
		}},
		{"06_capsule_preview", func() {
			st.TV.CtxSubTab.Set("capsule")
			st.TV.CapsuleMeta.Set("估算 1,840 tokens · 省略 23 条早期历史")
			st.TV.CapsuleMD.Set("## 任务目标与契约\n在 GitLab 模块新增 MR 变更摘要与风险标注。\n\n## 已完成进展\n- 已完成 `expand_patch` 多 hunk 修复并通过 48 个测试\n\n## 已证伪方案（禁止重走）\n- 使用原始 hunk 起始行号直接偏移（会导致多段偏移累积错位）")
		}},
		{"07_composer_modal", func() { st.TV.ComposerOpen.Set(true) }},
		{"08_board", func() {
			st.TV.ComposerOpen.Set(false)
			st.ActiveTab.Set("board")
		}},
		{"09_resources", func() {
			st.ActiveTab.Set("pool")
			st.TV.PoolSubTab.Set("pool")
		}},
		{"10_settings", func() {
			st.ActiveTab.Set("settings")
			st.Settings.GitLabStatus.Set("当前状态：baseUrl=https://gitlab.internal.example.com，已配置 Token=true")
		}},
		{"11_toast_and_motion", func() {
			st.ActiveTab.Set("task")
			st.DetailTab.Set("session")
			st.Ledger.Set(missionFor("repairing"))
			st.SteerText.Set("")
			st.NoticeTone.Set("ok")
			st.Notice.Set("插话已送达 Core 仲裁（steer）")
		}},
	}
	for _, sc := range screens {
		sc.fn()
		render(sc.file)
	}
	t.Log("rendered", len(screens), "task-first screenshots to", outDir)
}

func strPtr(s string) *string { return &s }
