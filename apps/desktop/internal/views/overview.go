package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func BoardView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			sx := st.Overview.Get().Stats
			ui.Row().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
				theme.KpiTile("进行中任务", sx.ActiveTasks, "正在后台自主推进", "accent")
				theme.KpiTile("待审批门禁", sx.OpenGates, "需要你拍板的数量", "warn")
				theme.KpiTile("已完成交付", sx.DoneTasks, "已通过独立验收", "ok")
				theme.KpiTile("失败或停滞", sx.FailedTasks, "点击任务查看原因", "bad")
			})
		})

		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
				ui.Dynamic(func() {
					f := st.OverviewFilter.Get()
					ui.Row().Style(s.Gap(5)).Children(func() {
						theme.Pill("全部", f == "all", func() { st.OverviewFilter.Set("all") })
						theme.Pill("运行中", f == "active", func() { st.OverviewFilter.Set("active") })
						theme.Pill("待审批", f == "gate", func() { st.OverviewFilter.Set("gate") })
						theme.Pill("已完成", f == "done", func() { st.OverviewFilter.Set("done") })
						theme.Pill("异常", f == "bad", func() { st.OverviewFilter.Set("bad") })
					})
				})
				theme.BtnIcon("refresh", "刷新", false, func() { st.RefreshOverview() }).Style(s.PaddingY(4))
			})
		})

		ui.Dynamic(func() {
			missions := filterMissions(st.Overview.Get().Missions, st.OverviewFilter.Get())
			if len(missions) == 0 {
				theme.EmptyState("inbox", "还没有任务", "下达第一个目标后，Super-agent 会在后台实现、独立验证并自修复，你随时可以打开看结果。", "新建任务", st.OpenComposer)
				return
			}
			ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Width(s.Fill)).Children(func() {
				ui.Row().Style(s.Background(theme.BgTop), s.PaddingX(14), s.PaddingY(8), s.Gap(12), s.Width(s.Fill), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
					bHead("状态", 96)
					bHead("任务目标与目录", -1)
					bHead("Harness", 140)
					bHead("轮次", 64)
					bHead("", 84)
				})
				for i := 0; i < minInt(len(missions), 80); i++ {
					t := missions[i]
					tid := t.ID
					ui.Row().Style(s.PaddingX(14), s.PaddingY(10), s.Gap(12), s.Align(s.Center), s.Width(s.Fill), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Hover(s.Background(theme.HoverBg))).Children(func() {
						ui.Column().Style(s.Width(96)).Children(func() { theme.StatusBadge(t.Status) })
						ui.Column().Style(s.Grow(1), s.Gap(2)).Children(func() {
							theme.TextLabel(trunc(t.Title, 62), 12.5, theme.Text)
							theme.MonoText(trunc(t.EffectiveCWD, 64), 11, theme.TextMute)
						})
						ui.Column().Style(s.Width(140)).Children(func() { theme.CodeChip(t.DriverKind) })
						ui.Column().Style(s.Width(64)).Children(func() {
							theme.TextLabel(itoa(int(t.Attempt))+"/"+itoa(int(t.MaxAttempts)), 12, theme.TextSub)
						})
						ui.Column().Style(s.Width(84)).Children(func() {
							theme.BtnSmall("打开", false, func() { st.SelectTask(tid) })
						})
					})
				}
			})
		})
	})
}

func bHead(label string, w float32) {
	txt := func() { ui.Text(label).Style(s.TextColor(theme.TextSub), s.FontSize(11), s.FontWeight(500)) }
	if w > 0 {
		ui.Column().Style(s.Width(w)).Children(txt)
	} else {
		ui.Column().Style(s.Grow(1)).Children(txt)
	}
}

func filterMissions(ms []model.TaskSummary, f string) []model.TaskSummary {
	if f == "" || f == "all" {
		return ms
	}
	out := []model.TaskSummary{}
	for _, m := range ms {
		switch f {
		case "active":
			if m.Status == "running" || m.Status == "verifying" || m.Status == "repairing" || m.Status == "ready" {
				out = append(out, m)
			}
		case "gate":
			if m.Status == "waiting_gate" {
				out = append(out, m)
			}
		case "done":
			if m.Status == "done" {
				out = append(out, m)
			}
		case "bad":
			if m.Status == "failed" || m.Status == "stagnated" || m.Status == "budget_exhausted" || m.Status == "cancelled" {
				out = append(out, m)
			}
		}
	}
	return out
}

func trunc(s string, n int) string {
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n]) + "…"
}

func minInt(a, b int) int {
	if a < b {
		return a
	}
	return b
}
