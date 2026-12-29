package views

import (
	"github.com/egoist/mygo/ui"
	s "github.com/egoist/mygo/style"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func AttentionView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			ui.Column().Style(s.Gap(4)).Children(func() {
				theme.Title("待你处理")
				theme.Muted("只呈现需要你判断的事项：其余任务由 Super-agent 自主验收、分诊与自修复推进。")
			})
			ui.Dynamic(func() {
				n := len(st.Overview.Get().Attention.Items)
				theme.Badge(itoa(n)+" 项待办", map[bool]string{true: "warn", false: "ok"}[n > 0])
			})
		})

		ui.Dynamic(func() {
			items := st.Overview.Get().Attention.Items
			if len(items) == 0 {
				theme.Panel(func() {
					theme.SectionTitle("一切顺利，当前没有需要你介入的事项")
					theme.Muted("下达目标后，Super-agent 会自动完成设计、实现、独立验收与自修复；只有遇到风险门禁或停滞才会出现在这里。")
					theme.Btn("下达新任务", true, func() { st.SetTab("launch") })
				})
				return
			}
			for i := range items {
				it := items[i]
				attentionCard(st, it, i)
			}
		})
	})
}

func attentionCard(st *store.Store, it model.AttentionItem, idx int) {
	borderCol := theme.Border
	if it.Severity == "critical" || it.Severity == "high" { borderCol = theme.Bad } else { borderCol = theme.Warn }
	_ = borderCol

	ui.Column().Style(theme.CardBox, s.BorderColor(theme.Border), s.Gap(8)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Gap(8)).Children(func() {
			theme.SectionTitle(it.Title)
			ui.Row().Style(s.Gap(6)).Children(func() {
				kindLabel := map[string]string{"gate": "门禁审批", "stagnation": "语义停滞", "anti_cheat": "防篡改拦截", "budget": "预算耗尽", "pool_exhausted": "目录池不足"}[it.Kind]
				if kindLabel == "" { kindLabel = it.Kind }
				theme.Badge(kindLabel, it.Severity)
			})
		})
		if it.Summary != "" { theme.Muted(it.Summary) }
		if it.ActionDigest != "" {
			theme.TextLabel("TOCTOU 动作指纹 "+it.ActionDigest[:minInt(18, len(it.ActionDigest))]+"…", 11, theme.TextMute)
		}
		ui.Row().Style(s.Gap(8), s.PaddingY(4)).Children(func() {
			if it.GateID != "" {
				if len(it.Choices) > 0 {
					for j, ch := range it.Choices {
						if j >= 3 { break }
						cid := ch.ID
						isReject := cid == "reject_once" || cid == "abort"
						_ = isReject
						primary := j == 0 && !isReject
						chCopy := ch
						theme.Btn(chCopy.Label, primary, func() {
							rev := it.Revision
							st.ResolveGate(it.GateID, chCopy.ID, it.ActionDigest, rev)
						})
					}
				} else {
					theme.Btn("批准", true, func() { st.ResolveGate(it.GateID, "allow_once", it.ActionDigest, it.Revision) })
					theme.Btn("拒绝", false, func() { st.ResolveGate(it.GateID, "reject_once", it.ActionDigest, it.Revision) })
				}
			}
			if it.TaskID != "" {
				tid := it.TaskID
				theme.Btn("打开驾驶舱 ("+shortID(tid)+")", false, func() { st.SelectTask(tid) })
			}
		})
	})
	_ = idx
}

func shortID(id string) string {
	if len(id) <= 8 { return id }
	return id[len(id)-6:]
}

func minInt(a, b int) int {
	if a < b { return a }
	return b
}
