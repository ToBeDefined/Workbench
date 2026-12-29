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

var NavTabs = []TabItem{
	{ID: "attention", Label: "待你处理"},
	{ID: "overview", Label: "任务矩阵"},
	{ID: "launch", Label: "新建任务"},
	{ID: "diff", Label: "代码变更 Diff"},
	{ID: "mr", Label: "GitLab MR"},
	{ID: "code", Label: "代码浏览"},
	{ID: "mobile", Label: "设备与移动证据"},
	{ID: "pool", Label: "工作区与目录池"},
	{ID: "gates", Label: "门禁列表"},
	{ID: "settings", Label: "连接与设置"},
	{ID: "detail", Label: "单任务驾驶舱"},
}

type navGroup struct {
	Title string
	Items []TabItem
}

var sidebarGroups = []navGroup{
	{Title: "工作台", Items: []TabItem{{"attention", "待你处理"}, {"overview", "任务矩阵"}, {"launch", "新建任务"}}},
	{Title: "交付与代码", Items: []TabItem{{"diff", "代码变更 Diff"}, {"mr", "GitLab MR"}, {"code", "代码浏览"}}},
	{Title: "移动与验证", Items: []TabItem{{"mobile", "设备与移动证据"}}},
	{Title: "资源与系统", Items: []TabItem{{"pool", "工作区与目录池"}, {"gates", "门禁列表"}, {"settings", "连接与设置"}}},
}

var pageTitles = map[string][2]string{
	"attention": {"注意力收件箱", "只把需要你拍板的审批、停滞与防篡改拦截推到这里，其余交给后台闭环。"},
	"overview":  {"任务矩阵", "跨 Harness 实时任务视图。选择任务可进入驾驶舱查看自修复与假设账本。"},
	"launch":    {"发起新任务", "填写目标与验收契约。Super-agent 将实现、独立验收并在失败时自修复。"},
	"detail":    {"单任务驾驶舱", "跟踪设计、实现、独立验收与交付各阶段证据，随时插话或切换 Harness。"},
	"diff":      {"代码变更 Diff", "原生 GPU 并排或统一视图查看工作区未提交改动。"},
	"mr":        {"GitLab MR 评审", "查看远端合并请求变更，创建 Draft MR（合并永远由人工在 GitLab 完成）。"},
	"code":      {"代码浏览", "在原生只读代码查看器中浏览工程文件，支持按语言语法高亮与工作区沙箱保护。"},
	"mobile":    {"设备与移动证据", "管理 iOS / Android 无头验证设备，发起构建装机与 UI 断言并核对截图证据。"},
	"pool":      {"工作区与目录池", "管理 FutuClient 类多目录槽位池与互斥租约，避免并行任务互相覆盖。"},
	"gates":     {"门禁列表", "所有权限请求、预算与恢复门禁的集中记录与裁决入口。"},
	"settings":  {"连接与设置", "切换本地 UDS 或远程 WSS 加密连接，管理设备公钥 Token 与 GitLab 凭证。"},
}

