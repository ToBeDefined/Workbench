package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func DetailView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			tid := st.SelectedID.Get()
			if tid == "" {
				theme.EmptyState("尚未选择任务", "在任务矩阵中点击「驾驶舱」进入任意任务详情，或直接发起一个新目标。", "查看任务矩阵", func() { st.SetTab("overview") })
				return
			}
			renderTaskHeader(st, st.Ledger.Get(), tid)
			theme.StageBar(st.Ledger.Get().Task.Status, st.Ledger.Get().Task.Attempt)
			renderDetailSubTabs(st, tid)
			renderDetailSubContent(st, tid)
		})

		// Always-available steer composer at bottom of cockpit
		renderSteerBar(st)
	})
}

func renderTaskHeader(st *store.Store, m model.Mission, tid string) {
	t := m.Task
	title := t.Title
	if title == "" {
		title = tid
	}

	theme.Panel(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			ui.Column().Style(s.Gap(6), s.Grow(1)).Children(func() {
				ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
					theme.Title(trunc(title, 44))
					theme.StatusBadge(t.Status)
				})
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					theme.CodeChip(t.DriverKind)
					theme.CodeChip("mode:" + m.Mode)
					theme.CodeChip("profile:" + t.AutonomyProfile)
					theme.MonoText("轮次 "+itoa(int(t.Attempt))+"/"+itoa(int(t.MaxAttempts)), 11, theme.TextSub)
				})
			})
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				theme.Btn("查看代码 Diff", true, func() { st.OpenDiffForTask(tid) })
				theme.DangerBtn("取消任务", func() { st.CancelTask(tid) })
			})
		})

		theme.Divider()

		theme.TextLabel(t.Objective, 13, theme.Text)
		theme.KVMono("工作目录", t.EffectiveCWD)
		theme.KVMono("任务 ID", t.ID)

		ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
			theme.Muted("跨 Harness 胶囊交接：")
			theme.BtnSmall("切到 omp-rpc", false, func() { st.SwitchHarness("omp-rpc") })
			theme.BtnSmall("切到 ACP Agent", false, func() { st.SwitchHarness("acp-v1") })
			ui.Column().Style(s.Grow(1)).Children(func() {})
			theme.BtnSmall("刷新账本", false, func() { st.RefreshLedger(); st.LoadMobileRunsFor(tid) })
		})
	})
}

func renderDetailSubTabs(st *store.Store, tid string) {
	ui.Row().Style(s.Gap(8), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
		ui.Dynamic(func() {
			cur := st.DetailTab.Get()
			theme.Pill("计划与假设", cur == "plan", func() { st.DetailTab.Set("plan") })
			theme.Pill("验收与移动证据", cur == "verify", func() {
				st.DetailTab.Set("verify")
				st.LoadMobileRunsFor(tid)
			})
			theme.Pill("工作流与决策", cur == "workflow", func() { st.DetailTab.Set("workflow") })
			theme.Pill("门禁记录", cur == "gates", func() { st.RefreshGates(); st.DetailTab.Set("gates") })
		})
	})
}

func renderDetailSubContent(st *store.Store, tid string) {
	ui.Dynamic(func() {
		switch st.DetailTab.Get() {
		case "plan":
			renderPlanAndHypotheses(st)
		case "verify":
			renderVerifyAndMobile(st, tid)
		case "workflow":
			renderWorkflowAndDecisions(st, tid)
		case "gates":
			renderTaskGates(st, tid)
		default:
			renderPlanAndHypotheses(st)
		}
	})
}

func renderPlanAndHypotheses(st *store.Store) {
	ui.Row().Style(s.Gap(14), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
		// Left: work units + live stream if active
		ui.Column().Style(s.Grow(1), s.Gap(14)).Children(func() {
			theme.Panel(func() {
				ui.Dynamic(func() {
					ps := st.Ledger.Get().Plan
					theme.SectionTitle("计划与工作单元")
					if len(ps) == 0 {
						theme.Muted("agent 尚未拆解计划。首轮理解完成后这里会实时列出工作单元。")
					}
					for _, p := range ps {
						pi := p
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(4), s.Width(s.Fill), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
							theme.TextLabel(trunc(pi.Title, 56), 12, theme.Text)
							theme.Badge(theme.StatusCN(pi.Status), theme.StatusTone(pi.Status))
						})
					}
				})
			})

			ui.Dynamic(func() {
				stream := st.StreamText.Get()
				if stream != "" {
					theme.Panel(func() {
						theme.SectionTitle("正在生成…")
						ui.Column().Style(s.MaxHeight(220), s.Width(s.Fill)).Children(func() {
							markdown.View(stream, &markdown.Options{Theme: theme.MarkdownTheme})
						})
					})
				}
			})
		})

		// Right: hypothesis ledger (visible by default for clear audit)
		ui.Column().Style(s.Grow(1.25), s.Gap(14)).Children(func() {
			theme.Panel(func() {
				ui.Dynamic(func() {
					hs := st.Ledger.Get().Hypotheses
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
						theme.SectionTitle("假设账本")
						theme.Dim("共 " + itoa(len(hs)) + " 条记录")
					})
					theme.Muted("Core 把每轮独立验收结果记入假设账本：被证伪的方案明确标记，防止后续自修复或换 Harness 重走死路。")
					if len(hs) == 0 {
						theme.Muted("尚无验收结论。完成首轮独立验收后会自动沉淀支持或证伪假设。")
					}
					for i := 0; i < minInt(len(hs), 20); i++ {
						h := hs[i]
						ui.Column().Style(s.Gap(4), s.PaddingY(6), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
							ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
								theme.Badge(theme.StatusCN(h.Status), theme.StatusTone(h.Status))
								theme.TextLabel(trunc(h.Statement, 48), 12, theme.Text)
							})
							if h.Evidence != "" {
								theme.TextLabel(trunc(h.Evidence, 180), 11, theme.TextSub)
							}
						})
					}
				})
			})
		})
	})
}

