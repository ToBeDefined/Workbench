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
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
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
	// Pre-populate DPoP display strings so settings view doesn't touch user home in previews
	st.Settings.DPoPJWK.Set(`{"crv":"Ed25519","kty":"OKP","x":"8vK9m2PqR7tL4wN6yB1cX3zV5bN8mQ2wE4rT6yU0iO"}`)
	st.Settings.DPoPThumbprint.Set("p7rT9xK2mQ8wN4vB6cL1yH5dF0gJ3sA9zX2cV5bN8mQ")
	st.Settings.MintStatus.Set("已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框），请复制保存。")

	st.Overview.Set(model.Overview{
		Stats: model.OverviewStats{ActiveTasks: 3, OpenGates: 2, DoneTasks: 12, FailedTasks: 1, AttentionCount: 2},
	})
	st.Overview.Set(func() model.Overview {
		ov := st.Overview.Get()
		ov.Attention.Items = []model.AttentionItem{
			{
				ID: "a1", Kind: "permission", Severity: "high", Title: "允许执行 git push origin main？", Summary: "风险等级 high · 推送到远端仓库属于外部可见动作，需要人工裁决 · 动作指纹 sha256:8f2c91ab04d3",
				GateID: "gate_1", TaskID: "task_9f3a1c20e8", ActionDigest: "sha256:8f2c91ab04d3e6b7c1", Revision: 1, RiskClass: "high",
				Choices: []model.GateChoice{{ID: "allow_once", Label: "批准一次"}, {ID: "allow_session", Label: "本任务内允许同类低风险操作"}, {ID: "reject_once", Label: "拒绝"}},
			},
			{
				ID: "a2", Kind: "stagnation", Severity: "high", Title: "自动修复陷入语义停滞", Summary: "连续多轮出现相同失败特征（AssertionError: expected state=42 got 21），已暂停自动重试以免空耗 token。最近证伪原因：状态管理闭包捕获了旧实例引用。",
				GateID: "gate_2", TaskID: "task_4b82d991f0", ActionDigest: "sha256:31c0a92b7e11d4f8", Revision: 1, RiskClass: "medium",
				Choices: []model.GateChoice{{ID: "retry_new_direction", Label: "换方向继续自修复"}, {ID: "abort", Label: "终止任务"}},
			},
		}
		ov.Missions = []model.TaskSummary{
			{ID: "task_9f3a1c20e8", Title: "修复结算页并发扣减并补齐订单幂等单测", Status: "waiting_gate", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/FutuClient2"},
			{ID: "task_4b82d991f0", Title: "KMP iOS 卡片滑动偶发 AutoLayout 约束冲突定位与修复", Status: "stagnated", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 3, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/FutuClient1"},
			{ID: "task_a1208bc911", Title: "接入 GitLab Draft MR 自动汇总变更摘要与风险标注", Status: "running", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 1, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
			{ID: "task_c77e01ab23", Title: "Android 列表 Paging3 预加载偏移修正", Status: "verifying", DriverKind: "acp-v1", Mode: "workflow", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/AndroidClient"},
			{ID: "task_1f44de88c2", Title: "重构通用搜索 Filter DSL 解析器并补充模糊匹配用例", Status: "done", DriverKind: "omp-rpc", Mode: "autonomy", Attempt: 2, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
			{ID: "task_9900aa12bb", Title: "清理遗留桥接层无用环境变量与废弃脚本入口", Status: "done", DriverKind: "omp-rpc", Mode: "session", Attempt: 1, MaxAttempts: 4, EffectiveCWD: "/Users/tbd/Git/Workbench"},
		}
		return ov
	}())

	st.Ledger.Set(model.Mission{
		Mode: "autonomy",
		Task: model.TaskRecord{
			ID: "task_a1208bc911", Title: "接入 GitLab Draft MR 自动汇总变更摘要与风险标注", Objective: "在 wb-server 的 GitLab 模块中新增 MR 描述自动生成，包含变更文件统计与潜在风险点提示，附带完整 Rust 单元测试。",
			Status: "repairing", DriverKind: "omp-rpc", AutonomyProfile: "A2", EffectiveCWD: "/Users/tbd/Git/Workbench", IsolationMode: "worktree",
			Attempt: 2, MaxAttempts: 4,
		},
		SteerQueue: model.SteerQueue{QueuedCount: 1, TurnInFlight: true},
		Plan: []model.PlanStep{
			{ID: "wu0", Title: "理解与设计：梳理 gitlab.rs 请求与响应结构", Status: "done"},
			{ID: "wu1", Title: "代码实现：实现 MR 描述生成与模板渲染", Status: "done"},
			{ID: "wu2", Title: "失败分诊：修复 patch 多行上下文截断边界", Status: "running"},
			{ID: "wu3", Title: "独立验证与交付：cargo test 全量通过", Status: "pending"},
		},
		Hypotheses: []model.Hypothesis{
			{Statement: "第 2 轮 patch 展开上下文截断修复可达成目标", Status: "supported", Evidence: "本地 patch 解析函数已通过 18 组多行注释与空行边界单测。"},
			{Statement: "第 1 轮直接使用原始 hunk 行号偏移计算目标文本可行", Status: "rejected", Evidence: "独立验收失败：多 hunk 文件中第 2 段偏移叠加导致行错位（AssertionError: line 42 != 39）。"},
			{Statement: "第 1 轮实现方案可满足目标并通过独立验收", Status: "proposed", Evidence: "首轮 agent 报告实现完成并请求进入独立验证阶段。"},
		},
		Verifications: []model.Verification{
			{ID: "v2", Attempt: 2, Status: "passed", TreeHash: "a91bc34d09e8123f", Verification: model.VerificationInner{Status: "passed", Summary: "cargo test 全部 48 个测试通过（exit=0）"}},
			{ID: "v1", Attempt: 1, Status: "failed", TreeHash: "71c0d298af3341b2", Verification: model.VerificationInner{Status: "failed", Summary: "patch_expand 多 hunk 偏移断言失败（line 42 != 39）"}},
		},
		Decisions: []model.Decision{
			{Title: "改用上下文累积偏移替代原始 hunk 偏移", Rationale: "Git unified diff hunk 头仅描述起始行，连续块之间行数变化需累积计算才准确。"},
		},
	})

	shotPNG := makeMockPhonePNG()
	st.Mobile.Runs.Set([]model.MobileRun{{
		ID: "mob_1", TaskID: "task_a1208bc911", Platform: "ios", DeviceID: "B7A4-UDID-TEST", Status: "failed", Summary: "步骤 3（assert_text）未通过：超时未找到预期文本「扣减成功」，已自动还原现场截图。",
		Steps: []model.MobileStepResult{
			{Index: 0, Action: "build", Label: "xcodebuild build", Status: "passed", Detail: "构建成功", DurationMS: 14200},
			{Index: 1, Action: "install", Label: "Trade.app", Status: "passed", Detail: "simctl install 成功", DurationMS: 820},
			{Index: 2, Action: "assert_text", Label: "扣减成功", Status: "failed", Detail: "超时未找到预期文本", DurationMS: 8000},
		},
		Screenshots: []string{"/artifacts/mob_1/step01-before.png", "/artifacts/mob_1/failure-step3.png"},
	}})
	st.Mobile.ShotPath.Set("/artifacts/mob_1/failure-step3.png")
	if bm, err := ui.DecodeBitmapScaled(shotPNG, 1200); err == nil {
		st.Mobile.ShotBitmap.Set(bm)
	}
	st.Mobile.AllRecentRuns.Set(st.Mobile.Runs.Get())
	st.Mobile.Devices.Set([]model.MobileDevice{
		{Name: "iPhone 17 Pro", Platform: "ios", Runtime: "iOS 26.3", State: "shutdown", LeaseKey: "ios:UDID1", LeaseState: "free"},
		{Name: "iPhone 18 Pro Max", Platform: "ios", Runtime: "iOS 27.3", State: "booted", LeaseKey: "ios:UDID2", LeaseState: "free"},
		{Name: "emulator-5588", Platform: "android", Runtime: "ADB device", State: "booted", LeaseKey: "android:emulator-5588", LeaseState: "leased", HolderTaskID: strPtr("task_a1208bc911")},
		{Name: "Pixel_10_Pro_XL", Platform: "android", AvdName: "Pixel_10_Pro_XL", Runtime: "AVD", State: "shutdown", LeaseKey: "android-avd:Pixel", LeaseState: "free"},
	})

	st.DiffFiles.Set([]model.DiffFile{
		{Path: "native/crates/wb-server/src/gitlab.rs", Status: "modified", Additions: 18, Deletions: 6,
			OldContent: "pub fn expand_patch(patch: &str) -> (String, String) {\n    let mut old = String::new();\n    for line in patch.lines() {\n        if line.starts_with('+') { old.push_str(line); }\n    }\n    (old, String::new())\n}",
			NewContent: "pub fn expand_patch(patch: &str) -> (String, String, usize, usize) {\n    let mut old = String::new();\n    let mut adds = 0usize;\n    for line in patch.lines() {\n        if line.starts_with('+') {\n            adds += 1;\n        } else {\n            old.push_str(line);\n        }\n    }\n    (old, String::new(), adds, 0)\n}"},
		{Path: "apps/desktop/internal/views/mr.go", Status: "added", Additions: 64, Deletions: 0,
			OldContent: "", NewContent: "package views\n\nfunc MRView(st *store.Store) {\n    // native GitLab MR panel\n    theme.Panel(func() {\n        theme.SectionTitle(\"MR 文件 Diff\")\n    })\n}"},
	})
	st.Code.Root.Set("/Users/tbd/Git/Workbench")
	st.Code.Subdir.Set("internal/theme")
	st.Code.Entries.Set([]model.RepoEntry{
		{Name: "src", Path: "src", IsDir: true}, {Name: "native", Path: "native", IsDir: true}, {Name: "docs", Path: "docs", IsDir: true},
		{Name: "main.rs", Path: "main.rs", IsDir: false}, {Name: "theme.go", Path: "theme.go", IsDir: false}, {Name: "README.md", Path: "README.md", IsDir: false},
	})
	sampleCode := `package theme

// Signal Mint is the single accent used for active states.
var Accent = s.Hex("#4FD1B5")

func StatusBadge(status string) ui.Element {
	fg, bg := ToneColors(StatusTone(status))
	return ui.Row().Style(
		s.Background(bg),
		s.Radius(4),
	).Children(func() {
		ui.Text(StatusCN(status)).Style(s.TextColor(fg))
	})
}
`
	b := editor.NewBuffer(sampleCode)
	if lang := editor.LanguageForText("theme.go", sampleCode); lang != nil {
		b.SetLanguage(lang)
	}
	st.Code.SelPath.Set("internal/theme/theme.go")
	st.Code.EditorState.Set(&editor.State{Buffer: b, ReadOnly: true, LineNumbers: editor.LineNumbersOn, Theme: wbTheme(), BracketColors: true})

	st.MR.ProjectID.Set("42")
	st.MR.DetailTitle.Set("Draft: 修复多 hunk 偏移导致的 Diff 错位")
	st.MR.DetailDesc.Set("统一使用累积偏移计算目标行号，覆盖多段 hunk、纯新增与纯删除文件场景。")
	st.MR.WebURL.Set("https://gitlab.internal.example.com/trade/client/-/merge_requests/208")
	st.MR.Config.Set(model.GitLabConfig{BaseURL: "https://gitlab.internal.example.com", HasToken: true, TokenSource: "secrets_file_0600"})
	st.MR.List.Set([]model.MRItem{
		{IID: 208, Title: "Draft: 修复多 hunk 偏移导致的 Diff 错位", Draft: true, SourceBranch: "fix/hunk-offset", Author: "tbd"},
		{IID: 207, Title: "feat: 引入零 WebView 原生 Diff 面板", Draft: false, SourceBranch: "feat/native-diff", Author: "tbd"},
		{IID: 204, Title: "refactor: 将 sidecar 安全分析合并进 wb-server 进程内", Draft: false, SourceBranch: "refactor/inproc-guard", Author: "tbd"},
	})
	st.MR.Files.Set(st.DiffFiles.Get())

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
	st.Settings.EndpointText.Set("本地 UDS · /Users/tbd/.workbench/wb.sock")

	render := func(name string) {
		tst.Advance(60 * time.Millisecond)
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
		{"01_attention", func() { st.ActiveTab.Set("attention"); st.Settings.GitLabStatus.Set("") }},
		{"02_overview", func() { st.ActiveTab.Set("overview") }},
		{"03_launch", func() {
			st.ActiveTab.Set("launch")
			st.LaunchCwd.Set("/Users/tbd/Git/FutuClient2")
			st.LaunchGoal.Set("修复 FutuClient 自选列表滑动时的卡顿与偶发崩溃，补充单元测试并在 iOS 模拟器上验证核心交互不回归。")
		}},
		{"04_detail_plan", func() { st.ActiveTab.Set("detail"); st.SelectedID.Set("task_a1208bc911"); st.DetailTab.Set("plan") }},
		{"05_detail_verify", func() { st.ActiveTab.Set("detail"); st.DetailTab.Set("verify") }},
		{"06_diff", func() { st.ActiveTab.Set("diff") }},
		{"07_code", func() { st.ActiveTab.Set("code") }},
		{"08_mr", func() { st.ActiveTab.Set("mr") }},
		{"09_mobile", func() { st.ActiveTab.Set("mobile") }},
		{"10_settings", func() { st.ActiveTab.Set("settings") }},
	}
	for _, sc := range screens {
		sc.fn()
		render(sc.file)
	}
	t.Log("rendered", len(screens), "offscreen screenshots to", outDir)
}

func strPtr(s string) *string { return &s }
func wbTheme() *editor.Theme  { return theme.EditorTheme }
