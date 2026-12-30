package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func renderOmniDialog(st *store.Store) {
	theme.Modal(st.OmniOpen, 660, func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			theme.Title("快速发起")
			theme.BtnGhost("x", "", func() { st.CloseOmni() })
		})
		ui.TextArea(st.OmniGoal).Placeholder("例如：修复结算页并发扣减问题，补单元测试，并在 iOS 模拟器回归核心路径…").Style(theme.InputBox, s.Width(s.Fill), s.Height(104), s.FontSize(13), s.LineHeight(1.5))

		optionRow("模式", func() {
			m := st.OmniMode.Get()
			optionPills(func() {
				theme.Pill("自主闭环", m == "autonomy", func() { st.OmniMode.Set("autonomy") })
				theme.Pill("工作流编排", m == "workflow", func() { st.OmniMode.Set("workflow") })
				theme.Pill("交互会话", m == "session", func() { st.OmniMode.Set("session") })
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

		theme.Divider()
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			ui.Dynamic(func() {
				w := st.OmniWarroom.Get()
				theme.SmallIconBtn("layers", map[bool]string{true: "Tern 作战室联动 · 开", false: "Tern 作战室联动 · 关"}[w], w, func() { st.OmniWarroom.Set(!w) })
			})
			ui.Row().Style(s.Gap(8)).Children(func() {
				theme.Btn("取消", false, func() { st.CloseOmni() })
				theme.BtnIcon("zap", "发起任务", true, func() { st.LaunchOmni() })
			})
		})
	})
}
