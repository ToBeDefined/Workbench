package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

// TaskWorkspace is the selected task's home: every detail of the mission lives here.
func TaskWorkspace(st *store.Store) {
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Background(theme.Bg)).Children(func() {
		ui.Dynamic(func() {
			tid := st.SelectedID.Get()
			m := st.Ledger.Get()
			t := m.Task
			if t.ID == "" || t.ID != tid {
				// Optimistic summary while mission detail loads
				for _, sum := range st.Overview.Get().Missions {
					if sum.ID == tid {
						t.ID = sum.ID
						t.Title = sum.Title
						t.Objective = sum.Objective
						t.Status = sum.Status
						t.DriverKind = sum.DriverKind
						t.Mode = sum.Mode
						t.EffectiveCWD = sum.EffectiveCWD
						t.Attempt = sum.Attempt
						t.MaxAttempts = sum.MaxAttempts
					}
				}
			}
			renderTaskTopBar(st, t, m, tid)
		})

		// Pinned inline Gate approval banner: visible from EVERY task tab
		ui.Dynamic(func() {
			m := st.Ledger.Get()
			if m.Task.ID != st.SelectedID.Get() || len(m.OpenGates) == 0 {
				return
			}
			for i := 0; i < minInt(len(m.OpenGates), 2); i++ {
				renderInlineGateBanner(st, m.OpenGates[i])
			}
		})

		// Task-scoped underline tabs
		ui.Row().Style(s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.Border), s.PaddingX(10), s.Gap(2), s.Width(s.Fill)).Children(func() {
			ui.Dynamic(func() {
				cur := st.DetailTab.Get()
				if cur == "" || cur == "plan" {
					cur = "session"
				}
				theme.UnderlineTab("message", "对话与插话", cur == "session", func() { st.SetDetailTab("session") })
				theme.UnderlineTab("diff", "代码变更", cur == "changes" || cur == "diff", func() { st.SetDetailTab("changes") })
				theme.UnderlineTab("phone", "验证与截图", cur == "verify", func() { st.SetDetailTab("verify") })
				theme.UnderlineTab("layers", "计划与上下文", cur == "context" || cur == "workflow", func() { st.SetDetailTab("context") })
			})
		})

		// Sub-tab content fills remaining space (each manages its own internal scrollers)
		ui.Column().Style(s.Grow(1), s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
			ui.Dynamic(func() {
				switch st.DetailTab.Get() {
				case "changes", "diff":
					ChangesTab(st)
				case "verify":
					VerifyTab(st)
				case "context", "workflow":
					ContextTab(st)
				default:
					SessionTab(st)
				}
			})
		})
	})
}

func renderTaskTopBar(st *store.Store, t model.TaskRecord, m model.Mission, tid string) {
	ui.Column().Style(
		s.Background(theme.Bg), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft),
		s.PaddingX(20), s.PaddingY(11), s.Gap(7), s.Width(s.Fill),
	).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			ui.Row().Style(s.Gap(10), s.Align(s.Center), s.Grow(1)).Children(func() {
				title := t.Title
				if title == "" {
					title = tid
				}
				ui.Text(trunc(title, 48)).Style(s.TextColor(theme.Text), s.FontSize(17), s.FontWeight(600), s.NoWrap(true))
				theme.StatusBadge(t.Status)
			})
			ui.Row().Style(s.Gap(4), s.Align(s.Center)).Children(func() {
				theme.BtnGhost("refresh", "", func() { st.RefreshLedger(); st.LoadTaskTimeline(tid); st.LoadDiffFor(tid) })
				theme.BtnGhost("diff", "查看 Diff", func() { st.SetDetailTab("changes") })
				theme.BtnGhost("layers", "切 Harness", func() {
					st.TV.CtxSubTab.Set("capsule")
					st.SetDetailTab("context")
				})
				theme.BtnGhostDanger("x", "取消", func() { st.CancelTask(tid) })
			})
		})

		ui.Row().Style(s.Gap(8), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			theme.CodeChip(t.DriverKind)
			theme.CodeChip("profile " + t.AutonomyProfile)
			if m.Mode != "" {
				theme.CodeChip(m.Mode)
			}
			theme.MonoText(trunc(t.EffectiveCWD, 56), 11, theme.TextMute)
			ui.Column().Style(s.Grow(1)).Children(func() {})
			theme.Dim("轮次 " + itoa(int(t.Attempt)) + " / " + itoa(int(t.MaxAttempts)))
		})

		theme.SlimProgress(t.Status, t.Attempt)
	})
}

func renderInlineGateBanner(st *store.Store, g model.Gate) {
	ui.Column().Style(
		s.MarginX(16), s.MarginY(6), s.Background(s.Hex("#221C12")),
		s.BorderWidth(1), s.BorderColor(s.Hex("#57421E")), s.Radius(8), s.Padding(11), s.Gap(8), s.Width(s.Fill),
	).Children(func() {
		ui.Row().Style(s.Gap(10), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
			theme.Icon("alert", 18, theme.Warn)
			ui.Column().Style(s.Grow(1), s.Gap(2)).Children(func() {
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					theme.TextLabel(g.Title, 13, theme.Text)
					theme.Badge("风险 "+g.RiskClass, g.RiskClass)
				})
				if g.Summary != "" {
					theme.Muted(trunc(g.Summary, 120))
				}
			})
			ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
				choices := g.Choices
				if len(choices) == 0 {
					choices = []model.GateChoice{{ID: "allow_once", Label: "批准一次"}, {ID: "reject_once", Label: "拒绝"}}
				}
				for j, ch := range choices {
					if j >= 3 {
						break
					}
					cc := ch
					primary := j == 0 && cc.ID != "abort" && cc.ID != "reject_once"
					theme.BtnIcon("", cc.Label, primary, func() {
						st.ResolveGate(g.ID, cc.ID, g.ActionDigest, g.Revision)
					}).Style(s.PaddingY(4))
				}
			})
		})
	})
}

func renderShotZoomDialog(st *store.Store) {
	theme.Modal(st.TV.ShotZoomOpen, 520, func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Gap(16)).Children(func() {
			ui.Dynamic(func() {
				theme.MonoText(trunc(st.Mobile.ShotPath.Get(), 52), 11, theme.TextSub)
			})
			theme.BtnGhost("x", "关闭", func() { st.TV.ShotZoomOpen.Set(false) })
		})
		ui.Column().Style(s.Width(s.Fill), s.Align(s.Center), s.PaddingY(4)).Children(func() {
			ui.Dynamic(func() {
				bm := st.Mobile.ShotBitmap.Get()
				ui.Column().Style(s.Width(348), s.Height(712), s.Background(theme.BgSide), s.BorderWidth(2), s.BorderColor(s.Hex("#2B384A")), s.Radius(22), s.Padding(6)).Children(func() {
					if bm != nil {
						ui.Image(bm).Style(s.Width(s.Fill), s.Height(s.Fill))
					}
				})
			})
		})
	})
}
