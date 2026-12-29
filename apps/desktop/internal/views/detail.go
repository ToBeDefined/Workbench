package views

import (
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
	s "github.com/egoist/mygo/style"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func DetailView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			tid := st.SelectedID.Get()
			if tid == "" {
				theme.Panel(func() {
					theme.SectionTitle("尚未选择任务")
					theme.Muted("在任务矩阵点击任意任务，或下达一个新任务后自动进入驾驶舱。")
					theme.Btn("查看任务矩阵", true, func() { st.SetTab("overview") })
				})
				return
			}

			m := st.Ledger.Get()
			t := m.Task
			title := t.Title
			if title == "" { title = tid }

			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.Column().Style(s.Gap(4)).Children(func() {
					theme.Title(title)
					ui.Row().Style(s.Gap(6)).Children(func() {
						theme.StatusBadge(t.Status)
						theme.Badge("模式 "+m.Mode, "accent")
						theme.Badge(t.DriverKind, "muted")
					})
				})
				ui.Row().Style(s.Gap(6)).Children(func() {
					theme.Btn("查看代码 Diff", true, func() { st.OpenDiffForTask(tid) })
					theme.Btn("取消任务", false, func() { st.CancelTask(tid) })
				})
			})

			theme.Panel(func() {
				theme.SectionTitle("任务目标")
				theme.Muted(t.Objective)
				theme.Muted("目录: "+t.EffectiveCWD+"  ·  轮次 "+itoa(int(t.Attempt))+"/"+itoa(int(t.MaxAttempts)))
			})

			// Stream & live activity
			ui.Dynamic(func() {
				stream := st.StreamText.Get()
				if stream != "" {
					ui.Column().Style(theme.CardBox, s.Gap(6)).Children(func() {
						theme.SectionTitle("实时生成中…")
						ui.Column().Style(s.Height(120)).Children(func() {
							markdown.View(stream, &markdown.Options{})
						})
					})
				}
			})

			// Window actions & cross-harness switch
			ui.Row().Style(s.Gap(8)).Children(func() {
				theme.Btn("切到 omp-rpc (带胶囊)", false, func() { st.SwitchHarness("omp-rpc") })
				theme.Btn("切到 ACP Harness (带胶囊)", false, func() { st.SwitchHarness("acp-v1") })
				theme.Btn("刷新账本", false, func() { st.RefreshLedger() })
			})

			// Steer arbitration box
			ui.Column().Style(theme.CardBox, s.Gap(8)).Children(func() {
				ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
					theme.SectionTitle("运行中插话（Core 仲裁保护，不抢 writer）")
					ui.Dynamic(func() {
						sq := st.Ledger.Get().SteerQueue
						theme.Muted(map[bool]string{true: "回合进行中 · 排队 ", false: "空闲 · 排队 "}[sq.TurnInFlight] + itoa(int(sq.QueuedCount)) + " 条")
					})
				})
				ui.Dynamic(func() {
					sm := st.SteerMode.Get()
					theme.Pill("自动排队 (推荐)", sm == "auto", func() { st.SteerMode.Set("auto") })
					theme.Pill("立即插话 steer", sm == "steer", func() { st.SteerMode.Set("steer") })
					theme.Pill("打断重来 interrupt", sm == "interrupt", func() { st.SteerMode.Set("interrupt") })
				})
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					ui.TextInput(st.SteerText).Placeholder("补充约束、纠正方向或追加要求…").Style(theme.InputBox, s.Grow(1), s.Height(34))
					theme.Btn("发送插话", true, func() { st.SubmitSteer() })
				})
			})

			// Two-column ledgers
			ui.Row().Style(s.Gap(12), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
				// Hypotheses + Plan
				ui.Column().Style(s.Grow(1), s.Gap(12)).Children(func() {
					ui.Column().Style(theme.CardBox).Children(func() {
						ui.Dynamic(func() {
							hs := st.Ledger.Get().Hypotheses
							theme.SectionTitle("假设账本（防重走死路）· "+itoa(len(hs))+" 条")
							if len(hs) == 0 { theme.Muted("首轮被独立验收拦截或 agent 记录假设后在此沉淀。") }
							for i := 0; i < minInt(len(hs), 10); i++ {
								h := hs[i]
								ui.Column().Style(s.Gap(3), s.PaddingY(4), s.BorderWidth(1), s.BorderColor(theme.Border)).Children(func() {
									ui.Row().Style(s.Gap(8)).Children(func() {
										theme.Badge(theme.StatusCN(h.Status), theme.StatusTone(h.Status))
										theme.Muted(h.Statement)
									})
									if h.Evidence != "" { theme.Muted("证据: "+trunc(h.Evidence, 120)) }
								})
							}
						})
					})

					ui.Column().Style(theme.CardBox).Children(func() {
						ui.Dynamic(func() {
							ps := st.Ledger.Get().Plan
							theme.SectionTitle("计划与工作单元")
							if len(ps) == 0 { theme.Muted("暂无计划步骤") }
							for _, p := range ps {
								pi := p
								ui.Row().Style(s.Justify(s.SpaceBetween), s.PaddingY(3)).Children(func() {
									theme.Muted(pi.Title)
									theme.Badge(theme.StatusCN(pi.Status), theme.StatusTone(pi.Status))
								})
							}
						})
					})
				})

				// Verifications + Decisions
				ui.Column().Style(s.Grow(1), s.Gap(12)).Children(func() {
					ui.Column().Style(theme.CardBox).Children(func() {
						ui.Dynamic(func() {
							vs := st.Ledger.Get().Verifications
							theme.SectionTitle("Core 独立验收记录")
							if len(vs) == 0 { theme.Muted("尚未触发 Core 独立验收。") }
							for i := 0; i < minInt(len(vs), 6); i++ {
								v := vs[i]
								ui.Row().Style(s.Justify(s.SpaceBetween), s.PaddingY(3)).Children(func() {
									theme.Badge(theme.StatusCN(v.Status), theme.StatusTone(v.Status))
									theme.Muted(trunc(v.Verification.Summary, 60))
								})
							}
						})
					})

					ui.Column().Style(theme.CardBox).Children(func() {
						ui.Dynamic(func() {
							ds := st.Ledger.Get().Decisions
							theme.SectionTitle("决策记录")
							if len(ds) == 0 { theme.Muted("暂无方案转向决策记录") }
							for i := 0; i < minInt(len(ds), 6); i++ {
								d := ds[i]
								theme.Muted("• "+d.Title)
							}
						})
					})
				})
			})
		})
	})
}