func renderVerifyAndMobile(st *store.Store, tid string) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Dynamic(func() {
				vs := st.Ledger.Get().Verifications
				theme.SectionTitle("Core 独立验收记录")
				if len(vs) == 0 {
					theme.Muted("尚未触发 Core 独立验收。任务进入验证阶段后会在这里记录命令、退出结果与代码树哈希。")
				}
				for i := 0; i < minInt(len(vs), 8); i++ {
					v := vs[i]
					ui.Column().Style(s.Gap(4), s.PaddingY(6), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
							ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
								theme.Badge("第 "+itoa(int(v.Attempt))+" 轮", "accent")
								theme.StatusBadge(v.Status)
							})
							th := v.TreeHash
							if len(th) > 14 {
								th = th[:14] + "…"
							}
							theme.MonoText("tree "+th, 11, theme.TextMute)
						})
						theme.TextLabel(trunc(v.Verification.Summary, 160), 12, theme.TextSub)
						if len(v.Verification.ProtectedViolations) > 0 {
							theme.TextLabel("防篡改拦截并已字节级还原："+itoa(len(v.Verification.ProtectedViolations))+" 个受保护文件", 12, theme.Bad)
						}
					})
				}
			})
		})

		theme.Panel(func() {
			theme.SectionTitle("移动端验证证据（原生截图查看）")
			ui.Dynamic(func() {
				runs := st.Mobile.Runs.Get()
				if len(runs) == 0 {
					ui.Column().Style(s.Gap(8)).Children(func() {
						theme.Muted("该任务尚未执行移动端构建与 UI 验证。发起任务时在「新建任务」开启移动端闭环验证，任务进入验收阶段后会自动生成截图与断言记录。")
						theme.BtnSmall("在下方运行一次移动验证（需任务目录含 Xcode/Gradle 工程）", false, func() {
							st.RunMobileForCurrentTask(tid)
						})
					})
					return
				}
				for i := 0; i < minInt(len(runs), 6); i++ {
					r := runs[i]
					idx := i
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(6), s.Width(s.Fill), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
						ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
							theme.CodeChip(r.Platform)
							theme.MonoText(trunc(r.DeviceID, 22), 11, theme.TextSub)
							theme.Badge(theme.StatusCN(r.Status), theme.StatusTone(r.Status))
						})
						theme.BtnSmall("查看截图 ("+itoa(len(r.Screenshots))+")", idx == st.Mobile.SelRunIdx.Get(), func() {
							st.SelectMobileRunFrom(runs, idx)
						})
					})
				}
				renderShotViewer(st)
			})
		})
	})
}

func renderShotViewer(st *store.Store) {
	runs := st.Mobile.Runs.Get()
	idx := st.Mobile.SelRunIdx.Get()
	if idx >= 0 && idx < len(runs) {
		r := runs[idx]
		theme.TextLabel(trunc(r.Summary, 200), 12, theme.TextSub)
		if len(r.Screenshots) > 1 {
			ui.Row().Style(s.Gap(6)).Children(func() {
				for si, sp := range r.Screenshots {
					p := sp
					theme.BtnSmall("截图 "+itoa(si+1), p == st.Mobile.ShotPath.Get(), func() { st.SelectMobileShot(p) })
				}
			})
		}
	}
	ui.Column().Style(s.Height(540), s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(6), s.Align(s.Center), s.Justify(s.Center), s.Width(s.Fill)).Children(func() {
		if bm := st.Mobile.ShotBitmap.Get(); bm != nil {
			ui.Column().Style(s.Width(244), s.Height(506), s.Background(theme.BgSide), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Align(s.Center), s.Justify(s.Center), s.Padding(4)).Children(func() {
				ui.Image(bm).Style(s.Width(s.Fill), s.Height(s.Fill))
			})
		} else {
			theme.Muted("选择一次带截图的运行记录后，原生位图将在这里显示。")
		}
	})
}

