package views

import (
	"github.com/egoist/mygo/ui"
	s "github.com/egoist/mygo/style"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func renderOmniDialog(st *store.Store) {
	ui.Dialog(st.OmniOpen, func(panel ui.Element) {
		// Style the dialog panel natively
		_ = panel
		ui.Column().Style(theme.CardBox, s.Width(620), s.Padding(20), s.Gap(12), s.Background(theme.BgTop), s.BorderColor(theme.Border)).Children(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
				theme.Title("Omni · 下达给 Super-agent")
				theme.Btn("关闭", false, func() { st.CloseOmni() })
			})
			theme.Muted("直接描述目标，Core 后台进程接管后续设计、实现、独立验收与自修复。Esc 关闭。")
			ui.TextArea(st.OmniGoal).Placeholder("例如：修复结算页并发扣减，补单测并用 baguette 在 iOS 模拟器回归。不改动对外接口…").Style(theme.InputBox, s.Width(s.Fill), s.Height(110))

			theme.Muted("执行模式")
			ui.Dynamic(func() {
				m := st.OmniMode.Get()
				theme.Pill("自主闭环 autonomy", m == "autonomy", func() { st.OmniMode.Set("autonomy") })
				theme.Pill("交互直跑 session", m == "session", func() { st.OmniMode.Set("session") })
			})

			theme.Muted("隔离模式")
			ui.Dynamic(func() {
				iso := st.LaunchIso.Get()
				theme.Pill("auto", iso == "auto", func() { st.LaunchIso.Set("auto") })
				theme.Pill("worktree", iso == "worktree", func() { st.LaunchIso.Set("worktree") })
				theme.Pill("目录池 pool", iso == "pool", func() { st.LaunchIso.Set("pool") })
				theme.Pill("原地互斥 in-place", iso == "in-place", func() { st.LaunchIso.Set("in-place") })
			})

			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(6)).Children(func() {
				ui.Dynamic(func() {
					w := st.OmniWarroom.Get()
					lbl := "附带开启作战室：关"
					if w { lbl = "附带开启作战室：开" }
					theme.Btn(lbl, false, func() { st.OmniWarroom.Set(!st.OmniWarroom.Get()) })
				})
				ui.Row().Style(s.Gap(8)).Children(func() {
					theme.Btn("取消", false, func() { st.CloseOmni() })
					theme.Btn("开始执行", true, func() { st.LaunchOmni() })
				})
			})
		})
	})
}