func Shell(st *store.Store) func() {
	return func() {
		ui.Column().Style(theme.RootStyle).Children(func() {
			ui.Row().Style(s.Grow(1), s.Width(s.Fill), s.Align(s.Start)).Children(func() {
				renderSidebar(st)

				// Right main area: header + scrollable body
				ui.Column().Style(s.Grow(1), s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
					ui.Column().Style(
						s.Background(theme.BgTop), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.Border),
						s.PaddingX(24), s.PaddingY(12), s.Gap(8), s.Width(s.Fill),
					).Children(func() {
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
							ui.Dynamic(func() {
								id := st.ActiveTab.Get()
								pt, ok := pageTitles[id]
								if !ok {
									pt = [2]string{"单任务驾驶舱", pageTitles["detail"][1]}
								}
								ui.Column().Style(s.Gap(3)).Children(func() {
									theme.Title(pt[0])
									theme.Muted(pt[1])
								})
							})
							ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
								ui.Dynamic(func() {
									if st.Connected.Get() {
										theme.Badge("引擎在线", "ok")
									} else {
										theme.Badge("引擎离线", "bad")
									}
								})
								theme.Btn("刷新", false, func() { st.RefreshOverview(); st.RefreshLedger() })
								theme.Btn("Omni 快速发起", true, func() { st.OpenOmni() })
							})
						})
					})

					ui.ScrollView().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
						ui.Column().Style(s.Padding(22), s.Gap(14), s.Width(s.Fill)).Children(func() {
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
								case "mr":
									MRView(st)
								case "code":
									CodeView(st)
								case "mobile":
									MobileView(st)
								case "pool":
									PoolView(st)
								case "gates":
									GatesView(st)
								case "settings":
									SettingsView(st)
								default:
									AttentionView(st)
								}
							})
						})
					})
				})
			})

			// Bottom status bar
			ui.Row().Style(
				s.Background(theme.BgSide), s.BorderWidth(1, 0, 0, 0), s.BorderColor(theme.Border),
				s.PaddingX(16), s.PaddingY(6), s.Gap(14), s.Align(s.Center), s.Width(s.Fill),
			).Children(func() {
				theme.Dim("Rust wb-server")
				ui.Column().Style(s.Width(1), s.Height(11), s.Background(theme.Border)).Children(func() {})
				theme.Dim("MyGo 原生 GPU（零 WebView）")
				ui.Column().Style(s.Width(1), s.Height(11), s.Background(theme.Border)).Children(func() {})
				ui.Text(func() string {
					if st.Connected.Get() {
						return "已连接"
					}
					return "重连中"
				}).Style(s.TextColor(theme.TextSub), s.FontSize(11))
				ui.Column().Style(s.Grow(1)).Children(func() {})
				ui.Text(func() string { return st.Notice.Get() }).Style(s.TextColor(theme.AccentFg), s.FontSize(11))
			})

			renderOmniDialog(st)
			renderStepUpDialog(st)
		})
	}
}

func renderSidebar(st *store.Store) {
	ui.Column().Style(
		s.Width(228), s.Height(s.Fill), s.Background(theme.BgSide),
		s.BorderWidth(0, 1, 0, 0), s.BorderColor(theme.Border), s.PaddingY(12), s.Gap(2),
	).Children(func() {
		// Brand block
		ui.Column().Style(s.PaddingX(16), s.PaddingY(6), s.Gap(10), s.Width(s.Fill)).Children(func() {
			ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
				ui.Column().Style(s.Width(28), s.Height(28), s.Radius(6), s.Background(theme.Accent), s.Align(s.Center), s.Justify(s.Center)).Children(func() {
					ui.Text("W").Style(s.Font(theme.MonoFont), s.TextColor(theme.OnAccent), s.FontSize(15), s.FontWeight(700))
				})
				ui.Column().Style(s.Gap(1)).Children(func() {
					ui.Text("Workbench").Style(s.TextColor(theme.Text), s.FontSize(15), s.FontWeight(650))
					theme.Dim("个人 AI 研发现场")
				})
			})
		})

		ui.Column().Style(s.Height(8)).Children(func() {})

		for _, grp := range sidebarGroups {
			g := grp
			theme.GroupLabel(g.Title)
			ui.Column().Style(s.Gap(1), s.Width(s.Fill), s.MarginBottom(8)).Children(func() {
				ui.Dynamic(func() {
					cur := st.ActiveTab.Get()
					for _, it := range g.Items {
						it := it
						theme.NavItem(it.Label, cur == it.ID, func() { st.SetTab(it.ID) })
					}
				})
			})
		}

		// Quick detail entry when a task is selected
		ui.Dynamic(func() {
			if st.SelectedID.Get() != "" {
				theme.NavItem("单任务驾驶舱", st.ActiveTab.Get() == "detail", func() { st.SetTab("detail") })
			}
		})

		// Spacer + engine card pinned near bottom of sidebar
		ui.Column().Style(s.Grow(1)).Children(func() {})

		ui.Column().Style(
			s.MarginX(12), s.MarginY(8), s.Padding(10), s.Gap(6),
			s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(6),
		).Children(func() {
			ui.Dynamic(func() {
				stx := st.Overview.Get().Stats
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					dotBg := theme.Ok
					if !st.Connected.Get() {
						dotBg = theme.Bad
					}
					ui.Column().Style(s.Width(7), s.Height(7), s.Radius(4), s.Background(dotBg)).Children(func() {})
					theme.TextLabel("Rust 引擎", 12, theme.Text)
					ui.Column().Style(s.Grow(1)).Children(func() {})
					theme.TextLabel("运行 "+itoa(stx.ActiveTasks)+"  待批 "+itoa(stx.OpenGates), 11, theme.TextSub)
				})
				theme.Dim(trunc(st.Settings.EndpointText.Get(), 30))
			})
		})
	})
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
