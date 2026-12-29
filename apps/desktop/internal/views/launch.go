package views

import (
	"github.com/egoist/mygo/ui"
	s "github.com/egoist/mygo/style"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func LaunchView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		theme.Title("新建任务 · Super-agent 闭环")
		theme.Muted("默认进入 autonomy 自主闭环：Core 独立验收 + 防篡改 + 假设账本 + 自修复，不信 agent 自报。")

		ui.Row().Style(s.Gap(16), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
			// Left card: goal & commands
			ui.Column().Style(theme.CardBox, s.Grow(1), s.Gap(10)).Children(func() {
				theme.SectionTitle("目标描述")
				ui.TextArea(st.LaunchGoal).Placeholder("输入任务目标：背景、约束、验收标准…（支持中文输入法与 Cmd+Enter 发起）").OnSubmit(func() { st.LaunchFromForm() }).Style(theme.InputBox, s.Width(s.Fill), s.Height(130))

				ui.Row().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
					ui.Column().Style(s.Grow(1), s.Gap(6)).Children(func() {
						theme.Muted("工程目录 (cwd)")
						ui.TextInput(st.LaunchCwd).Placeholder("默认当前工作目录或仓库路径").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
					})
					ui.Column().Style(s.Grow(1.3), s.Gap(6)).Children(func() {
						theme.Muted("Driver（Harness）")
						ui.Dynamic(func() {
							d := st.LaunchDriver.Get()
							hasCustom := st.LaunchAcpCmd.Get() != ""
							theme.Pill("omp-rpc 主力", d == "omp-rpc" && !hasCustom, func() { st.LaunchDriver.Set("omp-rpc"); st.LaunchAcpCmd.Set("") })
							theme.Pill("ACP agent", d != "omp-rpc" || hasCustom, func() { if st.LaunchDriver.Get() == "omp-rpc" { st.LaunchDriver.Set("acp-v1") } })
						})
						ui.Dynamic(func() {
							if st.LaunchDriver.Get() != "omp-rpc" || st.LaunchAcpCmd.Get() != "" {
								ui.TextInput(st.LaunchAcpCmd).Placeholder("自定义 ACP 命令（可选），如 /path/to/claude-code-acp；留空用默认 acp-v1").Style(theme.InputBox, s.Width(s.Fill), s.Height(30))
							}
						})
					})
				})

				theme.Muted("独立验收命令（可选，每行一条；留空自动探测 Cargo/npm/swift/go/gradle）")
				ui.TextArea(st.LaunchVerify).Placeholder("例如：go test ./...\n或 pnpm vitest run").Style(theme.InputBox, s.Width(s.Fill), s.Height(68))

				ui.Row().Style(s.Gap(10), s.Align(s.Center), s.PaddingY(6)).Children(func() {
					ui.Dynamic(func() {
						busy := st.LaunchBusy.Get()
						lbl := "开始执行任务"
						if busy { lbl = "正在启动…" }
						theme.Btn(lbl, true, func() { st.LaunchFromForm() })
					})
					theme.Btn("清空", false, func() {
						st.LaunchGoal.Set("")
						st.LaunchVerify.Set("")
					})
					theme.Muted("点击后才会调用模型并产生费用")
				})
			})

			// Right card: execution contract
			ui.Column().Style(theme.CardBox, s.Width(390), s.Gap(12)).Children(func() {
				theme.SectionTitle("执行契约")

				theme.Muted("执行方式")
				ui.Dynamic(func() {
					m := st.LaunchMode.Get()
					theme.Pill("自主闭环 autonomy", m == "autonomy", func() { st.LaunchMode.Set("autonomy") })
					theme.Pill("交互直跑 session", m == "session", func() { st.LaunchMode.Set("session") })
				})

				theme.Muted("工作区隔离（目录池 / worktree / 原地互斥）")
				ui.Dynamic(func() {
					iso := st.LaunchIso.Get()
					theme.Pill("auto", iso == "auto", func() { st.LaunchIso.Set("auto") })
					theme.Pill("worktree", iso == "worktree", func() { st.LaunchIso.Set("worktree") })
					theme.Pill("目录池 pool", iso == "pool", func() { st.LaunchIso.Set("pool") })
					theme.Pill("原地互斥 in-place", iso == "in-place", func() { st.LaunchIso.Set("in-place") })
				})

				theme.Muted("自治级别")
				ui.Dynamic(func() {
					a := st.LaunchAuto.Get()
					for _, lv := range []string{"A1", "A2", "A3", "A4"} {
						v := lv
						theme.Pill(v, a == v, func() { st.LaunchAuto.Set(v) })
					}
				})
				theme.Muted("互斥顺序：写者租约 → 目录池槽位 → 设备租约。FutuClient1..N 类多目录工程请选「目录池 pool」并在「工作区与目录池」导入槽位。")
			})
		})
	})
}
