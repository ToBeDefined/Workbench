package views

import (
	"path/filepath"
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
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
		s.Width(272), s.Height(s.Fill), s.Background(theme.BgSide),
		s.BorderWidth(0, 1, 0, 0), s.BorderColor(theme.BorderSoft), s.Align(s.Start),
	).Children(func() {
		// Brand header
		ui.Row().Style(s.PaddingX(16), s.PaddingY(14), s.Gap(10), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			ui.Column().Style(s.Width(25), s.Height(25), s.Radius(6), s.Background(theme.Accent), s.Align(s.Center), s.Justify(s.Center)).Children(func() {
				ui.Text("W").Style(s.Font(theme.MonoFont), s.TextColor(s.Hex("#FFFFFF")), s.FontSize(13.5), s.FontWeight(700))
			})
			ui.Text("Workbench").Style(s.TextColor(theme.Text), s.FontSize(14), s.FontWeight(600))
			ui.Column().Style(s.Grow(1)).Children(func() {})
			ui.Dynamic(func() {
				dot := theme.Bad
				if st.Connected.Get() {
					dot = theme.Ok
				}
				ui.Column().Style(s.Width(7), s.Height(7), s.Radius(4), s.Background(dot)).Children(func() {})
			})
		})

		// Primary CTA + board link
		ui.Column().Style(s.PaddingX(12), s.Gap(4), s.Width(s.Fill)).Children(func() {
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
				).Children(func() {
					ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
						theme.Icon("grid", 13.5, fg)
						ui.Text("全部任务看板").Style(s.TextColor(fg), s.FontSize(12), s.FontWeight(500))
					})
				})
			})
		})

		// Search & filter row
		ui.Column().Style(s.PaddingX(12), s.PaddingY(12), s.Gap(8), s.Width(s.Fill)).Children(func() {
			ui.TextInput(st.TV.TaskSearch).Placeholder("搜索任务、目标或目录…").Style(theme.InputBox, s.Width(s.Fill), s.Height(31), s.FontSize(12))
			ui.Dynamic(func() {
				f := st.TV.TaskFilter.Get()
				ui.Row().Style(s.Gap(4)).Children(func() {
					theme.Pill("全部", f == "all", func() { st.TV.TaskFilter.Set("all") }).Style(s.PaddingX(9), s.PaddingY(3))
					theme.Pill("待批", f == "gates", func() { st.TV.TaskFilter.Set("gates") }).Style(s.PaddingX(9), s.PaddingY(3))
					theme.Pill("活跃", f == "active", func() { st.TV.TaskFilter.Set("active") }).Style(s.PaddingX(9), s.PaddingY(3))
				})
			})
		})

		ui.Column().Style(s.Height(1), s.Width(s.Fill), s.Background(theme.BorderSoft)).Children(func() {})

		// Grouped task list
		ui.Column().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
			ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
				ui.Column().Style(s.PaddingY(6), s.Width(s.Fill)).Children(func() {
					ui.Dynamic(func() {
						groups := buildTaskGroups(st)
						total := 0
						for _, g := range groups {
							total += len(g.Tasks)
						}
						if total == 0 {
							ui.Column().Style(s.Padding(20), s.Gap(6)).Children(func() {
								theme.Muted("没有匹配的任务")
							})
							return
						}
						for _, g := range groups {
							grp := g
							if len(grp.Tasks) == 0 {
								continue
							}
							ui.Column().Style(s.Gap(2), s.PaddingY(5), s.Width(s.Fill)).Children(func() {
								ui.Row().Style(s.PaddingX(14), s.PaddingY(4), s.Align(s.Center), s.Gap(6), s.Width(s.Fill)).Children(func() {
									theme.Icon(grp.Icon, 12, groupToneColor(grp.Tone))
									ui.Text(grp.Title).Style(s.TextColor(groupToneColor(grp.Tone)), s.FontSize(11), s.FontWeight(600))
									ui.Column().Style(s.Grow(1)).Children(func() {})
									ui.Text(itoa(len(grp.Tasks))).Style(s.TextColor(theme.TextMute), s.FontSize(10.5))
								})
								for _, t := range grp.Tasks {
									taskNavRow(st, t)
								}
							})
						}
					})
				})
			})
		})

		// Bottom utility dock: flat equal-width icon buttons, zero outlines
		ui.Row().Style(
			s.Height(56), s.Width(s.Fill), s.Background(theme.BgSide),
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
			// avoid double counting same gate already in ov.OpenGates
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
	_ = gateCounts
	return []taskGroup{
		{Title: "需要你处理", Icon: "alert", Tone: "warn", Tasks: attention},
		{Title: "进行中", Icon: "zap", Tone: "accent", Tasks: active},
		{Title: "已完成", Icon: "check", Tone: "muted", Tasks: done},
		{Title: "未通过", Icon: "x", Tone: "muted", Tasks: failed},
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
	ui.Column().Style(s.PaddingX(8), s.Width(s.Fill)).Children(func() {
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
				s.Align(s.Start), s.Hover(s.Background(theme.HoverBg)),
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
