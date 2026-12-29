package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func AttentionView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			items := st.Overview.Get().Attention.Items
			openG := st.Overview.Get().Stats.OpenGates

			ui.Row().Style(s.Gap(10), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				theme.CodeChip("待处理事项 " + itoa(len(items)))
				theme.CodeChip("未结门禁 " + itoa(openG))
				ui.Column().Style(s.Grow(1)).Children(func() {})
				theme.Btn("刷新收件箱", false, func() { st.RefreshOverview() })
			})

			if len(items) == 0 {
				theme.EmptyState(
					"现在不需要你介入",
					"后台 Super-agent 会按独立验收、失败分诊与自修复闭环推进。只有遇到高风险操作审批、语义停滞或预算上限时，这里才会出现待决事项。",
					"下达一个新目标",
					func() { st.SetTab("launch") },
				)
				return
			}

			for i := range items {
				attentionCard(st, items[i])
			}
		})
	})
}

func attentionCard(st *store.Store, it model.AttentionItem) {
	stripCol := theme.Warn
	tone := it.Severity
	switch it.Severity {
	case "critical", "high", "bad":
		stripCol = theme.Bad
	case "low", "ok":
		stripCol = theme.Ok
	}

	ui.Row().Style(
		s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Width(s.Fill), s.Align(s.Start),
	).Children(func() {
		// Severity left strip
		ui.Column().Style(s.Width(4), s.Height(118), s.Radius(3), s.Background(stripCol)).Children(func() {})

		ui.Column().Style(s.Grow(1), s.Padding(14), s.Gap(8)).Children(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				theme.SectionTitle(it.Title)
				ui.Row().Style(s.Gap(6)).Children(func() {
					kindLabel := map[string]string{
						"gate": "门禁审批", "permission": "权限审批", "stagnation": "语义停滞",
						"budget": "预算耗尽", "pool_exhausted": "目录池不足", "workflow_node_failed": "节点受阻",
					}[it.Kind]
					if kindLabel == "" {
						kindLabel = it.Kind
					}
					theme.Badge(kindLabel, tone)
					if it.RiskClass != "" {
						theme.Badge("风险 "+theme.StatusCN(it.RiskClass), it.RiskClass)
					}
				})
			})
			if it.Summary != "" {
				theme.TextLabel(trunc(it.Summary, 320), 12, theme.TextSub)
			}
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					if it.GateID != "" {
						if len(it.Choices) > 0 {
							for j, ch := range it.Choices {
								if j >= 3 {
									break
								}
								chCopy := ch
								primary := j == 0 && chCopy.ID != "abort" && chCopy.ID != "reject_once"
								theme.BtnSmall(chCopy.Label, primary, func() {
									st.ResolveGate(it.GateID, chCopy.ID, it.ActionDigest, it.Revision)
								})
							}
						} else {
							theme.BtnSmall("批准一次", true, func() { st.ResolveGate(it.GateID, "allow_once", it.ActionDigest, it.Revision) })
							theme.BtnSmall("拒绝", false, func() { st.ResolveGate(it.GateID, "reject_once", it.ActionDigest, it.Revision) })
						}
					}
					if it.TaskID != "" {
						tid := it.TaskID
						theme.BtnSmall("打开驾驶舱", false, func() { st.SelectTask(tid) })
					}
				})
				if it.ActionDigest != "" {
					d := it.ActionDigest
					if len(d) > 22 {
						d = d[:22] + "…"
					}
					theme.MonoText(d, 11, theme.TextMute)
				}
			})
		})
	})
}

func shortID(id string) string {
	if len(id) <= 8 {
		return id
	}
	return id[len(id)-6:]
}

func minInt(a, b int) int {
	if a < b {
		return a
	}
	return b
}
