package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

// UnifiedTitleBar draws the custom title bar under native macOS traffic lights
// (TitleBarHiddenInset). Empty areas drag the window; double-click zooms it.
func UnifiedTitleBar(st *store.Store) ui.Element {
	uic := ui.Current()
	bar := uic.TitleBar()

	return ui.Row().DragWindow().Style(
		s.Width(s.Fill), s.Height(46), s.Background(theme.BgSide),
		s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft),
		s.Align(s.Center), s.PaddingY(6), s.Gap(8),
	).Children(func() {
		// Reactive spacer clearing the native traffic-light cluster (shrinks to 0 in fullscreen).
		ui.Column().Style(s.Height(s.Fill)).Children(func() {
			ui.Dynamic(func() {
				w := float32(14)
				if b := bar.Get(); b.Left > 0 {
					w = b.Left + 4
				}
				ui.Column().Style(s.Width(w)).Children(func() {})
			})
		})

		theme.BtnIconOnly("panel-left", "切换侧栏", func() {
			st.TV.SidebarOpen.Set(!st.TV.SidebarOpen.Get())
		})

		// Current context breadcrumb.
		ui.Row().Style(s.Align(s.Center), s.Gap(7), s.Grow(1), s.PaddingX(4)).Children(func() {
			ui.Text("Workbench").Style(s.TextColor(theme.TextMute), s.FontSize(12), s.FontWeight(500))
			theme.Icon("chevron-right", 12, theme.TextMute)
			ui.Dynamic(func() {
				title := currentContextTitle(st)
				ui.Text(trunc(title, 44)).Style(s.TextColor(theme.Text), s.FontSize(12.5), s.FontWeight(600), s.NoWrap(true))
				if st.ActiveTab.Get() == "task" && st.SelectedID.Get() != "" {
					stTxt := st.Ledger.Get().Task.Status
					if stTxt != "" {
						theme.StatusBadge(stTxt)
					}
				}
			})
		})

		// Quick actions (buttons take their own presses inside the DragWindow handle).
		ui.Row().Style(s.Align(s.Center), s.Gap(6), s.PaddingX(12)).Children(func() {
			theme.BtnGhost("zap", "快速发起", st.OpenOmni).Style(s.PaddingY(4), s.PaddingX(8))
			theme.CodeChip("⌘K")
			ui.Dynamic(func() {
				fg := theme.Bad
				tip := "未连接 wb-server"
				if st.Connected.Get() {
					fg = theme.Ok
					tip = "wb-server 已连接"
				}
				ui.Row().Style(s.Gap(6), s.Align(s.Center), s.MarginX(4), s.Enter(s.Opacity(0)), theme.TransColor).Children(func() {
					ui.Column().Style(s.Width(7), s.Height(7), s.Radius(4), s.Background(fg)).Children(func() {})
					theme.TextLabel(tip, 11, theme.TextMute)
				})
			})
		})
	})
}

func currentContextTitle(st *store.Store) string {
	tab := st.ActiveTab.Get()
	if tab == "task" && st.SelectedID.Get() != "" {
		t := st.Ledger.Get().Task
		if t.ID == st.SelectedID.Get() && t.Title != "" {
			return t.Title
		}
		for _, m := range st.Overview.Get().Missions {
			if m.ID == st.SelectedID.Get() {
				if m.Title != "" {
					return m.Title
				}
				return m.Objective
			}
		}
		return "任务工作台"
	}
	if t, ok := utilityMeta[tab]; ok {
		return t
	}
	return "任务看板"
}
