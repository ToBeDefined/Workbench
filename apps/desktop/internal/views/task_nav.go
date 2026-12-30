package views

import (
	"path/filepath"
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/components"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

type taskGroup struct {
	Title string
	Icon  string
	Tone  string
	Tasks []model.TaskSummary
}

func TaskSidebar(st *store.Store) {
	ui.Column().Style(
		s.Width(s.Fill), s.Height(s.Fill), s.Background(theme.BgSide),
		s.BorderWidth(0, 1, 0, 0), s.BorderColor(theme.BorderSoft), s.Align(s.Start),
	).Children(func() {
		// Compact top actions
		ui.Column().Style(s.PaddingX(12), s.PaddingY(10), s.Gap(6), s.Width(s.Fill)).Children(func() {
			theme.BtnIcon("plus", "新建任务", true, st.OpenComposer).Style(s.Width(s.Fill), s.AlignSelf(s.Stretch), s.PaddingY(7), s.Radius(7))
			ui.Dynamic(func() {
				isBoard := st.ActiveTab.Get() == "board" || (st.ActiveTab.Get() == "task" && st.SelectedID.Get() == "")
				bg := s.RGBA(0, 0, 0, 0)
				fg := theme.TextSub
				if isBoard {
					bg = theme.CardAlt
					fg = theme.Text
				}
				ui.Button("").Label("全部任务看板").OnClick(func() {
					st.SelectedID.Set("")
					st.SetTab("board")
				}).Style(
					s.Width(s.Fill), s.Background(bg), s.BorderWidth(0), s.Radius(6),
					s.PaddingX(10), s.PaddingY(6), s.Align(s.Center), s.Hover(s.Background(theme.HoverBg)),
					theme.TransHover, s.Pressed(s.Scale(0.98)),
				).Children(func() {
					ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
						theme.Icon("grid", 13.5, fg)
						ui.Text("全部任务看板").Style(s.TextColor(fg), s.FontSize(12), s.FontWeight(500))
					})
				})
			})
		})

		// Search & sliding filter pills
		ui.Column().Style(s.PaddingX(12), s.PaddingY(2), s.Gap(8), s.Width(s.Fill)).Children(func() {
			ui.TextInput(st.TV.TaskSearch).Placeholder("搜索任务、目标或目录…").Style(theme.InputBox, s.Width(s.Fill), s.Height(31), s.FontSize(12))
			components.SlidingPills("任务过滤", st.TV.TaskFilter, []string{"all", "gates", "active"}, []string{"全部", "待批", "活跃"}).Style(s.AlignSelf(s.Start))
		})

		ui.Column().Style(s.Height(1), s.Width(s.Fill), s.Background(theme.BorderSoft), s.MarginY(8)).Children(func() {})

		// Grouped task list: each group keeps stable ui.For identity so rows glide on reorder.
		ui.Column().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
			ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
				ui.Column().Style(s.PaddingY(2), s.Width(s.Fill)).Children(func() {
					for gi := 0; gi < 4; gi++ {
						groupSection(st, gi)
					}
					ui.Dynamic(func() {
						if allGroupCount(st) == 0 {
							ui.Column().Style(s.Padding(20)).Children(func() {
								theme.Muted("没有匹配的任务")
							})
						}
					})
				})
			})
		})

		// Bottom utility dock: flat equal-width icon buttons with smooth hover/press motion.
		ui.Row().Style(
			s.Height(54), s.Width(s.Fill), s.Background(theme.BgSide),
			s.BorderWidth(1, 0, 0, 0), s.BorderColor(theme.BorderSoft),
			s.PaddingX(8), s.PaddingY(6), s.Align(s.Center), s.Gap(4),
		).Children(func() {
			ui.Dynamic(func() {
				cur := st.ActiveTab.Get()
				utilBtn("layers", "资源", cur == "pool", func() { st.SetTab("pool") })
				utilBtn("pr", "MR", cur == "mr", func() { st.SetTab("mr") })
				utilBtn("file", "代码", cur == "code", func() { st.SetTab("code") })
				utilBtn("sliders", "设置", cur == "settings", func() { st.SetTab("settings") })
			})
		})
	})
}

