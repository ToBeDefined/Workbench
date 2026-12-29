package views

import (
	"github.com/egoist/mygo/ui"
	s "github.com/egoist/mygo/style"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

type TabItem struct {
	ID    string
	Label string
}

var NavTabs = []TabItem{
	{ID: "attention", Label: "待你处理"},
	{ID: "overview", Label: "任务矩阵"},
	{ID: "launch", Label: "新建任务"},
	{ID: "detail", Label: "单任务驾驶舱"},
	{ID: "diff", Label: "代码变更 Diff"},
	{ID: "pool", Label: "工作区与目录池"},
	{ID: "gates", Label: "门禁列表"},
}

func Shell(st *store.Store) func() {
	return func() {
		ui.Column().Style(theme.RootStyle).Children(func() {
			// Topbar
			ui.Row().Style(s.Background(theme.BgTop), s.BorderWidth(1), s.BorderColor(theme.Border), s.PaddingX(18), s.PaddingY(10), s.Align(s.Center), s.Justify(s.SpaceBetween), s.Width(s.Fill)).Children(func() {
				ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
					ui.Row().Style(s.Background(theme.Accent), s.Radius(6), s.PaddingX(8), s.PaddingY(3)).Children(func() {
						theme.TextLabel("W", 13, s.Hex("#FFFFFF"))
					})
					theme.Title("Workbench")
					theme.TextLabel("Super-agent 自主交付控制台", 12, theme.TextSub)
				})
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					ui.Dynamic(func() {
						if st.Connected.Get() {
							theme.Badge("Rust Server 已连接", "ok")
						} else {
							theme.Badge("Server 未连接", "bad")
						}
					})
					theme.Btn("Omni 快速发起", false, func() { st.OpenOmni() })
					theme.Btn("刷新", false, func() { st.RefreshOverview(); st.RefreshLedger() })
				})
			})

			// Body row
			ui.Row().Style(s.Grow(1), s.Width(s.Fill), s.Height(600), s.Align(s.Start)).Children(func() {
				// Left rail
				ui.Column().Style(s.Width(204), s.Height(s.Fill), s.Background(theme.BgSide), s.BorderWidth(1), s.BorderColor(theme.Border), s.Padding(12), s.Gap(5)).Children(func() {
					theme.Muted("工作台导航 · 主入口")
					ui.Dynamic(func() {
						cur := st.ActiveTab.Get()
						for _, item := range NavTabs {
							it := item
							theme.NavItem(it.Label, cur == it.ID, func() { st.SetTab(it.ID) })
						}
					})
					// Summary stats block
					ui.Column().Style(s.MarginTop(12), s.Gap(6), s.Padding(10), s.Background(theme.Card), s.Radius(8)).Children(func() {
						ui.Dynamic(func() {
							stx := st.Overview.Get().Stats
							theme.Muted("运行中: " + itoa(stx.ActiveTasks))
							theme.Muted("待审批: " + itoa(stx.OpenGates))
						})
					})
				})

				// Main scrollable content
				ui.Column().Style(s.Grow(1), s.Height(s.Fill)).Children(func() {
					ui.ScrollView().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
						ui.Column().Style(s.Padding(20), s.Gap(12), s.Width(s.Fill)).Children(func() {
							ui.Dynamic(func() {
								switch st.ActiveTab.Get() {
								case "attention":
									AttentionView(st)
								case "overview":
									OverviewView(st)
								case "launch":
									LaunchView(st)
								case "detail":
									DetailView(st)
								case "diff":
									DiffView(st)
								case "pool":
									PoolView(st)
								case "gates":
									GatesView(st)
								default:
									AttentionView(st)
								}
							})
						})
					})
				})
			})

			// Status bar
			ui.Row().Style(s.Background(theme.BgTop), s.BorderWidth(1), s.BorderColor(theme.Border), s.PaddingX(16), s.PaddingY(6), s.Gap(16), s.Width(s.Fill)).Children(func() {
				theme.TextLabel("wb-server · Rust 引擎 · MyGo 原生 GPU UI（零 WebView）", 11, theme.TextMute)
				ui.Text(func() string { return st.Notice.Get() }).Style(s.TextColor(theme.AccentFg), s.FontSize(11))
			})

			renderOmniDialog(st)
		})
	}
}

func itoa(n int) string {
	if n == 0 { return "0" }
	neg := n < 0
	if neg { n = -n }
	var b [20]byte
	i := len(b)
	for n > 0 {
		i--
		b[i] = byte('0' + n%10)
		n /= 10
	}
	if neg { i--; b[i] = '-' }
	return string(b[i:])
}
