package views

import (
	"time"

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
			// Native toast viewport (bottom-center, hover-pauses timers, Esc dismisses, stacks).
			ui.ToastViewport(nil)

			// Window-level shortcuts (alive for the whole root component).
			ui.Shortcut(ui.Cmd, ui.KeyK, st.OpenOmni)
			ui.Shortcut(ui.Cmd, ui.KeyB, func() {
				st.TV.SidebarOpen.Set(!st.TV.SidebarOpen.Get())
			})

			// Forward store notices to MyGo's native toast layer on the main thread.
			uic := ui.Current()
			lastNotice := st.Notice.Peek()
			firstWatch := true
			ui.Watch(st.Notice.Get, func(msg string, _ string) {
				if firstWatch {
					firstWatch = false
					lastNotice = msg
					return
				}
				if msg == "" || msg == lastNotice {
					return
				}
				lastNotice = msg
				typ := ""
				timeout := 3400 * time.Millisecond
				if st.NoticeTone.Peek() == "bad" {
					typ = "error"
					timeout = 5200 * time.Millisecond
				}
				uic.AddToast(ui.Toast{Title: msg, Type: typ, Timeout: timeout})
			})

			UnifiedTitleBar(st)

			ui.Row().Style(s.Grow(1), s.Width(s.Fill), s.Align(s.Start), s.Overflow(s.Clip)).Children(func() {
				// Animated collapsible sidebar shell (clips fixed-width inner content while width springs).
				ui.Column().Style(
					s.Height(s.Fill),
					s.Width(func() float32 {
						if st.TV.SidebarOpen.Get() {
							return 272
						}
						return 0
					}),
					s.Opacity(func() float32 {
						if st.TV.SidebarOpen.Get() {
							return 1
						}
						return 0
					}),
					s.Overflow(s.Clip),
					theme.TransWidth,
				).Children(func() {
					ui.Column().Style(s.Width(272), s.Height(s.Fill)).Children(func() {
						TaskSidebar(st)
					})
				})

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
						ui.Column().Style(s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
							ui.ScrollView().Style(s.Grow(1), s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
								ui.Column().Style(s.Padding(20), s.Gap(14), s.Width(s.Fill)).Children(func() {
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

			// Slim status strip
			ui.Row().Style(
				s.Background(theme.BgSide), s.BorderWidth(1, 0, 0, 0), s.BorderColor(theme.BorderSoft),
				s.PaddingX(14), s.PaddingY(4), s.Gap(10), s.Align(s.Center), s.Width(s.Fill),
			).Children(func() {
				ui.Dynamic(func() {
					txt := "已连接本机 wb-server"
					if !st.Connected.Get() {
						txt = "正在连接 wb-server…"
					}
					theme.Dim(txt)
				})
				theme.Dim("· ⌘K 快速发起 · ⌘B 切换侧栏")
				ui.Column().Style(s.Grow(1)).Children(func() {})
				theme.Dim("Rust wb-server · MyGo 原生 GPU")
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
