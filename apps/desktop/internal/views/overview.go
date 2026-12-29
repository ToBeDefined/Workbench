package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func OverviewView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			sx := st.Overview.Get().Stats
			ui.Row().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
				theme.KpiTile("进行中任务", sx.ActiveTasks, "自主实现与自修复闭环中", "accent")
				theme.KpiTile("待审批门禁", sx.OpenGates, "等待你裁决的数量", "warn")
				theme.KpiTile("已完成交付", sx.DoneTasks, "通过 Core 独立验收", "ok")
				theme.KpiTile("失败或异常", sx.FailedTasks, "需要查看现场与原因", "bad")
			})
		})

		// Filter + toolbar
		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.Dynamic(func() {
					f := st.OverviewFilter.Get()
					ui.Row().Style(s.Gap(6)).Children(func() {
						theme.Pill("全部", f == "all", func() { st.OverviewFilter.Set("all") })
						theme.Pill("运行中", f == "active", func() { st.OverviewFilter.Set("active") })
						theme.Pill("待审批", f == "gate", func() { st.OverviewFilter.Set("gate") })
						theme.Pill("已完成", f == "done", func() { st.OverviewFilter.Set("done") })
						theme.Pill("异常停滞", f == "bad", func() { st.OverviewFilter.Set("bad") })
					})
				})
				theme.Btn("刷新列表", false, func() { st.RefreshOverview() })
			})
		})

		ui.Dynamic(func() {
			missions := filterMissions(st.Overview.Get().Missions, st.OverviewFilter.Get())
			if len(missions) == 0 {
				theme.EmptyState(
					"当前筛选下没有任务",
					"可以直接下达一个任务，Super-agent 会在后台完成实现、独立验证与失败自修复。",
					"前往新建任务",
					func() { st.SetTab("launch") },
				)
				return
			}

			// Structured hairline table panel
			ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Width(s.Fill)).Children(func() {
				// Table header
				ui.Row().Style(s.Background(theme.BgTop), s.PaddingX(14), s.PaddingY(9), s.Gap(12), s.Width(s.Fill), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
					headerCol("状态", 92)
					headerCol("任务目标与目录", -1)
					headerCol("Harness / 模式", 170)
					headerCol("轮次", 64)
					headerCol("操作", 136)
				})
				for i := 0; i < minInt(len(missions), 80); i++ {
					missionRow(st, missions[i], i < minInt(len(missions), 80)-1)
				}
			})
		})
	})
}

func headerCol(label string, w float32) {
	if w > 0 {
		ui.Column().Style(s.Width(w)).Children(func() {
			ui.Text(label).Style(s.TextColor(theme.TextSub), s.FontSize(11), s.FontWeight(600))
		})
	} else {
		ui.Column().Style(s.Grow(1)).Children(func() {
			ui.Text(label).Style(s.TextColor(theme.TextSub), s.FontSize(11), s.FontWeight(600))
		})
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

func missionRow(st *store.Store, t model.TaskSummary, last bool) {
	var bw float32 = 1
	if !last {
		bw = 0
	}
	ui.Column().Style(s.BorderWidth(0, 0, float32(bw), 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.PaddingX(14), s.PaddingY(11), s.Gap(12), s.Align(s.Center), s.Width(s.Fill), s.Hover(s.Background(theme.HoverBg))).Children(func() {
			ui.Column().Style(s.Width(92)).Children(func() { theme.StatusBadge(t.Status) })
			ui.Column().Style(s.Grow(1), s.Gap(3)).Children(func() {
				theme.TextLabel(trunc(t.Title, 64), 13, theme.Text)
				theme.MonoText(trunc(t.EffectiveCWD, 68), 11, theme.TextMute)
			})
			ui.Column().Style(s.Width(170), s.Gap(4)).Children(func() {
				theme.CodeChip(t.DriverKind)
				theme.Muted(t.Mode)
			})
			ui.Column().Style(s.Width(64)).Children(func() {
				theme.TextLabel(itoa(int(t.Attempt))+" / "+itoa(int(t.MaxAttempts)), 12, theme.TextSub)
			})
			ui.Column().Style(s.Width(136)).Children(func() {
				ui.Row().Style(s.Gap(6)).Children(func() {
					tid := t.ID
					theme.BtnSmall("驾驶舱", false, func() { st.SelectTask(tid) })
					theme.BtnSmall("Diff", false, func() { st.OpenDiffForTask(tid) })
				})
			})
		})
	})
}

func trunc(s string, n int) string {
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n]) + "…"
}