func utilBtn(iconName, label string, active bool, fn func()) {
	fg := theme.TextMute
	bg := s.RGBA(0, 0, 0, 0)
	if active {
		fg = theme.AccentFg
		bg = theme.AccentSoft
	}
	ui.Button("").Label(label).OnClick(fn).Style(
		s.Grow(1), s.Height(s.Fill), s.Background(bg), s.BorderWidth(0), s.Radius(6),
		s.Align(s.Center), s.Justify(s.Center), s.Hover(s.Background(theme.HoverBg)),
		theme.TransHover, s.Pressed(s.Scale(0.95)),
	).Children(func() {
		ui.Column().Style(s.Align(s.Center), s.Justify(s.Center), s.Gap(3)).Children(func() {
			theme.Icon(iconName, 15, fg)
			ui.Text(label).Style(s.TextColor(fg), s.FontSize(10))
		})
	})
}

func groupToneColor(tone string) s.Color {
	switch tone {
	case "warn":
		return theme.Warn
	case "accent":
		return theme.AccentFg
	case "bad":
		return theme.Bad
	default:
		return theme.TextSub
	}
}

func groupMeta(idx int) taskGroup {
	metas := [4]taskGroup{
		{Title: "需要你处理", Icon: "alert", Tone: "warn"},
		{Title: "进行中", Icon: "zap", Tone: "accent"},
		{Title: "已完成", Icon: "check", Tone: "muted"},
		{Title: "未通过", Icon: "x", Tone: "muted"},
	}
	return metas[idx]
}

func groupTasks(st *store.Store, idx int) []model.TaskSummary {
	return buildTaskGroups(st)[idx].Tasks
}

func allGroupCount(st *store.Store) int {
	n := 0
	for _, g := range buildTaskGroups(st) {
		n += len(g.Tasks)
	}
	return n
}

func groupSection(st *store.Store, idx int) {
	g := groupMeta(idx)
	ui.Column().Style(s.Gap(2), s.PaddingY(4), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			list := groupTasks(st, idx)
			if len(list) == 0 {
				return
			}
			ui.Row().Style(s.PaddingX(14), s.PaddingY(4), s.Align(s.Center), s.Gap(6), s.Width(s.Fill)).Children(func() {
				theme.Icon(g.Icon, 12, groupToneColor(g.Tone))
				ui.Text(g.Title).Style(s.TextColor(groupToneColor(g.Tone)), s.FontSize(11), s.FontWeight(600))
				ui.Column().Style(s.Grow(1)).Children(func() {})
				ui.Text(itoa(len(list))).Style(s.TextColor(theme.TextMute), s.FontSize(10.5))
			})
		})
		ui.For(func() []model.TaskSummary { return groupTasks(st, idx) }, func(t model.TaskSummary) string { return t.ID }, func(t model.TaskSummary) {
			taskNavRow(st, t)
		})
	})
}

func buildTaskGroups(st *store.Store) []taskGroup {
	ov := st.Overview.Get()
	f := st.TV.TaskFilter.Get()
	q := strings.ToLower(strings.TrimSpace(st.TV.TaskSearch.Get()))

	gateCounts := map[string]int{}
	for _, g := range ov.OpenGates {
		if g.TaskID != nil {
			gateCounts[*g.TaskID]++
		}
	}
	for _, g := range st.Gates.Get() {
		if g.Status == "open" && g.TaskID != nil {
			found := false
			for _, og := range ov.OpenGates {
				if og.ID == g.ID {
					found = true
					break
				}
			}
			if !found {
				gateCounts[*g.TaskID]++
			}
		}
	}

	attention, active, done, failed := []model.TaskSummary{}, []model.TaskSummary{}, []model.TaskSummary{}, []model.TaskSummary{}
	for _, t := range ov.Missions {
		blob := strings.ToLower(t.Title + " " + t.Objective + " " + t.EffectiveCWD)
		if q != "" && !strings.Contains(blob, q) {
			continue
		}
		isAtt := t.Status == "waiting_gate" || t.Status == "stagnated" || t.Status == "budget_exhausted" || gateCounts[t.ID] > 0
		if f == "gates" && !isAtt {
			continue
		}
		if f == "active" && !(t.Status == "running" || t.Status == "repairing" || t.Status == "verifying" || t.Status == "ready" || isAtt) {
			continue
		}

		switch {
		case isAtt:
			attention = append(attention, t)
		case t.Status == "running" || t.Status == "repairing" || t.Status == "verifying" || t.Status == "ready" || t.Status == "queued_lease":
			active = append(active, t)
		case t.Status == "done":
			done = append(done, t)
		default:
			failed = append(failed, t)
		}
	}
	return []taskGroup{
		{Tasks: attention},
		{Tasks: active},
		{Tasks: done},
		{Tasks: failed},
	}
}

