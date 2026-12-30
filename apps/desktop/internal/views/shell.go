package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

type TabItem struct {
	ID    string
	Label string
}

// Main workspace modes: task is the first dimension; utilities live in the sidebar footer.
var NavTabs = []TabItem{
	{ID: "task", Label: "任务工作台"},
	{ID: "board", Label: "任务看板"},
	{ID: "pool", Label: "资源与设备"},
	{ID: "mr", Label: "GitLab MR"},
	{ID: "code", Label: "代码浏览"},
	{ID: "settings", Label: "连接与设置"},
}

var utilityMeta = map[string]string{
	"board":    "任务看板",
	"pool":     "资源与设备",
	"mr":       "GitLab MR",
	"code":     "代码浏览",
	"settings": "连接与设置",
}

func Shell(st *store.Store) func() {
	return func() {
		theme.EnsureWindowTheme()
		ui.Column().Style(theme.RootStyle).Children(func() {
			ui.Row().Style(s.Grow(1), s.Width(s.Fill), s.Align(s.Start)).Children(func() {
				TaskSidebar(st)

				ui.Column().Style(s.Grow(1), s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
					ui.Dynamic(func() {
						tab := st.ActiveTab.Get()
						if tab == "task" && st.SelectedID.Get() != "" {
							TaskWorkspace(st)
							return
						}
						if tab == "task" {
							tab = "board"
						}
						title, ok := utilityMeta[tab]
						if !ok {
							title = utilityMeta["board"]
						}
						ui.Column().Style(s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
							ui.Row().Style(
								s.Background(theme.Bg), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft),
								s.PaddingX(24), s.PaddingY(13), s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill),
							).Children(func() {
								ui.Text(title).Style(s.TextColor(theme.Text), s.FontSize(16), s.FontWeight(600))
								theme.BtnIcon("plus", "新建任务", true, st.OpenComposer)
							})
							ui.ScrollView().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
								ui.Column().Style(s.Padding(22), s.Gap(14), s.Width(s.Fill)).Children(func() {
									ui.Dynamic(func() {
										switch tab {
										case "pool":
											ResourcesView(st)
										case "mr":
											MRGlobalView(st)
										case "code":
											CodeView(st)
										case "settings":
											SettingsView(st)
										default:
											BoardView(st)
										}
									})
								})
							})
						})
					})
				})
			})

			// Slim status strip
			ui.Row().Style(
				s.Background(theme.BgSide), s.BorderWidth(1, 0, 0, 0), s.BorderColor(theme.Border),
				s.PaddingX(14), s.PaddingY(5), s.Gap(10), s.Align(s.Center), s.Width(s.Fill),
			).Children(func() {
				ui.Dynamic(func() {
					dotC := theme.Ok
					if !st.Connected.Get() {
						dotC = theme.Bad
					}
					ui.Column().Style(s.Width(6), s.Height(6), s.Radius(3), s.Background(dotC)).Children(func() {})
				})
				theme.Dim("wb-server")
				ui.Column().Style(s.Grow(1)).Children(func() {})
				ui.Text(func() string { return st.Notice.Get() }).Style(s.TextColor(theme.AccentFg), s.FontSize(11))
			})

			NewTaskComposerDialog(st)
			renderOmniDialog(st)
			CreateDraftMRDialog(st)
			renderShotZoomDialog(st)
			renderStepUpDialog(st)
		})
	}
}

func itoa(n int) string {
	if n == 0 {
		return "0"
	}
	neg := n < 0
	if neg {
		n = -n
	}
	var b [20]byte
	i := len(b)
	for n > 0 {
		i--
		b[i] = byte('0' + n%10)
		n /= 10
	}
	if neg {
		i--
		b[i] = '-'
	}
	return string(b[i:])
}
