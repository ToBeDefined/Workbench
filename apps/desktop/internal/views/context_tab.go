package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func ContextTab(st *store.Store) {
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
		ui.Row().Style(s.PaddingX(16), s.PaddingY(9), s.Gap(6), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
			ui.Dynamic(func() {
				sub := st.TV.CtxSubTab.Get()
				theme.Pill("假设账本", sub != "dag" && sub != "capsule", func() { st.TV.CtxSubTab.Set("hypotheses") })
				theme.Pill("工作流 DAG", sub == "dag", func() { st.TV.CtxSubTab.Set("dag") })
				theme.Pill("Harness 胶囊交接", sub == "capsule", func() { st.TV.CtxSubTab.Set("capsule") })
			})
		})

		ui.Column().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
			ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
				ui.Column().Style(s.Padding(18), s.Gap(14), s.Width(s.Fill)).Children(func() {
					ui.Dynamic(func() {
						switch st.TV.CtxSubTab.Get() {
						case "dag":
							renderDagSection(st)
						case "capsule":
							renderCapsuleSection(st)
						default:
							renderHypothesesSection(st)
						}
					})
				})
			})
		})
	})
}

func renderHypothesesSection(st *store.Store) {
	m := st.Ledger.Get()
	theme.SectionTitle("假设账本")
	ui.Column().Style(s.Width(s.Fill), s.Gap(0), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(10), s.Background(theme.Card)).Children(func() {
		if len(m.Hypotheses) == 0 {
			ui.Column().Style(s.Padding(14)).Children(func() {
				theme.Muted("暂无假设记录")
			})
		}
		for i, h := range m.Hypotheses {
			hi := h
			ic := "clock"
			col := theme.Warn
			if hi.Status == "supported" {
				ic, col = "check-circle", theme.Ok
			} else if hi.Status == "rejected" {
				ic, col = "x", theme.Bad
			}
			bw := float32(1)
			if i == len(m.Hypotheses)-1 {
				bw = 0
			}
			ui.Row().Style(s.Width(s.Fill), s.Gap(11), s.Align(s.Start), s.Padding(14), s.BorderWidth(0, 0, bw, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
				theme.Icon(ic, 16, col).Style(s.PaddingY(2))
				ui.Column().Style(s.Grow(1), s.Gap(6)).Children(func() {
					ui.Row().Style(s.Gap(8), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
						theme.Badge(theme.StatusCN(hi.Status), theme.StatusTone(hi.Status))
						ui.Text(hi.Statement).Style(s.TextColor(theme.Text), s.FontSize(12.5), s.FontWeight(500))
					})
					if hi.Evidence != "" {
						theme.TextLabel(hi.Evidence, 12, theme.TextSub)
					}
				})
			})
		}
	})

	if len(m.Decisions) > 0 {
		theme.SectionTitle("决策记录")
		for _, d := range m.Decisions {
			theme.Panel(func() {
				theme.TextLabel(d.Title, 12.5, theme.Text)
				if d.Rationale != "" {
					theme.Muted(d.Rationale)
				}
			})
		}
	}
}

func renderDagSection(st *store.Store) {
	wns := st.Ledger.Get().WorkflowNodes
	if len(wns) == 0 {
		theme.EmptyState("layers", "这是单任务自主闭环", "开启「工作流编排」发起任务后，会在这里按 DAG 展示多个子任务与移动验证节点的并行执行与依赖关系。", "新建工作流任务", func() {
			st.LaunchMode.Set("workflow")
			st.OpenComposer()
		})
		return
	}
	theme.SectionTitle("DAG 工作流节点 (" + itoa(len(wns)) + ")")
	for _, wn := range wns {
		w := wn
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Padding(11), s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(6)).Children(func() {
			ui.Column().Style(s.Gap(4), s.Grow(1)).Children(func() {
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					theme.Badge(w.KindLabel, "violet")
					theme.TextLabel(w.Title, 12.5, theme.Text)
					theme.StatusBadge(w.Status)
				})
				if w.Summary != "" {
					theme.Muted(trunc(w.Summary, 110))
				}
			})
			if w.ChildTaskID != nil && *w.ChildTaskID != "" {
				cid := *w.ChildTaskID
				theme.BtnSmall("打开子任务", false, func() { st.SelectTask(cid) })
			}
		})
	}
}

func renderCapsuleSection(st *store.Store) {
	t := st.Ledger.Get().Task
	ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
		theme.TextLabel("当前 Harness:", 12, theme.TextSub)
		theme.CodeChip(t.DriverKind)
	})
	theme.Dim("打包目标、已完成进度与已证伪方案给下一个 Harness")

	ui.Row().Style(s.Gap(6), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			d := st.TV.CapsuleDriver.Get()
			theme.Pill("切到 omp-rpc", d == "omp-rpc", func() { st.TV.CapsuleDriver.Set("omp-rpc") })
			theme.Pill("切到 ACP Agent", d != "omp-rpc", func() { st.TV.CapsuleDriver.Set("acp-v1") })
		})
		ui.Column().Style(s.Grow(1)).Children(func() {})
		theme.BtnGhost("eye", "预览胶囊", func() { st.PreviewCapsule() })
		theme.BtnIcon("sparkles", "执行交接并续跑", true, func() {
			st.SwitchHarness(st.TV.CapsuleDriver.Get())
		})
	})

	ui.Dynamic(func() {
		if meta := st.TV.CapsuleMeta.Get(); meta != "" {
			theme.TextLabel(meta, 12, theme.AccentFg)
		}
		md := st.TV.CapsuleMD.Get()
		if md != "" {
			ui.Column().Style(s.Width(s.Fill), s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(10), s.Padding(16), s.MinHeight(280)).Children(func() {
				ui.Column().Style(s.Width(s.Fill)).Children(func() {
					markdown.View(md, &markdown.Options{Theme: theme.MarkdownTheme})
				})
			})
		} else {
			theme.Muted("先预览胶囊内容，确认后再执行交接。")
		}
	})
}