func taskNavRow(st *store.Store, t model.TaskSummary) {
	iconName := "clock"
	iconCol := theme.TextMute
	stTxtCol := theme.TextSub
	switch t.Status {
	case "done":
		iconName = "check-circle"
		iconCol = theme.Ok
	case "running", "repairing", "verifying":
		iconName = "zap"
		iconCol = theme.AccentFg
		stTxtCol = theme.AccentFg
	case "waiting_gate", "stagnated", "budget_exhausted":
		iconName = "alert"
		iconCol = theme.Warn
		stTxtCol = theme.Warn
	case "failed", "cancelled":
		iconName = "x"
		iconCol = theme.Bad
		stTxtCol = theme.Bad
	}
	proj := filepath.Base(strings.TrimRight(t.EffectiveCWD, "/"))
	if proj == "" || proj == "." {
		proj = "本地目录"
	}
	title := t.Title
	if title == "" {
		title = t.Objective
	}

	tid := t.ID
	ui.Column().Style(
		s.PaddingX(8), s.Width(s.Fill),
		s.Enter(s.Opacity(0), s.X(-8)),
		s.Exit(s.Opacity(0)),
		theme.TransRowMove,
	).Children(func() {
		ui.Dynamic(func() {
			selBg := s.RGBA(0, 0, 0, 0)
			barC := s.RGBA(0, 0, 0, 0)
			titleC := s.Hex("#D8DFEA")
			if st.ActiveTab.Get() == "task" && st.SelectedID.Get() == tid {
				selBg = s.Hex("#18253A")
				barC = theme.Accent
				titleC = s.Hex("#FFFFFF")
			}
			ui.Button("").Label(trunc(title, 40)).OnClick(func() { st.SelectTask(tid) }).Style(
				s.Width(s.Fill), s.Background(selBg), s.BorderWidth(0), s.Radius(6), s.Padding(0),
				s.Align(s.Start), s.Hover(s.Background(theme.HoverBg)), theme.TransColor,
			).Children(func() {
				ui.Row().Style(s.Width(s.Fill), s.Align(s.Start), s.Padding(0)).Children(func() {
					ui.Column().Style(s.Width(2.5), s.Height(46), s.Background(barC), s.Radius(2)).Children(func() {})
					ui.Row().Style(s.Gap(8), s.Align(s.Start), s.Grow(1), s.PaddingX(8), s.PaddingY(8)).Children(func() {
						theme.Icon(iconName, 13.5, iconCol).Style(s.PaddingY(2))
						ui.Column().Style(s.Grow(1), s.Gap(4)).Children(func() {
							ui.Text(trunc(title, 22)).Style(s.TextColor(titleC), s.FontSize(12.5), s.FontWeight(500), s.NoWrap(true))
							ui.Row().Style(s.Gap(5), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
								ui.Text(theme.StatusCN(t.Status)).Style(s.TextColor(stTxtCol), s.FontSize(10.5))
								theme.Dim("· " + trunc(proj, 14))
								ui.Column().Style(s.Grow(1)).Children(func() {})
								if t.Status == "running" || t.Status == "repairing" || t.Status == "verifying" {
									theme.Dim(itoa(int(t.Attempt)) + " 轮")
								}
							})
						})
					})
				})
			})
		})
	})
}
