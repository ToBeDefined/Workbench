package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

// NewTaskComposerDialog opens as a modal over the task workspace — launching never leaves task context.
func NewTaskComposerDialog(st *store.Store) {
	theme.Modal(st.TV.ComposerOpen, 780, func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			theme.Title("新建任务")
			theme.BtnGhost("x", "", st.CloseComposer)
		})

		ui.TextArea(st.LaunchGoal).
			Placeholder("输入任务目标：背景、约束、验收标准…（支持中文输入法与 Cmd+Enter 发起）").
			OnSubmit(func() { st.LaunchFromForm() }).
			Style(theme.InputBox, s.Width(s.Fill), s.Height(104), s.FontSize(13), s.LineHeight(1.5))

		ui.Row().Style(s.Gap(14), s.Align(s.Start)).Children(func() {
			ui.Column().Style(s.Grow(1), s.Gap(5)).Children(func() {
				theme.Dim("工程目录")
				ui.TextInput(st.LaunchCwd).Placeholder("/Users/you/Git/project 或 FutuClientN").Style(theme.InputBox, s.Width(s.Fill), s.Height(33), s.FontSize(12))
			})
			ui.Column().Style(s.Grow(1), s.Gap(5)).Children(func() {
				theme.Dim("保护文件（防篡改）")
				ui.TextInput(st.LaunchProtected).Placeholder("例如 verify.sh tests/core_test.rs").Style(theme.InputBox, s.Width(s.Fill), s.Height(33), s.FontSize(12))
			})
		})

		ui.Column().Style(s.Gap(5)).Children(func() {
			theme.Dim("独立验收命令（留空自动探测）")
			ui.TextArea(st.LaunchVerify).Placeholder("例如：go test ./... 或 cargo test").Style(theme.InputBox, s.Width(s.Fill), s.Height(50), s.FontSize(12))
		})

		theme.Divider()

		// Labeled contract rows — each option group says what it controls.
		optionRow("模式", func() {
			m := st.LaunchMode.Get()
			optionPills(func() {
				theme.Pill("自主闭环", m == "autonomy", func() { st.LaunchMode.Set("autonomy") })
				theme.Pill("工作流编排", m == "workflow", func() { st.LaunchMode.Set("workflow") })
				theme.Pill("交互会话", m == "session", func() { st.LaunchMode.Set("session") })
			})
		})
		optionRow("隔离", func() {
			iso := st.LaunchIso.Get()
			optionPills(func() {
				theme.Pill("自动", iso == "auto", func() { st.LaunchIso.Set("auto") })
				theme.Pill("worktree", iso == "worktree", func() { st.LaunchIso.Set("worktree") })
				theme.Pill("目录池", iso == "pool", func() { st.LaunchIso.Set("pool") })
				theme.Pill("原地互斥", iso == "in-place", func() { st.LaunchIso.Set("in-place") })
			})
		})
		optionRow("档位", func() {
			a := st.LaunchAuto.Get()
			optionPills(func() {
				theme.Pill("A1", a == "A1", func() { st.LaunchAuto.Set("A1") })
				theme.Pill("A2", a == "A2", func() { st.LaunchAuto.Set("A2") })
				theme.Pill("A3", a == "A3", func() { st.LaunchAuto.Set("A3") })
				theme.Pill("A4", a == "A4", func() { st.LaunchAuto.Set("A4") })
			})
		})
		optionRow("驱动", func() {
			d := st.LaunchDriver.Get()
			custom := st.LaunchAcpCmd.Get() != ""
			optionPills(func() {
				theme.Pill("omp-rpc 主力", d == "omp-rpc" && !custom, func() { st.LaunchDriver.Set("omp-rpc"); st.LaunchAcpCmd.Set("") })
				theme.Pill("ACP Agent", d != "omp-rpc" || custom, func() {
					if st.LaunchDriver.Get() == "omp-rpc" {
						st.LaunchDriver.Set("acp-v1")
					}
				})
			})
			if d != "omp-rpc" || custom {
				ui.TextInput(st.LaunchAcpCmd).Placeholder("自定义 ACP 启动命令").Style(theme.InputBox, s.Width(240), s.Height(29), s.FontSize(11.5))
			}
		})
		optionRow("移动验证", func() {
			on := st.LaunchMobileOn.Get()
			optionPills(func() {
				theme.SmallIconBtn("phone", map[bool]string{true: "移动端闭环验收 · 开", false: "移动端闭环验收 · 关"}[on], on, func() {
					st.LaunchMobileOn.Set(!on)
				})
			})
			if on {
				p := st.LaunchMobilePlat.Get()
				theme.Pill("iOS", p == "ios", func() { st.LaunchMobilePlat.Set("ios") })
				theme.Pill("Android", p == "android", func() { st.LaunchMobilePlat.Set("android") })
			}
		})

		theme.Divider()
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			theme.Dim("Cmd+Enter 发起 · Esc 关闭")
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				theme.Btn("取消", false, st.CloseComposer)
				ui.Dynamic(func() {
					lbl := "开始执行任务"
					if st.LaunchBusy.Get() {
						lbl = "正在启动…"
					}
					theme.BtnIcon("play", lbl, true, func() { st.LaunchFromForm() })
				})
			})
		})
	})
}

func optionRow(label string, build func()) {
	ui.Row().Style(s.Gap(12), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
		ui.Column().Style(s.Width(58)).Children(func() {
			theme.TextLabel(label, 12, theme.TextSub)
		})
		ui.Dynamic(build)
	})
}

func optionPills(build func()) {
	ui.Row().Style(s.Gap(6), s.Align(s.Center), s.Wrap(true), s.Grow(1)).Children(build)
}