func renderWorkflowAndDecisions(st *store.Store, tid string) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Dynamic(func() {
				wns := st.Ledger.Get().WorkflowNodes
				theme.SectionTitle("工作流 DAG 节点")
				if len(wns) == 0 {
					theme.Muted("这是一个普通自主闭环任务（非多节点工作流）。在「新建任务」中选择「工作流编排」可运行多节点 DAG。")
					return
				}
				for _, wn := range wns {
					w := wn
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(8), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
						ui.Column().Style(s.Gap(4), s.Grow(1)).Children(func() {
							ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
								theme.Badge(w.KindLabel, "violet")
								theme.TextLabel(w.Title, 13, theme.Text)
								theme.StatusBadge(w.Status)
							})
							if w.Summary != "" {
								theme.TextLabel(trunc(w.Summary, 120), 11, theme.TextSub)
							}
						})
						if w.ChildTaskID != nil && *w.ChildTaskID != "" {
							cid := *w.ChildTaskID
							theme.BtnSmall("打开子任务", false, func() { st.SelectTask(cid) })
						}
					})
				}
			})
		})

		theme.Panel(func() {
			ui.Dynamic(func() {
				ds := st.Ledger.Get().Decisions
				theme.SectionTitle("决策记录")
				if len(ds) == 0 {
					theme.Muted("暂无方案转向或跨 Harness 交接决策记录。")
				}
				for i := 0; i < minInt(len(ds), 10); i++ {
					d := ds[i]
					ui.Column().Style(s.Gap(3), s.PaddingY(5), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
						theme.TextLabel(d.Title, 12, theme.Text)
						if d.Rationale != "" {
							theme.TextLabel(trunc(d.Rationale, 160), 11, theme.TextSub)
						}
					})
				}
			})
		})
	})
}

func renderTaskGates(st *store.Store, tid string) {
	theme.Panel(func() {
		ui.Dynamic(func() {
			all := st.Gates.Get()
			theme.SectionTitle("该任务的门禁记录")
			shown := 0
			for _, g := range all {
				if g.TaskID != nil && *g.TaskID == tid {
					gi := g
					shown++
					renderGateRow(st, gi)
				}
			}
			if shown == 0 {
				theme.Muted("该任务暂无门禁审批记录（低风险命令已按策略自动放行，或尚未触发权限请求）。")
			}
		})
	})
}

func renderGateRow(st *store.Store, gi model.Gate) {
	ui.Column().Style(s.Gap(6), s.PaddingY(8), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			theme.SectionTitle(gi.Title)
			ui.Row().Style(s.Gap(6)).Children(func() {
				theme.Badge("风险 "+gi.RiskClass, gi.RiskClass)
				theme.StatusBadge(gi.Status)
			})
		})
		if gi.Summary != "" {
			theme.TextLabel(trunc(gi.Summary, 220), 12, theme.TextSub)
		}
		if gi.Status == "open" {
			ui.Row().Style(s.Gap(8)).Children(func() {
				for j, ch := range gi.Choices {
					if j >= 4 {
						break
					}
					cc := ch
					theme.BtnSmall(cc.Label, cc.ID == "allow_once" || cc.ID == "retry_node", func() {
						st.ResolveGate(gi.ID, cc.ID, gi.ActionDigest, gi.Revision)
					})
				}
			})
		} else if gi.Choice != nil {
			theme.Muted("已裁决选择: " + *gi.Choice)
		}
	})
}

func renderSteerBar(st *store.Store) {
	theme.Panel(func() {
		ui.Column().Style(s.Gap(8), s.Width(s.Fill)).Children(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				theme.SectionTitle("运行中插话与方向纠正")
				ui.Dynamic(func() {
					sq := st.Ledger.Get().SteerQueue
					stateText := "当前空闲，发送后开启新回合"
					if sq.TurnInFlight {
						stateText = "回合进行中，Core 正在仲裁"
					}
					theme.Dim(stateText + "   队列 " + itoa(int(sq.QueuedCount)) + " 条")
				})
			})
			ui.Dynamic(func() {
				sm := st.SteerMode.Get()
				ui.Row().Style(s.Gap(6)).Children(func() {
					theme.Pill("自动排队", sm == "auto", func() { st.SteerMode.Set("auto") })
					theme.Pill("立即插话 steer", sm == "steer", func() { st.SteerMode.Set("steer") })
					theme.Pill("打断重来 interrupt", sm == "interrupt", func() { st.SteerMode.Set("interrupt") })
				})
			})
			ui.Row().Style(s.Gap(8), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.TextInput(st.SteerText).Placeholder("补充约束、纠正方向或追加要求…").Style(theme.InputBox, s.Grow(1), s.Height(36))
				theme.Btn("发送插话", true, func() { st.SubmitSteer() })
			})
		})
	})
}
