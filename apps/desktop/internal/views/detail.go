package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/components"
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

		// Task-scoped tabs with a spring-gliding underline
		ui.Row().Style(s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.PaddingX(12), s.Width(s.Fill)).Children(func() {
			components.TaskTabs(st)
		})

		// Sub-tab content crossfades on switch; each pane manages its own internal scrollers.
		ui.Column().Style(s.Grow(1), s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
			ui.Dynamic(func() {
				switch st.DetailTab.Get() {
				case "changes", "diff":
					theme.TabPaneMotion(func() { ChangesTab(st) })
				case "verify":
					theme.TabPaneMotion(func() { VerifyTab(st) })
				case "context", "workflow":
					theme.TabPaneMotion(func() { ContextTab(st) })
				default:
					theme.TabPaneMotion(func() { SessionTab(st) })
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
	components.GateBanner(st, g)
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
