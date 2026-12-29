package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func renderOmniDialog(st *store.Store) {
	ui.Dialog(st.OmniOpen, func(panel ui.Element) {
		_ = panel
		ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(10), s.Width(640), s.Padding(22), s.Gap(12)).Children(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
				theme.Title("Omni 快速发起")
				theme.Btn("关闭", false, func() { st.CloseOmni() })
			})
			theme.Muted("直接描述目标。后台 Rust Server 接管后续实现、独立验收与自修复，关闭本窗口不影响任务执行。")
			ui.TextArea(st.OmniGoal).Placeholder("例如：修复结算页并发扣减问题，补单元测试，并在 iOS 模拟器回归核心路径…").Style(theme.InputBox, s.Width(s.Fill), s.Height(112))

			theme.Muted("执行模式")
			ui.Dynamic(func() {
				m := st.OmniMode.Get()
				ui.Row().Style(s.Gap(6)).Children(func() {
					theme.Pill("自主闭环 autonomy", m == "autonomy", func() { st.OmniMode.Set("autonomy") })
					theme.Pill("工作流编排 workflow", m == "workflow", func() { st.OmniMode.Set("workflow") })
					theme.Pill("交互会话 session", m == "session", func() { st.OmniMode.Set("session") })
				})
			})

			theme.Muted("隔离方式")
			ui.Dynamic(func() {
				iso := st.LaunchIso.Get()
				ui.Row().Style(s.Gap(6)).Children(func() {
					theme.Pill("auto", iso == "auto", func() { st.LaunchIso.Set("auto") })
					theme.Pill("worktree", iso == "worktree", func() { st.LaunchIso.Set("worktree") })
					theme.Pill("目录池 pool", iso == "pool", func() { st.LaunchIso.Set("pool") })
					theme.Pill("原地互斥", iso == "in-place", func() { st.LaunchIso.Set("in-place") })
				})
			})

			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(4)).Children(func() {
				ui.Dynamic(func() {
					w := st.OmniWarroom.Get()
					lbl := "Tern 作战室联动：关"
					if w {
						lbl = "Tern 作战室联动：开"
					}
					theme.BtnSmall(lbl, w, func() { st.OmniWarroom.Set(!w) })
				})
				ui.Row().Style(s.Gap(8)).Children(func() {
					theme.Btn("取消", false, func() { st.CloseOmni() })
					theme.Btn("开始执行", true, func() { st.LaunchOmni() })
				})
			})
		})
	})
}
