package views

import (
	"fmt"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	s "github.com/egoist/mygo/style"
		"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func OverviewView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			ui.Column().Style(s.Gap(4)).Children(func() {
				theme.Title("任务矩阵")
				theme.Muted("跨 Harness（omp / ACP agents）实时运行总览；点击任务标题进入驾驶舱。")
			})
			theme.Btn("新建任务", true, func() { st.SetTab("launch") })
		})

		ui.Row().Style(s.Gap(10), s.Width(s.Fill)).Children(func() {
			ui.Dynamic(func() {
				sx := st.Overview.Get().Stats
				metricCard("活跃任务", sx.ActiveTasks, "accent")
				metricCard("待审批门禁", sx.OpenGates, "warn")
				metricCard("已交付完成", sx.DoneTasks, "ok")
				metricCard("失败/取消", sx.FailedTasks, "bad")
			})
		})

		ui.Dynamic(func() {
			missions := st.Overview.Get().Missions
			if len(missions) == 0 {
				theme.Panel(func() {
					theme.Muted("当前还没有任务。点击右上角「新建任务」或按 Omni 发起第一个目标。")
				})
				return
			}
			for i := 0; i < minInt(len(missions), 60); i++ {
				missionRow(st, missions[i])
			}
		})
	})
}

func metricCard(label string, val int, tone string) ui.Element {
	fg, _ := theme.ToneColors(tone)
	card := ui.Column().Style(theme.CardBox, s.Grow(1), s.Gap(6)).Children(func() {
		theme.Muted(label)
		theme.TextLabel(fmt.Sprintf("%d", val), 24, fg)
	})
	return card
}

func missionRow(st *store.Store, t model.TaskSummary) {
	ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Padding(10), s.MarginBottom(6), s.Gap(6), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			theme.Btn(t.Title, false, func() { st.SelectTask(t.ID) })
			ui.Row().Style(s.Gap(6)).Children(func() {
				theme.Badge(t.DriverKind, "accent")
				theme.StatusBadge(t.Status)
			})
		})
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Width(s.Fill)).Children(func() {
			theme.Muted(trunc(t.EffectiveCWD, 70)+"  ·  "+t.Mode+"  ·  轮次 "+itoa(int(t.Attempt)))
			ui.Row().Style(s.Gap(6)).Children(func() {
				tid := t.ID
				theme.Btn("驾驶舱", false, func() { st.SelectTask(tid) })
				theme.Btn("Diff", false, func() { st.OpenDiffForTask(tid) })
			})
		})
	})
}

func trunc(s string, n int) string {
	r := []rune(s)
	if len(r) <= n { return s }
	return string(r[:n]) + "…"
}
